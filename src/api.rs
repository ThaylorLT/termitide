use crate::{auth, config::Config, error::CliError};
use anyhow::{bail, Context, Result};
use serde::Deserialize;
use std::collections::HashSet;
use tidalrs::TidalClient;

const TIDAL_API_BASE: &str = "https://api.tidal.com/v1";

/// Client for endpoints that require a logged-in user.
pub fn authenticated_client(config: &Config) -> Result<TidalClient> {
    let stored = auth::load()?.ok_or(CliError::AuthRequired)?;
    Ok(base_client(config).with_authz(stored.authz()))
}

/// Client for the auth flow itself (no stored session required).
pub fn unauthenticated_client(config: &Config) -> TidalClient {
    base_client(config)
}

fn base_client(config: &Config) -> TidalClient {
    TidalClient::new(config.client_id()).with_authz_refresh_callback(|new_authz| {
        if let Err(e) = auth::save_refreshed(&new_authz) {
            eprintln!("warning: failed to persist refreshed TIDAL tokens: {e:#}");
        }
    })
}

pub fn http_client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .user_agent(concat!("termitide/", env!("CARGO_PKG_VERSION")))
        .build()
        .context("creating HTTP client")
}

#[derive(Debug, Deserialize)]
struct FavoriteIdsResponse {
    #[serde(rename = "TRACK", default)]
    tracks: Vec<serde_json::Value>,
}

/// Lenient representation of TIDAL's `/tracks/{id}/playbackinfopostpaywall` response.
/// Unlike `tidalrs::TrackDashPlaybackInfo`, optional fields like `bitDepth`, `sampleRate`,
/// `albumPeakAmplitude`, or `audioQuality` casing differences will never fail deserialization.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackInfo {
    #[serde(default)]
    pub audio_quality: Option<String>,
    #[serde(default)]
    pub bit_depth: Option<u32>,
    #[serde(default)]
    pub sample_rate: Option<u32>,
    pub manifest_mime_type: String,
    pub manifest: String,
}

impl PlaybackInfo {
    /// Parse the actual quality tier returned by TIDAL (which may be lower than requested).
    pub fn quality_tier(&self) -> Option<tidalrs::AudioQuality> {
        let q = self.audio_quality.as_deref()?.trim().to_ascii_uppercase();
        match q.as_str() {
            "HI_RES_LOSSLESS" | "HIRES_LOSSLESS" => Some(tidalrs::AudioQuality::HiResLossless),
            "LOSSLESS" => Some(tidalrs::AudioQuality::Lossless),
            "HIGH" => Some(tidalrs::AudioQuality::High),
            "LOW" => Some(tidalrs::AudioQuality::Low),
            _ => None,
        }
    }

    /// Decode the base64-encoded manifest (MPEG-DASH XML or BTS JSON) to UTF-8.
    pub fn unpack_manifest(&self) -> Result<String> {
        let raw = decode_base64(&self.manifest)?;
        String::from_utf8(raw).context("playback manifest is not valid UTF-8")
    }
}

/// Minimal pure-Rust standard base64 decoder (ignores ASCII whitespace, handles `=` padding).
pub fn decode_base64(input: &str) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf: u32 = 0;
    let mut bits: u8 = 0;

    for b in input.bytes() {
        if b.is_ascii_whitespace() || b == b'=' {
            continue;
        }
        let val: u32 = match b {
            b'A'..=b'Z' => (b - b'A') as u32,
            b'a'..=b'z' => (b - b'a' + 26) as u32,
            b'0'..=b'9' => (b - b'0' + 52) as u32,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            other => bail!("invalid base64 byte: 0x{other:02x}"),
        };
        buf = (buf << 6) | val;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    Ok(out)
}

/// Fetch playback manifest (MPEG-DASH HiRes FLAC or BTS FLAC/AAC) directly from TIDAL's
/// `/tracks/{id}/playbackinfopostpaywall` endpoint using lenient JSON parsing and automatic
/// 401 token refresh retry.
pub async fn fetch_playback_info(
    config: &Config,
    client: &TidalClient,
    track_id: u64,
    quality: tidalrs::AudioQuality,
) -> Result<PlaybackInfo> {
    let quality_str = match quality {
        tidalrs::AudioQuality::HiResLossless => "HI_RES_LOSSLESS",
        tidalrs::AudioQuality::Lossless => "LOSSLESS",
        tidalrs::AudioQuality::High => "HIGH",
        tidalrs::AudioQuality::Low => "LOW",
    };

    let http = http_client()?;

    for attempt in 0..2 {
        let stored = auth::load()?.ok_or(CliError::AuthRequired)?;
        let cc = stored.country_code.as_deref().unwrap_or("US");
        let url = format!(
            "{TIDAL_API_BASE}/tracks/{track_id}/playbackinfopostpaywall\
             ?audioquality={quality_str}&playbackmode=STREAM&assetpresentation=FULL&countryCode={cc}"
        );

        let resp = http
            .get(&url)
            .bearer_auth(&stored.access_token)
            .header("x-tidal-token", config.client_id())
            .send()
            .await
            .with_context(|| format!("requesting playbackinfo ({quality_str}) for track {track_id}"))?;

        if resp.status() == reqwest::StatusCode::UNAUTHORIZED && attempt == 0 {
            // Trigger tidalrs's built-in OAuth refresh callback and retry with the new token.
            let _ = client.track(track_id).await;
            continue;
        }

        let status = resp.status();
        let body = resp
            .text()
            .await
            .context("reading playbackinfo response body")?;
        if !status.is_success() {
            bail!("TIDAL playbackinfo ({quality_str}) returned HTTP {status}: {body}");
        }

        let info: PlaybackInfo = serde_json::from_str(&body)
            .with_context(|| format!("parsing TIDAL playbackinfo ({quality_str}) JSON"))?;
        return Ok(info);
    }

    bail!("TIDAL playbackinfo ({quality_str}) unauthorized after token refresh")
}

/// Fetch the full set of track IDs currently in the user's Liked Songs.
/// Uses TIDAL's lightweight `/favorites/ids` endpoint first and falls back to
/// `tidalrs::TidalClient::favorite_tracks` if needed.
pub async fn fetch_favorite_track_ids(
    config: &Config,
    client: &TidalClient,
) -> Result<HashSet<u64>> {
    if let Ok(Some(stored)) = auth::load() {
        let cc = stored.country_code.as_deref().unwrap_or("US");
        let url = format!(
            "{TIDAL_API_BASE}/users/{}/favorites/ids?countryCode={cc}",
            stored.user_id
        );
        if let Ok(http) = http_client() {
            if let Ok(resp) = http
                .get(&url)
                .bearer_auth(&stored.access_token)
                .header("x-tidal-token", config.client_id())
                .send()
                .await
            {
                if resp.status().is_success() {
                    if let Ok(parsed) = resp.json::<FavoriteIdsResponse>().await {
                        let mut set = HashSet::with_capacity(parsed.tracks.len());
                        for v in parsed.tracks {
                            if let Some(n) = v.as_u64() {
                                set.insert(n);
                            } else if let Some(s) = v.as_str() {
                                if let Ok(n) = s.parse::<u64>() {
                                    set.insert(n);
                                }
                            }
                        }
                        return Ok(set);
                    }
                }
            }
        }
    }

    // Fallback: paginate favorite_tracks via tidalrs (handles token refresh automatically).
    let tracks = fetch_all_favorite_tracks(client).await?;
    Ok(tracks.into_iter().map(|t| t.id).collect())
}

/// Fetch all of the user's Liked Songs by paginating TIDAL's `/favorites/tracks`
/// endpoint until `offset >= totalNumberOfItems` (instead of stopping at the first
/// page of ~96-100 tracks).
pub async fn fetch_all_favorite_tracks(client: &TidalClient) -> Result<Vec<tidalrs::Track>> {
    const PAGE_SIZE: u32 = 100;
    const MAX_SAFETY_OFFSET: u32 = 50_000;

    let mut all = Vec::new();
    let mut seen = HashSet::new();
    let mut offset = 0u32;
    let mut consecutive_empty = 0u8;

    loop {
        let page = client
            .favorite_tracks(Some(offset), Some(PAGE_SIZE), None, None)
            .await
            .context("fetching favorite tracks")?;
        let raw_count = page.items.len();
        for fav in page.items {
            if seen.insert(fav.item.id) {
                all.push(fav.item);
            }
        }

        if raw_count == 0 {
            consecutive_empty += 1;
            if consecutive_empty >= 2 {
                break;
            }
        } else {
            consecutive_empty = 0;
        }

        offset = offset.saturating_add(PAGE_SIZE);
        if (offset as usize) >= page.total || offset >= MAX_SAFETY_OFFSET {
            break;
        }
    }

    Ok(all)
}

/// Update a playlist's title and/or description via TIDAL's v1 endpoint.
pub async fn edit_playlist(
    config: &Config,
    uuid: &str,
    title: &str,
    description: &str,
) -> Result<()> {
    let stored = auth::load()?.ok_or(CliError::AuthRequired)?;
    let cc = stored.country_code.as_deref().unwrap_or("US");
    let url = format!("{TIDAL_API_BASE}/playlists/{uuid}?countryCode={cc}");
    let http = http_client()?;
    let resp = http
        .post(&url)
        .bearer_auth(&stored.access_token)
        .header("x-tidal-token", config.client_id())
        .form(&[("title", title), ("description", description)])
        .send()
        .await
        .context("sending playlist update request")?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        bail!("failed to update playlist ({status}): {body}");
    }
    Ok(())
}

/// Delete a user-owned playlist via TIDAL's v1 endpoint.
pub async fn delete_playlist(config: &Config, uuid: &str) -> Result<()> {
    let stored = auth::load()?.ok_or(CliError::AuthRequired)?;
    let cc = stored.country_code.as_deref().unwrap_or("US");
    let url = format!("{TIDAL_API_BASE}/playlists/{uuid}?countryCode={cc}");
    let http = http_client()?;
    let resp = http
        .delete(&url)
        .bearer_auth(&stored.access_token)
        .header("x-tidal-token", config.client_id())
        .send()
        .await
        .context("sending playlist delete request")?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        bail!("failed to delete playlist ({status}): {body}");
    }
    Ok(())
}

// ============================================================================
// TIDAL Mixes & Radio (v1 REST API)
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
pub struct TidalMix {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub subtitle: String,
    #[serde(default)]
    pub mix_type: String,
}

async fn tidal_get_json_with_refresh(
    config: &Config,
    client: &TidalClient,
    path_and_query: &str,
) -> Result<serde_json::Value> {
    let http = http_client()?;
    let mut stored = auth::load()?.ok_or(CliError::AuthRequired)?;
    let mut refreshed = false;

    loop {
        let cc = stored.country_code.as_deref().unwrap_or("US");
        let sep = if path_and_query.contains('?') { '&' } else { '?' };
        let url = format!("{TIDAL_API_BASE}{path_and_query}{sep}countryCode={cc}");
        let resp = http
            .get(&url)
            .bearer_auth(&stored.access_token)
            .header("x-tidal-token", config.client_id())
            .send()
            .await
            .with_context(|| format!("requesting TIDAL endpoint {path_and_query}"))?;

        if resp.status().as_u16() == 401 && !refreshed {
            refreshed = true;
            // Trigger tidalrs's built-in refresh flow, which persists updated tokens via callback.
            let _ = client.favorite_tracks(Some(0), Some(1), None, None).await;
            if let Ok(Some(updated)) = auth::load() {
                stored = updated;
                continue;
            }
        }

        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            bail!("TIDAL API returned {status} for {path_and_query}: {body}");
        }

        return resp
            .json::<serde_json::Value>()
            .await
            .with_context(|| format!("parsing JSON from {path_and_query}"));
    }
}

async fn tidal_get_json_query_with_refresh(
    config: &Config,
    client: &TidalClient,
    path: &str,
    params: &[(&str, String)],
) -> Result<serde_json::Value> {
    let http = http_client()?;
    let mut stored = auth::load()?.ok_or(CliError::AuthRequired)?;
    let mut refreshed = false;

    loop {
        let cc = stored.country_code.as_deref().unwrap_or("US");
        let url = format!("{TIDAL_API_BASE}{path}");
        let mut all_params: Vec<(&str, String)> = params.to_vec();
        all_params.push(("countryCode", cc.to_string()));
        let resp = http
            .get(&url)
            .bearer_auth(&stored.access_token)
            .header("x-tidal-token", config.client_id())
            .query(&all_params)
            .send()
            .await
            .with_context(|| format!("requesting TIDAL endpoint {path}"))?;

        if resp.status().as_u16() == 401 && !refreshed {
            refreshed = true;
            let _ = client.favorite_tracks(Some(0), Some(1), None, None).await;
            if let Ok(Some(updated)) = auth::load() {
                stored = updated;
                continue;
            }
        }

        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            bail!("TIDAL API returned {status} for {path}: {body}");
        }

        return resp
            .json::<serde_json::Value>()
            .await
            .with_context(|| format!("parsing JSON from {path}"));
    }
}

/// Extract `TidalMix` entries from a TIDAL `/v1/pages/*` or `/v1/users/*/favorites/mixes` payload.
pub fn parse_mixes_from_json(root: &serde_json::Value) -> Vec<TidalMix> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    collect_mixes_recursive(root, &mut seen, &mut out);
    out
}

fn collect_mixes_recursive(
    val: &serde_json::Value,
    seen: &mut HashSet<String>,
    out: &mut Vec<TidalMix>,
) {
    match val {
        serde_json::Value::Object(map) => {
            // Direct mix object (has `id`, `title`, and either `mixType` or `subTitle` without `duration`)
            let has_mix_type = map.get("mixType").and_then(|v| v.as_str()).is_some();
            let is_mix_list_item = has_mix_type
                || (map.get("subTitle").and_then(|v| v.as_str()).is_some()
                    && map.get("duration").is_none()
                    && map.get("numberOfTracks").is_none());

            if is_mix_list_item {
                if let (Some(id), Some(title)) = (
                    map.get("id").and_then(|v| v.as_str()),
                    map.get("title").and_then(|v| v.as_str()),
                ) {
                    if !id.is_empty() && !title.is_empty() && seen.insert(id.to_string()) {
                        let subtitle = map
                            .get("subTitle")
                            .or_else(|| map.get("subtitle"))
                            .and_then(|v| v.as_str())
                            .unwrap_or_default()
                            .to_string();
                        let mix_type = map
                            .get("mixType")
                            .and_then(|v| v.as_str())
                            .unwrap_or("MIX")
                            .to_string();
                        out.push(TidalMix {
                            id: id.to_string(),
                            title: title.to_string(),
                            subtitle,
                            mix_type,
                        });
                    }
                }
            }
            for child in map.values() {
                collect_mixes_recursive(child, seen, out);
            }
        }
        serde_json::Value::Array(arr) => {
            for item in arr {
                collect_mixes_recursive(item, seen, out);
            }
        }
        _ => {}
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LenientAlbum {
    #[serde(default)]
    id: u64,
    #[serde(default)]
    title: String,
    #[serde(default)]
    cover: Option<String>,
    #[serde(default)]
    release_date: Option<String>,
    #[serde(default)]
    vibrant_color: Option<String>,
    #[serde(default)]
    video_cover: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LenientTrack {
    id: u64,
    #[serde(default)]
    track_number: u32,
    #[serde(default)]
    artists: Vec<tidalrs::ArtistSummary>,
    #[serde(default)]
    album: Option<LenientAlbum>,
    #[serde(default)]
    audio_quality: Option<tidalrs::AudioQuality>,
    #[serde(default)]
    duration: u32,
    #[serde(default)]
    explicit: bool,
    #[serde(default)]
    isrc: Option<String>,
    #[serde(default)]
    popularity: u32,
    title: String,
    #[serde(default, rename = "mediaMetadata")]
    media_metadata: Option<tidalrs::MediaMetadata>,
    #[serde(default)]
    copyright: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    bpm: Option<u32>,
    #[serde(default)]
    upload: Option<bool>,
}

fn try_parse_track(val: &serde_json::Value) -> Option<tidalrs::Track> {
    if let Ok(track) = serde_json::from_value::<tidalrs::Track>(val.clone()) {
        return (track.id != 0).then_some(track);
    }
    let raw: LenientTrack = serde_json::from_value(val.clone()).ok()?;
    if raw.id == 0 || raw.title.is_empty() {
        return None;
    }
    let album = raw
        .album
        .map(|a| tidalrs::AlbumSummary {
            id: a.id,
            title: a.title,
            cover: a.cover,
            release_date: a.release_date,
            vibrant_color: a.vibrant_color,
            video_cover: a.video_cover,
        })
        .unwrap_or(tidalrs::AlbumSummary {
            id: 0,
            title: String::new(),
            cover: None,
            release_date: None,
            vibrant_color: None,
            video_cover: None,
        });
    Some(tidalrs::Track {
        id: raw.id,
        track_number: raw.track_number,
        artists: raw.artists,
        album,
        audio_quality: raw.audio_quality.unwrap_or(tidalrs::AudioQuality::Lossless),
        duration: raw.duration,
        explicit: raw.explicit,
        isrc: raw.isrc,
        popularity: raw.popularity,
        title: raw.title,
        media_metadata: raw.media_metadata,
        copyright: raw.copyright,
        url: raw.url,
        bpm: raw.bpm,
        upload: raw.upload,
    })
}

/// Extract `tidalrs::Track` entries from a TIDAL `/v1/mixes/{id}/items`, `/v1/pages/mix`,
/// or `/v1/{tracks,artists}/{id}/radio` JSON payload.
pub fn parse_tracks_from_json(root: &serde_json::Value) -> Vec<tidalrs::Track> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    collect_tracks_recursive(root, &mut seen, &mut out);
    out
}

fn collect_tracks_recursive(
    val: &serde_json::Value,
    seen: &mut HashSet<u64>,
    out: &mut Vec<tidalrs::Track>,
) {
    match val {
        serde_json::Value::Object(map) => {
            // Wrapped mix item: `{ "item": { ...track... }, "type": "track" }`
            if let Some(item_val) = map.get("item") {
                if let Some(track) = try_parse_track(item_val) {
                    if seen.insert(track.id) {
                        out.push(track);
                    }
                    return;
                }
            }
            // Direct track object (check for `duration`, `title`, `artists` to avoid spurious parses)
            if map.get("duration").is_some()
                && map.get("title").is_some()
                && map.get("artists").is_some()
            {
                if let Some(track) = try_parse_track(val) {
                    if seen.insert(track.id) {
                        out.push(track);
                    }
                    return;
                }
            }
            for child in map.values() {
                collect_tracks_recursive(child, seen, out);
            }
        }
        serde_json::Value::Array(arr) => {
            for item in arr {
                collect_tracks_recursive(item, seen, out);
            }
        }
        _ => {}
    }
}

/// Fetch the signed-in user's personalized TIDAL mixes (My Mixes, Daily Discovery, Artist/Track Mixes).
pub async fn fetch_user_mixes(config: &Config, client: &TidalClient) -> Result<Vec<TidalMix>> {
    let stored = auth::load()?.ok_or(CliError::AuthRequired)?;
    let mut mixes = Vec::new();
    let mut seen = HashSet::new();
    let mut last_err = None;

    let endpoints = [
        "/pages/my_collection_my_mixes?deviceType=BROWSER&locale=en_US".to_string(),
        format!("/users/{}/favorites/mixes?limit=100", stored.user_id),
        "/pages/mixes?deviceType=BROWSER&locale=en_US".to_string(),
        "/pages/home?deviceType=BROWSER&locale=en_US".to_string(),
    ];

    for (idx, ep) in endpoints.iter().enumerate() {
        // Only fall back to `/pages/mixes` and `/pages/home` if primary collection returned nothing.
        if idx >= 2 && !mixes.is_empty() {
            break;
        }
        match tidal_get_json_with_refresh(config, client, ep).await {
            Ok(json) => {
                for mix in parse_mixes_from_json(&json) {
                    if seen.insert(mix.id.clone()) {
                        mixes.push(mix);
                    }
                }
            }
            Err(e) => {
                last_err = Some(e);
            }
        }
    }

    if mixes.is_empty() {
        if let Some(err) = last_err {
            return Err(err).context("fetching TIDAL mixes");
        }
    }
    Ok(mixes)
}

/// Fetch tracks belonging to a TIDAL mix by Mix ID.
pub async fn fetch_mix_tracks(
    config: &Config,
    client: &TidalClient,
    mix_id: &str,
) -> Result<Vec<tidalrs::Track>> {
    let primary = format!("/mixes/{mix_id}/items?limit=100&offset=0");
    match tidal_get_json_with_refresh(config, client, &primary).await {
        Ok(json) => {
            let tracks = parse_tracks_from_json(&json);
            if !tracks.is_empty() {
                return Ok(tracks);
            }
        }
        Err(_) => {}
    }

    let fallback = format!("/pages/mix?mixId={mix_id}&deviceType=BROWSER&locale=en_US");
    let json = tidal_get_json_with_refresh(config, client, &fallback)
        .await
        .with_context(|| format!("fetching tracks for mix {mix_id}"))?;
    let tracks = parse_tracks_from_json(&json);
    if tracks.is_empty() {
        bail!("no tracks found in mix \"{mix_id}\"");
    }
    Ok(tracks)
}

/// Fetch Track Radio (similar tracks seeded by a TIDAL track ID).
pub async fn fetch_track_radio(
    config: &Config,
    client: &TidalClient,
    track_id: u64,
    limit: u32,
) -> Result<Vec<tidalrs::Track>> {
    let limit = limit.clamp(1, 100);
    let primary = format!("/tracks/{track_id}/radio?limit={limit}");
    if let Ok(json) = tidal_get_json_with_refresh(config, client, &primary).await {
        let tracks = parse_tracks_from_json(&json);
        if !tracks.is_empty() {
            return Ok(tracks);
        }
    }

    // Fallback: resolve TRACK_MIX from track metadata and load its mix items.
    let meta = tidal_get_json_with_refresh(config, client, &format!("/tracks/{track_id}"))
        .await
        .with_context(|| format!("fetching track radio for track {track_id}"))?;
    if let Some(mix_id) = meta
        .get("mixes")
        .and_then(|m| m.get("TRACK_MIX"))
        .and_then(|v| v.as_str())
    {
        return fetch_mix_tracks(config, client, mix_id).await;
    }

    bail!("no radio tracks found for track {track_id}")
}

/// Fetch Artist Radio (similar tracks seeded by a TIDAL artist ID).
pub async fn fetch_artist_radio(
    config: &Config,
    client: &TidalClient,
    artist_id: u64,
    limit: u32,
) -> Result<Vec<tidalrs::Track>> {
    let limit = limit.clamp(1, 100);
    let primary = format!("/artists/{artist_id}/radio?limit={limit}");
    if let Ok(json) = tidal_get_json_with_refresh(config, client, &primary).await {
        let tracks = parse_tracks_from_json(&json);
        if !tracks.is_empty() {
            return Ok(tracks);
        }
    }

    // Fallback: check artist.mixes["ARTIST_MIX"] via tidalrs.
    let artist = client
        .artist(artist_id)
        .await
        .with_context(|| format!("fetching artist {artist_id} for artist radio"))?;
    if let Some(mix_id) = artist.mixes.get("ARTIST_MIX") {
        return fetch_mix_tracks(config, client, mix_id).await;
    }

    bail!("no radio tracks found for artist {artist_id}")
}

// ============================================================================
// Playlist Origin Filtering (User-created vs TIDAL-created)
// ============================================================================

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PlaylistOrigin {
    All,
    User,
    Tidal,
}

/// Returns `true` if a playlist was created by a TIDAL user rather than TIDAL editorial/curators.
pub fn is_user_playlist(p: &tidalrs::Playlist) -> bool {
    match p.playlist_type.as_deref().map(str::trim) {
        Some(t)
            if t.eq_ignore_ascii_case("USER")
                || t.eq_ignore_ascii_case("PUBLIC")
                || t.eq_ignore_ascii_case("USER_PUBLIC") =>
        {
            true
        }
        Some(t)
            if t.eq_ignore_ascii_case("EDITORIAL")
                || t.eq_ignore_ascii_case("ARTIST")
                || t.eq_ignore_ascii_case("MIX")
                || t.eq_ignore_ascii_case("PODCAST") =>
        {
            false
        }
        _ => p.creator.id.is_some_and(|id| id != 0),
    }
}

/// Human-readable origin label (`"User"` or `"TIDAL"`) for a playlist.
pub fn playlist_origin_label(p: &tidalrs::Playlist) -> &'static str {
    if is_user_playlist(p) {
        "User"
    } else {
        "TIDAL"
    }
}

/// Filter playlists by creator origin (`All`, `User`, or `Tidal`).
pub fn filter_playlists_by_origin(
    playlists: Vec<tidalrs::Playlist>,
    origin: PlaylistOrigin,
) -> Vec<tidalrs::Playlist> {
    match origin {
        PlaylistOrigin::All => playlists,
        PlaylistOrigin::User => playlists.into_iter().filter(is_user_playlist).collect(),
        PlaylistOrigin::Tidal => playlists
            .into_iter()
            .filter(|p| !is_user_playlist(p))
            .collect(),
    }
}

fn deserialize_optional_u64<'de, D>(deserializer: D) -> std::result::Result<Option<u64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let val = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(match val {
        Some(serde_json::Value::Number(n)) => n.as_u64(),
        Some(serde_json::Value::String(s)) => s.trim().parse::<u64>().ok(),
        _ => None,
    })
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LenientPlaylistCreator {
    #[serde(default, deserialize_with = "deserialize_optional_u64")]
    id: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LenientPlaylist {
    uuid: String,
    title: String,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    creator: Option<LenientPlaylistCreator>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    number_of_tracks: Option<u32>,
    #[serde(default)]
    number_of_videos: Option<u32>,
    #[serde(default)]
    duration: Option<u32>,
    #[serde(default)]
    popularity: Option<u32>,
    #[serde(default)]
    last_updated: Option<String>,
    #[serde(default)]
    created: Option<String>,
    #[serde(default)]
    last_item_added_at: Option<String>,
    #[serde(rename = "type", default)]
    playlist_type: Option<String>,
    #[serde(default)]
    public_playlist: Option<bool>,
    #[serde(default)]
    image: Option<String>,
    #[serde(default)]
    square_image: Option<String>,
    #[serde(default)]
    custom_image_url: Option<String>,
    #[serde(default)]
    promoted_artists: Option<Vec<serde_json::Value>>,
    #[serde(default)]
    etag: Option<String>,
}

fn try_parse_playlist(val: &serde_json::Value) -> Option<tidalrs::Playlist> {
    if let Ok(pl) = serde_json::from_value::<tidalrs::Playlist>(val.clone()) {
        return (!pl.uuid.is_empty()).then_some(pl);
    }
    let raw: LenientPlaylist = serde_json::from_value(val.clone()).ok()?;
    if raw.uuid.is_empty() || raw.title.is_empty() {
        return None;
    }
    let promoted_artists = raw.promoted_artists.map(|items| {
        items
            .into_iter()
            .filter_map(|v| serde_json::from_value::<tidalrs::ArtistSummary>(v).ok())
            .collect()
    });
    Some(tidalrs::Playlist {
        uuid: raw.uuid,
        title: raw.title,
        url: raw.url.unwrap_or_default(),
        creator: tidalrs::PlaylistCreator {
            id: raw.creator.and_then(|c| c.id),
        },
        description: raw.description.unwrap_or_default(),
        number_of_tracks: raw.number_of_tracks.unwrap_or(0),
        number_of_videos: raw.number_of_videos.unwrap_or(0),
        duration: raw.duration.unwrap_or(0),
        popularity: raw.popularity.unwrap_or(0),
        last_updated: raw.last_updated.unwrap_or_default(),
        created: raw.created.unwrap_or_default(),
        last_item_added_at: raw.last_item_added_at,
        playlist_type: raw.playlist_type,
        public_playlist: raw.public_playlist.unwrap_or(true),
        image: raw.image,
        square_image: raw.square_image,
        custom_image_url: raw.custom_image_url,
        promoted_artists,
        etag: raw.etag,
    })
}

/// Leniently parse playlists from either `/v1/search/top-hits` (`playlists.items`)
/// or `/v1/search/playlists` (`items`), tolerating `null` or missing optional fields
/// commonly returned on user-created playlists.
pub fn parse_playlists_from_json(root: &serde_json::Value) -> Vec<tidalrs::Playlist> {
    let items = root
        .get("playlists")
        .and_then(|p| p.get("items"))
        .and_then(|v| v.as_array())
        .or_else(|| root.get("items").and_then(|v| v.as_array()));

    let Some(arr) = items else {
        return Vec::new();
    };

    let mut out = Vec::with_capacity(arr.len());
    let mut seen = HashSet::new();
    for item in arr {
        if let Some(pl) = try_parse_playlist(item) {
            if seen.insert(pl.uuid.clone()) {
                out.push(pl);
            }
        }
    }
    out
}

fn matches_playlist_query(p: &tidalrs::Playlist, query: &str) -> bool {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return true;
    }
    let title = p.title.to_lowercase();
    let desc = p.description.to_lowercase();
    if title.contains(&q) || desc.contains(&q) {
        return true;
    }
    let words: Vec<&str> = q.split_whitespace().collect();
    words.len() > 1
        && words
            .iter()
            .all(|w| title.contains(w) || desc.contains(w))
}

/// Search TIDAL playlists with safe limit clamping (TIDAL caps `/search/top-hits` at 50),
/// `supportsUserData=true` so user-created playlists are returned, paginated fallback across
/// `/search/top-hits` and `/search/playlists`, lenient JSON deserialization, and origin
/// filtering (`All`, `User`, `Tidal`).
pub async fn search_playlists(
    config: &Config,
    client: &TidalClient,
    query: &str,
    origin: PlaylistOrigin,
    limit: u32,
) -> Result<Vec<tidalrs::Playlist>> {
    let target_limit = limit.clamp(1, 50);
    let req_limit = match origin {
        PlaylistOrigin::All => target_limit,
        PlaylistOrigin::User | PlaylistOrigin::Tidal => target_limit.max(50),
    };
    let include_user = if origin == PlaylistOrigin::Tidal {
        "false"
    } else {
        "true"
    };

    let mut attempts: Vec<(&str, Vec<(&str, String)>)> = vec![
        (
            "/search/top-hits",
            vec![
                ("query", query.to_string()),
                ("types", "PLAYLISTS".to_string()),
                ("limit", req_limit.to_string()),
                ("includeUserPlaylists", include_user.to_string()),
                ("supportsUserData", "true".to_string()),
                ("includeContributions", "true".to_string()),
                ("locale", "en_US".to_string()),
                ("deviceType", "BROWSER".to_string()),
            ],
        ),
        (
            "/search/playlists",
            vec![
                ("query", query.to_string()),
                ("limit", req_limit.to_string()),
                ("offset", "0".to_string()),
                ("includeUserPlaylists", include_user.to_string()),
                ("supportsUserData", "true".to_string()),
                ("locale", "en_US".to_string()),
                ("deviceType", "BROWSER".to_string()),
            ],
        ),
    ];

    if origin == PlaylistOrigin::User {
        // TIDAL ranks editorial playlists ahead of community/user playlists;
        // check the second page of `/search/playlists` if page 1 is mostly editorial.
        attempts.push((
            "/search/playlists",
            vec![
                ("query", query.to_string()),
                ("limit", "50".to_string()),
                ("offset", "50".to_string()),
                ("includeUserPlaylists", "true".to_string()),
                ("supportsUserData", "true".to_string()),
                ("locale", "en_US".to_string()),
                ("deviceType", "BROWSER".to_string()),
            ],
        ));
    }

    attempts.push((
        "/search/top-hits",
        vec![
            ("query", query.to_string()),
            ("types", "PLAYLISTS".to_string()),
            ("limit", target_limit.min(25).to_string()),
            ("locale", "en_US".to_string()),
            ("deviceType", "BROWSER".to_string()),
        ],
    ));

    let mut collected: Vec<tidalrs::Playlist> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut any_ok = false;
    let mut last_err = None;

    for (idx, (path, params)) in attempts.iter().enumerate() {
        // Skip the minimal fallback (last attempt) if an earlier endpoint already succeeded.
        if idx + 1 == attempts.len() && any_ok {
            break;
        }
        match tidal_get_json_query_with_refresh(config, client, path, params).await {
            Ok(json) => {
                any_ok = true;
                let parsed = parse_playlists_from_json(&json);
                let filtered = filter_playlists_by_origin(parsed, origin);
                for pl in filtered {
                    if seen.insert(pl.uuid.clone()) {
                        collected.push(pl);
                    }
                }
                // For `All` or `Tidal`, the first successful response with results is enough.
                // For `User`, keep checking fallback/paginated endpoints until we hit `target_limit`.
                if collected.len() >= target_limit as usize
                    || (origin != PlaylistOrigin::User && !collected.is_empty())
                {
                    break;
                }
            }
            Err(e) => {
                last_err = Some(e);
            }
        }
    }

    // For User Playlists, also include matching playlists from the authenticated user's own
    // TIDAL library (TIDAL's global search often omits personal playlists).
    if origin == PlaylistOrigin::User && collected.len() < target_limit as usize {
        if let Ok(mine) = client.user_playlists(Some(0), Some(100)).await {
            any_ok = true;
            for mut pl in mine.items {
                if matches_playlist_query(&pl, query) && seen.insert(pl.uuid.clone()) {
                    if pl.playlist_type.is_none() {
                        pl.playlist_type = Some("USER".into());
                    }
                    collected.push(pl);
                }
            }
        }
    }

    if any_ok {
        collected.truncate(target_limit as usize);
        return Ok(collected);
    }

    Err(last_err.unwrap_or_else(|| anyhow::anyhow!("playlist search failed")))
}

// ============================================================================
// Artist Profiles (Albums, EPs & Singles, Top Tracks, Bio)
// ============================================================================

#[derive(Debug, Clone, serde::Serialize)]
pub struct ArtistProfile {
    pub artist: tidalrs::Artist,
    pub bio: Option<String>,
    pub albums: Vec<tidalrs::Album>,
    pub eps_and_singles: Vec<tidalrs::Album>,
    pub top_tracks: Vec<tidalrs::Track>,
}

/// Short display label for a TIDAL `AlbumType`.
pub fn album_type_label(album_type: tidalrs::AlbumType) -> &'static str {
    match album_type {
        tidalrs::AlbumType::ALBUM => "ALBUM",
        tidalrs::AlbumType::Lp => "LP",
        tidalrs::AlbumType::Ep => "EP",
        tidalrs::AlbumType::Single => "SINGLE",
        tidalrs::AlbumType::EpsAndSingles => "EP",
        tidalrs::AlbumType::Compilations => "COMPILATION",
    }
}

/// Strip TIDAL `[wimpLink ...]` / `[/wimpLink]` markup tags and `<br/>` tags from artist bios.
pub fn strip_tidal_markup(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '[' {
            let mut tag = String::new();
            let mut closed = false;
            for tc in chars.by_ref() {
                if tc == ']' {
                    closed = true;
                    break;
                }
                tag.push(tc);
            }
            if closed {
                let lower = tag.to_ascii_lowercase();
                if lower.starts_with("wimplink") || lower.starts_with("/wimplink") {
                    continue;
                }
                out.push('[');
                out.push_str(&tag);
                out.push(']');
            } else {
                out.push('[');
                out.push_str(&tag);
            }
        } else if c == '<' {
            let mut tag = String::new();
            let mut closed = false;
            for tc in chars.by_ref() {
                if tc == '>' {
                    closed = true;
                    break;
                }
                tag.push(tc);
            }
            if closed {
                let lower = tag.trim().to_ascii_lowercase();
                if lower == "br" || lower == "br/" || lower == "br /" {
                    out.push(' ');
                }
            } else {
                out.push('<');
                out.push_str(&tag);
            }
        } else {
            out.push(c);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Separate raw album and EP/single lists into deduplicated, newest-first `(albums, eps_and_singles)`.
pub fn classify_and_sort_releases(
    raw_albums: Vec<tidalrs::Album>,
    raw_eps: Vec<tidalrs::Album>,
) -> (Vec<tidalrs::Album>, Vec<tidalrs::Album>) {
    let mut albums = Vec::new();
    let mut eps = Vec::new();
    let mut seen_albums = HashSet::new();
    let mut seen_eps = HashSet::new();

    for a in raw_albums {
        match a.album_type {
            tidalrs::AlbumType::Ep
            | tidalrs::AlbumType::Single
            | tidalrs::AlbumType::EpsAndSingles => {
                if seen_eps.insert(a.id) {
                    eps.push(a);
                }
            }
            _ => {
                if seen_albums.insert(a.id) {
                    albums.push(a);
                }
            }
        }
    }

    for ep in raw_eps {
        if seen_eps.insert(ep.id) {
            eps.push(ep);
        }
    }

    let cmp_newest_first = |a: &tidalrs::Album, b: &tidalrs::Album| {
        let da = a.release_date.as_deref().unwrap_or("");
        let db = b.release_date.as_deref().unwrap_or("");
        db.cmp(da).then_with(|| a.title.cmp(&b.title))
    };
    albums.sort_by(cmp_newest_first);
    eps.sort_by(cmp_newest_first);

    (albums, eps)
}

/// Fetch an artist's full profile: metadata, bio, studio albums, EPs & singles, and top tracks.
pub async fn fetch_artist_profile(
    config: &Config,
    client: &TidalClient,
    artist_id: u64,
) -> Result<ArtistProfile> {
    let artist = client
        .artist(artist_id)
        .await
        .with_context(|| format!("fetching artist {artist_id}"))?;

    let top_tracks_path = format!("/artists/{artist_id}/toptracks?limit=15&offset=0");
    let bio_path = format!("/artists/{artist_id}/bio");
    let (albums_res, eps_res, top_tracks_res, bio_res) = tokio::join!(
        client.artist_albums(artist_id, None, Some(0), Some(100)),
        client.artist_albums(
            artist_id,
            Some(tidalrs::AlbumType::EpsAndSingles),
            Some(0),
            Some(100),
        ),
        tidal_get_json_with_refresh(config, client, &top_tracks_path),
        tidal_get_json_with_refresh(config, client, &bio_path),
    );

    let raw_albums = albums_res.map(|l| l.items).unwrap_or_default();
    let raw_eps = eps_res.map(|l| l.items).unwrap_or_default();
    let (albums, eps_and_singles) = classify_and_sort_releases(raw_albums, raw_eps);

    let top_tracks = top_tracks_res
        .map(|json| parse_tracks_from_json(&json))
        .unwrap_or_default();

    let bio = bio_res.ok().and_then(|json| {
        json.get("text")
            .and_then(|v| v.as_str())
            .map(strip_tidal_markup)
            .filter(|s| !s.is_empty())
    });

    Ok(ArtistProfile {
        artist,
        bio,
        albums,
        eps_and_singles,
        top_tracks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_mixes_from_nested_tidal_pages_payload() {
        let payload = json!({
            "rows": [
                {
                    "modules": [
                        {
                            "title": "My Mixes",
                            "pagedList": {
                                "items": [
                                    {
                                        "id": "001abc",
                                        "title": "My Mix 1",
                                        "subTitle": "Aphex Twin, Boards of Canada",
                                        "mixType": "MY_MIX"
                                    },
                                    {
                                        "id": "002def",
                                        "title": "My Daily Discovery",
                                        "subTitle": "Fresh picks for you",
                                        "mixType": "DAILY_DISCOVERY_MIX"
                                    },
                                    {
                                        "id": "001abc",
                                        "title": "My Mix 1",
                                        "subTitle": "Duplicate should be deduped",
                                        "mixType": "MY_MIX"
                                    }
                                ]
                            }
                        }
                    ]
                }
            ]
        });

        let mixes = parse_mixes_from_json(&payload);
        assert_eq!(mixes.len(), 2);
        assert_eq!(mixes[0].id, "001abc");
        assert_eq!(mixes[0].title, "My Mix 1");
        assert_eq!(mixes[0].subtitle, "Aphex Twin, Boards of Canada");
        assert_eq!(mixes[0].mix_type, "MY_MIX");
        assert_eq!(mixes[1].id, "002def");
        assert_eq!(mixes[1].mix_type, "DAILY_DISCOVERY_MIX");
    }

    #[test]
    fn parses_wrapped_mix_items_and_direct_radio_tracks() {
        let sample_track = |id: u64, title: &str| {
            json!({
                "id": id,
                "trackNumber": 1,
                "artists": [{"id": 10, "name": "Aphex Twin", "type": "MAIN"}],
                "album": {"id": 20, "title": "Selected Ambient Works", "cover": null},
                "duration": 294,
                "title": title,
                "explicit": false
            })
        };

        let mix_payload = json!({
            "items": [
                { "item": sample_track(101, "Xtal"), "type": "track" },
                { "item": sample_track(102, "Tha"), "type": "track" }
            ]
        });
        let mix_tracks = parse_tracks_from_json(&mix_payload);
        assert_eq!(mix_tracks.len(), 2);
        assert_eq!(mix_tracks[0].id, 101);
        assert_eq!(mix_tracks[1].title, "Tha");

        let radio_payload = json!({
            "items": [
                sample_track(201, "Windowlicker"),
                sample_track(202, "Alberto Balsalm")
            ]
        });
        let radio_tracks = parse_tracks_from_json(&radio_payload);
        assert_eq!(radio_tracks.len(), 2);
        assert_eq!(radio_tracks[0].id, 201);
        assert_eq!(radio_tracks[1].title, "Alberto Balsalm");
    }

    #[test]
    fn filters_user_and_tidal_playlists() {
        let mut user_pl = tidalrs::Playlist::default();
        user_pl.uuid = "u1".into();
        user_pl.title = "My Chill Mix".into();
        user_pl.playlist_type = Some("USER".into());
        user_pl.creator.id = Some(12345);

        let mut editorial_pl = tidalrs::Playlist::default();
        editorial_pl.uuid = "e1".into();
        editorial_pl.title = "TIDAL Chill".into();
        editorial_pl.playlist_type = Some("EDITORIAL".into());
        editorial_pl.creator.id = Some(0);

        let mut inferred_user_pl = tidalrs::Playlist::default();
        inferred_user_pl.uuid = "u2".into();
        inferred_user_pl.title = "Community Picks".into();
        inferred_user_pl.playlist_type = None;
        inferred_user_pl.creator.id = Some(999);

        let all = vec![user_pl, editorial_pl, inferred_user_pl];
        assert_eq!(playlist_origin_label(&all[0]), "User");
        assert_eq!(playlist_origin_label(&all[1]), "TIDAL");
        assert_eq!(playlist_origin_label(&all[2]), "User");

        let user_only = filter_playlists_by_origin(all.clone(), PlaylistOrigin::User);
        assert_eq!(user_only.len(), 2);
        assert_eq!(user_only[0].uuid, "u1");
        assert_eq!(user_only[1].uuid, "u2");

        let tidal_only = filter_playlists_by_origin(all.clone(), PlaylistOrigin::Tidal);
        assert_eq!(tidal_only.len(), 1);
        assert_eq!(tidal_only[0].uuid, "e1");

        let unchanged = filter_playlists_by_origin(all, PlaylistOrigin::All);
        assert_eq!(unchanged.len(), 3);
    }

    #[test]
    fn strips_tidal_bio_markup_cleanly() {
        let raw = "Electronic pioneer [wimpLink artistId=\"123\"]Aphex Twin[/wimpLink] released<br/>classic works.";
        assert_eq!(
            strip_tidal_markup(raw),
            "Electronic pioneer Aphex Twin released classic works."
        );
    }

    #[test]
    fn parses_lenient_user_and_tidal_playlists_with_null_fields() {
        let payload = json!({
            "playlists": {
                "items": [
                    {
                        "uuid": "user-uuid-1",
                        "title": "My Late Night Mix",
                        "description": null,
                        "creator": { "id": 555123 },
                        "numberOfTracks": 24,
                        "duration": 4200,
                        "type": "USER",
                        "publicPlaylist": true
                    },
                    {
                        "uuid": "editorial-uuid-1",
                        "title": "TIDAL Ambient",
                        "description": null,
                        "creator": null,
                        "numberOfTracks": 50,
                        "duration": 9000,
                        "type": "EDITORIAL"
                    }
                ]
            }
        });

        let parsed = parse_playlists_from_json(&payload);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].uuid, "user-uuid-1");
        assert!(is_user_playlist(&parsed[0]));
        assert_eq!(parsed[1].uuid, "editorial-uuid-1");
        assert!(!is_user_playlist(&parsed[1]));

        let direct_payload = json!({
            "items": [
                {
                    "uuid": "direct-u1",
                    "title": "Direct Search Playlist",
                    "creator": { "id": "42" },
                    "type": "PUBLIC",
                    "promotedArtists": [
                        { "id": "not-a-number", "name": null }
                    ]
                },
                {
                    "uuid": "direct-u2",
                    "title": "Empty Type With Creator",
                    "creator": { "id": 98765 },
                    "type": ""
                }
            ]
        });
        let direct = parse_playlists_from_json(&direct_payload);
        assert_eq!(direct.len(), 2);
        assert_eq!(direct[0].title, "Direct Search Playlist");
        assert_eq!(direct[0].creator.id, Some(42));
        assert!(is_user_playlist(&direct[0]));
        assert!(is_user_playlist(&direct[1]));
        assert!(matches_playlist_query(&direct[0], "direct playlist"));
        assert!(!matches_playlist_query(&direct[0], "ambient"));
    }

    #[test]
    fn parses_lenient_playback_info_with_missing_optional_fields() {
        // Missing albumPeakAmplitude, trackPeakAmplitude, manifestHash, and bitDepth
        let raw = r#"{
            "audioQuality": "HI_RES_LOSSLESS",
            "sampleRate": 192000,
            "manifestMimeType": "application/dash+xml",
            "manifest": "PE1QRCAvPg=="
        }"#;
        let info: PlaybackInfo = serde_json::from_str(raw).expect("lenient parse");
        assert_eq!(info.bit_depth, None);
        assert_eq!(info.sample_rate, Some(192_000));
        assert_eq!(info.manifest_mime_type, "application/dash+xml");
        assert_eq!(info.unpack_manifest().unwrap(), "<MPD />");
    }
}
