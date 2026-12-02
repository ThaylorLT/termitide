use comfy_table::{presets::UTF8_FULL_CONDENSED, ContentArrangement, Table};
use tidalrs::{Album, Artist, Playlist, Track};

pub fn fmt_duration(seconds: u32) -> String {
    let (h, m, s) = (seconds / 3600, (seconds % 3600) / 60, seconds % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

pub fn artists_line(artists: &[tidalrs::ArtistSummary]) -> String {
    artists
        .iter()
        .map(|a| a.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

fn new_table(headers: Vec<&str>) -> Table {
    let mut table = Table::new();
    table
        .load_preset(UTF8_FULL_CONDENSED)
        .set_content_arrangement(ContentArrangement::Dynamic)
        .set_header(headers);
    table
}

pub fn print_tracks(tracks: &[Track]) {
    let mut table = new_table(vec!["ID", "Title", "Artist", "Album", "Dur"]);
    for t in tracks {
        table.add_row(vec![
            t.id.to_string(),
            t.title.clone(),
            artists_line(&t.artists),
            t.album.title.clone(),
            fmt_duration(t.duration),
        ]);
    }
    println!("{table}");
}

pub fn print_albums(albums: &[Album]) {
    let mut table = new_table(vec!["ID", "Title", "Artist", "Type", "Tracks", "Released"]);
    for a in albums {
        table.add_row(vec![
            a.id.to_string(),
            a.title.clone(),
            artists_line(&a.artists),
            crate::api::album_type_label(a.album_type).to_string(),
            a.number_of_tracks.to_string(),
            a.release_date.clone().unwrap_or_default(),
        ]);
    }
    println!("{table}");
}

pub fn print_artists(artists: &[Artist]) {
    let mut table = new_table(vec!["ID", "Name"]);
    for a in artists {
        table.add_row(vec![a.id.to_string(), a.name.clone()]);
    }
    println!("{table}");
}

pub fn print_playlists(playlists: &[Playlist]) {
    let mut table = new_table(vec!["UUID", "Title", "Creator", "Tracks", "Dur", "Updated"]);
    for p in playlists {
        table.add_row(vec![
            p.uuid.clone(),
            p.title.clone(),
            crate::api::playlist_origin_label(p).to_string(),
            p.number_of_tracks.to_string(),
            fmt_duration(p.duration),
            p.last_updated.clone(),
        ]);
    }
    println!("{table}");
}

pub fn print_json<T: serde::Serialize>(value: &T) -> anyhow::Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_short_and_long_durations() {
        assert_eq!(fmt_duration(0), "0:00");
        assert_eq!(fmt_duration(5), "0:05");
        assert_eq!(fmt_duration(185), "3:05");
        assert_eq!(fmt_duration(3661), "1:01:01");
    }
}
