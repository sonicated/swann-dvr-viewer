//! In-process H.264 playback for live view and recordings (design decision 4:
//! retina + OpenH264, see `docs/media/spike-notes.md`).
//!
//! A [`Source`] yields H.264 access units (live RTSP or DVR replay) and a
//! [`VideoDecoder`] turns them into RGBA [`Picture`]s for the UI. Decoding
//! sits behind the trait so a hardware decoder can be added later.
//!
//! Work in progress (task 4.3): the player (play, pause, seek, stop and
//! frame hand-off on its own thread) is not written yet.

mod decoder;
pub mod h264;
mod source;
#[cfg(test)]
mod testing;

use std::fmt;
use std::time::Duration;

pub use decoder::{OpenH264Decoder, VideoDecoder, MAX_PIXELS};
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
