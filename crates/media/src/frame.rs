//! Decoded frames and where they are presented (design decision 4): the
//! [`Player`](crate::Player) decides *when* a frame is due and hands it to a
//! [`FrameSink`]. The desktop's sink is the newest-picture slot the UI takes
//! RGBA pictures from; a surface sink renders straight to the screen.

use std::fmt;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use crate::{MediaError, Picture};

/// A decoded frame, ready to present.
pub enum Frame {
    /// A software-decoded RGBA picture.
    Picture(Picture),
    /// A frame still held by the decoder, e.g. a hardware output buffer.
    /// [`PendingFrame::render`] puts it on screen; dropping it releases it
    /// unshown.
    Pending(Box<dyn PendingFrame>),
}

impl Frame {
    pub fn pts(&self) -> Option<Duration> {
        match self {
            Self::Picture(p) => p.pts,
            Self::Pending(f) => f.pts(),
        }
    }
}

impl From<Picture> for Frame {
    fn from(p: Picture) -> Self {
        Self::Picture(p)
    }
}

impl fmt::Debug for Frame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Picture(p) => f.debug_tuple("Picture").field(p).finish(),
            Self::Pending(p) => f.debug_struct("Pending").field("pts", &p.pts()).finish(),
        }
    }
}

/// A frame the decoder keeps until it is shown or dropped.
pub trait PendingFrame: Send {
    fn pts(&self) -> Option<Duration>;
    /// Show the frame on the decoder's output surface.
    fn render(self: Box<Self>) -> Result<(), MediaError>;
}

/// Receives each frame when it is due (at once for live, at its timestamp
/// for recordings). Called on the player's thread.
pub trait FrameSink: Send + Sync {
    /// Present `frame`. Returns `true` if an earlier frame was dropped
    /// because nothing had consumed it yet.
    fn present(&self, frame: Frame) -> Result<bool, MediaError>;
    /// Forget any frame not consumed yet (after stopping).
    fn clear(&self) {}
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The newest picture, for a UI that takes RGBA pictures at its own pace
/// (design decision 5: a slow UI drops frames instead of queueing them).
#[derive(Default)]
pub struct PictureSlot {
    latest: Mutex<Option<Picture>>,
}

impl PictureSlot {
    /// The newest picture not yet taken, if any.
    pub fn take(&self) -> Option<Picture> {
        lock(&self.latest).take()
    }
}

impl FrameSink for PictureSlot {
    fn present(&self, frame: Frame) -> Result<bool, MediaError> {
        match frame {
            Frame::Picture(p) => Ok(lock(&self.latest).replace(p).is_some()),
            Frame::Pending(_) => Err(MediaError::Unsupported("pictures from this decoder")),
        }
    }

    fn clear(&self) {
        lock(&self.latest).take();
    }
}
