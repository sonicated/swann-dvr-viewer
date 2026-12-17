//! Desktop side of downloads; the writer and naming live in `viewer-core`.

use std::path::{Path, PathBuf};

pub use viewer_core::download::*;

/// The default folder: the user's Videos folder, else their home.
pub fn default_folder() -> PathBuf {
    // Demo screenshots show a placeholder, never the real user folder.
    #[cfg(feature = "demo")]
    if std::env::var_os("SWANN_VIEWER_DEMO_SHOTS").is_some() {
        return PathBuf::from(if cfg!(windows) {
            r"C:\Users\you\Videos"
        } else {
            "/home/you/Videos"
        });
    }
    directories::UserDirs::new()
        .and_then(|d| {
            d.video_dir()
                .map(Path::to_path_buf)
                .or_else(|| Some(d.home_dir().to_path_buf()))
        })
        .unwrap_or_else(|| PathBuf::from("."))
}
