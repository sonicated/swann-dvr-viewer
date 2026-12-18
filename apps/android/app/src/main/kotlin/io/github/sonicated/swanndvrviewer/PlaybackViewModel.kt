package io.github.sonicated.swanndvrviewer

import android.view.Surface
import androidx.lifecycle.DefaultLifecycleObserver
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.ProcessLifecycleOwner
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.viewModelScope
import androidx.lifecycle.viewmodel.CreationExtras
import io.github.sonicated.swanndvrviewer.core.CoreException
import io.github.sonicated.swanndvrviewer.core.Playback
import io.github.sonicated.swanndvrviewer.core.PlaybackListener
import io.github.sonicated.swanndvrviewer.core.PlaybackState
import io.github.sonicated.swanndvrviewer.core.PlaybackUpdate
import io.github.sonicated.swanndvrviewer.core.RecordingRow
import io.github.sonicated.swanndvrviewer.core.NativeSurface
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

internal data class PlayerUiState(
    val recording: RecordingRow? = null,
    val playbackState: PlaybackState = PlaybackState.Stopped,
    val positionMs: ULong = 0uL,
    val durationMs: ULong = 0uL,
    val seekUnavailable: String? = null,
    val error: CoreErrorPresentation? = null,
    val previousAvailable: Boolean = false,
    val nextAvailable: Boolean = false,
)

internal class PlaybackViewModel(
    private val repository: CoreRepository,
) : ViewModel(), DefaultLifecycleObserver {
    private val lock = Any()
    private val processLifecycle = ProcessLifecycleOwner.get().lifecycle
    private val _state = MutableStateFlow(PlayerUiState())
    private var playback: Playback? = null
    private var surface: Surface? = null
    private var playlist: List<RecordingRow> = emptyList()
    private var generation = 0L
    private var restoreOnStart = false
    val state: StateFlow<PlayerUiState> = _state

    init {
        processLifecycle.addObserver(this)
    }

    fun open(recording: RecordingRow, recordings: List<RecordingRow>) {
        synchronized(lock) { playlist = recordings }
        openAt(recording, 0uL, paused = false)
    }

    fun playPause() {
        val current = _state.value
        val active = synchronized(lock) { playback }
        if (active == null) {
            current.recording?.let { openAt(it, current.positionMs, paused = false) }
        } else if (current.playbackState == PlaybackState.Playing) {
            active.pause()
        } else {
            active.play()
        }
    }

    fun stop() {
        if (_state.value.recording == null) return
        synchronized(lock) {
            generation += 1
            closePlayback()
        }
        _state.update {
            it.copy(
                playbackState = PlaybackState.Stopped,
                positionMs = 0uL,
                seekUnavailable = null,
                error = null,
            )
        }
    }

    fun seek(positionMs: ULong) {
        val current = _state.value
        if (current.seekUnavailable != null || current.durationMs == 0uL) return
        synchronized(lock) { playback }?.seek(positionMs.coerceAtMost(current.durationMs))
    }

    fun retry() {
        val current = _state.value
        val active = synchronized(lock) { playback }
        if (active != null) {
            active.retry()
        } else {
            current.recording?.let { openAt(it, current.positionMs, paused = false) }
        }
    }

    fun previous() = move(-1)

    fun next() = move(1)

    fun close() {
        synchronized(lock) {
            generation += 1
            restoreOnStart = false
            closePlayback()
            playlist = emptyList()
        }
        surface = null
        _state.value = PlayerUiState()
    }

    fun attachSurface(nextSurface: Surface) {
        val active = synchronized(lock) {
            surface = nextSurface
            playback
        } ?: return
        attach(active, nextSurface)
    }

    fun detachSurface(oldSurface: Surface) {
        val active = synchronized(lock) {
            if (surface !== oldSurface) return
            surface = null
            playback
        }
        active?.detachSurface()
    }

    override fun onStart(owner: LifecycleOwner) {
        val restore = synchronized(lock) {
            if (!restoreOnStart) {
                null
            } else {
                restoreOnStart = false
                _state.value.recording to _state.value.positionMs
            }
        }
        restore?.first?.let { openAt(it, restore.second, paused = true) }
    }

    override fun onStop(owner: LifecycleOwner) {
        synchronized(lock) {
            if (_state.value.recording != null) {
                generation += 1
                restoreOnStart = true
                closePlayback()
                _state.update {
                    it.copy(
                        playbackState = PlaybackState.Paused,
                        seekUnavailable = null,
                    )
                }
            }
        }
    }

    override fun onCleared() {
        processLifecycle.removeObserver(this)
        synchronized(lock) {
            generation += 1
            closePlayback()
        }
    }

    private fun move(delta: Int) {
        val current = _state.value.recording ?: return
        val next = synchronized(lock) {
            val index = playlist.indexOfFirst { it.id == current.id }
            playlist.getOrNull(index + delta)
        } ?: return
        openAt(next, 0uL, paused = false)
    }

    private fun openAt(recording: RecordingRow, positionMs: ULong, paused: Boolean) {
        val request = synchronized(lock) {
            generation += 1
            closePlayback()
            restoreOnStart = false
            _state.update {
                it.copy(
                    recording = recording,
                    playbackState = PlaybackState.Opening,
                    positionMs = positionMs,
                    durationMs = recording.durationMs?.coerceAtLeast(positionMs) ?: 0uL,
                    seekUnavailable = null,
                    error = null,
                    previousAvailable = playlist.indexOfFirst { row -> row.id == recording.id } > 0,
                    nextAvailable = playlist.indexOfFirst { row -> row.id == recording.id }
                        .let { index -> index >= 0 && index < playlist.lastIndex },
                )
            }
            generation
        }
        viewModelScope.launch {
            try {
                repository.ensureConnected()
                val nextPlayback = repository.openPlayback(
                    recording.id,
                    positionMs,
                    paused,
                    object : PlaybackListener {
                        override fun onUpdate(update: PlaybackUpdate) {
                            synchronized(lock) {
                                if (generation == request) {
                                    _state.update {
                                        it.copy(
                                            playbackState = update.state,
                                            positionMs = update.positionMs,
                                            durationMs = update.durationMs,
                                            seekUnavailable = update.seekUnavailable,
                                            error = null,
                                        )
                                    }
                                }
                            }
                        }
                    },
                )
                synchronized(lock) {
                    if (generation == request) {
                        playback = nextPlayback
                        surface?.let { attach(nextPlayback, it) }
                    } else {
                        repository.closePlayback(nextPlayback)
                    }
                }
            } catch (error: CoreException) {
                val presentation = coreErrorPresentation(error)
                synchronized(lock) {
                    if (generation == request) {
                        _state.update {
                            it.copy(
                                playbackState = PlaybackState.Failed(
                                    error.message ?: "Playback failed",
                                    retry = presentation.retryable,
                                ),
                                error = presentation,
                            )
                        }
                    }
                }
            }
        }
    }

    private fun attach(active: Playback, target: Surface) {
        try {
            active.attachSurface(NativeSurface.acquire(target).toULong())
        } catch (error: CoreException) {
            _state.update { it.copy(error = coreErrorPresentation(error)) }
        }
    }

    private fun closePlayback() {
        playback?.let {
            it.detachSurface()
            repository.closePlayback(it)
        }
        playback = null
    }

    class Factory(private val repository: CoreRepository) : ViewModelProvider.Factory {
        override fun <T : ViewModel> create(modelClass: Class<T>, extras: CreationExtras): T {
            if (!modelClass.isAssignableFrom(PlaybackViewModel::class.java)) {
                throw IllegalArgumentException("Unsupported ViewModel type: ${modelClass.name}")
            }
            return modelClass.cast(PlaybackViewModel(repository))
                ?: throw IllegalArgumentException("Unsupported ViewModel type: ${modelClass.name}")
        }
    }
}
