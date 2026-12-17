//! The connection profile: everything the user configures for the one DVR,
//! persisted as JSON. It holds no secrets: the password lives in the OS
//! credential store (opt-in) or only in memory.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::time::RecorderClock;
use crate::{Channel, ChannelId, ConnectionConfig, MAX_CHANNELS};

pub const PROFILE_VERSION: u32 = 1;
pub const MAX_CHANNEL_NAME: usize = 64;
/// Channels selected in a new profile (the four connected cameras).
pub const DEFAULT_SELECTED: u8 = 4;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelSetting {
    pub id: ChannelId,
    pub selected: bool,
    /// User-given name; overrides the device label when set.
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub version: u32,
    pub connection: ConnectionConfig,
    pub username: String,
    /// Opt-in: keep the password in the OS credential store.
    pub save_password: bool,
    /// Always all channels 1..=8 in order, see [`Profile::normalize`].
    pub channels: Vec<ChannelSetting>,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            version: PROFILE_VERSION,
            connection: ConnectionConfig::default(),
            username: "admin".into(),
            save_password: false,
            channels: ChannelId::all()
                .map(|id| ChannelSetting {
                    id,
                    selected: id.get() <= DEFAULT_SELECTED,
                    name: None,
                })
                .collect(),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ProfileError {
    #[error("read {path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("profile {path} is not valid: {reason}")]
    Corrupt { path: PathBuf, reason: String },
    #[error("profile {path} is from a newer version ({version}) of the viewer")]
    TooNew { path: PathBuf, version: u32 },
    #[error("write {path}: {source}")]
    Write {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{0}")]
    Invalid(String),
}

impl Profile {
    /// The per-user profile file (e.g. `~/.config/swann-dvr-viewer/profile.json`
    /// on Linux, `%APPDATA%\swann-dvr-viewer\config\profile.json` on
    /// Windows). `None` if the platform reports no home directory.
    pub fn default_path() -> Option<PathBuf> {
        directories::ProjectDirs::from("", "", "swann-dvr-viewer")
            .map(|d| d.config_dir().join("profile.json"))
    }

    /// Load from `path`; a missing file gives the default profile.
    pub fn load(path: &Path) -> Result<Self, ProfileError> {
        let text = match fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(source) => {
                return Err(ProfileError::Read {
                    path: path.into(),
                    source,
                })
            }
        };
        let mut p: Self = serde_json::from_str(&text).map_err(|e| ProfileError::Corrupt {
            path: path.into(),
            reason: e.to_string(),
        })?;
        if p.version > PROFILE_VERSION {
            return Err(ProfileError::TooNew {
                path: path.into(),
                version: p.version,
            });
        }
        p.version = PROFILE_VERSION;
        p.normalize();
        Ok(p)
    }

    /// Validate, then write atomically (temporary file + rename) so a crash
    /// never leaves a half-written profile.
    pub fn save(&self, path: &Path) -> Result<(), ProfileError> {
        self.validate()?;
        let mut p = self.clone();
        p.normalize();
        let json = serde_json::to_string_pretty(&p)
            .map_err(|e| ProfileError::Invalid(format!("serialize profile: {e}")))?;
        let write_err = |source| ProfileError::Write {
            path: path.into(),
            source,
        };
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            fs::create_dir_all(dir).map_err(write_err)?;
        }
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        let result = (|| {
            let mut f = fs::File::create(&tmp)?;
            f.write_all(json.as_bytes())?;
            f.sync_all()?;
            fs::rename(&tmp, path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        result.map_err(write_err)
    }

    /// Check the fields a user can edit; the message names the first problem.
    pub fn validate(&self) -> Result<(), ProfileError> {
        let c = &self.connection;
        let bad = |m: String| Err(ProfileError::Invalid(m));
        let host = c.host.trim();
        if host.is_empty() {
            return bad("recorder address is empty".into());
        }
        if host
            .chars()
            .any(|ch| ch.is_whitespace() || "/@?#".contains(ch))
        {
            return bad(format!(
                "recorder address {host:?} must be a host name or IP address only"
            ));
        }
        for (name, port) in [
            ("HTTP", c.http_port),
            ("client", c.client_port),
            ("RTSP", c.rtsp_port),
        ] {
            if port == 0 {
                return bad(format!("{name} port must be 1-65535"));
            }
        }
        let t = &c.rtsp_path_template;
        if !t.starts_with('/') || !t.contains("{channel}") || !t.contains("{stream}") {
            return bad(format!(
                "RTSP path template {t:?} must start with / and contain {{channel}} and {{stream}}"
            ));
        }
        if t.chars().any(|ch| ch.is_whitespace() || ch == '@') {
            return bad(format!(
                "RTSP path template {t:?} contains invalid characters"
            ));
        }
        RecorderClock::from_name(&c.timezone).map_err(ProfileError::Invalid)?;
        if self.username.trim().is_empty() {
            return bad("username is empty".into());
        }
        Ok(())
    }

    /// Restore the invariant of one entry per channel 1..=8, in order,
    /// keeping known settings (hand-edited or older files may lack some).
    pub fn normalize(&mut self) {
        let mut out: Vec<ChannelSetting> = ChannelId::all()
            .map(|id| ChannelSetting {
                id,
                selected: false,
                name: None,
            })
            .collect();
        for s in self.channels.drain(..) {
            let slot = &mut out[usize::from(s.id.get() - 1)];
            slot.selected = s.selected;
            slot.name = clean_name(s.name.as_deref());
        }
        debug_assert_eq!(out.len(), usize::from(MAX_CHANNELS));
        self.channels = out;
        self.connection.host = self.connection.host.trim().to_string();
        self.username = self.username.trim().to_string();
    }

    pub fn selected_channels(&self) -> Vec<ChannelId> {
        self.channels
            .iter()
            .filter(|s| s.selected)
            .map(|s| s.id)
            .collect()
    }

    pub fn set_selected(&mut self, id: ChannelId, selected: bool) {
        self.setting_mut(id).selected = selected;
    }

    /// Rename a channel; an empty name restores the device label.
    pub fn rename(&mut self, id: ChannelId, name: &str) {
        self.setting_mut(id).name = clean_name(Some(name));
    }

    /// The user's name, else the device-reported label, else `CHn`.
    pub fn display_name(&self, id: ChannelId, device: Option<&Channel>) -> String {
        self.channels
            .iter()
            .find(|s| s.id == id)
            .and_then(|s| s.name.clone())
            .or_else(|| {
                device
                    .filter(|d| d.id == id)
                    .and_then(|d| clean_name(Some(&d.name)))
            })
            .unwrap_or_else(|| id.to_string())
    }

    fn setting_mut(&mut self, id: ChannelId) -> &mut ChannelSetting {
        if self.channels.len() != usize::from(MAX_CHANNELS) {
            self.normalize();
        }
        &mut self.channels[usize::from(id.get() - 1)]
    }
}

/// Trim, drop control characters and cap the length; empty becomes `None`.
fn clean_name(name: Option<&str>) -> Option<String> {
    let n: String = name?
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_CHANNEL_NAME)
        .collect();
    let n = n.trim();
    (!n.is_empty()).then(|| n.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ch(n: u8) -> ChannelId {
        ChannelId::new(n).expect("channel")
    }

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let p = std::env::temp_dir().join(format!(
                "recorder-core-{tag}-{}-{:?}",
                std::process::id(),
                std::thread::current().id()
            ));
            let _ = fs::remove_dir_all(&p);
            Self(p)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn new_profile_selects_four_channels() {
        let p = Profile::default();
        assert_eq!(p.selected_channels(), [ch(1), ch(2), ch(3), ch(4)]);
        assert!(!p.save_password);
        p.validate().expect("default is valid");
        if let Some(path) = Profile::default_path() {
            assert!(path.ends_with("profile.json"), "{path:?}");
            assert!(
                path.to_string_lossy().contains("swann-dvr-viewer"),
                "{path:?}"
            );
        }
    }

    #[test]
    fn restart_restores_settings() {
        let dir = TempDir::new("restore");
        let path = dir.0.join("nested").join("profile.json");
        assert_eq!(Profile::load(&path).expect("missing"), Profile::default());

        let mut p = Profile::default();
        p.connection.host = "10.0.0.7".into();
        p.connection.rtsp_port = 8554;
        p.connection.timezone = "Europe/Paris".into();
        p.username = "viewer".into();
        p.save_password = true;
        p.set_selected(ch(2), false);
        p.set_selected(ch(7), true);
        p.rename(ch(1), "  Front door ");
        p.save(&path).expect("save");

        let back = Profile::load(&path).expect("load");
        assert_eq!(back.connection.host, "10.0.0.7");
        assert_eq!(back.selected_channels(), [ch(1), ch(3), ch(4), ch(7)]);
        assert_eq!(back.display_name(ch(1), None), "Front door");
        assert_eq!(back, {
            let mut q = p.clone();
            q.normalize();
            q
        });
        assert!(!path.with_extension("json.tmp").exists());
    }

    #[test]
    fn the_file_holds_no_password() {
        let dir = TempDir::new("nosecret");
        let path = dir.0.join("profile.json");
        let p = Profile {
            save_password: true,
            ..Profile::default()
        };
        p.save(&path).expect("save");
        let text = fs::read_to_string(&path).expect("read");
        assert!(!text.contains("\"password\""), "{text}");
        // A password someone added by hand is ignored, not loaded or kept.
        let edited = text.replacen('{', "{\"password\": \"hunter2\",", 1);
        fs::write(&path, edited).expect("write");
        Profile::load(&path)
            .expect("load")
            .save(&path)
            .expect("save");
        assert!(!fs::read_to_string(&path).expect("read").contains("hunter2"));
    }

    #[test]
    fn partial_and_disordered_channel_lists_are_normalized() {
        let dir = TempDir::new("normalize");
        let path = dir.0.join("profile.json");
        fs::create_dir_all(&dir.0).expect("mkdir");
        fs::write(
            &path,
            r#"{"connection":{"host":"dvr","http_port":85,"client_port":9000,"rtsp_port":554,
                "rtsp_path_template":"/{channel}/{stream}","timezone":"Europe/London"},
               "channels":[{"id":8,"selected":true,"name":"Garage"},{"id":3,"selected":true,"name":"  "}]}"#,
        )
        .expect("write");
        let p = Profile::load(&path).expect("load");
        assert_eq!(p.channels.len(), 8);
        assert_eq!(p.selected_channels(), [ch(3), ch(8)]);
        assert_eq!(p.display_name(ch(8), None), "Garage");
        assert_eq!(p.channels[2].name, None, "blank name dropped");
        assert_eq!(p.username, "admin", "missing fields take defaults");
    }

    #[test]
    fn corrupt_or_newer_files_are_reported() {
        let dir = TempDir::new("corrupt");
        fs::create_dir_all(&dir.0).expect("mkdir");
        let path = dir.0.join("profile.json");
        fs::write(&path, "{not json").expect("write");
        assert!(matches!(
            Profile::load(&path),
            Err(ProfileError::Corrupt { .. })
        ));
        fs::write(&path, r#"{"version": 99}"#).expect("write");
        assert!(matches!(
            Profile::load(&path),
            Err(ProfileError::TooNew { version: 99, .. })
        ));
        fs::write(
            &path,
            r#"{"channels":[{"id":9,"selected":true,"name":null}]}"#,
        )
        .expect("write");
        assert!(matches!(
            Profile::load(&path),
            Err(ProfileError::Corrupt { .. })
        ));
    }

    #[test]
    fn invalid_edits_are_refused_before_saving() {
        let dir = TempDir::new("invalid");
        let path = dir.0.join("profile.json");
        type Edit = fn(&mut Profile);
        let cases: [(&str, Edit); 7] = [
            ("empty host", |p| p.connection.host = " ".into()),
            ("url as host", |p| {
                p.connection.host = "admin@10.0.0.1/ch01".into()
            }),
            ("zero port", |p| p.connection.client_port = 0),
            ("template without channel", |p| {
                p.connection.rtsp_path_template = "/live/{stream}".into()
            }),
            ("relative template", |p| {
                p.connection.rtsp_path_template = "{channel}/{stream}".into()
            }),
            ("unknown zone", |p| {
                p.connection.timezone = "Mars/Olympus".into()
            }),
            ("empty username", |p| p.username = "".into()),
        ];
        for (what, edit) in cases {
            let mut p = Profile::default();
            edit(&mut p);
            assert!(
                matches!(p.save(&path), Err(ProfileError::Invalid(_))),
                "{what}"
            );
            assert!(!path.exists(), "{what}: nothing written");
        }
    }

    #[test]
    fn display_name_prefers_user_then_device_then_number() {
        let mut p = Profile::default();
        let device = Channel {
            id: ch(2),
            name: "Drive".into(),
            available: Some(true),
        };
        assert_eq!(p.display_name(ch(2), None), "CH2");
        assert_eq!(p.display_name(ch(2), Some(&device)), "Drive");
        assert_eq!(
            p.display_name(ch(3), Some(&device)),
            "CH3",
            "other channel's label"
        );
        p.rename(ch(2), "Driveway");
        assert_eq!(p.display_name(ch(2), Some(&device)), "Driveway");
        p.rename(ch(2), "");
        assert_eq!(p.display_name(ch(2), Some(&device)), "Drive");
        p.rename(ch(2), &"x".repeat(200));
        assert_eq!(p.display_name(ch(2), None).len(), MAX_CHANNEL_NAME);
    }
}
