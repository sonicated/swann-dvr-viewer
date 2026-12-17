// Release builds on Windows are GUI-only (no console window); logs go to files.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
#[cfg(feature = "demo")]
mod demo;
mod live;
mod logging;
mod recordings;
mod secrets;
mod settings;
mod texture;

use eframe::egui;
use recorder_core::secrets::PasswordVault;
use recorder_core::Profile;

/// The window and taskbar icon.
fn icon() -> egui::IconData {
    eframe::icon_data::from_png_bytes(include_bytes!("../../../assets/icon-256.png"))
        .unwrap_or_default()
}

fn main() -> eframe::Result<()> {
    logging::init();
    tracing::info!("swann-dvr-viewer {}", env!("CARGO_PKG_VERSION"));

    let path = Profile::default_path();
    // Development only: run with another profile without touching the real one.
    #[cfg(debug_assertions)]
    let path = std::env::var_os("SWANN_VIEWER_PROFILE")
        .map(std::path::PathBuf::from)
        .or(path);
    let (profile, startup_error) = match path.as_deref().map(Profile::load) {
        Some(Ok(p)) => (p, None),
        Some(Err(e)) => {
            tracing::warn!("{e}");
            (Profile::default(), Some(format!("{e}. Using defaults.")))
        }
        None => (
            Profile::default(),
            Some("No settings directory; settings will not be saved.".into()),
        ),
    };
    // No saved profile yet: open the setup screen first.
    let first_run = path.as_deref().is_some_and(|p| !p.exists());
    let vault = PasswordVault::new(secrets::os_store());

    eframe::run_native(
        "Swann DVR Viewer",
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_inner_size([1280.0, 800.0])
                .with_icon(icon())
                // Matches the .desktop file, so Linux desktops show its icon.
                .with_app_id("swann-dvr-viewer")
                .with_min_inner_size([480.0, 320.0]),
            ..Default::default()
        },
        Box::new(move |cc| {
            // Demo build: synthetic cameras, no recorder and no saved settings.
            #[cfg(feature = "demo")]
            {
                let _ = (profile, path, startup_error, first_run);
                Ok(Box::new(app::App::demo(&cc.egui_ctx, vault)))
            }
            #[cfg(not(feature = "demo"))]
            Ok(Box::new(app::App::new(
                &cc.egui_ctx,
                profile,
                path,
                vault,
                startup_error,
                first_run,
            )))
        }),
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn window_icon_decodes() {
        let icon = super::icon();
        assert_eq!((icon.width, icon.height), (256, 256));
        assert_eq!(icon.rgba.len(), 256 * 256 * 4);
    }
}
