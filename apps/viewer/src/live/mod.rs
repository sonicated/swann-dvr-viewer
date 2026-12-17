//! Live View: the selected channels in a grid of live tiles, one tile
//! enlarged on double-click, and fullscreen. Which streams are open, and
//! when, is decided by `viewer-core`'s [`LiveDriver`].

pub mod layout;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;

use eframe::egui::{self, Align2, Color32, FontId, Rect, Stroke, StrokeKind};
use recorder_core::{
    Capabilities, ChannelId, ConnectionConfig, Credentials, Profile, StreamQuality,
};
use viewer_core::live::{LiveDriver, LiveTile, QualityChoice, StreamEnv};

use layout::{Cell, Layout};

const GAP: f32 = 4.0;
const LIVE_RED: Color32 = Color32::from_rgb(220, 30, 30);

/// The streams for live tiles, repainting on every picture: RTSP from the
/// recorder, or drawn cameras in the demo build.
pub fn stream_env(
    config: ConnectionConfig,
    creds: Credentials,
    repaint: egui::Context,
) -> StreamEnv {
    let wake = Arc::new(move || repaint.request_repaint());
    #[cfg(feature = "demo")]
    {
        let _ = (config, creds);
        StreamEnv {
            open: Arc::new(crate::demo::live_source),
            wake,
            player: None,
        }
    }
    #[cfg(not(feature = "demo"))]
    StreamEnv::rtsp(config, creds, wake)
}

pub struct LiveView {
    pub layout: Layout,
    driver: LiveDriver,
    /// Each tile's last picture, kept until the tile is stopped.
    textures: BTreeMap<ChannelId, (u64, Option<egui::TextureHandle>)>,
}

impl LiveView {
    pub fn new(profile: &Profile, caps: &Capabilities, env: StreamEnv) -> Self {
        let cameras: Vec<(ChannelId, String)> = profile
            .selected_channels()
            .into_iter()
            .map(|id| (id, profile.display_name(id, None)))
            .collect();
        Self {
            layout: Layout::default_for(cameras.len()),
            driver: LiveDriver::new(cameras, caps.verified_live_streams.clone(), env),
            textures: BTreeMap::new(),
        }
    }

    pub fn enlarge(&mut self, channel: Option<ChannelId>) {
        self.driver.enlarge(channel);
    }

    /// Open exactly the streams of the tiles on screen (see [`LiveDriver::sync`]).
    pub fn sync(&mut self, now: Instant) {
        let visible = layout::assign(self.layout, self.driver.selected())
            .into_iter()
            .flatten()
            .collect();
        self.driver.set_visible(visible);
        self.driver.sync(now);
    }

    /// Advance the tiles and upload their new pictures.
    fn update(&mut self, ctx: &egui::Context, now: Instant) {
        let driver = &self.driver;
        self.textures
            .retain(|id, (stops, _)| driver.tile(*id).is_some_and(|t| t.stops() == *stops));
        for (id, p) in self.driver.update(now) {
            let stops = self.driver.tile(id).map_or(0, LiveTile::stops);
            let (_, texture) = self.textures.entry(id).or_insert((stops, None));
            let name = format!("live-{}", id.get());
            crate::texture::upload(ctx, texture, name, p.width, p.height, &p.rgba);
        }
    }

    fn texture(&self, channel: ChannelId) -> Option<&egui::TextureHandle> {
        self.textures.get(&channel).and_then(|(_, t)| t.as_ref())
    }

    /// Leaving Live View (e.g. for Recordings) closes every stream; coming
    /// back reopens the visible ones.
    pub fn set_active(&mut self, active: bool) {
        self.driver.set_active(active);
    }

    pub fn stop_all(&mut self) {
        self.driver.stop_all();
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
            if self.driver.enlarged().is_some() {
                self.driver.enlarge(None);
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
            let choice = if let Some(ch) = self.driver.enlarged() {
                if ui
                    .button("◀ Grid")
                    .on_hover_text("Double-click or Escape")
                    .clicked()
                {
                    self.driver.enlarge(None);
                }
                let name = self
                    .driver
                    .tile(ch)
                    .map_or_else(|| ch.to_string(), |t| t.name.clone());
                ui.strong(name);
                &mut self.driver.single_quality
            } else {
                ui.label("Layout:");
                for l in Layout::ALL {
                    ui.selectable_value(&mut self.layout, l, l.label());
                }
                &mut self.driver.grid_quality
            };
            ui.separator();
            egui::ComboBox::from_id_salt("quality")
                .selected_text(choice.label())
                .show_ui(ui, |ui| {
                    for q in [QualityChoice::Auto, QualityChoice::Main, QualityChoice::Sub] {
                        ui.selectable_value(choice, q, q.label());
                    }
                });
            if self.driver.verified().is_empty() {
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
            ui.weak(format!(
                "open streams: {}",
                viewer_core::live::open_streams()
            ));
            let hidden = self
                .driver
                .selected()
                .len()
                .saturating_sub(self.layout.capacity());
            if self.driver.enlarged().is_none() && hidden > 0 {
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
        self.update(&ctx, now);

        let area = ui.available_rect_before_wrap();
        let painter = ui.painter_at(area);
        let whole = Cell {
            x: area.min.x,
            y: area.min.y,
            w: area.width(),
            h: area.height(),
        };
        let (cells, assigned) = match self.driver.enlarged() {
            Some(ch) => (vec![whole], vec![Some(ch)]),
            None => (
                layout::cells(self.layout, whole, GAP),
                layout::assign(self.layout, self.driver.selected()),
            ),
        };
        let mut toggle = None;
        for (i, (cell, channel)) in cells.iter().zip(assigned).enumerate() {
            let rect = to_rect(*cell);
            painter.rect_filled(rect, 2.0, Color32::from_gray(18));
            let Some(tile) = channel.and_then(|id| self.driver.tile(id)) else {
                continue; // unused cell: stays empty
            };
            draw_tile(&painter, rect, tile, self.texture(tile.channel));
            let response = ui.interact(rect, ui.id().with(("tile", i)), egui::Sense::click());
            if response.double_clicked() {
                toggle = Some(tile.channel);
            }
        }
        if let Some(ch) = toggle {
            let next = if self.driver.enlarged().is_some() {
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

fn draw_tile(
    painter: &egui::Painter,
    rect: Rect,
    tile: &LiveTile,
    texture: Option<&egui::TextureHandle>,
) {
    let badge = tile.badge();
    if let (true, Some(t)) = (badge.show_last_picture, texture) {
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

    use super::*;
    use viewer_core::live::open_streams;

    const BOTH: [StreamQuality; 2] = [StreamQuality::Main, StreamQuality::Sub];

    fn ch(n: u8) -> ChannelId {
        ChannelId::new(n).expect("ch")
    }

    fn wait_for_streams(n: usize) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while open_streams() != n {
            assert!(
                Instant::now() < deadline,
                "open streams {} != {n}",
                open_streams()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn only_the_layouts_tiles_stream() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let config = ConnectionConfig {
            host: "127.0.0.1".into(),
            rtsp_port: server.local_addr().expect("addr").port(),
            ..Default::default()
        };
        let env = StreamEnv::rtsp(
            config,
            Credentials::new("u", "live-view-test-password"),
            Arc::new(|| {}),
        );
        let caps = Capabilities {
            verified_live_streams: BOTH.to_vec(),
            ..Default::default()
        };
        let mut view = LiveView::new(&Profile::default(), &caps, env);
        let mut now = Instant::now();
        for layout in [Layout::One, Layout::TwoByTwo, Layout::One] {
            view.layout = layout;
            for _ in 0..20 {
                view.sync(now);
                now += viewer_core::live::START_STAGGER;
            }
            let running: Vec<ChannelId> = view
                .driver
                .tiles()
                .filter(|t| t.is_running())
                .map(|t| t.channel)
                .collect();
            let shown: Vec<ChannelId> = layout::assign(layout, view.driver.selected())
                .into_iter()
                .flatten()
                .collect();
            assert_eq!(running, shown, "{layout:?}");
        }
        view.stop_all();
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
            view.update(ctx, now);
            if done(view) {
                return;
            }
            assert!(now < deadline, "timed out: {what}");
            std::thread::sleep(Duration::from_millis(30));
        }
    }

    fn picture_size(v: &LiveView, t: &LiveTile) -> Option<[usize; 2]> {
        v.texture(t.channel).map(|x| x.size())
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
        let env = StreamEnv::rtsp(
            config,
            Credentials::new(local("user").unwrap_or_else(|| "admin".into()), password),
            Arc::new(|| {}),
        );
        let caps = Capabilities {
            verified_live_streams: BOTH.to_vec(),
            ..Default::default()
        };
        let mut view = LiveView::new(&Profile::default(), &caps, env);
        let sub = [704, 480];
        let all_live_sub = |v: &LiveView| {
            v.driver
                .tiles()
                .all(|t| t.badge().live && picture_size(v, t) == Some(sub))
        };
        run_until(&mut view, &ctx, 10, "four live sub streams", all_live_sub);
        assert_eq!(open_streams(), 4);

        view.enlarge(Some(ch(2)));
        run_until(&mut view, &ctx, 10, "CH2 main stream", |v| {
            let Some(t) = v.driver.tile(ch(2)) else {
                return false;
            };
            t.badge().live && picture_size(v, t) == Some([2560, 1944]) && open_streams() == 1
        });
        assert!(view
            .driver
            .tiles()
            .filter(|t| t.channel != ch(2))
            .all(|t| !t.is_running()));

        view.enlarge(None);
        run_until(&mut view, &ctx, 10, "back to four sub streams", |v| {
            all_live_sub(v) && open_streams() == 4
        });

        view.stop_all();
        wait_for_streams(0);
    }
}
