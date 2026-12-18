//! The Android app's view of the viewer (design decision 3): a few coarse
//! objects exported to Kotlin with UniFFI. Everything that touches the
//! recorder runs here, on the [`Core`]'s own Tokio runtime; Kotlin holds
//! only the user interface, platform services and lifecycle. Passwords only
//! ever cross into Rust, never back out.

mod connection;
mod core;
#[cfg(all(test, feature = "demo"))]
mod demo_tests;
mod download;
mod error;
mod live;
mod logging;
mod playback;
mod profile;
mod search;
mod secrets;
#[cfg(target_os = "android")]
mod surface;

pub use crate::core::Core;
pub use connection::{
    CameraInfo, CheckReport, CheckResult, Connected, ConnectionReport, RecorderInfo,
};
pub use download::{Download, DownloadFormat, DownloadListener, DownloadOutcome};
pub use error::CoreError;
pub use live::{LiveTile, LiveTileListener, TileStatus, TileUpdate};
pub use playback::{Playback, PlaybackListener, PlaybackState, PlaybackUpdate};
pub use profile::{ChannelData, ProfileData};
pub use search::{
    DateRange, RecordingRow, RecordingType, Search, SearchFilters, SearchListener, SearchOutcome,
};
pub use secrets::{PasswordSaved, PasswordStatus, SecretStore, SecretStoreError};

uniffi::setup_scaffolding!();

#[cfg(feature = "demo")]
#[uniffi::export]
pub fn demo_open_live_streams() -> u64 {
    viewer_core::live::open_streams() as u64
}

#[cfg(feature = "demo")]
#[uniffi::export]
pub fn demo_open_playback_sessions() -> u64 {
    viewer_core::playback::open_sessions() as u64
}
