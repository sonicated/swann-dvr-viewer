package io.github.sonicated.swanndvrviewer

import android.view.Surface
import androidx.lifecycle.DefaultLifecycleObserver
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.ProcessLifecycleOwner
import androidx.lifecycle.viewmodel.CreationExtras
import androidx.lifecycle.viewModelScope
import io.github.sonicated.swanndvrviewer.core.CoreException
import io.github.sonicated.swanndvrviewer.core.LiveTile
import io.github.sonicated.swanndvrviewer.core.LiveTileListener
import io.github.sonicated.swanndvrviewer.core.NativeSurface
import io.github.sonicated.swanndvrviewer.core.TileUpdate
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

internal class LiveViewModel(
    private val repository: CoreRepository,
) : ViewModel(), DefaultLifecycleObserver {
    private data class TileKey(val channel: UByte, val enlarged: Boolean)
    private data class Entry(val tile: LiveTile, val generation: Long)

    private val lock = Any()
    private val tiles = mutableMapOf<TileKey, Entry>()
    private val surfaces = mutableMapOf<TileKey, Surface>()
    private var nextGeneration = 0L
    private var requestGeneration = 0L
    private val _updates = MutableStateFlow<Map<UByte, TileUpdate>>(emptyMap())
    private val _surfaceErrors = MutableStateFlow<Map<UByte, CoreErrorPresentation>>(emptyMap())
    private val _foreground = MutableStateFlow(false)
    private val _foregroundEpoch = MutableStateFlow(0)
    val updates: StateFlow<Map<UByte, TileUpdate>> = _updates
    val surfaceErrors: StateFlow<Map<UByte, CoreErrorPresentation>> = _surfaceErrors
    val foreground: StateFlow<Boolean> = _foreground
    val foregroundEpoch: StateFlow<Int> = _foregroundEpoch
    val connectionEpoch: StateFlow<Int> = repository.connectionEpoch

    private val processLifecycle = ProcessLifecycleOwner.get().lifecycle

    init {
        _foreground.value = processLifecycle.currentState.isAtLeast(Lifecycle.State.STARTED)
        processLifecycle.addObserver(this)
    }

    fun show(channels: List<UByte>, enlargedChannel: UByte?) {
        if (!_foreground.value) return
        val desired = if (enlargedChannel != null) {
            listOf(TileKey(enlargedChannel, true))
        } else {
            channels.map { TileKey(it, false) }
        }.distinct()

        val request = synchronized(lock) {
            requestGeneration += 1
            tiles.keys.toList().filterNot { it in desired }.forEach(::closeTile)
            requestGeneration
        }
        if (desired.isEmpty()) return

        viewModelScope.launch {
            try {
                repository.ensureConnected()
            } catch (error: CoreException) {
                synchronized(lock) {
                    if (requestGeneration == request && _foreground.value) {
                        _surfaceErrors.update { current ->
                            current + desired.associate { key ->
                                key.channel to coreErrorPresentation(error)
                            }
                        }
                    }
                }
                return@launch
            }
            synchronized(lock) {
                if (requestGeneration != request || !_foreground.value) return@synchronized
                desired.forEach { key ->
                    if (key !in tiles) openTile(key)
                }
            }
        }
    }

    fun hide() {
        closeTiles(clearSurfaces = true)
    }

    fun attachSurface(channel: UByte, enlarged: Boolean, surface: Surface) {
        val key = TileKey(channel, enlarged)
        val entry = synchronized(lock) {
            surfaces[key] = surface
            tiles[key]
        } ?: return
        attach(entry, key, surface)
    }

    fun detachSurface(channel: UByte, enlarged: Boolean, surface: Surface) {
        val key = TileKey(channel, enlarged)
        val entry = synchronized(lock) {
            if (surfaces[key] !== surface) return
            surfaces.remove(key)
            tiles[key]
        }
        entry?.tile?.detachSurface()
    }

    override fun onStart(owner: LifecycleOwner) {
        _foreground.value = true
        _foregroundEpoch.update { it + 1 }
    }

    override fun onStop(owner: LifecycleOwner) {
        _foreground.value = false
        closeTiles(clearSurfaces = true)
    }

    override fun onCleared() {
        processLifecycle.removeObserver(this)
        closeTiles(clearSurfaces = true)
    }

    private fun openTile(key: TileKey) {
        val generation = ++nextGeneration
        val listener = object : LiveTileListener {
            override fun onUpdate(update: TileUpdate) {
                synchronized(lock) {
                    if (tiles[key]?.generation == generation) {
                        _updates.update { it + (key.channel to update) }
                    }
                }
            }
        }
        val tile = try {
            repository.openLive(key.channel, key.enlarged, listener)
        } catch (error: CoreException) {
            _surfaceErrors.update {
                it + (key.channel to coreErrorPresentation(error))
            }
            return
        }
        val entry = Entry(tile, generation)
        tiles[key] = entry
        _surfaceErrors.update { it - key.channel }
        surfaces[key]?.let { attach(entry, key, it) }
    }

    private fun attach(entry: Entry, key: TileKey, surface: Surface) {
        try {
            entry.tile.attachSurface(NativeSurface.acquire(surface).toULong())
            _surfaceErrors.update { it - key.channel }
        } catch (error: CoreException) {
            _surfaceErrors.update {
                it + (key.channel to coreErrorPresentation(error))
            }
        }
    }

    private fun closeTile(key: TileKey) {
        val entry = tiles.remove(key) ?: return
        entry.tile.detachSurface()
        repository.closeLive(entry.tile)
        if (tiles.keys.none { it.channel == key.channel }) {
            _updates.update { it - key.channel }
            _surfaceErrors.update { it - key.channel }
        }
    }

    private fun closeTiles(clearSurfaces: Boolean) {
        synchronized(lock) {
            requestGeneration += 1
            tiles.keys.toList().forEach(::closeTile)
            if (clearSurfaces) surfaces.clear()
        }
    }

    class Factory(private val repository: CoreRepository) : ViewModelProvider.Factory {
        override fun <T : ViewModel> create(modelClass: Class<T>, extras: CreationExtras): T {
            if (!modelClass.isAssignableFrom(LiveViewModel::class.java)) {
                throw IllegalArgumentException("Unsupported ViewModel type: ${modelClass.name}")
            }
            return modelClass.cast(LiveViewModel(repository))
                ?: throw IllegalArgumentException("Unsupported ViewModel type: ${modelClass.name}")
        }
    }
}
