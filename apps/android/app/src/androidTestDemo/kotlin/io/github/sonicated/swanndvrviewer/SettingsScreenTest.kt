package io.github.sonicated.swanndvrviewer

import android.content.Context
import androidx.compose.material3.MaterialTheme
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performTextReplacement
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import io.github.sonicated.swanndvrviewer.core.Core
import java.io.File
import java.util.UUID
import java.util.concurrent.atomic.AtomicBoolean
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class SettingsScreenTest {
    @get:Rule
    val compose = createComposeRule()

    @Test
    fun editsProfileAndShowsSeparateConnectionResults() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val root = File(context.noBackupFilesDir, "settings-test-${UUID.randomUUID()}")
        val core = Core(root.absolutePath, File(root, "logs").absolutePath, null)
        val repository = CoreRepository(core)
        val done = AtomicBoolean()
        try {
            compose.setContent {
                MaterialTheme {
                    SettingsScreen(
                        repository,
                        SafDownloadDestination(context),
                        firstRun = true,
                        onAbout = {},
                        onDone = { done.set(true) },
                    )
                }
            }
            compose.onNodeWithText("Recorder address").performTextReplacement("192.0.2.20")
            compose.onNodeWithText("Advanced").performScrollTo().performClick()
            compose.onNodeWithText("RTSP port (live)").performScrollTo().performTextReplacement("8554")
            compose.onNodeWithText("RTSP path template").performScrollTo()
                .performTextReplacement("/camera/{channel}/{stream}")
            compose.onNodeWithText("Camera 1 name").performScrollTo().performTextReplacement("Drive")
            compose.onNodeWithText("Test connection").performScrollTo().performClick()
            compose.waitUntil(20_000) {
                compose.onAllNodesWithText("Replay:", substring = true).fetchSemanticsNodes().isNotEmpty()
            }
            compose.onNodeWithText("Live:", substring = true).assertExists()
            compose.onNodeWithText("Search:", substring = true).assertExists()
            compose.onNodeWithText("Replay:", substring = true).assertExists()
            compose.onNodeWithText("Save and connect").performScrollTo().performClick()
            compose.waitUntil(20_000) { done.get() }

            val saved = core.loadProfile()
            assertEquals("192.0.2.20", saved.host)
            assertEquals(8554u.toUShort(), saved.rtspPort)
            assertEquals("/camera/{channel}/{stream}", saved.rtspPathTemplate)
            assertEquals("Drive", saved.channels.first().name)
            assertTrue(saved.channels.first().selected)
        } finally {
            core.close()
            root.deleteRecursively()
        }
    }

    @Test
    fun rejectsInvalidPortBeforeTesting() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val root = File(context.noBackupFilesDir, "settings-test-${UUID.randomUUID()}")
        val core = Core(root.absolutePath, File(root, "logs").absolutePath, null)
        try {
            val repository = CoreRepository(core)
            compose.setContent {
                MaterialTheme {
                    SettingsScreen(
                        repository,
                        SafDownloadDestination(context),
                        firstRun = true,
                        onAbout = {},
                        onDone = {},
                    )
                }
            }
            compose.onNodeWithText("Advanced").performScrollTo().performClick()
            compose.onNodeWithText("HTTP port").performScrollTo().performTextReplacement("0")
            compose.onNodeWithText("Test connection").performScrollTo().performClick()
            compose.onNodeWithText("Ports must be numbers from 1 to 65535.").assertExists()
        } finally {
            core.close()
            root.deleteRecursively()
        }
    }
}
