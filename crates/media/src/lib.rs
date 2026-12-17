//! In-process H.264 playback for live view and recordings (design decision 4:
//! retina + OpenH264, see `docs/media/spike-notes.md`).
//!
//! A [`Source`] yields H.264 access units (live RTSP or DVR replay) and a
//! [`VideoDecoder`] turns them into [`Frame`]s (RGBA [`Picture`]s, or frames
//! held by a hardware decoder). A [`Player`] runs the two on its own thread
//! (play, pause, seek, stop) and presents each frame through a [`FrameSink`]
//! when it is due: the newest-picture slot for the desktop UI, or a surface.

mod decoder;
mod frame;
pub mod h264;
#[cfg(target_os = "android")]
mod mediacodec;
pub mod mp4;
mod player;
pub mod rtsp;
mod source;
#[cfg(test)]
mod testing;

use std::fmt;
use std::time::Duration;

pub use decoder::{FallbackDecoder, OpenH264Decoder, VideoDecoder, MAX_PIXELS, STALL_TIMEOUT};
pub use frame::{Frame, FrameSink, PendingFrame, PictureSlot};
#[cfg(target_os = "android")]
pub use mediacodec::{MediaCodecDecoder, SurfaceHandle};
pub use player::{FrameNotify, Pacing, Player, PlayerOptions, PlayerState, PlayerStats};
pub use source::{MemorySource, Next, Source};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MediaError {
    #[error("decoder: {0}")]
    Decoder(String),
    #[error("source: {0}")]
    Source(String),
    #[error("{0} is not supported by this source")]
    Unsupported(&'static str),
    #[error("picture {0}x{1} exceeds the size limit")]
    TooLarge(usize, usize),
    #[error("the recorder rejected the credentials")]
    Unauthorized,
    #[error("the account may not open this stream")]
    Forbidden,
    #[error("unreachable: {0}")]
    Unreachable(String),
    #[error("timed out: {0}")]
    Timeout(String),
    /// The recorder no longer holds this footage (overwritten or deleted).
    #[error("this footage is no longer on the recorder")]
    Unavailable,
}

/// Lets the live tile state machine treat auth failures as terminal.
impl From<MediaError> for recorder_core::BackendError {
    fn from(e: MediaError) -> Self {
        use recorder_core::BackendError as B;
        match e {
            MediaError::Unauthorized => B::InvalidCredentials,
            MediaError::Forbidden => B::PermissionDenied("live view".into()),
            MediaError::Unreachable(m) => B::Unreachable(m),
            MediaError::Timeout(m) => B::Timeout(m),
            MediaError::Unavailable => B::RecordingUnavailable,
            MediaError::Unsupported(m) => B::Unsupported(m.into()),
            other => B::Protocol(other.to_string()),
        }
    }
}

/// One H.264 access unit (all NAL units of one picture) in Annex-B form.
#[derive(Clone, PartialEq, Eq)]
pub struct AccessUnit {
    pub data: Vec<u8>,
    /// The unit starts a decodable sequence (IDR with its parameter sets).
    pub keyframe: bool,
    /// Media time from the start of the stream; `None` if unknown.
    pub pts: Option<Duration>,
}

impl fmt::Debug for AccessUnit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AccessUnit")
            .field("bytes", &self.data.len())
            .field("keyframe", &self.keyframe)
            .field("pts", &self.pts)
            .finish()
    }
}

/// A decoded picture, RGBA8, rows packed without padding.
#[derive(Clone, PartialEq, Eq)]
pub struct Picture {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
    pub pts: Option<Duration>,
}

impl fmt::Debug for Picture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Picture")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("pts", &self.pts)
            .finish()
    }
}
