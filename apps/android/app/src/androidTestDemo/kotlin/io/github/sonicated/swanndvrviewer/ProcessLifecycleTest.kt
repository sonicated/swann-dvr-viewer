package io.github.sonicated.swanndvrviewer

import androidx.lifecycle.Lifecycle
import androidx.lifecycle.ViewModelProvider
import androidx.test.core.app.ActivityScenario
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import io.github.sonicated.swanndvrviewer.core.DateRange
import io.github.sonicated.swanndvrviewer.core.LiveTileListener
import io.github.sonicated.swanndvrviewer.core.PlaybackListener
import io.github.sonicated.swanndvrviewer.core.PlaybackState
import io.github.sonicated.swanndvrviewer.core.PlaybackUpdate
import io.github.sonicated.swanndvrviewer.core.RecordingRow
import io.github.sonicated.swanndvrviewer.core.SearchFilters
import io.github.sonicated.swanndvrviewer.core.SearchListener
import io.github.sonicated.swanndvrviewer.core.SearchOutcome
import io.github.sonicated.swanndvrviewer.core.TileUpdate
import io.github.sonicated.swanndvrviewer.core.demoOpenLiveStreams
import io.github.sonicated.swanndvrviewer.core.demoOpenPlaybackSessions
import java.io.File
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicReference
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class ProcessLifecycleTest {
    @Test
    fun backgroundClosesLiveAndPlaybackAndRotationKeepsCore() {
        ActivityScenario.launch(MainActivity::class.java).use { scenario ->
            lateinit var repository: CoreRepository
            scenario.onActivity { repository = it.repository }
            scenario.recreate()
            scenario.onActivity { assertSame(repository, it.repository) }

            runBlocking { repository.connect(null) }
            val found = CountDownLatch(1)
            val recording = AtomicReference<String>()
            val search = repository.search(
                SearchFilters(byteArrayOf(1, 2, 3, 4, 5, 6, 7, 8), DateRange.AllRetained, null),
                object : SearchListener {
                    override fun onRecordings(added: List<RecordingRow>) {
                        if (added.isNotEmpty()) {
                            recording.compareAndSet(null, added.first().id)
                            found.countDown()
                        }
                    }

                    override fun onFinished(outcome: SearchOutcome) = Unit
                },
            )
            assertTrue("Demo search returned no recordings", found.await(15, TimeUnit.SECONDS))
            repository.closeSearch(search)
            val tile = repository.openLive(1u, false, object : LiveTileListener {
                override fun onUpdate(update: TileUpdate) = Unit
            })
            val player = repository.openPlayback(recording.get(), 0uL, false, object : PlaybackListener {
                override fun onUpdate(update: PlaybackUpdate) = Unit
            })
            waitUntil(20_000) { demoOpenLiveStreams() > 0uL && demoOpenPlaybackSessions() > 0uL }

            val started = System.nanoTime()
            scenario.moveToState(Lifecycle.State.CREATED)
            waitUntil(5_000) { demoOpenLiveStreams() == 0uL && demoOpenPlaybackSessions() == 0uL }
            assertTrue(TimeUnit.NANOSECONDS.toMillis(System.nanoTime() - started) < 5_000)
            assertTrue(tile.uniffiIsDestroyed)
            assertTrue(player.uniffiIsDestroyed)

            scenario.moveToState(Lifecycle.State.RESUMED)
            scenario.onActivity { assertSame(repository, it.repository) }
            assertEquals(0uL, demoOpenLiveStreams())
        }
    }

    @Test
    fun liveRotationRetainsViewModelAndDoesNotDuplicateStreams() {
        val application = ApplicationProvider.getApplicationContext<ViewerApplication>()
        val repository = application.container.repository
        val profileFile = File(application.filesDir, "profile.json")
        val originalProfile = profileFile.takeIf { it.isFile }?.readBytes()
        repository.saveProfile(repository.loadProfile().apply {
            channels = channels.mapIndexed { index, channel ->
                channel.copy(selected = index < 4)
            }
        })

        try {
            ActivityScenario.launch(MainActivity::class.java).use { scenario ->
                waitUntil(20_000) { demoOpenLiveStreams() == 4uL }
                lateinit var originalViewModel: LiveViewModel
                scenario.onActivity {
                    originalViewModel = ViewModelProvider(it)[LiveViewModel::class.java]
                }

                scenario.recreate()
                scenario.onActivity {
                    assertSame(
                        originalViewModel,
                        ViewModelProvider(it)[LiveViewModel::class.java],
                    )
                }
                assertEquals(4uL, demoOpenLiveStreams())
            }
        } finally {
            if (originalProfile == null) {
                profileFile.delete()
            } else {
                profileFile.writeBytes(originalProfile)
            }
        }
    }

    @Test
    fun playbackRotationRetainsPositionAndBackgroundReturnRestoresPaused() {
        ActivityScenario.launch(MainActivity::class.java).use { scenario ->
            lateinit var repository: CoreRepository
            lateinit var model: PlaybackViewModel
            scenario.onActivity {
                repository = it.repository
                model = ViewModelProvider(it)[PlaybackViewModel::class.java]
            }
            runBlocking { repository.connect(null) }

            val rows = AtomicReference<List<RecordingRow>>(emptyList())
            val finished = CountDownLatch(1)
            val search = repository.search(
                SearchFilters(byteArrayOf(1, 2, 3, 4), DateRange.AllRetained, null),
                object : SearchListener {
                    override fun onRecordings(added: List<RecordingRow>) {
                        rows.updateAndGet { it + added }
                    }

                    override fun onFinished(outcome: SearchOutcome) {
                        finished.countDown()
                    }
                },
            )
            assertTrue("Demo search did not finish", finished.await(20, TimeUnit.SECONDS))
            repository.closeSearch(search)
            assertTrue("Demo search returned no recordings", rows.get().isNotEmpty())

            scenario.onActivity { model.open(rows.get().first(), rows.get()) }
            waitUntil(20_000) {
                model.state.value.playbackState == PlaybackState.Playing &&
                    demoOpenPlaybackSessions() == 1uL
            }
            waitUntil(10_000) { model.state.value.positionMs > 0uL }
            val positionBeforeRotation = model.state.value.positionMs

            scenario.recreate()
            scenario.onActivity {
                assertSame(model, ViewModelProvider(it)[PlaybackViewModel::class.java])
            }
            waitUntil(10_000) {
                model.state.value.playbackState == PlaybackState.Playing &&
                    demoOpenPlaybackSessions() == 1uL &&
                    model.state.value.positionMs >= positionBeforeRotation
            }
            val positionBeforeBackground = model.state.value.positionMs

            scenario.moveToState(Lifecycle.State.CREATED)
            waitUntil(5_000) {
                demoOpenPlaybackSessions() == 0uL &&
                    model.state.value.playbackState == PlaybackState.Paused
            }
            scenario.moveToState(Lifecycle.State.RESUMED)
            waitUntil(20_000) {
                demoOpenPlaybackSessions() == 1uL &&
                    model.state.value.playbackState == PlaybackState.Paused &&
                    model.state.value.positionMs >= positionBeforeBackground
            }
            model.close()
        }
    }

    private fun waitUntil(timeoutMs: Long, condition: () -> Boolean) {
        val deadline = System.nanoTime() + TimeUnit.MILLISECONDS.toNanos(timeoutMs)
        while (!condition()) {
            check(System.nanoTime() < deadline) { "Timed out waiting for session state" }
            Thread.sleep(25)
        }
    }
}
