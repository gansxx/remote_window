use crate::auth::{generate_access_password, generate_random_hex_token};
use crate::protocol::DEFAULT_PORT;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct DeviceEntry {
    pub id: String,
    pub name: String,
    pub addr: String,
    pub transport_mode: String,
    pub saved_password: Option<String>,
    pub trust_token: Option<String>,
    pub note: String,
    pub last_connected: Option<String>,
    pub last_resolution: Option<String>,
}

impl Default for DeviceEntry {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            addr: String::new(),
            transport_mode: "局域网直连".to_string(),
            saved_password: None,
            trust_token: None,
            note: String::new(),
            last_connected: None,
            last_resolution: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TrustedClient {
    pub client_id: String,
    pub client_name: String,
    pub token_hex: String,
    pub granted_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct AppSettings {
    pub auto_start_host: bool,
    pub host_port: u16,
    pub remember_host_password: bool,
    pub host_password: String,
    pub audio_enabled: bool,
    pub session_logging_enabled: bool,
    pub minimize_to_tray_on_close: bool,
    pub preferred_transport: String,
    pub clipboard_sync_enabled: bool,
    pub client_id: String,
    pub devices: Vec<DeviceEntry>,
    pub trusted_clients: Vec<TrustedClient>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            auto_start_host: false,
            host_port: DEFAULT_PORT,
            remember_host_password: true,
            host_password: generate_access_password(6),
            audio_enabled: true,
            session_logging_enabled: true,
            minimize_to_tray_on_close: true,
            preferred_transport: "udp".to_string(),
            clipboard_sync_enabled: true,
            client_id: generate_random_hex_token(16),
            devices: Vec::new(),
            trusted_clients: Vec::new(),
        }
    }
}

pub fn settings_file_path() -> PathBuf {
    if let Ok(appdata) = std::env::var("APPDATA") {
        let trimmed = appdata.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed)
                .join("remote_window")
                .join("settings.json");
        }
    }
    PathBuf::from("remote_window_settings.json")
}

impl AppSettings {
    pub fn load() -> Self {
        let path = settings_file_path();
        Self::load_from(&path)
    }

    pub fn load_from(path: &Path) -> Self {
        match fs::read_to_string(path) {
            Ok(raw) => match serde_json::from_str::<AppSettings>(&raw) {
                Ok(mut parsed) => {
                    if parsed.host_port == 0 {
                        parsed.host_port = DEFAULT_PORT;
                    }
                    if parsed.host_password.trim().is_empty() || !parsed.remember_host_password {
                        parsed.host_password = generate_access_password(6);
                    }
                    if parsed.client_id.trim().is_empty() {
                        parsed.client_id = generate_random_hex_token(16);
                    }
                    parsed
                }
                Err(err) => {
                    log::warn!("Failed to parse settings file {}: {err}", path.display());
                    Self::default()
                }
            },
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self) -> anyhow::Result<()> {
        let path = settings_file_path();
        self.save_to(&path)
    }

    pub fn save_to(&self, path: &Path) -> anyhow::Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let mut to_store = self.clone();
        if !to_store.remember_host_password {
            to_store.host_password.clear();
        }
        let json = serde_json::to_string_pretty(&to_store)?;
        fs::write(path, json)?;
        Ok(())
    }

    pub fn upsert_recent_device(
        &mut self,
        name: &str,
        addr: &str,
        resolution: Option<String>,
        password: Option<String>,
        trust_token: Option<String>,
    ) {
        let norm_addr = addr.trim().to_string();
        if norm_addr.is_empty() {
            return;
        }
        let clean_name = if name.trim().is_empty() {
            norm_addr.clone()
        } else {
            name.trim().to_string()
        };
        let ts = now_timestamp_string();

        if let Some(existing) = self
            .devices
            .iter_mut()
            .find(|d| d.addr.trim().eq_ignore_ascii_case(&norm_addr))
        {
            if !name.trim().is_empty() {
                existing.name = clean_name;
            }
            existing.last_connected = Some(ts);
            if resolution.is_some() {
                existing.last_resolution = resolution;
            }
            if password.is_some() {
                existing.saved_password = password;
            }
            if trust_token.is_some() {
                existing.trust_token = trust_token;
            }
        } else {
            let id = format!(
                "dev-{}",
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis()
            );
            self.devices.insert(
                0,
                DeviceEntry {
                    id,
                    name: clean_name,
                    addr: norm_addr,
                    transport_mode: "局域网直连".to_string(),
                    saved_password: password,
                    trust_token,
                    note: String::new(),
                    last_connected: Some(ts),
                    last_resolution: resolution,
                },
            );
        }
    }

    pub fn upsert_trusted_client(&mut self, client_id: &str, client_name: &str, token_hex: &str) {
        let cid = client_id.trim();
        if cid.is_empty() || token_hex.is_empty() {
            return;
        }
        let cname = if client_name.trim().is_empty() {
            cid.to_string()
        } else {
            client_name.trim().to_string()
        };
        let ts = now_timestamp_string();
        if let Some(existing) = self.trusted_clients.iter_mut().find(|c| c.client_id == cid) {
            existing.client_name = cname;
            existing.token_hex = token_hex.to_string();
            existing.granted_at = ts;
        } else {
            self.trusted_clients.push(TrustedClient {
                client_id: cid.to_string(),
                client_name: cname,
                token_hex: token_hex.to_string(),
                granted_at: ts,
            });
        }
    }

    pub fn find_trusted_token(&self, client_id: &str) -> Option<&str> {
        self.trusted_clients
            .iter()
            .find(|c| c.client_id == client_id)
            .map(|c| c.token_hex.as_str())
    }

    pub fn revoke_trusted_client(&mut self, client_id: &str) {
        self.trusted_clients.retain(|c| c.client_id != client_id);
    }
}

fn now_timestamp_string() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    format!("unix:{secs}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_roundtrip_and_upsert_device_and_trust() {
        let tmp = std::env::temp_dir().join(format!(
            "remote_window_settings_test_{}.json",
            std::process::id()
        ));
        let _ = fs::remove_file(&tmp);

        let mut cfg = AppSettings {
            auto_start_host: true,
            host_port: 34567,
            remember_host_password: true,
            host_password: "AbCd12".to_string(),
            audio_enabled: true,
            session_logging_enabled: false,
            minimize_to_tray_on_close: true,
            preferred_transport: "tcp".to_string(),
            clipboard_sync_enabled: true,
            client_id: "client-abc".to_string(),
            devices: Vec::new(),
            trusted_clients: Vec::new(),
        };
        cfg.upsert_recent_device(
            "DESKTOP-TEST",
            "192.168.31.2:33990",
            Some("1920x1080".into()),
            Some("pw1".into()),
            Some("tok-123".into()),
        );
        cfg.upsert_recent_device(
            "DESKTOP-TEST-2",
            "192.168.31.2:33990",
            Some("2560x1440".into()),
            None,
            None,
        );
        assert_eq!(cfg.devices.len(), 1);
        assert_eq!(cfg.devices[0].name, "DESKTOP-TEST-2");
        assert_eq!(cfg.devices[0].last_resolution.as_deref(), Some("2560x1440"));
        assert_eq!(cfg.devices[0].saved_password.as_deref(), Some("pw1"));
        assert_eq!(cfg.devices[0].trust_token.as_deref(), Some("tok-123"));

        cfg.upsert_trusted_client("cid-1", "Pixel-Phone", "secret-hex");
        assert_eq!(cfg.find_trusted_token("cid-1"), Some("secret-hex"));
        cfg.revoke_trusted_client("cid-1");
        assert_eq!(cfg.find_trusted_token("cid-1"), None);

        cfg.save_to(&tmp).unwrap();
        let loaded = AppSettings::load_from(&tmp);
        assert!(loaded.auto_start_host);
        assert_eq!(loaded.host_port, 34567);
        assert_eq!(loaded.host_password, "AbCd12");
        assert!(!loaded.session_logging_enabled);
        assert_eq!(loaded.devices.len(), 1);
        let _ = fs::remove_file(&tmp);
    }
}
