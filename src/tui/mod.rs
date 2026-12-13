pub mod app;
mod artist_view;
mod keybinds_view;
mod mix_view;
mod player_view;
mod playlist_view;
mod remote_view;
mod ui;
mod views;

use crate::config::Config;
use anyhow::Result;
use app::{App, BgEvent, Screen};
use crossterm::{
    event::{self, Event, KeyEventKind},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{backend::CrosstermBackend, Terminal};
use std::io;
use std::time::{Duration, Instant};
use tidalrs::AudioQuality;
use tokio::sync::mpsc;

pub async fn run(
    config: Config,
    quality: AudioQuality,
    quality_label: &'static str,
    initial_screen: Screen,
) -> Result<()> {
    // Ensure terminal state is restored even if a panic occurs.
    let original_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic_info| {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen);
        original_hook(panic_info);
    }));

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;
    terminal.clear()?;

    let (tx, mut rx) = mpsc::unbounded_channel::<BgEvent>();
    let mut app = App::new(config, quality, quality_label, initial_screen, tx);

    let res = run_loop(&mut terminal, &mut app, &mut rx).await;

    let _ = disable_raw_mode();
    let _ = execute!(terminal.backend_mut(), LeaveAlternateScreen);
    let _ = terminal.show_cursor();

    res
}

async fn run_loop(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    app: &mut App,
    rx: &mut mpsc::UnboundedReceiver<BgEvent>,
) -> Result<()> {
    let tick_rate = Duration::from_millis(200);
    let mut last_tick = Instant::now();

    loop {
        terminal.draw(|f| ui::render(f, app))?;

        // Drain all completed background messages before waiting for input.
        while let Ok(bg) = rx.try_recv() {
            app.handle_bg_event(bg);
        }

        if app.should_quit {
            break;
        }

        let timeout = tick_rate
            .checked_sub(last_tick.elapsed())
            .unwrap_or_else(|| Duration::from_millis(0));

        // Poll terminal input briefly without blocking tokio tasks.
        let poll_timeout = timeout.min(Duration::from_millis(40));
        if event::poll(poll_timeout)? {
            if let Event::Key(key) = event::read()? {
                if matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) {
                    app.handle_key(key);
                }
            }
        } else {
            // Yield so spawned tokio tasks progress smoothly.
            tokio::task::yield_now().await;
        }

        if last_tick.elapsed() >= tick_rate {
            app.on_tick();
            last_tick = Instant::now();
        }
    }

    Ok(())
}
