package io.github.sonicated.swanndvrviewer

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.NavigationRail
import androidx.compose.material3.NavigationRailItem
import androidx.compose.material3.Scaffold
import androidx.compose.material3.ScaffoldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.windowsizeclass.ExperimentalMaterial3WindowSizeClassApi
import androidx.compose.material3.windowsizeclass.WindowSizeClass
import androidx.compose.material3.windowsizeclass.WindowWidthSizeClass
import androidx.compose.material3.windowsizeclass.calculateWindowSizeClass
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.platform.testTag
import androidx.lifecycle.viewmodel.compose.viewModel
import io.github.sonicated.swanndvrviewer.core.DownloadFormat
import io.github.sonicated.swanndvrviewer.core.PasswordStatus
import java.io.File

class MainActivity : ComponentActivity() {
    internal lateinit var repository: CoreRepository
        private set
    private var pendingDownload: Pair<String, DownloadFormat>? = null
    private val notificationPermission =
        registerForActivityResult(ActivityResultContracts.RequestPermission()) {
            startPendingDownload()
        }

    internal fun startDownload(recordingId: String, format: DownloadFormat) {
        pendingDownload = recordingId to format
        val requested = getSharedPreferences(NOTIFICATION_PREFS, Context.MODE_PRIVATE)
            .getBoolean(NOTIFICATION_PERMISSION_REQUESTED, false)
        if (
            Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) !=
            PackageManager.PERMISSION_GRANTED &&
            !requested
        ) {
            getSharedPreferences(NOTIFICATION_PREFS, Context.MODE_PRIVATE)
                .edit()
                .putBoolean(NOTIFICATION_PERMISSION_REQUESTED, true)
                .apply()
            notificationPermission.launch(Manifest.permission.POST_NOTIFICATIONS)
        } else {
            startPendingDownload()
        }
    }

    private fun startPendingDownload() {
        val (recordingId, format) = pendingDownload ?: return
        pendingDownload = null
        DownloadService.enqueue(this, recordingId, format)
    }

    @OptIn(ExperimentalMaterial3WindowSizeClassApi::class)
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        repository = (application as ViewerApplication).container.repository
        val passwordStatus = repository.passwordStatus()
        enableEdgeToEdge()
        setContent {
            val windowSizeClass = calculateWindowSizeClass(this@MainActivity)
            ViewerApp(
                repository,
                passwordStatus,
                File(filesDir, "profile.json").isFile,
                (application as ViewerApplication).container.downloads,
                windowSizeClass,
                onDownload = { recordingId, format -> startDownload(recordingId, format) },
            )
        }
    }

    private companion object {
        const val NOTIFICATION_PREFS = "download_notifications"
        const val NOTIFICATION_PERMISSION_REQUESTED = "permission_requested"
    }
}

@Composable
internal fun ViewerApp(
    repository: CoreRepository,
    passwordStatus: PasswordStatus,
    hasProfile: Boolean,
    downloads: SafDownloadDestination,
    windowSizeClass: WindowSizeClass? = null,
    onDownload: (String, DownloadFormat) -> Unit = { _, _ -> },
) {
    var showingAbout by rememberSaveable { mutableStateOf(false) }
    var firstRun by rememberSaveable { mutableStateOf(!hasProfile) }
    var showingSettings by rememberSaveable { mutableStateOf(firstRun) }
    var selectedTab by rememberSaveable { mutableStateOf(ViewerTab.Live) }
    var fullscreen by rememberSaveable { mutableStateOf(false) }
    var selectedRecordingId by rememberSaveable { mutableStateOf<String?>(null) }
    var profile by remember(repository) { mutableStateOf(repository.loadProfile()) }
    val liveViewModel: LiveViewModel = viewModel(
        factory = remember(repository) { LiveViewModel.Factory(repository) },
    )
    val recordingsViewModel: RecordingsViewModel = viewModel(
        factory = remember(repository) { RecordingsViewModel.Factory(repository) },
    )
    val playbackViewModel: PlaybackViewModel = viewModel(
        factory = remember(repository) { PlaybackViewModel.Factory(repository) },
    )
    var recoveryReason by rememberSaveable {
        mutableStateOf((passwordStatus as? PasswordStatus.Needed)?.reason)
    }
    var showingPasswordPrompt by rememberSaveable {
        mutableStateOf(
            passwordStatus is PasswordStatus.Needed &&
                (passwordStatus.reason != null || (hasProfile && BuildConfig.FLAVOR != "demo")),
        )
    }
    BackHandler(enabled = !showingAbout && !firstRun && showingSettings) {
        showingSettings = false
    }
    val liveViewActive = selectedRecordingId == null &&
        !showingAbout && !showingSettings && selectedTab == ViewerTab.Live
    LaunchedEffect(liveViewActive) {
        if (!liveViewActive) {
            fullscreen = false
            liveViewModel.hide()
        }
    }
    MaterialTheme {
        Surface(Modifier.fillMaxSize().safeDrawingPadding()) {
            if (showingAbout) {
                AboutScreen(onBack = { showingAbout = false })
            } else if (showingSettings) {
                SettingsScreen(
                    repository = repository,
                    downloads = downloads,
                    firstRun = firstRun,
                    onAbout = { showingAbout = true },
                    onDone = {
                        profile = repository.loadProfile()
                        firstRun = false
                        showingSettings = false
                        showingPasswordPrompt = false
                        recoveryReason = null
                    },
                )
            } else if (selectedRecordingId != null) {
                PlayerScreen(
                    model = playbackViewModel,
                    onBack = {
                        playbackViewModel.close()
                        selectedRecordingId = null
                    },
                    onDownload = onDownload,
                )
            } else {
                AdaptiveNavigationScaffold(
                    selectedTab = selectedTab,
                    expanded = windowSizeClass?.widthSizeClass?.let {
                        it != WindowWidthSizeClass.Compact
                    } ?: false,
                    onTabSelected = { selectedTab = it },
                    navigationVisible = !fullscreen,
                ) {
                    if (selectedTab == ViewerTab.Live) {
                        LiveScreen(
                            profile = profile,
                            model = liveViewModel,
                            expanded = windowSizeClass?.widthSizeClass?.let {
                                it != WindowWidthSizeClass.Compact
                            } ?: false,
                            onSettings = { showingSettings = true },
                            onAbout = { showingAbout = true },
                            onFullscreenChange = { fullscreen = it },
                        )
                    } else {
                        RecordingsScreen(
                            profile = profile,
                            model = recordingsViewModel,
                            onSettings = { showingSettings = true },
                            onAbout = { showingAbout = true },
                            onRecordingSelected = { recording ->
                                selectedRecordingId = recording.id
                                playbackViewModel.open(
                                    recording,
                                    recordingsViewModel.state.value.rows,
                                )
                            },
                        )
                    }
                }
                if (showingPasswordPrompt) {
                    PasswordRecoveryDialog(repository, recoveryReason) {
                        showingPasswordPrompt = false
                        recoveryReason = null
                    }
                }
            }
        }
    }
}

internal enum class ViewerTab(val label: Int) {
    Live(R.string.live_view),
    Recordings(R.string.recordings),
}

@Composable
internal fun AdaptiveNavigationScaffold(
    selectedTab: ViewerTab,
    expanded: Boolean,
    onTabSelected: (ViewerTab) -> Unit,
    navigationVisible: Boolean = true,
    content: @Composable () -> Unit,
) {
    Row(Modifier.fillMaxSize()) {
        if (navigationVisible && expanded) {
            NavigationRail(Modifier.testTag("viewer-navigation-rail")) {
                ViewerTab.entries.forEach { tab ->
                    NavigationRailItem(
                        selected = selectedTab == tab,
                        onClick = { onTabSelected(tab) },
                        icon = { Text(tab.name.first().toString()) },
                        label = { Text(stringResource(tab.label)) },
                    )
                }
            }
        }
        Scaffold(
            modifier = Modifier.weight(1f).fillMaxHeight(),
            contentWindowInsets = if (navigationVisible) {
                ScaffoldDefaults.contentWindowInsets
            } else {
                WindowInsets(0, 0, 0, 0)
            },
            bottomBar = {
                if (navigationVisible && !expanded) {
                    NavigationBar(Modifier.testTag("viewer-navigation-bar")) {
                        ViewerTab.entries.forEach { tab ->
                            NavigationBarItem(
                                selected = selectedTab == tab,
                                onClick = { onTabSelected(tab) },
                                icon = { Text(tab.name.first().toString()) },
                                label = { Text(stringResource(tab.label)) },
                            )
                        }
                    }
                }
            },
        ) { padding ->
            Box(Modifier.fillMaxSize().padding(padding)) { content() }
        }
    }
}
