//! The app's logs (design decision 7): the shared redacting, daily-rotated
//! files (seven days) in the app-private log folder; debug builds also log
//! to logcat, through the same redaction.

use std::path::Path;
use std::sync::Once;

#[cfg(target_os = "android")]
use recorder_core::redact::redact;
use viewer_core::logging::{appender, subscriber};

static INIT: Once = Once::new();

/// Install logging into `dir` once per process. Failures never stop the app.
pub(crate) fn init(dir: &Path) {
    INIT.call_once(|| {
        match appender(dir) {
            Ok(files) => {
                #[cfg(all(target_os = "android", debug_assertions))]
                let writer = {
                    use tracing_subscriber::fmt::writer::MakeWriterExt;
                    files.and(logcat::Logcat)
                };
                #[cfg(not(all(target_os = "android", debug_assertions)))]
                let writer = files;
                let _ = tracing::subscriber::set_global_default(subscriber(writer));
            }
            Err(e) => eprintln!("logging disabled: {e}"),
        }
        // On Android stderr goes nowhere: the log is the only record.
        #[cfg(target_os = "android")]
        std::panic::set_hook(Box::new(|info| {
            let report = redact(&info.to_string()).into_owned();
            tracing::error!(target: "panic", "{report}");
        }));
    });
}

#[cfg(all(target_os = "android", debug_assertions))]
mod logcat {
    use std::ffi::CString;
    use std::io::{self, Write};

    use tracing_subscriber::fmt::MakeWriter;

    /// Writes each (already redacted) event to logcat.
    pub struct Logcat;

    pub struct LogcatWriter(Vec<u8>);

    impl Write for LogcatWriter {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            self.0.extend_from_slice(data);
            Ok(data.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Drop for LogcatWriter {
        fn drop(&mut self) {
            let text: Vec<u8> = self.0.iter().copied().filter(|&b| b != 0).collect();
            if let (Ok(tag), Ok(text)) = (CString::new("SwannDvrViewer"), CString::new(text)) {
                // SAFETY: both are valid C strings for the duration of the call.
                unsafe {
                    ndk_sys::__android_log_write(
                        ndk_sys::android_LogPriority::ANDROID_LOG_INFO.0 as _,
                        tag.as_ptr(),
                        text.as_ptr(),
                    );
                }
            }
        }
    }

    impl<'a> MakeWriter<'a> for Logcat {
        type Writer = LogcatWriter;
        fn make_writer(&'a self) -> LogcatWriter {
            LogcatWriter(Vec::new())
        }
    }
}
