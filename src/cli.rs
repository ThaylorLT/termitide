use clap::{Args, Parser, Subcommand, ValueEnum};

#[derive(Parser)]
#[command(
    name = "termitide",
    version,
    about = "Self-contained Linux & Windows CLI + interactive TUI for TIDAL with built-in audio playback (no mpv or external players required)"
)]
pub struct Cli {
    /// Output machine-readable JSON instead of tables (read commands)
    #[arg(long, global = true)]
    pub json: bool,

    /// Streaming quality (defaults to config value or lossless)
    #[arg(long, global = true, value_enum)]
    pub quality: Option<Quality>,

    /// Subcommand to execute (omit to launch the interactive TUI main menu)
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Copy, Clone, Debug, ValueEnum)]
pub enum Quality {
    Low,
    High,
    Lossless,
    Max,
}

impl From<Quality> for tidalrs::AudioQuality {
    fn from(q: Quality) -> Self {
        match q {
            Quality::Low => tidalrs::AudioQuality::Low,
            Quality::High => tidalrs::AudioQuality::High,
            Quality::Lossless => tidalrs::AudioQuality::Lossless,
            Quality::Max => tidalrs::AudioQuality::HiResLossless,
        }
    }
}

#[derive(Subcommand)]
pub enum Command {
    /// Launch the interactive TUI (main menu, player window, playlists, mixes & radio)
    #[command(alias = "ui", alias = "menu")]
    Tui {
        /// Jump straight into the Player Window
        #[arg(long)]
        player: bool,
        /// Jump straight into the Playlist Manager
        #[arg(long, conflicts_with_all = ["player", "mixes"])]
        playlists: bool,
        /// Jump straight into TIDAL Mixes & Radio
        #[arg(long, conflicts_with_all = ["player", "playlists"])]
        mixes: bool,
    },
    /// Internal detached background audio player daemon (spawned automatically)
    #[command(name = "__daemon", hide = true)]
    Daemon,
    /// Manage authentication with TIDAL
    Auth {
        #[command(subcommand)]
        command: AuthCommand,
    },
    /// Search the TIDAL catalog
    Search {
        query: Vec<String>,
        #[arg(long = "type", value_enum, default_value = "all")]
        kind: SearchKind,
        /// Filter playlist results by creator: all, user, or tidal
        #[arg(long = "playlist-filter", value_enum, default_value = "all")]
        playlist_filter: PlaylistFilter,
        #[arg(long, default_value = "10")]
        limit: u32,
    },
    /// View an artist profile with albums, EPs & singles, and top tracks
    Artist {
        #[command(subcommand)]
        command: ArtistCommand,
    },
    /// Play music directly in the terminal using the built-in audio engine
    Play(PlayArgs),
    /// Control the built-in background audio player
    Player {
        #[command(subcommand)]
        command: PlayerCommand,
    },
    /// Control the TIDAL desktop app via Windows media keys
    App {
        #[command(subcommand)]
        command: AppCommand,
    },
    /// Manage your playlists
    Playlist {
        #[command(subcommand)]
        command: PlaylistCommand,
    },
    /// Browse and play your personalized TIDAL mixes
    Mix {
        #[command(subcommand)]
        command: MixCommand,
    },
    /// Start TIDAL Track Radio or Artist Radio
    Radio {
        #[command(subcommand)]
        command: RadioCommand,
    },
    /// Manage your favorites
    Favorites {
        #[command(subcommand)]
        command: FavoritesCommand,
    },
    /// Sync scrobbles and loved tracks with Last.fm
    Lastfm {
        #[command(subcommand)]
        command: LastfmCommand,
    },
    /// Install or remove termitide in your system PATH bin folder (Linux & Windows)
    Path {
        #[command(subcommand)]
        command: Option<PathCommand>,
    },
    /// Start the Phone Web Remote server and print a scannable QR code
    Remote {
        /// Optional action: start (default), status, stop, or firewall
        #[command(subcommand)]
        command: Option<RemoteCommand>,
        /// Port to listen on (default: 8742)
        #[arg(long, default_value = "8742")]
        port: u16,
        /// Network interface to bind to (default: 0.0.0.0 for LAN access)
        #[arg(long, default_value = "0.0.0.0")]
        bind: String,
        /// Override the LAN IP address encoded in the QR code (useful with VPNs/multiple NICs)
        #[arg(long)]
        host: Option<String>,
        /// Disable pairing token authentication on the LAN
        #[arg(long)]
        no_auth: bool,
        /// Run in foreground instead of detaching into the background
        #[arg(long)]
        foreground: bool,
    },
    /// Internal detached Phone Remote HTTP daemon
    #[command(name = "__remote-daemon", hide = true)]
    RemoteDaemon {
        #[arg(long, default_value = "8742")]
        port: u16,
        #[arg(long, default_value = "0.0.0.0")]
        bind: String,
        #[arg(long)]
        host: Option<String>,
        #[arg(long)]
        no_auth: bool,
    },
    /// Stop and forcefully kill all background termitide processes
    #[command(alias = "kill-all", alias = "killall")]
    Kill,
    /// Check for updates and install the latest GitHub Release automatically
    Update {
        /// Only check if a newer version is available without installing
        #[arg(long)]
        check: bool,
        /// Reinstall the latest release even if already on the same version
        #[arg(long)]
        force: bool,
    },
}

#[derive(Subcommand)]
pub enum RemoteCommand {
    /// Start the Phone Remote server in the background and print the QR code (default)
    Start {
        #[arg(long, default_value = "8742")]
        port: u16,
        #[arg(long, default_value = "0.0.0.0")]
        bind: String,
        #[arg(long)]
        host: Option<String>,
        #[arg(long)]
        no_auth: bool,
        #[arg(long)]
        foreground: bool,
    },
    /// Show the running Phone Remote QR code, URL, and firewall status
    Status,
    /// Stop the background Phone Remote server
    Stop,
    /// Allow incoming smartphone connections through your firewall (Windows / Linux ufw / firewalld)
    Firewall {
        #[arg(long, default_value = "8742")]
        port: u16,
    },
}

#[derive(Subcommand)]
pub enum AuthCommand {
    /// Log in via the TIDAL device flow
    Login,
    /// Delete stored credentials
    Logout,
    /// Show the current session
    Status,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, ValueEnum)]
pub enum SearchKind {
    All,
    Track,
    Album,
    Artist,
    Playlist,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, ValueEnum)]
pub enum PlaylistFilter {
    All,
    User,
    Tidal,
}

impl From<PlaylistFilter> for crate::api::PlaylistOrigin {
    fn from(value: PlaylistFilter) -> Self {
        match value {
            PlaylistFilter::All => crate::api::PlaylistOrigin::All,
            PlaylistFilter::User => crate::api::PlaylistOrigin::User,
            PlaylistFilter::Tidal => crate::api::PlaylistOrigin::Tidal,
        }
    }
}

#[derive(Subcommand)]
pub enum ArtistCommand {
    /// Show full artist profile (bio, top tracks, albums, and EPs & singles)
    Show {
        /// Artist ID or artist name
        target: Vec<String>,
    },
    /// List an artist's studio albums
    Albums {
        /// Artist ID or artist name
        target: Vec<String>,
    },
    /// List an artist's EPs & singles
    Eps {
        /// Artist ID or artist name
        target: Vec<String>,
    },
    /// List an artist's top tracks
    Tracks {
        /// Artist ID or artist name
        target: Vec<String>,
    },
}

#[derive(Args, Clone)]
pub struct PlayArgs {
    /// Search query; the top matching track is played
    pub query: Vec<String>,
    /// Play a specific track by ID
    #[arg(long, conflicts_with_all = ["album", "playlist", "mix", "radio_track", "radio_artist"])]
    pub track: Option<u64>,
    /// Play a whole album by ID
    #[arg(long, conflicts_with_all = ["playlist", "mix", "radio_track", "radio_artist"])]
    pub album: Option<u64>,
    /// Play a whole playlist by UUID
    #[arg(long, conflicts_with_all = ["mix", "radio_track", "radio_artist"])]
    pub playlist: Option<String>,
    /// Play a TIDAL mix by Mix ID
    #[arg(long, conflicts_with_all = ["radio_track", "radio_artist"])]
    pub mix: Option<String>,
    /// Play Track Radio seeded by a TIDAL track ID
    #[arg(long, conflicts_with = "radio_artist")]
    pub radio_track: Option<u64>,
    /// Play Artist Radio seeded by a TIDAL artist ID
    #[arg(long)]
    pub radio_artist: Option<u64>,
    /// Shuffle the loaded queue immediately
    #[arg(long)]
    pub shuffle: bool,
}

#[derive(Subcommand)]
pub enum PlayerCommand {
    /// Start playback (replaces the current queue)
    Play(PlayArgs),
    /// Open the interactive Player Window (lyrics, progress bar, liked status)
    Window,
    /// Pause playback
    Pause,
    /// Resume playback
    Resume,
    /// Toggle pause/resume
    Toggle,
    /// Skip to the next track in the queue
    Next,
    /// Go back to the previous track in the queue
    Prev,
    /// Seek relative to current position (e.g. +10 or -10) or absolute seconds
    Seek {
        /// Seconds to seek (prefix with + or - for relative, or plain number for absolute)
        #[arg(allow_hyphen_values = true)]
        offset: String,
    },
    /// Stop the player and clean up
    Stop,
    /// Forcefully kill all background termitide processes
    Kill,
    /// Show what is playing
    Status,
    /// Show lyrics for the currently playing track
    Lyrics,
    /// Set the player volume (0-100)
    Volume { level: u8 },
    /// Toggle queue shuffle, or set it explicitly (`on` / `off`)
    Shuffle {
        #[arg(value_enum)]
        state: Option<ToggleState>,
    },
    /// Show, shuffle, or extend the queue
    Queue {
        #[command(subcommand)]
        command: Option<QueueCommand>,
    },
}

#[derive(Subcommand)]
pub enum QueueCommand {
    /// Append tracks to the queue
    Add(PlayArgs),
    /// Toggle queue shuffle, or set it explicitly (`on` / `off`)
    Shuffle {
        #[arg(value_enum)]
        state: Option<ToggleState>,
    },
}

#[derive(Subcommand)]
pub enum AppCommand {
    /// Toggle play/pause in the desktop app
    PlayPause,
    /// Next track in the desktop app
    Next,
    /// Previous track in the desktop app
    Prev,
    /// Show desktop app status
    Status,
}

#[derive(Subcommand)]
pub enum PlaylistCommand {
    /// List your playlists
    List,
    /// Show a playlist and its tracks
    Show { id: String },
    /// Create a new playlist
    Create {
        name: String,
        #[arg(long, default_value = "")]
        description: String,
    },
    /// Edit a playlist's title and/or description
    Edit {
        id: String,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        description: Option<String>,
    },
    /// Delete a playlist
    Delete { id: String },
    /// Add tracks to a playlist
    Add {
        id: String,
        #[arg(long = "track", required = true)]
        tracks: Vec<u64>,
    },
    /// Remove a track from a playlist
    Remove {
        id: String,
        #[arg(long)]
        track: u64,
    },
}

#[derive(Subcommand)]
pub enum FavoritesCommand {
    /// List your favorite tracks
    Tracks,
    /// List your favorite albums
    Albums,
    /// List your favorite artists
    Artists,
    /// Add a favorite
    Add(FavoriteItem),
    /// Remove a favorite
    Remove(FavoriteItem),
}

#[derive(Args)]
#[group(required = true, multiple = false)]
pub struct FavoriteItem {
    #[arg(long)]
    pub track: Option<u64>,
    #[arg(long)]
    pub album: Option<u64>,
    #[arg(long)]
    pub artist: Option<u64>,
}

#[derive(Copy, Clone, Debug, ValueEnum)]
pub enum ToggleState {
    On,
    Off,
}

#[derive(Subcommand)]
pub enum LastfmCommand {
    /// Connect your Last.fm account via browser authorization
    Login {
        /// Last.fm API key (or set LASTFM_API_KEY)
        #[arg(long)]
        api_key: Option<String>,
        /// Last.fm shared secret (or set LASTFM_API_SECRET)
        #[arg(long)]
        api_secret: Option<String>,
    },
    /// Disconnect Last.fm and delete stored session credentials
    Logout,
    /// Show Last.fm connection, scrobbling state, and pending offline scrobbles
    Status,
    /// Enable automatic scrobbling
    Enable,
    /// Pause automatic scrobbling without disconnecting your account
    Disable,
    /// Toggle automatic syncing of TIDAL Liked Songs to Last.fm Loved Tracks
    LoveSync {
        #[arg(value_enum)]
        state: ToggleState,
    },
    /// Flush queued offline scrobbles and sync loved tracks between TIDAL and Last.fm
    Sync {
        /// Only flush queued offline scrobbles without syncing loved tracks
        #[arg(long, conflicts_with_all = ["push_loved", "pull_loved"])]
        scrobbles_only: bool,
        /// Push TIDAL Liked Songs to Last.fm Loved Tracks
        #[arg(long)]
        push_loved: bool,
        /// Pull Last.fm Loved Tracks into TIDAL Liked Songs (matches by artist & title)
        #[arg(long)]
        pull_loved: bool,
        /// Show what would be synced without modifying TIDAL or Last.fm
        #[arg(long)]
        dry_run: bool,
    },
    /// Show your recent Last.fm scrobbles
    Recent {
        #[arg(long, default_value = "15")]
        limit: u32,
    },
}

#[derive(Subcommand)]
pub enum MixCommand {
    /// List your personalized TIDAL mixes (My Mixes, Daily Discovery, Artist/Track Mixes)
    List,
    /// Show the tracks inside a TIDAL mix
    Show { id: String },
    /// Play a TIDAL mix directly in the built-in background player
    Play {
        id: String,
        /// Shuffle the mix tracks immediately
        #[arg(long)]
        shuffle: bool,
    },
}

#[derive(Subcommand)]
pub enum RadioCommand {
    /// Start Track Radio seeded by a track ID, search query, or the currently playing track
    Track {
        /// Track ID or search query (omit to seed from the currently playing track)
        target: Vec<String>,
        /// Maximum number of radio tracks to fetch (1-100)
        #[arg(long, default_value = "50")]
        limit: u32,
        /// Shuffle the radio queue immediately
        #[arg(long)]
        shuffle: bool,
        /// Print tracks instead of starting playback
        #[arg(long)]
        list_only: bool,
    },
    /// Start Artist Radio seeded by an artist ID or artist name
    Artist {
        /// Artist ID or name
        target: Vec<String>,
        /// Maximum number of radio tracks to fetch (1-100)
        #[arg(long, default_value = "50")]
        limit: u32,
        /// Shuffle the radio queue immediately
        #[arg(long)]
        shuffle: bool,
        /// Print tracks instead of starting playback
        #[arg(long)]
        list_only: bool,
    },
}

#[derive(Subcommand)]
pub enum PathCommand {
    /// Install termitide into your user PATH bin folder (~/.local/bin or %LOCALAPPDATA%\Programs\termitide)
    Add,
    /// Remove the installed termitide binary and its PATH entry
    Remove,
    /// Show whether termitide is installed and active in PATH
    Status,
}
