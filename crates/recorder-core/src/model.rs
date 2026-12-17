use std::fmt;
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

pub type Timestamp = DateTime<Utc>;

/// Physical channel number, 1..=8 on the DVR8-4980.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "u8", into = "u8")]
pub struct ChannelId(u8);

pub const MAX_CHANNELS: u8 = 8;

impl ChannelId {
    pub fn new(n: u8) -> Option<Self> {
        (1..=MAX_CHANNELS).contains(&n).then_some(Self(n))
    }
    pub fn get(self) -> u8 {
        self.0
    }
    /// Two-digit RTSP path component, e.g. `ch01`.
    pub fn rtsp_segment(self) -> String {
        format!("ch{:02}", self.0)
    }
    pub fn all() -> impl Iterator<Item = ChannelId> {
        (1..=MAX_CHANNELS).map(ChannelId)
    }
}

impl TryFrom<u8> for ChannelId {
    type Error = String;
    fn try_from(n: u8) -> Result<Self, String> {
        Self::new(n).ok_or_else(|| format!("channel {n} out of range 1..={MAX_CHANNELS}"))
    }
}
impl From<ChannelId> for u8 {
    fn from(c: ChannelId) -> u8 {
        c.0
    }
}
impl fmt::Display for ChannelId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CH{}", self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Channel {
    pub id: ChannelId,
    pub name: String,
    /// `None` when the recorder cannot report availability.
    pub available: Option<bool>,
}

impl Channel {
    pub fn default_for(id: ChannelId) -> Self {
        Self {
            id,
            name: id.to_string(),
            available: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum StreamQuality {
    Main,
    Sub,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RecordingKind {
    Motion,
    Continuous,
    Manual,
    Other,
    Unknown,
}

/// Opaque, backend-defined recording identifier (untrusted input).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct RecordingId(pub String);

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct OpaqueCursor(pub String);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordingQuery {
    pub channels: Vec<ChannelId>,
    /// Inclusive start.
    pub start: Timestamp,
    /// Exclusive end.
    pub end: Timestamp,
    pub kind: Option<RecordingKind>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recording {
    pub id: RecordingId,
    pub channel_id: ChannelId,
    pub start: Timestamp,
    pub end: Option<Timestamp>,
    pub kind: RecordingKind,
    pub duration: Option<Duration>,
    /// Opaque backend reference used to open the recording.
    pub source_locator: String,
}

impl Recording {
    /// Best-known end instant (`start` if unknown).
    pub fn effective_end(&self) -> Timestamp {
        self.end.unwrap_or(self.start)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Completeness {
    Complete,
    Partial(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordingPage {
    pub items: Vec<Recording>,
    pub next_cursor: Option<OpaqueCursor>,
    pub completeness: Completeness,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimeRange {
    pub start: Timestamp,
    pub end: Timestamp,
}

/// Opaque reference to an open live or playback session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SessionHandle(pub u64);

/// RTSP descriptor. Credentials are deliberately **not** part of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamDescriptor {
    pub host: String,
    pub port: u16,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveSource {
    pub descriptor: StreamDescriptor,
    pub channel_id: ChannelId,
    pub quality: StreamQuality,
    pub handle: SessionHandle,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlaybackSource {
    /// Authenticated replay stream (credentials supplied out of band).
    Replay {
        descriptor: StreamDescriptor,
        handle: SessionHandle,
    },
    /// Clip retrieved to a bounded local temporary file.
    TempFile {
        path: std::path::PathBuf,
        handle: SessionHandle,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Capabilities {
    pub model: Option<String>,
    pub firmware: Option<String>,
    pub live: bool,
    pub archive_search: bool,
    pub replay: bool,
    pub seek: bool,
    pub archive_bounds: bool,
    pub event_kinds: bool,
    /// Live stream variants verified on this recorder and firmware; the UI
    /// selects quality automatically only among these (live-view spec).
    #[serde(default)]
    pub verified_live_streams: Vec<StreamQuality>,
    /// True for the synthetic backend; the UI must show a persistent marker.
    pub is_mock: bool,
    /// Human-readable reasons for any `false` capability.
    pub notes: Vec<String>,
}

/// Credentials with a redacting `Debug` so they cannot leak via logging.
#[derive(Clone, PartialEq, Eq)]
pub struct Credentials {
    pub username: String,
    password: String,
}

impl Credentials {
    /// The password is registered for log redaction ([`crate::redact`]).
    pub fn new(username: impl Into<String>, password: impl Into<String>) -> Self {
        let password = password.into();
        crate::redact::register_secret(&password);
        Self {
            username: username.into(),
            password,
        }
    }
    pub fn expose_password(&self) -> &str {
        &self.password
    }
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credentials")
            .field("username", &self.username)
            .field("password", &"<redacted>")
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionConfig {
    pub host: String,
    pub http_port: u16,
    pub client_port: u16,
    pub rtsp_port: u16,
    /// Template with `{channel}` (e.g. `ch01`) and `{stream}` (`0` main, `1` sub).
    pub rtsp_path_template: String,
    /// IANA zone of the recorder, e.g. `Europe/London`.
    pub timezone: String,
}

impl Default for ConnectionConfig {
    fn default() -> Self {
        Self {
            host: "192.168.1.100".into(),
            http_port: 85,
            client_port: 9000,
            rtsp_port: 554,
            rtsp_path_template: "/{channel}/{stream}".into(),
            timezone: "Europe/London".into(),
        }
    }
}

impl ConnectionConfig {
    /// Build the credential-free RTSP descriptor for a channel and quality.
    pub fn rtsp_descriptor(&self, ch: ChannelId, q: StreamQuality) -> StreamDescriptor {
        let stream = match q {
            StreamQuality::Main => "0",
            StreamQuality::Sub => "1",
        };
        let path = self
            .rtsp_path_template
            .replace("{channel}", &ch.rtsp_segment())
            .replace("{stream}", stream);
        StreamDescriptor {
            host: self.host.clone(),
            port: self.rtsp_port,
            path,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn ts(h: u32) -> Timestamp {
        Utc.with_ymd_and_hms(2026, 12, 16, h, 0, 0)
            .single()
            .expect("valid")
    }

    fn roundtrip<T: Serialize + for<'de> Deserialize<'de> + PartialEq + std::fmt::Debug>(v: &T) {
        let json = serde_json::to_string(v).expect("serialize");
        let back: T = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(&back, v, "{json}");
    }

    #[test]
    fn channel_id_bounds() {
        assert!(ChannelId::new(0).is_none());
        assert!(ChannelId::new(9).is_none());
        assert_eq!(
            ChannelId::new(3).map(ChannelId::rtsp_segment).as_deref(),
            Some("ch03")
        );
        assert_eq!(ChannelId::all().count(), 8);
        assert!(serde_json::from_str::<ChannelId>("9").is_err());
    }

    #[test]
    fn models_roundtrip() {
        let ch = ChannelId::new(2).expect("ch");
        roundtrip(&Channel {
            id: ch,
            name: "Drive".into(),
            available: Some(true),
        });
        let rec = Recording {
            id: RecordingId("r1".into()),
            channel_id: ch,
            start: ts(1),
            end: Some(ts(2)),
            kind: RecordingKind::Motion,
            duration: Some(Duration::from_secs(3600)),
            source_locator: "loc".into(),
        };
        roundtrip(&rec);
        roundtrip(&RecordingQuery {
            channels: vec![ch],
            start: ts(0),
            end: ts(23),
            kind: None,
        });
        roundtrip(&RecordingPage {
            items: vec![rec],
            next_cursor: Some(OpaqueCursor("c".into())),
            completeness: Completeness::Partial("cancelled".into()),
        });
        roundtrip(&Capabilities {
            live: true,
            is_mock: true,
            ..Default::default()
        });
        roundtrip(&ConnectionConfig::default());
    }

    #[test]
    fn rtsp_descriptor_has_no_credentials() {
        let cfg = ConnectionConfig::default();
        let d = cfg.rtsp_descriptor(ChannelId::new(1).expect("ch"), StreamQuality::Main);
        assert_eq!(d.path, "/ch01/0");
        assert_eq!(d.port, 554);
        let sub = cfg.rtsp_descriptor(ChannelId::new(8).expect("ch"), StreamQuality::Sub);
        assert_eq!(sub.path, "/ch08/1");
    }

    #[test]
    fn credentials_debug_is_redacted() {
        let c = Credentials::new("admin", "hunter2");
        let dbg = format!("{c:?}");
        assert!(!dbg.contains("hunter2"));
        assert_eq!(c.expose_password(), "hunter2");
    }
}
