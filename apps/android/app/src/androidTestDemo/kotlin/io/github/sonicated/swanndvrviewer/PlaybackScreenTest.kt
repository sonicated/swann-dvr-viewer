package io.github.sonicated.swanndvrviewer

import android.view.KeyEvent
import androidx.compose.material3.MaterialTheme
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.lifecycle.ProcessLifecycleOwner
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import io.github.sonicated.swanndvrviewer.core.Core
import io.github.sonicated.swanndvrviewer.core.DateRange
import io.github.sonicated.swanndvrviewer.core.PlaybackState
import io.github.sonicated.swanndvrviewer.core.RecordingRow
import io.github.sonicated.swanndvrviewer.core.SearchFilters
import io.github.sonicated.swanndvrviewer.core.SearchListener
import io.github.sonicated.swanndvrviewer.core.SearchOutcome
import io.github.sonicated.swanndvrviewer.core.demoOpenPlaybackSessions
import java.io.File
import java.util.UUID
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference
import kotlinx.coroutines.runBlocking
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class PlaybackScreenTest {
    @get:Rule
    val compose = createComposeRule()

    @Test
    fun transportNavigationSeekingAndBackgroundRestoreWork() {
        val context = ApplicationProvider.getApplicationContext<android.content.Context>()
        val root = File(context.noBackupFilesDir, "playback-test-${UUID.randomUUID()}")
        val core = Core(root.absolutePath, File(root, "logs").absolutePath, null)
        val repository = CoreRepository(core)
        repository.onStart(ProcessLifecycleOwner.get())
        runBlocking { repository.connect(null) }

        val rowsRef = AtomicReference<List<RecordingRow>>()
        val finished = CountDownLatch(1)
        val search = repository.search(
            SearchFilters(byteArrayOf(1, 2, 3, 4), DateRange.AllRetained, null),
            object : SearchListener {
                override fun onRecordings(added: List<RecordingRow>) {
                    rowsRef.updateAndGet { (it ?: emptyList()) + added }
                }

                override fun onFinished(outcome: SearchOutcome) {
                    finished.countDown()
                }
            },
        )
        check(finished.await(20, TimeUnit.SECONDS)) { "Demo search did not finish" }
        repository.closeSearch(search)
        val rows = rowsRef.get()
        check(rows.size >= 2) { "Demo search returned fewer than two recordings" }

        lateinit var model: PlaybackViewModel
        val backInvoked = AtomicBoolean(false)
        compose.runOnUiThread { model = PlaybackViewModel(repository) }
        try {
            compose.setContent {
                MaterialTheme {
                    PlayerScreen(
                        model,
                        onBack = {
                            model.close()
                            backInvoked.set(true)
                        },
                        onDownload = { _, _ -> },
                    )
                }
            }
            model.open(rows.first(), rows)
            compose.waitUntil(20_000) {
                model.state.value.playbackState == PlaybackState.Playing &&
                    demoOpenPlaybackSessions() == 1uL
            }
            compose.onNodeWithText("Pause").assertIsDisplayed()

            val firstId = rows.first().id
            model.next()
            compose.waitUntil(20_000) {
                model.state.value.recording?.id != firstId &&
                    model.state.value.playbackState == PlaybackState.Playing
            }
            model.previous()
            compose.waitUntil(20_000) {
                model.state.value.recording?.id == firstId &&
                    model.state.value.playbackState == PlaybackState.Playing
            }

            model.playPause()
            compose.waitUntil(10_000) {
                model.state.value.playbackState == PlaybackState.Paused
            }
            model.seek(1_000uL)
            compose.waitUntil(10_000) { model.state.value.positionMs >= 1_000uL }
            val savedPosition = model.state.value.positionMs

            model.onStop(ProcessLifecycleOwner.get())
            repository.onStop(ProcessLifecycleOwner.get())
            compose.waitUntil(5_000) { demoOpenPlaybackSessions() == 0uL }
            repository.onStart(ProcessLifecycleOwner.get())
            model.onStart(ProcessLifecycleOwner.get())
            compose.waitUntil(20_000) {
                model.state.value.playbackState == PlaybackState.Paused &&
                    demoOpenPlaybackSessions() == 1uL &&
                    model.state.value.positionMs >= savedPosition
            }

            compose.onNodeWithText("Fullscreen").performClick()
            compose.waitUntil(5_000) {
                compose.onAllNodesWithText("Pause").fetchSemanticsNodes().isEmpty()
            }
            InstrumentationRegistry.getInstrumentation()
                .sendKeyDownUpSync(KeyEvent.KEYCODE_BACK)
            compose.waitUntil(5_000) {
                compose.onAllNodesWithText("Fullscreen").fetchSemanticsNodes().isNotEmpty()
            }
            compose.onNodeWithText("Fullscreen").assertIsDisplayed()
            check(!backInvoked.get()) { "Back exited the player instead of fullscreen" }
            InstrumentationRegistry.getInstrumentation()
                .sendKeyDownUpSync(KeyEvent.KEYCODE_BACK)
            compose.waitUntil(5_000) {
                backInvoked.get() && demoOpenPlaybackSessions() == 0uL
            }
        } finally {
            model.close()
            core.close()
            root.deleteRecursively()
        }
    }
}
