use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use ipnet::IpNet;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::auth::{AuthError, parse_nt_hash_hex};

pub const DEFAULT_CONFIG_PATH: &str = "/data/adb/rdpsd/rdpsd.toml";
pub const DEFAULT_CERT_PATH: &str = "/data/adb/rdpsd/tls/cert.pem";
pub const DEFAULT_KEY_PATH: &str = "/data/adb/rdpsd/tls/key.pem";
pub const DEFAULT_PID_FILENAME: &str = "rdpsd.pid";
pub const DEFAULT_LOG_FILENAME: &str = "rdpsd.log";

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("failed to read config at {path}: {source}")]
    ReadIo {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("failed to write config at {path}: {source}")]
    WriteIo {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("invalid TOML configuration: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("failed to serialize TOML configuration: {0}")]
    Serialize(#[from] toml::ser::Error),
    #[error("invalid fps {0}: must be 0 (auto) or in 1..=120")]
    InvalidFps(u32),
    #[error("invalid bitrate_kbps {0}: must be 0 (auto) or in 200..=100_000")]
    InvalidBitrate(u32),
    #[error("invalid max_long_edge {0}: must be in 256..=4096")]
    InvalidMaxLongEdge(u32),
    #[error("invalid keyframe_interval_s {0}: must be in 1..=60")]
    InvalidKeyframeInterval(u32),
    #[error("invalid nt_hash: {0}")]
    InvalidNtHash(#[from] AuthError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum InputBackendPolicy {
    #[default]
    Auto,
    InputManager,
    Uinput,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum HelperUidPolicy {
    #[default]
    Auto,
    Shell,
    Root,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SingleClientPolicy {
    #[default]
    Preempt,
    Reject,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CanvasMode {
    /// Adopt client-requested desktop canvas size (e.g. 2560x1440 fullscreen) and center
    /// the 1:1 aspect-ratio Android screen inside black pillarbox/letterbox margins.
    Client,
    /// Size the RDP desktop window itself to match the Android screen's 16px-aligned
    /// aspect ratio (zero black bars; dynamically resizes desktop on rotation).
    #[default]
    Device,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RdpsConfig {
    pub autostart: bool,
    pub bind_addr: String,
    pub port: u16,
    pub allowed_cidrs: Vec<IpNet>,
    pub username: String,
    pub nt_hash: String,
    pub strict_domain: Option<String>,
    pub tls_cert: PathBuf,
    pub tls_key: PathBuf,
    pub canvas_mode: CanvasMode,
    pub fps: u32,
    pub bitrate_kbps: u32,
    pub max_long_edge: u32,
    pub keyframe_interval_s: u32,
    pub allow_software_encoder: bool,
    pub input_backend: InputBackendPolicy,
    pub helper_uid: HelperUidPolicy,
    pub turn_screen_off: bool,
    pub audio_enabled: bool,
    pub default_orientation: Option<String>,
    pub android_cursor: bool,
    pub client_cursor: bool,
    pub mouse_back_button: bool,
    pub shortcut_back: String,
    pub shortcut_home: String,
    pub shortcut_recents: String,
    pub rotation_shortcut: String,
    pub restore_rotation: bool,
    pub single_client_policy: SingleClientPolicy,
    pub log_level: String,
}

impl Default for RdpsConfig {
    fn default() -> Self {
        Self {
            autostart: true,
            bind_addr: "0.0.0.0".to_string(),
            port: 3389,
            allowed_cidrs: Vec::new(),
            username: "android".to_string(),
            nt_hash: String::new(),
            strict_domain: None,
            tls_cert: PathBuf::from(DEFAULT_CERT_PATH),
            tls_key: PathBuf::from(DEFAULT_KEY_PATH),
            canvas_mode: CanvasMode::Device,
            fps: 0,
            bitrate_kbps: 0,
            max_long_edge: 1920,
            keyframe_interval_s: 1,
            allow_software_encoder: false,
            input_backend: InputBackendPolicy::Auto,
            helper_uid: HelperUidPolicy::Auto,
            turn_screen_off: false,
            audio_enabled: true,
            default_orientation: None,
            android_cursor: true,
            client_cursor: true,
            mouse_back_button: true,
            shortcut_back: "Esc|Alt+Left|F1".to_string(),
            shortcut_home: "Win|Ctrl+Alt+H|Alt+Home|F2".to_string(),
            shortcut_recents: "Menu|Ctrl+Alt+Tab|Alt+Up|F3".to_string(),
            rotation_shortcut: "Ctrl+Alt+Shift+R|F4".to_string(),
            restore_rotation: true,
            single_client_policy: SingleClientPolicy::Preempt,
            log_level: "info".to_string(),
        }
    }
}

impl RdpsConfig {
    pub fn load_or_default(path: &Path) -> Result<Self, ConfigError> {
        if !path.exists() {
            let mut cfg = Self::default();
            let tls_dir = Self::runtime_dir(path).join("tls");
            cfg.tls_cert = tls_dir.join("cert.pem");
            cfg.tls_key = tls_dir.join("key.pem");
            cfg.validate()?;
            return Ok(cfg);
        }
        let raw = fs::read_to_string(path).map_err(|source| ConfigError::ReadIo {
            path: path.to_path_buf(),
            source,
        })?;
        let cfg: Self = toml::from_str(&raw)?;
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.fps != 0 && !(1..=120).contains(&self.fps) {
            return Err(ConfigError::InvalidFps(self.fps));
        }
        if self.bitrate_kbps != 0 && !(200..=100_000).contains(&self.bitrate_kbps) {
            return Err(ConfigError::InvalidBitrate(self.bitrate_kbps));
        }
        if !(256..=4096).contains(&self.max_long_edge) {
            return Err(ConfigError::InvalidMaxLongEdge(self.max_long_edge));
        }
        if !(1..=60).contains(&self.keyframe_interval_s) {
            return Err(ConfigError::InvalidKeyframeInterval(
                self.keyframe_interval_s,
            ));
        }
        if !self.nt_hash.trim().is_empty() {
            parse_nt_hash_hex(&self.nt_hash)?;
        }
        Ok(())
    }

    /// Returns the runtime directory adjacent to `config_path` (default `/data/adb/rdpsd`).
    pub fn runtime_dir(config_path: &Path) -> PathBuf {
        config_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("/data/adb/rdpsd"))
    }

    pub fn pid_file_path(config_path: &Path) -> PathBuf {
        Self::runtime_dir(config_path).join(DEFAULT_PID_FILENAME)
    }

    pub fn log_file_path(config_path: &Path) -> PathBuf {
        Self::runtime_dir(config_path).join(DEFAULT_LOG_FILENAME)
    }

    /// Returns true only when both `username` and a valid 32-hex `nt_hash` are configured.
    /// When false, `rdpsd` stays in unconfigured standby and MUST NOT bind TCP 3389.
    pub fn is_credentials_configured(&self) -> bool {
        !self.username.trim().is_empty() && parse_nt_hash_hex(&self.nt_hash).is_ok()
    }

    /// Renders a redacted TOML view safe for `--check-config` and logs (FR-5.3).
    pub fn redacted_toml(&self) -> Result<String, ConfigError> {
        let mut clone = self.clone();
        clone.nt_hash = if self.is_credentials_configured() {
            "<redacted-configured>".to_string()
        } else {
            "<unconfigured>".to_string()
        };
        Ok(toml::to_string_pretty(&clone)?)
    }

    /// Atomically writes configuration to disk with `0700` parent dir and `0600` file permissions.
    pub fn save_atomic_0600(&self, path: &Path) -> Result<(), ConfigError> {
        self.validate()?;
        let serialized = toml::to_string_pretty(self)?;

        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent).map_err(|source| ConfigError::WriteIo {
                path: parent.to_path_buf(),
                source,
            })?;
            set_dir_0700(parent);
        }

        let tmp_path = path.with_extension("toml.tmp");
        {
            let mut file = create_file_0600(&tmp_path).map_err(|source| ConfigError::WriteIo {
                path: tmp_path.clone(),
                source,
            })?;
            file.write_all(serialized.as_bytes())
                .and_then(|()| file.sync_all())
                .map_err(|source| ConfigError::WriteIo {
                    path: tmp_path.clone(),
                    source,
                })?;
        }

        fs::rename(&tmp_path, path).map_err(|source| ConfigError::WriteIo {
            path: path.to_path_buf(),
            source,
        })?;
        set_file_0600(path);
        Ok(())
    }
}

#[cfg(unix)]
fn set_dir_0700(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
}

#[cfg(not(unix))]
fn set_dir_0700(_dir: &Path) {}

#[cfg(unix)]
fn create_file_0600(path: &Path) -> std::io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
}

#[cfg(not(unix))]
fn create_file_0600(path: &Path) -> std::io::Result<fs::File> {
    fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)
}

#[cfg(unix)]
fn set_file_0600(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
}

#[cfg(not(unix))]
fn set_file_0600(_path: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::compute_nt_hash;

    #[test]
    fn default_config_is_valid_but_unconfigured() {
        let cfg = RdpsConfig::default();
        cfg.validate().unwrap();
        assert!(!cfg.is_credentials_configured());
        let redacted = cfg.redacted_toml().unwrap();
        assert!(redacted.contains("<unconfigured>"));
    }

    #[test]
    fn configured_redacts_nt_hash() {
        let mut cfg = RdpsConfig::default();
        let hash = compute_nt_hash("S3cureRandomPass!").unwrap();
        cfg.nt_hash = hash.clone();
        cfg.validate().unwrap();
        assert!(cfg.is_credentials_configured());

        let redacted = cfg.redacted_toml().unwrap();
        assert!(!redacted.contains(&hash));
        assert!(redacted.contains("<redacted-configured>"));
    }

    #[test]
    fn non_existent_custom_path_derives_relative_tls_paths() {
        let missing = Path::new("/data/local/tmp/rdpsd/nonexistent-rdpsd.toml");
        let cfg = RdpsConfig::load_or_default(missing).unwrap();
        assert_eq!(
            cfg.tls_cert,
            PathBuf::from("/data/local/tmp/rdpsd/tls/cert.pem")
        );
        assert_eq!(
            cfg.tls_key,
            PathBuf::from("/data/local/tmp/rdpsd/tls/key.pem")
        );
    }
}
