//! Test Connection against the labelled mock backend (task 5.4).

use chrono::{Duration, TimeZone, Utc};
use recorder_core::connection::{failure_message, test_connection, Check, ConnectionReport};
use recorder_core::*;
use test_support::{generate_recordings, MockBackend};

fn t0() -> Timestamp {
    Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0)
        .single()
        .expect("t0")
}

fn backend() -> MockBackend {
    let chans: Vec<ChannelId> = (1..=4).filter_map(ChannelId::new).collect();
    MockBackend::new(
        MockBackend::default_channels(),
        generate_recordings(&chans, t0(), Duration::hours(1), Duration::minutes(10), 48),
    )
}

fn creds() -> Credentials {
    Credentials::new("admin", "mock-password")
}

async fn run(b: &MockBackend) -> Result<ConnectionReport, BackendError> {
    test_connection(b, &Profile::default(), &creds(), t0() + Duration::hours(30)).await
}

#[tokio::test]
async fn all_three_capabilities_are_exercised() {
    let b = backend();
    let r = run(&b).await.expect("connects");
    assert!(r.capabilities.is_mock);
    assert_eq!(
        (r.live.clone(), r.search.clone(), r.replay.clone()),
        (Check::Available, Check::Available, Check::Available)
    );
    assert_eq!(r.probe_channel.get(), 1);
    assert_eq!(
        b.open_session_count(),
        0,
        "live and replay checks closed their sessions"
    );
}

#[tokio::test]
async fn live_works_but_archive_unavailable() {
    let b = backend();
    b.faults.lock().expect("lock").capabilities = Some(Capabilities {
        live: true,
        notes: vec!["no archive interface verified".into()],
        ..Default::default()
    });
    let r = run(&b).await.expect("connects");
    assert_eq!(r.live, Check::Available);
    for c in [&r.search, &r.replay] {
        match c {
            Check::Unavailable(why) => {
                assert!(why.contains("no archive interface verified"), "{why}")
            }
            other => panic!("expected unavailable, got {other:?}"),
        }
    }
}

#[tokio::test]
async fn replay_is_not_claimed_without_a_recording_to_try() {
    let b = MockBackend::new(MockBackend::default_channels(), Vec::new());
    let r = run(&b).await.expect("connects");
    assert_eq!(r.search, Check::Available);
    assert!(matches!(r.replay, Check::NotChecked(_)), "{:?}", r.replay);
    assert!(!r.replay.is_available());
}

#[tokio::test]
async fn connect_failures_stay_distinct() {
    let cases = [
        BackendError::InvalidCredentials,
        BackendError::PermissionDenied("live view".into()),
        BackendError::Unreachable("connection refused".into()),
        BackendError::UnsupportedFirmware("SRV9.9.9".into()),
    ];
    let mut messages = Vec::new();
    for e in cases {
        let b = backend();
        b.faults.lock().expect("lock").connect_error = Some(e.clone());
        let got = run(&b).await.expect_err("connect fails");
        assert_eq!(got, e);
        messages.push(failure_message(&got));
    }
    messages.sort();
    messages.dedup();
    assert_eq!(messages.len(), 4, "each failure has its own message");
    assert!(messages.iter().all(|m| !m.contains("mock-password")));
}

#[tokio::test]
async fn live_permission_error_is_reported_per_capability() {
    let b = backend();
    b.faults.lock().expect("lock").live_error =
        Some(BackendError::PermissionDenied("live view".into()));
    let r = run(&b).await.expect("connects");
    assert_eq!(
        r.live,
        Check::Failed(BackendError::PermissionDenied("live view".into()))
    );
    assert!(r.live.to_string().contains("not allowed to use live view"));
    assert_eq!(r.search, Check::Available, "other checks still run");
}

#[tokio::test]
async fn probe_skips_selected_channels_without_a_camera() {
    let mut chans = MockBackend::default_channels();
    chans[0].available = Some(false); // CH1 has no camera here
    let b = MockBackend::new(chans, Vec::new());
    let r = run(&b).await.expect("connects");
    assert_eq!(
        r.probe_channel.get(),
        2,
        "CH1 is empty, CH2 is next selected"
    );

    let mut p = Profile::default();
    for n in 2..=4 {
        p.set_selected(ChannelId::new(n).expect("ch"), false);
    }
    p.set_selected(ChannelId::new(6).expect("ch"), true);
    let r = test_connection(&b, &p, &creds(), t0())
        .await
        .expect("connects");
    assert_eq!(
        r.probe_channel.get(),
        1,
        "all selected are empty: first selected"
    );
}
