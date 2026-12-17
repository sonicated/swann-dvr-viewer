//! Opt-in hardware test (task 6.1): live CH1 from the real DVR.
//!
//! `cargo test -p media --test dvr_live -- --ignored`
//!
//! Credentials come from `SWANN_PASSWORD` or the git-ignored
//! `probe.local.toml` at the workspace root (`host`, `user`, `password`);
//! nothing is printed. Without them the test is skipped, not failed.

use std::time::{Duration, Instant};

use media::rtsp::{RtspOptions, RtspSource};
use media::{OpenH264Decoder, Pacing, Player, PlayerOptions, PlayerState};
use recorder_core::{ChannelId, ConnectionConfig, Credentials, StreamQuality};

fn local(key: &str) -> Option<String> {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../probe.local.toml");
    let text = std::fs::read_to_string(path).ok()?;
    text.lines().find_map(|l| {
        let (k, v) = l.split_once('=')?;
        let v = v.trim().trim_matches('"');
        (k.trim() == key && !v.is_empty()).then(|| v.to_string())
    })
}

#[test]
#[ignore = "needs the DVR and credentials"]
fn live_channel_1_plays() {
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
    let ch1 = ChannelId::new(1).expect("ch1");

    for (quality, size) in [
        (StreamQuality::Sub, (704, 480)),
        (StreamQuality::Main, (2560, 1944)),
    ] {
        let source = RtspSource::open(
            &cfg.rtsp_descriptor(ch1, quality),
            &creds,
            RtspOptions::default(),
        )
        .expect("open");
        let player = Player::open(
            Box::new(source),
            Box::new(OpenH264Decoder::new().expect("decoder")),
            PlayerOptions {
                pacing: Pacing::Live,
                on_frame: None,
            },
        )
        .expect("player");
        let start = Instant::now();
        let mut first = None;
        let mut sizes = Vec::new();
        while start.elapsed() < Duration::from_secs(8) {
            if let PlayerState::Failed(e) = player.state() {
                panic!("{quality:?}: {e}");
            }
            if let Some(p) = player.take_picture() {
                first.get_or_insert(start.elapsed());
                sizes.push((p.width, p.height));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let stats = player.stats();
        let first = first.unwrap_or_else(|| panic!("{quality:?}: no picture in 8 s"));
        assert!(
            first < Duration::from_secs(5),
            "{quality:?}: first picture after {first:?}"
        );
        assert!(sizes.iter().all(|&s| s == size), "{quality:?}: {sizes:?}");
        assert!(stats.published >= 10, "{quality:?}: {stats:?}");
        assert_eq!(stats.decode_errors, 0, "{quality:?}");
        let t = Instant::now();
        player.stop();
        assert!(
            t.elapsed() < Duration::from_secs(1),
            "{quality:?}: stop took {:?}",
            t.elapsed()
        );
        eprintln!(
            "{quality:?}: first picture {:.2} s, {} pictures in 8 s, {}x{}",
            first.as_secs_f64(),
            stats.published,
            size.0,
            size.1
        );
    }
}
