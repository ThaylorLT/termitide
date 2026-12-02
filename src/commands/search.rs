use crate::api::{self, PlaylistOrigin};
use crate::cli::{PlaylistFilter, SearchKind};
use crate::config::Config;
use crate::output;
use anyhow::{bail, Context, Result};
use tidalrs::{ResourceType, SearchQuery, TidalClient};

pub async fn run(
    config: &Config,
    client: &TidalClient,
    query: &[String],
    kind: SearchKind,
    playlist_filter: PlaylistFilter,
    limit: u32,
    json: bool,
) -> Result<()> {
    let query = query.join(" ");
    if query.trim().is_empty() {
        bail!("empty search query");
    }

    let origin: PlaylistOrigin = playlist_filter.into();
    let clamped_limit = limit.clamp(1, 50);

    if kind == SearchKind::Playlist {
        let playlists = api::search_playlists(config, client, &query, origin, clamped_limit).await?;
        if json {
            return output::print_json(&playlists);
        }
        if playlists.is_empty() {
            println!("No playlists found for \"{query}\".");
            return Ok(());
        }
        let heading = match origin {
            PlaylistOrigin::All => "Playlists:",
            PlaylistOrigin::User => "Playlists (User-created):",
            PlaylistOrigin::Tidal => "Playlists (TIDAL-created):",
        };
        println!("{heading}");
        output::print_playlists(&playlists);
        return Ok(());
    }

    let mut search = SearchQuery::new(&query);
    search.limit = Some(clamped_limit);
    search.search_types = match kind {
        SearchKind::All => Some(vec![
            ResourceType::Track,
            ResourceType::Album,
            ResourceType::Artist,
        ]),
        SearchKind::Track => Some(vec![ResourceType::Track]),
        SearchKind::Album => Some(vec![ResourceType::Album]),
        SearchKind::Artist => Some(vec![ResourceType::Artist]),
        SearchKind::Playlist => unreachable!(),
    };

    let mut results = client.search(search).await.context("searching TIDAL")?;

    if kind == SearchKind::All {
        if let Ok(playlists) =
            api::search_playlists(config, client, &query, origin, clamped_limit).await
        {
            results.playlists.total = playlists.len();
            results.playlists.items = playlists;
        }
    }

    if json {
        return output::print_json(&results);
    }

    let mut printed_any = false;
    if !results.tracks.items.is_empty() {
        println!("Tracks:");
        output::print_tracks(&results.tracks.items);
        printed_any = true;
    }
    if !results.albums.items.is_empty() {
        println!("Albums:");
        output::print_albums(&results.albums.items);
        printed_any = true;
    }
    if !results.artists.items.is_empty() {
        println!("Artists:");
        output::print_artists(&results.artists.items);
        printed_any = true;
    }
    if !results.playlists.items.is_empty() {
        let heading = match origin {
            PlaylistOrigin::All => "Playlists:",
            PlaylistOrigin::User => "Playlists (User-created):",
            PlaylistOrigin::Tidal => "Playlists (TIDAL-created):",
        };
        println!("{heading}");
        output::print_playlists(&results.playlists.items);
        printed_any = true;
    }
    if !printed_any {
        println!("No results for \"{query}\".");
    }
    Ok(())
}
