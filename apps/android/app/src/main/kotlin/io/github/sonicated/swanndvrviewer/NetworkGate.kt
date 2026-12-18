package io.github.sonicated.swanndvrviewer

import android.Manifest
import android.content.pm.PackageManager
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
    val permissionDenied = stringResource(R.string.local_network_permission_denied)
    var pending by remember { mutableStateOf<(() -> Unit)?>(null) }
    val launcher = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        val action = pending
        pending = null
        when {
            !granted -> onError(permissionDenied)
            else -> action?.invoke()
        }
    }
    return { action ->
        when {
            BuildConfig.FLAVOR == "demo" -> action()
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
