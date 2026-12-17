//! Errors as Kotlin sees them: one variant per failure class, so the app can
//! show the same distinct messages as the desktop.

use recorder_core::BackendError;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum CoreError {
    #[error("recorder rejected the credentials")]
    InvalidCredentials,
    #[error("account lacks permission: {what}")]
    PermissionDenied { what: String },
    #[error("recorder unreachable: {reason}")]
    Unreachable { reason: String },
    #[error("unsupported firmware: {firmware}")]
    UnsupportedFirmware { firmware: String },
    #[error("not supported by this recorder: {what}")]
    Unsupported { what: String },
    #[error("recording is no longer available")]
    RecordingUnavailable,
    #[error("timed out: {what}")]
    Timeout { what: String },
    #[error("cancelled")]
    Cancelled,
    #[error("protocol error: {message}")]
    Protocol { message: String },
    /// The saved settings could not be read or are not valid.
    #[error("settings: {message}")]
    Profile { message: String },
    #[error("not connected to the recorder")]
    NotConnected,
    /// Ask the user for the password; `reason` says why a saved one could
    /// not be used.
    #[error("the password is needed")]
    PasswordNeeded { reason: Option<String> },
    #[error("{message}")]
    Internal { message: String },
}

impl From<BackendError> for CoreError {
    fn from(e: BackendError) -> Self {
        match e {
            BackendError::InvalidCredentials => Self::InvalidCredentials,
            BackendError::PermissionDenied(what) => Self::PermissionDenied { what },
            BackendError::Unreachable(reason) => Self::Unreachable { reason },
            BackendError::UnsupportedFirmware(firmware) => Self::UnsupportedFirmware { firmware },
            BackendError::Unsupported(what) => Self::Unsupported { what },
            BackendError::RecordingUnavailable => Self::RecordingUnavailable,
            BackendError::Timeout(what) => Self::Timeout { what },
            BackendError::Cancelled => Self::Cancelled,
            BackendError::Protocol(message) => Self::Protocol { message },
        }
    }
}

impl From<CoreError> for BackendError {
    fn from(e: CoreError) -> Self {
        match e {
            CoreError::InvalidCredentials => Self::InvalidCredentials,
            CoreError::PermissionDenied { what } => Self::PermissionDenied(what),
            CoreError::Unreachable { reason } => Self::Unreachable(reason),
            CoreError::UnsupportedFirmware { firmware } => Self::UnsupportedFirmware(firmware),
            CoreError::Unsupported { what } => Self::Unsupported(what),
            CoreError::RecordingUnavailable => Self::RecordingUnavailable,
            CoreError::Timeout { what } => Self::Timeout(what),
            CoreError::Cancelled => Self::Cancelled,
            CoreError::Protocol { message }
            | CoreError::Profile { message }
            | CoreError::Internal { message } => Self::Protocol(message),
            CoreError::NotConnected => Self::Protocol("not connected".into()),
            CoreError::PasswordNeeded { .. } => Self::InvalidCredentials,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every variant, by an exhaustive match so a new one fails to compile here.
    fn all_backend_errors() -> Vec<BackendError> {
        let all = vec![
            BackendError::InvalidCredentials,
            BackendError::PermissionDenied("live view".into()),
            BackendError::Unreachable("refused".into()),
            BackendError::UnsupportedFirmware("9.9".into()),
            BackendError::Unsupported("seek".into()),
            BackendError::RecordingUnavailable,
            BackendError::Timeout("sign-in".into()),
            BackendError::Cancelled,
            BackendError::Protocol("bad ack".into()),
        ];
        for e in &all {
            match e {
                BackendError::InvalidCredentials
                | BackendError::PermissionDenied(_)
                | BackendError::Unreachable(_)
                | BackendError::UnsupportedFirmware(_)
                | BackendError::Unsupported(_)
                | BackendError::RecordingUnavailable
                | BackendError::Timeout(_)
                | BackendError::Cancelled
                | BackendError::Protocol(_) => {}
            }
        }
        all
    }

    #[test]
    fn every_backend_error_maps_to_a_distinct_core_error() {
        let mapped: Vec<CoreError> = all_backend_errors().into_iter().map(Into::into).collect();
        let kinds: std::collections::HashSet<_> =
            mapped.iter().map(std::mem::discriminant).collect();
        assert_eq!(kinds.len(), mapped.len(), "{mapped:?}");
        // Details survive, and the mapping round-trips.
        for (b, c) in all_backend_errors().into_iter().zip(mapped) {
            assert_eq!(BackendError::from(c), b);
        }
    }
}
