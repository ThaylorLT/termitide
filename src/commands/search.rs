use crate::cli::SearchKind;
use crate::output;
use anyhow::{bail, Context, Result};
use tidalrs::{ResourceType, SearchQuery, TidalClient};

pub async fn run(
    client: &TidalClient,
    query: &[String],
    kind: SearchKind,
    limit: u32,
    json: bool,
) -> Result<()> {
    let query = query.join(" ");
    if query.trim().is_empty() {
        bail!("empty search query");
    }

    let mut search = SearchQuery::new(&query);
    search.limit = Some(limit);
    search.search_types = match kind {
        SearchKind::All => None,
        SearchKind::Track => Some(vec![ResourceType::Track]),
        SearchKind::Album => Some(vec![ResourceType::Album]),
        SearchKind::Artist => Some(vec![ResourceType::Artist]),
        SearchKind::Playlist => Some(vec![ResourceType::Playlist]),
    };

    let results = client.search(search).await.context("searching TIDAL")?;

    if json {
        return output::print_json(&results);
    }

    if !results.tracks.items.is_empty() {
        println!("Tracks:");
        output::print_tracks(&results.tracks.items);
    }
    if !results.albums.items.is_empty() {
        println!("Albums:");
        output::print_albums(&results.albums.items);
    }
    if !results.artists.items.is_empty() {
        println!("Artists:");
        output::print_artists(&results.artists.items);
    }
    if !results.playlists.items.is_empty() {
        println!("Playlists:");
        output::print_playlists(&results.playlists.items);
    }
    if results.max_total() == 0 {
        println!("No results for \"{query}\".");
    }
    Ok(())
}
