//! Swann DVR8-4980 (RaySharp) client protocol on TCP port 9000.
//!
//! Everything here follows `docs/protocol/archive.md` (firmware 8.1.0-20211216).
//! Recorder data is untrusted: sizes are bounded and arithmetic is checked.
//! The login message carries credentials protected only by the keyless
//! [`ysf`] permutation and must never be logged.

pub mod backend;
pub mod client;
pub mod frame;
pub mod media;
pub mod msg;
pub mod replay;
pub mod rtsp;
pub mod ysf;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("i/o: {0}")]
    Io(#[from] std::io::Error),
    #[error("protocol: {0}")]
    Protocol(String),
    #[error("recorder returned ack {ack} for message type {msg_type}: {meaning}")]
    Ack {
        msg_type: u16,
        ack: u16,
        meaning: &'static str,
    },
}

pub type Result<T> = std::result::Result<T, Error>;

pub(crate) fn proto<T>(msg: impl Into<String>) -> Result<T> {
    Err(Error::Protocol(msg.into()))
}
