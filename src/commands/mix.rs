use crate::{api, config::Config, output, player};
use anyhow::{Context, Result};
use comfy_table::{presets::UTF8_FULL_CONDENSED, Table};
use tidalrs::{AudioQuality, TidalClient};

pub async fn list(config: &Config, client: &TidalClient, json: bool) -> Result<()> {
    let mixes = api::fetch_user_mixes(config, client)
        .await
        .context("fetching TIDAL mixes")?;
    if json {
        return output::print_json(&mixes);
    }
    if mixes.is_empty() {
        println!("No TIDAL mixes found for your account.");
        return Ok(());
    }

    let mut table = Table::new();
    table.load_preset(UTF8_FULL_CONDENSED);
    table.set_header(["Mix ID", "Title", "Type", "Subtitle"]);
    for mix in mixes {
        table.add_row([mix.id, mix.title, mix.mix_type, mix.subtitle]);
    }
    println!("{table}");
    Ok(())
}

pub async fn show(config: &Config, client: &TidalClient, mix_id: &str, json: bool) -> Result<()> {
    let tracks = api::fetch_mix_tracks(config, client, mix_id)
        .await
        .with_context(|| format!("fetching tracks for mix {mix_id}"))?;
    if json {
        return output::print_json(&tracks);
    }
    if tracks.is_empty() {
        println!("Mix {mix_id} has no tracks.");
        return Ok(());
    }
    output::print_tracks(&tracks);
    Ok(())
}

pub async fn play(
    config: &Config,
    client: &TidalClient,
    mix_id: &str,
    quality: AudioQuality,
    shuffle: bool,
) -> Result<()> {
    let tracks = api::fetch_mix_tracks(config, client, mix_id)
        .await
        .with_context(|| format!("fetching tracks for mix {mix_id}"))?;
    let metas = player::play_tracks(&tracks, quality, 0, if shuffle { Some(true) } else { None })?;
    let first = &metas[0];
    println!("Playing mix {mix_id}: {} — {}", first.title, first.artist);
    println!(
        "Queued {} track(s){}.",
        metas.len(),
        if shuffle { " (shuffled)" } else { "" }
    );
    Ok(())
}
