use crate::config;
use anyhow::{Context, Result};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// A single persisted TUI keybinding (serializable to `keybindings.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyBind {
    pub code: String,
    #[serde(default)]
    pub ctrl: bool,
    #[serde(default)]
    pub alt: bool,
}

impl KeyBind {
    pub fn simple(code: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            ctrl: false,
            alt: false,
        }
    }

    /// Convert a `crossterm::event::KeyEvent` into a persistable `KeyBind`.
    /// Returns `None` for non-bindable keys (e.g. `Esc`, `Ctrl+C`, modifier-only events).
    pub fn from_key_event(key: KeyEvent) -> Option<Self> {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);

        // Reserve Ctrl+C for emergency exit and Esc for canceling capture / going back.
        if ctrl && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C')) {
            return None;
        }
        if key.code == KeyCode::Esc {
            return None;
        }

        let code = match key.code {
            KeyCode::Char(' ') => "Space".to_string(),
            KeyCode::Char(c) => {
                if !ctrl && !alt && key.modifiers.contains(KeyModifiers::SHIFT) && c.is_ascii_lowercase() {
                    c.to_ascii_uppercase().to_string()
                } else {
                    c.to_string()
                }
            }
            KeyCode::Enter => "Enter".to_string(),
            KeyCode::Tab => "Tab".to_string(),
            KeyCode::BackTab => "BackTab".to_string(),
            KeyCode::Backspace => "Backspace".to_string(),
            KeyCode::Delete => "Delete".to_string(),
            KeyCode::Up => "Up".to_string(),
            KeyCode::Down => "Down".to_string(),
            KeyCode::Left => "Left".to_string(),
            KeyCode::Right => "Right".to_string(),
            KeyCode::PageUp => "PageUp".to_string(),
            KeyCode::PageDown => "PageDown".to_string(),
            KeyCode::Home => "Home".to_string(),
            KeyCode::End => "End".to_string(),
            KeyCode::F(n) => format!("F{n}"),
            _ => return None,
        };

        Some(Self { code, ctrl, alt })
    }

    /// Check whether an incoming terminal `KeyEvent` matches this binding.
    pub fn matches(&self, key: KeyEvent) -> bool {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        if ctrl != self.ctrl || alt != self.alt {
            return false;
        }

        match self.code.as_str() {
            "Space" => key.code == KeyCode::Char(' '),
            "Enter" => key.code == KeyCode::Enter,
            "Tab" => key.code == KeyCode::Tab,
            "BackTab" => key.code == KeyCode::BackTab,
            "Backspace" => key.code == KeyCode::Backspace,
            "Delete" => key.code == KeyCode::Delete,
            "Up" => key.code == KeyCode::Up,
            "Down" => key.code == KeyCode::Down,
            "Left" => key.code == KeyCode::Left,
            "Right" => key.code == KeyCode::Right,
            "PageUp" => key.code == KeyCode::PageUp,
            "PageDown" => key.code == KeyCode::PageDown,
            "Home" => key.code == KeyCode::Home,
            "End" => key.code == KeyCode::End,
            s if s.starts_with('F') => s[1..]
                .parse::<u8>()
                .ok()
                .is_some_and(|n| key.code == KeyCode::F(n)),
            s => {
                let mut chars = s.chars();
                let (Some(expected), None) = (chars.next(), chars.next()) else {
                    return false;
                };
                match key.code {
                    KeyCode::Char(actual) => {
                        if ctrl || alt {
                            actual.eq_ignore_ascii_case(&expected)
                        } else {
                            actual == expected
                        }
                    }
                    _ => false,
                }
            }
        }
    }

    /// Human-readable label for UI hints and the Rebind menu (e.g. `Space`, `←`, `Shift+K`, `Ctrl+n`).
    pub fn display_label(&self) -> String {
        let mut prefix = String::new();
        if self.ctrl {
            prefix.push_str("Ctrl+");
        }
        if self.alt {
            prefix.push_str("Alt+");
        }
        let base = match self.code.as_str() {
            "Left" => "←".to_string(),
            "Right" => "→".to_string(),
            "Up" => "↑".to_string(),
            "Down" => "↓".to_string(),
            "PageUp" => "PgUp".to_string(),
            "PageDown" => "PgDn".to_string(),
            s if !self.ctrl && !self.alt && s.len() == 1 => {
                let ch = s.chars().next().unwrap();
                if ch.is_ascii_uppercase() {
                    format!("Shift+{ch}")
                } else {
                    s.to_string()
                }
            }
            s => s.to_string(),
        };
        format!("{prefix}{base}")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindAction {
    // Global
    PlayPause,
    OpenPlayer,
    MainMenu,
    BackOrQuit,
    ForceQuit,
    // Playback
    NextTrack,
    PrevTrack,
    ToggleShuffle,
    SeekBack,
    SeekForward,
    VolumeUp,
    VolumeDown,
    StopPlayer,
    KillAll,
    // Library & Discovery
    ToggleLike,
    AddToPlaylist,
    TrackRadio,
    GoToArtist,
    LyricsAutoFollow,
}

impl BindAction {
    pub const ALL: [BindAction; 19] = [
        BindAction::PlayPause,
        BindAction::OpenPlayer,
        BindAction::MainMenu,
        BindAction::BackOrQuit,
        BindAction::ForceQuit,
        BindAction::NextTrack,
        BindAction::PrevTrack,
        BindAction::ToggleShuffle,
        BindAction::SeekBack,
        BindAction::SeekForward,
        BindAction::VolumeUp,
        BindAction::VolumeDown,
        BindAction::StopPlayer,
        BindAction::KillAll,
        BindAction::ToggleLike,
        BindAction::AddToPlaylist,
        BindAction::TrackRadio,
        BindAction::GoToArtist,
        BindAction::LyricsAutoFollow,
    ];

    pub fn category(self) -> &'static str {
        match self {
            Self::PlayPause
            | Self::OpenPlayer
            | Self::MainMenu
            | Self::BackOrQuit
            | Self::ForceQuit => "Global",
            Self::NextTrack
            | Self::PrevTrack
            | Self::ToggleShuffle
            | Self::SeekBack
            | Self::SeekForward
            | Self::VolumeUp
            | Self::VolumeDown
            | Self::StopPlayer
            | Self::KillAll => "Playback",
            Self::ToggleLike
            | Self::AddToPlaylist
            | Self::TrackRadio
            | Self::GoToArtist
            | Self::LyricsAutoFollow => "Library",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::PlayPause => "Play / Pause",
            Self::OpenPlayer => "Open Player Window",
            Self::MainMenu => "Return to Main Menu",
            Self::BackOrQuit => "Back / Quit (from Menu)",
            Self::ForceQuit => "Quit Immediately",
            Self::NextTrack => "Next Track",
            Self::PrevTrack => "Previous Track",
            Self::ToggleShuffle => "Toggle Queue Shuffle",
            Self::SeekBack => "Seek Backward (-5s)",
            Self::SeekForward => "Seek Forward (+5s)",
            Self::VolumeUp => "Volume Up (+5%)",
            Self::VolumeDown => "Volume Down (-5%)",
            Self::StopPlayer => "Stop Playback",
            Self::KillAll => "Kill Background Processes",
            Self::ToggleLike => "Like / Unlike Track",
            Self::AddToPlaylist => "Add Track to Playlist",
            Self::TrackRadio => "Start Track / Artist Radio",
            Self::GoToArtist => "Open Artist Profile",
            Self::LyricsAutoFollow => "Lyrics Auto-Follow",
        }
    }

    pub fn default_bind(self) -> KeyBind {
        match self {
            Self::PlayPause => KeyBind::simple("Space"),
            Self::OpenPlayer => KeyBind::simple("w"),
            Self::MainMenu => KeyBind::simple("m"),
            Self::BackOrQuit => KeyBind::simple("q"),
            Self::ForceQuit => KeyBind::simple("Q"),
            Self::NextTrack => KeyBind::simple("n"),
            Self::PrevTrack => KeyBind::simple("p"),
            Self::ToggleShuffle => KeyBind::simple("z"),
            Self::SeekBack => KeyBind::simple("Left"),
            Self::SeekForward => KeyBind::simple("Right"),
            Self::VolumeUp => KeyBind::simple("+"),
            Self::VolumeDown => KeyBind::simple("-"),
            Self::StopPlayer => KeyBind::simple("s"),
            Self::KillAll => KeyBind::simple("K"),
            Self::ToggleLike => KeyBind::simple("l"),
            Self::AddToPlaylist => KeyBind::simple("a"),
            Self::TrackRadio => KeyBind::simple("r"),
            Self::GoToArtist => KeyBind::simple("g"),
            Self::LyricsAutoFollow => KeyBind::simple("c"),
        }
    }
}

fn def_play_pause() -> KeyBind {
    BindAction::PlayPause.default_bind()
}
fn def_open_player() -> KeyBind {
    BindAction::OpenPlayer.default_bind()
}
fn def_main_menu() -> KeyBind {
    BindAction::MainMenu.default_bind()
}
fn def_back_or_quit() -> KeyBind {
    BindAction::BackOrQuit.default_bind()
}
fn def_force_quit() -> KeyBind {
    BindAction::ForceQuit.default_bind()
}
fn def_next_track() -> KeyBind {
    BindAction::NextTrack.default_bind()
}
fn def_prev_track() -> KeyBind {
    BindAction::PrevTrack.default_bind()
}
fn def_toggle_shuffle() -> KeyBind {
    BindAction::ToggleShuffle.default_bind()
}
fn def_seek_back() -> KeyBind {
    BindAction::SeekBack.default_bind()
}
fn def_seek_forward() -> KeyBind {
    BindAction::SeekForward.default_bind()
}
fn def_volume_up() -> KeyBind {
    BindAction::VolumeUp.default_bind()
}
fn def_volume_down() -> KeyBind {
    BindAction::VolumeDown.default_bind()
}
fn def_stop_player() -> KeyBind {
    BindAction::StopPlayer.default_bind()
}
fn def_kill_all() -> KeyBind {
    BindAction::KillAll.default_bind()
}
fn def_toggle_like() -> KeyBind {
    BindAction::ToggleLike.default_bind()
}
fn def_add_to_playlist() -> KeyBind {
    BindAction::AddToPlaylist.default_bind()
}
fn def_track_radio() -> KeyBind {
    BindAction::TrackRadio.default_bind()
}
fn def_go_to_artist() -> KeyBind {
    BindAction::GoToArtist.default_bind()
}
fn def_lyrics_auto_follow() -> KeyBind {
    BindAction::LyricsAutoFollow.default_bind()
}

/// Persistent TUI keybinding configuration stored in `keybindings.json`.
/// Every field uses `#[serde(default = ...)]` so user bindings always survive updates.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyBindings {
    #[serde(default = "def_play_pause")]
    pub play_pause: KeyBind,
    #[serde(default = "def_open_player")]
    pub open_player: KeyBind,
    #[serde(default = "def_main_menu")]
    pub main_menu: KeyBind,
    #[serde(default = "def_back_or_quit")]
    pub back_or_quit: KeyBind,
    #[serde(default = "def_force_quit")]
    pub force_quit: KeyBind,
    #[serde(default = "def_next_track")]
    pub next_track: KeyBind,
    #[serde(default = "def_prev_track")]
    pub prev_track: KeyBind,
    #[serde(default = "def_toggle_shuffle")]
    pub toggle_shuffle: KeyBind,
    #[serde(default = "def_seek_back")]
    pub seek_back: KeyBind,
    #[serde(default = "def_seek_forward")]
    pub seek_forward: KeyBind,
    #[serde(default = "def_volume_up")]
    pub volume_up: KeyBind,
    #[serde(default = "def_volume_down")]
    pub volume_down: KeyBind,
    #[serde(default = "def_stop_player")]
    pub stop_player: KeyBind,
    #[serde(default = "def_kill_all")]
    pub kill_all: KeyBind,
    #[serde(default = "def_toggle_like")]
    pub toggle_like: KeyBind,
    #[serde(default = "def_add_to_playlist")]
    pub add_to_playlist: KeyBind,
    #[serde(default = "def_track_radio")]
    pub track_radio: KeyBind,
    #[serde(default = "def_go_to_artist")]
    pub go_to_artist: KeyBind,
    #[serde(default = "def_lyrics_auto_follow")]
    pub lyrics_auto_follow: KeyBind,
}

impl Default for KeyBindings {
    fn default() -> Self {
        Self {
            play_pause: def_play_pause(),
            open_player: def_open_player(),
            main_menu: def_main_menu(),
            back_or_quit: def_back_or_quit(),
            force_quit: def_force_quit(),
            next_track: def_next_track(),
            prev_track: def_prev_track(),
            toggle_shuffle: def_toggle_shuffle(),
            seek_back: def_seek_back(),
            seek_forward: def_seek_forward(),
            volume_up: def_volume_up(),
            volume_down: def_volume_down(),
            stop_player: def_stop_player(),
            kill_all: def_kill_all(),
            toggle_like: def_toggle_like(),
            add_to_playlist: def_add_to_playlist(),
            track_radio: def_track_radio(),
            go_to_artist: def_go_to_artist(),
            lyrics_auto_follow: def_lyrics_auto_follow(),
        }
    }
}

impl KeyBindings {
    pub fn load() -> Self {
        let Ok(path) = config::keybindings_path() else {
            return Self::default();
        };
        Self::load_from(&path).unwrap_or_default()
    }

    pub fn load_from(path: &Path) -> Result<Self> {
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("reading {}", path.display()))?;
        let parsed: Self = serde_json::from_str(&raw)
            .with_context(|| format!("parsing {}", path.display()))?;
        Ok(parsed)
    }

    pub fn save(&self) -> Result<()> {
        let path = config::keybindings_path()?;
        self.save_to(&path)
    }

    pub fn save_to(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let body = serde_json::to_string_pretty(self)?;
        std::fs::write(path, body).with_context(|| format!("writing {}", path.display()))?;
        Ok(())
    }

    pub fn get(&self, action: BindAction) -> &KeyBind {
        match action {
            BindAction::PlayPause => &self.play_pause,
            BindAction::OpenPlayer => &self.open_player,
            BindAction::MainMenu => &self.main_menu,
            BindAction::BackOrQuit => &self.back_or_quit,
            BindAction::ForceQuit => &self.force_quit,
            BindAction::NextTrack => &self.next_track,
            BindAction::PrevTrack => &self.prev_track,
            BindAction::ToggleShuffle => &self.toggle_shuffle,
            BindAction::SeekBack => &self.seek_back,
            BindAction::SeekForward => &self.seek_forward,
            BindAction::VolumeUp => &self.volume_up,
            BindAction::VolumeDown => &self.volume_down,
            BindAction::StopPlayer => &self.stop_player,
            BindAction::KillAll => &self.kill_all,
            BindAction::ToggleLike => &self.toggle_like,
            BindAction::AddToPlaylist => &self.add_to_playlist,
            BindAction::TrackRadio => &self.track_radio,
            BindAction::GoToArtist => &self.go_to_artist,
            BindAction::LyricsAutoFollow => &self.lyrics_auto_follow,
        }
    }

    pub fn set(&mut self, action: BindAction, bind: KeyBind) {
        match action {
            BindAction::PlayPause => self.play_pause = bind,
            BindAction::OpenPlayer => self.open_player = bind,
            BindAction::MainMenu => self.main_menu = bind,
            BindAction::BackOrQuit => self.back_or_quit = bind,
            BindAction::ForceQuit => self.force_quit = bind,
            BindAction::NextTrack => self.next_track = bind,
            BindAction::PrevTrack => self.prev_track = bind,
            BindAction::ToggleShuffle => self.toggle_shuffle = bind,
            BindAction::SeekBack => self.seek_back = bind,
            BindAction::SeekForward => self.seek_forward = bind,
            BindAction::VolumeUp => self.volume_up = bind,
            BindAction::VolumeDown => self.volume_down = bind,
            BindAction::StopPlayer => self.stop_player = bind,
            BindAction::KillAll => self.kill_all = bind,
            BindAction::ToggleLike => self.toggle_like = bind,
            BindAction::AddToPlaylist => self.add_to_playlist = bind,
            BindAction::TrackRadio => self.track_radio = bind,
            BindAction::GoToArtist => self.go_to_artist = bind,
            BindAction::LyricsAutoFollow => self.lyrics_auto_follow = bind,
        }
    }

    pub fn matches(&self, action: BindAction, key: KeyEvent) -> bool {
        self.get(action).matches(key)
    }

    pub fn label(&self, action: BindAction) -> String {
        self.get(action).display_label()
    }

    pub fn is_custom(&self, action: BindAction) -> bool {
        self.get(action) != &action.default_bind()
    }

    pub fn reset_one(&mut self, action: BindAction) {
        self.set(action, action.default_bind());
    }

    pub fn reset_all(&mut self) {
        *self = Self::default();
    }

    /// Find another action that currently uses the exact same keybinding.
    pub fn find_conflict(&self, action: BindAction, bind: &KeyBind) -> Option<BindAction> {
        BindAction::ALL
            .into_iter()
            .find(|&other| other != action && self.get(other) == bind)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keybindings_persist_and_preserve_defaults_on_partial_json() {
        let tmp = std::env::temp_dir().join(format!("termitide_kb_test_{}.json", std::process::id()));
        let _ = std::fs::remove_file(&tmp);

        let mut kb = KeyBindings::default();
        kb.set(BindAction::PlayPause, KeyBind::simple("p"));
        kb.set(
            BindAction::NextTrack,
            KeyBind {
                code: "Right".into(),
                ctrl: true,
                alt: false,
            },
        );
        kb.save_to(&tmp).unwrap();

        let loaded = KeyBindings::load_from(&tmp).unwrap();
        assert_eq!(loaded.play_pause, KeyBind::simple("p"));
        assert!(loaded.is_custom(BindAction::PlayPause));
        assert_eq!(loaded.next_track.display_label(), "Ctrl+→");
        assert!(!loaded.is_custom(BindAction::ToggleShuffle));

        // Partial JSON from an older version loads cleanly with defaults for new fields
        std::fs::write(&tmp, r#"{ "play_pause": { "code": "k" } }"#).unwrap();
        let partial = KeyBindings::load_from(&tmp).unwrap();
        assert_eq!(partial.play_pause, KeyBind::simple("k"));
        assert_eq!(partial.toggle_shuffle, BindAction::ToggleShuffle.default_bind());

        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn keybind_event_capture_and_matching() {
        let ctrl_n = KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL);
        let bind = KeyBind::from_key_event(ctrl_n).unwrap();
        assert_eq!(bind.display_label(), "Ctrl+n");
        assert!(bind.matches(ctrl_n));
        assert!(!bind.matches(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE)));

        // Esc and Ctrl+C are reserved and cannot be captured
        assert!(KeyBind::from_key_event(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)).is_none());
        assert!(
            KeyBind::from_key_event(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL))
                .is_none()
        );
    }
}
