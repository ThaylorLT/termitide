mod api;
mod auth;
mod cli;
mod commands;
mod config;
mod desktop;
mod error;
mod lyrics;
mod output;
mod player;
mod tui;

use clap::Parser;
use cli::{
    AuthCommand, Cli, Command, FavoritesCommand, PlayerCommand, PlaylistCommand, QueueCommand,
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
        Command::Tui { player, playlists } => {
            let start = if player {
                Screen::Player
            } else if playlists {
                Screen::Playlists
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
        Command::Search { query, kind, limit } => {
            let client = api::authenticated_client(&config)?;
            commands::search::run(&client, &query, kind, limit, json).await?;
        }
        Command::Play(args) => {
            let client = api::authenticated_client(&config)?;
            commands::player::play(&client, &args, quality).await?;
        }
        Command::Player { command } => match command {
            PlayerCommand::Play(args) => {
                let client = api::authenticated_client(&config)?;
                commands::player::play(&client, &args, quality).await?;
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
            PlayerCommand::Status => commands::player::status(json)?,
            PlayerCommand::Lyrics => commands::player::show_lyrics(&config, json).await?,
            PlayerCommand::Volume { level } => commands::player::volume(level)?,
            PlayerCommand::Queue { command } => match command {
                Some(QueueCommand::Add(args)) => {
                    let client = api::authenticated_client(&config)?;
                    commands::player::queue_add(&client, &args, quality).await?;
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
    }
    Ok(())
}
