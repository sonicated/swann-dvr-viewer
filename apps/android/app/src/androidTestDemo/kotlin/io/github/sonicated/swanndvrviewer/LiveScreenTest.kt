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
import androidx.compose.ui.platform.testTag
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
import org.junit.Assert.assertTrue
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
                        Box(
                            Modifier.size(
                                width = 360.dp,
                                height = if (!landscape.value) {
                                    600.dp
                                } else if (fullscreen.value) {
                                    200.dp
                                } else {
                                    300.dp
                                },
                            ).testTag("live-viewport"),
                        ) {
                            AdaptiveNavigationScaffold(
                                selectedTab = ViewerTab.Live,
                                expanded = landscape.value,
                                onTabSelected = {},
                                navigationVisible = !fullscreen.value,
                            ) {
                                LiveScreen(
                                    profile = profile,
                                    model = model,
                                    expanded = landscape.value,
                                    onSettings = {},
                                    onAbout = {},
                                    onFullscreenChange = { fullscreen.value = it },
                                )
                            }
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
            compose.runOnUiThread { landscape.value = true }
            compose.waitUntil(20_000) {
                fullscreen.value && demoOpenLiveStreams() == 1uL
            }
            assertFullscreenTileFits()
            compose.runOnUiThread { landscape.value = false }
            compose.waitUntil(20_000) {
                !fullscreen.value && demoOpenLiveStreams() == 1uL
            }
            compose.onNodeWithTag("live-tile-2").assertDoesNotExist()
            InstrumentationRegistry.getInstrumentation().sendKeyDownUpSync(KeyEvent.KEYCODE_BACK)
            compose.waitUntil(20_000) { demoOpenLiveStreams() == 4uL }
            assertEquals(4uL, demoOpenLiveStreams())

            compose.runOnUiThread { landscape.value = true }
            compose.waitForIdle()
            compose.onNodeWithTag("live-tile-1").assertIsDisplayed().performClick()
            compose.waitForIdle()
            assertTrue("Landscape tile selection must enter fullscreen", fullscreen.value)
            compose.waitUntil(20_000) {
                fullscreen.value && demoOpenLiveStreams() == 1uL
            }
            assertFullscreenTileFits()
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

    private fun assertFullscreenTileFits() {
        compose.onNodeWithTag("live-tile-1").assertIsDisplayed()
        compose.onNodeWithTag("live-tile-2").assertDoesNotExist()
        compose.onNodeWithTag("viewer-navigation-bar").assertDoesNotExist()
        compose.onNodeWithTag("viewer-navigation-rail").assertDoesNotExist()
        val viewport = compose.onNodeWithTag("live-viewport").fetchSemanticsNode().boundsInRoot
        val tile = compose.onNodeWithTag("live-tile-1").fetchSemanticsNode().boundsInRoot
        assertTrue(
            "Tile must fit in the viewport: $tile / $viewport",
            tile.left >= viewport.left && tile.top >= viewport.top &&
                tile.right <= viewport.right && tile.bottom <= viewport.bottom,
        )
        assertEquals(16f / 9f, tile.width / tile.height, 0.02f)
        val expectedHeight = minOf(viewport.height, viewport.width * 9f / 16f)
        assertEquals(expectedHeight, tile.height, 2f)
    }
}
