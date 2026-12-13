use crate::api;
use crate::auth::{self, StoredAuth};
use crate::commands::playlist::fresh_etag;
use crate::config::Config;
use crate::install;
use crate::keybindings::{BindAction, KeyBind, KeyBindings};
use crate::lastfm::{self, LastFmSession};
use crate::lyrics::{self, LyricsData};
use crate::output::artists_line;
use crate::updater;
use crate::player::{
    self,
    ipc::{self, PlayerClient, PlayerSnapshot},
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::collections::HashSet;
use std::time::{Duration, Instant};
use tidalrs::{Album, Artist, AudioQuality, Playlist, ResourceType, SearchQuery, Track};
use tokio::sync::mpsc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    MainMenu,
    Player,
    Playlists,
    Mixes,
    Search,
    ArtistProfile,
    LikedSongs,
    Queue,
    Account,
    Keybindings,
    Remote,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchTab {
    Tracks,
    Artists,
    Albums,
    PlaylistsAll,
    PlaylistsUser,
    PlaylistsTidal,
}

impl SearchTab {
    pub const ALL: [SearchTab; 6] = [
        SearchTab::Tracks,
        SearchTab::Artists,
        SearchTab::Albums,
        SearchTab::PlaylistsAll,
        SearchTab::PlaylistsUser,
        SearchTab::PlaylistsTidal,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SearchTab::Tracks => "Tracks",
            SearchTab::Artists => "Artists",
            SearchTab::Albums => "Albums",
            SearchTab::PlaylistsAll => "Playlists: All",
            SearchTab::PlaylistsUser => "User Playlists",
            SearchTab::PlaylistsTidal => "TIDAL Playlists",
        }
    }

    pub fn next(self) -> Self {
        let idx = Self::ALL.iter().position(|&t| t == self).unwrap_or(0);
        Self::ALL[(idx + 1) % Self::ALL.len()]
    }

    pub fn prev(self) -> Self {
        let idx = Self::ALL.iter().position(|&t| t == self).unwrap_or(0);
        Self::ALL[(idx + Self::ALL.len() - 1) % Self::ALL.len()]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtistTab {
    Albums,
    Eps,
    TopTracks,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtistPane {
    Releases,
    Tracks,
}

#[derive(Debug, Clone, Default)]
pub struct TuiSearchResults {
    pub tracks: Vec<Track>,
    pub artists: Vec<Artist>,
    pub albums: Vec<Album>,
    pub playlists: Vec<Playlist>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaylistPane {
    List,
    Tracks,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MixPane {
    List,
    Tracks,
}

#[derive(Debug, Clone)]
pub enum LyricsState {
    Idle,
    Loading(u64),
    Loaded(LyricsData),
    NotFound(u64),
}

#[derive(Debug, Clone)]
pub enum DeviceLoginState {
    Idle,
    Starting,
    WaitingForBrowser {
        url: String,
        user_code: String,
        expires_at: Instant,
    },
    Failed(String),
}

#[derive(Debug, Clone)]
pub enum Modal {
    CreatePlaylist {
        title: String,
        description: String,
        active_field: usize, // 0 = title, 1 = description
    },
    EditPlaylist {
        uuid: String,
        title: String,
        description: String,
        active_field: usize,
    },
    ConfirmDeletePlaylist {
        uuid: String,
        title: String,
    },
    AddTrackSearch {
        playlist_uuid: String,
        playlist_title: String,
        query: String,
        results: Vec<Track>,
        selected: usize,
        searching: bool,
        input_focused: bool,
    },
    PickPlaylistForTrack {
        track_id: u64,
        track_title: String,
        selected: usize,
    },
}

/// Messages sent from background async tasks back to the TUI state machine.
pub enum BgEvent {
    PlayerSnapshot(PlayerSnapshot),
    LyricsLoaded {
        track_id: u64,
        result: Option<LyricsData>,
    },
    FavoriteIdsLoaded(Result<HashSet<u64>, String>),
    FavoriteTracksLoaded(Result<Vec<Track>, String>),
    PlaylistsLoaded(Result<Vec<Playlist>, String>),
    PlaylistTracksLoaded {
        uuid: String,
        result: Result<Vec<Track>, String>,
    },
    MixesLoaded(Result<Vec<api::TidalMix>, String>),
    MixTracksLoaded {
        mix_id: String,
        result: Result<Vec<Track>, String>,
    },
    SearchCompleted {
        tab: SearchTab,
        result: Result<TuiSearchResults, String>,
    },
    ArtistProfileLoaded {
        artist_id: u64,
        result: Result<api::ArtistProfile, String>,
    },
    ArtistAlbumTracksLoaded {
        album_id: u64,
        result: Result<Vec<Track>, String>,
    },
    AddTrackSearchCompleted(Result<Vec<Track>, String>),
    LikeToggled {
        track_id: u64,
        now_liked: bool,
        result: Result<(), String>,
    },
    PlaylistCreated(Result<Playlist, String>),
    PlaylistEdited(Result<String, String>),
    PlaylistDeleted(Result<String, String>),
    TrackAddedToPlaylist {
        playlist_uuid: String,
        result: Result<String, String>,
    },
    TrackRemovedFromPlaylist {
        playlist_uuid: String,
        result: Result<String, String>,
    },
    PlaybackStarted(Result<String, String>),
    DeviceFlowStarted(Result<(String, String, u64), String>),
    DeviceFlowFinished(Result<StoredAuth, String>),
    LastFmLoginStarted(Result<String, String>),
    LastFmLoginFinished(Result<LastFmSession, String>),
    LastFmSynced(Result<String, String>),
    UpdateFinished(Result<String, String>),
    RemoteStarted(Result<crate::remote::RemoteServerInfo, String>),
    RemoteStopped(Result<bool, String>),
    RemoteFirewallResult(Result<String, String>),
}

#[derive(Debug, Clone)]
pub enum LastFmLoginState {
    Idle,
    Starting,
    WaitingForBrowser { url: String },
    Failed(String),
}

pub const MAIN_MENU_ITEMS: &[(&str, &str, Screen)] = &[
    (
        "Player Window",
        "Now playing, Next Up, synced lyrics, play progression, shuffle & liked controls",
        Screen::Player,
    ),
    (
        "Playlists",
        "Browse playlists, create/edit/delete, add or remove tracks & play",
        Screen::Playlists,
    ),
    (
        "Mixes & Radio",
        "Browse personalized TIDAL mixes, play shuffled or launch Track Radio",
        Screen::Mixes,
    ),
    (
        "Search TIDAL",
        "Search tracks, artists (with profiles), albums & User/TIDAL playlists",
        Screen::Search,
    ),
    (
        "Liked Songs",
        "View and play all of your favorite tracks or toggle likes",
        Screen::LikedSongs,
    ),
    (
        "Playback Queue",
        "Inspect the active playback queue, toggle shuffle or jump to any track",
        Screen::Queue,
    ),
    (
        "Account & Login",
        "TIDAL OAuth2 login, 1-click Last.fm connect, PATH setup & self-update",
        Screen::Account,
    ),
    (
        "Keybindings",
        "Customize & save TUI keybindings (stored in keybindings.json, survives updates)",
        Screen::Keybindings,
    ),
    (
        "Phone Remote (QR)",
        "Scan QR code on your phone to control playback, queue, search & lyrics over Wi-Fi",
        Screen::Remote,
    ),
];

pub struct App {
    pub config: Config,
    pub quality: AudioQuality,
    pub quality_label: &'static str,
    pub tx: mpsc::UnboundedSender<BgEvent>,

    pub should_quit: bool,
    pub screen: Screen,
    pub menu_index: usize,
    pub modal: Option<Modal>,

    // Persistent TUI keybindings
    pub keybinds: KeyBindings,
    pub keybind_selected: usize,
    pub keybind_capturing: bool,

    // Phone Web Remote state (detached background daemon)
    pub remote_info: Option<crate::remote::RemoteServerInfo>,
    pub remote_starting: bool,

    // Auth, Last.fm & System state
    pub auth: Option<StoredAuth>,
    pub device_login: DeviceLoginState,
    pub lastfm: Option<LastFmSession>,
    pub lastfm_login: LastFmLoginState,
    pub lastfm_pending: usize,
    pub path_configured: bool,
    pub update_in_progress: bool,

    // Player & Lyrics state
    pub player: PlayerSnapshot,
    pub lyrics: LyricsState,
    pub lyrics_scroll: usize,
    pub lyrics_auto_scroll: bool,
    pub queue_selected: usize,

    // Liked songs state
    pub liked_ids: HashSet<u64>,
    pub liked_loaded: bool,
    pub liked_tracks: Vec<Track>,
    pub liked_tracks_loading: bool,
    pub liked_selected: usize,

    // Playlists state
    pub playlists: Vec<Playlist>,
    pub playlists_loading: bool,
    pub playlist_selected: usize,
    pub playlist_pane: PlaylistPane,
    pub loaded_playlist_uuid: Option<String>,
    pub playlist_tracks: Vec<Track>,
    pub playlist_tracks_loading: bool,
    pub playlist_track_selected: usize,

    // Mixes & Radio state
    pub mixes: Vec<api::TidalMix>,
    pub mixes_loading: bool,
    pub mix_selected: usize,
    pub mix_pane: MixPane,
    pub loaded_mix_id: Option<String>,
    pub mix_tracks: Vec<Track>,
    pub mix_tracks_loading: bool,
    pub mix_track_selected: usize,

    // Search state
    pub search_query: String,
    pub search_input_focused: bool,
    pub search_tab: SearchTab,
    pub search_results: Vec<Track>,
    pub search_artists: Vec<Artist>,
    pub search_albums: Vec<Album>,
    pub search_playlists: Vec<Playlist>,
    pub search_loading: bool,
    pub search_selected: usize,

    // Artist Profile state
    pub artist_return_screen: Screen,
    pub artist_profile: Option<api::ArtistProfile>,
    pub artist_loading_id: Option<u64>,
    pub artist_loading: bool,
    pub artist_tab: ArtistTab,
    pub artist_pane: ArtistPane,
    pub artist_album_selected: usize,
    pub artist_ep_selected: usize,
    pub artist_top_track_selected: usize,
    pub artist_loaded_album_id: Option<u64>,
    pub artist_album_tracks: Vec<Track>,
    pub artist_album_tracks_loading: bool,
    pub artist_album_track_selected: usize,

    // Toast / busy indicator
    pub status_msg: Option<(String, bool, Instant)>,
    pub tick_count: u64,
}

impl App {
    pub fn new(
        config: Config,
        quality: AudioQuality,
        quality_label: &'static str,
        initial_screen: Screen,
        tx: mpsc::UnboundedSender<BgEvent>,
    ) -> Self {
        let stored_auth = auth::load().ok().flatten();
        let stored_lastfm = lastfm::load_session().ok().flatten();
        let lastfm_pending = lastfm::pending_count();
        let keybinds = KeyBindings::load();
        PlayerClient::stop_stale_daemon();
        let initial_player = ipc::poll_snapshot();
        let mut app = Self {
            config,
            quality,
            quality_label,
            tx,
            should_quit: false,
            screen: initial_screen,
            menu_index: match initial_screen {
                Screen::Player => 0,
                Screen::Playlists => 1,
                Screen::Mixes => 2,
                Screen::Search | Screen::ArtistProfile => 3,
                Screen::LikedSongs => 4,
                Screen::Queue => 5,
                Screen::Account => 6,
                Screen::Keybindings => 7,
                Screen::Remote => 8,
                Screen::MainMenu => 0,
            },
            modal: None,
            keybinds,
            keybind_selected: 0,
            keybind_capturing: false,
            remote_info: None,
            remote_starting: false,
            auth: stored_auth,
            device_login: DeviceLoginState::Idle,
            lastfm: stored_lastfm,
            lastfm_login: LastFmLoginState::Idle,
            lastfm_pending,
            path_configured: false,
            update_in_progress: false,
            player: initial_player,
            lyrics: LyricsState::Idle,
            lyrics_scroll: 0,
            lyrics_auto_scroll: true,
            queue_selected: 0,
            liked_ids: HashSet::new(),
            liked_loaded: false,
            liked_tracks: Vec::new(),
            liked_tracks_loading: false,
            liked_selected: 0,
            playlists: Vec::new(),
            playlists_loading: false,
            playlist_selected: 0,
            playlist_pane: PlaylistPane::List,
            loaded_playlist_uuid: None,
            playlist_tracks: Vec::new(),
            playlist_tracks_loading: false,
            playlist_track_selected: 0,
            mixes: Vec::new(),
            mixes_loading: false,
            mix_selected: 0,
            mix_pane: MixPane::List,
            loaded_mix_id: None,
            mix_tracks: Vec::new(),
            mix_tracks_loading: false,
            mix_track_selected: 0,
            search_query: String::new(),
            search_input_focused: true,
            search_tab: SearchTab::Tracks,
            search_results: Vec::new(),
            search_artists: Vec::new(),
            search_albums: Vec::new(),
            search_playlists: Vec::new(),
            search_loading: false,
            search_selected: 0,
            artist_return_screen: Screen::Search,
            artist_profile: None,
            artist_loading_id: None,
            artist_loading: false,
            artist_tab: ArtistTab::Albums,
            artist_pane: ArtistPane::Releases,
            artist_album_selected: 0,
            artist_ep_selected: 0,
            artist_top_track_selected: 0,
            artist_loaded_album_id: None,
            artist_album_tracks: Vec::new(),
            artist_album_tracks_loading: false,
            artist_album_track_selected: 0,
            status_msg: None,
            tick_count: 0,
        };

        if app.auth.is_some() {
            app.spawn_load_favorite_ids();
            app.spawn_load_playlists();
            if initial_screen == Screen::LikedSongs {
                app.spawn_load_favorite_tracks();
            } else if initial_screen == Screen::Mixes {
                app.spawn_load_mixes();
            }
        }
        app.maybe_trigger_lyrics_fetch();
        app
    }

    pub fn selected_mix(&self) -> Option<&api::TidalMix> {
        self.mixes.get(self.mix_selected)
    }

    pub fn current_search_len(&self) -> usize {
        match self.search_tab {
            SearchTab::Tracks => self.search_results.len(),
            SearchTab::Artists => self.search_artists.len(),
            SearchTab::Albums => self.search_albums.len(),
            SearchTab::PlaylistsAll | SearchTab::PlaylistsUser | SearchTab::PlaylistsTidal => {
                self.search_playlists.len()
            }
        }
    }

    pub fn current_artist_releases(&self) -> &[Album] {
        let Some(profile) = &self.artist_profile else {
            return &[];
        };
        match self.artist_tab {
            ArtistTab::Albums => &profile.albums,
            ArtistTab::Eps => &profile.eps_and_singles,
            ArtistTab::TopTracks => &[],
        }
    }

    pub fn current_artist_release_index(&self) -> usize {
        match self.artist_tab {
            ArtistTab::Albums => self.artist_album_selected,
            ArtistTab::Eps => self.artist_ep_selected,
            ArtistTab::TopTracks => 0,
        }
    }

    pub fn selected_artist_release(&self) -> Option<&Album> {
        self.current_artist_releases()
            .get(self.current_artist_release_index())
    }

    pub fn is_logged_in(&self) -> bool {
        self.auth.is_some()
    }

    pub fn is_track_liked(&self, track_id: u64) -> Option<bool> {
        if !self.is_logged_in() {
            return None;
        }
        if !self.liked_loaded {
            return None;
        }
        Some(self.liked_ids.contains(&track_id))
    }

    pub fn set_info(&mut self, msg: impl Into<String>) {
        self.status_msg = Some((msg.into(), false, Instant::now() + Duration::from_secs(5)));
    }

    pub fn set_error(&mut self, msg: impl Into<String>) {
        self.status_msg = Some((msg.into(), true, Instant::now() + Duration::from_secs(7)));
    }

    pub fn on_tick(&mut self) {
        self.tick_count = self.tick_count.wrapping_add(1);
        if let Some((_, _, expires)) = &self.status_msg {
            if Instant::now() >= *expires {
                self.status_msg = None;
            }
        }
        // Poll the built-in background audio daemon off the main UI thread.
        let tx = self.tx.clone();
        tokio::task::spawn_blocking(move || {
            let snap = ipc::poll_snapshot();
            let _ = tx.send(BgEvent::PlayerSnapshot(snap));
        });
    }

    pub fn handle_bg_event(&mut self, event: BgEvent) {
        match event {
            BgEvent::PlayerSnapshot(snap) => {
                let prev_id = self.player.current_track().map(|t| t.track_id);
                let new_id = snap.current_track().map(|t| t.track_id);
                self.player = snap;
                if prev_id != new_id {
                    self.lyrics_scroll = 0;
                    self.lyrics_auto_scroll = true;
                    self.maybe_trigger_lyrics_fetch();
                }
            }
            BgEvent::LyricsLoaded { track_id, result } => {
                let current_id = self.player.current_track().map(|t| t.track_id);
                if current_id == Some(track_id) {
                    self.lyrics = match result {
                        Some(data) if !data.is_empty() => LyricsState::Loaded(data),
                        _ => LyricsState::NotFound(track_id),
                    };
                }
            }
            BgEvent::FavoriteIdsLoaded(res) => match res {
                Ok(ids) => {
                    self.liked_ids = ids;
                    self.liked_loaded = true;
                }
                Err(e) => {
                    self.set_error(format!("Could not load liked songs: {e}"));
                }
            },
            BgEvent::FavoriteTracksLoaded(res) => {
                self.liked_tracks_loading = false;
                match res {
                    Ok(tracks) => {
                        for t in &tracks {
                            self.liked_ids.insert(t.id);
                        }
                        self.liked_loaded = true;
                        self.liked_tracks = tracks;
                        if self.liked_selected >= self.liked_tracks.len() {
                            self.liked_selected = self.liked_tracks.len().saturating_sub(1);
                        }
                    }
                    Err(e) => self.set_error(format!("Failed to load liked songs: {e}")),
                }
            }
            BgEvent::PlaylistsLoaded(res) => {
                self.playlists_loading = false;
                match res {
                    Ok(list) => {
                        self.playlists = list;
                        if self.playlist_selected >= self.playlists.len() {
                            self.playlist_selected = self.playlists.len().saturating_sub(1);
                        }
                        if let Some(pl) = self.playlists.get(self.playlist_selected) {
                            let uuid = pl.uuid.clone();
                            if self.loaded_playlist_uuid.as_deref() != Some(uuid.as_str()) {
                                self.spawn_load_playlist_tracks(uuid);
                            }
                        } else {
                            self.loaded_playlist_uuid = None;
                            self.playlist_tracks.clear();
                        }
                    }
                    Err(e) => self.set_error(format!("Failed to load playlists: {e}")),
                }
            }
            BgEvent::PlaylistTracksLoaded { uuid, result } => {
                if self.loaded_playlist_uuid.as_deref() == Some(uuid.as_str()) {
                    self.playlist_tracks_loading = false;
                    match result {
                        Ok(tracks) => {
                            self.playlist_tracks = tracks;
                            if self.playlist_track_selected >= self.playlist_tracks.len() {
                                self.playlist_track_selected =
                                    self.playlist_tracks.len().saturating_sub(1);
                            }
                        }
                        Err(e) => self.set_error(format!("Failed to load playlist tracks: {e}")),
                    }
                }
            }
            BgEvent::MixesLoaded(res) => {
                self.mixes_loading = false;
                match res {
                    Ok(list) => {
                        self.mixes = list;
                        if self.mix_selected >= self.mixes.len() {
                            self.mix_selected = self.mixes.len().saturating_sub(1);
                        }
                        if let Some(mix) = self.mixes.get(self.mix_selected) {
                            let mix_id = mix.id.clone();
                            if self.loaded_mix_id.as_deref() != Some(mix_id.as_str()) {
                                self.spawn_load_mix_tracks(mix_id);
                            }
                        } else {
                            self.loaded_mix_id = None;
                            self.mix_tracks.clear();
                        }
                    }
                    Err(e) => self.set_error(format!("Failed to load mixes: {e}")),
                }
            }
            BgEvent::MixTracksLoaded { mix_id, result } => {
                if self.loaded_mix_id.as_deref() == Some(mix_id.as_str()) {
                    self.mix_tracks_loading = false;
                    match result {
                        Ok(tracks) => {
                            self.mix_tracks = tracks;
                            if self.mix_track_selected >= self.mix_tracks.len() {
                                self.mix_track_selected = self.mix_tracks.len().saturating_sub(1);
                            }
                        }
                        Err(e) => self.set_error(format!("Failed to load mix tracks: {e}")),
                    }
                }
            }
            BgEvent::SearchCompleted { tab, result } => {
                if tab != self.search_tab {
                    return;
                }
                self.search_loading = false;
                match result {
                    Ok(payload) => {
                        let count = match tab {
                            SearchTab::Tracks => {
                                self.search_results = payload.tracks;
                                self.search_results.len()
                            }
                            SearchTab::Artists => {
                                self.search_artists = payload.artists;
                                self.search_artists.len()
                            }
                            SearchTab::Albums => {
                                self.search_albums = payload.albums;
                                self.search_albums.len()
                            }
                            SearchTab::PlaylistsAll
                            | SearchTab::PlaylistsUser
                            | SearchTab::PlaylistsTidal => {
                                self.search_playlists = payload.playlists;
                                self.search_playlists.len()
                            }
                        };
                        self.search_selected = 0;
                        if count > 0 {
                            self.search_input_focused = false;
                        } else {
                            self.set_info(format!("No matching {} found.", tab.label()));
                        }
                    }
                    Err(e) => self.set_error(format!("Search failed: {e}")),
                }
            }
            BgEvent::ArtistProfileLoaded { artist_id, result } => {
                if self.artist_loading_id != Some(artist_id) {
                    return;
                }
                self.artist_loading = false;
                match result {
                    Ok(profile) => {
                        // Default to EPs tab if artist has no studio albums but has EPs/singles
                        if profile.albums.is_empty() && !profile.eps_and_singles.is_empty() {
                            self.artist_tab = ArtistTab::Eps;
                        } else if profile.albums.is_empty() && profile.eps_and_singles.is_empty() {
                            self.artist_tab = ArtistTab::TopTracks;
                        } else {
                            self.artist_tab = ArtistTab::Albums;
                        }
                        self.artist_pane = ArtistPane::Releases;
                        self.artist_album_selected = 0;
                        self.artist_ep_selected = 0;
                        self.artist_top_track_selected = 0;
                        self.artist_loaded_album_id = None;
                        self.artist_album_tracks.clear();
                        self.artist_profile = Some(profile);
                        self.load_selected_artist_release_tracks();
                    }
                    Err(e) => {
                        self.set_error(format!("Failed to load artist profile: {e}"));
                    }
                }
            }
            BgEvent::ArtistAlbumTracksLoaded { album_id, result } => {
                if self.artist_loaded_album_id == Some(album_id) {
                    self.artist_album_tracks_loading = false;
                    match result {
                        Ok(tracks) => {
                            self.artist_album_tracks = tracks;
                            if self.artist_album_track_selected >= self.artist_album_tracks.len() {
                                self.artist_album_track_selected =
                                    self.artist_album_tracks.len().saturating_sub(1);
                            }
                        }
                        Err(e) => self.set_error(format!("Failed to load album tracks: {e}")),
                    }
                }
            }
            BgEvent::AddTrackSearchCompleted(res) => {
                if let Some(Modal::AddTrackSearch {
                    results,
                    selected,
                    searching,
                    input_focused,
                    ..
                }) = &mut self.modal
                {
                    *searching = false;
                    match res {
                        Ok(tracks) => {
                            let has_any = !tracks.is_empty();
                            *results = tracks;
                            *selected = 0;
                            if has_any {
                                *input_focused = false;
                            }
                        }
                        Err(e) => {
                            self.set_error(format!("Track search failed: {e}"));
                        }
                    }
                }
            }
            BgEvent::LikeToggled {
                track_id,
                now_liked,
                result,
            } => match result {
                Ok(()) => {
                    if now_liked {
                        self.liked_ids.insert(track_id);
                        self.set_info("Added to Liked Songs ♥");
                    } else {
                        self.liked_ids.remove(&track_id);
                        self.liked_tracks.retain(|t| t.id != track_id);
                        if self.liked_selected >= self.liked_tracks.len() {
                            self.liked_selected = self.liked_tracks.len().saturating_sub(1);
                        }
                        self.set_info("Removed from Liked Songs");
                    }
                }
                Err(e) => {
                    // Revert optimistic change
                    if now_liked {
                        self.liked_ids.remove(&track_id);
                    } else {
                        self.liked_ids.insert(track_id);
                    }
                    self.set_error(format!("Failed to update Liked Songs: {e}"));
                }
            },
            BgEvent::PlaylistCreated(res) => match res {
                Ok(pl) => {
                    self.set_info(format!("Created playlist \"{}\"", pl.title));
                    self.spawn_load_playlists();
                }
                Err(e) => self.set_error(format!("Could not create playlist: {e}")),
            },
            BgEvent::PlaylistEdited(res) => match res {
                Ok(title) => {
                    self.set_info(format!("Updated playlist \"{title}\""));
                    self.spawn_load_playlists();
                }
                Err(e) => self.set_error(format!("Could not update playlist: {e}")),
            },
            BgEvent::PlaylistDeleted(res) => match res {
                Ok(title) => {
                    self.set_info(format!("Deleted playlist \"{title}\""));
                    self.loaded_playlist_uuid = None;
                    self.playlist_tracks.clear();
                    self.spawn_load_playlists();
                }
                Err(e) => self.set_error(format!("Could not delete playlist: {e}")),
            },
            BgEvent::TrackAddedToPlaylist {
                playlist_uuid,
                result,
            } => match result {
                Ok(msg) => {
                    self.set_info(msg);
                    self.spawn_load_playlists();
                    if self.loaded_playlist_uuid.as_deref() == Some(playlist_uuid.as_str()) {
                        self.spawn_load_playlist_tracks(playlist_uuid);
                    }
                }
                Err(e) => self.set_error(format!("Could not add track: {e}")),
            },
            BgEvent::TrackRemovedFromPlaylist {
                playlist_uuid,
                result,
            } => match result {
                Ok(msg) => {
                    self.set_info(msg);
                    self.spawn_load_playlists();
                    if self.loaded_playlist_uuid.as_deref() == Some(playlist_uuid.as_str()) {
                        self.spawn_load_playlist_tracks(playlist_uuid);
                    }
                }
                Err(e) => self.set_error(format!("Could not remove track: {e}")),
            },
            BgEvent::PlaybackStarted(res) => match res {
                Ok(msg) => {
                    self.set_info(msg);
                    self.on_tick();
                }
                Err(e) => self.set_error(format!("Playback error: {e}")),
            },
            BgEvent::DeviceFlowStarted(res) => match res {
                Ok((url, user_code, expires_in)) => {
                    let _ = open::that_detached(&url);
                    self.device_login = DeviceLoginState::WaitingForBrowser {
                        url,
                        user_code,
                        expires_at: Instant::now() + Duration::from_secs(expires_in),
                    };
                }
                Err(e) => {
                    self.device_login = DeviceLoginState::Failed(e.clone());
                    self.set_error(format!("Login failed: {e}"));
                }
            },
            BgEvent::DeviceFlowFinished(res) => match res {
                Ok(stored) => {
                    let name = stored
                        .username
                        .clone()
                        .unwrap_or_else(|| stored.user_id.to_string());
                    self.auth = Some(stored);
                    self.device_login = DeviceLoginState::Idle;
                    self.set_info(format!("Logged in as {name}!"));
                    self.spawn_load_favorite_ids();
                    self.spawn_load_playlists();
                }
                Err(e) => {
                    self.device_login = DeviceLoginState::Failed(e.clone());
                    self.set_error(format!("Login error: {e}"));
                }
            },
            BgEvent::LastFmLoginStarted(res) => match res {
                Ok(url) => {
                    let _ = open::that_detached(&url);
                    self.lastfm_login = LastFmLoginState::WaitingForBrowser { url };
                }
                Err(e) => {
                    self.lastfm_login = LastFmLoginState::Failed(e.clone());
                    self.set_error(format!("Last.fm login failed: {e}"));
                }
            },
            BgEvent::LastFmLoginFinished(res) => match res {
                Ok(session) => {
                    let user = session.username.clone();
                    self.lastfm = Some(session);
                    self.lastfm_login = LastFmLoginState::Idle;
                    self.lastfm_pending = lastfm::pending_count();
                    self.set_info(format!("Connected Last.fm as {user}!"));
                }
                Err(e) => {
                    self.lastfm_login = LastFmLoginState::Failed(e.clone());
                    self.set_error(format!("Last.fm login error: {e}"));
                }
            },
            BgEvent::LastFmSynced(res) => {
                self.lastfm_pending = lastfm::pending_count();
                match res {
                    Ok(msg) => self.set_info(msg),
                    Err(e) => self.set_error(format!("Last.fm sync failed: {e}")),
                }
            }
            BgEvent::UpdateFinished(res) => {
                self.update_in_progress = false;
                match res {
                    Ok(msg) => self.set_info(msg),
                    Err(e) => self.set_error(format!("Update failed: {e}")),
                }
            }
            BgEvent::RemoteStarted(res) => {
                self.remote_starting = false;
                match res {
                    Ok(info) => {
                        let url = info.url.clone();
                        self.remote_info = Some(info);
                        self.set_info(format!("Phone Remote active in background: {url}"));
                    }
                    Err(e) => {
                        self.set_error(format!("Could not start Phone Remote: {e}"));
                    }
                }
            }
            BgEvent::RemoteStopped(res) => {
                self.remote_starting = false;
                self.remote_info = None;
                match res {
                    Ok(true) => self.set_info("Phone Remote server stopped."),
                    Ok(false) => self.set_info("Phone Remote server was not running."),
                    Err(e) => self.set_error(format!("Stop Phone Remote failed: {e}")),
                }
            }
            BgEvent::RemoteFirewallResult(res) => match res {
                Ok(msg) => {
                    if let Some(info) = self.remote_info.as_mut() {
                        info.firewall = crate::remote::check_firewall(info.port);
                    }
                    self.set_info(msg);
                }
                Err(e) => self.set_error(e),
            },
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) {
        // Ctrl+C always exits cleanly.
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.should_quit = true;
            return;
        }

        // Keybinding capture mode takes highest precedence so any key can be bound.
        if self.screen == Screen::Keybindings && self.keybind_capturing {
            self.handle_keybind_capture(key);
            return;
        }

        // Modal input takes precedence when open.
        if self.modal.is_some() {
            self.handle_modal_key(key);
            return;
        }

        // Search input typing mode intercepts printable characters.
        if self.screen == Screen::Search && self.search_input_focused {
            self.handle_search_input_key(key);
            return;
        }

        // Global shortcuts (driven by persisted `keybindings.json`).
        if self.keybinds.matches(BindAction::BackOrQuit, key) {
            if self.screen == Screen::MainMenu {
                self.should_quit = true;
            } else {
                self.screen = Screen::MainMenu;
            }
            return;
        }
        if self.keybinds.matches(BindAction::ForceQuit, key) {
            self.should_quit = true;
            return;
        }
        if self.screen != Screen::MainMenu && self.keybinds.matches(BindAction::MainMenu, key) {
            self.screen = Screen::MainMenu;
            return;
        }
        if self.screen != Screen::Player && self.keybinds.matches(BindAction::OpenPlayer, key) {
            self.open_screen(Screen::Player);
            return;
        }
        if self.keybinds.matches(BindAction::PlayPause, key) {
            self.player_toggle_pause();
            return;
        }

        match self.screen {
            Screen::MainMenu => self.handle_main_menu_key(key),
            Screen::Player => self.handle_player_key(key),
            Screen::Playlists => self.handle_playlists_key(key),
            Screen::Mixes => self.handle_mixes_key(key),
            Screen::Search => self.handle_search_results_key(key),
            Screen::ArtistProfile => self.handle_artist_profile_key(key),
            Screen::LikedSongs => self.handle_liked_key(key),
            Screen::Queue => self.handle_queue_key(key),
            Screen::Account => self.handle_account_key(key),
            Screen::Keybindings => self.handle_keybindings_key(key),
            Screen::Remote => self.handle_remote_key(key),
        }
    }

    pub fn open_screen(&mut self, screen: Screen) {
        self.screen = screen;
        match screen {
            Screen::Player => {
                self.maybe_trigger_lyrics_fetch();
                if self.is_logged_in() && !self.liked_loaded {
                    self.spawn_load_favorite_ids();
                }
            }
            Screen::Playlists => {
                if self.is_logged_in() && self.playlists.is_empty() && !self.playlists_loading {
                    self.spawn_load_playlists();
                }
            }
            Screen::Mixes => {
                if self.is_logged_in() && self.mixes.is_empty() && !self.mixes_loading {
                    self.spawn_load_mixes();
                }
            }
            Screen::LikedSongs => {
                if self.is_logged_in()
                    && self.liked_tracks.is_empty()
                    && !self.liked_tracks_loading
                {
                    self.spawn_load_favorite_tracks();
                }
            }
            Screen::Search => {
                if self.current_search_len() == 0 {
                    self.search_input_focused = true;
                }
            }
            Screen::ArtistProfile => {}
            Screen::Queue => {
                if let Some(idx) = self.player.queue_index {
                    self.queue_selected = idx;
                }
            }
            Screen::Account => {
                self.lastfm = lastfm::load_session().ok().flatten();
                self.lastfm_pending = lastfm::pending_count();
                self.path_configured = install::status()
                    .map(|s| s.exe_installed && (s.in_current_path || !s.configured_targets.is_empty()))
                    .unwrap_or(false);
            }
            Screen::Keybindings => {
                self.keybind_capturing = false;
            }
            Screen::Remote => {
                if self.remote_info.is_none() && !self.remote_starting {
                    self.spawn_start_remote(false);
                }
            }
            Screen::MainMenu => {}
        }
    }

    pub fn open_artist_profile(&mut self, artist_id: u64, artist_name_hint: Option<String>) {
        if !self.require_login_toast() {
            return;
        }
        if self.screen != Screen::ArtistProfile {
            self.artist_return_screen = self.screen;
        }
        self.screen = Screen::ArtistProfile;
        self.artist_loading_id = Some(artist_id);
        self.artist_loading = true;
        self.artist_profile = None;
        self.artist_album_selected = 0;
        self.artist_ep_selected = 0;
        self.artist_top_track_selected = 0;
        self.artist_loaded_album_id = None;
        self.artist_album_tracks.clear();
        self.artist_album_track_selected = 0;
        self.artist_pane = ArtistPane::Releases;
        self.artist_tab = ArtistTab::Albums;
        if let Some(name) = artist_name_hint {
            self.set_info(format!("Loading artist profile: {name}…"));
        }
        self.spawn_load_artist_profile(artist_id);
    }

    fn handle_main_menu_key(&mut self, key: KeyEvent) {
        let len = MAIN_MENU_ITEMS.len();
        if self.keybinds.matches(BindAction::NextTrack, key) {
            self.player_next();
            return;
        }
        if self.keybinds.matches(BindAction::PrevTrack, key) {
            self.player_prev();
            return;
        }
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.menu_index = (self.menu_index + len - 1) % len;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.menu_index = (self.menu_index + 1) % len;
            }
            KeyCode::Enter => {
                let target = MAIN_MENU_ITEMS[self.menu_index].2;
                self.open_screen(target);
            }
            KeyCode::Char('1') => self.open_screen(Screen::Player),
            KeyCode::Char('2') => self.open_screen(Screen::Playlists),
            KeyCode::Char('3') => self.open_screen(Screen::Mixes),
            KeyCode::Char('4') => self.open_screen(Screen::Search),
            KeyCode::Char('5') => self.open_screen(Screen::LikedSongs),
            KeyCode::Char('6') => self.open_screen(Screen::Queue),
            KeyCode::Char('7') => self.open_screen(Screen::Account),
            KeyCode::Char('8') => self.open_screen(Screen::Keybindings),
            KeyCode::Char('9') => self.open_screen(Screen::Remote),
            KeyCode::Esc => self.should_quit = true,
            _ => {}
        }
    }

    fn handle_remote_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => self.screen = Screen::MainMenu,
            KeyCode::Enter | KeyCode::Char('s') => {
                if self.remote_info.is_some() {
                    self.remote_starting = true;
                    let tx = self.tx.clone();
                    tokio::spawn(async move {
                        let res = crate::remote::stop_background_daemon()
                            .await
                            .map_err(|e| format!("{e:#}"));
                        let _ = tx.send(BgEvent::RemoteStopped(res));
                    });
                } else if !self.remote_starting {
                    self.spawn_start_remote(false);
                }
            }
            KeyCode::Char('r') => {
                if !self.remote_starting {
                    self.spawn_start_remote(true);
                }
            }
            KeyCode::Char('i') => {
                if let Some(info) = &self.remote_info {
                    if info.interfaces.len() > 1 {
                        let cur_idx = info
                            .interfaces
                            .iter()
                            .position(|i| i.ip == info.lan_ip)
                            .unwrap_or(0);
                        let next_iface =
                            info.interfaces[(cur_idx + 1) % info.interfaces.len()].clone();
                        match info.with_interface(&next_iface) {
                            Ok(updated) => {
                                let url = updated.url.clone();
                                self.remote_info = Some(updated);
                                self.set_info(format!(
                                    "Switched device to {} ({}): {url}",
                                    next_iface.name, next_iface.ip
                                ));
                            }
                            Err(e) => self.set_error(format!("QR update failed: {e}")),
                        }
                    } else {
                        self.set_info("Only one network device detected on this computer.");
                    }
                }
            }
            KeyCode::Char('f') => {
                let port = self
                    .remote_info
                    .as_ref()
                    .map(|i| i.port)
                    .unwrap_or(crate::remote::DEFAULT_REMOTE_PORT);
                self.set_info(format!(
                    "Requesting firewall rule for TCP port {port} (accept UAC prompt if shown)…"
                ));
                let tx = self.tx.clone();
                tokio::spawn(async move {
                    let res = tokio::task::spawn_blocking(move || crate::remote::allow_firewall(port))
                        .await
                        .unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")))
                        .map_err(|e| format!("{e:#}"));
                    let _ = tx.send(BgEvent::RemoteFirewallResult(res));
                });
            }
            _ => {}
        }
    }

    fn spawn_start_remote(&mut self, force_restart: bool) {
        self.remote_starting = true;
        let tx = self.tx.clone();
        tokio::spawn(async move {
            if force_restart {
                let _ = crate::remote::stop_background_daemon().await;
            }
            let res = crate::remote::ensure_background_daemon(
                "0.0.0.0",
                crate::remote::DEFAULT_REMOTE_PORT,
                None,
                false,
            )
            .await
            .map_err(|e| format!("{e:#}"));
            let _ = tx.send(BgEvent::RemoteStarted(res));
        });
    }

    fn handle_keybind_capture(&mut self, key: KeyEvent) {
        if key.code == KeyCode::Esc {
            self.keybind_capturing = false;
            self.set_info("Keybind capture cancelled.");
            return;
        }
        let Some(&action) = BindAction::ALL.get(self.keybind_selected) else {
            self.keybind_capturing = false;
            return;
        };
        let Some(new_bind) = KeyBind::from_key_event(key) else {
            self.set_error("That key cannot be bound (Esc and Ctrl+C are reserved).");
            return;
        };

        let conflict = self.keybinds.find_conflict(action, &new_bind);
        let label = new_bind.display_label();
        self.keybinds.set(action, new_bind);
        self.keybind_capturing = false;

        match self.keybinds.save() {
            Ok(()) => {
                if let Some(other) = conflict {
                    self.set_info(format!(
                        "Bound \"{}\" to [{label}] (note: also used by \"{}\") — saved!",
                        action.label(),
                        other.label()
                    ));
                } else {
                    self.set_info(format!(
                        "Bound \"{}\" to [{label}] — saved to keybindings.json!",
                        action.label()
                    ));
                }
            }
            Err(e) => self.set_error(format!("Failed to save keybindings: {e:#}")),
        }
    }

    fn handle_keybindings_key(&mut self, key: KeyEvent) {
        let len = BindAction::ALL.len();
        match key.code {
            KeyCode::Esc => self.screen = Screen::MainMenu,
            KeyCode::Up | KeyCode::Char('k') => {
                self.keybind_selected = (self.keybind_selected + len - 1) % len;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.keybind_selected = (self.keybind_selected + 1) % len;
            }
            KeyCode::Enter => {
                self.keybind_capturing = true;
            }
            KeyCode::Char('r') | KeyCode::Backspace => {
                if let Some(&action) = BindAction::ALL.get(self.keybind_selected) {
                    self.keybinds.reset_one(action);
                    match self.keybinds.save() {
                        Ok(()) => self.set_info(format!(
                            "Reset \"{}\" to default [{}].",
                            action.label(),
                            self.keybinds.label(action)
                        )),
                        Err(e) => self.set_error(format!("Failed to save keybindings: {e:#}")),
                    }
                }
            }
            KeyCode::Char('R') => {
                self.keybinds.reset_all();
                match self.keybinds.save() {
                    Ok(()) => self.set_info("All keybindings reset to defaults and saved."),
                    Err(e) => self.set_error(format!("Failed to save keybindings: {e:#}")),
                }
            }
            _ => {}
        }
    }

    fn handle_player_key(&mut self, key: KeyEvent) {
        if key.code == KeyCode::Esc {
            self.screen = Screen::MainMenu;
            return;
        }
        if self.keybinds.matches(BindAction::NextTrack, key) || key.code == KeyCode::Char('>') {
            self.player_next();
            return;
        }
        if self.keybinds.matches(BindAction::PrevTrack, key) || key.code == KeyCode::Char('<') {
            self.player_prev();
            return;
        }
        if self.keybinds.matches(BindAction::ToggleShuffle, key) {
            self.player_toggle_shuffle();
            return;
        }
        if self.keybinds.matches(BindAction::TrackRadio, key) {
            if let Some(track) = self.player.current_track().cloned() {
                let label = format!("{} — {}", track.title, track.artist);
                self.spawn_track_radio(track.track_id, label);
            } else {
                self.set_info("No track is currently playing.");
            }
            return;
        }
        if self.keybinds.matches(BindAction::SeekBack, key) {
            let delta = if key.modifiers.contains(KeyModifiers::SHIFT) {
                -15.0
            } else {
                -5.0
            };
            self.player_seek_relative(delta);
            return;
        }
        if self.keybinds.matches(BindAction::SeekForward, key) {
            let delta = if key.modifiers.contains(KeyModifiers::SHIFT) {
                15.0
            } else {
                5.0
            };
            self.player_seek_relative(delta);
            return;
        }
        if self.keybinds.matches(BindAction::VolumeUp, key) || key.code == KeyCode::Char('=') {
            self.player_adjust_volume(5);
            return;
        }
        if self.keybinds.matches(BindAction::VolumeDown, key) || key.code == KeyCode::Char('_') {
            self.player_adjust_volume(-5);
            return;
        }
        if self.keybinds.matches(BindAction::StopPlayer, key) {
            self.player_stop();
            return;
        }
        if self.keybinds.matches(BindAction::KillAll, key) {
            self.player_kill_all();
            return;
        }
        if self.keybinds.matches(BindAction::ToggleLike, key) || key.code == KeyCode::Char('f') {
            if let Some(track) = self.player.current_track().cloned() {
                self.spawn_toggle_like(track.track_id);
            } else {
                self.set_info("No track is currently playing.");
            }
            return;
        }
        if self.keybinds.matches(BindAction::AddToPlaylist, key) {
            if let Some(track) = self.player.current_track().cloned() {
                self.open_add_to_playlist_picker(track.track_id, track.title);
            } else {
                self.set_info("No track is currently playing.");
            }
            return;
        }
        if self.keybinds.matches(BindAction::LyricsAutoFollow, key) {
            self.lyrics_auto_scroll = true;
            self.set_info("Synced lyrics auto-follow enabled.");
            return;
        }

        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.lyrics_auto_scroll = false;
                self.lyrics_scroll = self.lyrics_scroll.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.lyrics_auto_scroll = false;
                self.lyrics_scroll = self.lyrics_scroll.saturating_add(1);
            }
            KeyCode::Char('R') => {
                self.lyrics = LyricsState::Idle;
                self.maybe_trigger_lyrics_fetch();
                if self.is_logged_in() {
                    self.spawn_load_favorite_ids();
                }
            }
            _ => {}
        }
    }

    fn handle_playlists_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => self.screen = Screen::MainMenu,
            KeyCode::Tab | KeyCode::Left | KeyCode::Right | KeyCode::Char('h') => {
                self.playlist_pane = match self.playlist_pane {
                    PlaylistPane::List => PlaylistPane::Tracks,
                    PlaylistPane::Tracks => PlaylistPane::List,
                };
            }
            KeyCode::Up | KeyCode::Char('k') => match self.playlist_pane {
                PlaylistPane::List => {
                    if !self.playlists.is_empty() && self.playlist_selected > 0 {
                        self.playlist_selected -= 1;
                        self.load_selected_playlist_tracks();
                    }
                }
                PlaylistPane::Tracks => {
                    self.playlist_track_selected = self.playlist_track_selected.saturating_sub(1);
                }
            },
            KeyCode::Down | KeyCode::Char('j') => match self.playlist_pane {
                PlaylistPane::List => {
                    if self.playlist_selected + 1 < self.playlists.len() {
                        self.playlist_selected += 1;
                        self.load_selected_playlist_tracks();
                    }
                }
                PlaylistPane::Tracks => {
                    if self.playlist_track_selected + 1 < self.playlist_tracks.len() {
                        self.playlist_track_selected += 1;
                    }
                }
            },
            KeyCode::Enter => match self.playlist_pane {
                PlaylistPane::List => {
                    self.playlist_pane = PlaylistPane::Tracks;
                    self.load_selected_playlist_tracks();
                }
                PlaylistPane::Tracks => {
                    if !self.playlist_tracks.is_empty() {
                        let tracks = self.playlist_tracks.clone();
                        let start = self.playlist_track_selected;
                        self.spawn_play_tracks(tracks, start, true);
                    }
                }
            },
            KeyCode::Char('P') => {
                if !self.playlist_tracks.is_empty() {
                    let tracks = self.playlist_tracks.clone();
                    self.spawn_play_tracks(tracks, 0, true);
                } else if let Some(pl) = self.playlists.get(self.playlist_selected) {
                    let uuid = pl.uuid.clone();
                    self.spawn_play_playlist_uuid(uuid);
                }
            }
            KeyCode::Char('a') => match self.playlist_pane {
                PlaylistPane::Tracks => {
                    if let Some(track) = self.playlist_tracks.get(self.playlist_track_selected) {
                        self.spawn_append_tracks(vec![track.clone()]);
                    }
                }
                PlaylistPane::List => {
                    if !self.playlist_tracks.is_empty() {
                        self.spawn_append_tracks(self.playlist_tracks.clone());
                    }
                }
            },
            KeyCode::Char('c') => {
                if !self.require_login_toast() {
                    return;
                }
                self.modal = Some(Modal::CreatePlaylist {
                    title: String::new(),
                    description: String::new(),
                    active_field: 0,
                });
            }
            KeyCode::Char('e') => {
                if !self.require_login_toast() {
                    return;
                }
                if let Some(pl) = self.playlists.get(self.playlist_selected) {
                    self.modal = Some(Modal::EditPlaylist {
                        uuid: pl.uuid.clone(),
                        title: pl.title.clone(),
                        description: pl.description.clone(),
                        active_field: 0,
                    });
                }
            }
            KeyCode::Char('D') => {
                if !self.require_login_toast() {
                    return;
                }
                if let Some(pl) = self.playlists.get(self.playlist_selected) {
                    self.modal = Some(Modal::ConfirmDeletePlaylist {
                        uuid: pl.uuid.clone(),
                        title: pl.title.clone(),
                    });
                }
            }
            KeyCode::Char('+') | KeyCode::Char('/') => {
                if !self.require_login_toast() {
                    return;
                }
                if let Some(pl) = self.playlists.get(self.playlist_selected) {
                    self.modal = Some(Modal::AddTrackSearch {
                        playlist_uuid: pl.uuid.clone(),
                        playlist_title: pl.title.clone(),
                        query: String::new(),
                        results: Vec::new(),
                        selected: 0,
                        searching: false,
                        input_focused: true,
                    });
                }
            }
            KeyCode::Char('t') => {
                if !self.require_login_toast() {
                    return;
                }
                let Some(pl) = self.playlists.get(self.playlist_selected) else {
                    self.set_info("Select a playlist first.");
                    return;
                };
                let Some(current) = self.player.current_track().cloned() else {
                    self.set_info("No track is currently playing.");
                    return;
                };
                self.spawn_add_track_to_playlist(
                    pl.uuid.clone(),
                    pl.title.clone(),
                    current.track_id,
                    current.title,
                );
            }
            KeyCode::Char('d') | KeyCode::Delete => {
                if self.playlist_pane == PlaylistPane::Tracks {
                    if !self.require_login_toast() {
                        return;
                    }
                    if let (Some(pl), Some(track)) = (
                        self.playlists.get(self.playlist_selected),
                        self.playlist_tracks.get(self.playlist_track_selected),
                    ) {
                        self.spawn_remove_track_from_playlist(
                            pl.uuid.clone(),
                            track.id,
                            track.title.clone(),
                        );
                    }
                } else {
                    self.set_info("Press [Shift+D] to delete playlist, or switch to Tracks pane and press [d] to remove a track.");
                }
            }
            KeyCode::Char('l') | KeyCode::Char('f') => {
                if self.playlist_pane == PlaylistPane::Tracks {
                    if let Some(track) = self.playlist_tracks.get(self.playlist_track_selected) {
                        self.spawn_toggle_like(track.id);
                    }
                }
            }
            KeyCode::Char('r') => {
                if self.require_login_toast() {
                    self.loaded_playlist_uuid = None;
                    self.spawn_load_playlists();
                }
            }
            _ => {}
        }
    }

    fn switch_search_tab(&mut self, tab: SearchTab) {
        if self.search_tab == tab {
            return;
        }
        self.search_tab = tab;
        self.search_selected = 0;
        let q = self.search_query.trim().to_string();
        if !q.is_empty() && self.is_logged_in() {
            self.spawn_search(q, tab);
        }
    }

    fn handle_search_input_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                if self.current_search_len() == 0 {
                    self.screen = Screen::MainMenu;
                } else {
                    self.search_input_focused = false;
                }
            }
            KeyCode::Enter => {
                let q = self.search_query.trim().to_string();
                if !q.is_empty() && self.require_login_toast() {
                    let tab = self.search_tab;
                    self.spawn_search(q, tab);
                }
            }
            KeyCode::Left if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.switch_search_tab(self.search_tab.prev());
            }
            KeyCode::Right if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.switch_search_tab(self.search_tab.next());
            }
            KeyCode::Tab | KeyCode::Down => {
                if self.current_search_len() > 0 {
                    self.search_input_focused = false;
                } else {
                    self.switch_search_tab(self.search_tab.next());
                }
            }
            KeyCode::BackTab => {
                self.switch_search_tab(self.search_tab.prev());
            }
            KeyCode::Backspace => {
                self.search_query.pop();
            }
            KeyCode::Char(c) => {
                self.search_query.push(c);
            }
            _ => {}
        }
    }

    fn handle_search_results_key(&mut self, key: KeyEvent) {
        let len = self.current_search_len();
        match key.code {
            KeyCode::Esc => self.screen = Screen::MainMenu,
            KeyCode::Char('/') | KeyCode::Tab => self.search_input_focused = true,
            KeyCode::Left | KeyCode::Char('h') | KeyCode::Char('[') => {
                self.switch_search_tab(self.search_tab.prev());
            }
            KeyCode::Right | KeyCode::Char(']') => {
                self.switch_search_tab(self.search_tab.next());
            }
            KeyCode::Char('1') => self.switch_search_tab(SearchTab::Tracks),
            KeyCode::Char('2') => self.switch_search_tab(SearchTab::Artists),
            KeyCode::Char('3') => self.switch_search_tab(SearchTab::Albums),
            KeyCode::Char('4') => self.switch_search_tab(SearchTab::PlaylistsAll),
            KeyCode::Char('5') => self.switch_search_tab(SearchTab::PlaylistsUser),
            KeyCode::Char('6') => self.switch_search_tab(SearchTab::PlaylistsTidal),
            KeyCode::Up | KeyCode::Char('k') => {
                if self.search_selected == 0 {
                    self.search_input_focused = true;
                } else {
                    self.search_selected -= 1;
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if self.search_selected + 1 < len {
                    self.search_selected += 1;
                }
            }
            KeyCode::Enter => match self.search_tab {
                SearchTab::Tracks => {
                    if let Some(track) = self.search_results.get(self.search_selected).cloned() {
                        self.spawn_play_tracks(vec![track], 0, true);
                    }
                }
                SearchTab::Artists => {
                    if let Some(artist) = self.search_artists.get(self.search_selected).cloned() {
                        self.open_artist_profile(artist.id, Some(artist.name));
                    }
                }
                SearchTab::Albums => {
                    if let Some(album) = self.search_albums.get(self.search_selected).cloned() {
                        self.spawn_play_album_id(album.id, album.title, false);
                    }
                }
                SearchTab::PlaylistsAll
                | SearchTab::PlaylistsUser
                | SearchTab::PlaylistsTidal => {
                    if let Some(pl) = self.search_playlists.get(self.search_selected).cloned() {
                        self.spawn_play_playlist_uuid(pl.uuid);
                    }
                }
            },
            KeyCode::Char('A') => match self.search_tab {
                SearchTab::Tracks => {
                    if let Some(track) = self.search_results.get(self.search_selected).cloned() {
                        self.spawn_append_tracks(vec![track]);
                    }
                }
                SearchTab::Albums => {
                    if let Some(album) = self.search_albums.get(self.search_selected).cloned() {
                        self.spawn_append_album_id(album.id, album.title);
                    }
                }
                SearchTab::PlaylistsAll
                | SearchTab::PlaylistsUser
                | SearchTab::PlaylistsTidal => {
                    if let Some(pl) = self.search_playlists.get(self.search_selected).cloned() {
                        self.spawn_append_playlist_uuid(pl.uuid, pl.title);
                    }
                }
                SearchTab::Artists => {}
            },
            KeyCode::Char('a') => {
                if self.search_tab == SearchTab::Tracks {
                    if let Some(track) = self.search_results.get(self.search_selected).cloned() {
                        self.open_add_to_playlist_picker(track.id, track.title);
                    }
                }
            }
            KeyCode::Char('l') | KeyCode::Char('f') => {
                if self.search_tab == SearchTab::Tracks {
                    if let Some(track) = self.search_results.get(self.search_selected) {
                        self.spawn_toggle_like(track.id);
                    }
                }
            }
            KeyCode::Char('g') => match self.search_tab {
                SearchTab::Tracks => {
                    if let Some(artist) = self
                        .search_results
                        .get(self.search_selected)
                        .and_then(|t| t.artists.first())
                        .cloned()
                    {
                        self.open_artist_profile(artist.id, Some(artist.name));
                    }
                }
                SearchTab::Albums => {
                    if let Some(artist) = self
                        .search_albums
                        .get(self.search_selected)
                        .and_then(|a| a.artists.first())
                        .cloned()
                    {
                        self.open_artist_profile(artist.id, Some(artist.name));
                    }
                }
                SearchTab::Artists => {
                    if let Some(artist) = self.search_artists.get(self.search_selected).cloned() {
                        self.open_artist_profile(artist.id, Some(artist.name));
                    }
                }
                _ => {}
            },
            KeyCode::Char('r') => match self.search_tab {
                SearchTab::Tracks => {
                    if let Some(track) = self.search_results.get(self.search_selected).cloned() {
                        let label = format!("{} — {}", track.title, artists_line(&track.artists));
                        self.spawn_track_radio(track.id, label);
                    }
                }
                SearchTab::Artists => {
                    if let Some(artist) = self.search_artists.get(self.search_selected).cloned() {
                        self.spawn_artist_radio(artist.id, artist.name);
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn load_selected_artist_release_tracks(&mut self) {
        if self.artist_tab == ArtistTab::TopTracks {
            return;
        }
        if let Some(album) = self.selected_artist_release().cloned() {
            if self.artist_loaded_album_id != Some(album.id) {
                self.spawn_load_artist_album_tracks(album.id);
            }
        } else {
            self.artist_loaded_album_id = None;
            self.artist_album_tracks.clear();
            self.artist_album_track_selected = 0;
        }
    }

    fn handle_artist_profile_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                if self.artist_tab != ArtistTab::TopTracks && self.artist_pane == ArtistPane::Tracks
                {
                    self.artist_pane = ArtistPane::Releases;
                } else {
                    let back = self.artist_return_screen;
                    self.screen = back;
                }
            }
            KeyCode::Char('1') => {
                self.artist_tab = ArtistTab::Albums;
                self.artist_pane = ArtistPane::Releases;
                self.load_selected_artist_release_tracks();
            }
            KeyCode::Char('2') => {
                self.artist_tab = ArtistTab::Eps;
                self.artist_pane = ArtistPane::Releases;
                self.load_selected_artist_release_tracks();
            }
            KeyCode::Char('3') => {
                self.artist_tab = ArtistTab::TopTracks;
            }
            KeyCode::Char('R') => {
                if let Some(profile) = &self.artist_profile {
                    let id = profile.artist.id;
                    let name = profile.artist.name.clone();
                    self.spawn_artist_radio(id, name);
                }
            }
            KeyCode::Tab => {
                if self.artist_tab != ArtistTab::TopTracks {
                    self.artist_pane = match self.artist_pane {
                        ArtistPane::Releases => ArtistPane::Tracks,
                        ArtistPane::Tracks => ArtistPane::Releases,
                    };
                }
            }
            KeyCode::Left | KeyCode::Char('h') => {
                if self.artist_tab != ArtistTab::TopTracks {
                    self.artist_pane = ArtistPane::Releases;
                }
            }
            KeyCode::Right => {
                if self.artist_tab != ArtistTab::TopTracks {
                    self.artist_pane = ArtistPane::Tracks;
                    self.load_selected_artist_release_tracks();
                }
            }
            _ => match self.artist_tab {
                ArtistTab::TopTracks => {
                    let tracks = self
                        .artist_profile
                        .as_ref()
                        .map(|p| p.top_tracks.clone())
                        .unwrap_or_default();
                    match key.code {
                        KeyCode::Up | KeyCode::Char('k') => {
                            self.artist_top_track_selected =
                                self.artist_top_track_selected.saturating_sub(1);
                        }
                        KeyCode::Down | KeyCode::Char('j') => {
                            if self.artist_top_track_selected + 1 < tracks.len() {
                                self.artist_top_track_selected += 1;
                            }
                        }
                        KeyCode::Enter => {
                            if !tracks.is_empty() {
                                self.spawn_play_tracks(
                                    tracks,
                                    self.artist_top_track_selected,
                                    true,
                                );
                            }
                        }
                        KeyCode::Char('P') => {
                            if !tracks.is_empty() {
                                self.spawn_play_tracks(tracks, 0, true);
                            }
                        }
                        KeyCode::Char('z') => {
                            if !tracks.is_empty() {
                                self.spawn_play_tracks_opts(tracks, 0, true, Some(true));
                            }
                        }
                        KeyCode::Char('A') => {
                            if let Some(t) = tracks.get(self.artist_top_track_selected).cloned() {
                                self.spawn_append_tracks(vec![t]);
                            }
                        }
                        KeyCode::Char('a') => {
                            if let Some(t) = tracks.get(self.artist_top_track_selected).cloned() {
                                self.open_add_to_playlist_picker(t.id, t.title);
                            }
                        }
                        KeyCode::Char('l') | KeyCode::Char('f') => {
                            if let Some(t) = tracks.get(self.artist_top_track_selected) {
                                self.spawn_toggle_like(t.id);
                            }
                        }
                        KeyCode::Char('r') => {
                            if let Some(t) = tracks.get(self.artist_top_track_selected).cloned() {
                                let label =
                                    format!("{} — {}", t.title, artists_line(&t.artists));
                                self.spawn_track_radio(t.id, label);
                            }
                        }
                        _ => {}
                    }
                }
                ArtistTab::Albums | ArtistTab::Eps => match self.artist_pane {
                    ArtistPane::Releases => {
                        let count = self.current_artist_releases().len();
                        match key.code {
                            KeyCode::Up | KeyCode::Char('k') => {
                                let idx = match self.artist_tab {
                                    ArtistTab::Albums => &mut self.artist_album_selected,
                                    ArtistTab::Eps => &mut self.artist_ep_selected,
                                    ArtistTab::TopTracks => return,
                                };
                                if *idx > 0 {
                                    *idx -= 1;
                                    self.load_selected_artist_release_tracks();
                                }
                            }
                            KeyCode::Down | KeyCode::Char('j') => {
                                let idx = match self.artist_tab {
                                    ArtistTab::Albums => &mut self.artist_album_selected,
                                    ArtistTab::Eps => &mut self.artist_ep_selected,
                                    ArtistTab::TopTracks => return,
                                };
                                if *idx + 1 < count {
                                    *idx += 1;
                                    self.load_selected_artist_release_tracks();
                                }
                            }
                            KeyCode::Enter => {
                                if count > 0 {
                                    self.artist_pane = ArtistPane::Tracks;
                                    self.load_selected_artist_release_tracks();
                                }
                            }
                            KeyCode::Char('P') => {
                                if let Some(album) = self.selected_artist_release().cloned() {
                                    if !self.artist_album_tracks.is_empty()
                                        && self.artist_loaded_album_id == Some(album.id)
                                    {
                                        self.spawn_play_tracks(
                                            self.artist_album_tracks.clone(),
                                            0,
                                            true,
                                        );
                                    } else {
                                        self.spawn_play_album_id(album.id, album.title, false);
                                    }
                                }
                            }
                            KeyCode::Char('z') => {
                                if let Some(album) = self.selected_artist_release().cloned() {
                                    if !self.artist_album_tracks.is_empty()
                                        && self.artist_loaded_album_id == Some(album.id)
                                    {
                                        self.spawn_play_tracks_opts(
                                            self.artist_album_tracks.clone(),
                                            0,
                                            true,
                                            Some(true),
                                        );
                                    } else {
                                        self.spawn_play_album_id(album.id, album.title, true);
                                    }
                                }
                            }
                            KeyCode::Char('A') => {
                                if let Some(album) = self.selected_artist_release().cloned() {
                                    if !self.artist_album_tracks.is_empty()
                                        && self.artist_loaded_album_id == Some(album.id)
                                    {
                                        self.spawn_append_tracks(self.artist_album_tracks.clone());
                                    } else {
                                        self.spawn_append_album_id(album.id, album.title);
                                    }
                                }
                            }
                            KeyCode::Char('r') => {
                                if let Some(profile) = &self.artist_profile {
                                    let id = profile.artist.id;
                                    let name = profile.artist.name.clone();
                                    self.spawn_artist_radio(id, name);
                                }
                            }
                            _ => {}
                        }
                    }
                    ArtistPane::Tracks => match key.code {
                        KeyCode::Up | KeyCode::Char('k') => {
                            self.artist_album_track_selected =
                                self.artist_album_track_selected.saturating_sub(1);
                        }
                        KeyCode::Down | KeyCode::Char('j') => {
                            if self.artist_album_track_selected + 1 < self.artist_album_tracks.len()
                            {
                                self.artist_album_track_selected += 1;
                            }
                        }
                        KeyCode::Enter => {
                            if !self.artist_album_tracks.is_empty() {
                                self.spawn_play_tracks(
                                    self.artist_album_tracks.clone(),
                                    self.artist_album_track_selected,
                                    true,
                                );
                            }
                        }
                        KeyCode::Char('P') => {
                            if !self.artist_album_tracks.is_empty() {
                                self.spawn_play_tracks(self.artist_album_tracks.clone(), 0, true);
                            }
                        }
                        KeyCode::Char('z') => {
                            if !self.artist_album_tracks.is_empty() {
                                self.spawn_play_tracks_opts(
                                    self.artist_album_tracks.clone(),
                                    self.artist_album_track_selected,
                                    true,
                                    Some(true),
                                );
                            }
                        }
                        KeyCode::Char('A') => {
                            if let Some(t) = self
                                .artist_album_tracks
                                .get(self.artist_album_track_selected)
                                .cloned()
                            {
                                self.spawn_append_tracks(vec![t]);
                            }
                        }
                        KeyCode::Char('a') => {
                            if let Some(t) = self
                                .artist_album_tracks
                                .get(self.artist_album_track_selected)
                                .cloned()
                            {
                                self.open_add_to_playlist_picker(t.id, t.title);
                            }
                        }
                        KeyCode::Char('l') | KeyCode::Char('f') => {
                            if let Some(t) = self
                                .artist_album_tracks
                                .get(self.artist_album_track_selected)
                            {
                                self.spawn_toggle_like(t.id);
                            }
                        }
                        KeyCode::Char('r') => {
                            if let Some(t) = self
                                .artist_album_tracks
                                .get(self.artist_album_track_selected)
                                .cloned()
                            {
                                let label =
                                    format!("{} — {}", t.title, artists_line(&t.artists));
                                self.spawn_track_radio(t.id, label);
                            }
                        }
                        _ => {}
                    },
                },
            },
        }
    }

    fn handle_liked_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => self.screen = Screen::MainMenu,
            KeyCode::Up | KeyCode::Char('k') => {
                self.liked_selected = self.liked_selected.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if self.liked_selected + 1 < self.liked_tracks.len() {
                    self.liked_selected += 1;
                }
            }
            KeyCode::PageUp => {
                self.liked_selected = self.liked_selected.saturating_sub(20);
            }
            KeyCode::PageDown => {
                if !self.liked_tracks.is_empty() {
                    self.liked_selected = (self.liked_selected + 20).min(self.liked_tracks.len() - 1);
                }
            }
            KeyCode::Home | KeyCode::Char('g') => {
                self.liked_selected = 0;
            }
            KeyCode::End | KeyCode::Char('G') => {
                if !self.liked_tracks.is_empty() {
                    self.liked_selected = self.liked_tracks.len() - 1;
                }
            }
            KeyCode::Enter => {
                if !self.liked_tracks.is_empty() {
                    self.spawn_play_tracks(self.liked_tracks.clone(), self.liked_selected, true);
                }
            }
            KeyCode::Char('P') => {
                if !self.liked_tracks.is_empty() {
                    self.spawn_play_tracks(self.liked_tracks.clone(), 0, true);
                }
            }
            KeyCode::Char('a') => {
                if let Some(track) = self.liked_tracks.get(self.liked_selected).cloned() {
                    self.open_add_to_playlist_picker(track.id, track.title);
                }
            }
            KeyCode::Char('l') | KeyCode::Char('f') | KeyCode::Char('d') => {
                if let Some(track) = self.liked_tracks.get(self.liked_selected) {
                    self.spawn_toggle_like(track.id);
                }
            }
            KeyCode::Char('r') => {
                if self.require_login_toast() {
                    self.spawn_load_favorite_tracks();
                }
            }
            _ => {}
        }
    }

    fn handle_mixes_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                if self.mix_pane == MixPane::Tracks {
                    self.mix_pane = MixPane::List;
                } else {
                    self.screen = Screen::MainMenu;
                }
            }
            KeyCode::Tab => {
                self.mix_pane = match self.mix_pane {
                    MixPane::List => MixPane::Tracks,
                    MixPane::Tracks => MixPane::List,
                };
            }
            KeyCode::Left | KeyCode::Char('h') => self.mix_pane = MixPane::List,
            KeyCode::Right | KeyCode::Char('l') if self.mix_pane == MixPane::List => {
                self.mix_pane = MixPane::Tracks;
                if let Some(mix) = self.selected_mix() {
                    let id = mix.id.clone();
                    if self.loaded_mix_id.as_deref() != Some(id.as_str()) {
                        self.spawn_load_mix_tracks(id);
                    }
                }
            }
            KeyCode::Char('R') => {
                if self.require_login_toast() {
                    self.loaded_mix_id = None;
                    self.spawn_load_mixes();
                }
            }
            _ => match self.mix_pane {
                MixPane::List => match key.code {
                    KeyCode::Up | KeyCode::Char('k') => {
                        if self.mix_selected > 0 {
                            self.mix_selected -= 1;
                            if let Some(mix) = self.selected_mix() {
                                let id = mix.id.clone();
                                self.spawn_load_mix_tracks(id);
                            }
                        }
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        if self.mix_selected + 1 < self.mixes.len() {
                            self.mix_selected += 1;
                            if let Some(mix) = self.selected_mix() {
                                let id = mix.id.clone();
                                self.spawn_load_mix_tracks(id);
                            }
                        }
                    }
                    KeyCode::Enter | KeyCode::Char('P') => {
                        if !self.mix_tracks.is_empty()
                            && self.loaded_mix_id.as_deref()
                                == self.selected_mix().map(|m| m.id.as_str())
                        {
                            self.spawn_play_tracks_opts(self.mix_tracks.clone(), 0, true, None);
                        } else if let Some(mix) = self.selected_mix() {
                            self.spawn_play_mix_id(mix.id.clone(), mix.title.clone(), false);
                        }
                    }
                    KeyCode::Char('z') | KeyCode::Char('S') => {
                        if !self.mix_tracks.is_empty()
                            && self.loaded_mix_id.as_deref()
                                == self.selected_mix().map(|m| m.id.as_str())
                        {
                            self.spawn_play_tracks_opts(
                                self.mix_tracks.clone(),
                                0,
                                true,
                                Some(true),
                            );
                        } else if let Some(mix) = self.selected_mix() {
                            self.spawn_play_mix_id(mix.id.clone(), mix.title.clone(), true);
                        }
                    }
                    KeyCode::Char('a') => {
                        if !self.mix_tracks.is_empty() {
                            self.spawn_append_tracks(self.mix_tracks.clone());
                        }
                    }
                    _ => {}
                },
                MixPane::Tracks => match key.code {
                    KeyCode::Up | KeyCode::Char('k') => {
                        self.mix_track_selected = self.mix_track_selected.saturating_sub(1);
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        if self.mix_track_selected + 1 < self.mix_tracks.len() {
                            self.mix_track_selected += 1;
                        }
                    }
                    KeyCode::Enter => {
                        if !self.mix_tracks.is_empty() {
                            self.spawn_play_tracks_opts(
                                self.mix_tracks.clone(),
                                self.mix_track_selected,
                                true,
                                None,
                            );
                        }
                    }
                    KeyCode::Char('z') | KeyCode::Char('S') => {
                        if !self.mix_tracks.is_empty() {
                            self.spawn_play_tracks_opts(
                                self.mix_tracks.clone(),
                                self.mix_track_selected,
                                true,
                                Some(true),
                            );
                        }
                    }
                    KeyCode::Char('a') => {
                        if let Some(track) = self.mix_tracks.get(self.mix_track_selected).cloned() {
                            self.spawn_append_tracks(vec![track]);
                        }
                    }
                    KeyCode::Char('l') | KeyCode::Char('f') => {
                        if let Some(track) = self.mix_tracks.get(self.mix_track_selected) {
                            self.spawn_toggle_like(track.id);
                        }
                    }
                    KeyCode::Char('r') => {
                        if let Some(track) = self.mix_tracks.get(self.mix_track_selected).cloned() {
                            let label =
                                format!("{} — {}", track.title, artists_line(&track.artists));
                            self.spawn_track_radio(track.id, label);
                        }
                    }
                    _ => {}
                },
            },
        }
    }

    fn handle_queue_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => self.screen = Screen::MainMenu,
            KeyCode::Up | KeyCode::Char('k') => {
                self.queue_selected = self.queue_selected.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if self.queue_selected + 1 < self.player.queue.len() {
                    self.queue_selected += 1;
                }
            }
            KeyCode::Enter => {
                if self.queue_selected < self.player.queue.len() {
                    if let Ok(mut player) = PlayerClient::connect() {
                        if let Err(e) = player.jump_to(self.queue_selected) {
                            self.set_error(format!("Could not jump to track: {e}"));
                        } else {
                            self.on_tick();
                            self.open_screen(Screen::Player);
                        }
                    } else {
                        self.set_error("No active player.");
                    }
                }
            }
            KeyCode::Char('z') => self.player_toggle_shuffle(),
            KeyCode::Char('r') => {
                if let Some(item) = self.player.queue.get(self.queue_selected).cloned() {
                    let label = format!("{} — {}", item.title, item.artist);
                    self.spawn_track_radio(item.track_id, label);
                }
            }
            KeyCode::Char('s') => self.player_stop(),
            KeyCode::Char('n') => self.player_next(),
            KeyCode::Char('p') => self.player_prev(),
            _ => {}
        }
    }

    fn handle_account_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => self.screen = Screen::MainMenu,
            KeyCode::Enter | KeyCode::Char('L') => {
                if matches!(
                    self.device_login,
                    DeviceLoginState::Idle | DeviceLoginState::Failed(_)
                ) {
                    self.spawn_device_login();
                }
            }
            KeyCode::Char('o') | KeyCode::Char('x') => {
                if self.is_logged_in() {
                    match auth::delete() {
                        Ok(_) => {
                            self.auth = None;
                            self.liked_ids.clear();
                            self.liked_loaded = false;
                            self.liked_tracks.clear();
                            self.playlists.clear();
                            self.playlist_tracks.clear();
                            self.loaded_playlist_uuid = None;
                            self.set_info("Logged out; stored credentials deleted.");
                        }
                        Err(e) => self.set_error(format!("Logout failed: {e}")),
                    }
                }
            }
            KeyCode::Char('s') => {
                if let Some(mut session) = self.lastfm.clone() {
                    session.enabled = !session.enabled;
                    match lastfm::save_session(&session) {
                        Ok(()) => {
                            let label = if session.enabled { "ON" } else { "OFF" };
                            self.lastfm = Some(session);
                            self.set_info(format!("Last.fm scrobbling: {label}"));
                        }
                        Err(e) => self.set_error(format!("Could not update Last.fm config: {e}")),
                    }
                }
            }
            KeyCode::Char('v') => {
                if let Some(mut session) = self.lastfm.clone() {
                    session.sync_loved = !session.sync_loved;
                    match lastfm::save_session(&session) {
                        Ok(()) => {
                            let label = if session.sync_loved { "ON" } else { "OFF" };
                            self.lastfm = Some(session);
                            self.set_info(format!("Last.fm loved-track sync: {label}"));
                        }
                        Err(e) => self.set_error(format!("Could not update Last.fm config: {e}")),
                    }
                }
            }
            KeyCode::Char('c') => {
                if matches!(
                    self.lastfm_login,
                    LastFmLoginState::Idle | LastFmLoginState::Failed(_)
                ) {
                    self.spawn_lastfm_login();
                }
            }
            KeyCode::Char('y') => {
                if self.lastfm.is_some() {
                    self.spawn_lastfm_sync();
                } else {
                    self.set_error("Last.fm not connected — press [c] to connect in your browser.");
                }
            }
            KeyCode::Char('u') => {
                if self.lastfm.is_some() {
                    match lastfm::delete_session() {
                        Ok(_) => {
                            self.lastfm = None;
                            self.set_info("Disconnected Last.fm account.");
                        }
                        Err(e) => self.set_error(format!("Could not disconnect Last.fm: {e}")),
                    }
                }
            }
            KeyCode::Char('p') => {
                let res = if self.path_configured {
                    install::remove_from_path()
                } else {
                    install::add_to_path()
                };
                match res {
                    Ok(msg) => {
                        self.path_configured = install::status()
                            .map(|s| {
                                s.exe_installed
                                    && (s.in_current_path || !s.configured_targets.is_empty())
                            })
                            .unwrap_or(!self.path_configured);
                        let first_line = msg.lines().next().unwrap_or(&msg).to_string();
                        self.set_info(first_line);
                    }
                    Err(e) => self.set_error(format!("PATH update failed: {e:#}")),
                }
            }
            KeyCode::Char('U') => {
                if !self.update_in_progress {
                    self.spawn_self_update();
                }
            }
            KeyCode::Char('k') => self.open_screen(Screen::Keybindings),
            KeyCode::Char('K') => self.player_kill_all(),
            _ => {}
        }
    }

    fn handle_modal_key(&mut self, key: KeyEvent) {
        let Some(modal) = self.modal.take() else {
            return;
        };

        match modal {
            Modal::CreatePlaylist {
                mut title,
                mut description,
                mut active_field,
            } => match key.code {
                KeyCode::Esc => {}
                KeyCode::Tab | KeyCode::Down | KeyCode::Up => {
                    active_field = 1 - active_field;
                    self.modal = Some(Modal::CreatePlaylist {
                        title,
                        description,
                        active_field,
                    });
                }
                KeyCode::Enter => {
                    if title.trim().is_empty() {
                        self.set_error("Playlist title cannot be empty.");
                        self.modal = Some(Modal::CreatePlaylist {
                            title,
                            description,
                            active_field: 0,
                        });
                    } else {
                        self.spawn_create_playlist(title.trim().to_string(), description.trim().to_string());
                    }
                }
                KeyCode::Backspace => {
                    if active_field == 0 {
                        title.pop();
                    } else {
                        description.pop();
                    }
                    self.modal = Some(Modal::CreatePlaylist {
                        title,
                        description,
                        active_field,
                    });
                }
                KeyCode::Char(c) => {
                    if active_field == 0 {
                        title.push(c);
                    } else {
                        description.push(c);
                    }
                    self.modal = Some(Modal::CreatePlaylist {
                        title,
                        description,
                        active_field,
                    });
                }
                _ => {
                    self.modal = Some(Modal::CreatePlaylist {
                        title,
                        description,
                        active_field,
                    });
                }
            },
            Modal::EditPlaylist {
                uuid,
                mut title,
                mut description,
                mut active_field,
            } => match key.code {
                KeyCode::Esc => {}
                KeyCode::Tab | KeyCode::Down | KeyCode::Up => {
                    active_field = 1 - active_field;
                    self.modal = Some(Modal::EditPlaylist {
                        uuid,
                        title,
                        description,
                        active_field,
                    });
                }
                KeyCode::Enter => {
                    if title.trim().is_empty() {
                        self.set_error("Playlist title cannot be empty.");
                        self.modal = Some(Modal::EditPlaylist {
                            uuid,
                            title,
                            description,
                            active_field: 0,
                        });
                    } else {
                        self.spawn_edit_playlist(
                            uuid,
                            title.trim().to_string(),
                            description.trim().to_string(),
                        );
                    }
                }
                KeyCode::Backspace => {
                    if active_field == 0 {
                        title.pop();
                    } else {
                        description.pop();
                    }
                    self.modal = Some(Modal::EditPlaylist {
                        uuid,
                        title,
                        description,
                        active_field,
                    });
                }
                KeyCode::Char(c) => {
                    if active_field == 0 {
                        title.push(c);
                    } else {
                        description.push(c);
                    }
                    self.modal = Some(Modal::EditPlaylist {
                        uuid,
                        title,
                        description,
                        active_field,
                    });
                }
                _ => {
                    self.modal = Some(Modal::EditPlaylist {
                        uuid,
                        title,
                        description,
                        active_field,
                    });
                }
            },
            Modal::ConfirmDeletePlaylist { uuid, title } => match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => {
                    self.spawn_delete_playlist(uuid, title);
                }
                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {}
                _ => {
                    self.modal = Some(Modal::ConfirmDeletePlaylist { uuid, title });
                }
            },
            Modal::AddTrackSearch {
                playlist_uuid,
                playlist_title,
                mut query,
                results,
                mut selected,
                mut searching,
                mut input_focused,
            } => {
                if key.code == KeyCode::Esc {
                    return;
                }
                if input_focused {
                    match key.code {
                        KeyCode::Enter => {
                            let trimmed = query.trim().to_string();
                            if !trimmed.is_empty() {
                                searching = true;
                                self.spawn_add_track_search(trimmed);
                            }
                        }
                        KeyCode::Tab | KeyCode::Down => {
                            if !results.is_empty() {
                                input_focused = false;
                            }
                        }
                        KeyCode::Backspace => {
                            query.pop();
                        }
                        KeyCode::Char(c) => {
                            query.push(c);
                        }
                        _ => {}
                    }
                    self.modal = Some(Modal::AddTrackSearch {
                        playlist_uuid,
                        playlist_title,
                        query,
                        results,
                        selected,
                        searching,
                        input_focused,
                    });
                } else {
                    match key.code {
                        KeyCode::Tab | KeyCode::Char('/') => {
                            input_focused = true;
                            self.modal = Some(Modal::AddTrackSearch {
                                playlist_uuid,
                                playlist_title,
                                query,
                                results,
                                selected,
                                searching,
                                input_focused,
                            });
                        }
                        KeyCode::Up | KeyCode::Char('k') => {
                            if selected == 0 {
                                input_focused = true;
                            } else {
                                selected -= 1;
                            }
                            self.modal = Some(Modal::AddTrackSearch {
                                playlist_uuid,
                                playlist_title,
                                query,
                                results,
                                selected,
                                searching,
                                input_focused,
                            });
                        }
                        KeyCode::Down | KeyCode::Char('j') => {
                            if selected + 1 < results.len() {
                                selected += 1;
                            }
                            self.modal = Some(Modal::AddTrackSearch {
                                playlist_uuid,
                                playlist_title,
                                query,
                                results,
                                selected,
                                searching,
                                input_focused,
                            });
                        }
                        KeyCode::Enter => {
                            if let Some(track) = results.get(selected) {
                                self.spawn_add_track_to_playlist(
                                    playlist_uuid,
                                    playlist_title,
                                    track.id,
                                    track.title.clone(),
                                );
                            }
                        }
                        _ => {
                            self.modal = Some(Modal::AddTrackSearch {
                                playlist_uuid,
                                playlist_title,
                                query,
                                results,
                                selected,
                                searching,
                                input_focused,
                            });
                        }
                    }
                }
            }
            Modal::PickPlaylistForTrack {
                track_id,
                track_title,
                mut selected,
            } => match key.code {
                KeyCode::Esc => {}
                KeyCode::Up | KeyCode::Char('k') => {
                    selected = selected.saturating_sub(1);
                    self.modal = Some(Modal::PickPlaylistForTrack {
                        track_id,
                        track_title,
                        selected,
                    });
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if selected + 1 < self.playlists.len() {
                        selected += 1;
                    }
                    self.modal = Some(Modal::PickPlaylistForTrack {
                        track_id,
                        track_title,
                        selected,
                    });
                }
                KeyCode::Enter => {
                    if let Some(pl) = self.playlists.get(selected) {
                        self.spawn_add_track_to_playlist(
                            pl.uuid.clone(),
                            pl.title.clone(),
                            track_id,
                            track_title,
                        );
                    }
                }
                _ => {
                    self.modal = Some(Modal::PickPlaylistForTrack {
                        track_id,
                        track_title,
                        selected,
                    });
                }
            },
        }
    }

    fn require_login_toast(&mut self) -> bool {
        if self.is_logged_in() {
            true
        } else {
            self.set_error("Not logged in — open Account & Login (6) to sign in via device flow.");
            false
        }
    }

    fn open_add_to_playlist_picker(&mut self, track_id: u64, track_title: String) {
        if !self.require_login_toast() {
            return;
        }
        if self.playlists.is_empty() && !self.playlists_loading {
            self.spawn_load_playlists();
        }
        self.modal = Some(Modal::PickPlaylistForTrack {
            track_id,
            track_title,
            selected: 0,
        });
    }

    fn load_selected_playlist_tracks(&mut self) {
        if let Some(pl) = self.playlists.get(self.playlist_selected) {
            let uuid = pl.uuid.clone();
            if self.loaded_playlist_uuid.as_deref() != Some(uuid.as_str()) {
                self.spawn_load_playlist_tracks(uuid);
            }
        }
    }

    // --- Direct built-in player controls (identical to CLI controls) ---

    fn player_toggle_pause(&mut self) {
        match PlayerClient::connect() {
            Ok(mut p) => {
                if let Err(e) = p.toggle() {
                    self.set_error(format!("Pause toggle failed: {e}"));
                } else {
                    self.on_tick();
                }
            }
            Err(_) => self.set_info("No active player. Play a track first."),
        }
    }

    fn player_next(&mut self) {
        match PlayerClient::connect() {
            Ok(mut p) => {
                if let Err(e) = p.next() {
                    self.set_error(format!("Next track failed: {e}"));
                } else {
                    self.on_tick();
                }
            }
            Err(_) => self.set_info("No active player."),
        }
    }

    fn player_prev(&mut self) {
        match PlayerClient::connect() {
            Ok(mut p) => {
                if let Err(e) = p.prev() {
                    self.set_error(format!("Previous track failed: {e}"));
                } else {
                    self.on_tick();
                }
            }
            Err(_) => self.set_info("No active player."),
        }
    }

    fn player_seek_relative(&mut self, delta: f64) {
        match PlayerClient::connect() {
            Ok(mut p) => {
                if let Err(e) = p.seek_relative(delta) {
                    self.set_error(format!("Seek failed: {e}"));
                } else {
                    self.on_tick();
                }
            }
            Err(_) => self.set_info("No active player."),
        }
    }

    fn player_adjust_volume(&mut self, delta: i16) {
        match PlayerClient::connect() {
            Ok(mut p) => {
                let target = (self.player.volume as i16 + delta).clamp(0, 100) as u8;
                if let Err(e) = p.set_volume(target) {
                    self.set_error(format!("Volume change failed: {e}"));
                } else {
                    self.player.volume = target;
                }
            }
            Err(_) => self.set_info("No active player."),
        }
    }

    fn player_stop(&mut self) {
        if let Ok(mut p) = PlayerClient::connect() {
            p.quit();
            self.player = PlayerSnapshot::default();
            self.lyrics = LyricsState::Idle;
            self.set_info("Player stopped.");
        } else {
            self.set_info("Player is already stopped.");
        }
    }

    fn player_kill_all(&mut self) {
        let summary = ipc::kill_all_processes();
        self.player = PlayerSnapshot::default();
        self.lyrics = LyricsState::Idle;
        if !summary.killed_pids.is_empty() {
            self.set_info(format!(
                "Killed {} background termitide process(es).",
                summary.killed_pids.len()
            ));
        } else if summary.stopped_gracefully {
            self.set_info("Stopped background player daemon.");
        } else {
            self.set_info("No background termitide processes running.");
        }
    }

    fn player_toggle_shuffle(&mut self) {
        match PlayerClient::connect() {
            Ok(mut p) => match p.set_shuffle(None) {
                Ok(active) => {
                    self.player.shuffle = active;
                    self.on_tick();
                    self.set_info(format!(
                        "Queue shuffle: {}",
                        if active { "ON ⇄" } else { "OFF" }
                    ));
                }
                Err(e) => self.set_error(format!("Could not toggle shuffle: {e}")),
            },
            Err(_) => self.set_info("No active player."),
        }
    }

    // --- Background async workers ---

    pub fn maybe_trigger_lyrics_fetch(&mut self) {
        let Some(track) = self.player.current_track().cloned() else {
            self.lyrics = LyricsState::Idle;
            return;
        };
        match &self.lyrics {
            LyricsState::Loading(id) | LyricsState::NotFound(id) if *id == track.track_id => {
                return
            }
            LyricsState::Loaded(data) if data.track_id == track.track_id => return,
            _ => {}
        }

        let track_id = track.track_id;
        self.lyrics = LyricsState::Loading(track_id);
        let config = self.config.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = lyrics::fetch_lyrics(
                &config,
                track.track_id,
                &track.title,
                &track.artist,
                track.duration,
            )
            .await
            .ok()
            .flatten();
            let _ = tx.send(BgEvent::LyricsLoaded { track_id, result });
        });
    }

    fn spawn_load_favorite_ids(&self) {
        let config = self.config.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let res = match api::authenticated_client(&config) {
                Ok(client) => api::fetch_favorite_track_ids(&config, &client)
                    .await
                    .map_err(|e| format!("{e:#}")),
                Err(e) => Err(format!("{e:#}")),
            };
            let _ = tx.send(BgEvent::FavoriteIdsLoaded(res));
        });
    }

    fn spawn_load_favorite_tracks(&mut self) {
        self.liked_tracks_loading = true;
        let config = self.config.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let res = match api::authenticated_client(&config) {
                Ok(client) => api::fetch_all_favorite_tracks(&client)
                    .await
                    .map_err(|e| format!("{e:#}")),
                Err(e) => Err(format!("{e:#}")),
            };
            let _ = tx.send(BgEvent::FavoriteTracksLoaded(res));
        });
    }

    fn spawn_self_update(&mut self) {
        self.update_in_progress = true;
        self.set_info("Checking GitHub Releases for updates…");
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let res = updater::run_update(false, false)
                .await
                .map(|outcome| match outcome {
                    updater::UpdateOutcome::AlreadyUpToDate { current, .. } => {
                        format!("termitide {current} is already up to date.")
                    }
                    updater::UpdateOutcome::Available { latest, .. } => {
                        format!("Update available: {latest}")
                    }
                    updater::UpdateOutcome::Updated { from, to, .. } => {
                        format!("Updated {from} → {to}! Restart termitide to use it.")
                    }
                })
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(BgEvent::UpdateFinished(res));
        });
    }

    fn spawn_load_playlists(&mut self) {
        self.playlists_loading = true;
        let config = self.config.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let res = match api::authenticated_client(&config) {
                Ok(client) => client
                    .user_playlists(Some(0), Some(100))
                    .await
                    .map(|p| p.items)
                    .map_err(|e| format!("{e:#}")),
                Err(e) => Err(format!("{e:#}")),
            };
            let _ = tx.send(BgEvent::PlaylistsLoaded(res));
        });
    }

    fn spawn_load_playlist_tracks(&mut self, uuid: String) {
        self.loaded_playlist_uuid = Some(uuid.clone());
        self.playlist_tracks_loading = true;
        self.playlist_tracks.clear();
        self.playlist_track_selected = 0;

        let config = self.config.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = match api::authenticated_client(&config) {
                Ok(client) => client
                    .playlist_tracks(&uuid, Some(0), Some(100))
                    .await
                    .map(|p| p.items)
                    .map_err(|e| format!("{e:#}")),
                Err(e) => Err(format!("{e:#}")),
            };
            let _ = tx.send(BgEvent::PlaylistTracksLoaded { uuid, result });
        });
    }

    fn spawn_search(&mut self, query: String, tab: SearchTab) {
        self.search_loading = true;
        let config = self.config.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = match api::authenticated_client(&config) {
                Ok(client) => match tab {
                    SearchTab::PlaylistsAll
                    | SearchTab::PlaylistsUser
                    | SearchTab::PlaylistsTidal => {
                        let origin = match tab {
                            SearchTab::PlaylistsUser => api::PlaylistOrigin::User,
                            SearchTab::PlaylistsTidal => api::PlaylistOrigin::Tidal,
                            _ => api::PlaylistOrigin::All,
                        };
                        api::search_playlists(&config, &client, &query, origin, 30)
                            .await
                            .map(|playlists| TuiSearchResults {
                                playlists,
                                ..Default::default()
                            })
                            .map_err(|e| format!("{e:#}"))
                    }
                    SearchTab::Tracks | SearchTab::Artists | SearchTab::Albums => {
                        let mut sq = SearchQuery::new(&query);
                        sq.limit = Some(25);
                        sq.search_types = Some(vec![match tab {
                            SearchTab::Tracks => ResourceType::Track,
                            SearchTab::Artists => ResourceType::Artist,
                            SearchTab::Albums => ResourceType::Album,
                            _ => unreachable!(),
                        }]);
                        client
                            .search(sq)
                            .await
                            .map(|r| TuiSearchResults {
                                tracks: r.tracks.items,
                                artists: r.artists.items,
                                albums: r.albums.items,
                                playlists: Vec::new(),
                            })
                            .map_err(|e| format!("{e:#}"))
                    }
                },
                Err(e) => Err(format!("{e:#}")),
            };
            let _ = tx.send(BgEvent::SearchCompleted { tab, result });
        });
    }

    fn spawn_load_artist_profile(&mut self, artist_id: u64) {
        let config = self.config.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = match api::authenticated_client(&config) {
                Ok(client) => api::fetch_artist_profile(&config, &client, artist_id)
                    .await
                    .map_err(|e| format!("{e:#}")),
                Err(e) => Err(format!("{e:#}")),
            };
            let _ = tx.send(BgEvent::ArtistProfileLoaded { artist_id, result });
        });
    }

    fn spawn_load_artist_album_tracks(&mut self, album_id: u64) {
        self.artist_loaded_album_id = Some(album_id);
        self.artist_album_tracks_loading = true;
        self.artist_album_tracks.clear();
        self.artist_album_track_selected = 0;

        let config = self.config.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = match api::authenticated_client(&config) {
                Ok(client) => client
                    .album_tracks(album_id, Some(0), Some(100))
                    .await
                    .map(|p| p.items)
                    .map_err(|e| format!("{e:#}")),
                Err(e) => Err(format!("{e:#}")),
            };
            let _ = tx.send(BgEvent::ArtistAlbumTracksLoaded { album_id, result });
        });
    }

    fn spawn_play_album_id(&mut self, album_id: u64, title: String, shuffle: bool) {
        if !self.require_login_toast() {
            return;
        }
        self.set_info(format!("Loading \"{title}\" for playback…"));
        self.open_screen(Screen::Player);
        let config = self.config.clone();
        let quality = self.quality;
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let res = match api::authenticated_client(&config) {
                Ok(client) => match client
                    .album_tracks(album_id, Some(0), Some(player::MAX_QUEUE as u32))
                    .await
                {
                    Ok(page) => tokio::task::spawn_blocking(move || {
                        player::play_tracks(
                            &page.items,
                            quality,
                            0,
                            if shuffle { Some(true) } else { None },
                        )
                        .map(|metas| {
                            format!(
                                "Playing \"{title}\" ({} tracks{})",
                                metas.len(),
                                if shuffle { ", shuffled" } else { "" }
                            )
                        })
                        .map_err(|e| format!("{e:#}"))
                    })
                    .await
                    .unwrap_or_else(|e| Err(format!("{e}"))),
                    Err(e) => Err(format!("{e:#}")),
                },
                Err(e) => Err(format!("{e:#}")),
            };
            let _ = tx.send(BgEvent::PlaybackStarted(res));
        });
    }

    fn spawn_append_album_id(&mut self, album_id: u64, title: String) {
        if !self.require_login_toast() {
            return;
        }
        self.set_info(format!("Queueing \"{title}\"…"));
        let config = self.config.clone();
        let quality = self.quality;
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let res = match api::authenticated_client(&config) {
                Ok(client) => match client
                    .album_tracks(album_id, Some(0), Some(player::MAX_QUEUE as u32))
                    .await
                {
                    Ok(page) => tokio::task::spawn_blocking(move || {
                        player::append_tracks(&page.items, quality)
                            .map(|metas| format!("Queued \"{title}\" ({} tracks).", metas.len()))
                            .map_err(|e| format!("{e:#}"))
                    })
                    .await
                    .unwrap_or_else(|e| Err(format!("{e}"))),
                    Err(e) => Err(format!("{e:#}")),
                },
                Err(e) => Err(format!("{e:#}")),
            };
            let _ = tx.send(BgEvent::PlaybackStarted(res));
        });
    }

    fn spawn_append_playlist_uuid(&mut self, uuid: String, title: String) {
        if !self.require_login_toast() {
            return;
        }
        self.set_info(format!("Queueing playlist \"{title}\"…"));
        let config = self.config.clone();
        let quality = self.quality;
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let res = match api::authenticated_client(&config) {
                Ok(client) => match client
                    .playlist_tracks(&uuid, Some(0), Some(player::MAX_QUEUE as u32))
                    .await
                {
                    Ok(page) => tokio::task::spawn_blocking(move || {
                        player::append_tracks(&page.items, quality)
                            .map(|metas| format!("Queued \"{title}\" ({} tracks).", metas.len()))
                            .map_err(|e| format!("{e:#}"))
                    })
                    .await
                    .unwrap_or_else(|e| Err(format!("{e}"))),
                    Err(e) => Err(format!("{e:#}")),
                },
                Err(e) => Err(format!("{e:#}")),
            };
            let _ = tx.send(BgEvent::PlaybackStarted(res));
        });
    }

    fn spawn_artist_radio(&mut self, artist_id: u64, artist_name: String) {
        if !self.require_login_toast() {
            return;
        }
        self.set_info(format!("Starting Artist Radio for {artist_name}…"));
        self.open_screen(Screen::Player);
        let config = self.config.clone();
        let quality = self.quality;
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let res = match api::authenticated_client(&config) {
                Ok(client) => match api::fetch_artist_radio(&config, &client, artist_id, 50).await {
                    Ok(tracks) => tokio::task::spawn_blocking(move || {
                        player::play_tracks(&tracks, quality, 0, None)
                            .map(|metas| {
                                format!(
                                    "Artist Radio ({artist_name}) — {} tracks queued",
                                    metas.len()
                                )
                            })
                            .map_err(|e| format!("{e:#}"))
                    })
                    .await
                    .unwrap_or_else(|e| Err(format!("{e}"))),
                    Err(e) => Err(format!("{e:#}")),
                },
                Err(e) => Err(format!("{e:#}")),
            };
            let _ = tx.send(BgEvent::PlaybackStarted(res));
        });
    }

    fn spawn_add_track_search(&self, query: String) {
        let config = self.config.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let res = match api::authenticated_client(&config) {
                Ok(client) => {
                    let mut sq = SearchQuery::new(&query);
                    sq.limit = Some(15);
                    sq.search_types = Some(vec![ResourceType::Track]);
                    client
                        .search(sq)
                        .await
                        .map(|r| r.tracks.items)
                        .map_err(|e| format!("{e:#}"))
                }
                Err(e) => Err(format!("{e:#}")),
            };
            let _ = tx.send(BgEvent::AddTrackSearchCompleted(res));
        });
    }

    fn lookup_track_meta(&self, track_id: u64) -> Option<(String, String)> {
        if let Some(cur) = self.player.current_track() {
            if cur.track_id == track_id {
                return Some((cur.artist.clone(), cur.title.clone()));
            }
        }
        for list in [&self.liked_tracks, &self.playlist_tracks, &self.search_results] {
            if let Some(t) = list.iter().find(|t| t.id == track_id) {
                return Some((artists_line(&t.artists), t.title.clone()));
            }
        }
        None
    }

    fn spawn_toggle_like(&mut self, track_id: u64) {
        if !self.require_login_toast() {
            return;
        }
        let currently_liked = self.liked_ids.contains(&track_id);
        let now_liked = !currently_liked;
        // Optimistic update so the UI feels instant.
        if now_liked {
            self.liked_ids.insert(track_id);
        } else {
            self.liked_ids.remove(&track_id);
        }

        let known_meta = self.lookup_track_meta(track_id);
        let config = self.config.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = match api::authenticated_client(&config) {
                Ok(client) => {
                    let tidal_res = if now_liked {
                        client
                            .add_favorite_track(track_id)
                            .await
                            .map_err(|e| format!("{e:#}"))
                    } else {
                        client
                            .remove_favorite_track(track_id)
                            .await
                            .map_err(|e| format!("{e:#}"))
                    };
                    if tidal_res.is_ok() {
                        if let Ok(Some(session)) = lastfm::load_session() {
                            if session.enabled && session.sync_loved {
                                let meta = match known_meta {
                                    Some(m) => Some(m),
                                    None => client
                                        .track(track_id)
                                        .await
                                        .ok()
                                        .map(|t| (artists_line(&t.artists), t.title)),
                                };
                                if let Some((artist, title)) = meta {
                                    let _ = if now_liked {
                                        lastfm::love_track(&session, &artist, &title).await
                                    } else {
                                        lastfm::unlove_track(&session, &artist, &title).await
                                    };
                                }
                            }
                        }
                    }
                    tidal_res
                }
                Err(e) => Err(format!("{e:#}")),
            };
            let _ = tx.send(BgEvent::LikeToggled {
                track_id,
                now_liked,
                result,
            });
        });
    }

    fn spawn_lastfm_login(&mut self) {
        self.lastfm_login = LastFmLoginState::Starting;
        self.set_info("Opening Last.fm authorization in your browser…");
        let api_key = self.config.lastfm_api_key();
        let api_secret = self.config.lastfm_api_secret();
        let previous = self.lastfm.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let token = match lastfm::get_auth_token(&api_key, &api_secret).await {
                Ok(t) => t,
                Err(e) => {
                    let _ = tx.send(BgEvent::LastFmLoginStarted(Err(format!("{e:#}"))));
                    return;
                }
            };
            let url = lastfm::auth_url(&api_key, &token);
            let _ = tx.send(BgEvent::LastFmLoginStarted(Ok(url)));

            let deadline = Instant::now() + Duration::from_secs(300);
            let (username, session_key) = loop {
                tokio::time::sleep(Duration::from_secs(2)).await;
                match lastfm::get_session(&api_key, &api_secret, &token).await {
                    Ok(lastfm::SessionAuthResult::Authorized {
                        username,
                        session_key,
                    }) => break (username, session_key),
                    Ok(lastfm::SessionAuthResult::Pending) => {
                        if Instant::now() >= deadline {
                            let _ = tx.send(BgEvent::LastFmLoginFinished(Err(
                                "Last.fm authorization timed out; press [c] to try again."
                                    .to_string(),
                            )));
                            return;
                        }
                    }
                    Err(e) => {
                        let _ = tx.send(BgEvent::LastFmLoginFinished(Err(format!("{e:#}"))));
                        return;
                    }
                }
            };

            let session = LastFmSession {
                username,
                session_key,
                api_key,
                api_secret,
                enabled: previous.as_ref().map(|p| p.enabled).unwrap_or(true),
                sync_loved: previous.as_ref().map(|p| p.sync_loved).unwrap_or(true),
            };
            match lastfm::save_session(&session) {
                Ok(()) => {
                    let _ = tx.send(BgEvent::LastFmLoginFinished(Ok(session)));
                }
                Err(e) => {
                    let _ = tx.send(BgEvent::LastFmLoginFinished(Err(format!("{e:#}"))));
                }
            }
        });
    }

    fn spawn_lastfm_sync(&mut self) {
        self.set_info("Syncing with Last.fm…");
        let config = self.config.clone();
        let scrobbles_only = !self.is_logged_in();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let res = crate::commands::lastfm::run_sync(&config, scrobbles_only, true, false, false)
                .await
                .map(|summary| {
                    format!(
                        "Last.fm synced: {} scrobble(s) flushed, {} loved pushed ({} already in sync)",
                        summary.scrobbles_flushed,
                        summary.loved_pushed,
                        summary.already_in_sync
                    )
                })
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(BgEvent::LastFmSynced(res));
        });
    }

    fn spawn_create_playlist(&mut self, title: String, description: String) {
        self.set_info(format!("Creating playlist \"{title}\"…"));
        let config = self.config.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let res = match api::authenticated_client(&config) {
                Ok(client) => client
                    .create_playlist(&title, &description)
                    .await
                    .map_err(|e| format!("{e:#}")),
                Err(e) => Err(format!("{e:#}")),
            };
            let _ = tx.send(BgEvent::PlaylistCreated(res));
        });
    }

    fn spawn_edit_playlist(&mut self, uuid: String, title: String, description: String) {
        self.set_info(format!("Updating playlist \"{title}\"…"));
        let config = self.config.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let res = api::edit_playlist(&config, &uuid, &title, &description)
                .await
                .map(|()| title)
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(BgEvent::PlaylistEdited(res));
        });
    }

    fn spawn_delete_playlist(&mut self, uuid: String, title: String) {
        self.set_info(format!("Deleting playlist \"{title}\"…"));
        let config = self.config.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let res = api::delete_playlist(&config, &uuid)
                .await
                .map(|()| title)
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(BgEvent::PlaylistDeleted(res));
        });
    }

    fn spawn_add_track_to_playlist(
        &mut self,
        playlist_uuid: String,
        playlist_title: String,
        track_id: u64,
        track_title: String,
    ) {
        self.set_info(format!("Adding \"{track_title}\" to \"{playlist_title}\"…"));
        let config = self.config.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = match api::authenticated_client(&config) {
                Ok(client) => match fresh_etag(&client, &playlist_uuid).await {
                    Ok(etag) => client
                        .add_tracks_to_playlist(&playlist_uuid, &etag, vec![track_id], false)
                        .await
                        .map(|()| format!("Added \"{track_title}\" to \"{playlist_title}\""))
                        .map_err(|e| format!("{e:#}")),
                    Err(e) => Err(format!("{e:#}")),
                },
                Err(e) => Err(format!("{e:#}")),
            };
            let _ = tx.send(BgEvent::TrackAddedToPlaylist {
                playlist_uuid,
                result,
            });
        });
    }

    fn spawn_remove_track_from_playlist(
        &mut self,
        playlist_uuid: String,
        track_id: u64,
        track_title: String,
    ) {
        self.set_info(format!("Removing \"{track_title}\"…"));
        let config = self.config.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = match api::authenticated_client(&config) {
                Ok(client) => match fresh_etag(&client, &playlist_uuid).await {
                    Ok(etag) => client
                        .remove_track_from_playlist(&playlist_uuid, &etag, track_id)
                        .await
                        .map(|()| format!("Removed \"{track_title}\" from playlist"))
                        .map_err(|e| format!("{e:#}")),
                    Err(e) => Err(format!("{e:#}")),
                },
                Err(e) => Err(format!("{e:#}")),
            };
            let _ = tx.send(BgEvent::TrackRemovedFromPlaylist {
                playlist_uuid,
                result,
            });
        });
    }

    fn spawn_play_tracks(&mut self, tracks: Vec<Track>, start_index: usize, open_player: bool) {
        self.spawn_play_tracks_opts(tracks, start_index, open_player, None);
    }

    fn spawn_play_tracks_opts(
        &mut self,
        tracks: Vec<Track>,
        start_index: usize,
        open_player: bool,
        shuffle: Option<bool>,
    ) {
        if !self.require_login_toast() {
            return;
        }
        let label = tracks
            .get(start_index)
            .map(|t| format!("{} — {}", t.title, artists_line(&t.artists)))
            .unwrap_or_else(|| "tracks".to_string());
        self.set_info(format!("Starting playback: {label}…"));
        if open_player {
            self.open_screen(Screen::Player);
        }

        let quality = self.quality;
        let tx = self.tx.clone();
        tokio::task::spawn_blocking(move || {
            let res = player::play_tracks(&tracks, quality, start_index, shuffle)
                .map(|metas| {
                    let idx = start_index.min(metas.len().saturating_sub(1));
                    let cur = &metas[idx];
                    format!(
                        "Playing: {} — {}{}",
                        cur.title,
                        cur.artist,
                        if shuffle == Some(true) { " (shuffled)" } else { "" }
                    )
                })
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(BgEvent::PlaybackStarted(res));
        });
    }

    fn spawn_load_mixes(&mut self) {
        self.mixes_loading = true;
        let config = self.config.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let res = match api::authenticated_client(&config) {
                Ok(client) => api::fetch_user_mixes(&config, &client)
                    .await
                    .map_err(|e| format!("{e:#}")),
                Err(e) => Err(format!("{e:#}")),
            };
            let _ = tx.send(BgEvent::MixesLoaded(res));
        });
    }

    fn spawn_load_mix_tracks(&mut self, mix_id: String) {
        self.loaded_mix_id = Some(mix_id.clone());
        self.mix_tracks_loading = true;
        self.mix_tracks.clear();
        self.mix_track_selected = 0;

        let config = self.config.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = match api::authenticated_client(&config) {
                Ok(client) => api::fetch_mix_tracks(&config, &client, &mix_id)
                    .await
                    .map_err(|e| format!("{e:#}")),
                Err(e) => Err(format!("{e:#}")),
            };
            let _ = tx.send(BgEvent::MixTracksLoaded { mix_id, result });
        });
    }

    fn spawn_play_mix_id(&mut self, mix_id: String, mix_title: String, shuffle: bool) {
        if !self.require_login_toast() {
            return;
        }
        self.set_info(format!("Loading mix \"{mix_title}\"…"));
        self.open_screen(Screen::Player);
        let config = self.config.clone();
        let quality = self.quality;
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let res = match api::authenticated_client(&config) {
                Ok(client) => match api::fetch_mix_tracks(&config, &client, &mix_id).await {
                    Ok(tracks) => tokio::task::spawn_blocking(move || {
                        player::play_tracks(
                            &tracks,
                            quality,
                            0,
                            if shuffle { Some(true) } else { None },
                        )
                        .map(|metas| {
                            format!(
                                "Playing \"{mix_title}\" ({} tracks{})",
                                metas.len(),
                                if shuffle { ", shuffled" } else { "" }
                            )
                        })
                        .map_err(|e| format!("{e:#}"))
                    })
                    .await
                    .unwrap_or_else(|e| Err(format!("{e}"))),
                    Err(e) => Err(format!("{e:#}")),
                },
                Err(e) => Err(format!("{e:#}")),
            };
            let _ = tx.send(BgEvent::PlaybackStarted(res));
        });
    }

    fn spawn_track_radio(&mut self, track_id: u64, seed_label: String) {
        if !self.require_login_toast() {
            return;
        }
        self.set_info(format!("Starting Track Radio for {seed_label}…"));
        self.open_screen(Screen::Player);
        let config = self.config.clone();
        let quality = self.quality;
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let res = match api::authenticated_client(&config) {
                Ok(client) => match api::fetch_track_radio(&config, &client, track_id, 50).await {
                    Ok(tracks) => tokio::task::spawn_blocking(move || {
                        player::play_tracks(&tracks, quality, 0, None)
                            .map(|metas| {
                                format!(
                                    "Track Radio ({seed_label}) — {} tracks queued",
                                    metas.len()
                                )
                            })
                            .map_err(|e| format!("{e:#}"))
                    })
                    .await
                    .unwrap_or_else(|e| Err(format!("{e}"))),
                    Err(e) => Err(format!("{e:#}")),
                },
                Err(e) => Err(format!("{e:#}")),
            };
            let _ = tx.send(BgEvent::PlaybackStarted(res));
        });
    }

    fn spawn_play_playlist_uuid(&mut self, uuid: String) {
        if !self.require_login_toast() {
            return;
        }
        self.set_info("Loading playlist for playback…");
        self.open_screen(Screen::Player);
        let config = self.config.clone();
        let quality = self.quality;
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let res = match api::authenticated_client(&config) {
                Ok(client) => match client
                    .playlist_tracks(&uuid, Some(0), Some(player::MAX_QUEUE as u32))
                    .await
                {
                    Ok(page) => tokio::task::spawn_blocking(move || {
                        player::play_tracks(&page.items, quality, 0, None)
                            .map(|metas| format!("Playing playlist ({} tracks)", metas.len()))
                            .map_err(|e| format!("{e:#}"))
                    })
                    .await
                    .unwrap_or_else(|e| Err(format!("{e}"))),
                    Err(e) => Err(format!("{e:#}")),
                },
                Err(e) => Err(format!("{e:#}")),
            };
            let _ = tx.send(BgEvent::PlaybackStarted(res));
        });
    }

    fn spawn_append_tracks(&mut self, tracks: Vec<Track>) {
        if !self.require_login_toast() {
            return;
        }
        self.set_info(format!("Adding {} track(s) to queue…", tracks.len()));
        let quality = self.quality;
        let tx = self.tx.clone();
        tokio::task::spawn_blocking(move || {
            let res = player::append_tracks(&tracks, quality)
                .map(|metas| format!("Queued {} track(s).", metas.len()))
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(BgEvent::PlaybackStarted(res));
        });
    }

    fn spawn_device_login(&mut self) {
        self.device_login = DeviceLoginState::Starting;
        let config = self.config.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let client = api::unauthenticated_client(&config);
            let device_auth = match client.device_authorization().await {
                Ok(d) => d,
                Err(e) => {
                    let _ = tx.send(BgEvent::DeviceFlowStarted(Err(format!("{e:#}"))));
                    return;
                }
            };
            let _ = tx.send(BgEvent::DeviceFlowStarted(Ok((
                device_auth.url.clone(),
                device_auth.user_code.clone(),
                device_auth.expires_in,
            ))));

            let secret = config.client_secret();
            let deadline = Instant::now() + Duration::from_secs(device_auth.expires_in);
            let token = loop {
                tokio::time::sleep(Duration::from_secs(2)).await;
                match client.authorize(&device_auth.device_code, &secret).await {
                    Ok(token) => break token,
                    Err(tidalrs::Error::TidalApiError(e)) if e.status == 400 => {
                        if Instant::now() >= deadline {
                            let _ = tx.send(BgEvent::DeviceFlowFinished(Err(
                                "Login code expired before it was authorized.".to_string(),
                            )));
                            return;
                        }
                    }
                    Err(e) => {
                        let _ = tx.send(BgEvent::DeviceFlowFinished(Err(format!("{e:#}"))));
                        return;
                    }
                }
            };

            let Some(authz) = token.authz() else {
                let _ = tx.send(BgEvent::DeviceFlowFinished(Err(
                    "TIDAL did not return a refresh token.".to_string(),
                )));
                return;
            };
            let stored = StoredAuth {
                access_token: authz.access_token,
                refresh_token: authz.refresh_token,
                user_id: authz.user_id,
                country_code: authz.country_code,
                username: Some(token.user.username.clone()),
                email: Some(token.user.email.clone()),
            };
            match auth::save(&stored) {
                Ok(()) => {
                    let _ = tx.send(BgEvent::DeviceFlowFinished(Ok(stored)));
                }
                Err(e) => {
                    let _ = tx.send(BgEvent::DeviceFlowFinished(Err(format!("{e:#}"))));
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn main_menu_navigates_to_player_window_and_playlists() {
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut app = App::new(
            Config::default(),
            AudioQuality::Lossless,
            "LOSSLESS",
            Screen::MainMenu,
            tx,
        );
        assert_eq!(app.screen, Screen::MainMenu);
        assert_eq!(app.menu_index, 0);

        // Pressing Enter on menu item 0 opens Player Window
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.screen, Screen::Player);

        // Esc returns to Main Menu
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.screen, Screen::MainMenu);

        // Pressing Down + Enter opens Playlists
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(app.menu_index, 1);
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.screen, Screen::Playlists);

        // Shortcut 'w' opens Player Window from anywhere
        app.handle_key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::NONE));
        assert_eq!(app.screen, Screen::Player);
    }
}
