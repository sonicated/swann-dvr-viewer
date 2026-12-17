//! Live View: the selected channels in a grid of live tiles, one tile
//! enlarged on double-click, and fullscreen.

pub mod layout;
pub mod tile;

use std::collections::BTreeMap;
use std::time::Instant;

use eframe::egui::{self, Align2, Color32, FontId, Rect, Stroke, StrokeKind};
use recorder_core::{Capabilities, ChannelId, Profile, StreamQuality};

use layout::{Cell, Layout};
use tile::{LiveTile, StreamEnv};

const GAP: f32 = 4.0;
/// Minimum time between starting two streams.
pub const START_STAGGER: std::time::Duration = std::time::Duration::from_millis(250);
/// Streams allowed to be connecting at once.
pub const MAX_CONNECTING: usize = 4;
const LIVE_RED: Color32 = Color32::from_rgb(220, 30, 30);

/// The per-view stream choice (spec "Stream quality selection").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QualityChoice {
    /// Sub stream in grids, main stream for one enlarged camera, limited to
    /// variants verified on the recorder.
    Auto,
    Main,
    Sub,
}

impl QualityChoice {
    fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Main => "Main stream",
            Self::Sub => "Sub stream",
        }
    }
}

/// The variant a tile uses. Auto never picks an unverified variant; the sub
/// stream is the assumed default until verified (design decision 5).
pub fn resolve(choice: QualityChoice, enlarged: bool, verified: &[StreamQuality]) -> StreamQuality {
    match choice {
        QualityChoice::Main => StreamQuality::Main,
        QualityChoice::Sub => StreamQuality::Sub,
        QualityChoice::Auto => {
            let preferred = if enlarged {
                StreamQuality::Main
            } else {
                StreamQuality::Sub
            };
            if verified.contains(&preferred) {
                preferred
            } else {
                StreamQuality::Sub
            }
        }
    }
}

/// The streams the view needs open: only visible tiles, each at its quality.
pub fn wanted(
    layout: Layout,
    selected: &[ChannelId],
    enlarged: Option<ChannelId>,
    grid: QualityChoice,
    single: QualityChoice,
    verified: &[StreamQuality],
) -> Vec<(ChannelId, StreamQuality)> {
    match enlarged.filter(|c| selected.contains(c)) {
        Some(ch) => vec![(ch, resolve(single, true, verified))],
        None => layout::assign(layout, selected)
            .into_iter()
            .flatten()
            .map(|ch| (ch, resolve(grid, false, verified)))
            .collect(),
    }
}

pub struct LiveView {
    pub layout: Layout,
    selected: Vec<ChannelId>,
    tiles: BTreeMap<ChannelId, LiveTile>,
    env: StreamEnv,
    enlarged: Option<ChannelId>,
    grid_quality: QualityChoice,
    single_quality: QualityChoice,
    verified: Vec<StreamQuality>,
    active: bool,
    last_start: Option<Instant>,
}

impl LiveView {
    pub fn new(profile: &Profile, caps: &Capabilities, env: StreamEnv) -> Self {
        let selected = profile.selected_channels();
        let tiles = selected
            .iter()
            .map(|&id| {
                (
                    id,
                    LiveTile::new(id, profile.display_name(id, None), StreamQuality::Sub),
                )
            })
            .collect();
        Self {
            layout: Layout::default_for(selected.len()),
            selected,
            tiles,
            env,
            enlarged: None,
            grid_quality: QualityChoice::Auto,
            single_quality: QualityChoice::Auto,
            verified: caps.verified_live_streams.clone(),
            active: true,
            last_start: None,
        }
    }

    pub fn enlarge(&mut self, channel: Option<ChannelId>) {
        self.enlarged = channel.filter(|c| self.selected.contains(c));
    }

    /// Open exactly the wanted streams: tiles that are no longer visible, or
    /// whose quality changed, close their session first; new sessions start
    /// staggered with bounded concurrency (live-view spec, design decision 5).
    pub fn sync(&mut self, now: Instant) {
        if !self.active {
            return;
        }
        let want = wanted(
            self.layout,
            &self.selected,
            self.enlarged,
            self.grid_quality,
            self.single_quality,
            &self.verified,
        );
        for (id, tile) in &mut self.tiles {
            match want.iter().find(|(c, _)| c == id) {
                Some(&(_, q)) => tile.set_quality(q, &self.env),
                None if tile.is_running() => tile.stop(&self.env),
                None => {}
            }
        }
        let mut connecting = self.tiles.values().filter(|t| t.is_connecting()).count();
        for (id, _) in &want {
            let due = self
                .last_start
                .is_none_or(|t| now.saturating_duration_since(t) >= START_STAGGER);
            if !due || connecting >= MAX_CONNECTING {
                break;
            }
            if let Some(tile) = self.tiles.get_mut(id).filter(|t| !t.is_running()) {
                tile.start(&self.env, now);
                self.last_start = Some(now);
                connecting += 1;
            }
        }
    }

    /// Leaving Live View (e.g. for Recordings) closes every stream; coming
    /// back reopens the visible ones.
    pub fn set_active(&mut self, active: bool) {
        if self.active && !active {
            self.stop_all();
        }
        self.active = active;
    }

    pub fn stop_all(&mut self) {
        for tile in self.tiles.values_mut() {
            tile.stop(&self.env);
        }
        tracing::info!(
            "live view stopped; {} stream(s) still closing",
            tile::open_streams()
        );
    }

    fn handle_keys(&mut self, ctx: &egui::Context) {
        let (escape, f11) = ctx.input(|i| {
            (
                i.key_pressed(egui::Key::Escape),
                i.key_pressed(egui::Key::F11),
            )
        });
        let fullscreen = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
        if escape {
            if self.enlarged.is_some() {
                self.enlarged = None;
            } else if fullscreen {
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
            }
        }
        if f11 {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!fullscreen));
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        let fullscreen = ui.ctx().input(|i| i.viewport().fullscreen.unwrap_or(false));
        ui.horizontal(|ui| {
            let choice = if let Some(ch) = self.enlarged {
                if ui
                    .button("◀ Grid")
                    .on_hover_text("Double-click or Escape")
                    .clicked()
                {
                    self.enlarged = None;
                }
                let name = self
                    .tiles
                    .get(&ch)
                    .map_or_else(|| ch.to_string(), |t| t.name.clone());
                ui.strong(name);
                &mut self.single_quality
            } else {
                ui.label("Layout:");
                for l in Layout::ALL {
                    ui.selectable_value(&mut self.layout, l, l.label());
                }
                &mut self.grid_quality
            };
            ui.separator();
            egui::ComboBox::from_id_salt("quality")
                .selected_text(choice.label())
                .show_ui(ui, |ui| {
                    for q in [QualityChoice::Auto, QualityChoice::Main, QualityChoice::Sub] {
                        ui.selectable_value(choice, q, q.label());
                    }
                });
            if self.verified.is_empty() {
                ui.weak(
                    "Auto stays on the sub stream: no stream variant is verified on this firmware",
                );
            }
            ui.separator();
            ui.add_enabled(false, egui::Button::new("🔇 Muted"))
                .on_disabled_hover_text(
                    "All streams are muted. The recorder sends no audio \
                 (no audio track on any channel), so there is none to play.",
                );
            ui.separator();
            if ui
                .selectable_label(fullscreen, "Fullscreen")
                .on_hover_text("F11")
                .clicked()
            {
                ui.ctx()
                    .send_viewport_cmd(egui::ViewportCommand::Fullscreen(!fullscreen));
            }
            #[cfg(debug_assertions)]
            ui.weak(format!("open streams: {}", tile::open_streams()));
            let hidden = self.selected.len().saturating_sub(self.layout.capacity());
            if self.enlarged.is_none() && hidden > 0 {
                ui.weak(format!(
                    "{hidden} selected camera(s) not shown in this layout"
                ));
            }
        });
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.handle_keys(&ctx);
        self.toolbar(ui);
        let now = Instant::now();
        self.sync(now);
        for tile in self.tiles.values_mut() {
            tile.update(&ctx, &self.env, now);
        }

        let area = ui.available_rect_before_wrap();
        let painter = ui.painter_at(area);
        let whole = Cell {
            x: area.min.x,
            y: area.min.y,
            w: area.width(),
            h: area.height(),
        };
        let (cells, assigned) = match self.enlarged {
            Some(ch) => (vec![whole], vec![Some(ch)]),
            None => (
                layout::cells(self.layout, whole, GAP),
                layout::assign(self.layout, &self.selected),
            ),
        };
        let mut toggle = None;
        for (i, (cell, channel)) in cells.iter().zip(assigned).enumerate() {
            let rect = to_rect(*cell);
            painter.rect_filled(rect, 2.0, Color32::from_gray(18));
            let Some(tile) = channel.and_then(|id| self.tiles.get(&id)) else {
                continue; // unused cell: stays empty
            };
            draw_tile(&painter, rect, tile);
            let response = ui.interact(rect, ui.id().with(("tile", i)), egui::Sense::click());
            if response.double_clicked() {
                toggle = Some(tile.channel);
            }
        }
        if let Some(ch) = toggle {
            let next = if self.enlarged.is_some() {
                None
            } else {
                Some(ch)
            };
            self.enlarge(next);
        }
        // Keep timers (stale detection, retries) running without new frames.
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }
}

fn to_rect(c: Cell) -> Rect {
    Rect::from_min_size(egui::pos2(c.x, c.y), egui::vec2(c.w, c.h))
}

fn draw_tile(painter: &egui::Painter, rect: Rect, tile: &LiveTile) {
    let badge = tile.badge();
    if let (true, Some(t)) = (badge.show_last_picture, tile.texture()) {
        let [w, h] = t.size();
        let pic = to_rect(layout::fit(
            Cell {
                x: rect.min.x,
                y: rect.min.y,
                w: rect.width(),
                h: rect.height(),
            },
            w,
            h,
        ));
        let tint = if badge.live {
            Color32::WHITE
        } else {
            Color32::from_gray(110) // stale: dimmed, never passed off as live
        };
        painter.image(
            t.id(),
            pic,
            Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            tint,
        );
    }
    let font = FontId::proportional(14.0);
    let label_bg = Color32::from_black_alpha(160);
    let name_pos = rect.min + egui::vec2(6.0, 6.0);
    let quality = match tile.quality {
        StreamQuality::Main => "main",
        StreamQuality::Sub => "sub",
    };
    let name = painter.layout_no_wrap(
        format!("{} · {quality}", tile.name),
        font.clone(),
        Color32::WHITE,
    );
    painter.rect_filled(
        Rect::from_min_size(
            name_pos - egui::vec2(3.0, 2.0),
            name.size() + egui::vec2(6.0, 4.0),
        ),
        3.0,
        label_bg,
    );
    painter.galley(name_pos, name, Color32::WHITE);

    let badge_pos = egui::pos2(rect.max.x - 6.0, rect.min.y + 6.0);
    let (fg, bg) = if badge.live {
        (Color32::WHITE, LIVE_RED)
    } else {
        (Color32::from_gray(230), label_bg)
    };
    let text = painter.layout(badge.text, font, fg, (rect.width() - 16.0).max(40.0));
    let r = Align2::RIGHT_TOP.anchor_size(badge_pos, text.size() + egui::vec2(8.0, 4.0));
    painter.rect_filled(r, 3.0, bg);
    painter.galley(r.min + egui::vec2(4.0, 2.0), text, fg);
    if badge.live {
        painter.rect_stroke(
            rect,
            2.0,
            Stroke::new(1.0_f32, LIVE_RED),
            StrokeKind::Inside,
        );
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use recorder_core::{ConnectionConfig, Credentials};

    use super::*;
    use QualityChoice::{Auto, Main, Sub};
    use StreamQuality as Q;

    fn chans(n: u8) -> Vec<ChannelId> {
        (1..=n).filter_map(ChannelId::new).collect()
    }
    fn ch(n: u8) -> ChannelId {
        ChannelId::new(n).expect("ch")
    }
    const BOTH: [Q; 2] = [Q::Main, Q::Sub];

    #[test]
    fn grid_uses_sub_and_enlarged_uses_main_when_verified() {
        let grid = wanted(Layout::TwoByTwo, &chans(4), None, Auto, Auto, &BOTH);
        assert_eq!(
            grid,
            chans(4)
                .into_iter()
                .map(|c| (c, Q::Sub))
                .collect::<Vec<_>>()
        );
        let big = wanted(Layout::TwoByTwo, &chans(4), Some(ch(3)), Auto, Auto, &BOTH);
        assert_eq!(
            big,
            vec![(ch(3), Q::Main)],
            "only the enlarged stream stays open"
        );
    }

    #[test]
    fn auto_never_picks_an_unverified_variant() {
        assert_eq!(resolve(Auto, true, &[]), Q::Sub);
        assert_eq!(resolve(Auto, true, &[Q::Sub]), Q::Sub);
        assert_eq!(
            resolve(Auto, false, &[Q::Main]),
            Q::Sub,
            "sub is the assumed default"
        );
        // An explicit choice is the user's to make.
        assert_eq!(resolve(Main, false, &[]), Q::Main);
        assert_eq!(resolve(Sub, true, &BOTH), Q::Sub);
    }

    #[test]
    fn per_view_overrides_are_independent() {
        let grid = wanted(Layout::One, &chans(2), None, Main, Sub, &BOTH);
        assert_eq!(grid, vec![(ch(1), Q::Main)]);
        let big = wanted(Layout::One, &chans(2), Some(ch(2)), Main, Sub, &BOTH);
        assert_eq!(big, vec![(ch(2), Q::Sub)]);
    }

    #[test]
    fn enlarging_an_unselected_channel_shows_the_grid() {
        let w = wanted(Layout::TwoByTwo, &chans(2), Some(ch(7)), Auto, Auto, &BOTH);
        assert_eq!(w.len(), 2);
    }

    fn wait_for_streams(n: usize) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while tile::open_streams() != n {
            assert!(
                Instant::now() < deadline,
                "open streams {} != {n}",
                tile::open_streams()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// A view of real tiles against a local server that accepts but never
    /// answers, so sessions stay open (connecting) while the view changes.
    fn silent_view(profile: &Profile) -> (LiveView, std::net::TcpListener) {
        let server = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let config = ConnectionConfig {
            host: "127.0.0.1".into(),
            rtsp_port: server.local_addr().expect("addr").port(),
            ..Default::default()
        };
        let env = StreamEnv {
            config,
            creds: Credentials::new("u", "live-view-test-password"),
            repaint: egui::Context::default(),
        };
        let caps = Capabilities {
            verified_live_streams: BOTH.to_vec(),
            ..Default::default()
        };
        (LiveView::new(profile, &caps, env), server)
    }

    /// Advance a synthetic clock one stagger step at a time until every
    /// wanted stream has started; returns the clock.
    fn settle(view: &mut LiveView, mut now: Instant) -> Instant {
        for _ in 0..20 {
            view.sync(now);
            now += START_STAGGER;
        }
        now
    }

    fn running(view: &LiveView) -> usize {
        view.tiles.values().filter(|t| t.is_running()).count()
    }

    // Tests that open streams share the global count, so they run in one test.
    #[test]
    fn stream_sessions_are_staggered_and_never_leak() {
        // Staggered start with bounded concurrency: one start per step, at
        // most MAX_CONNECTING connecting (the silent server never answers).
        let mut eight = Profile::default();
        for c in ChannelId::all() {
            eight.set_selected(c, true);
        }
        let (mut view, _server) = silent_view(&eight);
        let t0 = Instant::now();
        view.sync(t0);
        view.sync(t0 + START_STAGGER / 2);
        assert_eq!(running(&view), 1, "one start per stagger step");
        view.sync(t0 + START_STAGGER);
        assert_eq!(running(&view), 2);
        settle(&mut view, t0 + START_STAGGER * 2);
        assert_eq!(running(&view), MAX_CONNECTING, "bounded concurrency");
        view.stop_all();
        wait_for_streams(0);
        drop(view);

        // Superseded sessions close: enlarge swaps four sub streams for one main.
        let (mut view, _server) = silent_view(&Profile::default());
        let mut now = settle(&mut view, Instant::now());
        wait_for_streams(4);
        view.enlarge(Some(ch(2)));
        now = settle(&mut view, now);
        wait_for_streams(1);
        assert_eq!(
            view.tiles[&ch(2)].quality,
            Q::Main,
            "sub session replaced by main"
        );
        view.enlarge(None);
        now = settle(&mut view, now);
        wait_for_streams(4);
        assert!(view.tiles.values().all(|t| t.quality == Q::Sub));

        // 100 tab, layout and enlarge toggles: after each, exactly the visible
        // streams are open; afterwards none are.
        for i in 0..100 {
            match i % 5 {
                0 => view.set_active(false), // to Recordings
                1 => view.set_active(true),  // back to Live View
                2 => view.layout = Layout::ALL[(i / 5) % Layout::ALL.len()],
                3 => view.enlarge(Some(ch(1 + (i % 4) as u8))),
                _ => view.enlarge(None),
            }
            now = settle(&mut view, now);
            let expected = if view.active {
                wanted(
                    view.layout,
                    &view.selected,
                    view.enlarged,
                    view.grid_quality,
                    view.single_quality,
                    &view.verified,
                )
                .len()
            } else {
                0
            };
            assert_eq!(running(&view), expected, "toggle {i}");
            wait_for_streams(expected);
        }
        view.set_active(false);
        wait_for_streams(0);
        drop(view);
        wait_for_streams(0);
    }

    fn local(key: &str) -> Option<String> {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../probe.local.toml");
        let text = std::fs::read_to_string(path).ok()?;
        text.lines().find_map(|l| {
            let (k, v) = l.split_once('=')?;
            let v = v.trim().trim_matches('"');
            (k.trim() == key && !v.is_empty()).then(|| v.to_string())
        })
    }

    /// Run the view headless until `done`, or panic after `secs`.
    fn run_until(
        view: &mut LiveView,
        ctx: &egui::Context,
        secs: u64,
        what: &str,
        done: impl Fn(&LiveView) -> bool,
    ) {
        let deadline = Instant::now() + Duration::from_secs(secs);
        loop {
            let now = Instant::now();
            view.sync(now);
            for t in view.tiles.values_mut() {
                t.update(ctx, &view.env, now);
            }
            if done(view) {
                return;
            }
            assert!(now < deadline, "timed out: {what}");
            std::thread::sleep(Duration::from_millis(30));
        }
    }

    fn picture_size(t: &LiveTile) -> Option<[usize; 2]> {
        t.texture().map(|x| x.size())
    }

    /// Opt-in (task 6.4): `cargo test -p viewer -- --ignored dvr_enlarge`.
    #[test]
    #[ignore = "needs the DVR and credentials"]
    fn dvr_enlarge_switches_to_main_and_back() {
        let Some(password) = std::env::var("SWANN_PASSWORD")
            .ok()
            .or_else(|| local("password"))
        else {
            eprintln!("skipped: no SWANN_PASSWORD or probe.local.toml");
            return;
        };
        let mut config = ConnectionConfig::default();
        if let Some(h) = local("host") {
            config.host = h;
        }
        let ctx = egui::Context::default();
        // A real GPU's limit; the headless default (2048) would downscale the
        // main stream, which this test checks arrives at full size.
        let _ = ctx.run(
            egui::RawInput {
                max_texture_side: Some(8192),
                ..Default::default()
            },
            |_| {},
        );
        let env = StreamEnv {
            config,
            creds: Credentials::new(local("user").unwrap_or_else(|| "admin".into()), password),
            repaint: ctx.clone(),
        };
        let caps = Capabilities {
            verified_live_streams: BOTH.to_vec(),
            ..Default::default()
        };
        let mut view = LiveView::new(&Profile::default(), &caps, env);
        let sub = [704, 480];
        let all_live_sub = |v: &LiveView| {
            v.tiles
                .values()
                .all(|t| t.badge().live && picture_size(t) == Some(sub))
        };
        run_until(&mut view, &ctx, 10, "four live sub streams", all_live_sub);
        assert_eq!(tile::open_streams(), 4);

        view.enlarge(Some(ch(2)));
        run_until(&mut view, &ctx, 10, "CH2 main stream", |v| {
            let t = &v.tiles[&ch(2)];
            t.badge().live && picture_size(t) == Some([2560, 1944]) && tile::open_streams() == 1
        });
        assert!(view
            .tiles
            .iter()
            .filter(|(c, _)| **c != ch(2))
            .all(|(_, t)| !t.is_running()));

        view.enlarge(None);
        run_until(&mut view, &ctx, 10, "back to four sub streams", |v| {
            all_live_sub(v) && tile::open_streams() == 4
        });

        view.stop_all();
        wait_for_streams(0);
    }
}
