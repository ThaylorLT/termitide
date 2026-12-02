use crate::{api, config::Config, output};
use anyhow::{bail, Context, Result};
use tidalrs::{ResourceType, SearchQuery, TidalClient};

async fn resolve_artist_id(client: &TidalClient, target: &[String]) -> Result<u64> {
    let joined = target.join(" ");
    let trimmed = joined.trim();
    if trimmed.is_empty() {
        bail!("pass an artist ID or artist name");
    }
    if let Ok(id) = trimmed.parse::<u64>() {
        return Ok(id);
    }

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
    Ok(artist.id)
}

pub async fn show(
    config: &Config,
    client: &TidalClient,
    target: &[String],
    json: bool,
) -> Result<()> {
    let artist_id = resolve_artist_id(client, target).await?;
    let profile = api::fetch_artist_profile(config, client, artist_id).await?;

    if json {
        return output::print_json(&profile);
    }

    println!("Artist: {} (ID: {})", profile.artist.name, profile.artist.id);
    if !profile.artist.artist_roles.is_empty() {
        let roles: Vec<&str> = profile
            .artist
            .artist_roles
            .iter()
            .map(|r| r.category.as_str())
            .collect();
        println!("Roles:  {}", roles.join(", "));
    }
    if let Some(pop) = profile.artist.popularity {
        println!("Popularity: {pop}/100");
    }
    if let Some(bio) = &profile.bio {
        let snippet: String = bio.chars().take(280).collect();
        if bio.chars().count() > 280 {
            println!("Bio:    {snippet}…");
        } else {
            println!("Bio:    {snippet}");
        }
    }

    if !profile.top_tracks.is_empty() {
        println!("\nTop Tracks ({}):", profile.top_tracks.len());
        output::print_tracks(&profile.top_tracks);
    }

    if !profile.albums.is_empty() {
        println!("\nAlbums ({}):", profile.albums.len());
        output::print_albums(&profile.albums);
    } else {
        println!("\nAlbums: none");
    }

    if !profile.eps_and_singles.is_empty() {
        println!("\nEPs & Singles ({}):", profile.eps_and_singles.len());
        output::print_albums(&profile.eps_and_singles);
    } else {
        println!("\nEPs & Singles: none");
    }

    Ok(())
}

pub async fn albums(
    config: &Config,
    client: &TidalClient,
    target: &[String],
    json: bool,
) -> Result<()> {
    let artist_id = resolve_artist_id(client, target).await?;
    let profile = api::fetch_artist_profile(config, client, artist_id).await?;
    if json {
        return output::print_json(&profile.albums);
    }
    println!("Albums by {} ({}):", profile.artist.name, profile.albums.len());
    if profile.albums.is_empty() {
        println!("No albums found.");
    } else {
        output::print_albums(&profile.albums);
    }
    Ok(())
}

pub async fn eps(
    config: &Config,
    client: &TidalClient,
    target: &[String],
    json: bool,
) -> Result<()> {
    let artist_id = resolve_artist_id(client, target).await?;
    let profile = api::fetch_artist_profile(config, client, artist_id).await?;
    if json {
        return output::print_json(&profile.eps_and_singles);
    }
    println!(
        "EPs & Singles by {} ({}):",
        profile.artist.name,
        profile.eps_and_singles.len()
    );
    if profile.eps_and_singles.is_empty() {
        println!("No EPs or singles found.");
    } else {
        output::print_albums(&profile.eps_and_singles);
    }
    Ok(())
}

pub async fn tracks(
    config: &Config,
    client: &TidalClient,
    target: &[String],
    json: bool,
) -> Result<()> {
    let artist_id = resolve_artist_id(client, target).await?;
    let profile = api::fetch_artist_profile(config, client, artist_id).await?;
    if json {
        return output::print_json(&profile.top_tracks);
    }
    println!(
        "Top Tracks by {} ({}):",
        profile.artist.name,
        profile.top_tracks.len()
    );
    if profile.top_tracks.is_empty() {
        println!("No top tracks found.");
    } else {
        output::print_tracks(&profile.top_tracks);
    }
    Ok(())
}
