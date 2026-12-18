package io.github.sonicated.swanndvrviewer

import io.github.sonicated.swanndvrviewer.core.CoreException
import org.junit.Assert.assertEquals
import org.junit.Test

class CoreErrorPresentationTest {
    @Test
    fun everyCoreErrorMapsToItsUserMessageAndRetryPolicy() {
        val cases = listOf(
            Case(CoreException.InvalidCredentials(), R.string.error_invalid_credentials),
            Case(
                CoreException.PermissionDenied("live view"),
                R.string.error_permission_denied,
                listOf("live view"),
            ),
            Case(
                CoreException.Unreachable("refused"),
                R.string.error_unreachable,
                listOf("refused"),
                retryable = true,
            ),
            Case(
                CoreException.UnsupportedFirmware("9.9"),
                R.string.error_unsupported_firmware,
                listOf("9.9"),
            ),
            Case(
                CoreException.Unsupported("seek"),
                R.string.error_unsupported,
                listOf("seek"),
            ),
            Case(CoreException.RecordingUnavailable(), R.string.error_recording_unavailable),
            Case(
                CoreException.Timeout("sign-in"),
                R.string.error_timeout,
                listOf("sign-in"),
                retryable = true,
            ),
            Case(CoreException.Cancelled(), R.string.error_cancelled),
            Case(
                CoreException.Protocol("bad ack"),
                R.string.error_protocol,
                listOf("bad ack"),
            ),
            Case(CoreException.Profile("invalid settings"), R.string.error_profile, listOf("invalid settings")),
            Case(CoreException.NotConnected(), R.string.error_not_connected),
            Case(CoreException.PasswordNeeded(null), R.string.password_explanation),
            Case(CoreException.Internal("internal"), R.string.error_internal, listOf("internal")),
        )

        cases.forEach { case ->
            val presentation = coreErrorPresentation(case.error)
            assertEquals(case.error.toString(), case.resourceId, presentation.resourceId)
            assertEquals(case.error.toString(), case.arguments, presentation.arguments)
            assertEquals(case.error.toString(), case.retryable, presentation.retryable)
        }
    }

    private data class Case(
        val error: CoreException,
        val resourceId: Int,
        val arguments: List<String> = emptyList(),
        val retryable: Boolean = false,
    )
}
