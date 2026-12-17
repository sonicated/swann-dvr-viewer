//! Opt-in hardware test: archive bounds and search on the real DVR.
//!
//! `cargo test -p swann --test dvr_archive -- --ignored --nocapture`
//!
//! Credentials from `SWANN_PASSWORD` or the git-ignored `probe.local.toml`;
//! skipped without them. Read-only.

use recorder_core::backend::RecorderBackend;
use recorder_core::{ChannelId, ConnectionConfig, Credentials, RecordingQuery};
use swann::backend::SwannBackend;

/// The recorder refuses a replay on a second sign-in while another replays
/// (ack 322), so these tests, each with its own sign-in, run one at a time.
static DVR: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn local(key: &str) -> Option<String> {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../probe.local.toml");
    let text = std::fs::read_to_string(path).ok()?;
    text.lines().find_map(|l| {
        let (k, v) = l.split_once('=')?;
        let v = v.trim().trim_matches('"');
        (k.trim() == key && !v.is_empty()).then(|| v.to_string())
    })
}

#[tokio::test]
#[ignore = "needs the DVR and credentials"]
async fn archive_bounds_cover_the_oldest_and_newest_recordings() {
    let _one_at_a_time = DVR.lock().await;
    let Some(password) = std::env::var("SWANN_PASSWORD")
        .ok()
        .or_else(|| local("password"))
    else {
        eprintln!("skipped: no SWANN_PASSWORD or probe.local.toml");
        return;
    };
    let mut cfg = ConnectionConfig::default();
    if let Some(h) = local("host") {
        cfg.host = h;
    }
    let creds = Credentials::new(local("user").unwrap_or_else(|| "admin".into()), password);
    let b = SwannBackend::new();
    let s = b.connect(&cfg, &creds).await.expect("connect");
    let t = std::time::Instant::now();
    let bounds = b
        .get_archive_bounds(&s)
        .await
        .expect("bounds")
        .expect("the DVR has recordings");
    eprintln!(
        "bounds {} .. {} ({} days) in {:.1} s",
        bounds.start,
        bounds.end,
        (bounds.end - bounds.start).num_days(),
        t.elapsed().as_secs_f64()
    );
    assert!(bounds.start < bounds.end);

    // Nothing in the week before the first day; something on the first and
    // last days.
    let ch: Vec<ChannelId> = ChannelId::all().collect();
    let day = chrono::Duration::days(1);
    let count = |start, end| {
        let q = RecordingQuery {
            channels: ch.clone(),
            start,
            end,
            kind: None,
        };
        let (b, s) = (&b, &s);
        async move {
            b.search_recordings(s, &q, None)
                .await
                .expect("search")
                .items
                .len()
        }
    };
    let before = count(bounds.start - day * 7, bounds.start).await;
    let first = count(bounds.start, bounds.start + day).await;
    let last = count(bounds.end - day, bounds.end).await;
    eprintln!("week before: {before}, first day: {first}, last day: {last}");
    assert_eq!(before, 0, "recordings before the reported start");
    assert!(first > 0 && last > 0);
    b.disconnect(s).await.expect("disconnect");
}

#[tokio::test]
#[ignore = "needs the DVR and credentials"]
async fn a_recording_replays_and_seeks() {
    let _one_at_a_time = DVR.lock().await;
    use media::{OpenH264Decoder, Pacing, Player, PlayerOptions, PlayerState};
    use std::time::{Duration, Instant};

    let Some(password) = std::env::var("SWANN_PASSWORD")
        .ok()
        .or_else(|| local("password"))
    else {
        eprintln!("skipped: no SWANN_PASSWORD or probe.local.toml");
        return;
    };
    let mut cfg = ConnectionConfig::default();
    if let Some(h) = local("host") {
        cfg.host = h;
    }
    let creds = Credentials::new(local("user").unwrap_or_else(|| "admin".into()), password);
    let b = SwannBackend::new();
    let s = b.connect(&cfg, &creds).await.expect("connect");
    let bounds = b
        .get_archive_bounds(&s)
        .await
        .expect("bounds")
        .expect("recordings");
    let q = RecordingQuery {
        channels: vec![ChannelId::new(1).expect("ch1")],
        start: bounds.end - chrono::Duration::days(1),
        end: bounds.end,
        kind: None,
    };
    let page = b.search_recordings(&s, &q, None).await.expect("search");
    // A recording of at least 20 s, so there is somewhere to seek to.
    let rec = page
        .items
        .iter()
        .find(|r| r.duration.is_some_and(|d| d >= Duration::from_secs(20)))
        .expect("a recording of 20 s or more on CH1");
    let length = rec.duration.expect("duration");
    let source = b.replay_source(&s, &rec.id).expect("replay");
    let player = Player::open(
        Box::new(source),
        Box::new(OpenH264Decoder::new().expect("decoder")),
        PlayerOptions {
            pacing: Pacing::Live,
            on_frame: None,
        },
    )
    .expect("player");
    let wait = |what: &str, f: &dyn Fn(&Player) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !f(&player) {
            if let PlayerState::Failed(e) = player.state() {
                panic!("{what}: {e}");
            }
            assert!(Instant::now() < deadline, "timed out: {what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let t = Instant::now();
    wait("first picture", &|p| p.position().is_some());
    let first = t.elapsed();
    let picture = player.take_picture().expect("picture");
    let start_pos = player.position().expect("position");
    assert!(
        start_pos < Duration::from_secs(2),
        "starts at the beginning: {start_pos:?}"
    );

    player.pause();
    let target = length / 2;
    player.seek(target).expect("seek");
    wait("seek picture", &|p| {
        p.position().is_some_and(|x| x >= target)
    });
    let at = player.position().expect("position");
    assert!(
        at < target + Duration::from_secs(3),
        "seek to {target:?} landed at {at:?}"
    );
    let stats = player.stats();
    assert_eq!(stats.decode_errors, 0);
    eprintln!(
        "{} ({:?}): first picture {:.2} s, {}x{}; seek to {:.0} s landed at {:.1} s; {} pictures",
        rec.id.0,
        length,
        first.as_secs_f64(),
        picture.width,
        picture.height,
        target.as_secs_f64(),
        at.as_secs_f64(),
        stats.published
    );
    let t = Instant::now();
    player.stop();
    assert!(
        t.elapsed() < Duration::from_secs(1),
        "stop took {:?}",
        t.elapsed()
    );
    b.disconnect(s).await.expect("disconnect");
}

/// Regression: a seek after 30 s paused used to be refused (ack 1) because
/// the idle sign-in had expired; the backend now keeps it alive.
#[tokio::test]
#[ignore = "needs the DVR and credentials"]
async fn seek_after_a_long_pause_still_works() {
    let _one_at_a_time = DVR.lock().await;
    use media::{OpenH264Decoder, Pacing, Player, PlayerOptions, PlayerState};
    use std::time::{Duration, Instant};

    let Some(password) = std::env::var("SWANN_PASSWORD")
        .ok()
        .or_else(|| local("password"))
    else {
        eprintln!("skipped: no SWANN_PASSWORD or probe.local.toml");
        return;
    };
    let mut cfg = ConnectionConfig::default();
    if let Some(h) = local("host") {
        cfg.host = h;
    }
    let creds = Credentials::new(local("user").unwrap_or_else(|| "admin".into()), password);
    let b = SwannBackend::new();
    let s = b.connect(&cfg, &creds).await.expect("connect");
    let bounds = b
        .get_archive_bounds(&s)
        .await
        .expect("bounds")
        .expect("recordings");
    let q = RecordingQuery {
        channels: vec![ChannelId::new(2).expect("ch2")],
        start: bounds.end - chrono::Duration::days(1),
        end: bounds.end,
        kind: None,
    };
    let page = b.search_recordings(&s, &q, None).await.expect("search");
    let rec = page
        .items
        .iter()
        .find(|r| r.duration.is_some_and(|d| d >= Duration::from_secs(30)))
        .expect("a recording of 30 s or more on CH2");
    let source = b.replay_source(&s, &rec.id).expect("replay");
    // As in the app: the opener's session handle goes away, the replay keeps
    // the sign-in.
    drop(s);
    let player = Player::open(
        Box::new(source),
        Box::new(OpenH264Decoder::new().expect("decoder")),
        PlayerOptions {
            pacing: Pacing::Realtime,
            on_frame: None,
        },
    )
    .expect("player");
    let deadline = Instant::now() + Duration::from_secs(10);
    while player.position().is_none() {
        assert!(Instant::now() < deadline, "no first picture");
        std::thread::sleep(Duration::from_millis(20));
    }
    player.pause();
    std::thread::sleep(Duration::from_secs(30));
    let target = Duration::from_secs(24);
    player.seek(target).expect("seek");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !player.position().is_some_and(|p| p >= target) {
        if let PlayerState::Failed(e) = player.state() {
            panic!("seek after the pause failed: {e}");
        }
        assert!(Instant::now() < deadline, "no picture after the seek");
        std::thread::sleep(Duration::from_millis(20));
    }
    eprintln!("seek after 30 s paused: ok at {:?}", player.position());
    player.stop();
}
