use crate::{config, error::CliError, player::queue};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonInfo {
    pub port: u16,
    pub pid: u32,
    #[serde(default)]
    pub version: String,
}

pub const DAEMON_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayerSnapshot {
    pub running: bool,
    pub paused: bool,
    pub buffering: bool,
    pub position_secs: f64,
    pub duration_secs: f64,
    pub volume: u8,
    pub queue_index: Option<usize>,
    pub queue: Vec<queue::QueueItem>,
    pub last_error: Option<String>,
    #[serde(default)]
    pub shuffle: bool,
    #[serde(default)]
    pub lastfm_enabled: bool,
    #[serde(default)]
    pub lastfm_scrobbled: bool,
    #[serde(default)]
    pub lastfm_pending: usize,
    #[serde(default)]
    pub bit_depth: Option<u32>,
    #[serde(default)]
    pub sample_rate: Option<u32>,
    #[serde(default)]
    pub codec: Option<String>,
    #[serde(default)]
    pub bitrate_kbps: Option<u32>,
}

impl Default for PlayerSnapshot {
    fn default() -> Self {
        Self {
            running: false,
            paused: true,
            buffering: false,
            position_secs: 0.0,
            duration_secs: 0.0,
            volume: 100,
            queue_index: None,
            queue: Vec::new(),
            last_error: None,
            shuffle: false,
            lastfm_enabled: false,
            lastfm_scrobbled: false,
            lastfm_pending: 0,
            bit_depth: None,
            sample_rate: None,
            codec: None,
            bitrate_kbps: None,
        }
    }
}

impl PlayerSnapshot {
    pub fn current_track(&self) -> Option<&queue::QueueItem> {
        self.queue_index.and_then(|i| self.queue.get(i))
    }

    pub fn next_track(&self) -> Option<&queue::QueueItem> {
        self.queue_index.and_then(|i| self.queue.get(i + 1))
    }

    /// Returns `true` when the active stream is lossless (`FLAC`, `ALAC`, `PCM`, or unknown
    /// with a known bit depth) AND Hi-Res (`>= 24-bit` or `> 48 kHz`).
    pub fn is_hires(&self) -> bool {
        let is_lossless_codec = match self.codec.as_deref() {
            Some(c) => matches!(
                c.to_ascii_uppercase().as_str(),
                "FLAC" | "ALAC" | "PCM"
            ),
            None => self.bit_depth.is_some(),
        };
        is_lossless_codec
            && (self.bit_depth.is_some_and(|b| b >= 24)
                || self.sample_rate.is_some_and(|r| r > 48_000))
    }

    /// Human-readable active stream format (e.g. `"24-BIT / 192 kHz FLAC · 5.4 Mbps"`,
    /// `"16-BIT / 44.1 kHz FLAC · 912 kbps"`, or `"AAC 44.1 kHz · 320 kbps"`).
    pub fn stream_format_label(&self) -> Option<String> {
        let rate_str = self.sample_rate.map(|hz| {
            if hz % 1000 == 0 {
                format!("{} kHz", hz / 1000)
            } else {
                let khz = hz as f64 / 1000.0;
                format!("{khz:.1} kHz")
            }
        });
        let codec = self.codec.as_deref().filter(|c| !c.is_empty());
        let base = match (self.bit_depth, rate_str, codec) {
            (Some(bits), Some(rate), Some(c)) => Some(format!("{bits}-BIT / {rate} {c}")),
            (Some(bits), Some(rate), None) => Some(format!("{bits}-BIT / {rate}")),
            (None, Some(rate), Some(c)) => Some(format!("{c} {rate}")),
            (None, Some(rate), None) => Some(rate),
            (Some(bits), None, Some(c)) => Some(format!("{bits}-BIT {c}")),
            (Some(bits), None, None) => Some(format!("{bits}-BIT")),
            (None, None, Some(c)) => Some(c.to_string()),
            (None, None, None) => None,
        }?;

        if let Some(kbps) = self.bitrate_kbps.filter(|&b| b > 0) {
            let br = if kbps >= 1000 {
                format!("{:.1} Mbps", kbps as f64 / 1000.0)
            } else {
                format!("{kbps} kbps")
            };
            Some(format!("{base} · {br}"))
        } else {
            Some(base)
        }
    }

    /// Progress ratio clamped in [0.0, 1.0].
    pub fn progress_ratio(&self) -> f64 {
        let total = self.effective_duration();
        if total <= 0.0 {
            return 0.0;
        }
        (self.position_secs / total).clamp(0.0, 1.0)
    }

    pub fn effective_duration(&self) -> f64 {
        if self.duration_secs > 0.0 {
            self.duration_secs
        } else {
            self.current_track().map(|t| t.duration as f64).unwrap_or(0.0)
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum DaemonRequest {
    Load {
        items: Vec<queue::QueueItem>,
        start_index: usize,
        quality: String,
        #[serde(default)]
        shuffle: Option<bool>,
    },
    Append {
        items: Vec<queue::QueueItem>,
        quality: String,
    },
    Pause,
    Resume,
    Toggle,
    Next,
    Prev,
    Jump {
        index: usize,
    },
    SeekRelative {
        delta_secs: f64,
    },
    SeekAbsolute {
        position_secs: f64,
    },
    SetVolume {
        level: u8,
    },
    SetShuffle {
        /// `None` toggles shuffle; `Some(true/false)` sets it explicitly.
        enabled: Option<bool>,
    },
    Status,
    Quit,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum DaemonResponse {
    Ok,
    Status { snapshot: PlayerSnapshot },
    Error { message: String },
}

pub struct PlayerClient {
    stream: TcpStream,
}

fn read_daemon_info() -> Option<DaemonInfo> {
    let path = config::daemon_state_path().ok()?;
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

pub fn write_daemon_info(info: &DaemonInfo) -> Result<()> {
    let path = config::daemon_state_path()?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&path, serde_json::to_vec(info)?)
        .with_context(|| format!("writing {}", path.display()))
}

pub fn cleanup_runtime_files() {
    if let Ok(p) = config::daemon_state_path() {
        let _ = std::fs::remove_file(p);
    }
    if let Ok(q) = config::queue_path() {
        let _ = std::fs::remove_file(q);
    }
}

fn open_connection() -> Result<TcpStream> {
    let info = read_daemon_info().ok_or(CliError::PlayerNotRunning)?;
    let addr = SocketAddr::from(([127, 0, 0, 1], info.port));
    let stream = TcpStream::connect_timeout(&addr, Duration::from_millis(400))
        .map_err(|_| CliError::PlayerNotRunning)?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
    Ok(stream)
}

impl PlayerClient {
    /// Connect to a running built-in player daemon, or fail with `PlayerNotRunning`.
    pub fn connect() -> Result<Self> {
        match open_connection() {
            Ok(stream) => Ok(Self { stream }),
            Err(_) => {
                cleanup_runtime_files();
                bail!(CliError::PlayerNotRunning)
            }
        }
    }

    /// Connect to a running daemon of the current version without deleting files if none is running.
    pub fn try_connect() -> Option<Self> {
        let info = read_daemon_info()?;
        if info.version != DAEMON_VERSION {
            return None;
        }
        open_connection().ok().map(|stream| Self { stream })
    }

    /// Stop any background daemon left over from an older version of `termitide.exe`.
    pub fn stop_stale_daemon() {
        let Some(info) = read_daemon_info() else {
            return;
        };
        if info.version == DAEMON_VERSION {
            return;
        }
        if let Ok(stream) = open_connection() {
            let mut old = Self { stream };
            old.quit();
            std::thread::sleep(Duration::from_millis(150));
        }
        #[cfg(windows)]
        if info.pid != 0 && info.pid != std::process::id() {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let _ = std::process::Command::new("taskkill")
                .args(["/F", "/PID", &info.pid.to_string()])
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
        #[cfg(unix)]
        if info.pid != 0 && info.pid != std::process::id() {
            unsafe {
                let _ = libc::kill(info.pid as libc::pid_t, libc::SIGTERM);
            }
        }
        cleanup_runtime_files();
    }

    /// Connect to a running daemon, or spawn a detached `termitide __daemon` process.
    /// Automatically restarts a stale daemon left over from an older version.
    pub fn connect_or_spawn() -> Result<Self> {
        Self::stop_stale_daemon();
        if let Some(client) = Self::try_connect() {
            return Ok(client);
        }
        cleanup_runtime_files();
        spawn_daemon()?;

        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match open_connection() {
                Ok(stream) => return Ok(Self { stream }),
                Err(_) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(60));
                }
                Err(e) => {
                    return Err(e).context("built-in audio player started but did not become ready");
                }
            }
        }
    }

    pub fn send(&mut self, req: &DaemonRequest) -> Result<DaemonResponse> {
        let mut payload = serde_json::to_string(req)?;
        payload.push('\n');
        self.stream
            .write_all(payload.as_bytes())
            .map_err(|_| CliError::PlayerNotRunning)?;
        let _ = self.stream.flush();

        let mut reader = BufReader::new(&self.stream);
        let mut line = String::new();
        let n = reader
            .read_line(&mut line)
            .map_err(|_| CliError::PlayerNotRunning)?;
        if n == 0 {
            bail!(CliError::PlayerNotRunning);
        }
        let resp: DaemonResponse =
            serde_json::from_str(&line).context("invalid response from built-in audio player")?;
        if let DaemonResponse::Error { message } = resp {
            bail!("{message}");
        }
        Ok(resp)
    }

    pub fn status(&mut self) -> Result<PlayerSnapshot> {
        match self.send(&DaemonRequest::Status)? {
            DaemonResponse::Status { snapshot } => Ok(snapshot),
            _ => bail!("unexpected status response from player daemon"),
        }
    }

    pub fn load(
        &mut self,
        items: Vec<queue::QueueItem>,
        start_index: usize,
        quality: String,
        shuffle: Option<bool>,
    ) -> Result<()> {
        self.send(&DaemonRequest::Load {
            items,
            start_index,
            quality,
            shuffle,
        })?;
        Ok(())
    }

    pub fn append(&mut self, items: Vec<queue::QueueItem>, quality: String) -> Result<()> {
        self.send(&DaemonRequest::Append { items, quality })?;
        Ok(())
    }

    pub fn pause(&mut self) -> Result<()> {
        self.send(&DaemonRequest::Pause)?;
        Ok(())
    }

    pub fn resume(&mut self) -> Result<()> {
        self.send(&DaemonRequest::Resume)?;
        Ok(())
    }

    pub fn toggle(&mut self) -> Result<bool> {
        self.send(&DaemonRequest::Toggle)?;
        Ok(self.status()?.paused)
    }

    pub fn next(&mut self) -> Result<()> {
        self.send(&DaemonRequest::Next)?;
        Ok(())
    }

    pub fn prev(&mut self) -> Result<()> {
        self.send(&DaemonRequest::Prev)?;
        Ok(())
    }

    pub fn jump_to(&mut self, index: usize) -> Result<()> {
        self.send(&DaemonRequest::Jump { index })?;
        Ok(())
    }

    pub fn seek_relative(&mut self, delta_secs: f64) -> Result<()> {
        self.send(&DaemonRequest::SeekRelative { delta_secs })?;
        Ok(())
    }

    pub fn seek_absolute(&mut self, position_secs: f64) -> Result<()> {
        self.send(&DaemonRequest::SeekAbsolute { position_secs })?;
        Ok(())
    }

    pub fn set_volume(&mut self, level: u8) -> Result<()> {
        self.send(&DaemonRequest::SetVolume {
            level: level.min(100),
        })?;
        Ok(())
    }

    pub fn set_shuffle(&mut self, enabled: Option<bool>) -> Result<bool> {
        self.send(&DaemonRequest::SetShuffle { enabled })?;
        Ok(self.status()?.shuffle)
    }

    pub fn quit(&mut self) {
        let _ = self.send(&DaemonRequest::Quit);
        cleanup_runtime_files();
    }
}

/// Poll player state safely; returns an idle snapshot if the daemon is not running.
pub fn poll_snapshot() -> PlayerSnapshot {
    if let Some(mut client) = PlayerClient::try_connect() {
        if let Ok(snap) = client.status() {
            return snap;
        }
    }
    PlayerSnapshot {
        running: false,
        paused: true,
        buffering: false,
        position_secs: 0.0,
        duration_secs: 0.0,
        volume: 100,
        queue_index: None,
        queue: queue::load(),
        last_error: None,
        shuffle: false,
        lastfm_enabled: crate::lastfm::load_session()
            .ok()
            .flatten()
            .map(|s| s.enabled)
            .unwrap_or(false),
        lastfm_scrobbled: false,
        lastfm_pending: crate::lastfm::pending_count(),
        bit_depth: None,
        sample_rate: None,
        codec: None,
        bitrate_kbps: None,
    }
}

fn spawn_daemon() -> Result<()> {
    let exe = std::env::current_exe().context("locating current termitide executable")?;
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("__daemon")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());

    #[cfg(unix)]
    unsafe {
        use std::os::unix::process::CommandExt;
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
    }

    cmd.spawn()
        .context("failed to start built-in background audio player")?;
    Ok(())
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct KillSummary {
    pub stopped_gracefully: bool,
    pub killed_pids: Vec<u32>,
}

/// Returns `true` if a process executable/comm name belongs to `termitide`
/// (e.g. `termitide`, `termitide.exe`, `termitide-windows-x86_64.exe`, `termitide-linux-x86_64`).
pub fn is_termitide_process_name(name: &str) -> bool {
    let base = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(name)
        .trim()
        .to_ascii_lowercase();
    let stem = base.strip_suffix(".exe").unwrap_or(&base);
    stem == "termitide" || stem.starts_with("termitide-")
}

/// Gracefully stop the active player daemon and forcefully terminate any remaining
/// background `termitide` processes (excluding the current process), cleaning up runtime files.
pub fn kill_all_processes() -> KillSummary {
    let self_pid = std::process::id();
    let mut summary = KillSummary::default();

    // 1. Try graceful IPC Quit first so audio and media keys shut down cleanly.
    let recorded_pid = read_daemon_info().map(|i| i.pid).filter(|&p| p != 0 && p != self_pid);
    if let Ok(stream) = open_connection() {
        let mut client = PlayerClient { stream };
        if client.send(&DaemonRequest::Quit).is_ok() {
            summary.stopped_gracefully = true;
            std::thread::sleep(Duration::from_millis(180));
        }
    }

    // 2. Force-kill the recorded daemon PID and all other `termitide` processes.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        if let Some(pid) = recorded_pid {
            let status = std::process::Command::new("taskkill")
                .args(["/F", "/PID", &pid.to_string()])
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
            if status.is_ok_and(|s| s.success()) {
                summary.killed_pids.push(pid);
            }
        }

        // Kill any other `termitide` / `termitide-*` processes except ourselves.
        let ps_script = format!(
            "$self = {self_pid}; \
             Get-Process -ErrorAction SilentlyContinue | \
             Where-Object {{ $_.Id -ne $self -and ($_.ProcessName -eq 'termitide' -or $_.ProcessName -like 'termitide-*') }} | \
             ForEach-Object {{ Stop-Process -Id $_.Id -Force -ErrorAction SilentlyContinue; $_.Id }}"
        );
        if let Ok(out) = std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &ps_script])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(std::process::Stdio::null())
            .output()
        {
            for line in String::from_utf8_lossy(&out.stdout).lines() {
                if let Ok(pid) = line.trim().parse::<u32>() {
                    if pid != self_pid && !summary.killed_pids.contains(&pid) {
                        summary.killed_pids.push(pid);
                    }
                }
            }
        } else {
            // Fallback if PowerShell is unavailable.
            let _ = std::process::Command::new("taskkill")
                .args([
                    "/F",
                    "/FI",
                    &format!("PID ne {self_pid}"),
                    "/IM",
                    "termitide.exe",
                ])
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
    }

    #[cfg(unix)]
    {
        let mut target_pids: Vec<u32> = Vec::new();
        if let Some(pid) = recorded_pid {
            target_pids.push(pid);
        }

        // Scan /proc on Linux for all other termitide processes.
        if let Ok(entries) = std::fs::read_dir("/proc") {
            for entry in entries.flatten() {
                let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
                    continue;
                };
                if pid == self_pid || target_pids.contains(&pid) {
                    continue;
                }
                let pdir = entry.path();
                let comm_matches = std::fs::read_to_string(pdir.join("comm"))
                    .map(|c| is_termitide_process_name(&c))
                    .unwrap_or(false);
                let cmdline_matches = std::fs::read(pdir.join("cmdline"))
                    .map(|bytes| {
                        bytes
                            .split(|&b| b == 0)
                            .next()
                            .and_then(|arg0| std::str::from_utf8(arg0).ok())
                            .is_some_and(is_termitide_process_name)
                    })
                    .unwrap_or(false);
                if comm_matches || cmdline_matches {
                    target_pids.push(pid);
                }
            }
        }

        // Send SIGTERM first, then SIGKILL to any survivors.
        let mut signaled = Vec::new();
        for pid in target_pids {
            let rc = unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
            if rc == 0 {
                signaled.push(pid);
            }
        }
        if !signaled.is_empty() {
            std::thread::sleep(Duration::from_millis(200));
            for pid in &signaled {
                // Signal 0 checks if the process is still alive.
                let alive = unsafe { libc::kill(*pid as libc::pid_t, 0) == 0 };
                if alive {
                    unsafe {
                        let _ = libc::kill(*pid as libc::pid_t, libc::SIGKILL);
                    }
                }
                summary.killed_pids.push(*pid);
            }
        }
    }

    cleanup_runtime_files();
    crate::remote::cleanup_state_file();
    summary
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_ratio_clamps_properly() {
        let snap = PlayerSnapshot {
            running: true,
            paused: false,
            buffering: false,
            position_secs: 60.0,
            duration_secs: 240.0,
            volume: 80,
            queue_index: Some(0),
            queue: vec![queue::QueueItem {
                track_id: 1,
                title: "Song".into(),
                artist: "Artist".into(),
                album: "Album".into(),
                duration: 240,
            }],
            last_error: None,
            shuffle: false,
            lastfm_enabled: false,
            lastfm_scrobbled: false,
            lastfm_pending: 0,
            bit_depth: None,
            sample_rate: None,
            codec: None,
            bitrate_kbps: None,
        };
        assert!((snap.progress_ratio() - 0.25).abs() < 1e-6);

        let overflow = PlayerSnapshot {
            position_secs: 500.0,
            ..snap
        };
        assert_eq!(overflow.progress_ratio(), 1.0);
    }

    #[test]
    fn formats_stream_specs_and_detects_hires() {
        let mut snap = PlayerSnapshot::default();
        assert_eq!(snap.stream_format_label(), None);
        assert!(!snap.is_hires());

        // Lossy LOW (96 kbps AAC) vs HIGH (320 kbps AAC) are clearly distinguishable
        snap.sample_rate = Some(44_100);
        snap.codec = Some("AAC".into());
        snap.bitrate_kbps = Some(96);
        assert_eq!(
            snap.stream_format_label().as_deref(),
            Some("AAC 44.1 kHz · 96 kbps")
        );
        assert!(!snap.is_hires());

        snap.bitrate_kbps = Some(320);
        assert_eq!(
            snap.stream_format_label().as_deref(),
            Some("AAC 44.1 kHz · 320 kbps")
        );
        assert!(!snap.is_hires());

        // Even > 48 kHz lossy AAC must NOT be classified as Hi-Res
        snap.sample_rate = Some(96_000);
        assert!(!snap.is_hires());

        // Standard CD Lossless FLAC
        snap.bit_depth = Some(16);
        snap.sample_rate = Some(44_100);
        snap.codec = Some("FLAC".into());
        snap.bitrate_kbps = Some(912);
        assert_eq!(
            snap.stream_format_label().as_deref(),
            Some("16-BIT / 44.1 kHz FLAC · 912 kbps")
        );
        assert!(!snap.is_hires());

        // Hi-Res 24-bit / 192 kHz FLAC
        snap.bit_depth = Some(24);
        snap.sample_rate = Some(192_000);
        snap.bitrate_kbps = Some(5400);
        assert_eq!(
            snap.stream_format_label().as_deref(),
            Some("24-BIT / 192 kHz FLAC · 5.4 Mbps")
        );
        assert!(snap.is_hires());
    }

    #[test]
    fn matches_termitide_process_names_across_platforms() {
        assert!(is_termitide_process_name("termitide"));
        assert!(is_termitide_process_name("termitide.exe"));
        assert!(is_termitide_process_name("TERMITIDE.EXE"));
        assert!(is_termitide_process_name("/home/user/.local/bin/termitide"));
        assert!(is_termitide_process_name(
            "C:\\Users\\Alice\\Downloads\\termitide-windows-x86_64.exe"
        ));
        assert!(is_termitide_process_name("termitide-linux-x86_64"));
        assert!(!is_termitide_process_name("bash"));
        assert!(!is_termitide_process_name("tidal.exe"));
        assert!(!is_termitide_process_name("my-termitide-wrapper"));
    }
}
