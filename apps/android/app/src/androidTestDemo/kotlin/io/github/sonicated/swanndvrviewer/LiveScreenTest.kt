package io.github.sonicated.swanndvrviewer

import android.view.KeyEvent
import android.content.res.Configuration
import androidx.compose.material3.MaterialTheme
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.performClick
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ProcessLifecycleOwner
import androidx.test.core.app.ApplicationProvider
import androidx.test.platform.app.InstrumentationRegistry
import androidx.test.ext.junit.runners.AndroidJUnit4
import io.github.sonicated.swanndvrviewer.core.Core
import io.github.sonicated.swanndvrviewer.core.demoOpenLiveStreams
import java.io.File
import java.util.UUID
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class LiveScreenTest {
    @get:Rule
    val compose = createComposeRule()

    @Test
    fun narrowGridShowsFourCamerasAndEnlargeBackRestoresGridStreams() {
        val context = ApplicationProvider.getApplicationContext<android.content.Context>()
        val root = File(context.noBackupFilesDir, "live-screen-test-${UUID.randomUUID()}")
        val core = Core(root.absolutePath, File(root, "logs").absolutePath, null)
        val repository = CoreRepository(core)
        repository.onStart(ProcessLifecycleOwner.get())
        val profile = core.loadProfile().apply {
            channels = channels.mapIndexed { index, channel ->
                channel.copy(selected = index < 4, name = "Camera ${index + 1}")
            }
        }
        runBlocking { repository.connect(null) }
        lateinit var model: LiveViewModel
        compose.runOnUiThread { model = LiveViewModel(repository) }
        val landscape = mutableStateOf(false)
        val fullscreen = mutableStateOf(false)

        try {
            compose.setContent {
                MaterialTheme {
                    CompositionLocalProvider(
                        LocalConfiguration provides Configuration().apply {
                            orientation = if (landscape.value) {
                                Configuration.ORIENTATION_LANDSCAPE
                            } else {
                                Configuration.ORIENTATION_PORTRAIT
                            }
                        },
                    ) {
                        Box(Modifier.size(width = 360.dp, height = 600.dp)) {
                            LiveScreen(
                                profile = profile,
                                model = model,
                                expanded = false,
                                onSettings = {},
                                onAbout = {},
                                onFullscreenChange = { fullscreen.value = it },
                            )
                        }
                    }
                }
            }
            compose.waitUntil(20_000) { demoOpenLiveStreams() == 4uL }
            (1..4).forEach { channel ->
                compose.onNodeWithTag("live-tile-${channel.toUByte()}").assertIsDisplayed()
            }

            compose.onNodeWithTag("live-tile-1").performClick()
            compose.waitUntil(20_000) { demoOpenLiveStreams() == 1uL }
            InstrumentationRegistry.getInstrumentation().sendKeyDownUpSync(KeyEvent.KEYCODE_BACK)
            compose.waitUntil(20_000) { demoOpenLiveStreams() == 4uL }
            assertEquals(4uL, demoOpenLiveStreams())

            compose.runOnUiThread { landscape.value = true }
            compose.onNodeWithTag("live-tile-1").performClick()
            compose.waitUntil(20_000) {
                fullscreen.value && demoOpenLiveStreams() == 1uL
            }
            InstrumentationRegistry.getInstrumentation().sendKeyDownUpSync(KeyEvent.KEYCODE_BACK)
            compose.waitUntil(20_000) {
                !fullscreen.value && demoOpenLiveStreams() == 4uL
            }
        } finally {
            model.hide()
            core.close()
            root.deleteRecursively()
        }
    }
}
