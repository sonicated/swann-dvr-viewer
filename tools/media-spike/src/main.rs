//! Media engine spike (tasks 4.1/4.2). Development tool, not shipped.
//!
//! Opens N live RTSP streams with one engine and renders them into egui
//! textures in a grid, then prints per-stream statistics and exits.
//!
//! ```text
//! media-spike --engine rust|vlc|ffmpeg [--streams 4] [--stream 1] [--seconds 30]
//! media-spike --compare [--seconds 60]     # CH1 sub stream through all three engines
//! ```
//!
//! The password comes from `SWANN_PASSWORD` or `probe.local.toml` and is only
//! handed to the engines in-process (never in process arguments or logs).

mod ffmpeg_engine;
mod h264;
mod rust_engine;
mod vlc_engine;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;

/// One decoded RGBA frame waiting for upload.
pub struct Rgba {
    pub width: usize,
    pub height: usize,
    pub data: Vec<u8>,
}

/// Shared between an engine thread and the UI. Only the newest frame is kept:
/// a slow UI drops frames instead of queueing them (design decision 5).
pub struct Tile {
    pub label: String,
    pub opened: Instant,
    pub latest: Mutex<Option<Rgba>>,
    pub decoded: AtomicU64,
    pub dropped: AtomicU64,
    /// Sum of (frame received complete -> RGBA ready), microseconds.
    pub pipeline_us: AtomicU64,
    pub first_frame_ms: AtomicU64,
    pub error: Mutex<Option<String>>,
}

impl Tile {
    fn new(label: String) -> Arc<Self> {
        Arc::new(Self {
            label,
            opened: Instant::now(),
            latest: Mutex::new(None),
            decoded: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            pipeline_us: AtomicU64::new(0),
            first_frame_ms: AtomicU64::new(0),
            error: Mutex::new(None),
        })
    }

    /// Publish a frame. `received` is when its compressed data was complete.
    pub fn publish(&self, frame: Rgba, received: Option<Instant>) {
        if self.decoded.fetch_add(1, Ordering::Relaxed) == 0 {
            let ms = self.opened.elapsed().as_millis() as u64;
            self.first_frame_ms.store(ms.max(1), Ordering::Relaxed);
        }
        if let Some(r) = received {
            self.pipeline_us
                .fetch_add(r.elapsed().as_micros() as u64, Ordering::Relaxed);
        }
        let mut slot = self.latest.lock().expect("tile lock");
        if slot.replace(frame).is_some() {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn fail(&self, e: String) {
        *self.error.lock().expect("tile lock") = Some(e);
    }
}

pub struct StreamSpec {
    pub host: String,
    pub port: u16,
    pub channel: u8,
    pub stream: u8,
    pub user: String,
    pub password: String,
}

impl StreamSpec {
    /// URL without credentials.
    pub fn url(&self) -> String {
        format!(
            "rtsp://{}:{}/ch{:02}/{}",
            self.host, self.port, self.channel, self.stream
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Engine {
    Rust,
    Vlc,
    Ffmpeg,
}

fn start(engine: Engine, spec: StreamSpec, tile: Arc<Tile>) -> Box<dyn FnOnce() + Send> {
    match engine {
        Engine::Rust => rust_engine::start(spec, tile),
        Engine::Vlc => vlc_engine::start(spec, tile),
        Engine::Ffmpeg => ffmpeg_engine::start(spec, tile),
    }
}

const SECRETS_FILE: &str = "probe.local.toml";

fn local_secret(key: &str) -> Option<String> {
    let text = std::fs::read_to_string(SECRETS_FILE).ok()?;
    text.lines().find_map(|line| {
        let (k, v) = line.split_once('=')?;
        if k.trim() != key {
            return None;
        }
        let v = v.trim();
        let v = v
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .unwrap_or(v);
        (!v.is_empty()).then(|| v.to_string())
    })
}

struct App {
    tiles: Vec<Arc<Tile>>,
    textures: Vec<Option<egui::TextureHandle>>,
    uploads: Vec<u64>,
    upload_time: Duration,
    deadline: Instant,
    started: Instant,
    stoppers: Vec<Box<dyn FnOnce() + Send>>,
    summary: Arc<Mutex<String>>,
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        for (i, tile) in self.tiles.iter().enumerate() {
            let frame = tile.latest.lock().expect("tile lock").take();
            if let Some(f) = frame {
                let t = Instant::now();
                let img = egui::ColorImage::from_rgba_unmultiplied([f.width, f.height], &f.data);
                match &mut self.textures[i] {
                    Some(tex) => tex.set(img, egui::TextureOptions::LINEAR),
                    None => {
                        self.textures[i] = Some(ctx.load_texture(
                            format!("tile{i}"),
                            img,
                            egui::TextureOptions::LINEAR,
                        ))
                    }
                }
                self.upload_time += t.elapsed();
                self.uploads[i] += 1;
            }
        }
        let cols = (self.tiles.len() as f32).sqrt().ceil().max(1.0) as usize;
        let rows = self.tiles.len().div_ceil(cols);
        egui::CentralPanel::default().show(ctx, |ui| {
            let avail = ui.available_size();
            let cell = egui::vec2(avail.x / cols as f32, avail.y / rows as f32 - 4.0);
            egui::Grid::new("grid").spacing([0.0, 0.0]).show(ui, |ui| {
                for (i, tile) in self.tiles.iter().enumerate() {
                    ui.vertical(|ui| {
                        ui.set_min_size(cell);
                        let err = tile.error.lock().expect("tile lock").clone();
                        let caption = format!(
                            "{}  decoded {}  shown {}{}",
                            tile.label,
                            tile.decoded.load(Ordering::Relaxed),
                            self.uploads[i],
                            err.map(|e| format!("  ERROR {e}")).unwrap_or_default()
                        );
                        ui.label(caption);
                        if let Some(tex) = &self.textures[i] {
                            let size = tex.size_vec2();
                            let scale = ((cell.x) / size.x).min((cell.y - 20.0) / size.y);
                            ui.image((tex.id(), size * scale));
                        }
                    });
                    if (i + 1) % cols == 0 {
                        ui.end_row();
                    }
                }
            });
        });
        if Instant::now() >= self.deadline {
            self.finish();
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        ctx.request_repaint_after(Duration::from_millis(10));
    }
}

impl App {
    fn finish(&mut self) {
        if !self.stoppers.is_empty() {
            let secs = self.started.elapsed().as_secs_f64();
            let mut out = String::new();
            let total_uploads: u64 = self.uploads.iter().sum();
            for (i, t) in self.tiles.iter().enumerate() {
                let n = t.decoded.load(Ordering::Relaxed);
                let pipe = t.pipeline_us.load(Ordering::Relaxed) as f64 / n.max(1) as f64 / 1000.0;
                out += &format!(
                    "{:<22} decoded {:>5} ({:>5.1} fps)  shown {:>5}  first frame {:>5} ms  pipeline {:>6.1} ms  error {}\n",
                    t.label,
                    n,
                    n as f64 / secs,
                    self.uploads[i],
                    t.first_frame_ms.load(Ordering::Relaxed),
                    pipe,
                    t.error.lock().expect("tile lock").clone().unwrap_or_else(|| "-".into()),
                );
            }
            out += &format!(
                "texture upload: {:.2} ms average over {total_uploads} uploads; run {secs:.1} s\n",
                self.upload_time.as_secs_f64() * 1000.0 / total_uploads.max(1) as f64
            );
            *self.summary.lock().expect("summary") = out;
            let t = Instant::now();
            for stop in self.stoppers.drain(..) {
                stop();
            }
            let mut s = self.summary.lock().expect("summary");
            s.push_str(&format!(
                "stop/release of all streams: {} ms\n",
                t.elapsed().as_millis()
            ));
        }
    }
}

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
}

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let compare = args.iter().any(|a| a == "--compare");
    let engine = match arg(&args, "--engine").as_deref() {
        Some("vlc") => Engine::Vlc,
        Some("ffmpeg") => Engine::Ffmpeg,
        _ => Engine::Rust,
    };
    let streams: u8 = arg(&args, "--streams")
        .and_then(|v| v.parse().ok())
        .unwrap_or(4);
    let stream: u8 = arg(&args, "--stream")
        .and_then(|v| v.parse().ok())
        .unwrap_or(1);
    let seconds: u64 = arg(&args, "--seconds")
        .and_then(|v| v.parse().ok())
        .unwrap_or(30);
    let host = local_secret("host").unwrap_or_else(|| "192.168.1.100".into());
    let user = local_secret("user").unwrap_or_else(|| "admin".into());
    let password = std::env::var("SWANN_PASSWORD")
        .ok()
        .or_else(|| local_secret("password"))
        .unwrap_or_else(|| {
            eprintln!("no password: set SWANN_PASSWORD or {SECRETS_FILE}");
            std::process::exit(2)
        });

    let plan: Vec<(Engine, u8)> = if compare {
        vec![(Engine::Rust, 1), (Engine::Vlc, 1), (Engine::Ffmpeg, 1)]
    } else {
        (1..=streams).map(|ch| (engine, ch)).collect()
    };
    let mut tiles = Vec::new();
    let mut stoppers = Vec::new();
    for (eng, ch) in plan {
        let tile = Tile::new(format!("{eng:?} CH{ch} /{stream}"));
        let spec = StreamSpec {
            host: host.clone(),
            port: 554,
            channel: ch,
            stream,
            user: user.clone(),
            password: password.clone(),
        };
        stoppers.push(start(eng, spec, tile.clone()));
        tiles.push(tile);
    }
    let summary = Arc::new(Mutex::new(String::new()));
    let n = tiles.len();
    let app = App {
        tiles,
        textures: (0..n).map(|_| None).collect(),
        uploads: vec![0; n],
        upload_time: Duration::ZERO,
        deadline: Instant::now() + Duration::from_secs(seconds),
        started: Instant::now(),
        stoppers,
        summary: summary.clone(),
    };
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1400.0, 1000.0]),
        ..Default::default()
    };
    let r = eframe::run_native("media spike", opts, Box::new(|_| Ok(Box::new(app))));
    print!("{}", summary.lock().expect("summary"));
    r
}
