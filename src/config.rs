//! Small settings file. The Spotify login itself (refresh token) lives in the
//! OS keychain, never in this file.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const DEFAULT_LINK: &str = "https://open.spotify.com/playlist/114jpRMa8PE0zGp2FvXDQ8";

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Config {
    /// Your Spotify app's Client ID (public, not a secret).
    pub client_id: String,
    pub theme: usize,
    pub link: String,
    pub compact: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            client_id: option_env!("NEBULA_CLIENT_ID").unwrap_or("").to_string(),
            theme: 0,
            link: DEFAULT_LINK.to_string(),
            compact: false,
        }
    }
}

fn path() -> Option<PathBuf> {
    directories::ProjectDirs::from("dev", "mist", "Nebula")
        .map(|d| d.config_dir().join("config.json"))
}

impl Config {
    pub fn load() -> Self {
        path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        if let Some(p) = path() {
            if let Some(dir) = p.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            if let Ok(s) = serde_json::to_string_pretty(self) {
                let _ = std::fs::write(p, s);
            }
        }
    }
}
