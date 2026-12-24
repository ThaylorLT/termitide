use crate::keybindings::BindAction;
use crate::output::{artists_line, fmt_duration};
use crate::tui::app::{App, Modal, Screen, MAIN_MENU_ITEMS};
use crate::tui::{artist_view, keybinds_view, mix_view, player_view, playlist_view, remote_view, views};
use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, LineGauge, List, ListItem, ListState, Paragraph, Wrap},
    Frame,
};

const ACCENT: Color = Color::Cyan;
const HEART_PINK: Color = Color::Rgb(255, 85, 130);

pub fn render(f: &mut Frame, app: &App) {
    let area = f.area();
    let show_mini_player = app.screen != Screen::Player;

    let mut constraints = vec![
        Constraint::Length(3), // Top header bar
        Constraint::Min(10),   // Active view
    ];
    if show_mini_player {
        constraints.push(Constraint::Length(3)); // Persistent Mini Now-Playing Bar
    }
    constraints.push(Constraint::Length(1)); // Footer / Toast bar

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints(constraints)
        .split(area);

    render_header(f, app, chunks[0]);

    match app.screen {
        Screen::MainMenu => render_main_menu(f, app, chunks[1]),
        Screen::Player => player_view::render(f, app, chunks[1]),
        Screen::Playlists => playlist_view::render(f, app, chunks[1]),
        Screen::Mixes => mix_view::render(f, app, chunks[1]),
        Screen::Search => views::render_search(f, app, chunks[1]),
        Screen::ArtistProfile => artist_view::render(f, app, chunks[1]),
        Screen::LikedSongs => views::render_liked_songs(f, app, chunks[1]),
        Screen::Queue => views::render_queue(f, app, chunks[1]),
        Screen::Account => views::render_account(f, app, chunks[1]),
        Screen::Keybindings => keybinds_view::render(f, app, chunks[1]),
        Screen::Remote => remote_view::render(f, app, chunks[1]),
    }

    if show_mini_player {
        render_mini_player(f, app, chunks[2]);
        render_footer(f, app, chunks[3]);
    } else {
        render_footer(f, app, chunks[2]);
    }

    if let Some(modal) = &app.modal {
        render_modal(f, app, modal);
    }
}

fn render_header(f: &mut Frame, app: &App, area: Rect) {
    let screen_name = match app.screen {
        Screen::MainMenu => "Main Menu",
        Screen::Player => "Main Menu › Player Window",
        Screen::Playlists => "Main Menu › Playlists",
        Screen::Mixes => "Main Menu › Mixes & Radio",
        Screen::Search => "Main Menu › Search",
        Screen::ArtistProfile => "Main Menu › Artist Profile",
        Screen::LikedSongs => "Main Menu › Liked Songs",
        Screen::Queue => "Main Menu › Queue",
        Screen::Account => "Main Menu › Account & Login",
        Screen::Keybindings => "Main Menu › Keybindings",
        Screen::Remote => "Main Menu › Phone Remote (QR)",
    };

    let user_badge = match &app.auth {
        Some(a) => Span::styled(
            format!(" ● {} ", a.username.as_deref().unwrap_or("Signed in")),
            Style::default().fg(Color::Green),
        ),
        None => Span::styled(" ○ Not logged in ", Style::default().fg(Color::Yellow)),
    };

    let quality_span = if let Some(active) = app.player.stream_format_label() {
        let color = if app.player.is_hires() {
            Color::Yellow
        } else {
            ACCENT
        };
        Span::styled(active, Style::default().fg(color))
    } else {
        Span::styled(app.quality_label, Style::default().fg(ACCENT))
    };

    let header_line = Line::from(vec![
        Span::styled(
            concat!(" ◆ TERMITIDE v", env!("CARGO_PKG_VERSION"), " "),
            Style::default()
                .fg(Color::Black)
                .bg(ACCENT)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
        Span::styled(
            screen_name,
            Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw("   │  "),
        quality_span,
        Span::raw("  │ "),
        user_badge,
    ]);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::DarkGray));

    f.render_widget(Paragraph::new(header_line).block(block), area);
}

fn render_main_menu(f: &mut Frame, app: &App, area: Rect) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(6), Constraint::Min(10)])
        .split(area);

    let banner = Paragraph::new(vec![
        Line::from(Span::styled(
            "   ◆  ◆  ◆",
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            "      ◆       T E R M I T I D E",
            Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        Line::from(Span::styled(
            format!(
                "Use ↑/↓ (or 1-9) and Enter to open a screen · Press [{}] anytime for the Player Window",
                app.keybinds.label(BindAction::OpenPlayer)
            ),
            Style::default().fg(Color::Gray),
        )),
    ])
    .alignment(Alignment::Center)
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::DarkGray)),
    );
    f.render_widget(banner, chunks[0]);

    let items: Vec<ListItem> = MAIN_MENU_ITEMS
        .iter()
        .enumerate()
        .map(|(i, (title, desc, _))| {
            let icon = match i {
                0 => "▶",
                1 => "♫",
                2 => "✦",
                3 => "⌕",
                4 => "♥",
                5 => "≡",
                6 => "⚙",
                7 => "⌨",
                _ => "◎",
            };
            let title_style = if i == 4 {
                Style::default()
                    .fg(HEART_PINK)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD)
            };
            ListItem::new(vec![
                Line::from(vec![
                    Span::styled(
                        format!(" [{}] {icon} ", i + 1),
                        Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(*title, title_style),
                ]),
                Line::from(Span::styled(
                    format!("       {desc}"),
                    Style::default().fg(Color::DarkGray),
                )),
            ])
        })
        .collect();

    let mut state = ListState::default();
    state.select(Some(app.menu_index));

    let menu = List::new(items)
        .block(
            Block::default()
                .title(" Main Menu ")
                .title_style(Style::default().fg(ACCENT).add_modifier(Modifier::BOLD))
                .borders(Borders::ALL)
                .border_style(Style::default().fg(ACCENT)),
        )
        .highlight_style(
            Style::default()
                .bg(Color::Rgb(24, 52, 66))
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("▸");

    f.render_stateful_widget(menu, chunks[1], &mut state);
}

fn render_mini_player(f: &mut Frame, app: &App, area: Rect) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::DarkGray));
    let inner = block.inner(area);
    f.render_widget(block, area);

    let Some(track) = app.player.current_track() else {
        let idle = Paragraph::new(Line::from(vec![
            Span::styled(" ⏹ Idle  ", Style::default().fg(Color::DarkGray)),
            Span::styled(
                "Press [1] or [w] for Player · [3] Mixes & Radio · [4] Search",
                Style::default().fg(Color::DarkGray),
            ),
        ]));
        f.render_widget(idle, inner);
        return;
    };

    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(62), Constraint::Percentage(38)])
        .split(inner);

    let icon = if app.player.paused { "⏸" } else { "▶" };
    let heart = match app.is_track_liked(track.track_id) {
        Some(true) => Span::styled(" ♥ ", Style::default().fg(HEART_PINK)),
        Some(false) => Span::styled(" ♡ ", Style::default().fg(Color::DarkGray)),
        None => Span::raw("   "),
    };
    let shuffle_span = if app.player.shuffle {
        Span::styled(" ⇄ ", Style::default().fg(Color::Magenta))
    } else {
        Span::raw("")
    };

    let info = Line::from(vec![
        Span::styled(
            format!(" {icon} "),
            Style::default().fg(if app.player.paused {
                Color::Yellow
            } else {
                Color::Green
            }),
        ),
        shuffle_span,
        heart,
        Span::styled(
            track.title.clone(),
            Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(" — ", Style::default().fg(Color::DarkGray)),
        Span::styled(track.artist.clone(), Style::default().fg(ACCENT)),
    ]);
    f.render_widget(Paragraph::new(info), cols[0]);

    let elapsed = fmt_duration(app.player.position_secs.max(0.0) as u32);
    let total = fmt_duration(app.player.effective_duration().max(0.0) as u32);
    let gauge = LineGauge::default()
        .filled_style(Style::default().fg(ACCENT))
        .unfilled_style(Style::default().fg(Color::DarkGray))
        .label(format!("{elapsed}/{total} [w]"))
        .ratio(app.player.progress_ratio());
    f.render_widget(gauge, cols[1]);
}

fn render_footer(f: &mut Frame, app: &App, area: Rect) {
    if let Some((msg, is_err, _)) = &app.status_msg {
        let style = if *is_err {
            Style::default()
                .fg(Color::White)
                .bg(Color::Red)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .fg(Color::Black)
                .bg(ACCENT)
                .add_modifier(Modifier::BOLD)
        };
        f.render_widget(Paragraph::new(format!(" {msg} ")).style(style), area);
        return;
    }

    let kb = &app.keybinds;
    let text = match app.screen {
        Screen::MainMenu => format!(
            " [↑/↓] Navigate  [Enter / 1-9] Open  [{}] Player Window  [{}] Play/Pause  [{}] Quit",
            kb.label(BindAction::OpenPlayer),
            kb.label(BindAction::PlayPause),
            kb.label(BindAction::BackOrQuit),
        ),
        Screen::Player => format!(
            " [Esc/{}] Menu  [{}] Play  [{}/{}] Skip  [{}] Shuffle  [{}] Radio  [{}/{}] Seek  [{}/{}] Vol  [{}] Like  [{}] +List  [{}] Quit",
            kb.label(BindAction::MainMenu),
            kb.label(BindAction::PlayPause),
            kb.label(BindAction::NextTrack),
            kb.label(BindAction::PrevTrack),
            kb.label(BindAction::ToggleShuffle),
            kb.label(BindAction::TrackRadio),
            kb.label(BindAction::SeekBack),
            kb.label(BindAction::SeekForward),
            kb.label(BindAction::VolumeUp),
            kb.label(BindAction::VolumeDown),
            kb.label(BindAction::ToggleLike),
            kb.label(BindAction::AddToPlaylist),
            kb.label(BindAction::ForceQuit),
        ),
        _ => format!(
            " [Esc/{}] Main Menu  [{}] Player Window  [{}] Play/Pause  [{}] Back  [{}] Quit",
            kb.label(BindAction::MainMenu),
            kb.label(BindAction::OpenPlayer),
            kb.label(BindAction::PlayPause),
            kb.label(BindAction::BackOrQuit),
            kb.label(BindAction::ForceQuit),
        ),
    };

    f.render_widget(
        Paragraph::new(text).style(Style::default().fg(Color::DarkGray)),
        area,
    );
}

fn render_modal(f: &mut Frame, app: &App, modal: &Modal) {
    match modal {
        Modal::CreatePlaylist {
            title,
            description,
            active_field,
        } => {
            render_playlist_form_modal(f, " Create New Playlist ", title, description, *active_field);
        }
        Modal::EditPlaylist {
            title,
            description,
            active_field,
            ..
        } => {
            render_playlist_form_modal(f, " Edit Playlist ", title, description, *active_field);
        }
        Modal::ConfirmDeletePlaylist { title, .. } => {
            let area = centered_rect(54, 9, f.area());
            f.render_widget(Clear, area);
            let block = Block::default()
                .title(" Confirm Delete Playlist ")
                .title_style(Style::default().fg(Color::Red).add_modifier(Modifier::BOLD))
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Red));
            let p = Paragraph::new(vec![
                Line::from(""),
                Line::from(vec![
                    Span::raw("Delete playlist "),
                    Span::styled(
                        format!("\"{title}\""),
                        Style::default()
                            .fg(Color::White)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::raw("?"),
                ]),
                Line::from(""),
                Line::from(vec![
                    Span::styled(
                        "[y / Enter] Delete",
                        Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
                    ),
                    Span::raw("    "),
                    Span::styled("[n / Esc] Cancel", Style::default().fg(Color::Gray)),
                ]),
            ])
            .alignment(Alignment::Center)
            .wrap(Wrap { trim: true })
            .block(block);
            f.render_widget(p, area);
        }
        Modal::AddTrackSearch {
            playlist_title,
            query,
            results,
            selected,
            searching,
            input_focused,
            ..
        } => {
            let area = centered_rect(72, 20, f.area());
            f.render_widget(Clear, area);
            let outer = Block::default()
                .title(format!(" + Add Track to \"{playlist_title}\" "))
                .title_style(Style::default().fg(ACCENT).add_modifier(Modifier::BOLD))
                .borders(Borders::ALL)
                .border_style(Style::default().fg(ACCENT));
            let inner = outer.inner(area);
            f.render_widget(outer, area);

            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(3),
                    Constraint::Min(6),
                    Constraint::Length(1),
                ])
                .split(inner);

            let cursor = if *input_focused { "▌" } else { "" };
            let q_box = Paragraph::new(format!("{query}{cursor}")).block(
                Block::default()
                    .title(" Search track (Enter to search) ")
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(if *input_focused {
                        ACCENT
                    } else {
                        Color::DarkGray
                    })),
            );
            f.render_widget(q_box, chunks[0]);

            let res_block = Block::default()
                .title(if *searching {
                    " Searching… "
                } else {
                    " Select a track and press Enter to add "
                })
                .borders(Borders::ALL)
                .border_style(Style::default().fg(if !*input_focused {
                    ACCENT
                } else {
                    Color::DarkGray
                }));

            if results.is_empty() {
                let msg = if *searching {
                    "Searching TIDAL…"
                } else {
                    "Type a track title or artist and press Enter."
                };
                f.render_widget(
                    Paragraph::new(msg)
                        .style(Style::default().fg(Color::DarkGray))
                        .block(res_block),
                    chunks[1],
                );
            } else {
                let items: Vec<ListItem> = results
                    .iter()
                    .map(|t| {
                        ListItem::new(Line::from(vec![
                            Span::styled(
                                t.title.clone(),
                                Style::default()
                                    .fg(Color::White)
                                    .add_modifier(Modifier::BOLD),
                            ),
                            Span::styled(" — ", Style::default().fg(Color::DarkGray)),
                            Span::styled(artists_line(&t.artists), Style::default().fg(Color::Gray)),
                            Span::styled(
                                format!(" [{}]", fmt_duration(t.duration)),
                                Style::default().fg(Color::DarkGray),
                            ),
                        ]))
                    })
                    .collect();
                let mut state = ListState::default();
                if !*input_focused {
                    state.select(Some(*selected));
                }
                let list = List::new(items)
                    .block(res_block)
                    .highlight_style(Style::default().bg(Color::Rgb(24, 52, 66)))
                    .highlight_symbol("▸ ");
                f.render_stateful_widget(list, chunks[1], &mut state);
            }

            f.render_widget(
                Paragraph::new(" [Enter] Search / Add  [Tab] Switch  [Esc] Close")
                    .style(Style::default().fg(Color::DarkGray)),
                chunks[2],
            );
        }
        Modal::PickPlaylistForTrack {
            track_title,
            selected,
            ..
        } => {
            let area = centered_rect(60, 16, f.area());
            f.render_widget(Clear, area);
            let block = Block::default()
                .title(format!(" Add \"{track_title}\" to Playlist "))
                .title_style(Style::default().fg(ACCENT).add_modifier(Modifier::BOLD))
                .borders(Borders::ALL)
                .border_style(Style::default().fg(ACCENT));

            if app.playlists.is_empty() {
                f.render_widget(
                    Paragraph::new("No playlists found. Create one in the Playlists screen first.")
                        .style(Style::default().fg(Color::DarkGray))
                        .block(block),
                    area,
                );
            } else {
                let items: Vec<ListItem> = app
                    .playlists
                    .iter()
                    .map(|p| {
                        ListItem::new(Line::from(vec![
                            Span::styled(
                                p.title.clone(),
                                Style::default()
                                    .fg(Color::White)
                                    .add_modifier(Modifier::BOLD),
                            ),
                            Span::styled(
                                format!("  ({} tracks)", p.number_of_tracks),
                                Style::default().fg(Color::DarkGray),
                            ),
                        ]))
                    })
                    .collect();
                let mut state = ListState::default();
                state.select(Some(*selected));
                let list = List::new(items)
                    .block(block)
                    .highlight_style(Style::default().bg(Color::Rgb(24, 52, 66)))
                    .highlight_symbol("▸ ");
                f.render_stateful_widget(list, area, &mut state);
            }
        }
    }
}

fn render_playlist_form_modal(
    f: &mut Frame,
    modal_title: &str,
    title: &str,
    description: &str,
    active_field: usize,
) {
    let area = centered_rect(60, 12, f.area());
    f.render_widget(Clear, area);
    let outer = Block::default()
        .title(modal_title)
        .title_style(Style::default().fg(ACCENT).add_modifier(Modifier::BOLD))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(ACCENT));
    let inner = outer.inner(area);
    f.render_widget(outer, area);

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Length(3),
            Constraint::Min(2),
        ])
        .split(inner);

    let c0 = if active_field == 0 { "▌" } else { "" };
    let c1 = if active_field == 1 { "▌" } else { "" };

    let title_box = Paragraph::new(format!("{title}{c0}")).block(
        Block::default()
            .title(" Title ")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(if active_field == 0 {
                ACCENT
            } else {
                Color::DarkGray
            })),
    );
    f.render_widget(title_box, rows[0]);

    let desc_box = Paragraph::new(format!("{description}{c1}")).block(
        Block::default()
            .title(" Description (optional) ")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(if active_field == 1 {
                ACCENT
            } else {
                Color::DarkGray
            })),
    );
    f.render_widget(desc_box, rows[1]);

    let help = Paragraph::new(" [Tab] Switch field   [Enter] Save   [Esc] Cancel")
        .style(Style::default().fg(Color::DarkGray))
        .alignment(Alignment::Center);
    f.render_widget(help, rows[2]);
}

fn centered_rect(percent_x: u16, height: u16, r: Rect) -> Rect {
    let popup_h = height.min(r.height.saturating_sub(2)).max(3);
    let top_margin = r.height.saturating_sub(popup_h) / 2;
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(top_margin),
            Constraint::Length(popup_h),
            Constraint::Min(0),
        ])
        .split(r);

    let horizontal = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(vertical[1]);

    horizontal[1]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::StoredAuth;
    use crate::config::Config;
    use crate::lyrics::{parse_lrc, LyricsData};
    use crate::player::{ipc::PlayerSnapshot, queue::QueueItem};
    use crate::tui::app::{BgEvent, LyricsState};
    use ratatui::{backend::TestBackend, Terminal};
    use tidalrs::AudioQuality;
    use tokio::sync::mpsc;

    fn render_to_string(app: &App, width: u16, height: u16) -> String {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| render(f, app)).unwrap();
        let buf = terminal.backend().buffer();
        let mut out = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    #[tokio::test]
    async fn main_menu_shows_player_window_and_playlists() {
        let (tx, _rx) = mpsc::unbounded_channel::<BgEvent>();
        let app = App::new(
            Config::default(),
            AudioQuality::Lossless,
            "LOSSLESS",
            Screen::MainMenu,
            tx,
        );
        let screen = render_to_string(&app, 110, 32);
        assert!(screen.contains("Main Menu"));
        assert!(screen.contains("Player Window"));
        assert!(screen.contains("Playlists"));
        assert!(screen.contains("Liked Songs"));
        assert!(screen.contains("Account & Login"));
    }

    #[tokio::test]
    async fn player_window_shows_lyrics_progression_and_liked_status() {
        let (tx, _rx) = mpsc::unbounded_channel::<BgEvent>();
        let mut app = App::new(
            Config::default(),
            AudioQuality::Lossless,
            "LOSSLESS",
            Screen::Player,
            tx,
        );
        app.auth = Some(StoredAuth {
            access_token: "tok".into(),
            refresh_token: "ref".into(),
            user_id: 42,
            country_code: Some("US".into()),
            username: Some("demo_user".into()),
            email: None,
        });
        app.liked_loaded = true;
        app.liked_ids.insert(16025251);
        app.player = PlayerSnapshot {
            running: true,
            paused: false,
            buffering: false,
            position_secs: 75.0,
            duration_secs: 200.0,
            volume: 80,
            queue_index: Some(0),
            queue: vec![
                QueueItem {
                    track_id: 16025251,
                    title: "Windowlicker".into(),
                    artist: "Aphex Twin".into(),
                    album: "Windowlicker EP".into(),
                    duration: 200,
                },
                QueueItem {
                    track_id: 16025252,
                    title: "Xtal".into(),
                    artist: "Aphex Twin".into(),
                    album: "Selected Ambient Works 85-92".into(),
                    duration: 294,
                },
            ],
            last_error: None,
            shuffle: true,
            lastfm_enabled: true,
            lastfm_scrobbled: true,
            lastfm_pending: 0,
            bit_depth: Some(24),
            sample_rate: Some(192_000),
            codec: Some("FLAC".into()),
            bitrate_kbps: Some(5400),
        };
        app.lyrics = LyricsState::Loaded(LyricsData {
            track_id: 16025251,
            synced: parse_lrc(
                "[00:10.00] Intro line\n[01:10.00] Active lyric right now\n[01:40.00] Next line\n",
            ),
            plain: vec![],
            provider: "TIDAL".into(),
        });

        let liked_screen = render_to_string(&app, 110, 32);
        assert!(liked_screen.contains("Windowlicker"));
        assert!(liked_screen.contains("Aphex Twin"));
        assert!(liked_screen.contains("24-BIT / 192 kHz FLAC · 5.4 Mbps"));
        assert!(liked_screen.contains("Next Up"));
        assert!(liked_screen.contains("Xtal"));
        assert!(liked_screen.contains("IN LIKED SONGS"));
        assert!(liked_screen.contains("SHUFFLE"));
        assert!(liked_screen.contains("SCROBBLED"));
        assert!(liked_screen.contains("Play Progression"));
        assert!(liked_screen.contains("1:15"));
        assert!(liked_screen.contains("3:20"));
        assert!(liked_screen.contains("38%"));
        assert!(liked_screen.contains("▸ Active lyric right now"));
        assert!(liked_screen.contains("SYNCED"));

        // Now remove from liked songs and verify indicator flips
        app.liked_ids.remove(&16025251);
        let unliked_screen = render_to_string(&app, 110, 32);
        assert!(unliked_screen.contains("Not in Liked Songs"));
    }

    #[tokio::test]
    async fn mixes_screen_renders_mixes_and_controls() {
        let (tx, _rx) = mpsc::unbounded_channel::<BgEvent>();
        let mut app = App::new(
            Config::default(),
            AudioQuality::Lossless,
            "LOSSLESS",
            Screen::Mixes,
            tx,
        );
        app.auth = Some(StoredAuth {
            access_token: "tok".into(),
            refresh_token: "ref".into(),
            user_id: 42,
            country_code: Some("US".into()),
            username: Some("demo_user".into()),
            email: None,
        });
        app.mixes = vec![crate::api::TidalMix {
            id: "001abc".into(),
            title: "My Mix 1".into(),
            subtitle: "Aphex Twin, Boards of Canada".into(),
            mix_type: "MY_MIX".into(),
        }];

        let screen = render_to_string(&app, 110, 32);
        assert!(screen.contains("Your TIDAL Mixes"));
        assert!(screen.contains("My Mix 1"));
        assert!(screen.contains("Play Shuffled"));
    }

    #[tokio::test]
    async fn account_screen_shows_lastfm_sync_status() {
        let (tx, _rx) = mpsc::unbounded_channel::<BgEvent>();
        let mut app = App::new(
            Config::default(),
            AudioQuality::Lossless,
            "LOSSLESS",
            Screen::Account,
            tx,
        );
        app.lastfm = Some(crate::lastfm::LastFmSession {
            username: "scrobbler_dev".into(),
            session_key: "sk".into(),
            api_key: "key".into(),
            api_secret: "sec".into(),
            enabled: true,
            sync_loved: true,
        });
        app.lastfm_pending = 2;

        let screen = render_to_string(&app, 110, 34);
        assert!(screen.contains("Last.fm Scrobbling & Sync"));
        assert!(screen.contains("LAST.FM CONNECTED"));
        assert!(screen.contains("scrobbler_dev"));
        assert!(screen.contains("Toggle Scrobbling"));
    }

    #[tokio::test]
    async fn playlist_screen_and_modals_render_cleanly() {
        let (tx, _rx) = mpsc::unbounded_channel::<BgEvent>();
        let mut app = App::new(
            Config::default(),
            AudioQuality::Lossless,
            "LOSSLESS",
            Screen::Playlists,
            tx,
        );
        app.auth = Some(StoredAuth {
            access_token: "tok".into(),
            refresh_token: "ref".into(),
            user_id: 42,
            country_code: Some("US".into()),
            username: Some("demo_user".into()),
            email: None,
        });

        let screen = render_to_string(&app, 110, 32);
        assert!(screen.contains("Your Playlists"));
        assert!(screen.contains("Playlist Management Controls"));

        app.modal = Some(Modal::CreatePlaylist {
            title: "Late Night".into(),
            description: "Ambient cuts".into(),
            active_field: 0,
        });
        let modal_screen = render_to_string(&app, 110, 32);
        assert!(modal_screen.contains("Create New Playlist"));
        assert!(modal_screen.contains("Late Night"));
    }

    #[tokio::test]
    async fn search_screen_renders_user_and_tidal_playlist_filters() {
        let (tx, _rx) = mpsc::unbounded_channel::<BgEvent>();
        let mut app = App::new(
            Config::default(),
            AudioQuality::Lossless,
            "LOSSLESS",
            Screen::Search,
            tx,
        );
        app.search_tab = crate::tui::app::SearchTab::PlaylistsUser;
        app.search_input_focused = false;
        let mut user_pl = tidalrs::Playlist::default();
        user_pl.uuid = "u1".into();
        user_pl.title = "Late Night Coding".into();
        user_pl.playlist_type = Some("USER".into());
        user_pl.number_of_tracks = 18;
        user_pl.duration = 3600;
        app.search_playlists = vec![user_pl];

        let screen = render_to_string(&app, 130, 32);
        assert!(screen.contains("User Playlists"));
        assert!(screen.contains("TIDAL Playlists"));
        assert!(screen.contains("[USER]"));
        assert!(screen.contains("Late Night Coding"));
    }

    #[tokio::test]
    async fn artist_profile_screen_renders_albums_and_eps() {
        let (tx, _rx) = mpsc::unbounded_channel::<BgEvent>();
        let mut app = App::new(
            Config::default(),
            AudioQuality::Lossless,
            "LOSSLESS",
            Screen::ArtistProfile,
            tx,
        );
        let mut artist = tidalrs::Artist::default();
        artist.id = 10;
        artist.name = "Aphex Twin".into();
        artist.popularity = Some(82);

        let album: tidalrs::Album = serde_json::from_value(serde_json::json!({
            "id": 100,
            "artists": [{"id": 10, "name": "Aphex Twin"}],
            "audioQuality": "LOSSLESS",
            "duration": 4440,
            "explicit": false,
            "title": "Selected Ambient Works 85-92",
            "popularity": 75,
            "releaseDate": "1992-11-09",
            "numberOfTracks": 13,
            "numberOfVideos": 0,
            "numberOfVolumes": 1,
            "url": "https://tidal.com/album/100",
            "type": "ALBUM",
            "adSupportedStreamReady": true,
            "allowStreaming": true,
            "djReady": true,
            "payToStream": false,
            "premiumStreamingOnly": false,
            "stemReady": false,
            "streamReady": true,
            "audioModes": ["STEREO"]
        }))
        .unwrap();

        let ep: tidalrs::Album = serde_json::from_value(serde_json::json!({
            "id": 200,
            "artists": [{"id": 10, "name": "Aphex Twin"}],
            "audioQuality": "LOSSLESS",
            "duration": 980,
            "explicit": false,
            "title": "Windowlicker",
            "popularity": 70,
            "releaseDate": "1999-03-22",
            "numberOfTracks": 3,
            "numberOfVideos": 0,
            "numberOfVolumes": 1,
            "url": "https://tidal.com/album/200",
            "type": "EP",
            "adSupportedStreamReady": true,
            "allowStreaming": true,
            "djReady": true,
            "payToStream": false,
            "premiumStreamingOnly": false,
            "stemReady": false,
            "streamReady": true,
            "audioModes": ["STEREO"]
        }))
        .unwrap();

        app.artist_profile = Some(crate::api::ArtistProfile {
            artist,
            bio: Some("Influential electronic musician.".into()),
            albums: vec![album],
            eps_and_singles: vec![ep],
            top_tracks: vec![],
        });

        let albums_screen = render_to_string(&app, 120, 32);
        assert!(albums_screen.contains("Aphex Twin"));
        assert!(albums_screen.contains("[1] Albums (1)"));
        assert!(albums_screen.contains("[2] EPs & Singles (1)"));
        assert!(albums_screen.contains("Selected Ambient Works 85-92"));

        // Switch to EPs tab and verify EP renders
        app.artist_tab = crate::tui::app::ArtistTab::Eps;
        let eps_screen = render_to_string(&app, 120, 32);
        assert!(eps_screen.contains("Windowlicker"));
        assert!(eps_screen.contains("[EP]"));
    }

    #[tokio::test]
    async fn keybindings_screen_renders_actions_and_capture_popup() {
        let (tx, _rx) = mpsc::unbounded_channel::<BgEvent>();
        let mut app = App::new(
            Config::default(),
            AudioQuality::Lossless,
            "LOSSLESS",
            Screen::Keybindings,
            tx,
        );
        let screen = render_to_string(&app, 120, 32);
        assert!(screen.contains("Keybindings"));
        assert!(screen.contains("Play / Pause"));
        assert!(screen.contains("keybindings.json"));

        app.keybind_capturing = true;
        let capture_screen = render_to_string(&app, 120, 32);
        assert!(capture_screen.contains("Rebind Key"));
        assert!(capture_screen.contains("Press any key for"));
    }

    #[tokio::test]
    async fn remote_screen_renders_qr_and_controls() {
        let (tx, _rx) = mpsc::unbounded_channel::<BgEvent>();
        let mut app = App::new(
            Config::default(),
            AudioQuality::Lossless,
            "LOSSLESS",
            Screen::Remote,
            tx,
        );

        let stopped_screen = render_to_string(&app, 120, 34);
        assert!(stopped_screen.contains("Phone Remote (QR)"));
        assert!(stopped_screen.contains("currently stopped"));

        let mut handle = crate::remote::start_background(
            Config::default(),
            AudioQuality::Lossless,
            "127.0.0.1",
            0,
            false,
        )
        .await
        .expect("start remote on ephemeral port");
        let url = handle.info.url.clone();
        app.remote_info = Some(handle.info.clone());

        let running_screen = render_to_string(&app, 120, 34);
        assert!(running_screen.contains("SERVER RUNNING"));
        assert!(running_screen.contains(&url));
        assert!(running_screen.contains('█') || running_screen.contains('▀') || running_screen.contains('▄'));

        handle.stop();
    }
}

