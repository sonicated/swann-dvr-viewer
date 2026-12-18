package io.github.sonicated.swanndvrviewer

import android.content.Context
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.Manifest
import android.os.Build
import androidx.compose.material3.MaterialTheme
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performTextInput
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import io.github.sonicated.swanndvrviewer.core.Core
import java.io.File
import java.util.UUID
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class OfflineSetupTest {
    @get:Rule
    val compose = createComposeRule()

    @Test
    fun timeoutMessageSuggestsCheckingNetworkOrVpn() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val message = context.getString(R.string.error_timeout, "client port")

        assertTrue(message.contains("network"))
        assertTrue(message.contains("VPN route"))
    }

    @Test
    fun withoutWifiOrEthernetShowsActualUnreachableError() {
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
            repository.saveProfile(repository.loadProfile().copy(host = "127.0.0.1"))
            if (Build.VERSION.SDK_INT >= 37) {
                InstrumentationRegistry.getInstrumentation().uiAutomation.grantRuntimePermission(
                    context.packageName,
                    Manifest.permission.ACCESS_LOCAL_NETWORK,
                )
            }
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
            compose.onNodeWithText("Password").performScrollTo().performTextInput("test")
            compose.onNodeWithText("Test connection").performScrollTo().performClick()
            compose.onNodeWithText(
                "Cannot reach the recorder",
                substring = true,
            ).assertExists()
            compose.onNodeWithText("VPN route", substring = true).assertExists()
        } finally {
            core.close()
            root.deleteRecursively()
        }
    }
}
