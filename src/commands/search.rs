use crate::api::{self, PlaylistOrigin};
use crate::cli::{PlaylistFilter, SearchKind};
use crate::output;
use anyhow::{bail, Context, Result};
use tidalrs::{ResourceType, SearchQuery, TidalClient};

pub async fn run(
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
    let mut search = SearchQuery::new(&query);
    // Fetch extra items when filtering playlists so the filtered result still fills `limit`.
    let request_limit = if origin != PlaylistOrigin::All {
        limit.max(50).min(100)
    } else {
        limit
    };
    search.limit = Some(request_limit);
    search.include_user_playlists = Some(origin != PlaylistOrigin::Tidal);
    search.search_types = match kind {
        SearchKind::All => None,
        SearchKind::Track => Some(vec![ResourceType::Track]),
        SearchKind::Album => Some(vec![ResourceType::Album]),
        SearchKind::Artist => Some(vec![ResourceType::Artist]),
        SearchKind::Playlist => Some(vec![ResourceType::Playlist]),
    };

    let mut results = client.search(search).await.context("searching TIDAL")?;

    // Apply playlist origin filter (User vs TIDAL) and enforce the requested limit.
    results.playlists.items = api::filter_playlists_by_origin(results.playlists.items, origin);
    results.playlists.items.truncate(limit as usize);
    results.playlists.total = results.playlists.items.len();

    if origin != PlaylistOrigin::All {
        results.tracks.items.truncate(limit as usize);
        results.albums.items.truncate(limit as usize);
        results.artists.items.truncate(limit as usize);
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
