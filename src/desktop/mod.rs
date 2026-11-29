use anyhow::Result;

#[derive(Copy, Clone, Debug)]
pub enum MediaAction {
    PlayPause,
    Next,
    Prev,
}

#[cfg(windows)]
pub fn send(action: MediaAction) -> Result<()> {
    use anyhow::Context;
    use enigo::{Direction, Enigo, Key, Keyboard, Settings};

    let mut enigo = Enigo::new(&Settings::default())
        .context("could not initialize Windows media key synthesis")?;
    let key = match action {
        MediaAction::PlayPause => Key::MediaPlayPause,
        MediaAction::Next => Key::MediaNextTrack,
        MediaAction::Prev => Key::MediaPrevTrack,
    };
    enigo
        .key(key, Direction::Click)
        .context("failed to send the media key")?;
    Ok(())
}

#[cfg(target_os = "linux")]
fn find_tidal_mpris() -> Result<mpris::Player> {
    use anyhow::Context;
    let finder = mpris::PlayerFinder::new().context("could not connect to D-Bus")?;
    let players = finder.find_all().context("listing MPRIS players")?;
    players
        .into_iter()
        .find(|p| {
            p.identity().to_lowercase().contains("tidal")
                || p.bus_name().to_lowercase().contains("tidal")
        })
        .context(
            "no TIDAL MPRIS player found — is the TIDAL desktop app (e.g. tidal-hifi) running?",
        )
}

#[cfg(target_os = "linux")]
pub fn send(action: MediaAction) -> Result<()> {
    use anyhow::Context;
    let player = find_tidal_mpris()?;
    match action {
        MediaAction::PlayPause => player.play_pause().context("sending play/pause")?,
        MediaAction::Next => player.next().context("sending next")?,
        MediaAction::Prev => player.previous().context("sending previous")?,
    }
    Ok(())
}

#[cfg(target_os = "linux")]
pub fn status() -> Result<()> {
    use anyhow::Context;
    let player = find_tidal_mpris()?;
    let status = player
        .get_playback_status()
        .context("reading playback status")?;
    let metadata = player.get_metadata().context("reading metadata")?;
    let title = metadata.title().unwrap_or("<unknown>");
    let artists = metadata.artists().map(|a| a.join(", ")).unwrap_or_default();
    println!("{status:?}: {title} — {artists}");
    Ok(())
}

#[cfg(windows)]
pub fn status() -> Result<()> {
    anyhow::bail!("`termitide app status` is only supported on Linux (MPRIS); use `termitide player status` for built-in playback")
}
