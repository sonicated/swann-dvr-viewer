//! Viewer logic that does not depend on any user interface: driving the
//! recorder for searches, playback, downloads and live tiles. Shared by the
//! desktop app and the Android FFI so the two cannot drift in behaviour.

use std::sync::Arc;

#[cfg(feature = "demo")]
pub mod demo;
pub mod download;
pub mod live;
pub mod logging;
pub mod playback;
pub mod search;

/// Called after an update has been queued for the UI, so it can redraw or
/// forward it (egui's `request_repaint`, an FFI listener, ...).
pub type Wake = Arc<dyn Fn() + Send + Sync>;
