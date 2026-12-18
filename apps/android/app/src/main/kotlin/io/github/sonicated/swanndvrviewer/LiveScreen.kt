package io.github.sonicated.swanndvrviewer

import android.app.Activity
import android.content.res.Configuration
import android.view.Surface
import android.view.SurfaceHolder
import android.view.SurfaceView
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import io.github.sonicated.swanndvrviewer.core.ProfileData

private data class LiveCamera(val id: UByte, val name: String)

private enum class LiveGridPreset(
    val columns: Int,
    val limit: Int,
    val label: Int,
) {
    OneByOne(1, 1, R.string.grid_1x1),
    TwoByTwo(2, 4, R.string.grid_2x2),
    ThreeByThree(3, 9, R.string.grid_3x3),
    FourByTwo(4, 8, R.string.grid_4x2),
}

@Composable
internal fun LiveScreen(
    profile: ProfileData,
    model: LiveViewModel,
    expanded: Boolean,
    onSettings: () -> Unit,
    onAbout: () -> Unit,
    onFullscreenChange: (Boolean) -> Unit,
) {
    val cameras = remember(profile.channels) {
        profile.channels.filter { it.selected }.map {
            LiveCamera(it.id, it.name.orEmpty())
        }
    }
    var enlargedChannel by rememberSaveable { mutableIntStateOf(0) }
    var selectedPreset by rememberSaveable { mutableStateOf(LiveGridPreset.TwoByTwo) }
    val updates by model.updates.collectAsState()
    val surfaceErrors by model.surfaceErrors.collectAsState()
    val foreground by model.foreground.collectAsState()
    val foregroundEpoch by model.foregroundEpoch.collectAsState()
    val connectionEpoch by model.connectionEpoch.collectAsState()
    val configuration = LocalConfiguration.current
    val context = LocalContext.current
    val fullscreen = enlargedChannel != 0 &&
        configuration.orientation == Configuration.ORIENTATION_LANDSCAPE
    val enlarged = enlargedChannel.takeIf { it != 0 }?.toUByte()

    BackHandler(enabled = enlarged != null) {
        enlargedChannel = 0
    }
    LaunchedEffect(fullscreen) {
        onFullscreenChange(fullscreen)
    }
    DisposableEffect(fullscreen) {
        val activity = context as? Activity
        if (activity != null) {
            val controller = WindowCompat.getInsetsController(activity.window, activity.window.decorView)
            if (fullscreen) {
                controller.systemBarsBehavior =
                    WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
                controller.hide(WindowInsetsCompat.Type.systemBars())
            } else {
                controller.show(WindowInsetsCompat.Type.systemBars())
            }
            onDispose { controller.show(WindowInsetsCompat.Type.systemBars()) }
        } else {
            onDispose {}
        }
    }

    val visibleCameras = if (enlarged != null) {
        cameras.filter { it.id == enlarged }
    } else if (expanded) {
        cameras.take(selectedPreset.limit)
    } else {
        cameras
    }
    LaunchedEffect(visibleCameras, enlarged, foreground, foregroundEpoch, connectionEpoch) {
        if (foreground) {
            model.show(visibleCameras.map { it.id }, enlarged)
        } else {
            model.hide()
        }
    }

    BoxWithConstraints(Modifier.fillMaxSize()) {
        val columns = when {
            enlarged != null -> 1
            expanded -> selectedPreset.columns
            maxWidth >= 360.dp -> 2
            else -> 1
        }
        Column(Modifier.fillMaxSize()) {
            if (!fullscreen) {
                Row(
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 4.dp),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column {
                        Text(stringResource(R.string.app_name), style = MaterialTheme.typography.titleMedium)
                        Text(stringResource(R.string.live_view))
                    }
                    Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                        Button(onClick = onSettings) { Text(stringResource(R.string.settings)) }
                        Button(onClick = onAbout) { Text(stringResource(R.string.about)) }
                    }
                }
                if (expanded && enlarged == null) {
                    Row(
                        modifier = Modifier.fillMaxWidth().padding(horizontal = 4.dp),
                        horizontalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        LiveGridPreset.entries.forEach { preset ->
                            Button(
                                onClick = { selectedPreset = preset },
                                modifier = Modifier.weight(1f),
                            ) {
                                Text(
                                    stringResource(preset.label),
                                    maxLines = 1,
                                )
                            }
                        }
                    }
                }
            }
            if (visibleCameras.isEmpty()) {
                Text(stringResource(R.string.no_selected_cameras), Modifier.padding(16.dp))
            } else if (enlarged != null) {
                Box(
                    modifier = Modifier.weight(1f).fillMaxWidth(),
                    contentAlignment = Alignment.Center,
                ) {
                    val camera = visibleCameras.single()
                    key(camera.id, foregroundEpoch) {
                        LiveCameraTile(
                            camera = camera,
                            update = updates[camera.id],
                            surfaceError = surfaceErrors[camera.id],
                            onClick = {},
                            onSurfaceCreated = { model.attachSurface(camera.id, true, it) },
                            onSurfaceDestroyed = { model.detachSurface(camera.id, true, it) },
                        )
                    }
                }
            } else {
                LazyVerticalGrid(
                    columns = GridCells.Fixed(columns),
                    modifier = Modifier.weight(1f).fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    items(
                        items = visibleCameras,
                        key = { "${it.id}:$foregroundEpoch" },
                    ) { camera ->
                        LiveCameraTile(
                            camera = camera,
                            update = updates[camera.id],
                            surfaceError = surfaceErrors[camera.id],
                            onClick = { enlargedChannel = camera.id.toInt() },
                            onSurfaceCreated = { model.attachSurface(camera.id, false, it) },
                            onSurfaceDestroyed = { model.detachSurface(camera.id, false, it) },
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun LiveCameraTile(
    camera: LiveCamera,
    update: io.github.sonicated.swanndvrviewer.core.TileUpdate?,
    surfaceError: CoreErrorPresentation?,
    onClick: () -> Unit,
    onSurfaceCreated: (Surface) -> Unit,
    onSurfaceDestroyed: (Surface) -> Unit,
) {
    Box(
        modifier = Modifier
            .aspectRatio(16f / 9f)
            .testTag("live-tile-${camera.id}")
            .clickable(onClick = onClick),
    ) {
        AndroidView(
            modifier = Modifier.fillMaxSize(),
            factory = { context ->
                SurfaceView(context).also { view ->
                    view.setOnClickListener { onClick() }
                    view.holder.addCallback(object : SurfaceHolder.Callback {
                        override fun surfaceCreated(holder: SurfaceHolder) {
                            onSurfaceCreated(holder.surface)
                        }

                        override fun surfaceChanged(
                            holder: SurfaceHolder,
                            format: Int,
                            width: Int,
                            height: Int,
                        ) = Unit

                        override fun surfaceDestroyed(holder: SurfaceHolder) {
                            onSurfaceDestroyed(holder.surface)
                        }
                    })
                }
            },
        )
        Column(
            modifier = Modifier.align(Alignment.TopStart).padding(8.dp),
        ) {
            Text(camera.name.ifBlank { stringResource(R.string.camera_label, camera.id.toInt()) })
            if (surfaceError != null) {
                CoreErrorText(surfaceError)
            } else {
                Text(
                    if (update?.live == true) {
                        stringResource(R.string.live_indicator)
                    } else {
                        update?.text ?: stringResource(R.string.tile_connecting)
                    },
                    color = if (update?.live == true) {
                        MaterialTheme.colorScheme.primary
                    } else {
                        MaterialTheme.colorScheme.onSurface
                    },
                )
            }
        }
    }
}
