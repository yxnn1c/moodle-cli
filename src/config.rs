//! Config, session cookie, and optional credential persistence (~/.config/moodle-cli).
//! Format is 100% compatible with the v0.1 Python layout so existing sessions work immediately.

use crate::models::{MoodleError, Result};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AppConfig {
    #[serde(default)]
    pub base_url: String,
    pub username: Option<String>,
    #[serde(default)]
    pub save_password: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredSession {
    pub base_url: String,
    pub username: Option<String>,
    pub sesskey: Option<String>,
    pub user_id: Option<u64>,
    pub fullname: Option<String>,
    pub site_name: Option<String>,
    #[serde(default)]
    pub cookies: BTreeMap<String, String>,
    #[serde(default = "now_utc_iso")]
    pub updated_at: String,
}

fn now_utc_iso() -> String {
    Utc::now().to_rfc3339()
}

#[derive(Debug, Serialize, Deserialize)]
struct StoredCredentials {
    password: String,
}

pub fn normalize_base_url(url: &str) -> String {
    let trimmed = url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.to_string()
    } else {
        format!("https://{trimmed}")
    }
}

pub fn get_config_dir() -> PathBuf {
    let dir = if let Ok(custom) = std::env::var("MOODLE_CLI_CONFIG_DIR") {
        if !custom.trim().is_empty() {
            PathBuf::from(custom)
        } else {
            default_config_dir()
        }
    } else {
        default_config_dir()
    };
    let _ = fs::create_dir_all(&dir);
    set_dir_private(&dir);
    dir
}

fn default_config_dir() -> PathBuf {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.trim().is_empty() {
            return PathBuf::from(xdg).join("moodle-cli");
        }
    }
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".config")
        .join("moodle-cli")
}

#[cfg(unix)]
fn set_dir_private(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
}

#[cfg(not(unix))]
fn set_dir_private(_path: &Path) {}

#[cfg(unix)]
fn write_private_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
        set_dir_private(parent);
    }
    let tmp = path.with_extension("json.tmp");
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    let mut json = serde_json::to_string_pretty(value)?;
    json.push('\n');
    file.write_all(json.as_bytes())?;
    file.sync_all()?;
    drop(file);
    fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(not(unix))]
fn write_private_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut json = serde_json::to_string_pretty(value)?;
    json.push('\n');
    fs::write(path, json)?;
    Ok(())
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Option<T> {
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

pub fn load_config() -> AppConfig {
    let path = get_config_dir().join("config.json");
    let mut cfg: AppConfig = read_json(&path).unwrap_or_default();
    if let Ok(env_url) = std::env::var("MOODLE_URL") {
        if !env_url.trim().is_empty() {
            cfg.base_url = normalize_base_url(&env_url);
        } else {
            cfg.base_url = normalize_base_url(&cfg.base_url);
        }
    } else {
        cfg.base_url = normalize_base_url(&cfg.base_url);
    }
    if let Ok(env_user) = std::env::var("MOODLE_USERNAME") {
        if !env_user.trim().is_empty() {
            cfg.username = Some(env_user.trim().to_string());
        }
    }
    cfg
}

pub fn save_config(cfg: &AppConfig) -> Result<PathBuf> {
    let mut clean = cfg.clone();
    clean.base_url = normalize_base_url(&clean.base_url);
    let path = get_config_dir().join("config.json");
    write_private_json(&path, &clean)?;
    Ok(path)
}

pub fn load_session() -> Option<StoredSession> {
    let path = get_config_dir().join("session.json");
    read_json(&path)
}

pub fn save_session(session: &StoredSession) -> Result<PathBuf> {
    let mut updated = session.clone();
    updated.updated_at = now_utc_iso();
    let path = get_config_dir().join("session.json");
    write_private_json(&path, &updated)?;
    Ok(path)
}

pub fn clear_session() -> Result<()> {
    let dir = get_config_dir();
    for file in ["session.json", "credentials.json"] {
        let p = dir.join(file);
        if p.exists() {
            fs::remove_file(p).map_err(MoodleError::Io)?;
        }
    }
    Ok(())
}

pub fn load_password() -> Option<String> {
    if let Ok(env_pw) = std::env::var("MOODLE_PASSWORD") {
        if !env_pw.is_empty() {
            return Some(env_pw);
        }
    }
    let path = get_config_dir().join("credentials.json");
    let creds: StoredCredentials = read_json(&path)?;
    Some(creds.password)
}

pub fn save_password(password: &str) -> Result<PathBuf> {
    let path = get_config_dir().join("credentials.json");
    write_private_json(
        &path,
        &StoredCredentials {
            password: password.to_string(),
        },
    )?;
    Ok(path)
}

/// Resolve the user's standard Downloads directory (respecting `MOODLE_DOWNLOAD_DIR`,
/// XDG `XDG_DOWNLOAD_DIR`, macOS/Windows Downloads, and falling back to `~/Downloads`).
pub fn default_download_dir() -> PathBuf {
    if let Ok(custom) = std::env::var("MOODLE_DOWNLOAD_DIR") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            if let Some(rest) = trimmed.strip_prefix("~/").or_else(|| trimmed.strip_prefix("~\\")) {
                if let Some(home) = dirs::home_dir() {
                    return home.join(rest);
                }
            }
            return PathBuf::from(trimmed);
        }
    }
    if let Some(dir) = dirs::download_dir() {
        return dir;
    }
    dirs::home_dir()
        .map(|home| home.join("Downloads"))
        .unwrap_or_else(|| PathBuf::from("Downloads"))
}
