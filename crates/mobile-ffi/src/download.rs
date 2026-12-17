//! Downloads for the app (design decision 8). Kotlin creates the document
//! (`<name>.part`) through the Storage Access Framework and hands over its
//! file descriptor; Rust writes it with the shared writer over the session's
//! replay sign-in, so playback can continue meanwhile. Renaming the finished
//! document, or deleting it after a cancel or failure, stays with Kotlin.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

use recorder_core::connection::failure_message;
use recorder_core::time::RecorderClock;
use recorder_core::Recording;
use viewer_core::download::{self, Control, DownloadError, Format};
use viewer_core::playback::{length, Opener};

use crate::core::lock;
use crate::{Core, CoreError};

/// How long the recorder may take to start sending.
const OPEN_TIMEOUT: Duration = Duration::from_secs(30);
const PROGRESS_EVERY: Duration = Duration::from_millis(200);

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum DownloadFormat {
    /// H.264 in MP4 with the recording's timing (needs a seekable file).
    Mp4,
    /// The recorder's H.264 stream exactly as delivered.
    Original,
}

impl From<DownloadFormat> for Format {
    fn from(f: DownloadFormat) -> Self {
        match f {
            DownloadFormat::Mp4 => Self::Mp4,
            DownloadFormat::Original => Self::Original,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum DownloadOutcome {
    /// Complete: rename the document to its final name.
    Saved,
    /// Delete the partial document; `message` is the desktop's.
    Cancelled { message: String },
    /// Delete the partial document; `message` is the desktop's.
    Failed { message: String },
}

/// Called on a background thread.
#[uniffi::export(with_foreign)]
pub trait DownloadListener: Send + Sync {
    /// Progress in thousandths.
    fn on_progress(&self, permille: u32);
    fn on_finished(&self, outcome: DownloadOutcome);
}

/// A running download.
#[derive(uniffi::Object)]
pub struct Download {
    ctl: Control,
}

#[uniffi::export]
impl Download {
    /// Stop; the listener then hears `Cancelled`.
    pub fn cancel(&self) {
        self.ctl.cancel.store(true, Ordering::Relaxed);
    }

    pub fn permille(&self) -> u32 {
        self.ctl.permille.load(Ordering::Relaxed)
    }
}

fn outcome(result: Result<(), DownloadError>) -> DownloadOutcome {
    match result {
        Ok(()) => DownloadOutcome::Saved,
        Err(DownloadError::Cancelled) => DownloadOutcome::Cancelled {
            message: "Download cancelled; no file was kept.".into(),
        },
        Err(e) => DownloadOutcome::Failed {
            message: format!("Download failed: {e}. No partial file was kept."),
        },
    }
}

/// Write `rec` into `file`, opening it through `opener`.
fn run(
    opener: Opener,
    rec: Recording,
    file: std::fs::File,
    format: Format,
    ctl: &Control,
) -> Result<(), DownloadError> {
    let duration = length(&rec);
    let (tx, rx) = std::sync::mpsc::channel();
    opener(rec, tx);
    let mut opened = match rx.recv_timeout(OPEN_TIMEOUT) {
        Ok(Ok(o)) => o,
        Ok(Err(e)) => return Err(DownloadError::Failed(failure_message(&e))),
        Err(_) => {
            return Err(DownloadError::Failed(
                "the recorder did not start the download".into(),
            ))
        }
    };
    let out = download::write(
        &mut opened.source,
        std::io::BufWriter::new(file),
        format,
        duration,
        ctl,
    )?;
    let file = out
        .into_inner()
        .map_err(|e| DownloadError::Failed(e.error().to_string()))?;
    file.sync_all()
        .map_err(|e| DownloadError::Failed(e.to_string()))
}

#[cfg(unix)]
fn file_from_fd(fd: i32) -> Result<std::fs::File, CoreError> {
    use std::io::Seek;
    use std::os::fd::FromRawFd;
    if fd < 0 {
        return Err(CoreError::Internal {
            message: "no file".into(),
        });
    }
    // SAFETY: the caller hands over an open descriptor it no longer uses
    // (`ParcelFileDescriptor.detachFd()`); the File closes it.
    let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
    file.stream_position().map_err(|_| CoreError::Unsupported {
        what: "a file that cannot seek (save to a temporary file and copy it)".into(),
    })?;
    Ok(file)
}

#[cfg(not(unix))]
fn file_from_fd(_fd: i32) -> Result<std::fs::File, CoreError> {
    Err(CoreError::Unsupported {
        what: "file descriptors on this platform".into(),
    })
}

#[uniffi::export]
impl Core {
    /// The automatic file name for a recording from the last search, as on
    /// the desktop: `CH2_2026-12-16_20-43-55.mp4` (recorder-local start).
    pub fn download_name(
        &self,
        recording_id: String,
        format: DownloadFormat,
    ) -> Result<String, CoreError> {
        let inner = self.inner();
        let session = lock(&inner.session)
            .clone()
            .ok_or(CoreError::NotConnected)?;
        let rec = lock(&inner.recordings)
            .get(&recording_id)
            .cloned()
            .ok_or(CoreError::RecordingUnavailable)?;
        let clock = RecorderClock::from_name(&session.profile.connection.timezone)
            .map_err(|message| CoreError::Profile { message })?;
        let device = session.channels.iter().find(|c| c.id == rec.channel_id);
        let camera = session.profile.display_name(rec.channel_id, device);
        Ok(download::file_name(
            &camera,
            clock.to_local(rec.start),
            format.into(),
        ))
    }

    /// Download a recording from the last search into the open, seekable
    /// file `fd`, which this takes over (Unix file descriptor).
    pub fn download(
        &self,
        recording_id: String,
        format: DownloadFormat,
        fd: i32,
        listener: Arc<dyn DownloadListener>,
    ) -> Result<Arc<Download>, CoreError> {
        let inner = self.inner();
        let session = lock(&inner.session)
            .clone()
            .ok_or(CoreError::NotConnected)?;
        let rec = lock(&inner.recordings)
            .get(&recording_id)
            .cloned()
            .ok_or(CoreError::RecordingUnavailable)?;
        let file = file_from_fd(fd)?;
        let ctl = Control::default();
        let (thread_ctl, progress_ctl) = (ctl.clone(), ctl.clone());
        let done = Arc::new(AtomicU32::new(0));
        let finished = done.clone();
        let progress_listener = listener.clone();
        std::thread::Builder::new()
            .name("download".into())
            .spawn(move || {
                let reporter = std::thread::spawn(move || {
                    let mut last = u32::MAX;
                    while finished.load(Ordering::SeqCst) == 0 {
                        let p = progress_ctl.permille.load(Ordering::Relaxed);
                        if p != last {
                            last = p;
                            progress_listener.on_progress(p);
                        }
                        std::thread::sleep(PROGRESS_EVERY);
                    }
                });
                let result = run(session.opener, rec, file, format.into(), &thread_ctl);
                done.store(1, Ordering::SeqCst);
                let _ = reporter.join();
                if result.is_ok() {
                    listener.on_progress(1000);
                }
                listener.on_finished(outcome(result));
            })
            .map_err(|e| CoreError::Internal {
                message: format!("could not start the download: {e}"),
            })?;
        Ok(Arc::new(Download { ctl }))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::fd::IntoRawFd;
    use std::sync::Mutex;
    use std::time::Instant;

    use test_support::Faults;

    use super::*;
    use crate::core::tests::TempDir;
    use crate::search::tests::{core_with_recordings_of, Results};
    use crate::{DateRange, SearchFilters};

    #[derive(Default)]
    struct Progress {
        permille: Mutex<Vec<u32>>,
        outcome: Mutex<Option<DownloadOutcome>>,
    }
    impl DownloadListener for Progress {
        fn on_progress(&self, permille: u32) {
            lock(&self.permille).push(permille);
        }
        fn on_finished(&self, outcome: DownloadOutcome) {
            *lock(&self.outcome) = Some(outcome);
        }
    }
    impl Progress {
        fn wait(&self) -> DownloadOutcome {
            let deadline = Instant::now() + Duration::from_secs(60);
            loop {
                if let Some(o) = lock(&self.outcome).clone() {
                    return o;
                }
                assert!(Instant::now() < deadline, "download did not finish");
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }

    fn first_recording(core: &Arc<Core>) -> String {
        let results = Arc::new(Results::default());
        let _s = core
            .search(
                SearchFilters {
                    cameras: vec![2],
                    range: DateRange::Last7Days,
                    kind: None,
                },
                results.clone(),
            )
            .expect("search");
        results.wait();
        let id = lock(&results.rows)[0].id.clone();
        id
    }

    fn fd(path: &std::path::Path) -> i32 {
        std::fs::File::create(path).expect("create").into_raw_fd()
    }

    #[test]
    fn writes_mp4_and_original_into_the_given_files() {
        let _serial = lock(&crate::core::tests::REPLAYS);
        let dir = TempDir::new("download");
        let core = core_with_recordings_of(&dir, 2, chrono::Duration::seconds(2), Faults::default);
        let id = first_recording(&core);
        let name = core
            .download_name(id.clone(), DownloadFormat::Mp4)
            .expect("name");
        assert!(
            name.starts_with("Camera 2_") && name.ends_with(".mp4"),
            "{name}"
        );

        let mp4 = dir.0.join("clip.mp4.part");
        let progress = Arc::new(Progress::default());
        core.download(id.clone(), DownloadFormat::Mp4, fd(&mp4), progress.clone())
            .expect("download");
        assert_eq!(progress.wait(), DownloadOutcome::Saved);
        assert_eq!(lock(&progress.permille).last(), Some(&1000));
        let bytes = std::fs::read(&mp4).expect("read");
        assert_eq!(&bytes[4..8], b"ftyp");
        assert!(bytes.windows(4).any(|w| w == b"moov"), "a finished MP4");

        let raw = dir.0.join("clip.h264.part");
        let progress = Arc::new(Progress::default());
        core.download(id, DownloadFormat::Original, fd(&raw), progress.clone())
            .expect("download");
        assert_eq!(progress.wait(), DownloadOutcome::Saved);
        let bytes = std::fs::read(&raw).expect("read");
        assert!(media::h264::is_keyframe(&bytes[..bytes.len().min(1 << 16)]));
    }

    #[test]
    fn cancel_reports_cancelled_and_leaves_the_document_to_the_caller() {
        let _serial = lock(&crate::core::tests::REPLAYS);
        let dir = TempDir::new("download-cancel");
        let core = core_with_recordings_of(&dir, 2, chrono::Duration::seconds(60), Faults::default);
        let id = first_recording(&core);
        let part = dir.0.join("clip.mp4.part");
        let progress = Arc::new(Progress::default());
        let download = core
            .download(id, DownloadFormat::Mp4, fd(&part), progress.clone())
            .expect("download");
        let deadline = Instant::now() + Duration::from_secs(30);
        while download.permille() == 0 {
            assert!(Instant::now() < deadline, "no progress");
            std::thread::sleep(Duration::from_millis(10));
        }
        download.cancel();
        assert!(matches!(
            progress.wait(),
            DownloadOutcome::Cancelled { message } if message.contains("no file was kept")
        ));
        assert!(part.exists(), "the caller deletes the partial document");
    }

    #[test]
    fn a_pipe_is_refused_so_the_app_can_use_a_temporary_file() {
        let _serial = lock(&crate::core::tests::REPLAYS);
        let dir = TempDir::new("download-pipe");
        let core = core_with_recordings_of(&dir, 1, chrono::Duration::seconds(2), Faults::default);
        let id = first_recording(&core);
        let (read, write) = std::io::pipe().expect("pipe");
        drop(read);
        let r = core.download(
            id,
            DownloadFormat::Mp4,
            write.into_raw_fd(),
            Arc::new(Progress::default()),
        );
        assert!(matches!(r, Err(CoreError::Unsupported { what }) if what.contains("cannot seek")));
    }
}
