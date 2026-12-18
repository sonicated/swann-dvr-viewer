package io.github.sonicated.swanndvrviewer

import android.content.Context
import androidx.annotation.StringRes
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.res.stringResource
import io.github.sonicated.swanndvrviewer.core.CoreException

internal data class CoreErrorPresentation(
    @StringRes val resourceId: Int,
    val arguments: List<String> = emptyList(),
    val retryable: Boolean = false,
)

internal fun coreErrorPresentation(error: CoreException): CoreErrorPresentation = when (error) {
    is CoreException.InvalidCredentials ->
        CoreErrorPresentation(R.string.error_invalid_credentials)
    is CoreException.PermissionDenied ->
        CoreErrorPresentation(R.string.error_permission_denied, listOf(error.what))
    is CoreException.Unreachable ->
        CoreErrorPresentation(R.string.error_unreachable, listOf(error.reason), retryable = true)
    is CoreException.UnsupportedFirmware ->
        CoreErrorPresentation(R.string.error_unsupported_firmware, listOf(error.firmware))
    is CoreException.Unsupported ->
        CoreErrorPresentation(R.string.error_unsupported, listOf(error.what))
    is CoreException.RecordingUnavailable ->
        CoreErrorPresentation(R.string.error_recording_unavailable)
    is CoreException.Timeout ->
        CoreErrorPresentation(R.string.error_timeout, listOf(error.what), retryable = true)
    is CoreException.Cancelled ->
        CoreErrorPresentation(R.string.error_cancelled)
    is CoreException.Protocol ->
        CoreErrorPresentation(R.string.error_protocol, listOf(error.detail))
    is CoreException.Profile ->
        CoreErrorPresentation(R.string.error_profile, listOf(error.detail))
    is CoreException.NotConnected ->
        CoreErrorPresentation(R.string.error_not_connected)
    is CoreException.PasswordNeeded ->
        CoreErrorPresentation(R.string.password_explanation)
    is CoreException.Internal ->
        CoreErrorPresentation(R.string.error_internal, listOf(error.detail))
}

internal fun coreErrorMessage(context: Context, error: CoreException): String {
    val presentation = coreErrorPresentation(error)
    return context.getString(presentation.resourceId, *presentation.arguments.toTypedArray())
}

@Composable
internal fun CoreErrorText(presentation: CoreErrorPresentation) {
    Text(coreErrorMessage(presentation))
}

@Composable
internal fun coreErrorMessage(error: CoreException): String =
    coreErrorMessage(coreErrorPresentation(error))

@Composable
internal fun coreErrorMessage(presentation: CoreErrorPresentation): String =
    stringResource(presentation.resourceId, *presentation.arguments.toTypedArray())

@Composable
internal fun CoreErrorText(error: CoreException) {
    CoreErrorText(coreErrorPresentation(error))
}
