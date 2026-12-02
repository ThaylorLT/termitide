use crate::player::ipc::PlayerClient;
use anyhow::{bail, Context, Result};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::time::Duration;

const LATEST_RELEASE_API: &str = "https://api.github.com/repos/ThaylorLT/termitide/releases/latest";
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, Deserialize)]
pub struct ReleaseInfo {
    pub tag_name: String,
    pub html_url: String,
    #[serde(default)]
    pub assets: Vec<ReleaseAsset>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ReleaseAsset {
    pub name: String,
    pub browser_download_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub is_prerelease: bool,
}

impl SemVer {
    pub fn parse(raw: &str) -> Option<Self> {
        let s = raw.trim().trim_start_matches(['v', 'V']);
        let (core, pre) = match s.split_once('-') {
            Some((c, p)) => (c, !p.is_empty()),
            None => (s, false),
        };
        let mut parts = core.split('.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next().unwrap_or("0").parse().ok()?;
        let patch = parts.next().unwrap_or("0").parse().ok()?;
        Some(Self {
            major,
            minor,
            patch,
            is_prerelease: pre,
        })
    }

    pub fn is_newer_than(&self, current: &Self) -> bool {
        let lhs = (self.major, self.minor, self.patch, !self.is_prerelease);
        let rhs = (
            current.major,
            current.minor,
            current.patch,
            !current.is_prerelease,
        );
        lhs > rhs
    }
}

#[derive(Debug, Clone)]
pub enum UpdateOutcome {
    AlreadyUpToDate {
        current: String,
        latest: String,
    },
    Available {
        current: String,
        latest: String,
        url: String,
    },
    Updated {
        from: String,
        to: String,
        url: String,
    },
}

/// Expected standalone binary asset name for this OS/architecture.
pub fn platform_asset_name() -> Result<&'static str> {
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        Ok("termitide-linux-x86_64")
    }
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        Ok("termitide-windows-x86_64.exe")
    }
    #[cfg(not(any(
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "windows", target_arch = "x86_64")
    )))]
    {
        bail!(
            "automatic binary updates are currently built for linux-x86_64 and windows-x86_64; build from source with `cargo build --release`"
        )
    }
}

/// Clean up any leftover `<exe>.old` file created during a previous Windows self-update.
pub fn cleanup_old_binary() {
    if let Ok(exe) = std::env::current_exe() {
        let old = old_backup_path(&exe);
        if old.exists() {
            let _ = std::fs::remove_file(old);
        }
    }
}

fn old_backup_path(exe: &std::path::Path) -> PathBuf {
    let mut os = exe.as_os_str().to_os_string();
    os.push(".old");
    PathBuf::from(os)
}

fn staging_path(exe: &std::path::Path) -> PathBuf {
    let mut os = exe.as_os_str().to_os_string();
    os.push(".new");
    PathBuf::from(os)
}

fn update_http_client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(120))
        .user_agent(concat!("termitide/", env!("CARGO_PKG_VERSION")))
        .build()
        .context("creating updater HTTP client")
}

pub async fn fetch_latest_release() -> Result<ReleaseInfo> {
    let http = update_http_client()?;
    let resp = http
        .get(LATEST_RELEASE_API)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .context("checking GitHub for the latest termitide release")?
        .error_for_status()
        .context("GitHub Releases API returned an error")?;
    resp.json::<ReleaseInfo>()
        .await
        .context("parsing GitHub release metadata")
}

/// Extract the expected lowercase SHA-256 hex digest for `asset_name` from `SHA256SUMS.txt`.
pub fn parse_sha256_for_asset(sums_txt: &str, asset_name: &str) -> Option<String> {
    for line in sums_txt.lines() {
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        let file = parts.next()?.trim_start_matches('*');
        if file == asset_name && hash.len() == 64 {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Check for a newer GitHub Release and (unless `check_only`) download, verify SHA-256,
/// and replace the current executable in place.
pub async fn run_update(check_only: bool, force: bool) -> Result<UpdateOutcome> {
    let release = fetch_latest_release().await?;
    let latest_tag = release.tag_name.clone();
    let current_ver = SemVer::parse(CURRENT_VERSION)
        .with_context(|| format!("invalid current version: {CURRENT_VERSION}"))?;
    let latest_ver = SemVer::parse(&latest_tag)
        .with_context(|| format!("invalid latest release tag: {latest_tag}"))?;

    let is_newer = latest_ver.is_newer_than(&current_ver);
    if !is_newer && !force {
        return Ok(UpdateOutcome::AlreadyUpToDate {
            current: format!("v{CURRENT_VERSION}"),
            latest: latest_tag,
        });
    }

    if check_only {
        return Ok(UpdateOutcome::Available {
            current: format!("v{CURRENT_VERSION}"),
            latest: latest_tag,
            url: release.html_url,
        });
    }

    let asset_name = platform_asset_name()?;
    let asset = release
        .assets
        .iter()
        .find(|a| a.name == asset_name)
        .with_context(|| {
            format!(
                "release {latest_tag} does not include binary asset `{asset_name}` (still building?)"
            )
        })?;

    let http = update_http_client()?;

    // Download binary bytes.
    let bin_bytes = http
        .get(&asset.browser_download_url)
        .send()
        .await
        .with_context(|| format!("downloading {asset_name}"))?
        .error_for_status()
        .with_context(|| format!("failed to download {asset_name}"))?
        .bytes()
        .await
        .context("reading downloaded binary bytes")?;

    if bin_bytes.is_empty() {
        bail!("downloaded binary `{asset_name}` is empty");
    }

    // Verify SHA-256 if SHA256SUMS.txt is attached to the release.
    if let Some(sums_asset) = release.assets.iter().find(|a| a.name == "SHA256SUMS.txt") {
        let sums_text = http
            .get(&sums_asset.browser_download_url)
            .send()
            .await
            .context("downloading SHA256SUMS.txt")?
            .error_for_status()
            .context("failed to download SHA256SUMS.txt")?
            .text()
            .await
            .context("reading SHA256SUMS.txt")?;
        if let Some(expected) = parse_sha256_for_asset(&sums_text, asset_name) {
            let actual = sha256_hex(&bin_bytes);
            if actual != expected {
                bail!(
                    "SHA-256 verification failed for {asset_name} (expected {expected}, got {actual})"
                );
            }
        }
    }

    // Stop any running background daemon so the binary is not locked (especially on Windows).
    if let Some(mut client) = PlayerClient::try_connect() {
        client.quit();
        tokio::time::sleep(Duration::from_millis(250)).await;
    }

    let current_exe = std::env::current_exe().context("locating current executable")?;
    let staged = staging_path(&current_exe);

    std::fs::write(&staged, &bin_bytes)
        .with_context(|| format!("writing downloaded update to {}", staged.display()))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perms = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(&staged, perms)
            .with_context(|| format!("setting executable permissions on {}", staged.display()))?;
        if let Err(e) = std::fs::rename(&staged, &current_exe) {
            let _ = std::fs::remove_file(&staged);
            return Err(e).with_context(|| {
                format!(
                    "replacing {} (check write permissions on this directory)",
                    current_exe.display()
                )
            });
        }
    }

    #[cfg(windows)]
    {
        let backup = old_backup_path(&current_exe);
        let _ = std::fs::remove_file(&backup);
        std::fs::rename(&current_exe, &backup).with_context(|| {
            format!(
                "moving current executable {} to backup before replacing",
                current_exe.display()
            )
        })?;
        if let Err(e) = std::fs::rename(&staged, &current_exe) {
            // Roll back on failure.
            let _ = std::fs::rename(&backup, &current_exe);
            let _ = std::fs::remove_file(&staged);
            return Err(e).with_context(|| format!("installing new {}", current_exe.display()));
        }
    }

    Ok(UpdateOutcome::Updated {
        from: format!("v{CURRENT_VERSION}"),
        to: latest_tag,
        url: release.html_url,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_semver_versions_accurately() {
        let v041 = SemVer::parse("0.4.1").unwrap();
        let v050_dev = SemVer::parse("v0.5.0-dev").unwrap();
        let v050 = SemVer::parse("v0.5.0").unwrap();
        let v100 = SemVer::parse("v1.0.0").unwrap();

        assert!(v050_dev.is_newer_than(&v041));
        assert!(v050.is_newer_than(&v050_dev));
        assert!(v050.is_newer_than(&v041));
        assert!(v100.is_newer_than(&v050));
        assert!(!v041.is_newer_than(&v041));
        assert!(!v041.is_newer_than(&v050));
    }

    #[test]
    fn extracts_sha256_from_checksums_file() {
        let sample = "\
8ae40b4324cc79cab2d39d8af3afd386715e70a438d54e37f80b6d88b52eb8a7  termitide-v0.4.1-linux-x86_64.tar.gz\n\
ca0d2f6b665f2561320d099bf439cfd255e9dbacf5e7d9d407c773992b471020  termitide-linux-x86_64\n\
82fbc56f5c3a978dc1c712231c7b788b87937e6787dcd5e75dfeae33821a3ac2 *termitide-windows-x86_64.exe\n";

        assert_eq!(
            parse_sha256_for_asset(sample, "termitide-linux-x86_64").as_deref(),
            Some("ca0d2f6b665f2561320d099bf439cfd255e9dbacf5e7d9d407c773992b471020")
        );
        assert_eq!(
            parse_sha256_for_asset(sample, "termitide-windows-x86_64.exe").as_deref(),
            Some("82fbc56f5c3a978dc1c712231c7b788b87937e6787dcd5e75dfeae33821a3ac2")
        );
        assert_eq!(parse_sha256_for_asset(sample, "missing-asset"), None);
    }
}
