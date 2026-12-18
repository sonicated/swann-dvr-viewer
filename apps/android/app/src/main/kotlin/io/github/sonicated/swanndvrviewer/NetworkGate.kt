package io.github.sonicated.swanndvrviewer

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.os.Build
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.core.content.ContextCompat

@Composable
internal fun rememberNetworkGate(onError: (String) -> Unit): (() -> Unit) -> Unit {
    val context = LocalContext.current
    val unreachable = stringResource(R.string.local_network_unreachable)
    val permissionDenied = stringResource(R.string.local_network_permission_denied)
    var pending by remember { mutableStateOf<(() -> Unit)?>(null) }
    val launcher = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        val action = pending
        pending = null
        when {
            !granted -> onError(permissionDenied)
            !hasLocalNetwork(context) -> onError(unreachable)
            else -> action?.invoke()
        }
    }
    return { action ->
        when {
            BuildConfig.FLAVOR == "demo" -> action()
            !hasLocalNetwork(context) -> onError(unreachable)
            Build.VERSION.SDK_INT >= 37 &&
                ContextCompat.checkSelfPermission(context, Manifest.permission.ACCESS_LOCAL_NETWORK) !=
                PackageManager.PERMISSION_GRANTED -> {
                pending = action
                launcher.launch(Manifest.permission.ACCESS_LOCAL_NETWORK)
            }
            else -> action()
        }
    }
}

private fun hasLocalNetwork(context: Context): Boolean {
    val manager = context.getSystemService(ConnectivityManager::class.java)
    return manager.allNetworks.any { network ->
        val capabilities = manager.getNetworkCapabilities(network)
        capabilities != null &&
            (capabilities.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) ||
                capabilities.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET))
    }
}
