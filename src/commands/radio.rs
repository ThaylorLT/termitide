use crate::{api, config::Config, output, player};
use anyhow::{bail, Context, Result};
use tidalrs::{AudioQuality, ResourceType, SearchQuery, TidalClient};

pub async fn track_radio(
    config: &Config,
    client: &TidalClient,
    target: &[String],
    limit: u32,
    quality: AudioQuality,
    shuffle: bool,
    list_only: bool,
    json: bool,
) -> Result<()> {
    let joined = target.join(" ");
    let trimmed = joined.trim();

    let (track_id, seed_label) = if trimmed.is_empty() {
        // Seed from currently playing track if no query/ID was supplied.
        let snap = player::ipc::PlayerClient::try_connect()
            .and_then(|mut c| c.status().ok())
            .and_then(|s| s.current_track().cloned());
        let Some(cur) = snap else {
            bail!(
                "no track specified and nothing is currently playing; pass a track ID or search query"
            );
        };
        (cur.track_id, format!("{} — {}", cur.title, cur.artist))
    } else if let Ok(id) = trimmed.parse::<u64>() {
        let label = client
            .track(id)
            .await
            .map(|t| format!("{} — {}", t.title, output::artists_line(&t.artists)))
            .unwrap_or_else(|_| format!("track {id}"));
        (id, label)
    } else {
        let mut search = SearchQuery::new(trimmed);
        search.limit = Some(1);
        search.search_types = Some(vec![ResourceType::Track]);
        let results = client.search(search).await.context("searching TIDAL")?;
        let track = results
            .tracks
            .items
            .into_iter()
            .next()
            .with_context(|| format!("no track found for \"{trimmed}\""))?;
        let label = format!("{} — {}", track.title, output::artists_line(&track.artists));
        (track.id, label)
    };

    let tracks = api::fetch_track_radio(config, client, track_id, limit).await?;
    if json {
        return output::print_json(&tracks);
    }
    if list_only {
        println!("Track Radio for {seed_label}:");
        output::print_tracks(&tracks);
        return Ok(());
    }

    let metas = player::play_tracks(&tracks, quality, 0, if shuffle { Some(true) } else { None })?;
    let first = &metas[0];
    println!("Started Track Radio ({seed_label})");
    println!("Playing: {} — {}", first.title, first.artist);
    println!(
        "Queued {} track(s){}.",
        metas.len(),
        if shuffle { " (shuffled)" } else { "" }
    );
    Ok(())
}

pub async fn artist_radio(
    config: &Config,
    client: &TidalClient,
    target: &[String],
    limit: u32,
    quality: AudioQuality,
    shuffle: bool,
    list_only: bool,
    json: bool,
) -> Result<()> {
    let joined = target.join(" ");
    let trimmed = joined.trim();
    if trimmed.is_empty() {
        bail!("pass an artist ID or artist name to start Artist Radio");
    }

    let (artist_id, seed_label) = if let Ok(id) = trimmed.parse::<u64>() {
        let label = client
            .artist(id)
            .await
            .map(|a| a.name)
            .unwrap_or_else(|_| format!("artist {id}"));
        (id, label)
    } else {
        let mut search = SearchQuery::new(trimmed);
        search.limit = Some(1);
        search.search_types = Some(vec![ResourceType::Artist]);
        let results = client.search(search).await.context("searching TIDAL")?;
        let artist = results
            .artists
            .items
            .into_iter()
            .next()
            .with_context(|| format!("no artist found for \"{trimmed}\""))?;
        (artist.id, artist.name)
    };

    let tracks = api::fetch_artist_radio(config, client, artist_id, limit).await?;
    if json {
        return output::print_json(&tracks);
    }
    if list_only {
        println!("Artist Radio for {seed_label}:");
        output::print_tracks(&tracks);
        return Ok(());
    }

    let metas = player::play_tracks(&tracks, quality, 0, if shuffle { Some(true) } else { None })?;
    let first = &metas[0];
    println!("Started Artist Radio ({seed_label})");
    println!("Playing: {} — {}", first.title, first.artist);
    println!(
        "Queued {} track(s){}.",
        metas.len(),
        if shuffle { " (shuffled)" } else { "" }
    );
    Ok(())
}
