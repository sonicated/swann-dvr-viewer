//! Downloading a recording to a file (spec "Download recordings"): MP4 or
//! the original H.264 stream, never re-encoded, written to `<name>.part`
//! and renamed only when complete.

use std::fs::{self, File};
use std::io::{self, BufWriter, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

use chrono::NaiveDateTime;
use media::mp4::Mp4Sink;
use media::{MediaError, Next, Source};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// H.264 in MP4 with the recording's timing.
    Mp4,
    /// The recorder's H.264 stream exactly as delivered (Annex-B).
    Original,
}

impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::Original => "h264",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Mp4 => "MP4",
            Self::Original => "Original stream (.h264)",
        }
    }
}

/// `CH2_2026-12-16_20-43-55.mp4`: camera and recorder-local start, with
/// characters that are unsafe on Windows or Linux replaced.
pub fn file_name(camera: &str, start: NaiveDateTime, format: Format) -> String {
    let safe: String = camera
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let safe = safe.trim().trim_end_matches(['.', ' ']);
    let safe = if safe.is_empty() { "camera" } else { safe };
    format!(
        "{safe}_{}.{}",
        start.format("%Y-%m-%d_%H-%M-%S"),
        format.extension()
    )
}

/// `dir/name`, or `dir/stem (2).ext` and so on if taken; existing files are
/// never overwritten.
pub fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() && !part_path(&first).exists() {
        return first;
    }
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, ""));
    (2..)
        .map(|n| dir.join(format!("{stem} ({n}).{ext}")))
        .find(|p| !p.exists() && !part_path(p).exists())
        .unwrap_or(first)
}

fn part_path(p: &Path) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(".part");
    PathBuf::from(s)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadError {
    Cancelled,
    Failed(String),
}

impl std::fmt::Display for DownloadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => write!(f, "cancelled"),
            Self::Failed(m) => write!(f, "{m}"),
        }
    }
}

/// Progress in thousandths and a cancel flag, shared with the UI.
#[derive(Clone, Default)]
pub struct Control {
    pub permille: Arc<AtomicU32>,
    pub cancel: Arc<AtomicBool>,
}

fn io_message(e: &io::Error) -> String {
    match e.raw_os_error() {
        // ENOSPC (Linux), ERROR_DISK_FULL / ERROR_HANDLE_DISK_FULL (Windows).
        Some(28) | Some(112) | Some(39) => "the disk is full".into(),
        _ => e.to_string(),
    }
}

/// Copy `source` into `out` in `format`.
pub fn write<W: Write + Seek>(
    source: &mut dyn Source,
    out: W,
    format: Format,
    duration: Duration,
    ctl: &Control,
) -> Result<W, DownloadError> {
    enum Sink<W: Write + Seek> {
        Mp4(Mp4Sink<W>),
        Raw(W),
    }
    let mut sink = match format {
        Format::Mp4 => Sink::Mp4(Mp4Sink::new(out)),
        Format::Original => Sink::Raw(out),
    };
    let media = |e: MediaError| DownloadError::Failed(e.to_string());
    let total = duration.as_micros().max(1);
    loop {
        if ctl.cancel.load(Ordering::Relaxed) {
            return Err(DownloadError::Cancelled);
        }
        let unit = match source.next(Duration::from_millis(200)).map_err(media)? {
            Next::Unit(u) => u,
            Next::Pending => continue,
            Next::End => break,
        };
        if let Some(p) = unit.pts {
            let done = (p.as_micros() * 1000 / total).min(1000) as u32;
            ctl.permille.store(done, Ordering::Relaxed);
        }
        match &mut sink {
            Sink::Mp4(s) => s.push(&unit).map_err(media)?,
            Sink::Raw(w) => w
                .write_all(&unit.data)
                .map_err(|e| DownloadError::Failed(io_message(&e)))?,
        }
    }
    let out = match sink {
        Sink::Mp4(s) => s.finish().map_err(|e| match e {
            MediaError::Source(m) if m.contains("No space") || m.contains("os error 28") => {
                DownloadError::Failed("the disk is full".into())
            }
            e => media(e),
        })?,
        Sink::Raw(w) => w,
    };
    ctl.permille.store(1000, Ordering::Relaxed);
    Ok(out)
}

/// Download into `dest` via `dest.part`; on cancel or any failure (including
/// a full disk) the partial file is removed.
pub fn to_file(
    source: &mut dyn Source,
    dest: &Path,
    format: Format,
    duration: Duration,
    ctl: &Control,
) -> Result<PathBuf, DownloadError> {
    let part = part_path(dest);
    let result = (|| {
        let file = File::create(&part).map_err(|e| DownloadError::Failed(io_message(&e)))?;
        let w = write(source, BufWriter::new(file), format, duration, ctl)?;
        let file = w
            .into_inner()
            .map_err(|e| DownloadError::Failed(io_message(e.error())))?;
        file.sync_all()
            .map_err(|e| DownloadError::Failed(io_message(&e)))?;
        drop(file);
        if dest.exists() {
            return Err(DownloadError::Failed(format!(
                "{} appeared meanwhile",
                dest.display()
            )));
        }
        fs::rename(&part, dest).map_err(|e| DownloadError::Failed(io_message(&e)))
    })();
    match result {
        Ok(()) => Ok(dest.to_path_buf()),
        Err(e) => {
            let _ = fs::remove_file(&part);
            Err(e)
        }
    }
}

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

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use chrono::NaiveDate;
    use media::{AccessUnit, MemorySource};

    use super::*;

    fn t() -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 12, 16)
            .and_then(|d| d.and_hms_opt(20, 43, 55))
            .expect("t")
    }

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let p = std::env::temp_dir().join(format!("viewer-dl-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).expect("mkdir");
            Self(p)
        }
        fn files(&self) -> Vec<String> {
            let mut v: Vec<String> = fs::read_dir(&self.0)
                .expect("dir")
                .map(|e| e.expect("e").file_name().to_string_lossy().into_owned())
                .collect();
            v.sort();
            v
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn units(n: u64) -> Vec<AccessUnit> {
        (0..n)
            .map(|i| AccessUnit {
                data: vec![0, 0, 0, 1, 0x41, i as u8],
                keyframe: i == 0,
                pts: Some(Duration::from_millis(100 * i)),
            })
            .collect()
    }

    #[test]
    fn names_are_safe_and_never_overwrite() {
        assert_eq!(
            file_name("CH2", t(), Format::Mp4),
            "CH2_2026-12-16_20-43-55.mp4"
        );
        assert_eq!(
            file_name("Front: door/1?", t(), Format::Original),
            "Front_ door_1__2026-12-16_20-43-55.h264"
        );
        assert_eq!(
            file_name(" . ", t(), Format::Mp4),
            "camera_2026-12-16_20-43-55.mp4"
        );
        let dir = TempDir::new("names");
        let name = file_name("CH2", t(), Format::Mp4);
        let first = unique_path(&dir.0, &name);
        fs::write(&first, b"existing").expect("write");
        let second = unique_path(&dir.0, &name);
        assert_eq!(
            second.file_name().and_then(|n| n.to_str()),
            Some("CH2_2026-12-16_20-43-55 (2).mp4")
        );
        assert_eq!(fs::read(&first).expect("read"), b"existing");
    }

    #[test]
    fn original_stream_is_written_unchanged() {
        let dir = TempDir::new("raw");
        let dest = dir.0.join("x.h264");
        let us = units(10);
        let expected: Vec<u8> = us.iter().flat_map(|u| u.data.clone()).collect();
        let ctl = Control::default();
        let mut src = MemorySource::new(us);
        to_file(
            &mut src,
            &dest,
            Format::Original,
            Duration::from_millis(900),
            &ctl,
        )
        .expect("download");
        assert_eq!(fs::read(&dest).expect("read"), expected);
        assert_eq!(ctl.permille.load(Ordering::Relaxed), 1000);
        assert_eq!(dir.files(), ["x.h264"], "no .part left");
    }

    #[test]
    fn cancel_and_failure_leave_no_file() {
        let dir = TempDir::new("cancel");
        let ctl = Control::default();
        ctl.cancel.store(true, Ordering::Relaxed);
        let mut src = MemorySource::new(units(5));
        let r = to_file(
            &mut src,
            &dir.0.join("a.h264"),
            Format::Original,
            Duration::from_secs(1),
            &ctl,
        );
        assert_eq!(r, Err(DownloadError::Cancelled));

        struct Broken;
        impl Source for Broken {
            fn next(&mut self, _: Duration) -> Result<Next, MediaError> {
                Err(MediaError::Unreachable("connection reset".into()))
            }
        }
        let r = to_file(
            &mut Broken,
            &dir.0.join("b.mp4"),
            Format::Mp4,
            Duration::from_secs(1),
            &Control::default(),
        );
        assert!(
            matches!(r, Err(DownloadError::Failed(ref m)) if m.contains("connection reset")),
            "{r:?}"
        );
        assert!(dir.files().is_empty(), "{:?}", dir.files());
    }

    /// A writer that fails like a full disk after `room` bytes.
    struct Full {
        room: usize,
        inner: Cursor<Vec<u8>>,
    }
    impl Write for Full {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            if self.inner.get_ref().len() + b.len() > self.room {
                return Err(io::Error::from_raw_os_error(28));
            }
            self.inner.write(b)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    impl Seek for Full {
        fn seek(&mut self, p: io::SeekFrom) -> io::Result<u64> {
            self.inner.seek(p)
        }
    }

    #[test]
    fn a_full_disk_is_reported_as_such() {
        let mut src = MemorySource::new(units(50));
        let out = Full {
            room: 40,
            inner: Cursor::new(Vec::new()),
        };
        let r = write(
            &mut src,
            out,
            Format::Original,
            Duration::from_secs(5),
            &Control::default(),
        );
        assert!(
            matches!(r, Err(DownloadError::Failed(ref m)) if m == "the disk is full"),
            "{:?}",
            r.err()
        );
    }
}
