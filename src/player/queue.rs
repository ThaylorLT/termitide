use crate::config;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// Human-readable metadata for each mpv playlist position, so later CLI
/// invocations and the TUI can render status without hitting the API again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueItem {
    pub track_id: u64,
    pub title: String,
    pub artist: String,
    #[serde(default)]
    pub album: String,
    pub duration: u32,
}

pub fn save(items: &[QueueItem]) -> Result<()> {
    let path = config::queue_path()?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&path, serde_json::to_vec_pretty(items)?)
        .with_context(|| format!("writing {}", path.display()))
}

pub fn load() -> Vec<QueueItem> {
    let Ok(path) = config::queue_path() else {
        return Vec::new();
    };
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}
