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
        }
    }
}

impl PlayerSnapshot {
    pub fn current_track(&self) -> Option<&queue::QueueItem> {
        self.queue_index.and_then(|i| self.queue.get(i))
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
        };
        assert!((snap.progress_ratio() - 0.25).abs() < 1e-6);

        let overflow = PlayerSnapshot {
            position_secs: 500.0,
            ..snap
        };
        assert_eq!(overflow.progress_ratio(), 1.0);
    }
}
