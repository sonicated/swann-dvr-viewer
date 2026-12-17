//! Test Connection (spec "Test connection reports real capabilities"):
//! authenticate, report identity, then check live viewing, recording search
//! and recording replay **separately**, each by actually exercising it. A
//! working live stream says nothing about playback.

use std::fmt;
use std::time::Duration;

use crate::backend::RecorderBackend;
use crate::{
    BackendError, Capabilities, Channel, ChannelId, Credentials, Profile, RecordingId,
    RecordingQuery, StreamQuality, Timestamp,
};

/// How far back the search check looks for a recording to try replaying.
pub const SEARCH_WINDOW: chrono::Duration = chrono::Duration::hours(24);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Check {
    /// Exercised successfully.
    Available,
    /// The recorder does not offer it (or it is unverified on this firmware).
    Unavailable(String),
    /// Offered, but exercising it failed.
    Failed(BackendError),
    /// Offered, but could not be exercised (the reason says why).
    NotChecked(String),
}

impl Check {
    pub fn is_available(&self) -> bool {
        matches!(self, Self::Available)
    }
}

impl fmt::Display for Check {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Available => write!(f, "available"),
            Self::Unavailable(r) => write!(f, "unavailable: {r}"),
            Self::Failed(e) => write!(f, "failed: {}", failure_message(e)),
            Self::NotChecked(r) => write!(f, "reported by the recorder, not checked: {r}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionReport {
    pub capabilities: Capabilities,
    pub channels: Vec<Channel>,
    /// The channel the live, search and replay checks used.
    pub probe_channel: ChannelId,
    pub live: Check,
    pub search: Check,
    pub replay: Check,
}

/// A user-facing message that keeps the failure classes distinct (invalid
/// credentials, missing permission, unreachable, unsupported firmware).
pub fn failure_message(e: &BackendError) -> String {
    match e {
        BackendError::InvalidCredentials => {
            "The recorder rejected the username or password. Check them and try again; \
             no automatic retry will be made."
                .into()
        }
        BackendError::PermissionDenied(what) => {
            format!("Signed in, but this account is not allowed to use {what}.")
        }
        BackendError::Unreachable(why) => {
            format!("Cannot reach the recorder ({why}). Check the address, ports and network.")
        }
        BackendError::Timeout(what) => {
            format!("The recorder did not answer in time ({what}).")
        }
        BackendError::UnsupportedFirmware(fw) => {
            format!("This recorder's firmware is not supported: {fw}.")
        }
        other => other.to_string(),
    }
}

/// Run the checks. A failure to connect or sign in is returned as the error;
/// everything after that is reported per capability.
pub async fn test_connection<B: RecorderBackend>(
    backend: &B,
    profile: &Profile,
    creds: &Credentials,
    now: Timestamp,
) -> Result<ConnectionReport, BackendError> {
    let session = backend.connect(&profile.connection, creds).await?;
    let report = run_checks(backend, &session, profile, now).await;
    let _ = backend.disconnect(session).await;
    report
}

async fn run_checks<B: RecorderBackend>(
    backend: &B,
    s: &B::Session,
    profile: &Profile,
    now: Timestamp,
) -> Result<ConnectionReport, BackendError> {
    let capabilities = backend.get_capabilities(s).await?;
    let channels = backend.list_channels(s).await.unwrap_or_default();
    let probe_channel = probe_channel(profile, &channels);
    let reason = |what: &str| unavailable_reason(&capabilities, what);

    let live = if !capabilities.live {
        Check::Unavailable(reason("live viewing"))
    } else {
        match backend
            .open_live_stream(s, probe_channel, StreamQuality::Sub)
            .await
        {
            Ok(src) => {
                let _ = backend.close_live_stream(s, src.handle).await;
                Check::Available
            }
            Err(e) => Check::Failed(e),
        }
    };

    let mut found: Option<RecordingId> = None;
    let search = if !capabilities.archive_search {
        Check::Unavailable(reason("recording search"))
    } else {
        let query = RecordingQuery {
            channels: vec![probe_channel],
            start: now - SEARCH_WINDOW,
            end: now,
            kind: None,
        };
        match backend.search_recordings(s, &query, None).await {
            Ok(page) => {
                found = page.items.into_iter().next().map(|r| r.id);
                Check::Available
            }
            Err(e) => Check::Failed(e),
        }
    };

    let replay = if !capabilities.replay {
        Check::Unavailable(reason("recording replay"))
    } else if let Some(id) = found {
        match backend.open_recording(s, &id, Duration::ZERO).await {
            Ok(src) => {
                let handle = match src {
                    crate::PlaybackSource::Replay { handle, .. }
                    | crate::PlaybackSource::TempFile { handle, .. } => handle,
                };
                let _ = backend.close_recording(s, handle).await;
                Check::Available
            }
            Err(e) => Check::Failed(e),
        }
    } else if matches!(search, Check::Available) {
        Check::NotChecked(format!(
            "no recording on {probe_channel} in the last {} hours to try",
            SEARCH_WINDOW.num_hours()
        ))
    } else {
        Check::NotChecked("recording search did not succeed".into())
    };

    Ok(ConnectionReport {
        capabilities,
        channels,
        probe_channel,
        live,
        search,
        replay,
    })
}

/// The first selected channel not known to be empty, else the first
/// selected, else CH1.
fn probe_channel(profile: &Profile, channels: &[Channel]) -> ChannelId {
    let selected = profile.selected_channels();
    let empty = |id: ChannelId| {
        channels
            .iter()
            .any(|c| c.id == id && c.available == Some(false))
    };
    selected
        .iter()
        .copied()
        .find(|&id| !empty(id))
        .or_else(|| selected.first().copied())
        .or_else(|| ChannelId::new(1))
        .expect("channel 1 is valid")
}

fn unavailable_reason(c: &Capabilities, what: &str) -> String {
    if c.notes.is_empty() {
        format!("the recorder does not offer {what}")
    } else {
        format!(
            "the recorder does not offer {what} ({})",
            c.notes.join("; ")
        )
    }
}
