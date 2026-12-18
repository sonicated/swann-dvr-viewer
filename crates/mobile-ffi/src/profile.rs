//! The editable settings as plain records for Kotlin. The profile version
//! is kept as stored.

use recorder_core::{ChannelId, Profile};

use crate::CoreError;

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ChannelData {
    /// 1 to 8.
    pub id: u8,
    pub selected: bool,
    /// The user's name for the camera, if any.
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ProfileData {
    pub host: String,
    pub http_port: u16,
    pub client_port: u16,
    pub rtsp_port: u16,
    pub rtsp_path_template: String,
    /// IANA zone of the recorder, e.g. `Europe/London`.
    pub timezone: String,
    pub username: String,
    pub save_password: bool,
    pub channels: Vec<ChannelData>,
}

impl From<&Profile> for ProfileData {
    fn from(p: &Profile) -> Self {
        let c = &p.connection;
        Self {
            host: c.host.clone(),
            http_port: c.http_port,
            client_port: c.client_port,
            rtsp_port: c.rtsp_port,
            rtsp_path_template: c.rtsp_path_template.clone(),
            timezone: c.timezone.clone(),
            username: p.username.clone(),
            save_password: p.save_password,
            channels: p
                .channels
                .iter()
                .map(|s| ChannelData {
                    id: s.id.get(),
                    selected: s.selected,
                    name: s.name.clone(),
                })
                .collect(),
        }
    }
}

impl ProfileData {
    /// `base` with these settings applied, validated.
    pub(crate) fn apply(self, base: &Profile) -> Result<Profile, CoreError> {
        let mut p = base.clone();
        let c = &mut p.connection;
        c.host = self.host;
        c.http_port = self.http_port;
        c.client_port = self.client_port;
        c.rtsp_port = self.rtsp_port;
        c.rtsp_path_template = self.rtsp_path_template;
        c.timezone = self.timezone;
        p.username = self.username;
        p.save_password = self.save_password;
        for ch in self.channels {
            let id = ChannelId::new(ch.id).ok_or_else(|| CoreError::Profile {
                message: format!("there is no channel {}", ch.id),
            })?;
            p.set_selected(id, ch.selected);
            p.rename(id, ch.name.as_deref().unwrap_or(""));
        }
        p.normalize();
        p.validate().map_err(|e| CoreError::Profile {
            message: e.to_string(),
        })?;
        Ok(p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rtsp_path_template_round_trips_and_is_validated() {
        let profile = Profile::default();
        let mut data = ProfileData::from(&profile);
        data.rtsp_path_template = "/live/{channel}/{stream}".into();
        let saved = data.clone().apply(&profile).expect("valid path");
        assert_eq!(
            ProfileData::from(&saved).rtsp_path_template,
            data.rtsp_path_template
        );
        data.rtsp_path_template = "/live/{channel}".into();
        assert!(data.apply(&profile).is_err());
    }
}
