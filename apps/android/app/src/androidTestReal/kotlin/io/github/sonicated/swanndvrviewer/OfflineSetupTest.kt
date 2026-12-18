package io.github.sonicated.swanndvrviewer

import android.content.Context
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import androidx.compose.material3.MaterialTheme
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import io.github.sonicated.swanndvrviewer.core.Core
import java.io.File
import java.util.UUID
import org.junit.Assert.assertFalse
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class OfflineSetupTest {
    @get:Rule
    val compose = createComposeRule()

    @Test
    fun withoutWifiOrEthernetSetupExplainsLocalNetwork() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val manager = context.getSystemService(ConnectivityManager::class.java)
        assertFalse(
            "Disable Wi-Fi and Ethernet before running this test",
            manager.allNetworks.any { network ->
                val caps = manager.getNetworkCapabilities(network)
                caps != null &&
                    (caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) ||
                        caps.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET))
            },
        )
        val root = File(context.noBackupFilesDir, "offline-test-${UUID.randomUUID()}")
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
            compose.onNodeWithText("Test connection").performScrollTo().performClick()
            compose.onNodeWithText(
                "Recorder unreachable. Join the same Wi-Fi or local network as your recorder.",
            ).assertExists()
        } finally {
            core.close()
            root.deleteRecursively()
        }
    }
}
