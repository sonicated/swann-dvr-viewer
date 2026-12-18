package io.github.sonicated.swanndvrviewer

import android.webkit.WebResourceRequest
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.Button
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.viewinterop.AndroidView

@Composable
fun AboutScreen(onBack: () -> Unit) {
    var document by rememberSaveable { mutableStateOf<String?>(null) }
    val back = {
        if (document == null) onBack() else document = null
    }
    BackHandler(onBack = back)

    Column(Modifier.fillMaxSize()) {
        Row {
            TextButton(onClick = back) { Text(stringResource(R.string.back)) }
            Text(stringResource(R.string.about))
        }
        if (document == null) {
            Column(Modifier.verticalScroll(rememberScrollState())) {
                Text(stringResource(R.string.version, BuildConfig.VERSION_NAME))
                Button(onClick = { document = "NOTICE.md" }) {
                    Text(stringResource(R.string.notices))
                }
                Button(onClick = { document = "LICENSE-MIT" }) {
                    Text(stringResource(R.string.project_mit_license))
                }
                Button(onClick = { document = "LICENSE-APACHE" }) {
                    Text(stringResource(R.string.project_apache_license))
                }
                Button(onClick = { document = "rust-licenses.html" }) {
                    Text(stringResource(R.string.rust_licenses))
                }
                Button(onClick = { document = "android-licenses.html" }) {
                    Text(stringResource(R.string.android_licenses))
                }
                Button(onClick = { document = "ndk-licenses.txt" }) {
                    Text(stringResource(R.string.ndk_licenses))
                }
            }
        } else if (document?.endsWith(".html") == false && document?.endsWith(".txt") == false) {
            val context = LocalContext.current
            val text = remember(document) {
                context.assets.open(requireNotNull(document)).bufferedReader().use { it.readText() }
            }
            Text(text, Modifier.verticalScroll(rememberScrollState()))
        } else {
            val assetUrl = "file:///android_asset/$document"
            AndroidView(
                modifier = Modifier.weight(1f),
                factory = { context ->
                    WebView(context).apply {
                        settings.allowFileAccess = true
                        settings.blockNetworkLoads = true
                        webViewClient = object : WebViewClient() {
                            override fun shouldOverrideUrlLoading(
                                view: WebView,
                                request: WebResourceRequest,
                            ): Boolean = request.url.toString().substringBefore('#') != assetUrl
                        }
                    }
                },
                update = { it.loadUrl(assetUrl) },
            )
        }
    }
}
