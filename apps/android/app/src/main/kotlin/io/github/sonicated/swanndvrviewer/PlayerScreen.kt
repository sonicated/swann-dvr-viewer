package io.github.sonicated.swanndvrviewer

import android.app.Activity
import android.content.res.Configuration
import android.view.Surface
import android.view.SurfaceHolder
import android.view.SurfaceView
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Button
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Slider
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import io.github.sonicated.swanndvrviewer.core.DownloadFormat
import io.github.sonicated.swanndvrviewer.core.PlaybackState

@Composable
internal fun PlayerScreen(
    model: PlaybackViewModel,
    onBack: () -> Unit,
    onDownload: (String, DownloadFormat) -> Unit,
) {
    val state by model.state.collectAsState()
    var format by rememberSaveable { mutableStateOf(DownloadFormat.MP4) }
    var formatMenuExpanded by remember { mutableStateOf(false) }
    var fullscreenOverride by rememberSaveable { mutableStateOf<Boolean?>(null) }
    val configuration = LocalConfiguration.current
    val context = LocalContext.current
    val activity = context as? Activity
    var sliderValue by remember { mutableFloatStateOf(0f) }
    var isSeeking by remember { mutableStateOf(false) }
    val fullscreen = fullscreenOverride
        ?: (configuration.orientation == Configuration.ORIENTATION_LANDSCAPE)
    val playbackProgress = if (state.durationMs == 0uL) {
        0f
    } else {
        (state.positionMs.toDouble() / state.durationMs.toDouble()).toFloat().coerceIn(0f, 1f)
    }

    LaunchedEffect(configuration.orientation) {
        fullscreenOverride = null
    }
    LaunchedEffect(playbackProgress, isSeeking) {
        if (!isSeeking) sliderValue = playbackProgress
    }
    BackHandler {
        if (fullscreen) {
            fullscreenOverride = false
        } else {
            onBack()
        }
    }
    DisposableEffect(activity, fullscreen) {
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

    Box(
        modifier = Modifier.fillMaxSize().background(Color.Black),
    ) {
        AndroidView(
            modifier = Modifier.fillMaxSize(),
            factory = { viewContext ->
                SurfaceView(viewContext).also { view ->
                    view.holder.addCallback(object : SurfaceHolder.Callback {
                        override fun surfaceCreated(holder: SurfaceHolder) {
                            model.attachSurface(holder.surface)
                        }

                        override fun surfaceChanged(
                            holder: SurfaceHolder,
                            format: Int,
                            width: Int,
                            height: Int,
                        ) = Unit

                        override fun surfaceDestroyed(holder: SurfaceHolder) {
                            model.detachSurface(holder.surface)
                        }
                    })
                }
            },
        )
        val playbackMessage = when (val playbackState = state.playbackState) {
            PlaybackState.Opening -> stringResource(R.string.playback_opening)
            PlaybackState.Stopped,
            PlaybackState.Ended,
            PlaybackState.Paused,
            PlaybackState.Playing -> ""
            is PlaybackState.Failed -> if (state.error == null) playbackState.message else ""
        }
        if (playbackMessage.isNotEmpty()) {
            Text(
                playbackMessage,
                modifier = Modifier.align(Alignment.Center),
                color = Color.White,
            )
        }
        state.error?.let { error ->
            Text(
                coreErrorMessage(error),
                modifier = Modifier.align(Alignment.Center),
                color = MaterialTheme.colorScheme.error,
            )
        }

        if (!fullscreen) {
            Column(
                modifier = Modifier.fillMaxSize(),
                verticalArrangement = Arrangement.SpaceBetween,
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth()
                        .background(MaterialTheme.colorScheme.surface.copy(alpha = 0.92f))
                        .padding(horizontal = 8.dp, vertical = 4.dp),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    TextButton(onClick = onBack) { Text(stringResource(R.string.back)) }
                    Column(Modifier.weight(1f)) {
                        Text(state.recording?.camera.orEmpty(), maxLines = 1)
                        Text(
                            state.recording?.let {
                                "${it.startText} · ${it.kindText} · ${stringResource(R.string.recorded_badge)}"
                            }.orEmpty(),
                            maxLines = 1,
                            style = MaterialTheme.typography.labelSmall,
                        )
                    }
                    TextButton(onClick = { fullscreenOverride = true }) {
                        Text(stringResource(R.string.fullscreen))
                    }
                }

                Column(
                    modifier = Modifier.fillMaxWidth()
                        .background(MaterialTheme.colorScheme.surface.copy(alpha = 0.92f))
                        .padding(horizontal = 8.dp, vertical = 4.dp),
                ) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text(formatMillis(state.positionMs))
                        Slider(
                            value = sliderValue,
                            onValueChange = { value ->
                                isSeeking = true
                                sliderValue = value
                            },
                            onValueChangeFinished = {
                                if (state.durationMs > 0uL) {
                                    model.seek((state.durationMs.toDouble() * sliderValue).toULong())
                                }
                                isSeeking = false
                            },
                            modifier = Modifier.weight(1f),
                            enabled = state.durationMs > 0uL && state.seekUnavailable == null,
                        )
                        Text(formatMillis(state.durationMs))
                    }
                    state.seekUnavailable?.let { Text(it, style = MaterialTheme.typography.bodySmall) }
                    FlowRow(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(4.dp),
                        verticalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        TextButton(
                            onClick = model::previous,
                            enabled = state.previousAvailable,
                        ) { Text(stringResource(R.string.previous)) }
                        Button(
                            onClick = model::playPause,
                            enabled = state.playbackState != PlaybackState.Opening,
                        ) {
                            Text(
                                stringResource(
                                    if (state.playbackState == PlaybackState.Playing) {
                                        R.string.pause
                                    } else {
                                        R.string.play
                                    },
                                ),
                            )
                        }
                        TextButton(onClick = model::stop) { Text(stringResource(R.string.stop)) }
                        TextButton(
                            onClick = model::next,
                            enabled = state.nextAvailable,
                        ) { Text(stringResource(R.string.next)) }
                        androidx.compose.foundation.layout.Box {
                            TextButton(onClick = { formatMenuExpanded = true }) {
                                Text(stringResource(downloadFormatLabel(format)))
                            }
                            DropdownMenu(
                                expanded = formatMenuExpanded,
                                onDismissRequest = { formatMenuExpanded = false },
                            ) {
                                listOf(DownloadFormat.MP4, DownloadFormat.ORIGINAL).forEach {
                                    DropdownMenuItem(
                                        text = { Text(stringResource(downloadFormatLabel(it))) },
                                        onClick = {
                                            format = it
                                            formatMenuExpanded = false
                                        },
                                    )
                                }
                            }
                        }
                        TextButton(
                            onClick = {
                                state.recording?.let { onDownload(it.id, format) }
                            },
                            enabled = state.recording != null,
                        ) { Text(stringResource(R.string.download)) }
                    }
                    (state.playbackState as? PlaybackState.Failed)?.let { failed ->
                        if (failed.retry) {
                            TextButton(onClick = model::retry) {
                                Text(stringResource(R.string.retry))
                            }
                        }
                    }
                }
            }
        }
    }
}

private fun downloadFormatLabel(format: DownloadFormat): Int = when (format) {
    DownloadFormat.MP4 -> R.string.format_mp4
    DownloadFormat.ORIGINAL -> R.string.format_original
}

private fun formatMillis(millis: ULong): String {
    val seconds = (millis / 1_000uL).toLong()
    val hours = seconds / 3_600
    val minutes = (seconds % 3_600) / 60
    val remainder = seconds % 60
    return if (hours > 0) {
        "%d:%02d:%02d".format(hours, minutes, remainder)
    } else {
        "%d:%02d".format(minutes, remainder)
    }
}
