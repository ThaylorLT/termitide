use crate::api::{self, PlaylistOrigin};
use crate::config::Config;
use crate::lyrics;
use crate::output::{artists_line, fmt_duration};
use crate::player::{
    self,
    ipc::{self, PlayerClient},
};
use anyhow::{Context, Result};
use qrcode::{Color as QrColor, QrCode};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::net::UdpSocket;
use std::sync::Arc;
use tidalrs::{AudioQuality, ResourceType, SearchQuery};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{oneshot, RwLock};

pub const DEFAULT_REMOTE_PORT: u16 = 8742;
const REMOTE_UI_HTML: &str = include_str!("remote_ui.html");

#[derive(Debug, Clone)]
pub struct RemoteServerInfo {
    pub url: String,
    pub lan_ip: String,
    pub port: u16,
    pub token: String,
    pub qr_lines: Vec<String>,
}

pub struct RemoteHandle {
    pub info: RemoteServerInfo,
    shutdown_tx: Option<oneshot::Sender<()>>,
}

impl RemoteHandle {
    pub fn stop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
}

impl Drop for RemoteHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

struct RemoteState {
    config: Config,
    quality: AudioQuality,
    token: Option<String>,
    liked_ids: RwLock<Option<HashSet<u64>>>,
}

/// Detect the machine's active LAN IPv4 address without sending any network packets.
pub fn detect_lan_ip() -> String {
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("8.8.8.8:80").is_ok() {
            if let Ok(addr) = sock.local_addr() {
                if !addr.ip().is_loopback() {
                    return addr.ip().to_string();
                }
            }
        }
    }
    "127.0.0.1".to_string()
}

/// Generate a URL-safe alphanumeric pairing token.
pub fn generate_token() -> String {
    const CHARS: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789abcdefghjkmnpqrstuvwxyz";
    (0..12)
        .map(|_| CHARS[fastrand::usize(..CHARS.len())] as char)
        .collect()
}

/// Render a compact Unicode half-block QR code (`▀`, `▄`, `█`, ` `) with quiet zone.
/// Designed for dark terminals (white quiet zone / background, black modules) using inverted
/// blocks so phone cameras scan it reliably in both dark and light terminal themes.
pub fn render_qr_lines(data: &str) -> Result<Vec<String>> {
    let code = QrCode::new(data.as_bytes()).context("encoding QR code")?;
    let width = code.width();
    let colors = code.to_colors();
    let quiet = 1isize;
    let total = width as isize + quiet * 2;

    let is_light = |x: isize, y: isize| -> bool {
        if x < quiet || y < quiet || x >= quiet + width as isize || y >= quiet + width as isize {
            return true; // quiet zone is light
        }
        let ux = (x - quiet) as usize;
        let uy = (y - quiet) as usize;
        colors[uy * width + ux] == QrColor::Light
    };

    let mut lines = Vec::new();
    let mut y = 0isize;
    while y < total {
        let mut row = String::with_capacity(total as usize * 3);
        for x in 0..total {
            let top_light = is_light(x, y);
            let bot_light = if y + 1 < total {
                is_light(x, y + 1)
            } else {
                true
            };
            let ch = match (top_light, bot_light) {
                (true, true) => '█',
                (true, false) => '▀',
                (false, true) => '▄',
                (false, false) => ' ',
            };
            row.push(ch);
        }
        lines.push(row);
        y += 2;
    }
    Ok(lines)
}

/// Start the Phone Web Remote HTTP server in a background tokio task and return a `RemoteHandle`.
pub async fn start_background(
    config: Config,
    quality: AudioQuality,
    bind: &str,
    port: u16,
    no_auth: bool,
) -> Result<RemoteHandle> {
    let listener = TcpListener::bind((bind, port))
        .await
        .with_context(|| format!("binding Phone Remote server on {bind}:{port}"))?;
    let actual_port = listener.local_addr()?.port();
    let lan_ip = if bind != "0.0.0.0" && bind != "::" {
        bind.to_string()
    } else {
        detect_lan_ip()
    };

    let token = if no_auth {
        String::new()
    } else {
        generate_token()
    };
    let url = if token.is_empty() {
        format!("http://{lan_ip}:{actual_port}/")
    } else {
        format!("http://{lan_ip}:{actual_port}/?token={token}")
    };
    let qr_lines = render_qr_lines(&url)?;

    let state = Arc::new(RemoteState {
        config,
        quality,
        token: (!token.is_empty()).then_some(token.clone()),
        liked_ids: RwLock::new(None),
    });

    // Warm up favorite track IDs in the background so the heart button reflects liked state.
    {
        let st = Arc::clone(&state);
        tokio::spawn(async move {
            if let Ok(client) = api::authenticated_client(&st.config) {
                if let Ok(ids) = api::fetch_favorite_track_ids(&st.config, &client).await {
                    *st.liked_ids.write().await = Some(ids);
                }
            }
        });
    }

    let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = &mut shutdown_rx => break,
                accepted = listener.accept() => {
                    let Ok((stream, _)) = accepted else { continue };
                    let st = Arc::clone(&state);
                    tokio::spawn(async move {
                        let _ = handle_http_connection(stream, st).await;
                    });
                }
            }
        }
    });

    Ok(RemoteHandle {
        info: RemoteServerInfo {
            url,
            lan_ip,
            port: actual_port,
            token,
            qr_lines,
        },
        shutdown_tx: Some(shutdown_tx),
    })
}

/// Run the Phone Remote server in foreground CLI mode (`termitide remote`), printing the QR code.
pub async fn run_cli(
    config: Config,
    quality: AudioQuality,
    bind: &str,
    port: u16,
    no_auth: bool,
) -> Result<()> {
    let mut handle = start_background(config, quality, bind, port, no_auth).await?;

    println!("◆ Termitide Phone Remote");
    println!("Scan this QR code with your phone (same Wi-Fi network):\n");
    for line in &handle.info.qr_lines {
        println!("  {line}");
    }
    println!();
    println!("URL:   {}", handle.info.url);
    if !handle.info.token.is_empty() {
        println!("Token: {}", handle.info.token);
    }
    println!("\nPress Ctrl+C to stop the Phone Remote server.");

    tokio::signal::ctrl_c().await?;
    handle.stop();
    println!("\nPhone Remote server stopped.");
    Ok(())
}

// ============================================================================
// Minimal Async HTTP/1.1 Server
// ============================================================================

async fn handle_http_connection(mut stream: TcpStream, state: Arc<RemoteState>) -> Result<()> {
    let mut buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 2048];
    let header_end = loop {
        let n = stream.read(&mut tmp).await?;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = find_subsequence(&buf, b"\r\n\r\n") {
            break pos + 4;
        }
        if buf.len() > 64 * 1024 {
            write_http(&mut stream, 413, "application/json", b"{\"error\":\"too large\"}").await?;
            return Ok(());
        }
    };

    let header_str = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let mut lines = header_str.lines();
    let Some(request_line) = lines.next() else {
        return Ok(());
    };
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("GET");
    let raw_target = parts.next().unwrap_or("/");

    let mut headers = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    let content_len: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
        .min(256 * 1024);

    while buf.len() < header_end + content_len {
        let n = stream.read(&mut tmp).await?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&tmp[..n]);
    }
    let body = &buf[header_end..(header_end + content_len).min(buf.len())];

    let (path, query_str) = raw_target
        .split_once('?')
        .unwrap_or((raw_target, ""));
    let query_params = parse_query_string(query_str);

    // Serve main HTML UI without requiring header auth (token is embedded in URL query).
    if method == "GET" && (path == "/" || path == "/index.html") {
        write_http(
            &mut stream,
            200,
            "text/html; charset=utf-8",
            REMOTE_UI_HTML.as_bytes(),
        )
        .await?;
        return Ok(());
    }

    // Authenticate all `/api/*` requests.
    if let Some(expected) = &state.token {
        let provided = headers
            .get("x-remote-token")
            .map(String::as_str)
            .or_else(|| query_params.get("token").map(String::as_str))
            .unwrap_or("");
        if provided != expected {
            write_json(&mut stream, 401, &json!({ "error": "unauthorized" })).await?;
            return Ok(());
        }
    }

    match (method, path) {
        ("GET", "/api/status") => {
            let snap = tokio::task::spawn_blocking(ipc::poll_snapshot)
                .await
                .unwrap_or_default();
            let current = snap.current_track().cloned();
            let next = snap.next_track().cloned();
            let liked = if let Some(cur) = &current {
                state
                    .liked_ids
                    .read()
                    .await
                    .as_ref()
                    .is_some_and(|set| set.contains(&cur.track_id))
            } else {
                false
            };
            write_json(
                &mut stream,
                200,
                &json!({
                    "running": snap.running,
                    "paused": snap.paused,
                    "buffering": snap.buffering,
                    "position_secs": snap.position_secs,
                    "duration_secs": snap.effective_duration(),
                    "volume": snap.volume,
                    "shuffle": snap.shuffle,
                    "queue_index": snap.queue_index,
                    "queue": snap.queue,
                    "current": current,
                    "next": next,
                    "liked": liked,
                }),
            )
            .await?;
        }
        ("POST", "/api/control") => {
            let res = handle_control(body).await;
            send_api_result(&mut stream, res).await?;
        }
        ("POST", "/api/like") => {
            let res = handle_like(body, &state).await;
            send_api_result(&mut stream, res).await?;
        }
        ("POST", "/api/radio") => {
            let res = handle_radio(body, &state).await;
            send_api_result(&mut stream, res).await?;
        }
        ("GET", "/api/search") => {
            let q = query_params.get("q").cloned().unwrap_or_default();
            let kind = query_params
                .get("kind")
                .cloned()
                .unwrap_or_else(|| "track".to_string());
            let res = handle_search(&q, &kind, &state).await;
            send_api_result(&mut stream, res).await?;
        }
        ("POST", "/api/play") => {
            let res = handle_play(body, &state).await;
            send_api_result(&mut stream, res).await?;
        }
        ("GET", "/api/lyrics") => {
            let res = handle_lyrics(&state).await;
            send_api_result(&mut stream, res).await?;
        }
        _ => {
            write_json(&mut stream, 404, &json!({ "error": "not found" })).await?;
        }
    }

    Ok(())
}

#[derive(Deserialize)]
struct ControlReq {
    action: String,
    #[serde(default)]
    position: Option<f64>,
    #[serde(default)]
    level: Option<u8>,
    #[serde(default)]
    index: Option<usize>,
}

async fn handle_control(body: &[u8]) -> Result<Value> {
    let req: ControlReq = serde_json::from_slice(body).context("invalid control payload")?;
    tokio::task::spawn_blocking(move || -> Result<Value> {
        let mut client = PlayerClient::connect()?;
        match req.action.as_str() {
            "toggle" => {
                let paused = client.toggle()?;
                Ok(json!({ "ok": true, "paused": paused }))
            }
            "pause" => {
                client.pause()?;
                Ok(json!({ "ok": true }))
            }
            "resume" => {
                client.resume()?;
                Ok(json!({ "ok": true }))
            }
            "next" => {
                client.next()?;
                Ok(json!({ "ok": true }))
            }
            "prev" => {
                client.prev()?;
                Ok(json!({ "ok": true }))
            }
            "stop" => {
                client.quit();
                Ok(json!({ "ok": true }))
            }
            "shuffle" => {
                let active = client.set_shuffle(None)?;
                Ok(json!({ "ok": true, "shuffle": active }))
            }
            "seek" => {
                let pos = req.position.unwrap_or(0.0).max(0.0);
                client.seek_absolute(pos)?;
                Ok(json!({ "ok": true }))
            }
            "volume" => {
                let lvl = req.level.unwrap_or(100).min(100);
                client.set_volume(lvl)?;
                Ok(json!({ "ok": true }))
            }
            "jump" => {
                let idx = req.index.unwrap_or(0);
                client.jump_to(idx)?;
                Ok(json!({ "ok": true }))
            }
            other => anyhow::bail!("unknown control action: {other}"),
        }
    })
    .await
    .context("control task failed")?
}

#[derive(Deserialize)]
struct LikeReq {
    track_id: u64,
}

async fn handle_like(body: &[u8], state: &RemoteState) -> Result<Value> {
    let req: LikeReq = serde_json::from_slice(body).context("invalid like payload")?;
    let client = api::authenticated_client(&state.config)?;
    let currently_liked = {
        let mut guard = state.liked_ids.write().await;
        if guard.is_none() {
            if let Ok(ids) = api::fetch_favorite_track_ids(&state.config, &client).await {
                *guard = Some(ids);
            }
        }
        guard
            .as_ref()
            .is_some_and(|set| set.contains(&req.track_id))
    };

    let now_liked = !currently_liked;
    if now_liked {
        client
            .add_favorite_track(req.track_id)
            .await
            .context("adding favorite track")?;
    } else {
        client
            .remove_favorite_track(req.track_id)
            .await
            .context("removing favorite track")?;
    }

    if let Some(set) = state.liked_ids.write().await.as_mut() {
        if now_liked {
            set.insert(req.track_id);
        } else {
            set.remove(&req.track_id);
        }
    }

    Ok(json!({ "ok": true, "liked": now_liked }))
}

#[derive(Deserialize)]
struct RadioReq {
    track_id: u64,
}

async fn handle_radio(body: &[u8], state: &RemoteState) -> Result<Value> {
    let req: RadioReq = serde_json::from_slice(body).context("invalid radio payload")?;
    let client = api::authenticated_client(&state.config)?;
    let tracks = api::fetch_track_radio(&state.config, &client, req.track_id, 50).await?;
    let quality = state.quality;
    let count = tokio::task::spawn_blocking(move || player::play_tracks(&tracks, quality, 0, None))
        .await
        .context("radio playback task failed")??
        .len();
    Ok(json!({ "ok": true, "message": format!("Track Radio started ({count} tracks)") }))
}

async fn handle_search(query: &str, kind: &str, state: &RemoteState) -> Result<Value> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Ok(json!({ "items": [] }));
    }
    let client = api::authenticated_client(&state.config)?;

    let items: Vec<Value> = match kind {
        "playlist_user" | "playlist_tidal" => {
            let origin = if kind == "playlist_user" {
                PlaylistOrigin::User
            } else {
                PlaylistOrigin::Tidal
            };
            let playlists =
                api::search_playlists(&state.config, &client, trimmed, origin, 20).await?;
            playlists
                .into_iter()
                .map(|p| {
                    json!({
                        "kind": "playlist",
                        "id": p.uuid,
                        "title": p.title,
                        "subtitle": format!(
                            "{} · {} tracks · {}",
                            api::playlist_origin_label(&p),
                            p.number_of_tracks,
                            fmt_duration(p.duration)
                        )
                    })
                })
                .collect()
        }
        "album" => {
            let mut sq = SearchQuery::new(trimmed);
            sq.limit = Some(20);
            sq.search_types = Some(vec![ResourceType::Album]);
            let res = client.search(sq).await.context("searching albums")?;
            res.albums
                .items
                .into_iter()
                .map(|a| {
                    json!({
                        "kind": "album",
                        "id": a.id,
                        "title": a.title,
                        "subtitle": format!(
                            "{} · {} ({} tracks)",
                            artists_line(&a.artists),
                            api::album_type_label(a.album_type),
                            a.number_of_tracks
                        )
                    })
                })
                .collect()
        }
        _ => {
            let mut sq = SearchQuery::new(trimmed);
            sq.limit = Some(20);
            sq.search_types = Some(vec![ResourceType::Track]);
            let res = client.search(sq).await.context("searching tracks")?;
            res.tracks
                .items
                .into_iter()
                .map(|t| {
                    json!({
                        "kind": "track",
                        "id": t.id,
                        "title": t.title,
                        "subtitle": format!(
                            "{} · {} [{}]",
                            artists_line(&t.artists),
                            t.album.title,
                            fmt_duration(t.duration)
                        )
                    })
                })
                .collect()
        }
    };

    Ok(json!({ "items": items }))
}

#[derive(Deserialize)]
struct PlayReq {
    kind: String,
    id: String,
    #[serde(default)]
    append: bool,
}

async fn handle_play(body: &[u8], state: &RemoteState) -> Result<Value> {
    let req: PlayReq = serde_json::from_slice(body).context("invalid play payload")?;
    let client = api::authenticated_client(&state.config)?;
    let tracks = match req.kind.as_str() {
        "album" => {
            let id: u64 = req.id.parse().context("invalid album ID")?;
            client
                .album_tracks(id, Some(0), Some(player::MAX_QUEUE as u32))
                .await
                .context("fetching album tracks")?
                .items
        }
        "playlist" => client
            .playlist_tracks(&req.id, Some(0), Some(player::MAX_QUEUE as u32))
            .await
            .context("fetching playlist tracks")?
            .items,
        _ => {
            let id: u64 = req.id.parse().context("invalid track ID")?;
            vec![client.track(id).await.context("fetching track")?]
        }
    };

    let quality = state.quality;
    let append = req.append;
    let count = tokio::task::spawn_blocking(move || {
        if append {
            player::append_tracks(&tracks, quality)
        } else {
            player::play_tracks(&tracks, quality, 0, None)
        }
    })
    .await
    .context("playback task failed")??
    .len();

    let msg = if append {
        format!("Queued {count} track(s)")
    } else {
        format!("Playing {count} track(s)")
    };
    Ok(json!({ "ok": true, "message": msg }))
}

async fn handle_lyrics(state: &RemoteState) -> Result<Value> {
    let snap = tokio::task::spawn_blocking(ipc::poll_snapshot)
        .await
        .unwrap_or_default();
    let Some(track) = snap.current_track().cloned() else {
        return Ok(json!({ "synced": [], "plain": [] }));
    };
    let data = lyrics::fetch_lyrics(
        &state.config,
        track.track_id,
        &track.title,
        &track.artist,
        track.duration,
    )
    .await?;
    match data {
        Some(l) => Ok(json!({
            "provider": l.provider,
            "synced": l.synced.into_iter().map(|s| json!({
                "time_secs": s.time_secs,
                "text": s.text,
            })).collect::<Vec<_>>(),
            "plain": l.plain,
        })),
        None => Ok(json!({ "synced": [], "plain": [] })),
    }
}

async fn send_api_result(stream: &mut TcpStream, res: Result<Value>) -> Result<()> {
    match res {
        Ok(val) => write_json(stream, 200, &val).await,
        Err(e) => write_json(stream, 400, &json!({ "error": format!("{e:#}") })).await,
    }
}

async fn write_json(stream: &mut TcpStream, status: u16, value: &Value) -> Result<()> {
    let body = serde_json::to_vec(value)?;
    write_http(stream, status, "application/json; charset=utf-8", &body).await
}

async fn write_http(
    stream: &mut TcpStream,
    status: u16,
    content_type: &str,
    body: &[u8],
) -> Result<()> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        413 => "Payload Too Large",
        _ => "Error",
    };
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         Cache-Control: no-store\r\n\
         Connection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes()).await?;
    stream.write_all(body).await?;
    stream.flush().await?;
    Ok(())
}

fn find_subsequence(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

pub fn parse_query_string(query: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        map.insert(percent_decode(k), percent_decode(v));
    }
    map
}

fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                    out.push((hi << 4) | lo);
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_scannable_unicode_qr_code() {
        let lines = render_qr_lines("http://192.168.1.42:8742/?token=ABC123").unwrap();
        assert!(lines.len() >= 10);
        // Every row should have uniform character count
        let first_len = lines[0].chars().count();
        assert!(first_len >= 20);
        assert!(lines.iter().all(|l| l.chars().count() == first_len));
    }

    #[test]
    fn parses_query_string_and_percent_decodes() {
        let map = parse_query_string("q=aphex+twin%20xtal&kind=track&token=abc%21123");
        assert_eq!(map.get("q").map(String::as_str), Some("aphex twin xtal"));
        assert_eq!(map.get("kind").map(String::as_str), Some("track"));
        assert_eq!(map.get("token").map(String::as_str), Some("abc!123"));
    }

    #[test]
    fn generates_pairing_token() {
        let t1 = generate_token();
        assert_eq!(t1.len(), 12);
        assert!(t1.chars().all(|c| c.is_ascii_alphanumeric()));
    }
}
