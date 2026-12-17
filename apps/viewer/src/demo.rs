//! Demo mode, built only with `--features demo`: the synthetic cameras and
//! archive from `viewer-core`, and a tour that takes the README screenshots.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui;
pub use viewer_core::demo::{capabilities, live_source, profile};
use viewer_core::playback::Opener;
use viewer_core::search::Starter;

pub fn starter(repaint: &egui::Context) -> Starter {
    let repaint = repaint.clone();
    viewer_core::demo::starter(Arc::new(move || repaint.request_repaint()))
}

pub fn opener(repaint: &egui::Context) -> Opener {
    let repaint = repaint.clone();
    viewer_core::demo::opener(Arc::new(move || repaint.request_repaint()))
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
