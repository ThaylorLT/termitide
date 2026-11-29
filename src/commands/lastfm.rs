use crate::{api, config::Config, lastfm, output};
use anyhow::{bail, Context, Result};
use comfy_table::{presets::UTF8_FULL_CONDENSED, Table};
use std::collections::HashSet;
use std::io::{self, IsTerminal, Write};
use std::time::{Duration, Instant};
use tidalrs::{ResourceType, SearchQuery, TidalClient, Track};

const POLL_INTERVAL: Duration = Duration::from_secs(2);
const AUTH_TIMEOUT: Duration = Duration::from_secs(300);

fn require_session() -> Result<lastfm::LastFmSession> {
    lastfm::load_session()?.context(
        "Last.fm is not connected. Run `termitide lastfm login` to connect your account.",
    )
}

fn resolve_credentials(
    config: &Config,
    cli_key: Option<String>,
    cli_secret: Option<String>,
) -> Result<(String, String)> {
    let existing = lastfm::load_session().ok().flatten();

    let mut api_key = cli_key
        .filter(|s| !s.trim().is_empty())
        .or_else(|| config.lastfm_api_key())
        .or_else(|| existing.as_ref().map(|s| s.api_key.clone()));

    let mut api_secret = cli_secret
        .filter(|s| !s.trim().is_empty())
        .or_else(|| config.lastfm_api_secret())
        .or_else(|| existing.as_ref().map(|s| s.api_secret.clone()));

    if (api_key.is_none() || api_secret.is_none()) && io::stdin().is_terminal() {
        eprintln!(
            "Create a free Last.fm API application at https://www.last.fm/api/account/create"
        );
        if api_key.is_none() {
            eprint!("Last.fm API Key: ");
            io::stderr().flush()?;
            let mut input = String::new();
            io::stdin().read_line(&mut input)?;
            let trimmed = input.trim().to_string();
            if !trimmed.is_empty() {
                api_key = Some(trimmed);
            }
        }
        if api_secret.is_none() {
            eprint!("Last.fm Shared Secret: ");
            io::stderr().flush()?;
            let mut input = String::new();
            io::stdin().read_line(&mut input)?;
            let trimmed = input.trim().to_string();
            if !trimmed.is_empty() {
                api_secret = Some(trimmed);
            }
        }
    }

    match (api_key, api_secret) {
        (Some(k), Some(s)) => Ok((k, s)),
        _ => bail!(
            "Last.fm API key and shared secret are required.\n\
             Create a free API account at https://www.last.fm/api/account/create, then pass:\n\
             `termitide lastfm login --api-key <KEY> --api-secret <SECRET>`\n\
             or set LASTFM_API_KEY and LASTFM_API_SECRET environment variables."
        ),
    }
}

pub async fn login(
    config: &Config,
    cli_key: Option<String>,
    cli_secret: Option<String>,
) -> Result<()> {
    let (api_key, api_secret) = resolve_credentials(config, cli_key, cli_secret)?;
    let token = lastfm::get_auth_token(&api_key, &api_secret)
        .await
        .context("requesting Last.fm authorization token")?;
    let url = lastfm::auth_url(&api_key, &token);

    eprintln!("Visit: {url}");
    let _ = open::that_detached(&url);
    eprintln!("Waiting for you to authorize termitide on Last.fm...");

    let deadline = Instant::now() + AUTH_TIMEOUT;
    let (username, session_key) = loop {
        tokio::time::sleep(POLL_INTERVAL).await;
        match lastfm::get_session(&api_key, &api_secret, &token).await? {
            lastfm::SessionAuthResult::Authorized {
                username,
                session_key,
            } => break (username, session_key),
            lastfm::SessionAuthResult::Pending => {
                if Instant::now() >= deadline {
                    bail!(
                        "Last.fm authorization timed out; run `termitide lastfm login` to try again"
                    );
                }
            }
        }
    };

    let previous = lastfm::load_session().ok().flatten();
    let session = lastfm::LastFmSession {
        username: username.clone(),
        session_key,
        api_key,
        api_secret,
        enabled: previous.as_ref().map(|p| p.enabled).unwrap_or(true),
        sync_loved: previous.as_ref().map(|p| p.sync_loved).unwrap_or(true),
    };
    lastfm::save_session(&session)?;

    println!("Connected Last.fm account: {username}");
    println!("Automatic scrobbling and loved-track sync are enabled.");
    Ok(())
}

pub fn logout() -> Result<()> {
    if lastfm::delete_session()? {
        println!("Disconnected Last.fm; stored session deleted.");
    } else {
        println!("Last.fm is not connected.");
    }
    Ok(())
}

pub fn status(json: bool) -> Result<()> {
    let pending = lastfm::pending_count();
    match lastfm::load_session()? {
        Some(session) => {
            if json {
                output::print_json(&serde_json::json!({
                    "connected": true,
                    "username": session.username,
                    "enabled": session.enabled,
                    "sync_loved": session.sync_loved,
                    "pending_scrobbles": pending,
                }))?;
            } else {
                println!("Last.fm account:   {}", session.username);
                println!(
                    "Scrobbling:        {}",
                    if session.enabled { "enabled" } else { "disabled" }
                );
                println!(
                    "Loved-track sync:  {}",
                    if session.sync_loved {
                        "enabled"
                    } else {
                        "disabled"
                    }
                );
                println!("Pending scrobbles: {pending}");
            }
        }
        None => {
            if json {
                output::print_json(&serde_json::json!({
                    "connected": false,
                    "pending_scrobbles": pending,
                }))?;
            } else {
                println!("Not connected to Last.fm. Run: termitide lastfm login");
                if pending > 0 {
                    println!("Pending offline scrobbles: {pending}");
                }
            }
        }
    }
    Ok(())
}

pub fn set_enabled(enabled: bool) -> Result<()> {
    let mut session = require_session()?;
    session.enabled = enabled;
    lastfm::save_session(&session)?;
    println!(
        "Last.fm scrobbling {} for {}.",
        if enabled { "enabled" } else { "disabled" },
        session.username
    );
    Ok(())
}

pub fn set_love_sync(enabled: bool) -> Result<()> {
    let mut session = require_session()?;
    session.sync_loved = enabled;
    lastfm::save_session(&session)?;
    println!(
        "Last.fm loved-track sync {} for {}.",
        if enabled { "enabled" } else { "disabled" },
        session.username
    );
    Ok(())
}

pub async fn recent(limit: u32, json: bool) -> Result<()> {
    let session = require_session()?;
    let tracks = lastfm::get_recent_tracks(&session, limit)
        .await
        .context("fetching recent Last.fm tracks")?;

    if json {
        return output::print_json(&tracks);
    }

    if tracks.is_empty() {
        println!("No recent scrobbles found for {}.", session.username);
        return Ok(());
    }

    let mut table = Table::new();
    table.load_preset(UTF8_FULL_CONDENSED);
    table.set_header(["Status", "Title", "Artist", "Album"]);
    for t in tracks {
        let status = if t.now_playing {
            "▶ Now Playing".to_string()
        } else {
            "✓ Scrobbled".to_string()
        };
        table.add_row([status, t.track, t.artist, t.album]);
    }
    println!("{table}");
    Ok(())
}

async fn fetch_all_tidal_favorite_tracks(client: &TidalClient) -> Result<Vec<Track>> {
    let mut all = Vec::new();
    let mut offset = 0u32;
    loop {
        let page = client
            .favorite_tracks(Some(offset), Some(100), None, None)
            .await
            .context("fetching TIDAL liked tracks")?;
        let count = page.items.len();
        all.extend(page.items.into_iter().map(|f| f.item));
        if count < 100 || all.len() >= page.total {
            break;
        }
        offset += count as u32;
    }
    Ok(all)
}

#[derive(Debug, Default)]
pub struct SyncSummary {
    pub scrobbles_flushed: usize,
    pub loved_pushed: usize,
    pub loved_pulled: usize,
    pub already_in_sync: usize,
    pub unmatched_pull: usize,
}

/// Core sync routine shared between CLI (`termitide lastfm sync`) and TUI (`[y]`).
pub async fn run_sync(
    config: &Config,
    scrobbles_only: bool,
    push_loved: bool,
    pull_loved: bool,
    dry_run: bool,
) -> Result<SyncSummary> {
    let session = require_session()?;
    let mut summary = SyncSummary::default();

    // 1. Flush offline pending scrobbles.
    let pending_before = lastfm::pending_count();
    if pending_before > 0 {
        if dry_run {
            summary.scrobbles_flushed = pending_before;
        } else {
            let report = lastfm::flush_pending(&session)
                .await
                .context("flushing pending Last.fm scrobbles")?;
            summary.scrobbles_flushed = report.submitted;
        }
    }

    if scrobbles_only {
        return Ok(summary);
    }

    // Default to pushing TIDAL liked songs -> Last.fm loved tracks if neither direction is explicitly specified.
    let do_push = push_loved || !pull_loved;
    let do_pull = pull_loved;

    let tidal_client = api::authenticated_client(config)?;
    let tidal_favorites = fetch_all_tidal_favorite_tracks(&tidal_client).await?;
    let lastfm_loved = lastfm::get_loved_tracks(&session, 10)
        .await
        .context("fetching Last.fm loved tracks")?;

    let lastfm_keys: HashSet<(String, String)> = lastfm_loved
        .iter()
        .map(|t| lastfm::normalize_track_key(&t.artist, &t.track))
        .collect();

    let mut tidal_keys: HashSet<(String, String)> = tidal_favorites
        .iter()
        .map(|t| {
            let artist = output::artists_line(&t.artists);
            lastfm::normalize_track_key(&artist, &t.title)
        })
        .collect();

    if do_push {
        for track in &tidal_favorites {
            let artist = output::artists_line(&track.artists);
            let key = lastfm::normalize_track_key(&artist, &track.title);
            if lastfm_keys.contains(&key) {
                summary.already_in_sync += 1;
                continue;
            }
            if !dry_run {
                lastfm::love_track(&session, &artist, &track.title)
                    .await
                    .with_context(|| {
                        format!("loving \"{}\" by {artist} on Last.fm", track.title)
                    })?;
            }
            summary.loved_pushed += 1;
        }
    }

    if do_pull {
        for loved in &lastfm_loved {
            let key = lastfm::normalize_track_key(&loved.artist, &loved.track);
            if tidal_keys.contains(&key) {
                summary.already_in_sync += 1;
                continue;
            }
            let query = format!("{} {}", loved.artist, loved.track);
            let mut search = SearchQuery::new(&query);
            search.limit = Some(5);
            search.search_types = Some(vec![ResourceType::Track]);
            let matched = match tidal_client.search(search).await {
                Ok(results) => results.tracks.items.into_iter().find(|t| {
                    let a = output::artists_line(&t.artists);
                    lastfm::normalize_track_key(&a, &t.title) == key
                }),
                Err(_) => None,
            };

            if let Some(track) = matched {
                if !dry_run {
                    tidal_client
                        .add_favorite_track(track.id)
                        .await
                        .with_context(|| {
                            format!("adding \"{}\" to TIDAL favorites", track.title)
                        })?;
                }
                tidal_keys.insert(key);
                summary.loved_pulled += 1;
            } else {
                summary.unmatched_pull += 1;
            }
        }
    }

    Ok(summary)
}

pub async fn sync(
    config: &Config,
    scrobbles_only: bool,
    push_loved: bool,
    pull_loved: bool,
    dry_run: bool,
) -> Result<()> {
    let summary = run_sync(config, scrobbles_only, push_loved, pull_loved, dry_run).await?;
    let prefix = if dry_run { "[dry-run] " } else { "" };

    println!(
        "{prefix}Last.fm sync complete: {} scrobble(s) flushed, {} loved pushed to Last.fm, {} loved pulled to TIDAL ({} already in sync).",
        summary.scrobbles_flushed,
        summary.loved_pushed,
        summary.loved_pulled,
        summary.already_in_sync
    );
    if summary.unmatched_pull > 0 {
        println!(
            "{prefix}{} Last.fm loved track(s) had no exact match on TIDAL.",
            summary.unmatched_pull
        );
    }
    Ok(())
}
