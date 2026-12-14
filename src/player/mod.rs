pub mod dash;
pub mod decoder;
pub mod engine;
pub mod ipc;
pub mod mediakeys;
pub mod queue;
pub mod systray;

use crate::api;
use crate::cli::PlayArgs;
use crate::config::{self, Config};
use anyhow::{bail, Context, Result};
use tidalrs::{AudioQuality, ResourceType, SearchQuery, TidalClient, Track};

pub const MAX_QUEUE: usize = 500;

/// Turn play arguments into the list of tracks to queue.
pub async fn collect_tracks(
    config: &Config,
    client: &TidalClient,
    args: &PlayArgs,
) -> Result<Vec<Track>> {
    if let Some(id) = args.track {
        return Ok(vec![client.track(id).await.context("fetching track")?]);
    }
    if let Some(id) = args.album {
        let tracks = client
            .album_tracks(id, Some(0), Some(MAX_QUEUE as u32))
            .await
            .context("fetching album tracks")?;
        return Ok(tracks.items);
    }
    if let Some(uuid) = &args.playlist {
        let tracks = client
            .playlist_tracks(uuid, Some(0), Some(MAX_QUEUE as u32))
            .await
            .context("fetching playlist tracks")?;
        return Ok(tracks.items);
    }
    if let Some(mix_id) = &args.mix {
        return api::fetch_mix_tracks(config, client, mix_id)
            .await
            .context("fetching mix tracks");
    }
    if let Some(track_id) = args.radio_track {
        return api::fetch_track_radio(config, client, track_id, 50)
            .await
            .context("fetching track radio");
    }
    if let Some(artist_id) = args.radio_artist {
        return api::fetch_artist_radio(config, client, artist_id, 50)
            .await
            .context("fetching artist radio");
    }

    let query = args.query.join(" ");
    if query.trim().is_empty() {
        bail!(
            "nothing to play: pass a search query or one of --track/--album/--playlist/--mix/--radio-track/--radio-artist"
        );
    }
    let mut search = SearchQuery::new(&query);
    search.limit = Some(1);
    search.search_types = Some(vec![ResourceType::Track]);
    let results = client.search(search).await.context("searching TIDAL")?;
    let track = results
        .tracks
        .items
        .into_iter()
        .next()
        .with_context(|| format!("no tracks found for \"{query}\""))?;
    Ok(vec![track])
}

pub fn tracks_to_queue_items(tracks: &[Track]) -> Vec<queue::QueueItem> {
    tracks
        .iter()
        .take(MAX_QUEUE)
        .map(|track| queue::QueueItem {
            track_id: track.id,
            title: track.title.clone(),
            artist: crate::output::artists_line(&track.artists),
            album: track.album.title.clone(),
            duration: track.duration,
        })
        .collect()
}

/// Start playback of `tracks` in the built-in background audio engine,
/// optionally starting at `start_index` and optionally enabling/disabling shuffle.
pub fn play_tracks(
    tracks: &[Track],
    quality: AudioQuality,
    start_index: usize,
    shuffle: Option<bool>,
) -> Result<Vec<queue::QueueItem>> {
    if tracks.is_empty() {
        bail!("no tracks to play");
    }
    let clamped_start = start_index.min(tracks.len() - 1);
    let (slice, effective_start) = if tracks.len() > MAX_QUEUE && clamped_start >= MAX_QUEUE {
        (&tracks[clamped_start..], 0)
    } else {
        (tracks, clamped_start)
    };
    let metas = tracks_to_queue_items(slice);
    let mut client = ipc::PlayerClient::connect_or_spawn()?;
    client.load(
        metas.clone(),
        effective_start,
        config::quality_to_str(quality).to_string(),
        shuffle,
    )?;
    Ok(metas)
}

/// Append tracks to the built-in background audio player's queue.
pub fn append_tracks(tracks: &[Track], quality: AudioQuality) -> Result<Vec<queue::QueueItem>> {
    let metas = tracks_to_queue_items(tracks);
    if metas.is_empty() {
        bail!("no tracks to queue");
    }
    let mut client = ipc::PlayerClient::connect_or_spawn()?;
    client.append(metas.clone(), config::quality_to_str(quality).to_string())?;
    Ok(metas)
}
