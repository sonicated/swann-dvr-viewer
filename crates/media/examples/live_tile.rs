//! One live tile (task 6.1 check): CH1 from the DVR through `RtspSource`
//! and `Player`, uploaded to an egui texture.
//!
//! `cargo run --release -p media --example live_tile -- [--channel 1] [--main]`
//!
//! Password from `SWANN_PASSWORD` or `probe.local.toml` in the current
//! directory (git-ignored); it is never printed.

// Desktop only: eframe needs Android activity glue.
#[cfg(target_os = "android")]
fn main() {}

#[cfg(not(target_os = "android"))]
fn main() -> eframe::Result<()> {
    desktop::main()
}

#[cfg(not(target_os = "android"))]
mod desktop {
    use std::sync::Arc;
    use std::time::Instant;

    use eframe::egui;
    use media::rtsp::{RtspOptions, RtspSource};
    use media::{OpenH264Decoder, Pacing, Player, PlayerOptions, PlayerState};
    use recorder_core::{ChannelId, ConnectionConfig, Credentials, StreamQuality};

    fn local(key: &str) -> Option<String> {
        let text = std::fs::read_to_string("probe.local.toml").ok()?;
        text.lines().find_map(|l| {
            let (k, v) = l.split_once('=')?;
            let v = v.trim().trim_matches('"');
            (k.trim() == key && !v.is_empty()).then(|| v.to_string())
        })
    }

    struct Tile {
        label: String,
        player: Option<Player>,
        texture: Option<egui::TextureHandle>,
        opened: Instant,
        first: Option<f64>,
    }

    impl eframe::App for Tile {
        fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
            let Some(player) = &self.player else {
                return;
            };
            if let Some(p) = player.take_picture() {
                let image = egui::ColorImage::from_rgba_unmultiplied([p.width, p.height], &p.rgba);
                match &mut self.texture {
                    Some(t) => t.set(image, egui::TextureOptions::LINEAR),
                    None => {
                        self.texture =
                            Some(ctx.load_texture("tile", image, egui::TextureOptions::LINEAR));
                    }
                }
                self.first
                    .get_or_insert(self.opened.elapsed().as_secs_f64());
            }
            let state = match player.state() {
                PlayerState::Failed(e) => format!("ERROR: {e}"),
                _ if self.texture.is_some() => "LIVE".to_string(),
                _ => "connecting…".to_string(),
            };
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.strong(&self.label);
                    ui.label(&state);
                    if let Some(f) = self.first {
                        ui.label(format!(
                            "first picture {f:.2} s, {} shown",
                            player.stats().published
                        ));
                    }
                });
                if let Some(t) = &self.texture {
                    let size = ui.available_size();
                    let [w, h] = t.size().map(|v| v as f32);
                    let scale = (size.x / w).min(size.y / h);
                    ui.image((t.id(), egui::vec2(w * scale, h * scale)));
                }
            });
        }

        fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
            if let Some(p) = self.player.take() {
                p.stop();
            }
        }
    }

    pub fn main() -> eframe::Result<()> {
        let args: Vec<String> = std::env::args().collect();
        let channel = args
            .windows(2)
            .find(|w| w[0] == "--channel")
            .and_then(|w| w[1].parse().ok())
            .and_then(ChannelId::new)
            .unwrap_or_else(|| ChannelId::new(1).expect("ch1"));
        let quality = if args.iter().any(|a| a == "--main") {
            StreamQuality::Main
        } else {
            StreamQuality::Sub
        };
        let Some(password) = std::env::var("SWANN_PASSWORD")
            .ok()
            .or_else(|| local("password"))
        else {
            eprintln!("no password: set SWANN_PASSWORD or create probe.local.toml");
            std::process::exit(2);
        };
        let mut cfg = ConnectionConfig::default();
        if let Some(h) = local("host") {
            cfg.host = h;
        }
        let creds = Credentials::new(local("user").unwrap_or_else(|| "admin".into()), password);
        let source = RtspSource::open(
            &cfg.rtsp_descriptor(channel, quality),
            &creds,
            RtspOptions::default(),
        )
        .unwrap_or_else(|e| {
            eprintln!("{e}");
            std::process::exit(1)
        });

        eframe::run_native(
            "live tile",
            eframe::NativeOptions {
                viewport: egui::ViewportBuilder::default().with_inner_size([760.0, 560.0]),
                ..Default::default()
            },
            Box::new(move |cc| {
                let ctx = cc.egui_ctx.clone();
                let player = Player::open(
                    Box::new(source),
                    Box::new(OpenH264Decoder::new().map_err(|e| e.to_string())?),
                    PlayerOptions {
                        pacing: Pacing::Live,
                        on_frame: Some(Arc::new(move || ctx.request_repaint())),
                    },
                )
                .map_err(|e| e.to_string())?;
                Ok(Box::new(Tile {
                    label: format!("{channel} {quality:?}"),
                    player: Some(player),
                    texture: None,
                    opened: Instant::now(),
                    first: None,
                }))
            }),
        )
    }
}
