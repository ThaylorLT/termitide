use crate::cli::FavoriteItem;
use crate::output;
use anyhow::{Context, Result};
use tidalrs::TidalClient;

pub async fn tracks(client: &TidalClient, json: bool) -> Result<()> {
    let favorites = client
        .favorite_tracks(Some(0), Some(100), None, None)
        .await
        .context("fetching favorite tracks")?;
    let items: Vec<_> = favorites.items.into_iter().map(|f| f.item).collect();
    if json {
        return output::print_json(&items);
    }
    if items.is_empty() {
        println!("No favorite tracks.");
    } else {
        output::print_tracks(&items);
    }
    Ok(())
}

pub async fn albums(client: &TidalClient, json: bool) -> Result<()> {
    let favorites = client
        .favorite_albums(Some(0), Some(100), None, None)
        .await
        .context("fetching favorite albums")?;
    let items: Vec<_> = favorites.items.into_iter().map(|f| f.item).collect();
    if json {
        return output::print_json(&items);
    }
    if items.is_empty() {
        println!("No favorite albums.");
    } else {
        output::print_albums(&items);
    }
    Ok(())
}

pub async fn artists(client: &TidalClient, json: bool) -> Result<()> {
    let favorites = client
        .favorite_artists(Some(0), Some(100), None, None)
        .await
        .context("fetching favorite artists")?;
    let items: Vec<_> = favorites.items.into_iter().map(|f| f.item).collect();
    if json {
        return output::print_json(&items);
    }
    if items.is_empty() {
        println!("No favorite artists.");
    } else {
        output::print_artists(&items);
    }
    Ok(())
}

pub async fn add(client: &TidalClient, item: &FavoriteItem) -> Result<()> {
    if let Some(id) = item.track {
        client
            .add_favorite_track(id)
            .await
            .context("adding favorite track")?;
        println!("Track {id} added to favorites.");
    } else if let Some(id) = item.album {
        client
            .add_favorite_album(id)
            .await
            .context("adding favorite album")?;
        println!("Album {id} added to favorites.");
    } else if let Some(id) = item.artist {
        client
            .add_favorite_artist(id)
            .await
            .context("adding favorite artist")?;
        println!("Artist {id} added to favorites.");
    }
    Ok(())
}

pub async fn remove(client: &TidalClient, item: &FavoriteItem) -> Result<()> {
    if let Some(id) = item.track {
        client
            .remove_favorite_track(id)
            .await
            .context("removing favorite track")?;
        println!("Track {id} removed from favorites.");
    } else if let Some(id) = item.album {
        client
            .remove_favorite_album(id)
            .await
            .context("removing favorite album")?;
        println!("Album {id} removed from favorites.");
    } else if let Some(id) = item.artist {
        client
            .remove_favorite_artist(id)
            .await
            .context("removing favorite artist")?;
        println!("Artist {id} removed from favorites.");
    }
    Ok(())
}
