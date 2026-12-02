use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};

#[cfg(any(unix, test))]
const MARKER_START: &str = "# >>> termitide PATH >>>";
#[cfg(any(unix, test))]
const MARKER_END: &str = "# <<< termitide PATH <<<";

#[cfg(windows)]
pub const BINARY_NAME: &str = "termitide.exe";
#[cfg(not(windows))]
pub const BINARY_NAME: &str = "termitide";

#[derive(Debug, Clone)]
pub struct PathStatus {
    pub current_exe: PathBuf,
    pub install_dir: PathBuf,
    pub installed_exe: PathBuf,
    pub exe_installed: bool,
    pub in_current_path: bool,
    pub configured_targets: Vec<String>,
}

/// Standard user-local bin directory where `termitide` should be installed.
///
/// - Linux / Unix: `$XDG_BIN_HOME` or `~/.local/bin`
/// - Windows: `%LOCALAPPDATA%\Programs\termitide`
pub fn install_bin_dir() -> Result<PathBuf> {
    #[cfg(windows)]
    {
        let base = dirs::data_local_dir()
            .or_else(|| dirs::home_dir().map(|h| h.join("AppData").join("Local")))
            .context("could not determine Windows LocalAppData directory")?;
        Ok(base.join("Programs").join("termitide"))
    }
    #[cfg(not(windows))]
    {
        if let Some(dir) = dirs::executable_dir() {
            return Ok(dir);
        }
        let home = dirs::home_dir().context("could not determine user home directory")?;
        Ok(home.join(".local").join("bin"))
    }
}

fn current_exe_path() -> Result<PathBuf> {
    let exe = std::env::current_exe().context("locating current termitide executable")?;
    Ok(exe.canonicalize().unwrap_or(exe))
}

fn same_path(a: &Path, b: &Path) -> bool {
    let ca = a.canonicalize().unwrap_or_else(|_| a.to_path_buf());
    let cb = b.canonicalize().unwrap_or_else(|_| b.to_path_buf());
    #[cfg(windows)]
    {
        ca.to_string_lossy()
            .eq_ignore_ascii_case(&cb.to_string_lossy())
    }
    #[cfg(not(windows))]
    {
        ca == cb
    }
}

/// Copy `src` executable to `dest`, creating parent directories and renaming it to `termitide`
/// (or `termitide.exe` on Windows). Returns `Ok(true)` if a file was installed/updated, or
/// `Ok(false)` if `src` is already `dest`.
pub fn install_executable_to(src: &Path, dest: &Path) -> Result<bool> {
    if dest.exists() && same_path(src, dest) {
        return Ok(false);
    }

    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating install directory {}", parent.display()))?;
    }

    let mut staged_os = dest.as_os_str().to_os_string();
    staged_os.push(".new");
    let staged = PathBuf::from(staged_os);

    std::fs::copy(src, &staged).with_context(|| {
        format!(
            "copying {} to {}",
            src.display(),
            staged.display()
        )
    })?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perms = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(&staged, perms)
            .with_context(|| format!("setting executable permissions on {}", staged.display()))?;
        if let Err(e) = std::fs::rename(&staged, dest) {
            let _ = std::fs::remove_file(&staged);
            return Err(e).with_context(|| format!("installing {}", dest.display()));
        }
    }

    #[cfg(windows)]
    {
        // Stop any running background daemon so an existing installed binary is not locked.
        if dest.exists() {
            if let Some(mut client) = crate::player::ipc::PlayerClient::try_connect() {
                client.quit();
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
            let mut backup_os = dest.as_os_str().to_os_string();
            backup_os.push(".old");
            let backup = PathBuf::from(backup_os);
            let _ = std::fs::remove_file(&backup);
            std::fs::rename(dest, &backup)
                .with_context(|| format!("backing up existing {}", dest.display()))?;
            if let Err(e) = std::fs::rename(&staged, dest) {
                let _ = std::fs::rename(&backup, dest);
                let _ = std::fs::remove_file(&staged);
                return Err(e).with_context(|| format!("installing {}", dest.display()));
            }
            let _ = std::fs::remove_file(&backup);
        } else if let Err(e) = std::fs::rename(&staged, dest) {
            let _ = std::fs::remove_file(&staged);
            return Err(e).with_context(|| format!("installing {}", dest.display()));
        }
    }

    Ok(true)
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

/// Ensure a Windows `PATHEXT` value contains `.EXE` so `termitide` can be invoked without `.exe`.
/// Returns `Some(updated)` only if `pathext` is non-empty and missing `.EXE`.
#[cfg(any(windows, test))]
pub fn ensure_pathext_has_exe(pathext: &str) -> Option<String> {
    let trimmed = pathext.trim();
    if trimmed.is_empty() {
        return None;
    }
    let has_exe = trimmed
        .split(';')
        .any(|ext| ext.trim().eq_ignore_ascii_case(".EXE"));
    if has_exe {
        None
    } else {
        let mut entries: Vec<&str> = trimmed
            .split(';')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        entries.push(".EXE");
        Some(entries.join(";"))
    }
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
fn read_windows_user_env(var: &str) -> Result<String> {
    let script = format!("[Environment]::GetEnvironmentVariable('{var}', 'User')");
    let out = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output()
        .with_context(|| format!("reading Windows User {var} via PowerShell"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("failed to read Windows User {var}: {stderr}");
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

#[cfg(windows)]
fn write_windows_user_env(var: &str, value: &str) -> Result<()> {
    let escaped = value.replace('\'', "''");
    let script = format!("[Environment]::SetEnvironmentVariable('{var}', '{escaped}', 'User')");
    let out = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output()
        .with_context(|| format!("updating Windows User {var} via PowerShell"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("failed to update Windows User {var}: {stderr}");
    }
    Ok(())
}

/// Inspect whether `termitide` is installed in the standard PATH bin folder and persisted.
pub fn status() -> Result<PathStatus> {
    let current_exe = current_exe_path()?;
    let install_dir = install_bin_dir()?;
    let installed_exe = install_dir.join(BINARY_NAME);
    let exe_installed = installed_exe.exists();

    let dir_str = install_dir.display().to_string();
    let sep = if cfg!(windows) { ';' } else { ':' };
    let env_path = std::env::var("PATH").unwrap_or_default();
    let in_current_path = path_list_contains(&env_path, &dir_str, sep);

    let mut configured_targets = Vec::new();

    #[cfg(windows)]
    {
        if let Ok(user_path) = read_windows_user_env("Path") {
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
        current_exe,
        install_dir,
        installed_exe,
        exe_installed,
        in_current_path,
        configured_targets,
    })
}

/// Install `termitide` into the standard user PATH folder (renamed to `termitide` / `termitide.exe`)
/// and ensure that folder is in the user's persistent `PATH` (never adding `Downloads`).
pub fn add_to_path() -> Result<String> {
    let current_exe = current_exe_path()?;
    let install_dir = install_bin_dir()?;
    let installed_exe = install_dir.join(BINARY_NAME);
    let dir_str = install_dir.display().to_string();

    let copied = install_executable_to(&current_exe, &installed_exe)?;
    let install_note = if copied {
        format!("Installed binary to: {}", installed_exe.display())
    } else {
        format!("Binary already installed at: {}", installed_exe.display())
    };

    #[cfg(windows)]
    {
        let current = read_windows_user_env("Path")?;
        let (updated, changed) = path_list_add(&current, &dir_str, ';');
        if changed {
            write_windows_user_env("Path", &updated)?;
        }

        // Ensure User PATHEXT (if explicitly overridden) includes .EXE so `termitide` works without `.exe`.
        if let Ok(user_pathext) = read_windows_user_env("PATHEXT") {
            if let Some(fixed_pathext) = ensure_pathext_has_exe(&user_pathext) {
                let _ = write_windows_user_env("PATHEXT", &fixed_pathext);
            }
        }

        if changed {
            return Ok(format!(
                "{install_note}\nAdded {dir_str} to Windows User PATH.\nOpen a new terminal window and run `termitide` (no `.exe` needed) from any folder."
            ));
        }
        return Ok(format!(
            "{install_note}\n{dir_str} is already in Windows User PATH.\nOpen a new terminal and run `termitide` (no `.exe` needed) from any folder."
        ));
    }

    #[cfg(unix)]
    {
        let env_path = std::env::var("PATH").unwrap_or_default();
        let already_in_env = path_list_contains(&env_path, &dir_str, ':');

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
                format_fish_block(&install_dir)
            } else {
                format_posix_block(&install_dir)
            };
            let (next, changed) = upsert_shell_block(&existing, &block);
            if changed {
                std::fs::write(&rc_path, next)
                    .with_context(|| format!("writing {}", rc_path.display()))?;
                updated_files.push(rc_path.display().to_string());
            }
        }
        if !updated_files.is_empty() {
            Ok(format!(
                "{install_note}\nAdded {dir_str} to PATH in: {}\nRestart your terminal (or source your shell profile) and run `termitide` from any folder.",
                updated_files.join(", ")
            ))
        } else if already_in_env {
            Ok(format!(
                "{install_note}\n{dir_str} is already in your PATH — you can run `termitide` from any folder."
            ))
        } else {
            Ok(format!(
                "{install_note}\nAlready configured in shell profile(s) for {dir_str}.\nRestart your terminal (or run `source ~/.bashrc` / `source ~/.zshrc`)."
            ))
        }
    }
}

/// Remove `termitide`'s install folder from persistent `PATH` and remove the installed binary.
pub fn remove_from_path() -> Result<String> {
    let current_exe = current_exe_path().ok();
    let install_dir = install_bin_dir()?;
    let installed_exe = install_dir.join(BINARY_NAME);
    let mut notes = Vec::new();

    if installed_exe.exists() {
        let is_running_installed = current_exe
            .as_deref()
            .is_some_and(|cur| same_path(cur, &installed_exe));
        #[cfg(windows)]
        {
            if is_running_installed {
                notes.push(format!(
                    "Currently running from {}; delete it manually after closing termitide.",
                    installed_exe.display()
                ));
            } else if std::fs::remove_file(&installed_exe).is_ok() {
                notes.push(format!("Removed {}", installed_exe.display()));
            }
        }
        #[cfg(unix)]
        {
            let _ = is_running_installed;
            if std::fs::remove_file(&installed_exe).is_ok() {
                notes.push(format!("Removed {}", installed_exe.display()));
            }
        }
    }

    #[cfg(windows)]
    {
        let dir_str = install_dir.display().to_string();
        let current = read_windows_user_env("Path")?;
        let (updated, changed) = path_list_remove(&current, &dir_str, ';');
        if changed {
            write_windows_user_env("Path", &updated)?;
            notes.push(format!(
                "Removed {dir_str} from Windows User PATH. Restart your terminal for the change to take effect."
            ));
        } else if notes.is_empty() {
            notes.push(format!("Not found in Windows User PATH: {dir_str}"));
        }
        return Ok(notes.join("\n"));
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
        if !cleaned_files.is_empty() {
            notes.push(format!(
                "Removed termitide PATH entry from: {}",
                cleaned_files.join(", ")
            ));
        } else if notes.is_empty() {
            notes.push("No termitide PATH entry or installed binary found.".to_string());
        }
        Ok(notes.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_list_add_and_remove_are_idempotent() {
        let initial = "/usr/local/bin:/usr/bin";
        let (added, changed) = path_list_add(initial, "/home/user/.local/bin/", ':');
        assert!(changed);
        assert_eq!(added, "/usr/local/bin:/usr/bin:/home/user/.local/bin");

        // Adding again is a no-op
        let (again, changed2) = path_list_add(&added, "/home/user/.local/bin", ':');
        assert!(!changed2);
        assert_eq!(again, added);

        // Removing restores original
        let (removed, changed3) = path_list_remove(&added, "/home/user/.local/bin", ':');
        assert!(changed3);
        assert_eq!(removed, initial);
    }

    #[test]
    fn shell_rc_block_upsert_and_remove_cleanly() {
        let initial = "export EDITOR=vim\n";
        let block = format_posix_block(Path::new("/home/alice/.local/bin"));
        let (with_block, changed) = upsert_shell_block(initial, &block);
        assert!(changed);
        assert!(with_block.contains("export EDITOR=vim"));
        assert!(with_block.contains("export PATH=\"/home/alice/.local/bin:$PATH\""));

        // Second upsert is a no-op
        let (same, changed2) = upsert_shell_block(&with_block, &block);
        assert!(!changed2);
        assert_eq!(same, with_block);

        // Removing restores original content cleanly
        let (restored, removed) = remove_shell_block(&with_block);
        assert!(removed);
        assert_eq!(restored, "export EDITOR=vim\n");
    }

    #[test]
    fn pathext_helper_ensures_exe_is_present() {
        assert_eq!(ensure_pathext_has_exe(""), None);
        assert_eq!(ensure_pathext_has_exe(".COM;.EXE;.BAT;.CMD"), None);
        assert_eq!(ensure_pathext_has_exe(".com;.exe;.bat"), None);
        assert_eq!(
            ensure_pathext_has_exe(".COM;.BAT;.CMD").as_deref(),
            Some(".COM;.BAT;.CMD;.EXE")
        );
    }

    #[test]
    fn install_executable_copies_and_renames_binary() {
        let tmp = std::env::temp_dir().join(format!("termitide_install_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let downloads = tmp.join("Downloads");
        let bin_dir = tmp.join("bin");
        std::fs::create_dir_all(&downloads).unwrap();

        let downloaded = downloads.join("termitide-linux-x86_64");
        std::fs::write(&downloaded, b"fake-binary-bytes").unwrap();

        let dest = bin_dir.join(BINARY_NAME);
        let copied = install_executable_to(&downloaded, &dest).unwrap();
        assert!(copied);
        assert!(dest.exists());
        assert_eq!(std::fs::read(&dest).unwrap(), b"fake-binary-bytes");

        // Installing from the already-installed path is a no-op
        let copied_again = install_executable_to(&dest, &dest).unwrap();
        assert!(!copied_again);

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
