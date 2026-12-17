//! Recordings tab: filter panel, state banners and a virtualized, sortable
//! table of search results.

pub mod download;
pub mod model;
pub mod playback;
pub mod search;

use std::collections::BTreeMap;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use eframe::egui::{self, Color32, RichText};
use egui_extras::{Column, DatePickerButton, TableBuilder};
use recorder_core::planner::CancelToken;
use recorder_core::search::SortOrder;
use recorder_core::time::RecorderClock;
use recorder_core::{ChannelId, Profile, Recording, RecordingId, RecordingKind};

use model::{Banner, Filters, QuickRange, SearchState};
use playback::{Nav, Opener, PlaybackView};
use search::{SearchUpdate, Starter};

const ROW_HEIGHT: f32 = 22.0;

pub struct RecordingsView {
    filters: Filters,
    clock: RecorderClock,
    names: BTreeMap<ChannelId, String>,
    event_kinds: bool,
    is_mock: bool,
    starter: Starter,
    state: SearchState,
    updates: Option<Receiver<SearchUpdate>>,
    cancel: Option<CancelToken>,
    order: SortOrder,
    /// Sorted rows, rebuilt only when results or order change.
    rows: Vec<Recording>,
    rows_dirty: bool,
    selected: Option<RecordingId>,
    /// Table scroll offset, kept across tab switches.
    scroll: f32,
    restore_scroll: bool,
    searched_once: bool,
    input_error: Option<String>,
    /// Rows laid out in the last frame (virtualization check).
    rows_drawn: usize,
    playback: PlaybackView,
    seek_capability: bool,
    /// Scroll the table to the selected row (after previous/next).
    reveal_selected: bool,
}

impl RecordingsView {
    pub fn new(
        profile: &Profile,
        clock: RecorderClock,
        event_kinds: bool,
        is_mock: bool,
        starter: Starter,
        opener: Opener,
        seek_capability: bool,
    ) -> Self {
        let today = clock.to_local(chrono::Utc::now()).date();
        Self {
            filters: Filters::new(profile.selected_channels(), today),
            clock,
            names: ChannelId::all()
                .map(|id| (id, profile.display_name(id, None)))
                .collect(),
            event_kinds,
            is_mock,
            starter,
            state: SearchState::Idle,
            updates: None,
            cancel: None,
            order: SortOrder::NewestFirst,
            rows: Vec::new(),
            rows_dirty: false,
            selected: None,
            scroll: 0.0,
            restore_scroll: false,
            searched_once: false,
            input_error: None,
            rows_drawn: 0,
            playback: PlaybackView::new(opener, clock),
            seek_capability,
            reveal_selected: false,
        }
    }

    /// The tab became visible again: restore the list position.
    pub fn shown(&mut self) {
        self.restore_scroll = true;
    }

    /// Leaving the tab stops playback (one heavy activity at a time); the
    /// selection and position are kept.
    pub fn hidden(&mut self) {
        self.playback.close();
    }

    /// The app is closing: stop playback and cancel any download cleanly.
    pub fn shutdown(&mut self) {
        self.cancel_search();
        self.playback.close();
        self.playback.cancel_download_and_wait();
    }

    /// Playback is showing the video alone, filling the screen.
    pub fn playback_fullscreen(&self) -> bool {
        self.playback.is_video_fullscreen()
    }

    pub fn playback_fullscreen_ui(&mut self, ui: &mut egui::Ui) {
        self.playback.fullscreen_ui(ui);
    }

    fn camera_name(&self, r: &Recording) -> String {
        self.names
            .get(&r.channel_id)
            .cloned()
            .unwrap_or_else(|| r.channel_id.to_string())
    }

    /// Play a row of the current list.
    pub fn play_index(&mut self, i: usize) {
        if let Some(r) = self.rows.get(i).cloned() {
            self.selected = Some(r.id.clone());
            let name = self.camera_name(&r);
            self.playback.open(r, name);
        }
    }

    fn navigate(&mut self, nav: Nav) {
        let Some(current) = self.playback.recording().map(|r| r.id.clone()) else {
            return;
        };
        let Some(i) = self.rows.iter().position(|r| r.id == current) else {
            return;
        };
        let next = match nav {
            Nav::Previous => i.checked_sub(1),
            Nav::Next => (i + 1 < self.rows.len()).then_some(i + 1),
        };
        if let Some(n) = next {
            self.play_index(n);
            self.reveal_selected = true;
        }
    }

    pub fn is_searching(&self) -> bool {
        self.updates.is_some()
    }

    /// Start a search with the current filters, replacing any running one.
    /// This is also Refresh: earlier results are dropped, not reused.
    pub fn search(&mut self) {
        let request = match model::request(&self.filters, &self.clock, chrono::Utc::now()) {
            Ok(r) => r,
            Err(e) => {
                self.input_error = Some(e);
                return;
            }
        };
        self.input_error = None;
        if let Some(c) = self.cancel.take() {
            c.cancel();
        }
        let (tx, rx) = mpsc::channel();
        let cancel = CancelToken::new();
        (self.starter)(request, cancel.clone(), tx);
        self.updates = Some(rx);
        self.cancel = Some(cancel);
        self.state = SearchState::Idle;
        self.rows.clear();
        self.selected = None;
        self.scroll = 0.0;
        self.restore_scroll = true;
        self.searched_once = true;
    }

    pub fn cancel_search(&mut self) {
        if let Some(c) = &self.cancel {
            c.cancel();
        }
    }

    fn poll(&mut self) {
        let Some(rx) = &self.updates else {
            return;
        };
        loop {
            match rx.try_recv() {
                Ok(SearchUpdate::Progress(r)) => {
                    self.state = SearchState::Running(r);
                    self.rows_dirty = true;
                }
                Ok(SearchUpdate::Done(result)) => {
                    self.state = match result {
                        Ok(r) => SearchState::Finished(r),
                        Err(e) => SearchState::Failed(e),
                    };
                    self.rows_dirty = true;
                    self.finish();
                    return;
                }
                Ok(SearchUpdate::NeedsRange(why)) => {
                    self.state = SearchState::NeedsRange(why);
                    self.filters.range = QuickRange::Custom;
                    self.finish();
                    return;
                }
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    self.finish();
                    return;
                }
            }
        }
    }

    fn finish(&mut self) {
        self.updates = None;
        self.cancel = None;
    }

    fn refresh_rows(&mut self) {
        if self.rows_dirty {
            self.rows = self
                .state
                .results()
                .map(|r| model::sorted(r, self.order))
                .unwrap_or_default();
            self.rows_dirty = false;
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        #[cfg(debug_assertions)]
        if !self.searched_once
            && std::env::var("SWANN_VIEWER_PLAY_FIRST").is_ok_and(|v| v.starts_with("yesterday"))
        {
            self.filters.range = QuickRange::Yesterday;
        }
        if !self.searched_once {
            self.search();
        }
        self.poll();
        self.refresh_rows();
        // Development only: play the first result for unattended checks.
        #[cfg(debug_assertions)]
        if std::env::var_os("SWANN_VIEWER_PLAY_FIRST").is_some()
            && matches!(self.state, SearchState::Finished(_))
            && self.playback.recording().is_none()
            && !self.rows.is_empty()
        {
            self.play_index(0);
            if std::env::var("SWANN_VIEWER_PLAY_FIRST").is_ok_and(|v| v.ends_with("fullscreen")) {
                self.playback.enter_fullscreen(ui.ctx());
            }
        }
        if self.is_searching() {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(200));
        }
        egui::SidePanel::left("recording-filters")
            .resizable(false)
            .exact_width(230.0)
            .show_inside(ui, |ui| self.filter_panel(ui));
        egui::CentralPanel::default().show_inside(ui, |ui| {
            for b in model::banners(&self.state, self.is_mock) {
                banner(ui, &b);
            }
            if self.playback.recording().is_some() {
                let h = (ui.available_height() * 0.62).max(200.0);
                let nav = ui
                    .allocate_ui(egui::vec2(ui.available_width(), h), |ui| {
                        self.playback.ui(ui, self.seek_capability)
                    })
                    .inner;
                if let Some(n) = nav {
                    self.navigate(n);
                }
                ui.separator();
            }
            self.table(ui);
        });
    }

    fn filter_panel(&mut self, ui: &mut egui::Ui) {
        ui.heading("Cameras");
        ui.horizontal(|ui| {
            if ui.small_button("Select all").clicked() {
                self.filters.channels = ChannelId::all().collect();
            }
            if ui.small_button("Clear").clicked() {
                self.filters.channels.clear();
            }
        });
        for (id, name) in &self.names {
            let mut on = self.filters.channels.contains(id);
            if ui.checkbox(&mut on, name).changed() {
                if on {
                    self.filters.channels.push(*id);
                    self.filters.channels.sort();
                } else {
                    self.filters.channels.retain(|c| c != id);
                }
            }
        }
        ui.separator();
        ui.heading("When");
        for r in QuickRange::ALL {
            ui.radio_value(&mut self.filters.range, r, r.label());
        }
        if self.filters.range == QuickRange::Custom {
            egui::Grid::new("dates").num_columns(2).show(ui, |ui| {
                ui.label("From");
                ui.add(DatePickerButton::new(&mut self.filters.from).id_salt("from"));
                ui.end_row();
                ui.label("To");
                ui.add(DatePickerButton::new(&mut self.filters.to).id_salt("to"));
                ui.end_row();
            });
        }
        ui.weak(format!("Times in recorder time ({})", self.clock.tz()));
        ui.separator();
        ui.heading("Type");
        ui.add_enabled_ui(self.event_kinds, |ui| {
            let text = self.filters.kind.map_or("All types", model::kind_label);
            egui::ComboBox::from_id_salt("kind")
                .selected_text(text)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.filters.kind, None, "All types");
                    for k in [
                        RecordingKind::Motion,
                        RecordingKind::Continuous,
                        RecordingKind::Manual,
                        RecordingKind::Other,
                    ] {
                        ui.selectable_value(&mut self.filters.kind, Some(k), model::kind_label(k));
                    }
                });
        })
        .response
        .on_disabled_hover_text(
            "This recorder does not report recording types; all show as Unknown.",
        );
        ui.separator();
        ui.horizontal(|ui| {
            let label = if self.searched_once {
                "Refresh"
            } else {
                "Search"
            };
            if ui
                .button(label)
                .on_hover_text("Search again; earlier results are discarded")
                .clicked()
            {
                self.search();
            }
            if self.is_searching() && ui.button("Cancel").clicked() {
                self.cancel_search();
            }
        });
        if let Some(e) = &self.input_error {
            ui.colored_label(Color32::LIGHT_RED, e);
        }
    }

    fn table(&mut self, ui: &mut egui::Ui) {
        if self.rows.is_empty() {
            self.rows_drawn = 0;
            return;
        }
        let mut builder = TableBuilder::new(ui)
            .id_salt("recordings")
            .striped(true)
            .sense(egui::Sense::click())
            .column(Column::exact(140.0))
            .column(Column::exact(160.0))
            .column(Column::exact(160.0))
            .column(Column::exact(80.0))
            .column(Column::remainder());
        if std::mem::take(&mut self.restore_scroll) {
            builder = builder.vertical_scroll_offset(self.scroll);
        }
        if std::mem::take(&mut self.reveal_selected) {
            if let Some(i) = self
                .selected
                .as_ref()
                .and_then(|id| self.rows.iter().position(|r| &r.id == id))
            {
                builder = builder.scroll_to_row(i, None);
            }
        }
        let start_arrow = match self.order {
            SortOrder::NewestFirst => " ⏷",
            SortOrder::OldestFirst => " ⏶",
            SortOrder::Camera => "",
        };
        let mut new_order = None;
        let mut clicked = None;
        let mut double = None;
        let mut drawn = 0;
        let rows = &self.rows;
        let names = &self.names;
        let clock = &self.clock;
        let selected = &self.selected;
        let order = self.order;
        let out = builder
            .header(24.0, |mut h| {
                h.col(|ui| {
                    let camera = if order == SortOrder::Camera {
                        "Camera ⏶"
                    } else {
                        "Camera"
                    };
                    if ui.button(camera).clicked() {
                        new_order = Some(SortOrder::Camera);
                    }
                });
                h.col(|ui| {
                    if ui.button(format!("Start{start_arrow}")).clicked() {
                        new_order = Some(match order {
                            SortOrder::NewestFirst => SortOrder::OldestFirst,
                            _ => SortOrder::NewestFirst,
                        });
                    }
                });
                h.col(|ui| {
                    ui.strong("End");
                });
                h.col(|ui| {
                    ui.strong("Duration");
                });
                h.col(|ui| {
                    ui.strong("Type");
                });
            })
            .body(|body| {
                body.rows(ROW_HEIGHT, rows.len(), |mut row| {
                    drawn += 1;
                    let rec = &rows[row.index()];
                    let name = names
                        .get(&rec.channel_id)
                        .cloned()
                        .unwrap_or_else(|| rec.channel_id.to_string());
                    let r = model::row(rec, name, clock);
                    row.set_selected(selected.as_ref() == Some(&rec.id));
                    row.col(|ui| {
                        cell(ui, r.camera);
                    });
                    row.col(|ui| {
                        cell(ui, r.start);
                    });
                    row.col(|ui| {
                        cell(ui, r.end);
                    });
                    row.col(|ui| {
                        cell(ui, r.duration);
                    });
                    row.col(|ui| {
                        cell(ui, r.kind);
                    });
                    let response = row.response();
                    if response.double_clicked() {
                        double = Some(row.index());
                    } else if response.clicked() {
                        clicked = Some(rec.id.clone());
                    }
                });
            });
        self.scroll = out.state.offset.y;
        self.rows_drawn = drawn;
        if let Some(id) = clicked {
            self.selected = Some(id);
        }
        if let Some(i) = double {
            self.play_index(i);
        }
        if let Some(o) = new_order {
            self.order = o;
            self.rows_dirty = true;
        }
    }
}

/// Table text that is not selectable, so a click on it reaches the row
/// (selectable labels take the click for text selection).
fn cell(ui: &mut egui::Ui, text: impl Into<egui::WidgetText>) {
    ui.add(egui::Label::new(text).selectable(false));
}

fn banner(ui: &mut egui::Ui, b: &Banner) {
    let (fg, bg) = match b {
        Banner::Mock => (Color32::BLACK, Color32::from_rgb(255, 200, 0)),
        Banner::Searching(_) | Banner::Empty => (Color32::from_gray(230), Color32::from_gray(50)),
        Banner::Partial(_) | Banner::NeedsRange(_) => {
            (Color32::BLACK, Color32::from_rgb(240, 170, 60))
        }
        Banner::Offline(_) | Banner::Failed(_) => (Color32::WHITE, Color32::from_rgb(170, 40, 40)),
    };
    egui::Frame::new()
        .fill(bg)
        .inner_margin(6.0)
        .corner_radius(3.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(b.text()).color(fg));
        });
    ui.add_space(4.0);
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use chrono::{Duration as CDuration, TimeZone, Utc};
    use test_support::{generate_recordings, MockBackend};

    use super::*;

    fn clock() -> RecorderClock {
        RecorderClock::from_name("Europe/London").expect("tz")
    }

    /// A view searching the labelled mock (10,000 recordings: 2,500 on each
    /// of CH1–CH4, one a minute from 00:00 on 1 Dec).
    fn mock_view(ctx: &egui::Context) -> RecordingsView {
        let chans: Vec<ChannelId> = (1..=4).filter_map(ChannelId::new).collect();
        let t0 = Utc
            .with_ymd_and_hms(2026, 12, 1, 0, 0, 0)
            .single()
            .expect("t0");
        let starter = search::starter(
            move || {
                MockBackend::new(
                    MockBackend::default_channels(),
                    generate_recordings(
                        &chans,
                        t0,
                        CDuration::minutes(1),
                        CDuration::seconds(50),
                        2500,
                    ),
                )
            },
            recorder_core::ConnectionConfig::default(),
            recorder_core::Credentials::new("u", "recordings-test-password"),
            ctx.clone(),
        );
        let no_playback: Opener = std::sync::Arc::new(|_, _| {});
        let mut v = RecordingsView::new(
            &Profile::default(),
            clock(),
            true,
            true,
            starter,
            no_playback,
            true,
        );
        v.filters.range = QuickRange::Custom;
        v.filters.from = t0.date_naive();
        v.filters.to = t0.date_naive() + CDuration::days(2);
        v.searched_once = true; // no default "today" search
        v
    }

    fn input(scroll: f32) -> egui::RawInput {
        let mut i = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 800.0),
            )),
            ..Default::default()
        };
        if scroll != 0.0 {
            i.events
                .push(egui::Event::PointerMoved(egui::pos2(700.0, 400.0)));
            i.events.push(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -scroll),
                modifiers: egui::Modifiers::NONE,
            });
        }
        i
    }

    fn frame(ctx: &egui::Context, v: &mut RecordingsView, scroll: f32) -> Duration {
        let t = Instant::now();
        let _ = ctx.run(input(scroll), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| v.ui(ui));
        });
        t.elapsed()
    }

    fn searched(ctx: &egui::Context, v: &mut RecordingsView) {
        v.search();
        let deadline = Instant::now() + Duration::from_secs(30);
        while v.is_searching() {
            assert!(Instant::now() < deadline, "search did not finish");
            frame(ctx, v, 0.0);
            std::thread::sleep(Duration::from_millis(5));
        }
        frame(ctx, v, 0.0);
    }

    #[test]
    fn ten_thousand_rows_stay_responsive() {
        let ctx = egui::Context::default();
        let mut v = mock_view(&ctx);
        searched(&ctx, &mut v);
        assert_eq!(v.rows.len(), 10_000);
        assert!(matches!(v.state, SearchState::Finished(_)));
        let mut worst = Duration::ZERO;
        let mut total = Duration::ZERO;
        for _ in 0..60 {
            let t = frame(&ctx, &mut v, 400.0);
            worst = worst.max(t);
            total += t;
            assert!(
                v.rows_drawn > 0 && v.rows_drawn < 100,
                "only visible rows laid out: {}",
                v.rows_drawn
            );
        }
        assert!(v.scroll > 1000.0, "scrolled: {}", v.scroll);
        // Generous for unoptimised test builds; typical is a few ms.
        let avg = total / 60;
        assert!(avg < Duration::from_millis(50), "average frame {avg:?}");
        assert!(worst < Duration::from_millis(250), "worst frame {worst:?}");
        // Re-sorting 10,000 rows happens once, not per frame.
        v.order = SortOrder::Camera;
        v.rows_dirty = true;
        let t = frame(&ctx, &mut v, 0.0);
        assert!(t < Duration::from_millis(500), "sort frame {t:?}");
        assert_eq!(v.rows[0].channel_id.get(), 1);
        assert!(!v.rows_dirty);
    }

    fn pointer(ctx: &egui::Context, v: &mut RecordingsView, events: Vec<egui::Event>) {
        let mut i = input(0.0);
        i.events = events;
        let _ = ctx.run(i, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| v.ui(ui));
        });
    }

    /// Regression: a click on a cell's text selects the row. Selectable
    /// labels used to take the click for text selection.
    #[test]
    fn clicking_on_cell_text_selects_the_row() {
        let ctx = egui::Context::default();
        let mut v = mock_view(&ctx);
        searched(&ctx, &mut v);
        let widgets: Vec<egui::WidgetRect> = ctx.viewport(|vp| {
            let pass = if vp.this_pass.widgets.layers().next().is_some() {
                &vp.this_pass
            } else {
                &vp.prev_pass
            };
            pass.widgets
                .layers()
                .flat_map(|(_, w)| w.iter().copied())
                .collect()
        });
        // The table body: the tall scroll content holding every row.
        let body_top = widgets
            .iter()
            .filter(|w| w.rect.height() > 10_000.0)
            .map(|w| w.rect.top())
            .fold(f32::MAX, f32::min);
        let top_row = |w: &&egui::WidgetRect| (w.rect.top() - body_top).abs() < 0.5;
        // The top row's first cell, and the camera name drawn in it.
        let cell = widgets
            .iter()
            .filter(top_row)
            .filter(|w| w.sense.senses_click() && w.rect.width() > 100.0)
            .min_by(|a, b| a.rect.left().total_cmp(&b.rect.left()))
            .expect("first cell of the top row");
        let text = widgets
            .iter()
            .filter(top_row)
            .filter(|w| w.rect.left() == cell.rect.left() && w.rect.width() < cell.rect.width())
            .min_by(|a, b| a.rect.width().total_cmp(&b.rect.width()))
            .expect("text in the cell");
        let at = text.rect.center();
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        pointer(&ctx, &mut v, vec![egui::Event::PointerMoved(at)]);
        pointer(&ctx, &mut v, vec![button(true)]);
        pointer(&ctx, &mut v, vec![button(false)]);
        assert_eq!(
            v.selected.as_ref(),
            Some(&v.rows[0].id),
            "clicked at {at:?}"
        );
    }

    #[test]
    fn tab_round_trip_keeps_filters_results_and_scroll() {
        let ctx = egui::Context::default();
        let mut v = mock_view(&ctx);
        v.filters.channels.retain(|c| c.get() != 3);
        searched(&ctx, &mut v);
        assert_eq!(v.rows.len(), 7_500, "CH3 excluded");
        for _ in 0..10 {
            frame(&ctx, &mut v, 300.0);
        }
        let (filters, first, scroll) = (v.filters.clone(), v.rows[0].id.clone(), v.scroll);
        assert!(scroll > 500.0);
        // Live View is shown for a while: the Recordings view is not drawn.
        for _ in 0..20 {
            let _ = ctx.run(input(0.0), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| ui.label("live"));
            });
        }
        v.shown();
        frame(&ctx, &mut v, 0.0);
        frame(&ctx, &mut v, 0.0);
        assert_eq!(v.filters, filters);
        assert_eq!(v.rows.len(), 7_500);
        assert_eq!(v.rows[0].id, first);
        assert!(
            (v.scroll - scroll).abs() < 1.0,
            "scroll {scroll} -> {}",
            v.scroll
        );
    }

    #[test]
    fn refresh_discards_cached_results_and_cancel_is_partial() {
        let ctx = egui::Context::default();
        let mut v = mock_view(&ctx);
        searched(&ctx, &mut v);
        let before = v.rows.len();
        v.filters.channels.truncate(1);
        searched(&ctx, &mut v);
        assert_eq!(v.rows.len(), before / 4, "refresh replaced the results");
        v.search();
        v.cancel_search();
        let deadline = Instant::now() + Duration::from_secs(10);
        while v.is_searching() {
            assert!(Instant::now() < deadline);
            frame(&ctx, &mut v, 0.0);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            model::banners(&v.state, false)
                .iter()
                .any(|b| matches!(b, Banner::Partial(_))),
            "{:?}",
            model::banners(&v.state, false)
        );
    }
}
