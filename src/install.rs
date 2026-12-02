use anyhow::{bail, Context, Result};
#[cfg(any(unix, test))]
use std::path::Path;
use std::path::PathBuf;

#[cfg(any(unix, test))]
const MARKER_START: &str = "# >>> termitide PATH >>>";
#[cfg(any(unix, test))]
const MARKER_END: &str = "# <<< termitide PATH <<<";

#[derive(Debug, Clone)]
pub struct PathStatus {
    pub exe_dir: PathBuf,
    pub in_current_path: bool,
    pub configured_targets: Vec<String>,
}

/// Directory containing the currently running `termitide` executable.
pub fn current_exe_dir() -> Result<PathBuf> {
    let exe = std::env::current_exe().context("locating current termitide executable")?;
    let canonical = exe.canonicalize().unwrap_or(exe);
    let dir = canonical
        .parent()
        .context("executable path has no parent directory")?;
    Ok(dir.to_path_buf())
}

fn normalize_dir_for_compare(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches('"');
    let without_trailing = trimmed.trim_end_matches(['/', '\\']);
    #[cfg(windows)]
    {
        without_trailing.to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        without_trailing.to_string()
    }
}

/// Check if `dir` is already present in a `PATH`-formatted string (using `sep`).
pub fn path_list_contains(path_list: &str, dir: &str, sep: char) -> bool {
    let target = normalize_dir_for_compare(dir);
    if target.is_empty() {
        return false;
    }
    path_list
        .split(sep)
        .any(|entry| normalize_dir_for_compare(entry) == target)
}

/// Add `dir` to a `PATH`-formatted string if not already present.
/// Returns `(new_path, changed)`.
#[cfg(any(windows, test))]
pub fn path_list_add(path_list: &str, dir: &str, sep: char) -> (String, bool) {
    if path_list_contains(path_list, dir, sep) {
        return (path_list.to_string(), false);
    }
    let clean_dir = dir.trim().trim_end_matches(['/', '\\']);
    let mut entries: Vec<&str> = path_list
        .split(sep)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    entries.push(clean_dir);
    let mut sep_buf = [0u8; 4];
    let sep_str = sep.encode_utf8(&mut sep_buf);
    (entries.join(sep_str), true)
}

/// Remove `dir` from a `PATH`-formatted string.
/// Returns `(new_path, changed)`.
#[cfg(any(windows, test))]
pub fn path_list_remove(path_list: &str, dir: &str, sep: char) -> (String, bool) {
    let target = normalize_dir_for_compare(dir);
    let mut changed = false;
    let kept: Vec<&str> = path_list
        .split(sep)
        .map(str::trim)
        .filter(|entry| {
            if entry.is_empty() {
                return false;
            }
            if normalize_dir_for_compare(entry) == target {
                changed = true;
                false
            } else {
                true
            }
        })
        .collect();
    let mut sep_buf = [0u8; 4];
    let sep_str = sep.encode_utf8(&mut sep_buf);
    (kept.join(sep_str), changed)
}

/// Insert or replace the marked `termitide` PATH block inside a Unix shell RC file.
/// Returns `(updated_content, changed)`.
#[cfg(any(unix, test))]
pub fn upsert_shell_block(content: &str, block: &str) -> (String, bool) {
    let stripped = remove_shell_block(content).0;
    let trimmed = stripped.trim_end_matches('\n');
    let mut next = String::new();
    if !trimmed.is_empty() {
        next.push_str(trimmed);
        next.push_str("\n\n");
    }
    next.push_str(block);
    next.push('\n');
    let changed = next != content;
    (next, changed)
}

/// Remove the marked `termitide` PATH block from a Unix shell RC file.
/// Returns `(updated_content, changed)`.
#[cfg(any(unix, test))]
pub fn remove_shell_block(content: &str) -> (String, bool) {
    let mut out = Vec::new();
    let mut inside = false;
    let mut removed = false;

    for line in content.lines() {
        if line.trim() == MARKER_START {
            inside = true;
            removed = true;
            continue;
        }
        if inside {
            if line.trim() == MARKER_END {
                inside = false;
            }
            continue;
        }
        out.push(line);
    }

    if !removed {
        return (content.to_string(), false);
    }

    let mut joined = out.join("\n");
    while joined.ends_with("\n\n") {
        joined.pop();
    }
    if !joined.is_empty() && !joined.ends_with('\n') {
        joined.push('\n');
    }
    (joined, true)
}

#[cfg(any(unix, test))]
fn format_posix_block(dir: &Path) -> String {
    let escaped = dir.display().to_string().replace('"', "\\\"");
    format!("{MARKER_START}\nexport PATH=\"{escaped}:$PATH\"\n{MARKER_END}")
}

#[cfg(any(unix, test))]
fn format_fish_block(dir: &Path) -> String {
    let escaped = dir.display().to_string().replace('"', "\\\"");
    format!("{MARKER_START}\nfish_add_path \"{escaped}\"\n{MARKER_END}")
}

#[cfg(unix)]
fn target_shell_rc_files() -> Vec<(PathBuf, bool)> {
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    let mut targets: Vec<(PathBuf, bool)> = Vec::new(); // (path, is_fish)
    let shell = std::env::var("SHELL").unwrap_or_default();

    let candidates = [
        (home.join(".bashrc"), false, shell.contains("bash")),
        (home.join(".zshrc"), false, shell.contains("zsh")),
        (
            home.join(".config/fish/config.fish"),
            true,
            shell.contains("fish"),
        ),
    ];

    for (path, is_fish, is_active_shell) in candidates {
        if path.exists() || is_active_shell {
            targets.push((path, is_fish));
        }
    }

    if targets.is_empty() {
        targets.push((home.join(".profile"), false));
    }
    targets
}

#[cfg(windows)]
fn read_windows_user_path() -> Result<String> {
    let out = std::process::Command::new("powershell")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "[Environment]::GetEnvironmentVariable('Path', 'User')",
        ])
        .output()
        .context("reading Windows User PATH via PowerShell")?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("failed to read Windows User PATH: {stderr}");
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

#[cfg(windows)]
fn write_windows_user_path(new_path: &str) -> Result<()> {
    let escaped = new_path.replace('\'', "''");
    let script = format!("[Environment]::SetEnvironmentVariable('Path', '{escaped}', 'User')");
    let out = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output()
        .context("updating Windows User PATH via PowerShell")?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("failed to update Windows User PATH: {stderr}");
    }
    Ok(())
}

/// Inspect whether `termitide`'s directory is currently in `PATH` and persisted.
pub fn status() -> Result<PathStatus> {
    let exe_dir = current_exe_dir()?;
    let dir_str = exe_dir.display().to_string();
    let sep = if cfg!(windows) { ';' } else { ':' };
    let env_path = std::env::var("PATH").unwrap_or_default();
    let in_current_path = path_list_contains(&env_path, &dir_str, sep);

    let mut configured_targets = Vec::new();

    #[cfg(windows)]
    {
        if let Ok(user_path) = read_windows_user_path() {
            if path_list_contains(&user_path, &dir_str, ';') {
                configured_targets.push("Windows User PATH (HKCU\\Environment)".to_string());
            }
        }
    }

    #[cfg(unix)]
    {
        for (rc_path, _) in target_shell_rc_files() {
            if let Ok(raw) = std::fs::read_to_string(&rc_path) {
                if raw.contains(MARKER_START) && raw.contains(&dir_str) {
                    configured_targets.push(rc_path.display().to_string());
                }
            }
        }
    }

    Ok(PathStatus {
        exe_dir,
        in_current_path,
        configured_targets,
    })
}

/// Persist `termitide`'s directory into the user's `PATH` (Windows Registry or Unix shell RC).
pub fn add_to_path() -> Result<String> {
    let exe_dir = current_exe_dir()?;
    let dir_str = exe_dir.display().to_string();

    #[cfg(windows)]
    {
        let current = read_windows_user_path()?;
        let (updated, changed) = path_list_add(&current, &dir_str, ';');
        if !changed {
            return Ok(format!(
                "Already in Windows User PATH: {dir_str}\nOpen a new terminal if `termitide` is not recognized yet."
            ));
        }
        write_windows_user_path(&updated)?;
        return Ok(format!(
            "Added to Windows User PATH: {dir_str}\nOpen a new terminal window and run `termitide` from any folder."
        ));
    }

    #[cfg(unix)]
    {
        let targets = target_shell_rc_files();
        if targets.is_empty() {
            bail!("could not determine user home directory to update shell PATH");
        }
        let mut updated_files = Vec::new();
        for (rc_path, is_fish) in targets {
            if let Some(parent) = rc_path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let existing = std::fs::read_to_string(&rc_path).unwrap_or_default();
            let block = if is_fish {
                format_fish_block(&exe_dir)
            } else {
                format_posix_block(&exe_dir)
            };
            let (next, changed) = upsert_shell_block(&existing, &block);
            if changed {
                std::fs::write(&rc_path, next)
                    .with_context(|| format!("writing {}", rc_path.display()))?;
                updated_files.push(rc_path.display().to_string());
            }
        }
        if updated_files.is_empty() {
            Ok(format!(
                "Already configured in shell profile(s) for {dir_str}.\nRestart your terminal (or run `source ~/.bashrc` / `source ~/.zshrc`)."
            ))
        } else {
            Ok(format!(
                "Added {dir_str} to PATH in: {}\nRestart your terminal (or source your shell profile) to run `termitide` from any folder.",
                updated_files.join(", ")
            ))
        }
    }
}

/// Remove `termitide`'s directory from the user's persistent `PATH`.
pub fn remove_from_path() -> Result<String> {
    #[cfg(windows)]
    {
        let exe_dir = current_exe_dir()?;
        let dir_str = exe_dir.display().to_string();
        let current = read_windows_user_path()?;
        let (updated, changed) = path_list_remove(&current, &dir_str, ';');
        if !changed {
            return Ok(format!("Not found in Windows User PATH: {dir_str}"));
        }
        write_windows_user_path(&updated)?;
        return Ok(format!(
            "Removed from Windows User PATH: {dir_str}\nRestart your terminal for the change to take effect."
        ));
    }

    #[cfg(unix)]
    {
        let mut cleaned_files = Vec::new();
        for (rc_path, _) in target_shell_rc_files() {
            let Ok(existing) = std::fs::read_to_string(&rc_path) else {
                continue;
            };
            let (next, changed) = remove_shell_block(&existing);
            if changed {
                std::fs::write(&rc_path, next)
                    .with_context(|| format!("writing {}", rc_path.display()))?;
                cleaned_files.push(rc_path.display().to_string());
            }
        }
        if cleaned_files.is_empty() {
            Ok("No termitide PATH entry found in shell profiles.".to_string())
        } else {
            Ok(format!(
                "Removed termitide PATH entry from: {}",
                cleaned_files.join(", ")
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_list_add_and_remove_are_idempotent() {
        let initial = "/usr/local/bin:/usr/bin";
        let (added, changed) = path_list_add(initial, "/home/user/termitide/", ':');
        assert!(changed);
        assert_eq!(added, "/usr/local/bin:/usr/bin:/home/user/termitide");

        // Adding again is a no-op
        let (again, changed2) = path_list_add(&added, "/home/user/termitide", ':');
        assert!(!changed2);
        assert_eq!(again, added);

        // Removing restores original
        let (removed, changed3) = path_list_remove(&added, "/home/user/termitide", ':');
        assert!(changed3);
        assert_eq!(removed, initial);
    }

    #[test]
    fn shell_rc_block_upsert_and_remove_cleanly() {
        let initial = "export EDITOR=vim\n";
        let block = format_posix_block(Path::new("/home/alice/bin"));
        let (with_block, changed) = upsert_shell_block(initial, &block);
        assert!(changed);
        assert!(with_block.contains("export EDITOR=vim"));
        assert!(with_block.contains("export PATH=\"/home/alice/bin:$PATH\""));

        // Second upsert is a no-op
        let (same, changed2) = upsert_shell_block(&with_block, &block);
        assert!(!changed2);
        assert_eq!(same, with_block);

        // Removing restores original content cleanly
        let (restored, removed) = remove_shell_block(&with_block);
        assert!(removed);
        assert_eq!(restored, "export EDITOR=vim\n");
    }
}
