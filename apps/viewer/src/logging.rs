//! Desktop logging: the shared redacting, daily-rotated files
//! (`viewer_core::logging`) in the per-user data directory.

use std::io;
use std::path::PathBuf;

use recorder_core::redact::redact;
use viewer_core::logging::{appender, subscriber};

/// `…/swann-dvr-viewer/logs` in the per-user local data directory.
pub fn default_dir() -> Option<PathBuf> {
    directories::ProjectDirs::from("", "", "swann-dvr-viewer")
        .map(|d| d.data_local_dir().join("logs"))
}

/// Install file logging and a panic hook whose report is redacted too.
/// Logging failures never stop the application.
pub fn init() {
    let installed = default_dir()
        .ok_or_else(|| io::Error::other("no data directory"))
        .and_then(|dir| appender(&dir))
        .map(|a| tracing::subscriber::set_global_default(subscriber(a)).is_ok());
    if let Err(e) = installed {
        eprintln!("logging disabled: {e}");
    }
    std::panic::set_hook(Box::new(|info| {
        let report = redact(&info.to_string()).into_owned();
        tracing::error!(target: "panic", "{report}");
        eprintln!("{report}");
    }));
}
