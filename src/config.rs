use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use rand::RngCore;
use serde::{Deserialize, Serialize};

pub const DEFAULT_PORT: u16 = 9224;
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthConfig {
    pub token: String,
    pub port: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubPidInfo {
    pub pid: u32,
    pub port: u16,
    pub version: String,
}

pub fn default_state_dir() -> Result<PathBuf> {
    if let Ok(custom) = std::env::var("AGY_CHROME_BRIDGE_STATE_DIR") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return Ok(PathBuf::from(trimmed));
        }
    }
    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
        if !local_app_data.trim().is_empty() {
            return Ok(PathBuf::from(local_app_data).join("antigravity-chrome-bridge"));
        }
    }
    if let Ok(home) = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")) {
        if !home.trim().is_empty() {
            return Ok(PathBuf::from(home).join(".antigravity-chrome-bridge"));
        }
    }
    Ok(std::env::temp_dir().join("antigravity-chrome-bridge"))
}

pub fn resolve_port_override() -> Option<u16> {
    std::env::var("AGY_CHROME_BRIDGE_PORT")
        .ok()
        .and_then(|v| v.trim().parse::<u16>().ok())
        .filter(|&p| p > 0)
}

fn generate_hex_token() -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    let mut out = String::with_capacity(64);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{:02x}", b);
    }
    out
}

fn atomic_write_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create state dir {}", parent.display()))?;
    }
    let tmp = path.with_extension(format!("tmp.{}", uuid::Uuid::new_v4()));
    let content = serde_json::to_string_pretty(value)?;
    fs::write(&tmp, content).with_context(|| format!("failed to write {}", tmp.display()))?;
    // On Windows, fs::rename fails if target exists; remove target first when replacing.
    if path.exists() {
        let _ = fs::remove_file(path);
    }
    fs::rename(&tmp, path)
        .with_context(|| format!("failed to move {} to {}", tmp.display(), path.display()))?;
    Ok(())
}

pub fn load_or_create_auth(state_dir: &Path, port_override: Option<u16>) -> Result<AuthConfig> {
    fs::create_dir_all(state_dir)
        .with_context(|| format!("failed to create state dir {}", state_dir.display()))?;
    let auth_path = state_dir.join("auth.json");
    let mut cfg = if auth_path.exists() {
        let raw = fs::read_to_string(&auth_path)
            .with_context(|| format!("failed to read {}", auth_path.display()))?;
        serde_json::from_str::<AuthConfig>(&raw)
            .with_context(|| format!("failed to parse {}", auth_path.display()))?
    } else {
        let fresh = AuthConfig {
            token: generate_hex_token(),
            port: DEFAULT_PORT,
        };
        atomic_write_json(&auth_path, &fresh)?;
        fresh
    };
    if let Some(p) = port_override {
        cfg.port = p;
    }
    Ok(cfg)
}

pub fn write_hub_pid(state_dir: &Path, pid: u32, port: u16, version: &str) -> Result<()> {
    let info = HubPidInfo {
        pid,
        port,
        version: version.to_string(),
    };
    atomic_write_json(&state_dir.join("hub.pid"), &info)
}

pub fn read_hub_pid(state_dir: &Path) -> Option<HubPidInfo> {
    let raw = fs::read_to_string(state_dir.join("hub.pid")).ok()?;
    serde_json::from_str(&raw).ok()
}

pub fn remove_hub_pid(state_dir: &Path) {
    let _ = fs::remove_file(state_dir.join("hub.pid"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_or_create_auth_generates_64_hex_token_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        let first = load_or_create_auth(dir.path(), None).unwrap();
        assert_eq!(first.token.len(), 64);
        assert!(first.token.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(first.port, DEFAULT_PORT);
        let second = load_or_create_auth(dir.path(), None).unwrap();
        assert_eq!(first.token, second.token);
    }

    #[test]
    fn port_override_beats_stored_port_without_overwriting_token() {
        let dir = tempfile::tempdir().unwrap();
        let first = load_or_create_auth(dir.path(), None).unwrap();
        let overridden = load_or_create_auth(dir.path(), Some(19224)).unwrap();
        assert_eq!(overridden.port, 19224);
        assert_eq!(overridden.token, first.token);
    }

    #[test]
    fn hub_pid_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        assert!(read_hub_pid(dir.path()).is_none());
        write_hub_pid(dir.path(), 4242, 9224, VERSION).unwrap();
        let info = read_hub_pid(dir.path()).unwrap();
        assert_eq!(info.pid, 4242);
        assert_eq!(info.port, 9224);
        assert_eq!(info.version, VERSION);
    }
}
