use crate::{api, config, player::queue::QueueItem};
use anyhow::{bail, Context, Result};
use md5::{Digest, Md5};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

const LASTFM_API_URL: &str = "https://ws.audioscrobbler.com/2.0/";
const LASTFM_AUTH_URL: &str = "https://www.last.fm/api/auth/";
/// Maximum scrobbles allowed by Last.fm in a single `track.scrobble` call.
pub const MAX_SCROBBLE_BATCH: usize = 50;
/// Minimum track duration (in seconds) eligible for scrobbling per Last.fm guidelines.
pub const MIN_SCROBBLE_DURATION_SECS: u32 = 30;
/// Maximum play time (in seconds) required before a track is scrobbled (4 minutes).
pub const MAX_SCROBBLE_THRESHOLD_SECS: f64 = 240.0;

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LastFmSession {
    pub username: String,
    pub session_key: String,
    pub api_key: String,
    pub api_secret: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub sync_loved: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingScrobble {
    pub artist: String,
    pub track: String,
    #[serde(default)]
    pub album: String,
    #[serde(default)]
    pub duration: u32,
    pub timestamp: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LovedTrack {
    pub artist: String,
    pub track: String,
    pub loved_at: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecentTrack {
    pub artist: String,
    pub track: String,
    pub album: String,
    pub now_playing: bool,
    pub timestamp: Option<u64>,
}

#[derive(Debug, Clone)]
pub enum SessionAuthResult {
    Pending,
    Authorized {
        username: String,
        session_key: String,
    },
}

#[derive(Debug, Default, Clone)]
pub struct FlushReport {
    pub submitted: usize,
}

#[derive(Debug, Deserialize)]
struct LastFmErrorBody {
    error: u32,
    message: String,
}

// ============================================================================
// Persistence (atomic, 0600 on Unix)
// ============================================================================

pub fn load_session() -> Result<Option<LastFmSession>> {
    let path = config::lastfm_session_path()?;
    match std::fs::read_to_string(&path) {
        Ok(raw) => Ok(Some(serde_json::from_str(&raw).with_context(|| {
            format!(
                "corrupt Last.fm session file at {} — run `termitide lastfm login`",
                path.display()
            )
        })?)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

pub fn save_session(session: &LastFmSession) -> Result<()> {
    let path = config::lastfm_session_path()?;
    write_atomic_secure(&path, &serde_json::to_vec_pretty(session)?)
}

pub fn delete_session() -> Result<bool> {
    let path = config::lastfm_session_path()?;
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e).with_context(|| format!("deleting {}", path.display())),
    }
}

pub fn load_pending() -> Vec<PendingScrobble> {
    let Ok(path) = config::lastfm_pending_path() else {
        return Vec::new();
    };
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

pub fn save_pending(items: &[PendingScrobble]) -> Result<()> {
    let path = config::lastfm_pending_path()?;
    if items.is_empty() {
        match std::fs::remove_file(&path) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e).with_context(|| format!("removing {}", path.display())),
        }
    }
    write_atomic_secure(&path, &serde_json::to_vec_pretty(items)?)
}

pub fn pending_count() -> usize {
    load_pending().len()
}

fn write_atomic_secure(path: &Path, contents: &[u8]) -> Result<()> {
    let dir = path.parent().context("path has no parent directory")?;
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

// ============================================================================
// Last.fm API 2.0 Signing & HTTP Helpers
// ============================================================================

/// Compute the Last.fm API 2.0 MD5 `api_sig` over all signed parameters
/// (excluding `format`, `callback`, and `api_sig`), sorted lexicographically.
pub fn api_signature(params: &BTreeMap<String, String>, api_secret: &str) -> String {
    let mut hasher = Md5::new();
    for (k, v) in params {
        if k == "format" || k == "callback" || k == "api_sig" {
            continue;
        }
        hasher.update(k.as_bytes());
        hasher.update(v.as_bytes());
    }
    hasher.update(api_secret.as_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(32);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn check_lastfm_error(value: &serde_json::Value) -> Result<()> {
    if value.get("error").is_some() {
        let err: LastFmErrorBody = serde_json::from_value(value.clone()).unwrap_or(LastFmErrorBody {
            error: 0,
            message: value.to_string(),
        });
        bail!("Last.fm API error {}: {}", err.error, err.message);
    }
    Ok(())
}

async fn signed_get(
    mut params: BTreeMap<String, String>,
    api_secret: &str,
) -> Result<serde_json::Value> {
    let sig = api_signature(&params, api_secret);
    params.insert("api_sig".into(), sig);
    params.insert("format".into(), "json".into());

    let http = api::http_client()?;
    let resp = http
        .get(LASTFM_API_URL)
        .query(&params)
        .send()
        .await
        .context("sending Last.fm GET request")?;
    let status = resp.status();
    let body: serde_json::Value = resp.json().await.context("decoding Last.fm JSON response")?;
    if !status.is_success() && body.get("error").is_none() {
        bail!("Last.fm returned HTTP {status}: {body}");
    }
    Ok(body)
}

async fn signed_post(
    mut params: BTreeMap<String, String>,
    api_secret: &str,
) -> Result<serde_json::Value> {
    let sig = api_signature(&params, api_secret);
    params.insert("api_sig".into(), sig);
    params.insert("format".into(), "json".into());

    let http = api::http_client()?;
    let resp = http
        .post(LASTFM_API_URL)
        .form(&params)
        .send()
        .await
        .context("sending Last.fm POST request")?;
    let status = resp.status();
    let body: serde_json::Value = resp.json().await.context("decoding Last.fm JSON response")?;
    if !status.is_success() && body.get("error").is_none() {
        bail!("Last.fm returned HTTP {status}: {body}");
    }
    check_lastfm_error(&body)?;
    Ok(body)
}

// ============================================================================
// Authentication (Desktop Auth Flow)
// ============================================================================

pub fn auth_url(api_key: &str, token: &str) -> String {
    format!("{LASTFM_AUTH_URL}?api_key={api_key}&token={token}")
}

pub async fn get_auth_token(api_key: &str, api_secret: &str) -> Result<String> {
    let mut params = BTreeMap::new();
    params.insert("api_key".into(), api_key.to_string());
    params.insert("method".into(), "auth.getToken".into());

    let body = signed_get(params, api_secret).await?;
    check_lastfm_error(&body)?;
    body.get("token")
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned)
        .context("Last.fm auth.getToken response missing token")
}

pub async fn get_session(
    api_key: &str,
    api_secret: &str,
    token: &str,
) -> Result<SessionAuthResult> {
    let mut params = BTreeMap::new();
    params.insert("api_key".into(), api_key.to_string());
    params.insert("method".into(), "auth.getSession".into());
    params.insert("token".into(), token.to_string());

    let body = signed_get(params, api_secret).await?;
    if let Some(code) = body.get("error").and_then(|v| v.as_u64()) {
        // Error 14: "This token has not been authorized"
        if code == 14 {
            return Ok(SessionAuthResult::Pending);
        }
        check_lastfm_error(&body)?;
    }

    let session = body
        .get("session")
        .context("Last.fm auth.getSession response missing session object")?;
    let username = session
        .get("name")
        .and_then(|v| v.as_str())
        .context("Last.fm session missing username")?
        .to_string();
    let session_key = session
        .get("key")
        .and_then(|v| v.as_str())
        .context("Last.fm session missing session key")?
        .to_string();

    Ok(SessionAuthResult::Authorized {
        username,
        session_key,
    })
}

// ============================================================================
// Scrobbling, Now Playing, Love / Unlove & Read Endpoints
// ============================================================================

pub fn primary_artist(artist: &str) -> String {
    let trimmed = artist.trim();
    if trimmed.is_empty() {
        return "Unknown Artist".into();
    }
    trimmed.to_string()
}

pub async fn update_now_playing(session: &LastFmSession, track: &QueueItem) -> Result<()> {
    let mut params = BTreeMap::new();
    params.insert("api_key".into(), session.api_key.clone());
    params.insert("method".into(), "track.updateNowPlaying".into());
    params.insert("sk".into(), session.session_key.clone());
    params.insert("artist".into(), primary_artist(&track.artist));
    params.insert("track".into(), track.title.clone());
    if !track.album.trim().is_empty() {
        params.insert("album".into(), track.album.clone());
    }
    if track.duration > 0 {
        params.insert("duration".into(), track.duration.to_string());
    }

    signed_post(params, &session.api_secret).await?;
    Ok(())
}

pub fn build_scrobble_params(
    session: &LastFmSession,
    batch: &[PendingScrobble],
) -> BTreeMap<String, String> {
    let mut params = BTreeMap::new();
    params.insert("api_key".into(), session.api_key.clone());
    params.insert("method".into(), "track.scrobble".into());
    params.insert("sk".into(), session.session_key.clone());

    for (i, item) in batch.iter().take(MAX_SCROBBLE_BATCH).enumerate() {
        params.insert(format!("artist[{i}]"), primary_artist(&item.artist));
        params.insert(format!("track[{i}]"), item.track.clone());
        params.insert(format!("timestamp[{i}]"), item.timestamp.to_string());
        if !item.album.trim().is_empty() {
            params.insert(format!("album[{i}]"), item.album.clone());
        }
        if item.duration > 0 {
            params.insert(format!("duration[{i}]"), item.duration.to_string());
        }
    }
    params
}

pub async fn scrobble_batch(session: &LastFmSession, batch: &[PendingScrobble]) -> Result<usize> {
    if batch.is_empty() {
        return Ok(0);
    }
    let slice = &batch[..batch.len().min(MAX_SCROBBLE_BATCH)];
    let params = build_scrobble_params(session, slice);
    signed_post(params, &session.api_secret).await?;
    Ok(slice.len())
}

/// Flush all queued offline scrobbles in batches of up to 50.
pub async fn flush_pending(session: &LastFmSession) -> Result<FlushReport> {
    let mut pending = load_pending();
    if pending.is_empty() {
        return Ok(FlushReport::default());
    }

    let mut submitted = 0usize;
    while !pending.is_empty() {
        let count = pending.len().min(MAX_SCROBBLE_BATCH);
        match scrobble_batch(session, &pending[..count]).await {
            Ok(n) => {
                pending.drain(..n);
                submitted += n;
                save_pending(&pending)?;
            }
            Err(e) => {
                save_pending(&pending)?;
                return Err(e);
            }
        }
    }

    Ok(FlushReport { submitted })
}

/// Submit a scrobble (along with any previously queued offline scrobbles).
/// If submission fails (e.g. offline), persists the scrobble in `lastfm_pending.json`.
/// Returns `Ok(true)` if submitted live, or `Ok(false)` if queued for later retry.
pub async fn scrobble_or_queue(session: &LastFmSession, item: PendingScrobble) -> Result<bool> {
    let mut combined = load_pending();
    if !combined.iter().any(|p| p == &item) {
        combined.push(item.clone());
    }

    let mut submitted_any = false;
    while !combined.is_empty() {
        let count = combined.len().min(MAX_SCROBBLE_BATCH);
        match scrobble_batch(session, &combined[..count]).await {
            Ok(n) => {
                combined.drain(..n);
                submitted_any = true;
            }
            Err(_) => {
                let _ = save_pending(&combined);
                return Ok(false);
            }
        }
    }

    let _ = save_pending(&combined);
    Ok(submitted_any)
}

pub async fn love_track(session: &LastFmSession, artist: &str, track: &str) -> Result<()> {
    let mut params = BTreeMap::new();
    params.insert("api_key".into(), session.api_key.clone());
    params.insert("method".into(), "track.love".into());
    params.insert("sk".into(), session.session_key.clone());
    params.insert("artist".into(), primary_artist(artist));
    params.insert("track".into(), track.to_string());

    signed_post(params, &session.api_secret).await?;
    Ok(())
}

pub async fn unlove_track(session: &LastFmSession, artist: &str, track: &str) -> Result<()> {
    let mut params = BTreeMap::new();
    params.insert("api_key".into(), session.api_key.clone());
    params.insert("method".into(), "track.unlove".into());
    params.insert("sk".into(), session.session_key.clone());
    params.insert("artist".into(), primary_artist(artist));
    params.insert("track".into(), track.to_string());

    signed_post(params, &session.api_secret).await?;
    Ok(())
}

pub async fn get_loved_tracks(session: &LastFmSession, max_pages: u32) -> Result<Vec<LovedTrack>> {
    let mut all = Vec::new();
    let mut page = 1u32;

    while page <= max_pages {
        let mut params = BTreeMap::new();
        params.insert("api_key".into(), session.api_key.clone());
        params.insert("method".into(), "user.getLovedTracks".into());
        params.insert("user".into(), session.username.clone());
        params.insert("limit".into(), "200".into());
        params.insert("page".into(), page.to_string());

        let body = signed_get(params, &session.api_secret).await?;
        check_lastfm_error(&body)?;

        let Some(loved) = body.get("lovedtracks") else {
            break;
        };

        let total_pages = loved
            .get("@attr")
            .and_then(|a| a.get("totalPages"))
            .and_then(|v| v.as_str())
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(1);

        if let Some(arr) = loved.get("track").and_then(|t| t.as_array()) {
            for item in arr {
                let track_name = item
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string();
                let artist_name = item
                    .get("artist")
                    .and_then(|a| a.get("name"))
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string();
                let loved_at = item
                    .get("date")
                    .and_then(|d| d.get("uts"))
                    .and_then(|v| v.as_str())
                    .and_then(|s| s.parse::<u64>().ok());
                if !track_name.is_empty() && !artist_name.is_empty() {
                    all.push(LovedTrack {
                        artist: artist_name,
                        track: track_name,
                        loved_at,
                    });
                }
            }
        }

        if page >= total_pages {
            break;
        }
        page += 1;
    }

    Ok(all)
}

pub async fn get_recent_tracks(session: &LastFmSession, limit: u32) -> Result<Vec<RecentTrack>> {
    let mut params = BTreeMap::new();
    params.insert("api_key".into(), session.api_key.clone());
    params.insert("method".into(), "user.getRecentTracks".into());
    params.insert("user".into(), session.username.clone());
    params.insert("limit".into(), limit.clamp(1, 200).to_string());

    let body = signed_get(params, &session.api_secret).await?;
    check_lastfm_error(&body)?;

    let mut out = Vec::new();
    if let Some(arr) = body
        .get("recenttracks")
        .and_then(|r| r.get("track"))
        .and_then(|t| t.as_array())
    {
        for item in arr {
            let track_name = item
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            let artist_name = item
                .get("artist")
                .and_then(|a| a.get("#text").or_else(|| a.get("name")))
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            let album_name = item
                .get("album")
                .and_then(|a| a.get("#text"))
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            let now_playing = item
                .get("@attr")
                .and_then(|a| a.get("nowplaying"))
                .and_then(|v| v.as_str())
                .map(|s| s == "true")
                .unwrap_or(false);
            let timestamp = item
                .get("date")
                .and_then(|d| d.get("uts"))
                .and_then(|v| v.as_str())
                .and_then(|s| s.parse::<u64>().ok());

            if !track_name.is_empty() {
                out.push(RecentTrack {
                    artist: artist_name,
                    track: track_name,
                    album: album_name,
                    now_playing,
                    timestamp,
                });
            }
        }
    }

    Ok(out)
}

/// Normalize `(artist, title)` into a canonical lookup key for matching TIDAL tracks
/// against Last.fm loved tracks.
pub fn normalize_track_key(artist: &str, title: &str) -> (String, String) {
    fn clean(s: &str) -> String {
        s.to_lowercase()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    }
    let primary = artist.split(',').next().unwrap_or(artist);
    (clean(primary), clean(title))
}

// ============================================================================
// Real-Time Playback Scrobble Tracker
// ============================================================================

/// Tracks real accumulated listening time for the currently playing track
/// and fires a scrobble once per playback according to Last.fm's official rules:
/// - Track duration must be at least 30 seconds.
/// - Must be played for at least half its duration OR 4 minutes, whichever comes first.
/// - Paused time is excluded, and seeking does not artificially advance listening time.
#[derive(Debug, Clone)]
pub struct ScrobbleTracker {
    pub track: QueueItem,
    pub started_at_unix: u64,
    pub played_secs: f64,
    pub scrobbled: bool,
    last_tick: Option<Instant>,
}

impl ScrobbleTracker {
    pub fn new(track: QueueItem) -> Self {
        let now_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        Self::new_at(track, now_unix, Instant::now())
    }

    pub fn new_at(track: QueueItem, started_at_unix: u64, now: Instant) -> Self {
        Self {
            track,
            started_at_unix,
            played_secs: 0.0,
            scrobbled: false,
            last_tick: Some(now),
        }
    }

    /// Required listening time in seconds, or `None` if the track is too short (< 30s).
    pub fn threshold_secs(duration_secs: u32) -> Option<f64> {
        if duration_secs < MIN_SCROBBLE_DURATION_SECS {
            return None;
        }
        Some(((duration_secs as f64) * 0.5).min(MAX_SCROBBLE_THRESHOLD_SECS))
    }

    /// Pause listening accumulation (e.g. while paused or buffering).
    pub fn pause(&mut self) {
        self.last_tick = None;
    }

    /// Record elapsed wall time while actively playing.
    /// Returns `Some(PendingScrobble)` once when the scrobble threshold is reached.
    pub fn tick_playing(&mut self, now: Instant) -> Option<PendingScrobble> {
        if let Some(prev) = self.last_tick {
            let delta = now.saturating_duration_since(prev).as_secs_f64();
            // Clamp per-tick delta to prevent system sleep/suspend jumps from falsely scrobbling.
            self.played_secs += delta.min(2.0);
        }
        self.last_tick = Some(now);
        self.try_emit_scrobble()
    }

    /// Final check right as a track reaches natural completion.
    pub fn on_track_finished(&mut self, now: Instant) -> Option<PendingScrobble> {
        self.tick_playing(now)
    }

    fn try_emit_scrobble(&mut self) -> Option<PendingScrobble> {
        if self.scrobbled {
            return None;
        }
        let threshold = Self::threshold_secs(self.track.duration)?;
        if self.played_secs >= threshold {
            self.scrobbled = true;
            return Some(PendingScrobble {
                artist: primary_artist(&self.track.artist),
                track: self.track.title.clone(),
                album: self.track.album.clone(),
                duration: self.track.duration,
                timestamp: self.started_at_unix,
            });
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn sample_track(duration: u32) -> QueueItem {
        QueueItem {
            track_id: 16025251,
            title: "Windowlicker".into(),
            artist: "Aphex Twin".into(),
            album: "Windowlicker EP".into(),
            duration,
        }
    }

    #[test]
    fn computes_official_lastfm_md5_signature() {
        let mut params = BTreeMap::new();
        params.insert("method".into(), "auth.getSession".into());
        params.insert("api_key".into(), "mykey".into());
        params.insert("token".into(), "mytoken".into());
        // `format` and `callback` must be ignored in signature calculation.
        params.insert("format".into(), "json".into());
        params.insert("callback".into(), "cb".into());

        // Concatenated string: "api_keymykeymethodauth.getSessiontokenmytokenmysecret"
        let expected = format!(
            "{:x}",
            Md5::digest(b"api_keymykeymethodauth.getSessiontokenmytokenmysecret")
        );
        assert_eq!(api_signature(&params, "mysecret"), expected);
    }

    #[test]
    fn builds_indexed_scrobble_batch_params() {
        let session = LastFmSession {
            username: "tester".into(),
            session_key: "sk123".into(),
            api_key: "k123".into(),
            api_secret: "s123".into(),
            enabled: true,
            sync_loved: true,
        };
        let batch = vec![
            PendingScrobble {
                artist: "Aphex Twin".into(),
                track: "Xtal".into(),
                album: "Selected Ambient Works 85-92".into(),
                duration: 294,
                timestamp: 1_700_000_000,
            },
            PendingScrobble {
                artist: "Boards of Canada".into(),
                track: "Roygbiv".into(),
                album: "".into(),
                duration: 151,
                timestamp: 1_700_000_300,
            },
        ];
        let params = build_scrobble_params(&session, &batch);
        assert_eq!(params.get("method").map(String::as_str), Some("track.scrobble"));
        assert_eq!(params.get("artist[0]").map(String::as_str), Some("Aphex Twin"));
        assert_eq!(params.get("track[0]").map(String::as_str), Some("Xtal"));
        assert_eq!(params.get("album[0]").map(String::as_str), Some("Selected Ambient Works 85-92"));
        assert_eq!(params.get("timestamp[0]").map(String::as_str), Some("1700000000"));
        assert_eq!(params.get("artist[1]").map(String::as_str), Some("Boards of Canada"));
        assert!(!params.contains_key("album[1]"));
    }

    #[test]
    fn scrobble_tracker_respects_30s_minimum_and_half_or_4min_cap() {
        assert_eq!(ScrobbleTracker::threshold_secs(29), None);
        assert_eq!(ScrobbleTracker::threshold_secs(30), Some(15.0));
        assert_eq!(ScrobbleTracker::threshold_secs(200), Some(100.0));
        assert_eq!(ScrobbleTracker::threshold_secs(600), Some(240.0));

        // Track under 30s never scrobbles.
        let t0 = Instant::now();
        let mut short = ScrobbleTracker::new_at(sample_track(25), 1000, t0);
        for step in 1..=30 {
            assert!(short.tick_playing(t0 + Duration::from_secs(step)).is_none());
        }

        // 200s track scrobbles at 100s, and only once, ignoring paused time.
        let mut tracker = ScrobbleTracker::new_at(sample_track(200), 1_700_000_000, t0);
        let mut cursor = t0;
        for _ in 0..50 {
            cursor += Duration::from_secs(1);
            assert!(tracker.tick_playing(cursor).is_none());
        }
        // Pause for 120 seconds — must not advance played_secs.
        tracker.pause();
        cursor += Duration::from_secs(120);
        assert!(tracker.tick_playing(cursor).is_none());
        assert!((tracker.played_secs - 50.0).abs() < 0.01);

        // Resume for 49 more seconds (99s total) -> still not scrobbled.
        for _ in 0..49 {
            cursor += Duration::from_secs(1);
            assert!(tracker.tick_playing(cursor).is_none());
        }
        // 100th second triggers exactly one scrobble.
        cursor += Duration::from_secs(1);
        let emitted = tracker.tick_playing(cursor).expect("should scrobble at 100s");
        assert_eq!(emitted.track, "Windowlicker");
        assert_eq!(emitted.artist, "Aphex Twin");
        assert_eq!(emitted.timestamp, 1_700_000_000);

        // Subsequent ticks never emit a second scrobble.
        cursor += Duration::from_secs(1);
        assert!(tracker.tick_playing(cursor).is_none());
    }

    #[test]
    fn normalizes_track_keys_consistently() {
        assert_eq!(
            normalize_track_key("Aphex Twin, Guest Artist", "  Windowlicker  "),
            ("aphex twin".into(), "windowlicker".into())
        );
    }
}
