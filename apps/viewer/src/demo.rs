//! Demo mode, built only with `--features demo`: eight synthetic cameras and a
//! made-up archive, for screenshots and for trying the interface without a
//! recorder. Every picture is drawn here as a flat cartoon scene stamped
//! "DEMO"; nothing comes from a real camera or recorder.
//!
//! The pictures still go through the real pipeline (H.264 encode, then the
//! app's decoder, player and textures), so the demo exercises the same code
//! as a recorder would.

use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Local, Utc};
use eframe::egui;
use media::{AccessUnit, MediaError, Next, Source};
use openh264::encoder::{Encoder, EncoderConfig, FrameRate, QpRange, RateControlMode};
use openh264::formats::{RgbSliceU8, YUVBuffer};
use openh264::OpenH264API;
use recorder_core::{
    BackendError, Capabilities, Channel, ChannelId, Profile, Recording, RecordingId, RecordingKind,
    StreamQuality,
};
use test_support::MockBackend;

use crate::recordings::playback::{Counted, Opened, Opener};
use crate::recordings::search::{self, Starter};

/// Camera names of the demo profile, channels 1 to 8.
pub const NAMES: [&str; 8] = [
    "Driveway",
    "Front door",
    "Garden",
    "Garage",
    "Side gate",
    "Back yard",
    "Street",
    "Workshop",
];

/// Scenes drawn as an infrared night picture (greyscale).
const NIGHT: [bool; 8] = [false, false, false, true, true, false, false, false];

const FPS: f64 = 12.0;
const GOP: u64 = 24;

pub fn profile() -> Profile {
    let mut p = Profile::default();
    for (s, name) in p.channels.iter_mut().zip(NAMES) {
        s.selected = true;
        s.name = Some(name.into());
    }
    p
}

pub fn capabilities() -> Capabilities {
    Capabilities {
        model: Some("Demo recorder".into()),
        firmware: Some("demo".into()),
        live: true,
        archive_search: true,
        replay: true,
        seek: true,
        archive_bounds: true,
        event_kinds: false,
        verified_live_streams: vec![StreamQuality::Main, StreamQuality::Sub],
        is_mock: false,
        notes: vec!["Demo mode: synthetic cameras and recordings".into()],
    }
}

fn channels() -> Vec<Channel> {
    ChannelId::all()
        .zip(NAMES)
        .map(|(id, name)| Channel {
            id,
            name: name.into(),
            available: Some(true),
        })
        .collect()
}

/// Three days of made-up recordings ending now: mostly short motion clips,
/// with a longer continuous block every few hours.
fn archive() -> Vec<Recording> {
    let now = Utc::now();
    let mut out = Vec::new();
    for id in ChannelId::all() {
        let ch = u64::from(id.get());
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15 ^ ch.wrapping_mul(0x1000_0001));
        let mut t = now - chrono::Duration::days(3);
        let mut i = 0;
        loop {
            t += chrono::Duration::seconds(600 + (rng.next() % 4200) as i64);
            let continuous = rng.next() % 6 == 0;
            let secs = if continuous {
                900
            } else {
                40 + rng.next() % 260
            };
            let end = t + chrono::Duration::seconds(secs as i64);
            if end > now {
                break;
            }
            out.push(Recording {
                id: RecordingId(format!("demo-{ch}-{i}")),
                channel_id: id,
                start: t,
                end: Some(end),
                // Like the DVR8-4980, which reports no recording type.
                kind: RecordingKind::Unknown,
                duration: Some(Duration::from_secs(secs)),
                source_locator: "demo".into(),
            });
            t = end;
            i += 1;
        }
    }
    out
}

pub fn starter(repaint: &egui::Context) -> Starter {
    let (chs, recs) = (channels(), archive());
    search::starter(
        move || MockBackend::new(chs.clone(), recs.clone()),
        profile().connection,
        recorder_core::Credentials::new("demo", ""),
        repaint.clone(),
    )
}

pub fn opener(repaint: &egui::Context) -> Opener {
    let repaint = repaint.clone();
    Arc::new(
        move |rec: Recording, tx: Sender<Result<Opened, BackendError>>| {
            let len = rec.duration.unwrap_or(Duration::from_secs(60));
            let scene = usize::from(rec.channel_id.get() - 1);
            let opened = SceneSource::recording(scene, len, rec.start)
                .map(|s| Opened {
                    source: Counted::new(Box::new(s)),
                    seek_supported: true,
                })
                .map_err(BackendError::from);
            let _ = tx.send(opened);
            repaint.request_repaint();
        },
    )
}

/// A live demo stream: the main stream is 1280×720, the sub stream 640×360.
pub fn live_source(
    channel: ChannelId,
    quality: StreamQuality,
) -> Result<Box<dyn Source>, MediaError> {
    let (w, h) = match quality {
        StreamQuality::Main => (1280, 720),
        _ => (640, 360),
    };
    let scene = usize::from(channel.get() - 1);
    Ok(Box::new(SceneSource::new(scene, w, h, None, Utc::now())?))
}

/// Draws a scene frame by frame and encodes it as H.264.
pub struct SceneSource {
    scene: usize,
    w: usize,
    h: usize,
    enc: Encoder,
    frame: u64,
    /// Frames in a recording; `None` for live, which is paced in real time.
    total: Option<u64>,
    live_start: Option<Instant>,
    /// Wall-clock time of frame 0.
    base: DateTime<Utc>,
    keyframe_next: bool,
    rgb: Vec<u8>,
}

impl SceneSource {
    fn new(
        scene: usize,
        w: usize,
        h: usize,
        total: Option<u64>,
        base: DateTime<Utc>,
    ) -> Result<Self, MediaError> {
        let config = EncoderConfig::new()
            .rate_control_mode(RateControlMode::Off)
            .qp(QpRange::new(20, 28))
            .max_frame_rate(FrameRate::from_hz(FPS as f32))
            .skip_frames(false);
        let enc = Encoder::with_api_config(OpenH264API::from_source(), config)
            .map_err(|e| MediaError::Source(format!("demo encoder: {e}")))?;
        Ok(Self {
            scene,
            w,
            h,
            enc,
            frame: 0,
            total,
            live_start: total.is_none().then(Instant::now),
            base,
            keyframe_next: true,
            rgb: vec![0; w * h * 3],
        })
    }

    fn recording(scene: usize, len: Duration, start: DateTime<Utc>) -> Result<Self, MediaError> {
        let frames = (len.as_secs_f64() * FPS) as u64;
        Self::new(scene, 1280, 720, Some(frames), start)
    }
}

impl Source for SceneSource {
    fn next(&mut self, timeout: Duration) -> Result<Next, MediaError> {
        if let Some(start) = self.live_start {
            let due = start + Duration::from_secs_f64(self.frame as f64 / FPS);
            let now = Instant::now();
            if due > now {
                std::thread::sleep((due - now).min(timeout));
                if Instant::now() < due {
                    return Ok(Next::Pending);
                }
            }
        } else if self.total.is_some_and(|t| self.frame >= t) {
            return Ok(Next::End);
        }
        let offset = Duration::from_secs_f64(self.frame as f64 / FPS);
        let at = self.base + chrono::Duration::from_std(offset).unwrap_or_default();
        // Scene time follows the clock, so a reopened stream carries on.
        let t = (at.timestamp_millis() % 3_600_000) as f32 / 1000.0;
        draw(
            &mut self.rgb,
            self.w,
            self.h,
            self.scene,
            t,
            &at.with_timezone(&Local)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string(),
            self.frame,
        );
        if self.keyframe_next || self.frame % GOP == 0 {
            self.enc.force_intra_frame();
            self.keyframe_next = false;
        }
        let yuv = YUVBuffer::from_rgb8_source(RgbSliceU8::new(&self.rgb, (self.w, self.h)));
        let data = self
            .enc
            .encode(&yuv)
            .map_err(|e| MediaError::Source(format!("demo encoder: {e}")))?
            .to_vec();
        self.frame += 1;
        Ok(Next::Unit(AccessUnit {
            keyframe: media::h264::is_keyframe(&data),
            data,
            pts: Some(offset),
        }))
    }

    fn can_seek(&self) -> bool {
        self.total.is_some()
    }

    fn seek(&mut self, to: Duration) -> Result<(), MediaError> {
        let Some(total) = self.total else {
            return Err(MediaError::Unsupported("seek"));
        };
        self.frame = ((to.as_secs_f64() * FPS) as u64).min(total);
        self.keyframe_next = true;
        Ok(())
    }
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

type Rgb = [u8; 3];

/// Drawing in fractions of the picture: x by width, y by height. Radii are
/// fractions of the height, so circles stay round.
struct Canvas<'a> {
    px: &'a mut [u8],
    w: usize,
    h: usize,
}

impl Canvas<'_> {
    fn span(&self, a: f32, b: f32, n: usize) -> (usize, usize) {
        let lo = (a.min(b) * n as f32).round().clamp(0.0, n as f32) as usize;
        let hi = (a.max(b) * n as f32).round().clamp(0.0, n as f32) as usize;
        (lo, hi)
    }

    fn put(&mut self, x: usize, y: usize, c: Rgb, alpha: f32) {
        let i = (y * self.w + x) * 3;
        for k in 0..3 {
            let old = f32::from(self.px[i + k]);
            self.px[i + k] = (old + (f32::from(c[k]) - old) * alpha) as u8;
        }
    }

    fn rect_a(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, c: Rgb, alpha: f32) {
        let (xa, xb) = self.span(x0, x1, self.w);
        let (ya, yb) = self.span(y0, y1, self.h);
        for y in ya..yb {
            for x in xa..xb {
                self.put(x, y, c, alpha);
            }
        }
    }

    fn rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, c: Rgb) {
        self.rect_a(x0, y0, x1, y1, c, 1.0);
    }

    fn gradient(&mut self, y0: f32, y1: f32, top: Rgb, bottom: Rgb) {
        let (ya, yb) = self.span(y0, y1, self.h);
        for y in ya..yb {
            let f = (y - ya) as f32 / (yb - ya).max(1) as f32;
            let c = [0, 1, 2].map(|k| {
                (f32::from(top[k]) + (f32::from(bottom[k]) - f32::from(top[k])) * f) as u8
            });
            for x in 0..self.w {
                self.put(x, y, c, 1.0);
            }
        }
    }

    fn ellipse_a(&mut self, cx: f32, cy: f32, rx: f32, ry: f32, c: Rgb, alpha: f32) {
        let (w, h) = (self.w as f32, self.h as f32);
        let (pcx, pcy, prx, pry) = (cx * w, cy * h, rx * h, ry * h);
        let ya = (pcy - pry).floor().max(0.0) as usize;
        let yb = ((pcy + pry).ceil().max(0.0) as usize).min(self.h);
        let xa = (pcx - prx).floor().max(0.0) as usize;
        let xb = ((pcx + prx).ceil().max(0.0) as usize).min(self.w);
        for y in ya..yb {
            for x in xa..xb {
                let dx = (x as f32 + 0.5 - pcx) / prx;
                let dy = (y as f32 + 0.5 - pcy) / pry;
                if dx * dx + dy * dy <= 1.0 {
                    self.put(x, y, c, alpha);
                }
            }
        }
    }

    fn circle(&mut self, cx: f32, cy: f32, r: f32, c: Rgb) {
        self.ellipse_a(cx, cy, r, r, c, 1.0);
    }

    /// Filled polygon (even-odd rule).
    fn poly(&mut self, pts: &[(f32, f32)], c: Rgb) {
        let (w, h) = (self.w as f32, self.h as f32);
        let p: Vec<(f32, f32)> = pts.iter().map(|&(x, y)| (x * w, y * h)).collect();
        let ya = p.iter().map(|q| q.1).fold(f32::MAX, f32::min).max(0.0) as usize;
        let yb = (p
            .iter()
            .map(|q| q.1)
            .fold(f32::MIN, f32::max)
            .ceil()
            .max(0.0) as usize)
            .min(self.h);
        let mut xs = Vec::new();
        for y in ya..yb {
            let sy = y as f32 + 0.5;
            xs.clear();
            for i in 0..p.len() {
                let (a, b) = (p[i], p[(i + 1) % p.len()]);
                if (a.1 <= sy) != (b.1 <= sy) {
                    xs.push(a.0 + (sy - a.1) / (b.1 - a.1) * (b.0 - a.0));
                }
            }
            xs.sort_by(f32::total_cmp);
            for pair in xs.chunks_exact(2) {
                let xa = pair[0].round().clamp(0.0, w) as usize;
                let xb = pair[1].round().clamp(0.0, w) as usize;
                for x in xa..xb {
                    self.put(x, y, c, 1.0);
                }
            }
        }
    }

    fn text(&mut self, x: usize, y: usize, s: &str, scale: usize, c: Rgb) {
        for (shadow, colour) in [(scale.div_ceil(2), [0, 0, 0]), (0, c)] {
            let mut cx = x + shadow;
            for ch in s.chars() {
                let rows = glyph(ch);
                for (r, bits) in rows.iter().enumerate() {
                    for col in 0..5 {
                        if bits >> (4 - col) & 1 == 1 {
                            for dy in 0..scale {
                                for dx in 0..scale {
                                    let (px, py) =
                                        (cx + col * scale + dx, y + shadow + r * scale + dy);
                                    if px < self.w && py < self.h {
                                        self.put(px, py, colour, 1.0);
                                    }
                                }
                            }
                        }
                    }
                }
                cx += 6 * scale;
            }
        }
    }
}

/// 5×7 bitmaps for the few characters the overlays use.
fn glyph(c: char) -> [u8; 7] {
    match c {
        '0' => [14, 17, 19, 21, 25, 17, 14],
        '1' => [4, 12, 4, 4, 4, 4, 14],
        '2' => [14, 17, 1, 2, 4, 8, 31],
        '3' => [31, 2, 4, 2, 1, 17, 14],
        '4' => [2, 6, 10, 18, 31, 2, 2],
        '5' => [31, 16, 30, 1, 1, 17, 14],
        '6' => [6, 8, 16, 30, 17, 17, 14],
        '7' => [31, 1, 2, 4, 8, 8, 8],
        '8' => [14, 17, 17, 14, 17, 17, 14],
        '9' => [14, 17, 17, 15, 1, 2, 12],
        '-' => [0, 0, 0, 31, 0, 0, 0],
        ':' => [0, 12, 12, 0, 12, 12, 0],
        'A' => [14, 17, 17, 31, 17, 17, 17],
        'C' => [14, 17, 16, 16, 16, 17, 14],
        'D' => [28, 18, 17, 17, 17, 18, 28],
        'E' => [31, 16, 16, 30, 16, 16, 31],
        'I' => [14, 4, 4, 4, 4, 4, 14],
        'M' => [17, 27, 21, 21, 17, 17, 17],
        'O' => [14, 17, 17, 17, 17, 17, 14],
        'R' => [30, 17, 17, 30, 20, 18, 17],
        _ => [0; 7],
    }
}

fn draw(rgb: &mut [u8], w: usize, h: usize, scene: usize, t: f32, stamp: &str, frame: u64) {
    // Start from a blank picture: grain must not build up frame after frame.
    rgb.fill(96);
    let mut c = Canvas { px: rgb, w, h };
    match scene {
        0 => driveway(&mut c, t),
        1 => front_door(&mut c, t),
        2 => garden(&mut c, t),
        3 => garage(&mut c, t),
        4 => side_gate(&mut c, t),
        5 => back_yard(&mut c, t),
        6 => street(&mut c, t),
        _ => workshop(&mut c, t),
    }
    let night = NIGHT.get(scene).copied().unwrap_or(false);
    finish(&mut c, night, frame);
    let s = (h / 150).max(2);
    let m = 4 * s;
    c.text(m, m, stamp, s, [255, 255, 255]);
    c.text(w.saturating_sub(m + 4 * 6 * s), m, "DEMO", s, [255, 210, 0]);
    let label = format!("CAM {}{}", scene + 1, if night { " IR" } else { "" });
    c.text(m, h.saturating_sub(m + 7 * s), &label, s, [255, 255, 255]);
}

/// Camera look: infrared greyscale at night, sensor grain and a vignette.
fn finish(c: &mut Canvas<'_>, night: bool, frame: u64) {
    let mut rng = Rng(frame.wrapping_mul(0x2545_f491_4f6c_dd1d) | 1);
    let (w, h) = (c.w as f32, c.h as f32);
    for y in 0..c.h {
        let dy = (y as f32 / h - 0.5) * 2.0;
        for x in 0..c.w {
            let dx = (x as f32 / w - 0.5) * 2.0;
            let shade = 1.0 - 0.28 * (dx * dx + dy * dy) / 2.0;
            let grain = (rng.next() % 15) as f32 - 7.0;
            let i = (y * c.w + x) * 3;
            let px = &mut c.px[i..i + 3];
            if night {
                let l = 0.3 * f32::from(px[0]) + 0.59 * f32::from(px[1]) + 0.11 * f32::from(px[2]);
                let v = (l * 1.15 * shade + grain).clamp(0.0, 255.0) as u8;
                px.fill(v);
            } else {
                for p in px.iter_mut() {
                    *p = (f32::from(*p) * shade + grain).clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
}

/// 0..1 over `period` seconds.
fn cycle(t: f32, period: f32) -> f32 {
    (t % period) / period
}

fn car(c: &mut Canvas<'_>, x: f32, y: f32, s: f32, body: Rgb, facing_right: bool) {
    let k = c.h as f32 / c.w as f32; // height fraction -> width fraction
    let (len, ht) = (0.26 * s * k, 0.09 * s);
    c.rect(x - len, y - ht * 0.55, x + len, y + ht * 0.45, body);
    let cab = if facing_right { -0.25 } else { 0.25 };
    c.rect(
        x + (cab - 0.45) * len,
        y - ht * 1.25,
        x + (cab + 0.45) * len,
        y - ht * 0.5,
        body,
    );
    c.rect(
        x + (cab - 0.38) * len,
        y - ht * 1.12,
        x + (cab + 0.38) * len,
        y - ht * 0.6,
        [150, 195, 225],
    );
    for side in [-0.6, 0.6] {
        c.circle(x + side * len, y + ht * 0.45, 0.035 * s, [25, 25, 28]);
        c.circle(x + side * len, y + ht * 0.45, 0.015 * s, [160, 160, 165]);
    }
    let lamp = if facing_right { 0.97 } else { -0.97 };
    c.rect(
        x + lamp * len - 0.01 * k,
        y - ht * 0.4,
        x + lamp * len + 0.01 * k,
        y - ht * 0.15,
        [255, 240, 170],
    );
}

fn person(c: &mut Canvas<'_>, x: f32, y: f32, s: f32, shirt: Rgb, t: f32) {
    let k = c.h as f32 / c.w as f32;
    let stride = (t * 6.0).sin() * 0.03 * s * k;
    c.rect(
        x - 0.02 * s * k + stride,
        y - 0.14 * s,
        x - 0.002 * s * k + stride,
        y,
        [50, 55, 80],
    );
    c.rect(
        x + 0.002 * s * k - stride,
        y - 0.14 * s,
        x + 0.02 * s * k - stride,
        y,
        [50, 55, 80],
    );
    c.rect(
        x - 0.035 * s * k,
        y - 0.3 * s,
        x + 0.035 * s * k,
        y - 0.13 * s,
        shirt,
    );
    c.circle(x, y - 0.34 * s, 0.045 * s, [225, 185, 150]);
    c.ellipse_a(x, y - 0.37 * s, 0.047 * s, 0.025 * s, [70, 50, 35], 1.0);
}

fn tree(c: &mut Canvas<'_>, x: f32, ground: f32, s: f32, t: f32) {
    let k = c.h as f32 / c.w as f32;
    let sway = (t * 0.8 + x * 10.0).sin() * 0.006;
    c.rect(
        x - 0.015 * s * k,
        ground - 0.2 * s,
        x + 0.015 * s * k,
        ground,
        [100, 70, 45],
    );
    c.circle(x + sway, ground - 0.27 * s, 0.13 * s, [55, 115, 55]);
    c.circle(
        x - 0.05 * s * k + sway,
        ground - 0.22 * s,
        0.09 * s,
        [65, 130, 60],
    );
    c.circle(
        x + 0.06 * s * k + sway,
        ground - 0.24 * s,
        0.1 * s,
        [48, 105, 50],
    );
}

fn cloud(c: &mut Canvas<'_>, x: f32, y: f32, s: f32) {
    let k = c.h as f32 / c.w as f32;
    for (dx, dy, r) in [(0.0, 0.0, 0.05), (0.06, 0.01, 0.04), (-0.06, 0.012, 0.035)] {
        c.circle(x + dx * s * k * 1.6, y + dy * s, r * s, [245, 248, 252]);
    }
}

fn house(c: &mut Canvas<'_>, x0: f32, x1: f32, top: f32, ground: f32, wall: Rgb, roof: Rgb) {
    let mid = (x0 + x1) / 2.0;
    let overhang = (x1 - x0) * 0.06;
    c.rect(x0, top, x1, ground, wall);
    c.poly(
        &[
            (x0 - overhang, top + 0.01),
            (mid, top - (ground - top) * 0.45),
            (x1 + overhang, top + 0.01),
        ],
        roof,
    );
    let ww = (x1 - x0) * 0.16;
    for wx in [x0 + (x1 - x0) * 0.15, x1 - (x1 - x0) * 0.15 - ww] {
        c.rect(
            wx,
            top + (ground - top) * 0.15,
            wx + ww,
            top + (ground - top) * 0.45,
            [60, 70, 85],
        );
        c.rect(
            wx + ww * 0.08,
            top + (ground - top) * 0.18,
            wx + ww * 0.92,
            top + (ground - top) * 0.42,
            [205, 220, 235],
        );
    }
}

fn driveway(c: &mut Canvas<'_>, t: f32) {
    c.gradient(0.0, 0.42, [110, 160, 220], [185, 210, 238]);
    cloud(c, 0.1 + cycle(t, 90.0) * 1.0, 0.1, 1.0);
    c.rect(0.0, 0.42, 1.0, 1.0, [92, 148, 70]);
    house(c, 0.04, 0.52, 0.2, 0.55, [214, 190, 160], [140, 70, 60]);
    c.rect(0.2, 0.37, 0.4, 0.55, [180, 182, 188]);
    for i in 0..5 {
        let y = 0.39 + i as f32 * 0.032;
        c.rect(0.2, y, 0.4, y + 0.004, [150, 152, 160]);
    }
    c.poly(
        &[(0.2, 0.55), (0.4, 0.55), (0.82, 1.0), (0.02, 1.0)],
        [158, 156, 150],
    );
    tree(c, 0.78, 0.55, 1.3, t);
    tree(c, 0.93, 0.5, 0.9, t);
    // A car pulls up the drive, waits, then backs out.
    let p = cycle(t, 30.0);
    let along = match p {
        p if p < 0.25 => p / 0.25,
        p if p < 0.6 => 1.0,
        p if p < 0.85 => 1.0 - (p - 0.6) / 0.25,
        _ => 0.0,
    };
    let along = along * along * (3.0 - 2.0 * along);
    if p < 0.85 {
        let y = 0.93 - along * 0.2;
        car(
            c,
            0.45 - along * 0.12,
            y,
            1.1 + (1.0 - along) * 0.3,
            [190, 40, 45],
            false,
        );
    }
}

fn front_door(c: &mut Canvas<'_>, t: f32) {
    c.rect(0.0, 0.0, 1.0, 1.0, [222, 205, 180]);
    for row in 0..18 {
        let y = row as f32 * 0.045;
        c.rect(0.0, y, 1.0, y + 0.004, [205, 186, 160]);
    }
    c.rect(0.0, 0.8, 1.0, 1.0, [120, 118, 112]);
    c.rect(0.36, 0.12, 0.62, 0.8, [245, 245, 240]);
    c.rect(0.38, 0.15, 0.6, 0.8, [40, 80, 120]);
    c.rect(0.41, 0.2, 0.57, 0.42, [32, 66, 100]);
    c.rect(0.41, 0.48, 0.57, 0.74, [32, 66, 100]);
    c.circle(0.565, 0.48, 0.015, [220, 190, 90]);
    c.rect(0.45, 0.25, 0.53, 0.28, [220, 190, 90]);
    c.rect(0.38, 0.8, 0.6, 0.86, [130, 80, 50]);
    for (x, s) in [(0.24, 1.0), (0.76, 1.0)] {
        c.poly(
            &[
                (x - 0.04 * s, 0.68),
                (x + 0.04 * s, 0.68),
                (x + 0.03 * s, 0.8),
                (x - 0.03 * s, 0.8),
            ],
            [170, 90, 60],
        );
        c.circle(x, 0.6, 0.11 * s, [60, 125, 60]);
        c.circle(x - 0.02, 0.56, 0.06 * s, [75, 140, 70]);
    }
    c.rect(0.8, 0.3, 0.9, 0.36, [70, 70, 70]);
    c.text(
        (0.825 * c.w as f32) as usize,
        (0.315 * c.h as f32) as usize,
        "12",
        (c.h / 220).max(1),
        [230, 230, 230],
    );
    // Someone walks past every 20 s.
    let p = cycle(t + 5.0, 20.0);
    if p < 0.5 {
        let x = -0.1 + p / 0.5 * 1.2;
        person(c, x, 0.97, 2.2, [200, 120, 40], t);
    }
}

fn garden(c: &mut Canvas<'_>, t: f32) {
    c.gradient(0.0, 0.5, [95, 150, 215], [175, 205, 235]);
    c.circle(0.85, 0.12, 0.06, [255, 240, 170]);
    cloud(c, cycle(t, 120.0) * 1.3 - 0.15, 0.12, 1.2);
    cloud(c, cycle(t + 50.0, 150.0) * 1.3 - 0.15, 0.22, 0.8);
    c.rect(0.0, 0.42, 1.0, 0.56, [150, 110, 75]);
    for i in 0..26 {
        let x = i as f32 * 0.04;
        c.rect(x, 0.4, x + 0.03, 0.56, [170, 128, 88]);
    }
    c.gradient(0.56, 1.0, [100, 160, 75], [80, 140, 60]);
    for i in 0..5 {
        let y = 0.6 + i as f32 * 0.09;
        c.rect_a(0.0, y, 1.0, y + 0.045, [255, 255, 255], 0.06);
    }
    tree(c, 0.15, 0.62, 1.6, t);
    tree(c, 0.88, 0.6, 1.3, t);
    for (x, col) in [
        (0.4, [220, 70, 90]),
        (0.46, [240, 200, 60]),
        (0.52, [200, 90, 200]),
        (0.58, [240, 120, 60]),
    ] {
        c.rect(x - 0.002, 0.55, x + 0.002, 0.62, [60, 110, 50]);
        c.circle(x, 0.55, 0.018, col);
    }
    // A ball rolls across the lawn.
    let p = cycle(t, 16.0);
    let x = -0.05 + p * 1.1;
    c.circle(x, 0.86, 0.035, [230, 60, 50]);
    c.circle(x + 0.006, 0.85, 0.012, [250, 250, 250]);
}

fn garage(c: &mut Canvas<'_>, t: f32) {
    c.rect(0.0, 0.0, 1.0, 1.0, [120, 120, 125]);
    c.poly(
        &[(0.0, 0.7), (1.0, 0.7), (1.0, 1.0), (0.0, 1.0)],
        [90, 90, 92],
    );
    for x in [0.05, 0.75] {
        for s in 0..4 {
            let y = 0.18 + s as f32 * 0.13;
            c.rect(x, y, x + 0.2, y + 0.015, [160, 160, 160]);
            for b in 0..3 {
                let bx = x + 0.02 + b as f32 * 0.06;
                c.rect(bx, y - 0.07, bx + 0.045, y, [140 + b * 20, 130, 110]);
            }
        }
    }
    car(c, 0.5, 0.78, 2.2, [80, 80, 90], true);
    // The light by the door flickers on and off.
    let lit = cycle(t, 9.0) < 0.5;
    if lit {
        c.ellipse_a(0.5, 0.05, 0.4, 0.12, [255, 255, 255], 0.25);
    }
    c.rect(0.46, 0.02, 0.54, 0.05, [210, 210, 210]);
}

fn side_gate(c: &mut Canvas<'_>, t: f32) {
    c.gradient(0.0, 0.35, [40, 45, 60], [70, 75, 90]);
    c.rect(0.0, 0.35, 0.3, 1.0, [150, 130, 120]);
    for r in 0..14 {
        let y = 0.35 + r as f32 * 0.05;
        c.rect(0.0, y, 0.3, y + 0.006, [120, 105, 95]);
    }
    c.poly(
        &[(0.3, 1.0), (0.42, 0.55), (0.62, 0.55), (0.9, 1.0)],
        [105, 105, 100],
    );
    c.rect(0.62, 0.3, 1.0, 1.0, [110, 115, 100]);
    c.rect(0.4, 0.25, 0.64, 0.56, [95, 70, 50]);
    for i in 0..7 {
        let x = 0.41 + i as f32 * 0.033;
        c.rect(x, 0.26, x + 0.022, 0.55, [125, 95, 68]);
    }
    for (x, col) in [(0.08, [60, 110, 70]), (0.18, [70, 70, 75])] {
        c.rect(x, 0.6, x + 0.09, 0.9, col);
        c.rect(x - 0.005, 0.58, x + 0.095, 0.62, col);
    }
    // A fox trots along the path now and then.
    let p = cycle(t + 3.0, 25.0);
    if p < 0.35 {
        let q = p / 0.35;
        let (x, y) = (0.85 - q * 0.45, 0.95 - q * 0.33);
        let s = 1.0 - q * 0.5;
        c.ellipse_a(x, y, 0.06 * s, 0.03 * s, [190, 100, 50], 1.0);
        c.circle(x - 0.035 * s, y - 0.025 * s, 0.022 * s, [190, 100, 50]);
        c.ellipse_a(
            x + 0.07 * s,
            y - 0.01 * s,
            0.035 * s,
            0.012 * s,
            [220, 220, 220],
            1.0,
        );
        let eye = [255, 255, 255];
        c.circle(x - 0.042 * s, y - 0.03 * s, 0.004 * s, eye);
    }
}

fn back_yard(c: &mut Canvas<'_>, t: f32) {
    c.gradient(0.0, 0.45, [250, 160, 90], [255, 210, 150]);
    c.circle(0.2, 0.38, 0.07, [255, 235, 180]);
    c.rect(0.0, 0.3, 1.0, 0.45, [80, 70, 90]);
    for i in 0..8 {
        let x = i as f32 * 0.14;
        c.poly(
            &[(x, 0.32), (x + 0.07, 0.24), (x + 0.14, 0.32)],
            [70, 60, 80],
        );
    }
    c.gradient(0.45, 1.0, [170, 150, 130], [140, 120, 105]);
    for r in 0..6 {
        let y = 0.5 + r as f32 * 0.09;
        c.rect(0.0, y, 1.0, y + 0.004, [120, 100, 88]);
    }
    for i in 0..9 {
        let x = i as f32 * 0.125;
        c.poly(
            &[
                (0.5 + (x - 0.5) * 0.7, 0.45),
                (0.5 + (x - 0.5) * 0.7 + 0.004, 0.45),
                (x + 0.006, 1.0),
                (x, 1.0),
            ],
            [120, 100, 88],
        );
    }
    c.ellipse_a(0.5, 0.72, 0.14, 0.04, [235, 235, 230], 1.0);
    c.rect(0.49, 0.72, 0.51, 0.86, [200, 200, 195]);
    for x in [0.36, 0.64] {
        c.rect(x - 0.03, 0.7, x + 0.03, 0.78, [60, 90, 120]);
        c.rect(x - 0.03, 0.62, x - 0.022, 0.86, [60, 90, 120]);
    }
    // Washing on the line, flapping.
    c.rect(0.05, 0.2, 0.95, 0.205, [60, 60, 60]);
    for (i, col) in [
        [230, 80, 80],
        [80, 140, 220],
        [250, 250, 250],
        [240, 200, 60],
        [100, 190, 120],
    ]
    .iter()
    .enumerate()
    {
        let x = 0.15 + i as f32 * 0.16;
        let flap = (t * 3.0 + i as f32).sin() * 0.015;
        c.poly(
            &[
                (x, 0.205),
                (x + 0.09, 0.205),
                (x + 0.09 + flap, 0.33),
                (x + flap, 0.33),
            ],
            *col,
        );
    }
}

fn street(c: &mut Canvas<'_>, t: f32) {
    c.gradient(0.0, 0.3, [120, 170, 225], [190, 215, 240]);
    for (i, (wall, roof)) in [
        ([200, 120, 100], [90, 60, 60]),
        ([230, 220, 190], [110, 80, 70]),
        ([180, 190, 200], [70, 70, 80]),
        ([210, 170, 120], [100, 60, 50]),
    ]
    .iter()
    .enumerate()
    {
        let x = 0.02 + i as f32 * 0.25;
        house(c, x, x + 0.21, 0.16, 0.42, *wall, *roof);
    }
    c.rect(0.0, 0.42, 1.0, 0.5, [190, 188, 182]);
    c.rect(0.0, 0.5, 1.0, 0.86, [70, 72, 76]);
    for i in 0..10 {
        let x = i as f32 * 0.11;
        c.rect(x, 0.675, x + 0.06, 0.685, [235, 235, 220]);
    }
    c.rect(0.0, 0.86, 1.0, 1.0, [190, 188, 182]);
    let a = cycle(t, 14.0);
    car(c, -0.2 + a * 1.4, 0.64, 1.0, [40, 90, 170], true);
    let b = cycle(t + 6.0, 18.0);
    car(c, 1.2 - b * 1.4, 0.8, 1.2, [235, 235, 235], false);
    let d = cycle(t + 2.0, 26.0);
    car(c, -0.2 + d * 1.4, 0.64, 1.0, [60, 140, 80], true);
    let p = cycle(t, 32.0);
    person(c, 1.05 - p * 1.1, 0.96, 1.3, [90, 60, 160], t);
}

fn workshop(c: &mut Canvas<'_>, t: f32) {
    c.rect(0.0, 0.0, 1.0, 1.0, [150, 135, 115]);
    c.rect(0.0, 0.72, 1.0, 1.0, [110, 95, 80]);
    c.rect(0.08, 0.15, 0.92, 0.5, [185, 165, 130]);
    for i in 0..28 {
        for j in 0..10 {
            c.circle(
                0.1 + i as f32 * 0.03,
                0.17 + j as f32 * 0.033,
                0.003,
                [140, 120, 95],
            );
        }
    }
    for (i, (x, ht)) in [
        (0.15, 0.12),
        (0.22, 0.18),
        (0.3, 0.1),
        (0.38, 0.15),
        (0.62, 0.14),
        (0.7, 0.2),
        (0.8, 0.11),
    ]
    .iter()
    .enumerate()
    {
        let col = if i % 2 == 0 {
            [200, 60, 50]
        } else {
            [70, 70, 80]
        };
        c.rect(*x, 0.22, x + 0.015, 0.22 + ht, col);
        c.rect(x - 0.01, 0.22, x + 0.025, 0.25, [90, 90, 95]);
    }
    c.rect(0.05, 0.55, 0.95, 0.6, [140, 95, 60]);
    c.rect(0.08, 0.6, 0.11, 0.9, [120, 80, 50]);
    c.rect(0.89, 0.6, 0.92, 0.9, [120, 80, 50]);
    c.rect(0.3, 0.5, 0.42, 0.55, [60, 110, 170]);
    c.rect(0.6, 0.47, 0.64, 0.55, [220, 180, 60]);
    // A desk lamp whose pool of light breathes slightly.
    let glow = 0.22 + (t * 0.7).sin() * 0.04;
    c.ellipse_a(0.5, 0.57, 0.5, 0.06, [255, 230, 160], glow);
    c.rect(0.47, 0.08, 0.53, 0.1, [60, 60, 60]);
    c.poly(
        &[(0.44, 0.1), (0.56, 0.1), (0.53, 0.06), (0.47, 0.06)],
        [200, 60, 50],
    );
}

/// Development tour: with `SWANN_VIEWER_DEMO_SHOTS=<folder>`, the demo walks
/// through its screens and saves each as a PPM image of this window.
pub struct Tour {
    dir: PathBuf,
    start: Instant,
    next: usize,
    shooting: Option<&'static str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Shoot(&'static str),
    EnlargeFirst,
    Grid,
    Recordings,
    PlayRow(usize),
    Settings,
    Quit,
}

const SCRIPT: &[(f32, Step)] = &[
    (8.0, Step::Shoot("live-grid")),
    (8.5, Step::EnlargeFirst),
    (14.0, Step::Shoot("live-single")),
    (14.5, Step::Grid),
    (15.0, Step::Recordings),
    (17.0, Step::PlayRow(0)),
    (23.0, Step::Shoot("recordings")),
    (23.5, Step::Settings),
    (25.0, Step::Shoot("settings")),
    (26.0, Step::Quit),
];

impl Tour {
    pub fn from_env() -> Option<Self> {
        let dir = PathBuf::from(std::env::var_os("SWANN_VIEWER_DEMO_SHOTS")?);
        Some(Self {
            dir,
            start: Instant::now(),
            next: 0,
            shooting: None,
        })
    }

    /// Per frame: saves a finished screenshot and returns the step that is due.
    pub fn poll(&mut self, ctx: &egui::Context) -> Option<Step> {
        ctx.request_repaint_after(Duration::from_millis(100));
        if let Some(name) = self.shooting {
            let image = ctx.input(|i| {
                i.raw.events.iter().find_map(|e| match e {
                    egui::Event::Screenshot { image, .. } => Some(image.clone()),
                    _ => None,
                })
            });
            let image = image?;
            let [w, h] = image.size;
            let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
            for p in &image.pixels {
                ppm.extend_from_slice(&[p.r(), p.g(), p.b()]);
            }
            if let Err(e) = std::fs::write(self.dir.join(format!("{name}.ppm")), ppm) {
                tracing::warn!("demo screenshot {name}: {e}");
            }
            self.shooting = None;
        }
        let (at, step) = *SCRIPT.get(self.next)?;
        if self.start.elapsed().as_secs_f32() < at {
            return None;
        }
        self.next += 1;
        if let Step::Shoot(name) = step {
            self.shooting = Some(name);
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
            return None;
        }
        Some(step)
    }
}

#[cfg(test)]
mod tests {
    use media::{OpenH264Decoder, VideoDecoder};

    use super::*;

    #[test]
    fn every_scene_encodes_and_decodes() {
        for scene in 0..8 {
            let mut src = SceneSource::new(scene, 320, 180, Some(3), Utc::now()).expect("source");
            let mut dec = OpenH264Decoder::new().expect("decoder");
            let mut pictures = 0;
            while let Next::Unit(u) = src.next(Duration::ZERO).expect("next") {
                if let Some(p) = dec.decode(&u).expect("decode") {
                    assert_eq!((p.width, p.height), (320, 180));
                    pictures += 1;
                }
            }
            assert_eq!(pictures, 3, "scene {scene}");
        }
    }

    #[test]
    fn recordings_seek_and_end() {
        let mut src =
            SceneSource::recording(0, Duration::from_secs(2), Utc::now()).expect("source");
        assert!(src.can_seek());
        src.seek(Duration::from_secs(5)).expect("seek");
        assert_eq!(src.next(Duration::ZERO), Ok(Next::End));
        src.seek(Duration::from_secs(1)).expect("seek");
        let Ok(Next::Unit(u)) = src.next(Duration::ZERO) else {
            panic!("a picture after seeking back");
        };
        assert!(u.keyframe, "seeking starts at a keyframe");
        assert_eq!(u.pts, Some(Duration::from_secs(1)));
    }

    #[test]
    fn archive_is_ordered_and_recent() {
        let recs = archive();
        let now = Utc::now();
        assert!(recs.len() > 100);
        assert!(recs
            .iter()
            .all(|r| r.end.is_some_and(|e| e <= now && e > r.start)));
        for id in ChannelId::all() {
            assert!(recs.iter().any(|r| r.channel_id == id));
        }
    }
}
