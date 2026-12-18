package io.github.sonicated.swanndvrviewer

import androidx.lifecycle.DefaultLifecycleObserver
import androidx.lifecycle.LifecycleOwner
import io.github.sonicated.swanndvrviewer.core.Core
import io.github.sonicated.swanndvrviewer.core.DownloadFormat
import io.github.sonicated.swanndvrviewer.core.LiveTile
import io.github.sonicated.swanndvrviewer.core.LiveTileListener
import io.github.sonicated.swanndvrviewer.core.Playback
import io.github.sonicated.swanndvrviewer.core.PlaybackListener
import io.github.sonicated.swanndvrviewer.core.ProfileData
import io.github.sonicated.swanndvrviewer.core.Search
import io.github.sonicated.swanndvrviewer.core.SearchFilters
import io.github.sonicated.swanndvrviewer.core.SearchListener
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update

internal class CoreRepository(private val core: Core) : DefaultLifecycleObserver {
    private val connectionMutex = Mutex()
    private val _connectionEpoch = MutableStateFlow(0)
    val connectionEpoch: StateFlow<Int> = _connectionEpoch
    private var connected = false
    private var foreground = false
    private val liveTiles = mutableSetOf<LiveTile>()
    private val searches = mutableSetOf<Search>()
    private var playback: Playback? = null
    private var activeDownloads = 0

    fun loadProfile() = core.loadProfile()
    fun saveProfile(profile: ProfileData) = core.saveProfile(profile)
    fun passwordStatus() = core.passwordStatus()
    suspend fun testConnection(profile: ProfileData, password: String?) = core.testConnection(profile, password)
    suspend fun connect(password: String?) = connectionMutex.withLock {
        core.connect(password).also {
            synchronized(this) {
                if (foreground) {
                    connected = true
                    _connectionEpoch.update { epoch -> epoch + 1 }
                } else {
                    core.disconnect()
                    connected = false
                }
            }
        }
    }

    suspend fun ensureConnected() = connectionMutex.withLock {
        if (synchronized(this) { connected }) return@withLock
        core.connect(null)
        synchronized(this) {
            if (foreground) {
                connected = true
                _connectionEpoch.update { epoch -> epoch + 1 }
            } else {
                core.disconnect()
                connected = false
            }
        }
    }

    suspend fun download(
        destination: SafDownloadDestination,
        recordingId: String,
        format: DownloadFormat,
        onProgress: (UInt) -> Unit,
    ) {
        synchronized(this) { activeDownloads++ }
        try {
            destination.download(core, recordingId, format, onProgress)
        } finally {
            synchronized(this) {
                activeDownloads--
                if (!foreground && activeDownloads == 0) core.disconnect()
            }
        }
    }

    @Synchronized
    fun search(filters: SearchFilters, listener: SearchListener): Search {
        check(foreground) { "Cannot search while the app is backgrounded" }
        return core.search(filters, listener).also { searches.add(it) }
    }

    @Synchronized
    fun closeSearch(search: Search) {
        if (searches.remove(search)) search.close()
    }

    @Synchronized
    fun openLive(channel: UByte, enlarged: Boolean, listener: LiveTileListener): LiveTile {
        check(foreground) { "Cannot open a live stream while the app is backgrounded" }
        return core.openLive(channel, enlarged, listener).also { liveTiles.add(it) }
    }

    @Synchronized
    fun closeLive(tile: LiveTile) {
        if (liveTiles.remove(tile)) tile.close()
    }

    @Synchronized
    fun openPlayback(id: String, startMs: ULong, paused: Boolean, listener: PlaybackListener): Playback {
        check(foreground) { "Cannot open playback while the app is backgrounded" }
        val next = core.openPlayback(id, startMs, paused, listener)
        playback?.close()
        playback = next
        return next
    }

    @Synchronized
    fun closePlayback(player: Playback) {
        if (playback === player) {
            playback = null
            player.close()
        }
    }

    @Synchronized
    override fun onStart(owner: LifecycleOwner) {
        foreground = true
    }

    @Synchronized
    override fun onStop(owner: LifecycleOwner) {
        foreground = false
        connected = false
        searches.forEach { it.close() }
        searches.clear()
        liveTiles.forEach { it.close() }
        liveTiles.clear()
        playback?.close()
        playback = null
        if (activeDownloads == 0) core.disconnect()
    }
}
