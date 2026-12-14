<div align="center">

# ◆ termitide 🌊

**Self-contained Linux & Windows CLI + interactive Terminal UI for [TIDAL](https://tidal.com)**
with **built-in native audio playback**, **Last.fm scrobbling & sync**, **TIDAL Mixes & Radio**, and **reversible queue shuffle**.
*No `mpv` or external audio player required.*

[![Latest Release](https://img.shields.io/github/v/release/ThaylorLT/termitide?style=flat-square&color=39c5cf)](https://github.com/ThaylorLT/termitide/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-3fb950?style=flat-square)](Cargo.toml)
[![Platform](https://img.shields.io/badge/platform-Linux%20%7C%20Windows-8b949e?style=flat-square)](https://github.com/ThaylorLT/termitide/releases/latest)
[![Rust](https://img.shields.io/badge/built%20with-Rust-dea584?style=flat-square)](https://www.rust-lang.org/)

<br/>

![termitide Player Window](docs/screenshots/player-window.png)

</div>

---

## Screenshots

### Main Menu
![termitide Main Menu](docs/screenshots/main-menu.png)

### TIDAL Mixes & Radio
![termitide Mixes & Radio](docs/screenshots/mixes-radio.png)

---

## Features

- **Zero external player dependencies**: Streams and decodes TIDAL audio (FLAC, FLAC-in-MP4, AAC/MP4, MP3, Vorbis, WAV) directly in-process via pure-Rust `symphonia` + `rodio` (Windows WASAPI / Linux ALSA, PulseAudio & PipeWire). Playback runs in a detached background daemon (`termitide __daemon`) over local loopback IPC (`127.0.0.1`), so music keeps playing even after closing your terminal.
- **Lightweight native Rust footprint**: The TUI uses ~15 MB RAM (no Electron or browser engine).
- **OAuth2 Device Flow login & secure token storage**: `termitide auth login` stores tokens in `~/.config/termitide/tokens.json` (`0600` permissions on Linux) / `%APPDATA%\termitide\tokens.json` on Windows with automatic token refresh, plus interactive login right inside the TUI.
- **Dedicated Player Window** (Main Menu `[1]`, press `[w]` anywhere, or `termitide player window`):
  - **Synced & Plain Lyrics** (TIDAL `/v1/tracks/{id}/lyrics` with automatic `lrclib.net` fallback; highlights and auto-scrolls the active LRC line in real time)
  - **Next Up Preview** (`⏭ Next Up` card showing the upcoming track in the queue with artist, album, and duration)
  - **Live Play Progression** (real-time progress bar, elapsed/remaining/total time, interactive seeking `←`/`→`)
  - **Liked Songs Indicator & Toggle** (`♥ IN LIKED SONGS` / `♡ NOT IN LIKED SONGS`, press `[l]` to like/unlike instantly)
  - **Live Status Badges** (`▶ PLAYING`, quality tier, `⇄ SHUFFLE`, `♪ LAST.FM` / `♪ SCROBBLED`)
- **Phone Web Remote with QR Code** (Main Menu `[9]` or `termitide remote`):
  - Starts a lightweight local web server on your LAN with a scannable terminal QR code and pairing token
  - Control playback, seek, volume, shuffle, like, Track Radio, Next Up, Queue, Search, and Synced Lyrics directly from your phone browser (no app install required)
- **System Tray Icon (Windows & Linux)**:
  - The background audio daemon displays a Termitide tray icon with quick controls for **Play / Pause**, **Next**, **Previous**, and **Close App** (kills all background `termitide` processes cleanly)
- **Interactive Playlist Manager** (Main Menu `[2]` or `termitide tui --playlists`):
  - Browse all your playlists & inspect tracks (with `♥` liked indicators)
  - Create playlists (`c`), edit title/description (`e`), delete playlists (`Shift+D`)
  - Search TIDAL and add tracks directly to a playlist (`+`), add the currently playing track (`t`), or remove tracks (`d`)
  - Play an entire playlist (`P`), play starting from a specific track (`Enter`), or append to queue (`a`)
- **TIDAL Mixes & Radio** (Main Menu `[3]` or `termitide tui --mixes`):
  - Browse and play your personalized TIDAL mixes (`My Mixes`, `My Daily Discovery`, Artist/Track Mixes) via `termitide mix list|show|play` or the interactive Mixes TUI view
  - Launch **Track Radio** or **Artist Radio** (`termitide radio track|artist`, or press `r` on any track in the Player Window, Mixes, Search, or Queue)
- **Reversible Queue Shuffle**:
  - Toggle shuffle live (`termitide player shuffle [on|off]`, `termitide player queue shuffle`, `termitide play --shuffle`, or press `z` in the Player Window / Queue) — keeps the active track playing uninterrupted and restores original order when toggled off
- **Last.fm Scrobbling & Sync**:
  - Automatic **Now Playing** updates (`track.updateNowPlaying`) and **Scrobbling** (`track.scrobble` following Last.fm's ≥30s track & 50% / 4-minute real playback rule) inside the background audio daemon
  - **Offline Scrobble Queue** (`~/.config/termitide/lastfm_pending.json`): failed scrobbles are saved and automatically retried in batches of up to 50
  - **Loved-Track Sync**: liking/unliking tracks in the TUI or CLI automatically syncs to Last.fm (`track.love`/`track.unlove`), plus manual push/pull sync via `termitide lastfm sync`
  - Management toggles (`[s]`, `[v]`, `[y]`, `[u]`) right inside the Account screen
- **Full CLI compatibility** modeled after [Nicolas1912i/TidalCLI](https://github.com/Nicolas1912i/TidalCLI).

---

## Installation & Quick Start

Download the latest pre-built binary for Linux (`x86_64`) or Windows (`x86_64`) from the [**GitHub Releases**](https://github.com/ThaylorLT/termitide/releases/latest) page.

### Linux
```sh
tar -xzf termitide-v0.6.0-linux-x86_64.tar.gz
chmod +x termitide
./termitide path add        # Optional: installs binary to ~/.local/bin/termitide & adds ~/.local/bin to PATH
./termitide auth login      # OAuth2 device flow (opens your browser)
./termitide                 # Launch interactive Main Menu
./termitide player window   # Jump straight to the Player Window
```

### Windows (PowerShell / Windows Terminal)
```powershell
Expand-Archive termitide-v0.6.0-windows-x86_64.zip -DestinationPath .\termitide
cd .\termitide
.\termitide.exe path add       # Optional: installs to %LOCALAPPDATA%\Programs\termitide\termitide.exe & adds it to User PATH (run `termitide` without `.exe` from any folder)
.\termitide.exe auth login     # OAuth2 device flow (opens your browser)
.\termitide.exe                # Launch interactive Main Menu
.\termitide.exe player window  # Jump straight to the Player Window
```

---

## Building from Source

### Linux
Requires Rust (stable), `pkg-config`, `libasound2-dev` (ALSA), and `libdbus-1-dev` (MPRIS):
```sh
sudo apt install build-essential pkg-config libasound2-dev libdbus-1-dev
cargo build --release
# Output: target/release/termitide
```

### Windows (native or cross-compiled from Linux)
```sh
# Native on Windows (Visual Studio C++ Build Tools)
cargo build --release

# Cross-compile termitide.exe from Linux (requires gcc-mingw-w64-x86-64)
rustup target add x86_64-pc-windows-gnu
cargo build --release --target x86_64-pc-windows-gnu
# Output: target/x86_64-pc-windows-gnu/release/termitide.exe
```

---

## TUI Keybindings

| Context | Key | Action |
|---|---|---|
| Global | `w` | Open **Player Window** |
| Global | `m` / `Esc` | Return to **Main Menu** |
| Global | `Space` | Play / Pause toggle |
| Global | `Q` / `Ctrl+C` | Quit |
| Main Menu | `↑`/`↓` or `1`–`9`, `Enter` | Open Player Window, Playlists, Mixes & Radio, Search, Liked Songs, Queue, Account/Login, Keybindings, or Phone Remote (QR) |
| Player Window | `n` / `p` | Next / Previous track |
| Player Window | `z` | Toggle **Queue Shuffle** (`⇄ SHUFFLE`) |
| Player Window | `r` | Start **Track Radio** from the currently playing track |
| Player Window | `←` / `→` (`Shift` for ±15s) | Seek ±5s |
| Player Window | `+` / `-` | Volume up / down |
| Player Window | `l` / `f` | Toggle **Liked Songs** (`♥`, synced to Last.fm when enabled) |
| Player Window | `a` | Add current track to a playlist |
| Player Window | `↑` / `↓`, `c`, `R` | Scroll lyrics / re-enable auto-sync / refresh lyrics |
| Player Window | `s` / `Shift+K` | Stop playback / Force-kill all background processes |
| Playlists | `Tab` / `←` / `→` | Switch between Playlists & Tracks panes |
| Playlists | `c` / `e` / `Shift+D` | Create / Edit / Delete playlist |
| Playlists | `+` / `t` / `d` | Search & add track / Add currently playing track / Remove track |
| Playlists | `P` / `Enter` / `a` | Play playlist / Play from track / Queue |
| Mixes & Radio | `Tab` / `←` / `→` | Switch between Mixes & Tracks panes |
| Mixes & Radio | `Enter` / `P` / `z` | Play mix / Play from track / Play shuffled |
| Mixes & Radio | `r` / `a` / `l` / `R` | Start Track Radio / Queue / Toggle Like / Refresh mixes |
| Search | `←`/`→` or `1`–`6` | Filter by **Tracks**, **Artists**, **Albums**, **Playlists: All**, **User Playlists**, or **TIDAL Playlists** |
| Search | `Enter` / `g` / `A` / `r` | Play (or open **Artist Profile**) / Go to Artist Profile / Queue / Radio |
| Artist Profile | `1` / `2` / `3` | Switch between **Albums**, **EPs & Singles**, and **Top Tracks** |
| Artist Profile | `Tab` / `←` / `→`, `P`, `z`, `R` | Switch Releases/Tracks panes / Play release / Shuffle / Artist Radio |
| Liked Songs | `PgUp` / `PgDn` / `g` / `G` | Fast page / jump to top or bottom of all liked songs |
| Queue | `Enter` / `z` / `r` | Jump to track / Toggle Shuffle / Start Track Radio |
| Account | `c` / `s` / `v` / `y` / `u` | Connect Last.fm (1-click) / Toggle scrobbling / Loved sync / Sync now / Disconnect |
| Account | `p` / `k` / `U` / `Shift+K` | PATH install / Keybindings / Self-update / Kill all background processes |
| Keybindings | `Enter` / `r` / `Shift+R` | Rebind selected action / Reset selected / Reset all (saved in `keybindings.json`, persists across updates) |
| Phone Remote | `Enter` / `s` / `r` / `i` / `f` | Start or stop background daemon / New QR token / Switch network device / Allow in OS firewall |

---

## CLI Commands

```sh
# System PATH, Process Control, Phone Remote & Self-Update
termitide path add           # Install binary as `termitide` into ~/.local/bin (Linux) or %LOCALAPPDATA%\Programs\termitide\termitide.exe (Windows) & add to PATH
termitide path status        # Check whether termitide is installed and active in PATH
termitide path remove        # Remove installed binary and PATH entry
termitide remote             # Start Phone Web Remote daemon in background & print scannable QR code (also `status | stop | firewall`)
termitide kill               # Stop & forcefully kill all background termitide processes (also `termitide player kill`)
termitide update --check     # Check if a newer GitHub Release is available
termitide update             # Download, verify SHA-256, and update in place

# Authentication (OAuth2 device flow)
termitide auth login
termitide auth status
termitide auth logout

# Last.fm Scrobbling & Sync (works out of the box — no API key setup required)
termitide lastfm login
termitide lastfm status
termitide lastfm enable | disable
termitide lastfm love-sync on | off
termitide lastfm sync                        # Flush offline scrobbles + push TIDAL likes -> Last.fm
termitide lastfm sync --scrobbles-only       # Flush queued offline scrobbles only
termitide lastfm sync --pull-loved           # Pull Last.fm loved tracks -> TIDAL Liked Songs
termitide lastfm sync --pull-loved --dry-run # Preview sync without modifying anything
termitide lastfm recent --limit 15
termitide lastfm logout

# TIDAL Mixes & Radio
termitide mix list
termitide mix show <mix-id>
termitide mix play <mix-id> [--shuffle]
termitide radio track                        # Track Radio from currently playing track
termitide radio track "aphex twin xtal"      # Track Radio by search query or track ID
termitide radio artist "boards of canada"    # Artist Radio by artist name or artist ID

# Search (with User & TIDAL playlist filtering)
termitide search "aphex twin"
termitide search "xtal" --type track --json
termitide search "chill" --type playlist --playlist-filter user
termitide search "chill" --type playlist --playlist-filter tidal

# Artist Profiles (Albums, EPs & Singles, Top Tracks)
termitide artist show "aphex twin"
termitide artist albums "aphex twin"
termitide artist eps "aphex twin"
termitide artist tracks "aphex twin"

# Built-in Background Playback (no mpv required)
termitide play "windowlicker"
termitide play --track 16025251
termitide play --album 61799588 --shuffle
termitide play --playlist <uuid> --shuffle
termitide play --mix <mix-id>
termitide play --radio-track 16025251
termitide play --radio-artist 3566039
termitide player status
termitide player pause | resume | toggle | next | prev | stop
termitide player shuffle [on|off]
termitide player seek +15
termitide player volume 60
termitide player lyrics
termitide player queue
termitide player queue add "xtal"
termitide player queue shuffle [on|off]

# Playlists
termitide playlist list
termitide playlist show <uuid>
termitide playlist create "Late Night" --description "Chill"
termitide playlist edit <uuid> --title "Midnight Mix" --description "Updated"
termitide playlist add <uuid> --track 16025251
termitide playlist remove <uuid> --track 16025251
termitide playlist delete <uuid>

# Favorites (Liked Songs — paginated, fetches all tracks)
termitide favorites tracks | albums | artists
termitide favorites add --track 16023303
termitide favorites remove --track 16023303

# Control TIDAL Desktop App (Linux MPRIS / Windows media keys)
termitide app play-pause | next | prev
```

---

## License

Licensed under the **MIT License** (see [Cargo.toml](Cargo.toml)).

---

## Disclaimer

This project was developed with the assistance of AI coding tools under human direction, review, and testing.
`termitide` is an unofficial, independent client and is not affiliated with, endorsed by, or connected to TIDAL or Last.fm.
