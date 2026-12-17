//! Settings and first-run setup (spec "Setup" / FR-01, FR-02): address,
//! username, password, advanced ports, RTSP path and recorder time zone,
//! channel selection and names, and Test Connection, which reports live,
//! search and replay separately (a live stream alone proves nothing about
//! playback).
//!
//! The form edits a draft; nothing changes until Save. The password typed
//! here is used for the test and the next sign-in only, never written to the
//! profile.

use std::sync::mpsc::{self, Receiver, TryRecvError};

use eframe::egui::{self, Color32, RichText};
use recorder_core::connection::{failure_message, test_connection, Check, ConnectionReport};
use recorder_core::{BackendError, Channel, ChannelId, Credentials, Profile};
use swann::backend::SwannBackend;

/// What the form asks the app to do after a frame.
pub enum Action {
    None,
    Cancel,
    Save {
        profile: Box<Profile>,
        /// Entered in the form; `None` means use the saved or session password.
        password: Option<String>,
    },
}

enum Test {
    Running(Receiver<Result<ConnectionReport, BackendError>>),
    Done(Box<Result<ConnectionReport, BackendError>>),
}

pub struct SettingsForm {
    draft: Profile,
    /// Name fields as typed (empty = recorder or default label).
    names: Vec<String>,
    password: String,
    /// The current session's credentials, used for a test when no password
    /// is typed and the username is unchanged.
    session: Option<Credentials>,
    first_run: bool,
    error: Option<String>,
    test: Option<Test>,
    device_channels: Vec<Channel>,
}

impl SettingsForm {
    pub fn new(profile: &Profile, session: Option<Credentials>, first_run: bool) -> Self {
        let mut draft = profile.clone();
        draft.normalize();
        let names = draft
            .channels
            .iter()
            .map(|c| c.name.clone().unwrap_or_default())
            .collect();
        Self {
            draft,
            names,
            password: String::new(),
            session,
            first_run,
            error: None,
            test: None,
            device_channels: Vec::new(),
        }
    }

    /// The edited profile, normalized and validated, or the first problem.
    fn build(&self) -> Result<Profile, String> {
        let mut p = self.draft.clone();
        p.normalize();
        for (setting, name) in p.channels.iter_mut().zip(&self.names) {
            let trimmed = name.trim();
            setting.name = (!trimmed.is_empty()).then(|| trimmed.to_string());
        }
        p.normalize();
        p.validate().map_err(|e| e.to_string())?;
        if p.selected_channels().is_empty() {
            return Err("select at least one channel".into());
        }
        Ok(p)
    }

    /// Credentials for a test: the typed password, else the session's if it
    /// belongs to the same username.
    fn test_credentials(&self, profile: &Profile) -> Option<Credentials> {
        if !self.password.is_empty() {
            return Some(Credentials::new(
                profile.username.clone(),
                self.password.as_str(),
            ));
        }
        self.session
            .as_ref()
            .filter(|c| c.username == profile.username)
            .cloned()
    }

    fn start_test(&mut self, ctx: &egui::Context) {
        let profile = match self.build() {
            Ok(p) => p,
            Err(e) => {
                self.error = Some(e);
                return;
            }
        };
        let Some(creds) = self.test_credentials(&profile) else {
            self.error = Some("enter the password to test the connection".into());
            return;
        };
        self.error = None;
        let (tx, rx) = mpsc::channel();
        let repaint = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("test-connection".into())
            .spawn(move || {
                let result = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|e| BackendError::Protocol(format!("runtime: {e}")))
                    .and_then(|rt| {
                        rt.block_on(test_connection(
                            &SwannBackend::new(),
                            &profile,
                            &creds,
                            chrono::Utc::now(),
                        ))
                    });
                let _ = tx.send(result);
                repaint.request_repaint();
            });
        match spawned {
            Ok(_) => self.test = Some(Test::Running(rx)),
            Err(e) => self.error = Some(format!("could not start the test: {e}")),
        }
    }

    fn poll_test(&mut self) {
        if let Some(Test::Running(rx)) = &self.test {
            let done = match rx.try_recv() {
                Ok(r) => r,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    Err(BackendError::Protocol("the test stopped".into()))
                }
            };
            if let Ok(report) = &done {
                self.device_channels = report.channels.clone();
            }
            self.test = Some(Test::Done(Box::new(done)));
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) -> Action {
        self.poll_test();
        let mut action = Action::None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.heading(if self.first_run {
                "Set up your recorder"
            } else {
                "Settings"
            });
            if self.first_run {
                ui.label(
                    "Enter the recorder's address and your own account. \
                     The viewer only reads from the recorder and never changes its settings.",
                );
            }
            ui.add_space(8.0);
            self.connection_ui(ui);
            ui.add_space(8.0);
            self.channels_ui(ui);
            ui.add_space(8.0);
            self.test_ui(ui);
            ui.add_space(8.0);
            if let Some(e) = &self.error {
                ui.colored_label(Color32::LIGHT_RED, e);
            }
            ui.horizontal(|ui| {
                let label = if self.first_run {
                    "Save and connect"
                } else {
                    "Save and reconnect"
                };
                if ui.button(label).clicked() {
                    match self.build() {
                        Ok(profile) => {
                            let password = (!self.password.is_empty())
                                .then(|| std::mem::take(&mut self.password));
                            action = Action::Save {
                                profile: Box::new(profile),
                                password,
                            };
                        }
                        Err(e) => self.error = Some(e),
                    }
                }
                if !self.first_run && ui.button("Cancel").clicked() {
                    action = Action::Cancel;
                }
            });
        });
        action
    }

    fn connection_ui(&mut self, ui: &mut egui::Ui) {
        egui::Grid::new("connection")
            .num_columns(2)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                ui.label("Recorder address");
                ui.add(
                    egui::TextEdit::singleline(&mut self.draft.connection.host)
                        .hint_text("e.g. 192.168.1.50"),
                );
                ui.end_row();
                ui.label("Username");
                ui.text_edit_singleline(&mut self.draft.username);
                ui.end_row();
                ui.label("Password");
                ui.add(
                    egui::TextEdit::singleline(&mut self.password)
                        .password(true)
                        .hint_text(if self.session.is_some() {
                            "unchanged"
                        } else {
                            "DVR password"
                        }),
                );
                ui.end_row();
                ui.label("");
                ui.checkbox(
                    &mut self.draft.save_password,
                    "Save password in the system credential store",
                );
                ui.end_row();
            });
        egui::CollapsingHeader::new("Advanced")
            .default_open(false)
            .show(ui, |ui| {
                let c = &mut self.draft.connection;
                egui::Grid::new("advanced")
                    .num_columns(2)
                    .spacing([12.0, 6.0])
                    .show(ui, |ui| {
                        ui.label("Client port (search, playback)");
                        ui.add(egui::DragValue::new(&mut c.client_port).range(1..=65535));
                        ui.end_row();
                        ui.label("RTSP port (live)");
                        ui.add(egui::DragValue::new(&mut c.rtsp_port).range(1..=65535));
                        ui.end_row();
                        ui.label("HTTP port");
                        ui.add(egui::DragValue::new(&mut c.http_port).range(1..=65535));
                        ui.end_row();
                        ui.label("RTSP path template");
                        ui.text_edit_singleline(&mut c.rtsp_path_template)
                            .on_hover_text("{channel} becomes ch01–ch08, {stream} 0 (main) or 1 (sub)");
                        ui.end_row();
                        ui.label("Recorder time zone");
                        ui.text_edit_singleline(&mut c.timezone)
                            .on_hover_text("IANA name, e.g. Europe/London. Times are shown as the recorder's clock.");
                        ui.end_row();
                    });
            });
    }

    fn channels_ui(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("Cameras").strong());
        ui.horizontal(|ui| {
            if ui.small_button("Select all").clicked() {
                self.draft
                    .channels
                    .iter_mut()
                    .for_each(|c| c.selected = true);
            }
            if ui.small_button("Clear").clicked() {
                self.draft
                    .channels
                    .iter_mut()
                    .for_each(|c| c.selected = false);
            }
        });
        egui::Grid::new("channels")
            .num_columns(3)
            .spacing([12.0, 4.0])
            .show(ui, |ui| {
                for (setting, name) in self.draft.channels.iter_mut().zip(self.names.iter_mut()) {
                    let id: ChannelId = setting.id;
                    ui.checkbox(&mut setting.selected, id.to_string());
                    let device = self.device_channels.iter().find(|d| d.id == id);
                    let hint = device
                        .map(|d| d.name.clone())
                        .filter(|n| !n.trim().is_empty())
                        .unwrap_or_else(|| id.to_string());
                    ui.add_sized(
                        [220.0, 20.0],
                        egui::TextEdit::singleline(name).hint_text(hint),
                    );
                    match device.and_then(|d| d.available) {
                        Some(false) => ui.weak("no camera reported"),
                        Some(true) => ui.weak("camera reported"),
                        None => ui.label(""),
                    };
                    ui.end_row();
                }
            });
    }

    fn test_ui(&mut self, ui: &mut egui::Ui) {
        let running = matches!(self.test, Some(Test::Running(_)));
        ui.horizontal(|ui| {
            if ui
                .add_enabled(!running, egui::Button::new("Test connection"))
                .clicked()
            {
                self.start_test(ui.ctx());
            }
            if running {
                ui.spinner();
                ui.label("Checking sign-in, live view, search and playback…");
            }
        });
        let done = match &self.test {
            Some(Test::Done(r)) => Some(r.as_ref()),
            _ => None,
        };
        match done {
            Some(Err(e)) => {
                ui.colored_label(Color32::LIGHT_RED, failure_message(e));
            }
            Some(Ok(r)) => {
                let caps = &r.capabilities;
                ui.label(format!(
                    "Signed in. {} firmware {}",
                    caps.model.as_deref().unwrap_or("Recorder"),
                    caps.firmware.as_deref().unwrap_or("unknown")
                ));
                if caps.is_mock {
                    ui.colored_label(Color32::YELLOW, "MOCK backend (synthetic data)");
                }
                for (what, check) in [
                    ("Live view", &r.live),
                    ("Recording search", &r.search),
                    ("Recording playback", &r.replay),
                ] {
                    let colour = match check {
                        Check::Available => Color32::LIGHT_GREEN,
                        Check::NotChecked(_) => Color32::YELLOW,
                        _ => Color32::LIGHT_RED,
                    };
                    ui.colored_label(colour, format!("{what} ({}): {check}", r.probe_channel));
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ch(n: u8) -> ChannelId {
        ChannelId::new(n).expect("valid channel")
    }

    #[test]
    fn save_applies_names_and_selection() {
        let mut f = SettingsForm::new(&Profile::default(), None, true);
        f.names[1] = "  Drive  ".into();
        f.draft.channels[5].selected = true;
        let p = f.build().expect("valid");
        assert_eq!(p.display_name(ch(2), None), "Drive");
        assert_eq!(p.display_name(ch(3), None), "CH3");
        assert!(p.selected_channels().contains(&ch(6)));
    }

    #[test]
    fn invalid_settings_are_refused_with_a_reason() {
        let mut f = SettingsForm::new(&Profile::default(), None, true);
        f.draft.connection.host = "user@192.168.1.5".into();
        assert!(f.build().expect_err("bad host").contains("address"));

        let mut f = SettingsForm::new(&Profile::default(), None, true);
        f.draft.connection.timezone = "Mars/Olympus".into();
        assert!(f.build().is_err());

        let mut f = SettingsForm::new(&Profile::default(), None, true);
        f.draft.channels.iter_mut().for_each(|c| c.selected = false);
        assert!(f.build().expect_err("none").contains("at least one"));
    }

    #[test]
    fn test_uses_typed_password_or_matching_session() {
        let session = Credentials::new("admin", "secret");
        let mut f = SettingsForm::new(&Profile::default(), Some(session), false);
        let p = f.build().expect("valid");
        assert_eq!(
            f.test_credentials(&p)
                .map(|c| c.expose_password().to_string()),
            Some("secret".into())
        );
        // A different username never borrows the session's password.
        f.draft.username = "viewer".into();
        let p = f.build().expect("valid");
        assert!(f.test_credentials(&p).is_none());
        f.password = "typed".into();
        assert_eq!(
            f.test_credentials(&p)
                .map(|c| c.expose_password().to_string()),
            Some("typed".into())
        );
    }
}
