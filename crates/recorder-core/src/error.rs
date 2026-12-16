use thiserror::Error;

/// Distinct failure classes so the UI can show distinct, actionable messages.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum BackendError {
    #[error("recorder rejected the credentials")]
    InvalidCredentials,
    #[error("account lacks permission: {0}")]
    PermissionDenied(String),
    #[error("recorder unreachable: {0}")]
    Unreachable(String),
    #[error("unsupported firmware: {0}")]
    UnsupportedFirmware(String),
    #[error("operation not supported by this recorder: {0}")]
    Unsupported(String),
    #[error("recording is no longer available (overwritten or deleted)")]
    RecordingUnavailable,
    #[error("timed out: {0}")]
    Timeout(String),
    #[error("cancelled")]
    Cancelled,
    #[error("protocol error: {0}")]
    Protocol(String),
}

impl BackendError {
    /// Errors that must never be retried automatically.
    pub fn is_terminal_auth(&self) -> bool {
        matches!(self, Self::InvalidCredentials | Self::PermissionDenied(_))
    }

    /// Transient errors that may be retried a bounded number of times.
    pub fn is_transient(&self) -> bool {
        matches!(self, Self::Unreachable(_) | Self::Timeout(_))
    }
}
