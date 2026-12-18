package io.github.sonicated.swanndvrviewer

import android.content.ClipData
import android.content.Intent
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Checkbox
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.ui.platform.LocalContext
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import androidx.core.content.FileProvider
import io.github.sonicated.swanndvrviewer.core.ConnectionReport
import io.github.sonicated.swanndvrviewer.core.CoreException
import io.github.sonicated.swanndvrviewer.core.PasswordSaved
import io.github.sonicated.swanndvrviewer.core.ProfileData
import kotlinx.coroutines.launch
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

@Composable
internal fun SettingsScreen(
    repository: CoreRepository,
    downloads: SafDownloadDestination,
    firstRun: Boolean,
    onAbout: () -> Unit,
    onDone: () -> Unit,
) {
    val initial = remember { repository.loadProfile() }
    var host by rememberSaveable { mutableStateOf(initial.host) }
    var username by rememberSaveable { mutableStateOf(initial.username) }
    var password by remember { mutableStateOf("") }
    var savePassword by rememberSaveable { mutableStateOf(initial.savePassword) }
    var httpPort by rememberSaveable { mutableStateOf(initial.httpPort.toString()) }
    var clientPort by rememberSaveable { mutableStateOf(initial.clientPort.toString()) }
    var rtspPort by rememberSaveable { mutableStateOf(initial.rtspPort.toString()) }
    var rtspPath by rememberSaveable { mutableStateOf(initial.rtspPathTemplate) }
    var timezone by rememberSaveable { mutableStateOf(initial.timezone) }
    var selected by rememberSaveable { mutableStateOf(initial.channels.map { it.selected }) }
    var names by rememberSaveable { mutableStateOf(initial.channels.map { it.name.orEmpty() }) }
    var advanced by rememberSaveable { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    var report by remember { mutableStateOf<ConnectionReport?>(null) }
    var saveWarning by remember { mutableStateOf<String?>(null) }
    var downloadFolder by remember { mutableStateOf(downloads.selectedFolderName()) }
    var folderError by remember { mutableStateOf<String?>(null) }
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    var shareError by remember { mutableStateOf<String?>(null) }
    val shareLogsLabel = stringResource(R.string.share_logs)
    val shareLogsFailed = stringResource(R.string.share_logs_failed, "%s")
    val selectDownloadFolder = rememberLauncherForActivityResult(
        ActivityResultContracts.OpenDocumentTree(),
    ) { uri ->
        if (uri != null) {
            try {
                downloads.rememberFolder(uri)
                downloadFolder = downloads.selectedFolderName()
                folderError = null
            } catch (e: Exception) {
                folderError = e.message ?: e.toString()
            }
        }
    }
    val networkGate = rememberNetworkGate { error = it }
    val invalidPort = stringResource(R.string.invalid_port)
    val selectCamera = stringResource(R.string.select_camera)

    fun draft(): ProfileData? {
        val http = httpPort.toUShortOrNull()?.takeIf { it > 0u }
        val client = clientPort.toUShortOrNull()?.takeIf { it > 0u }
        val rtsp = rtspPort.toUShortOrNull()?.takeIf { it > 0u }
        if (http == null || client == null || rtsp == null) {
            error = invalidPort
            return null
        }
        if (selected.none { it }) {
            error = selectCamera
            return null
        }
        return initial.copy(
            host = host,
            username = username,
            savePassword = savePassword,
            httpPort = http,
            clientPort = client,
            rtspPort = rtsp,
            rtspPathTemplate = rtspPath,
            timezone = timezone,
            channels = initial.channels.mapIndexed { index, channel ->
                channel.copy(selected = selected[index], name = names[index].trim().ifEmpty { null })
            },
        )
    }

    Column(
        modifier = Modifier.fillMaxSize().imePadding().verticalScroll(rememberScrollState()),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Text(stringResource(if (firstRun) R.string.setup else R.string.settings))
        TextButton(onClick = onAbout) { Text(stringResource(R.string.about)) }
        Button(onClick = {
            shareError = null
            scope.launch {
                try {
                    val archive = withContext(Dispatchers.IO) { createLogArchive(context) }
                    val uri = FileProvider.getUriForFile(
                        context,
                        "${BuildConfig.APPLICATION_ID}.fileprovider",
                        archive,
                    )
                    val sendIntent = Intent(Intent.ACTION_SEND).apply {
                        type = "application/zip"
                        putExtra(Intent.EXTRA_STREAM, uri)
                        clipData = ClipData.newUri(context.contentResolver, archive.name, uri)
                        addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                    }
                    context.startActivity(
                        Intent.createChooser(sendIntent, shareLogsLabel),
                    )
                } catch (e: Exception) {
                    shareError = shareLogsFailed.format(e.message ?: e.toString())
                }
            }
        }) { Text(stringResource(R.string.share_logs)) }
        shareError?.let { Text(it) }
        if (firstRun) Text(stringResource(R.string.setup_description))
        Text(stringResource(R.string.download_folder))
        Text(downloadFolder ?: stringResource(R.string.no_download_folder))
        Button(onClick = { selectDownloadFolder.launch(downloads.selectedFolder()) }) {
            Text(stringResource(R.string.choose_download_folder))
        }
        folderError?.let { Text(stringResource(R.string.download_folder_error, it)) }
        OutlinedTextField(host, { host = it; report = null }, label = { Text(stringResource(R.string.recorder_address)) }, modifier = Modifier.fillMaxWidth(), enabled = !busy, singleLine = true)
        OutlinedTextField(username, { username = it; report = null }, label = { Text(stringResource(R.string.username)) }, modifier = Modifier.fillMaxWidth(), enabled = !busy, singleLine = true)
        OutlinedTextField(
            password,
            { password = it; report = null },
            label = { Text(stringResource(R.string.password)) },
            modifier = Modifier.fillMaxWidth(),
            enabled = !busy,
            singleLine = true,
            visualTransformation = PasswordVisualTransformation(),
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password),
        )
        Row(verticalAlignment = Alignment.CenterVertically) {
            Switch(savePassword, { savePassword = it; report = null }, enabled = !busy)
            Text(stringResource(R.string.save_password))
        }
        TextButton(onClick = { advanced = !advanced }) { Text(stringResource(R.string.advanced)) }
        if (advanced) {
            PortField(httpPort, { httpPort = it; report = null }, stringResource(R.string.http_port), !busy)
            PortField(clientPort, { clientPort = it; report = null }, stringResource(R.string.client_port), !busy)
            PortField(rtspPort, { rtspPort = it; report = null }, stringResource(R.string.rtsp_port), !busy)
            OutlinedTextField(rtspPath, { rtspPath = it; report = null }, label = { Text(stringResource(R.string.rtsp_path_template)) }, supportingText = { Text(stringResource(R.string.rtsp_path_hint)) }, modifier = Modifier.fillMaxWidth(), enabled = !busy, singleLine = true)
            OutlinedTextField(timezone, { timezone = it; report = null }, label = { Text(stringResource(R.string.timezone)) }, modifier = Modifier.fillMaxWidth(), enabled = !busy, singleLine = true)
        }
        Text(stringResource(R.string.cameras))
        initial.channels.forEachIndexed { index, channel ->
            Row(verticalAlignment = Alignment.CenterVertically) {
                Checkbox(selected[index], {
                    selected = selected.toMutableList().also { values -> values[index] = it }
                    report = null
                }, enabled = !busy)
                Column(Modifier.weight(1f)) {
                    val camera = report?.recorder?.cameras?.find { it.id == channel.id }
                    Text(camera?.name ?: stringResource(R.string.camera_label, channel.id.toInt()))
                    if (camera?.available == false) Text(stringResource(R.string.camera_unavailable))
                    OutlinedTextField(
                        names[index],
                        {
                            names = names.toMutableList().also { values -> values[index] = it }
                            report = null
                        },
                        label = { Text(stringResource(R.string.camera_name, channel.id.toInt())) },
                        modifier = Modifier.fillMaxWidth(),
                        enabled = !busy,
                        singleLine = true,
                    )
                }
            }
        }
        report?.let {
            it.recorder.model?.let { model -> Text(stringResource(R.string.recorder_identity, model)) }
            it.recorder.firmware?.let { firmware -> Text(stringResource(R.string.recorder_firmware, firmware)) }
            Text(stringResource(R.string.live_result, it.live.text))
            Text(stringResource(R.string.search_result, it.search.text))
            Text(stringResource(R.string.replay_result, it.replay.text))
        }
        error?.let { Text(it) }
        Button(enabled = !busy, onClick = {
            val profile = draft() ?: return@Button
            error = null
            report = null
            networkGate {
                busy = true
                scope.launch {
                    try {
                        report = repository.testConnection(profile, password.ifEmpty { null })
                    } catch (e: CoreException) {
                        error = coreErrorMessage(context, e)
                    } finally {
                        busy = false
                    }
                }
            }
        }) { Text(stringResource(R.string.test_connection)) }
        Button(enabled = !busy, onClick = {
            val profile = draft() ?: return@Button
            error = null
            networkGate {
                try {
                    repository.saveProfile(profile)
                } catch (e: CoreException) {
                    error = coreErrorMessage(context, e)
                    return@networkGate
                }
                val entered = password.ifEmpty { null }
                password = ""
                busy = true
                scope.launch {
                    try {
                        val result = repository.connect(entered)
                        val saved = result.password
                        if (saved is PasswordSaved.NotStored) saveWarning = saved.reason else onDone()
                    } catch (e: CoreException) {
                        error = coreErrorMessage(context, e)
                    } finally {
                        busy = false
                    }
                }
            }
        }) { Text(stringResource(R.string.save_and_connect)) }
        if (!firstRun) {
            TextButton(enabled = !busy, onClick = onDone) { Text(stringResource(R.string.cancel)) }
        }
    }
    saveWarning?.let { warning ->
        AlertDialog(
            onDismissRequest = onDone,
            title = { Text(stringResource(R.string.save_password)) },
            text = { Text(stringResource(R.string.password_not_saved, warning)) },
            confirmButton = { TextButton(onClick = onDone) { Text(stringResource(R.string.ok)) } },
        )
    }
}

@Composable
private fun PortField(value: String, onChange: (String) -> Unit, label: String, enabled: Boolean) {
    OutlinedTextField(
        value,
        onChange,
        label = { Text(label) },
        modifier = Modifier.fillMaxWidth(),
        enabled = enabled,
        singleLine = true,
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
    )
}
