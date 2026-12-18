package io.github.sonicated.swanndvrviewer

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.ui.platform.LocalContext
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import io.github.sonicated.swanndvrviewer.core.CoreException
import io.github.sonicated.swanndvrviewer.core.PasswordSaved
import kotlinx.coroutines.launch

@Composable
internal fun PasswordRecoveryDialog(repository: CoreRepository, reason: String?, onDismiss: () -> Unit) {
    var password by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    var message by remember { mutableStateOf<String?>(null) }
    var networkError by remember { mutableStateOf(false) }
    var connected by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    val networkGate = rememberNetworkGate { message = it; networkError = true }

    AlertDialog(
        onDismissRequest = { if (!busy) onDismiss() },
        title = { Text(stringResource(if (reason == null) R.string.password_required else R.string.saved_password_unavailable)) },
        text = {
            Column {
                Text(stringResource(if (reason == null) R.string.password_explanation else R.string.saved_password_explanation))
                reason?.let { Text(it) }
                if (!connected) {
                    OutlinedTextField(
                        value = password,
                        onValueChange = { password = it },
                        label = { Text(stringResource(R.string.password)) },
                        enabled = !busy,
                        visualTransformation = PasswordVisualTransformation(),
                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password),
                    )
                }
                message?.let {
                    Text(if (networkError) it else stringResource(if (connected) R.string.password_not_saved else R.string.connection_failed, it))
                }
            }
        },
        confirmButton = {
            TextButton(
                enabled = !busy,
                onClick = {
                    if (connected) {
                        onDismiss()
                    } else {
                        networkGate {
                            val entered = password
                            password = ""
                            busy = true
                            message = null
                            networkError = false
                            scope.launch {
                                try {
                                    val result = repository.connect(entered)
                                    val saved = result.password
                                    if (saved is PasswordSaved.NotStored) {
                                        message = saved.reason
                                        connected = true
                                    } else {
                                        onDismiss()
                                    }
                                } catch (e: CoreException) {
                                    message = coreErrorMessage(context, e)
                                    networkError = true
                                } finally {
                                    busy = false
                                }
                            }
                        }
                    }
                },
            ) {
                Text(stringResource(if (connected) R.string.ok else R.string.connect))
            }
        },
        dismissButton = {
            if (!connected) {
                TextButton(enabled = !busy, onClick = onDismiss) {
                    Text(stringResource(R.string.cancel))
                }
            }
        },
    )
}
