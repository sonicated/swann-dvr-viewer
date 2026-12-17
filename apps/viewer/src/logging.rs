//! Logging: `tracing` into daily-rotated files in the per-user data
//! directory, with every line passed through [`recorder_core::redact`] so
//! passwords and authenticated URLs never reach disk (design decision 6).

use std::io::{self, Write};
use std::path::{Path, PathBuf};

use recorder_core::redact::redact;
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::EnvFilter;

/// Daily files kept (about a week of history).
pub const MAX_LOG_FILES: usize = 7;
const PREFIX: &str = "viewer";
const SUFFIX: &str = "log";

/// `…/swann-dvr-viewer/logs` in the per-user local data directory.
pub fn default_dir() -> Option<PathBuf> {
    directories::ProjectDirs::from("", "", "swann-dvr-viewer")
        .map(|d| d.data_local_dir().join("logs"))
}

/// A [`MakeWriter`] that redacts each log event before writing it.
pub struct Redacting<M>(pub M);

/// Collects one event, then writes it redacted when dropped (the fmt layer
/// makes one writer per event, so redaction always sees whole lines).
pub struct RedactingWriter<W: Write> {
    inner: W,
    buf: Vec<u8>,
}

impl<W: Write> Write for RedactingWriter<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.buf.extend_from_slice(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<W: Write> Drop for RedactingWriter<W> {
    fn drop(&mut self) {
        let text = String::from_utf8_lossy(&self.buf);
        let _ = self.inner.write_all(redact(&text).as_bytes());
        let _ = self.inner.flush();
    }
}

impl<'a, M: MakeWriter<'a>> MakeWriter<'a> for Redacting<M> {
    type Writer = RedactingWriter<M::Writer>;
    fn make_writer(&'a self) -> Self::Writer {
        RedactingWriter {
            inner: self.0.make_writer(),
            buf: Vec::new(),
        }
    }
}

pub fn appender(dir: &Path) -> io::Result<RollingFileAppender> {
    // Otherwise the appender's pruning reports a missing directory on first run.
    std::fs::create_dir_all(dir)?;
    RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix(PREFIX)
        .filename_suffix(SUFFIX)
        .max_log_files(MAX_LOG_FILES)
        .build(dir)
        .map_err(io::Error::other)
}

pub fn subscriber<M>(make_writer: M) -> impl tracing::Subscriber + Send + Sync
where
    M: for<'a> MakeWriter<'a> + Send + Sync + 'static,
{
    let filter =
        EnvFilter::try_from_env("SWANN_VIEWER_LOG").unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(false)
        .with_writer(Redacting(make_writer))
        .finish()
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

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use recorder_core::Credentials;

    use super::*;

    #[derive(Clone, Default)]
    struct Buffer(Arc<Mutex<Vec<u8>>>);
    impl Write for Buffer {
        fn write(&mut self, d: &[u8]) -> io::Result<usize> {
            self.0.lock().expect("lock").extend_from_slice(d);
            Ok(d.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    impl<'a> MakeWriter<'a> for Buffer {
        type Writer = Buffer;
        fn make_writer(&'a self) -> Buffer {
            self.clone()
        }
    }

    #[test]
    fn passwords_and_authenticated_urls_never_reach_the_log() {
        let password = "pa55-Wörd!";
        let creds = Credentials::new("admin", password);
        let buf = Buffer::default();
        tracing::subscriber::with_default(subscriber(buf.clone()), || {
            let url = format!("rtsp://admin:{password}@192.168.1.5:554/ch01/0");
            let span = tracing::info_span!("session", %url);
            let _g = span.enter();
            tracing::info!("connecting to {url}");
            tracing::warn!(?creds, password = %creds.expose_password(), "login");
            tracing::error!("server said: bad password {}", password);
            tracing::info!("query ?user=admin&pwd=other-secret");
        });
        let log = String::from_utf8(buf.0.lock().expect("lock").clone()).expect("utf8");
        assert_eq!(log.lines().count(), 4, "{log}");
        for leak in [password, "admin:", "other-secret"] {
            assert!(!log.contains(leak), "{leak:?} leaked:\n{log}");
        }
        assert!(
            log.contains("rtsp://<redacted>@192.168.1.5:554/ch01/0"),
            "{log}"
        );
    }

    #[test]
    fn logs_go_to_a_dated_file_in_the_log_dir() {
        let dir = std::env::temp_dir().join(format!("viewer-logs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let a = appender(&dir).expect("appender");
        tracing::subscriber::with_default(subscriber(a), || {
            tracing::info!("hello rtsp://u:secret-x@h/");
        });
        let files: Vec<_> = std::fs::read_dir(&dir)
            .expect("dir")
            .map(|e| e.expect("entry").path())
            .collect();
        assert_eq!(files.len(), 1, "{files:?}");
        let name = files[0]
            .file_name()
            .expect("name")
            .to_string_lossy()
            .to_string();
        assert!(
            name.starts_with("viewer.") && name.ends_with(".log"),
            "{name}"
        );
        let text = std::fs::read_to_string(&files[0]).expect("read");
        assert!(text.contains("hello rtsp://<redacted>@h/") && !text.contains("secret-x"));
        std::fs::remove_dir_all(&dir).expect("cleanup");
    }
}
