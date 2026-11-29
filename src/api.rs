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
    let mut ids = HashSet::new();
    let mut offset = 0u32;
    let page_size = 100u32;
    loop {
        let page = client
            .favorite_tracks(Some(offset), Some(page_size), None, None)
            .await
            .context("fetching favorite tracks")?;
        let count = page.items.len();
        for fav in page.items {
            ids.insert(fav.item.id);
        }
        offset += count as u32;
        if count == 0 || (offset as usize) >= page.total || offset >= 1000 {
            break;
        }
    }
    Ok(ids)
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
