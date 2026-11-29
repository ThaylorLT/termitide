use crate::{api, auth, config::Config};
use anyhow::Result;
use serde::{Deserialize, Serialize};

const TIDAL_API_BASE: &str = "https://api.tidal.com/v1";
const LRCLIB_API_GET: &str = "https://lrclib.net/api/get";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LyricLine {
    pub time_secs: f64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LyricsData {
    pub track_id: u64,
    pub synced: Vec<LyricLine>,
    pub plain: Vec<String>,
    pub provider: String,
}

impl LyricsData {
    pub fn is_synced(&self) -> bool {
        !self.synced.is_empty()
    }

    pub fn is_empty(&self) -> bool {
        self.synced.is_empty() && self.plain.is_empty()
    }

    /// Return the index of the currently active synced lyric line for `pos_secs`.
    pub fn active_line_index(&self, pos_secs: f64) -> Option<usize> {
        if self.synced.is_empty() {
            return None;
        }
        // Small lookahead tolerance so line transitions feel crisp.
        let adjusted = pos_secs + 0.15;
        let idx = self.synced.partition_point(|l| l.time_secs <= adjusted);
        if idx == 0 {
            None
        } else {
            Some(idx - 1)
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TidalLyricsResponse {
    lyrics: Option<String>,
    subtitles: Option<String>,
    lyrics_provider: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LrcLibResponse {
    synced_lyrics: Option<String>,
    plain_lyrics: Option<String>,
}

/// Fetch lyrics for a track.
/// Tries TIDAL's own `/v1/tracks/{id}/lyrics` endpoint first, and falls back to
/// LRCLIB (`lrclib.net`) when TIDAL has no lyrics for the track.
pub async fn fetch_lyrics(
    config: &Config,
    track_id: u64,
    title: &str,
    artist: &str,
    duration_secs: u32,
) -> Result<Option<LyricsData>> {
    let http = api::http_client()?;

    // 1. Try TIDAL's lyrics endpoint first.
    if let Ok(Some(stored)) = auth::load() {
        let cc = stored.country_code.as_deref().unwrap_or("US");
        let url = format!("{TIDAL_API_BASE}/tracks/{track_id}/lyrics?countryCode={cc}");
        if let Ok(resp) = http
            .get(&url)
            .bearer_auth(&stored.access_token)
            .header("x-tidal-token", config.client_id())
            .send()
            .await
        {
            if resp.status().is_success() {
                if let Ok(payload) = resp.json::<TidalLyricsResponse>().await {
                    let synced = payload
                        .subtitles
                        .as_deref()
                        .map(parse_lrc)
                        .unwrap_or_default();
                    let plain = payload
                        .lyrics
                        .as_deref()
                        .map(split_plain_lyrics)
                        .unwrap_or_default();
                    if !synced.is_empty() || !plain.is_empty() {
                        let provider = payload
                            .lyrics_provider
                            .filter(|s| !s.trim().is_empty())
                            .map(|p| format!("TIDAL / {p}"))
                            .unwrap_or_else(|| "TIDAL".to_string());
                        return Ok(Some(LyricsData {
                            track_id,
                            synced,
                            plain,
                            provider,
                        }));
                    }
                }
            }
        }
    }

    // 2. Fallback to LRCLIB (free, no API key required).
    let primary_artist = artist.split(',').next().unwrap_or(artist).trim();
    let mut query: Vec<(&str, String)> = vec![
        ("track_name", title.to_string()),
        ("artist_name", primary_artist.to_string()),
    ];
    if duration_secs > 0 {
        query.push(("duration", duration_secs.to_string()));
    }

    if let Ok(resp) = http.get(LRCLIB_API_GET).query(&query).send().await {
        if resp.status().is_success() {
            if let Ok(payload) = resp.json::<LrcLibResponse>().await {
                let synced = payload
                    .synced_lyrics
                    .as_deref()
                    .map(parse_lrc)
                    .unwrap_or_default();
                let plain = payload
                    .plain_lyrics
                    .as_deref()
                    .map(split_plain_lyrics)
                    .unwrap_or_default();
                if !synced.is_empty() || !plain.is_empty() {
                    return Ok(Some(LyricsData {
                        track_id,
                        synced,
                        plain,
                        provider: "LRCLIB".to_string(),
                    }));
                }
            }
        }
    }

    Ok(None)
}

fn split_plain_lyrics(raw: &str) -> Vec<String> {
    raw.lines().map(|l| l.trim_end().to_string()).collect()
}

/// Parse LRC-formatted timestamped lyrics (e.g. `[01:23.45] Line text`).
/// Supports `[mm:ss.xx]`, `[mm:ss.xxx]`, `[mm:ss]`, and multiple timestamps per line.
pub fn parse_lrc(input: &str) -> Vec<LyricLine> {
    let mut lines = Vec::new();

    for raw_line in input.lines() {
        let mut rest = raw_line.trim();
        let mut timestamps = Vec::new();

        while rest.starts_with('[') {
            let Some(close) = rest.find(']') else {
                break;
            };
            let tag = &rest[1..close];
            if let Some(secs) = parse_timestamp_tag(tag) {
                timestamps.push(secs);
                rest = &rest[close + 1..];
            } else {
                // Metadata tag like [ar:Artist] or [ti:Title]
                rest = "";
                break;
            }
        }

        if timestamps.is_empty() {
            continue;
        }

        let text = rest.trim().to_string();
        for time_secs in timestamps {
            lines.push(LyricLine {
                time_secs,
                text: text.clone(),
            });
        }
    }

    lines.sort_by(|a, b| {
        a.time_secs
            .partial_cmp(&b.time_secs)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    lines
}

fn parse_timestamp_tag(tag: &str) -> Option<f64> {
    let (min_str, sec_part) = tag.split_once(':')?;
    let mins: f64 = min_str.trim().parse().ok()?;
    if mins < 0.0 {
        return None;
    }
    let secs: f64 = sec_part.trim().parse().ok()?;
    if secs < 0.0 {
        return None;
    }
    Some(mins * 60.0 + secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_standard_and_multi_timestamp_lrc() {
        let sample = "\
[ti:Test Song]
[ar:Test Artist]
[00:05.50] First line
[00:10.00][00:30.25] Repeated chorus
[00:15] No centiseconds
";
        let parsed = parse_lrc(sample);
        assert_eq!(parsed.len(), 4);
        assert!((parsed[0].time_secs - 5.50).abs() < 1e-6);
        assert_eq!(parsed[0].text, "First line");
        assert!((parsed[1].time_secs - 10.00).abs() < 1e-6);
        assert_eq!(parsed[1].text, "Repeated chorus");
        assert!((parsed[2].time_secs - 15.00).abs() < 1e-6);
        assert_eq!(parsed[2].text, "No centiseconds");
        assert!((parsed[3].time_secs - 30.25).abs() < 1e-6);
        assert_eq!(parsed[3].text, "Repeated chorus");
    }

    #[test]
    fn finds_active_line_accurately() {
        let data = LyricsData {
            track_id: 1,
            synced: parse_lrc("[00:05.00] A\n[00:12.50] B\n[00:20.00] C\n"),
            plain: vec![],
            provider: "TIDAL".into(),
        };

        assert_eq!(data.active_line_index(0.0), None);
        assert_eq!(data.active_line_index(5.0), Some(0));
        assert_eq!(data.active_line_index(12.4), Some(1)); // within 0.15s lookahead
        assert_eq!(data.active_line_index(18.0), Some(1));
        assert_eq!(data.active_line_index(25.0), Some(2));
    }
}
