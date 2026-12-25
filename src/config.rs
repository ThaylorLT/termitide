use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

// Device-flow credentials of a TIDAL Limited Input Device client with FLAC & Hi-Res FLAC
// streaming entitlements (override via TIDAL_CLIENT_ID / TIDAL_CLIENT_SECRET or config.json).
const DEFAULT_CLIENT_ID: &str = "4N3n6Q1x95LL5K7p";
const DEFAULT_CLIENT_SECRET: &str = "oKOXfJW371cX6xaZ0PyhgGNBdNLlBZd4AKKYougMjik=";

// Built-in Last.fm application credentials for termitide scrobbling;
// override via LASTFM_API_KEY / LASTFM_API_SECRET env vars, config.json, or CLI flags.
const DEFAULT_LASTFM_API_KEY: &str = "eb1140b82474e8c3681bbd26a1b8d686";
const DEFAULT_LASTFM_API_SECRET: &str = "e19b9cde9cc0592d99c89905b4efa195";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub quality: Option<String>,
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
    pub lastfm_api_key: Option<String>,
    pub lastfm_api_secret: Option<String>,
}

/// Config directory (`~/.config/termitide` on Linux, `%APPDATA%\termitide` on Windows).
pub fn config_dir() -> Result<PathBuf> {
    let dir = dirs::config_dir()
        .context("could not determine the OS config directory")?
        .join("termitide");
    Ok(dir)
}

pub fn tokens_path() -> Result<PathBuf> {
    Ok(config_dir()?.join("tokens.json"))
}

pub fn config_path() -> Result<PathBuf> {
    Ok(config_dir()?.join("config.json"))
}

pub fn keybindings_path() -> Result<PathBuf> {
    Ok(config_dir()?.join("keybindings.json"))
}

pub fn lastfm_session_path() -> Result<PathBuf> {
    Ok(config_dir()?.join("lastfm.json"))
}

pub fn lastfm_pending_path() -> Result<PathBuf> {
    Ok(config_dir()?.join("lastfm_pending.json"))
}

/// Runtime state directory (`$XDG_RUNTIME_DIR/termitide` on Linux, `%LOCALAPPDATA%\termitide\run` on Windows).
pub fn runtime_dir() -> Result<PathBuf> {
    let dir = dirs::runtime_dir()
        .map(|d| d.join("termitide"))
        .or_else(|| {
            dirs::data_local_dir()
                .or_else(dirs::cache_dir)
                .map(|d| d.join("termitide").join("run"))
        })
        .context("could not determine a local runtime directory")?;
    Ok(dir)
}

pub fn queue_path() -> Result<PathBuf> {
    Ok(runtime_dir()?.join("queue.json"))
}

pub fn daemon_state_path() -> Result<PathBuf> {
    Ok(runtime_dir()?.join("daemon.json"))
}

impl Config {
    pub fn load() -> Result<Self> {
        let path = config_path()?;
        match std::fs::read_to_string(&path) {
            Ok(raw) => serde_json::from_str(&raw)
                .with_context(|| format!("invalid config file at {}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }

    pub fn client_id(&self) -> String {
        std::env::var("TIDAL_CLIENT_ID")
            .ok()
            .or_else(|| self.client_id.clone())
            .unwrap_or_else(|| DEFAULT_CLIENT_ID.to_string())
    }

    pub fn client_secret(&self) -> String {
        std::env::var("TIDAL_CLIENT_SECRET")
            .ok()
            .or_else(|| self.client_secret.clone())
            .unwrap_or_else(|| DEFAULT_CLIENT_SECRET.to_string())
    }

    pub fn lastfm_api_key(&self) -> String {
        std::env::var("LASTFM_API_KEY")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .or_else(|| self.lastfm_api_key.clone().filter(|v| !v.trim().is_empty()))
            .unwrap_or_else(|| DEFAULT_LASTFM_API_KEY.to_string())
    }

    pub fn lastfm_api_secret(&self) -> String {
        std::env::var("LASTFM_API_SECRET")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .or_else(|| {
                self.lastfm_api_secret
                    .clone()
                    .filter(|v| !v.trim().is_empty())
            })
            .unwrap_or_else(|| DEFAULT_LASTFM_API_SECRET.to_string())
    }

    pub fn quality(&self, cli_override: Option<crate::cli::Quality>) -> tidalrs::AudioQuality {
        if let Some(q) = cli_override {
            return q.into();
        }
        parse_quality(self.quality.as_deref().unwrap_or("max"))
    }

    pub fn quality_label(&self, cli_override: Option<crate::cli::Quality>) -> &'static str {
        match self.quality(cli_override) {
            tidalrs::AudioQuality::Low => "LOW",
            tidalrs::AudioQuality::High => "HIGH",
            tidalrs::AudioQuality::Lossless => "LOSSLESS",
            tidalrs::AudioQuality::HiResLossless => "MAX (HI-RES)",
        }
    }
}

pub fn quality_to_str(q: tidalrs::AudioQuality) -> &'static str {
    match q {
        tidalrs::AudioQuality::Low => "low",
        tidalrs::AudioQuality::High => "high",
        tidalrs::AudioQuality::Lossless => "lossless",
        tidalrs::AudioQuality::HiResLossless => "max",
    }
}

pub fn parse_quality(raw: &str) -> tidalrs::AudioQuality {
    match raw.to_ascii_lowercase().as_str() {
        "low" => tidalrs::AudioQuality::Low,
        "high" => tidalrs::AudioQuality::High,
        "max" | "hires" | "hi_res_lossless" | "hires_lossless" => {
            tidalrs::AudioQuality::HiResLossless
        }
        _ => tidalrs::AudioQuality::Lossless,
    }
}
