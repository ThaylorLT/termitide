use crate::{api, config::Config, output};
use anyhow::{Context, Result};
use tidalrs::TidalClient;

pub async fn list(client: &TidalClient, json: bool) -> Result<()> {
    let playlists = client
        .user_playlists(Some(0), Some(100))
        .await
        .context("fetching your playlists")?;
    if json {
        return output::print_json(&playlists.items);
    }
    if playlists.items.is_empty() {
        println!("You have no playlists.");
    } else {
        output::print_playlists(&playlists.items);
    }
    Ok(())
}

pub async fn show(client: &TidalClient, id: &str, json: bool) -> Result<()> {
    let playlist = client.playlist(id).await.context("fetching playlist")?;
    let tracks = client
        .playlist_tracks(id, Some(0), Some(100))
        .await
        .context("fetching playlist tracks")?;

    if json {
        return output::print_json(&serde_json::json!({
            "playlist": playlist,
            "tracks": tracks.items,
        }));
    }

    println!(
        "{} — {} tracks, {} ({})",
        playlist.title,
        playlist.number_of_tracks,
        output::fmt_duration(playlist.duration),
        playlist.uuid,
    );
    if !playlist.description.is_empty() {
        println!("{}", playlist.description);
    }
    output::print_tracks(&tracks.items);
    if tracks.total > tracks.items.len() {
        println!(
            "(showing first {} of {} tracks)",
            tracks.items.len(),
            tracks.total
        );
    }
    Ok(())
}

pub async fn create(
    client: &TidalClient,
    name: &str,
    description: &str,
    json: bool,
) -> Result<()> {
    let playlist = client
        .create_playlist(name, description)
        .await
        .context("creating playlist")?;
    if json {
        return output::print_json(&playlist);
    }
    println!("Created \"{}\" ({})", playlist.title, playlist.uuid);
    Ok(())
}

pub async fn edit(
    config: &Config,
    client: &TidalClient,
    id: &str,
    title: Option<&str>,
    description: Option<&str>,
) -> Result<()> {
    let existing = client.playlist(id).await.context("fetching playlist")?;
    let new_title = title.unwrap_or(&existing.title);
    let new_desc = description.unwrap_or(&existing.description);
    api::edit_playlist(config, id, new_title, new_desc).await?;
    println!("Updated playlist \"{new_title}\" ({id}).");
    Ok(())
}

pub async fn delete(config: &Config, id: &str) -> Result<()> {
    api::delete_playlist(config, id).await?;
    println!("Deleted playlist {id}.");
    Ok(())
}

/// Playlist mutations need the current ETag for optimistic concurrency.
pub async fn fresh_etag(client: &TidalClient, id: &str) -> Result<String> {
    let tracks = client
        .playlist_tracks(id, Some(0), Some(1))
        .await
        .context("fetching playlist state")?;
    tracks
        .etag
        .context("TIDAL did not return an ETag for the playlist")
}

pub async fn add(client: &TidalClient, id: &str, tracks: Vec<u64>) -> Result<()> {
    let etag = fresh_etag(client, id).await?;
    let count = tracks.len();
    client
        .add_tracks_to_playlist(id, &etag, tracks, false)
        .await
        .context("adding tracks to playlist")?;
    println!("Added {count} track(s).");
    Ok(())
}

pub async fn remove(client: &TidalClient, id: &str, track: u64) -> Result<()> {
    let etag = fresh_etag(client, id).await?;
    client
        .remove_track_from_playlist(id, &etag, track)
        .await
        .context("removing track from playlist")?;
    println!("Removed track {track}.");
    Ok(())
}
