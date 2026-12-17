//! The demo flavour's core (`--features demo`): synthetic cameras and
//! recordings, with no recorder and no network.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::connection::tests::wait;
use crate::core::lock;
use crate::core::tests::TempDir;
use crate::{
    Core, DateRange, LiveTileListener, RecordingRow, SearchFilters, SearchListener, SearchOutcome,
    TileStatus, TileUpdate,
};

#[derive(Default)]
struct Found(Mutex<(Vec<RecordingRow>, Option<SearchOutcome>)>);
impl SearchListener for Found {
    fn on_recordings(&self, added: Vec<RecordingRow>) {
        lock(&self.0).0.extend(added);
    }
    fn on_finished(&self, outcome: SearchOutcome) {
        lock(&self.0).1 = Some(outcome);
    }
}

#[derive(Default)]
struct Tile(Mutex<Option<TileUpdate>>);
impl LiveTileListener for Tile {
    fn on_update(&self, update: TileUpdate) {
        *lock(&self.0) = Some(update);
    }
}

fn wait_until(what: &str, f: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn the_demo_lists_recordings_and_shows_live_cameras_without_a_recorder() {
    let dir = TempDir::new("demo");
    let core = Core::new(dir.path("files"), dir.path("logs"), None).expect("core");
    let profile = core.load_profile().expect("profile");
    assert!(
        profile.channels.iter().all(|c| c.selected),
        "eight demo cameras"
    );
    let connected = wait(core.clone().connect(None)).expect("no password needed");
    assert_eq!(connected.recorder.model.as_deref(), Some("Demo recorder"));
    assert!(
        !connected.recorder.is_mock,
        "the demo is not marked as a mock"
    );
    assert_eq!(connected.recorder.cameras[0].name, "Driveway");

    let found = Arc::new(Found::default());
    let _search = core
        .search(
            SearchFilters {
                cameras: (1..=8).collect(),
                range: DateRange::AllRetained,
                kind: None,
            },
            found.clone(),
        )
        .expect("search");
    wait_until("the search", || lock(&found.0).1.is_some());
    let (rows, outcome) = lock(&found.0).clone();
    assert_eq!(outcome, Some(SearchOutcome::Complete));
    assert!(rows.len() > 100, "{} recordings", rows.len());

    let tile = Arc::new(Tile::default());
    let live = core.open_live(1, false, tile.clone()).expect("live");
    wait_until("a live demo camera", || {
        lock(&tile.0)
            .as_ref()
            .is_some_and(|u| u.status == TileStatus::Live)
    });
    live.close();
}
