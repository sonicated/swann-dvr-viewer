package io.github.sonicated.swanndvrviewer

import android.Manifest
import android.content.Context
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.os.Build
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class NetworkGateTest {
    @get:Rule
    val compose = createComposeRule()

    @Test
    fun actionRunsWithoutWifiOrEthernet() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val manager = context.getSystemService(ConnectivityManager::class.java)
        assertFalse(
            "Disable Wi-Fi and Ethernet before running this test",
            manager.allNetworks.any { network ->
                val capabilities = manager.getNetworkCapabilities(network)
                capabilities != null &&
                    (capabilities.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) ||
                        capabilities.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET))
            },
        )
        if (Build.VERSION.SDK_INT >= 37) {
            InstrumentationRegistry.getInstrumentation().uiAutomation.grantRuntimePermission(
                context.packageName,
                Manifest.permission.ACCESS_LOCAL_NETWORK,
            )
        }

        var actionInvoked = false
        var error: String? = null
        compose.setContent {
            MaterialTheme {
                val runNetworkAction = rememberNetworkGate { error = it }
                Button(onClick = { runNetworkAction { actionInvoked = true } }) {
                    Text("Connect")
                }
            }
        }

        compose.onNodeWithText("Connect").performClick()
        compose.waitForIdle()

        assertTrue("Connection action should not be blocked by transport type", actionInvoked)
        assertNull(error)
    }
}
