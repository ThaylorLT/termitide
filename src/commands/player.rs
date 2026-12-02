use crate::cli::PlayArgs;
use crate::config::Config;
use crate::lyrics;
use crate::output::fmt_duration;
use crate::player::{append_tracks, collect_tracks, ipc::PlayerClient, play_tracks, queue};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use tidalrs::{AudioQuality, TidalClient};

pub async fn play(
    config: &Config,
    client: &TidalClient,
    args: &PlayArgs,
    quality: AudioQuality,
) -> Result<()> {
    let tracks = collect_tracks(config, client, args).await?;
    let metas = play_tracks(
        &tracks,
        quality,
        0,
        if args.shuffle { Some(true) } else { None },
    )?;

    let first = &metas[0];
    println!("Playing: {} — {}", first.title, first.artist);
    if metas.len() > 1 {
        println!(
            "Queued {} tracks{}.",
            metas.len(),
            if args.shuffle { " (shuffled)" } else { "" }
        );
    }
    Ok(())
}

pub async fn queue_add(
    config: &Config,
    client: &TidalClient,
    args: &PlayArgs,
    quality: AudioQuality,
) -> Result<()> {
    let tracks = collect_tracks(config, client, args).await?;
    let metas = append_tracks(&tracks, quality)?;
    println!("Queued {} track(s).", metas.len());
    Ok(())
}

pub fn shuffle(enabled: Option<bool>) -> Result<()> {
    let active = PlayerClient::connect()?.set_shuffle(enabled)?;
    println!("Queue shuffle: {}.", if active { "ON" } else { "OFF" });
    Ok(())
}

pub fn pause() -> Result<()> {
    PlayerClient::connect()?.pause()?;
    println!("Paused.");
    Ok(())
}

pub fn resume() -> Result<()> {
    PlayerClient::connect()?.resume()?;
    println!("Resumed.");
    Ok(())
}

pub fn toggle() -> Result<()> {
    let paused = PlayerClient::connect()?.toggle()?;
    println!("{}", if paused { "Paused." } else { "Resumed." });
    Ok(())
}

pub fn next() -> Result<()> {
    PlayerClient::connect()?.next()?;
    println!("Skipped to next track.");
    Ok(())
}

pub fn prev() -> Result<()> {
    PlayerClient::connect()?.prev()?;
    println!("Went back to previous track.");
    Ok(())
}

pub fn seek(offset: &str) -> Result<()> {
    let trimmed = offset.trim();
    let mut player = PlayerClient::connect()?;
    if trimmed.starts_with('+') || trimmed.starts_with('-') {
        let delta: f64 = trimmed
            .parse()
            .with_context(|| format!("invalid relative seek offset: {offset}"))?;
        player.seek_relative(delta)?;
        println!("Seeked {delta:+.0}s.");
    } else {
        let pos: f64 = trimmed
            .parse()
            .with_context(|| format!("invalid seek position: {offset}"))?;
        player.seek_absolute(pos)?;
        println!("Seeked to {}.", fmt_duration(pos.max(0.0) as u32));
    }
    Ok(())
}

pub fn stop() -> Result<()> {
    PlayerClient::connect()?.quit();
    println!("Player stopped.");
    Ok(())
}

pub fn kill(json_output: bool) -> Result<()> {
    let summary = crate::player::ipc::kill_all_processes();
    if json_output {
        return crate::output::print_json(&summary);
    }
    if summary.stopped_gracefully && summary.killed_pids.is_empty() {
        println!("Stopped background player daemon.");
    } else if !summary.killed_pids.is_empty() {
        let pids: Vec<String> = summary.killed_pids.iter().map(u32::to_string).collect();
        println!(
            "Killed {} background termitide process(es) (PID: {}).",
            summary.killed_pids.len(),
            pids.join(", ")
        );
    } else {
        println!("No background termitide processes were running.");
    }
    Ok(())
}

pub fn volume(level: u8) -> Result<()> {
    let level = level.min(100);
    PlayerClient::connect()?.set_volume(level)?;
    println!("Volume set to {level}.");
    Ok(())
}

pub fn status(json_output: bool) -> Result<()> {
    let snap = PlayerClient::connect()?.status()?;
    let current = snap.current_track();

    if json_output {
        return crate::output::print_json(&json!({
            "paused": snap.paused,
            "buffering": snap.buffering,
            "shuffle": snap.shuffle,
            "position_seconds": snap.position_secs,
            "volume": snap.volume,
            "queue_index": snap.queue_index.map(Value::from).unwrap_or(Value::Null),
            "queue_length": snap.queue.len(),
            "track": current,
            "last_error": snap.last_error,
        }));
    }

    match current {
        Some(track) => {
            let elapsed = fmt_duration(snap.position_secs.max(0.0) as u32);
            let icon = if snap.buffering {
                "⏳"
            } else if snap.paused {
                "⏸"
            } else {
                "▶"
            };
            let shuffle_tag = if snap.shuffle { " [⇄ SHUFFLE]" } else { "" };
            println!(
                "{icon} {} — {} [{elapsed}/{}] ({}/{} in queue){shuffle_tag}",
                track.title,
                track.artist,
                fmt_duration(track.duration),
                snap.queue_index.unwrap_or(0) + 1,
                snap.queue.len(),
            );
            if let Some(err) = &snap.last_error {
                eprintln!("warning: {err}");
            }
        }
        None => println!("Player is idle (nothing loaded)."),
    }
    Ok(())
}

pub async fn show_lyrics(config: &Config, json_output: bool) -> Result<()> {
    let snap = PlayerClient::connect()?.status()?;
    let Some(track) = snap.current_track().cloned() else {
        bail!("Player is idle (no track loaded).");
    };

    let data = lyrics::fetch_lyrics(
        config,
        track.track_id,
        &track.title,
        &track.artist,
        track.duration,
    )
    .await?;

    if json_output {
        return crate::output::print_json(&json!({
            "track": track,
            "lyrics": data,
        }));
    }

    match data {
        Some(l) if !l.is_empty() => {
            println!("{} — {} [{}]\n", track.title, track.artist, l.provider);
            if !l.synced.is_empty() {
                for line in &l.synced {
                    println!("[{}] {}", fmt_duration(line.time_secs as u32), line.text);
                }
            } else {
                for line in &l.plain {
                    println!("{line}");
                }
            }
        }
        _ => println!(
            "No lyrics found for \"{} — {}\".",
            track.title, track.artist
        ),
    }
    Ok(())
}

pub fn queue_show(json_output: bool) -> Result<()> {
    let (pos, items) = match PlayerClient::try_connect().and_then(|mut c| c.status().ok()) {
        Some(snap) => (
            snap.queue_index.map(|i| i as i64).unwrap_or(-1),
            snap.queue,
        ),
        None => (-1, queue::load()),
    };

    if json_output {
        return crate::output::print_json(&json!({ "queue_index": pos, "items": items }));
    }
    if items.is_empty() {
        println!("Queue is empty.");
        return Ok(());
    }
    for (i, item) in items.iter().enumerate() {
        let marker = if i as i64 == pos { "▶" } else { " " };
        println!(
            "{marker} {:>3}. {} — {} [{}]",
            i + 1,
            item.title,
            item.artist,
            fmt_duration(item.duration),
        );
    }
    Ok(())
}
