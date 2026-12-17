//! The log files after a connection attempt hold no password and no
//! authenticated address (android-app spec, "Android diagnostics").
// The demo build never connects to a recorder.
#![cfg(not(feature = "demo"))]

use std::time::Duration;

use mobile_ffi::{Core, CoreError};

fn wait<F: std::future::Future>(f: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime")
        .block_on(f)
}

#[test]
fn a_failed_connection_is_logged_without_secrets() {
    let dir = std::env::temp_dir().join(format!("mobile-ffi-logs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let logs = dir.join("logs");
    let core = Core::new(
        dir.join("files").display().to_string(),
        logs.display().to_string(),
        None,
    )
    .expect("core");
    // A port nothing listens on: the sign-in fails as unreachable.
    let closed = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .expect("port")
        .port();
    let mut profile = core.load_profile().expect("profile");
    profile.host = "127.0.0.1".into();
    profile.client_port = closed;
    core.save_profile(profile.clone()).expect("save");
    let password = "Lg-5ecret-pw!";

    let tested = wait(core.clone().test_connection(profile, Some(password.into())));
    assert!(
        matches!(tested, Err(CoreError::Unreachable { .. })),
        "{tested:?}"
    );
    let connected = wait(core.clone().connect(Some(password.into())));
    assert!(
        matches!(connected, Err(CoreError::Unreachable { .. })),
        "{connected:?}"
    );
    // As a stream's address would be logged on failure.
    tracing::warn!("stream failed: rtsp://admin:{password}@127.0.0.1:554/ch01/1");
    std::thread::sleep(Duration::from_millis(200));
    drop(core);

    let text: String = std::fs::read_dir(&logs)
        .expect("log folder")
        .map(|e| std::fs::read_to_string(e.expect("entry").path()).expect("read"))
        .collect();
    assert!(text.contains("signing in to 127.0.0.1"), "{text}");
    assert!(
        text.contains("sign-in failed: recorder unreachable"),
        "{text}"
    );
    assert!(
        text.contains("rtsp://<redacted>@127.0.0.1:554/ch01/1"),
        "{text}"
    );
    for leak in [password, "admin:"] {
        assert!(!text.contains(leak), "{leak:?} in the log:\n{text}");
    }
    std::fs::remove_dir_all(&dir).expect("cleanup");
}
