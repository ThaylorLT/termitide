use crate::config;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::Path;
use tidalrs::Authz;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredAuth {
    pub access_token: String,
    pub refresh_token: String,
    pub user_id: u64,
    pub country_code: Option<String>,
    pub username: Option<String>,
    pub email: Option<String>,
}

impl StoredAuth {
    pub fn authz(&self) -> Authz {
        Authz::new(
            self.access_token.clone(),
            self.refresh_token.clone(),
            self.user_id,
            self.country_code.clone(),
        )
    }
}

pub fn load() -> Result<Option<StoredAuth>> {
    let path = config::tokens_path()?;
    match std::fs::read_to_string(&path) {
        Ok(raw) => Ok(Some(serde_json::from_str(&raw).with_context(|| {
            format!(
                "corrupt token file at {} — run `termitide auth login`",
                path.display()
            )
        })?)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

pub fn save(auth: &StoredAuth) -> Result<()> {
    let path = config::tokens_path()?;
    write_atomic(&path, &serde_json::to_vec_pretty(auth)?)
}

/// Persist refreshed tokens, keeping username/email from the previous file.
pub fn save_refreshed(authz: &Authz) -> Result<()> {
    let previous = load().ok().flatten();
    let auth = StoredAuth {
        access_token: authz.access_token.clone(),
        refresh_token: authz.refresh_token.clone(),
        user_id: authz.user_id,
        country_code: authz.country_code.clone(),
        username: previous.as_ref().and_then(|p| p.username.clone()),
        email: previous.as_ref().and_then(|p| p.email.clone()),
    };
    save(&auth)
}

pub fn delete() -> Result<bool> {
    let path = config::tokens_path()?;
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e).with_context(|| format!("deleting {}", path.display())),
    }
}

fn write_atomic(path: &Path, contents: &[u8]) -> Result<()> {
    let dir = path.parent().context("token path has no parent directory")?;
    std::fs::create_dir_all(dir)?;
    let tmp = path.with_extension("json.tmp");

    {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut f = options.open(&tmp)?;
        f.write_all(contents)?;
        f.sync_all()?;
    }

    if std::fs::rename(&tmp, path).is_err() {
        let _ = std::fs::remove_file(path);
        std::fs::rename(&tmp, path).with_context(|| format!("writing {}", path.display()))?;
    }
    Ok(())
}
