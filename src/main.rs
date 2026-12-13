mod api;
mod auth;
mod cli;
mod commands;
mod config;
mod desktop;
mod error;
mod install;
mod keybindings;
mod lastfm;
mod lyrics;
mod output;
mod player;
mod remote;
mod tui;
mod updater;

use clap::Parser;
use cli::{
    ArtistCommand, AuthCommand, Cli, Command, FavoritesCommand, LastfmCommand, MixCommand,
    PathCommand, PlayerCommand, PlaylistCommand, QueueCommand, RadioCommand, RemoteCommand,
    ToggleState,
};
use error::CliError;
use tui::app::Screen;

#[cfg(windows)]
fn init_windows_console() {
    #[link(name = "kernel32")]
    extern "system" {
        fn SetConsoleOutputCP(w_code_page_id: u32) -> i32;
        fn SetConsoleCP(w_code_page_id: u32) -> i32;
    }
    const CP_UTF8: u32 = 65001;
    unsafe {
        let _ = SetConsoleOutputCP(CP_UTF8);
        let _ = SetConsoleCP(CP_UTF8);
    }
}

#[tokio::main]
async fn main() {
    #[cfg(windows)]
    init_windows_console();

    updater::cleanup_old_binary();

    let cli = Cli::parse();
    if let Err(e) = run(cli).await {
        eprintln!("Error: {e:#}");
        let code = e
            .downcast_ref::<CliError>()
            .map(CliError::exit_code)
            .unwrap_or(1);
        std::process::exit(code);
    }
}

async fn run(cli: Cli) -> anyhow::Result<()> {
    let config = config::Config::load()?;
    let quality = config.quality(cli.quality);
    let quality_label = config.quality_label(cli.quality);
    let json = cli.json;

    let Some(command) = cli.command else {
        return tui::run(config, quality, quality_label, Screen::MainMenu).await;
    };

    match command {
        Command::Tui {
            player,
            playlists,
            mixes,
        } => {
            let start = if player {
                Screen::Player
            } else if playlists {
                Screen::Playlists
            } else if mixes {
                Screen::Mixes
            } else {
                Screen::MainMenu
            };
            tui::run(config, quality, quality_label, start).await?;
        }
        Command::Daemon => {
            player::engine::run_daemon(config).await?;
        }
        Command::Auth { command } => match command {
            AuthCommand::Login => commands::auth::login(&config).await?,
            AuthCommand::Logout => commands::auth::logout()?,
            AuthCommand::Status => commands::auth::status(json)?,
        },
        Command::Search {
            query,
            kind,
            playlist_filter,
            limit,
        } => {
            let client = api::authenticated_client(&config)?;
            commands::search::run(&config, &client, &query, kind, playlist_filter, limit, json)
                .await?;
        }
        Command::Artist { command } => {
            let client = api::authenticated_client(&config)?;
            match command {
                ArtistCommand::Show { target } => {
                    commands::artist::show(&config, &client, &target, json).await?
                }
                ArtistCommand::Albums { target } => {
                    commands::artist::albums(&config, &client, &target, json).await?
                }
                ArtistCommand::Eps { target } => {
                    commands::artist::eps(&config, &client, &target, json).await?
                }
                ArtistCommand::Tracks { target } => {
                    commands::artist::tracks(&config, &client, &target, json).await?
                }
            }
        }
        Command::Play(args) => {
            let client = api::authenticated_client(&config)?;
            commands::player::play(&config, &client, &args, quality).await?;
        }
        Command::Player { command } => match command {
            PlayerCommand::Play(args) => {
                let client = api::authenticated_client(&config)?;
                commands::player::play(&config, &client, &args, quality).await?;
            }
            PlayerCommand::Window => {
                tui::run(config, quality, quality_label, Screen::Player).await?;
            }
            PlayerCommand::Pause => commands::player::pause()?,
            PlayerCommand::Resume => commands::player::resume()?,
            PlayerCommand::Toggle => commands::player::toggle()?,
            PlayerCommand::Next => commands::player::next()?,
            PlayerCommand::Prev => commands::player::prev()?,
            PlayerCommand::Seek { offset } => commands::player::seek(&offset)?,
            PlayerCommand::Stop => commands::player::stop()?,
            PlayerCommand::Kill => commands::player::kill(json)?,
            PlayerCommand::Status => commands::player::status(json)?,
            PlayerCommand::Lyrics => commands::player::show_lyrics(&config, json).await?,
            PlayerCommand::Volume { level } => commands::player::volume(level)?,
            PlayerCommand::Shuffle { state } => {
                let flag = state.map(|s| matches!(s, ToggleState::On));
                commands::player::shuffle(flag)?;
            }
            PlayerCommand::Queue { command } => match command {
                Some(QueueCommand::Add(args)) => {
                    let client = api::authenticated_client(&config)?;
                    commands::player::queue_add(&config, &client, &args, quality).await?;
                }
                Some(QueueCommand::Shuffle { state }) => {
                    let flag = state.map(|s| matches!(s, ToggleState::On));
                    commands::player::shuffle(flag)?;
                }
                None => commands::player::queue_show(json)?,
            },
        },
        Command::App { command } => commands::app::run(&command)?,
        Command::Playlist { command } => {
            let client = api::authenticated_client(&config)?;
            match command {
                PlaylistCommand::List => commands::playlist::list(&client, json).await?,
                PlaylistCommand::Show { id } => commands::playlist::show(&client, &id, json).await?,
                PlaylistCommand::Create { name, description } => {
                    commands::playlist::create(&client, &name, &description, json).await?
                }
                PlaylistCommand::Edit {
                    id,
                    title,
                    description,
                } => {
                    commands::playlist::edit(
                        &config,
                        &client,
                        &id,
                        title.as_deref(),
                        description.as_deref(),
                    )
                    .await?
                }
                PlaylistCommand::Delete { id } => commands::playlist::delete(&config, &id).await?,
                PlaylistCommand::Add { id, tracks } => {
                    commands::playlist::add(&client, &id, tracks).await?
                }
                PlaylistCommand::Remove { id, track } => {
                    commands::playlist::remove(&client, &id, track).await?
                }
            }
        }
        Command::Mix { command } => {
            let client = api::authenticated_client(&config)?;
            match command {
                MixCommand::List => commands::mix::list(&config, &client, json).await?,
                MixCommand::Show { id } => commands::mix::show(&config, &client, &id, json).await?,
                MixCommand::Play { id, shuffle } => {
                    commands::mix::play(&config, &client, &id, quality, shuffle).await?
                }
            }
        }
        Command::Radio { command } => {
            let client = api::authenticated_client(&config)?;
            match command {
                RadioCommand::Track {
                    target,
                    limit,
                    shuffle,
                    list_only,
                } => {
                    commands::radio::track_radio(
                        &config, &client, &target, limit, quality, shuffle, list_only, json,
                    )
                    .await?
                }
                RadioCommand::Artist {
                    target,
                    limit,
                    shuffle,
                    list_only,
                } => {
                    commands::radio::artist_radio(
                        &config, &client, &target, limit, quality, shuffle, list_only, json,
                    )
                    .await?
                }
            }
        }
        Command::Favorites { command } => {
            let client = api::authenticated_client(&config)?;
            match command {
                FavoritesCommand::Tracks => commands::favorites::tracks(&client, json).await?,
                FavoritesCommand::Albums => commands::favorites::albums(&client, json).await?,
                FavoritesCommand::Artists => commands::favorites::artists(&client, json).await?,
                FavoritesCommand::Add(item) => commands::favorites::add(&client, &item).await?,
                FavoritesCommand::Remove(item) => {
                    commands::favorites::remove(&client, &item).await?
                }
            }
        }
        Command::Lastfm { command } => match command {
            LastfmCommand::Login {
                api_key,
                api_secret,
            } => commands::lastfm::login(&config, api_key, api_secret).await?,
            LastfmCommand::Logout => commands::lastfm::logout()?,
            LastfmCommand::Status => commands::lastfm::status(json)?,
            LastfmCommand::Enable => commands::lastfm::set_enabled(true)?,
            LastfmCommand::Disable => commands::lastfm::set_enabled(false)?,
            LastfmCommand::LoveSync { state } => {
                commands::lastfm::set_love_sync(matches!(state, ToggleState::On))?
            }
            LastfmCommand::Sync {
                scrobbles_only,
                push_loved,
                pull_loved,
                dry_run,
            } => {
                commands::lastfm::sync(&config, scrobbles_only, push_loved, pull_loved, dry_run)
                    .await?
            }
            LastfmCommand::Recent { limit } => commands::lastfm::recent(limit, json).await?,
        },
        Command::Path { command } => match command.unwrap_or(PathCommand::Add) {
            PathCommand::Add => commands::system::path_add()?,
            PathCommand::Remove => commands::system::path_remove()?,
            PathCommand::Status => commands::system::path_status(json)?,
        },
        Command::Remote {
            command,
            port,
            bind,
            host,
            no_auth,
            foreground,
        } => match command {
            None => {
                remote::run_cli_start(
                    config,
                    quality,
                    &bind,
                    port,
                    host.as_deref(),
                    no_auth,
                    foreground,
                )
                .await?;
            }
            Some(RemoteCommand::Start {
                port,
                bind,
                host,
                no_auth,
                foreground,
            }) => {
                remote::run_cli_start(
                    config,
                    quality,
                    &bind,
                    port,
                    host.as_deref(),
                    no_auth,
                    foreground,
                )
                .await?;
            }
            Some(RemoteCommand::Status) => remote::run_cli_status().await?,
            Some(RemoteCommand::Stop) => remote::run_cli_stop().await?,
            Some(RemoteCommand::Firewall { port }) => remote::run_cli_firewall(port)?,
        },
        Command::RemoteDaemon {
            port,
            bind,
            host,
            no_auth,
        } => {
            remote::run_daemon_forever(config, quality, &bind, port, host.as_deref(), no_auth)
                .await?;
        }
        Command::Kill => commands::player::kill(json)?,
        Command::Update { check, force } => commands::system::update(check, force, json).await?,
    }
    Ok(())
}
