use crate::api;
use crate::output::{artists_line, fmt_duration};
use crate::tui::app::{App, DeviceLoginState, LastFmLoginState, SearchTab};
use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap},
    Frame,
};
use std::time::Instant;

const ACCENT: Color = Color::Cyan;
const HEART_PINK: Color = Color::Rgb(255, 85, 130);

pub fn render_search(f: &mut Frame, app: &App, area: Rect) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3), // Search input
            Constraint::Length(3), // Filter tabs (Tracks / Artists / Albums / Playlists: All / User / TIDAL)
            Constraint::Min(6),    // Results
        ])
        .split(area);

    let input_border = if app.search_input_focused {
        ACCENT
    } else {
        Color::DarkGray
    };
    let cursor = if app.search_input_focused { "▌" } else { "" };
    let input_block = Block::default()
        .title(if app.search_input_focused {
            " 🔍 Search TIDAL (Enter to search · Tab/↓ for results · Ctrl+←/→ filter · Esc back) "
        } else {
            " 🔍 Search TIDAL (Press / or Tab to edit query · ←/→ or 1-6 to switch filter) "
        })
        .borders(Borders::ALL)
        .border_style(Style::default().fg(input_border));

    let input = Paragraph::new(format!("{}{cursor}", app.search_query))
        .style(Style::default().fg(Color::White))
        .block(input_block);
    f.render_widget(input, chunks[0]);

    // Filter tabs row
    let mut tab_spans = vec![Span::raw(" ")];
    for (idx, tab) in SearchTab::ALL.iter().enumerate() {
        if idx > 0 {
            tab_spans.push(Span::styled(" │ ", Style::default().fg(Color::DarkGray)));
        }
        let label = format!(" [{}] {} ", idx + 1, tab.label());
        let style = if app.search_tab == *tab {
            Style::default()
                .fg(Color::Black)
                .bg(ACCENT)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::Gray)
        };
        tab_spans.push(Span::styled(label, style));
    }
    let filter_bar = Paragraph::new(Line::from(tab_spans)).block(
        Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::DarkGray)),
    );
    f.render_widget(filter_bar, chunks[1]);

    let result_count = app.current_search_len();
    let res_title = if app.search_loading {
        format!(" {} (Searching…) ", app.search_tab.label())
    } else {
        let hints = match app.search_tab {
            SearchTab::Tracks => "[Enter] Play  [A] Queue  [a] +List  [l] Like  [g] Artist  [r] Radio",
            SearchTab::Artists => "[Enter] Open Artist Profile  [r] Artist Radio",
            SearchTab::Albums => "[Enter] Play Album  [A] Queue  [g] Artist Profile",
            SearchTab::PlaylistsAll | SearchTab::PlaylistsUser | SearchTab::PlaylistsTidal => {
                "[Enter] Play Playlist  [A] Queue Playlist"
            }
        };
        format!(" {} ({result_count}) · {hints} ", app.search_tab.label())
    };
    let res_block = Block::default()
        .title(res_title)
        .borders(Borders::ALL)
        .border_style(Style::default().fg(if !app.search_input_focused {
            ACCENT
        } else {
            Color::DarkGray
        }));

    if result_count == 0 {
        let msg = if app.search_loading {
            format!("Searching TIDAL for {}…", app.search_tab.label())
        } else if !app.is_logged_in() {
            "Sign in via Account & Login [7] to search TIDAL.".to_string()
        } else {
            format!(
                "Type a query above and press Enter to search {}.",
                app.search_tab.label()
            )
        };
        let p = Paragraph::new(msg)
            .style(Style::default().fg(Color::DarkGray))
            .block(res_block);
        f.render_widget(p, chunks[2]);
        return;
    }

    let items: Vec<ListItem> = match app.search_tab {
        SearchTab::Tracks => app
            .search_results
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let heart = if app.liked_ids.contains(&t.id) {
                    Span::styled("♥ ", Style::default().fg(HEART_PINK))
                } else {
                    Span::raw("  ")
                };
                ListItem::new(Line::from(vec![
                    Span::styled(format!("{:>2}. ", i + 1), Style::default().fg(Color::DarkGray)),
                    heart,
                    Span::styled(
                        t.title.clone(),
                        Style::default()
                            .fg(Color::White)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(" — ", Style::default().fg(Color::DarkGray)),
                    Span::styled(artists_line(&t.artists), Style::default().fg(Color::Gray)),
                    Span::styled(
                        format!(" · {} [{}]", t.album.title, fmt_duration(t.duration)),
                        Style::default().fg(Color::DarkGray),
                    ),
                ]))
            })
            .collect(),
        SearchTab::Artists => app
            .search_artists
            .iter()
            .enumerate()
            .map(|(i, a)| {
                let mut spans = vec![
                    Span::styled(format!("{:>2}. ", i + 1), Style::default().fg(Color::DarkGray)),
                    Span::styled(
                        a.name.clone(),
                        Style::default()
                            .fg(Color::White)
                            .add_modifier(Modifier::BOLD),
                    ),
                ];
                if !a.artist_roles.is_empty() {
                    let roles: Vec<&str> = a
                        .artist_roles
                        .iter()
                        .take(2)
                        .map(|r| r.category.as_str())
                        .collect();
                    spans.push(Span::styled(
                        format!("  ·  {}", roles.join(", ")),
                        Style::default().fg(ACCENT),
                    ));
                }
                if let Some(pop) = a.popularity {
                    spans.push(Span::styled(
                        format!("  [Popularity {pop}]"),
                        Style::default().fg(Color::DarkGray),
                    ));
                }
                ListItem::new(Line::from(spans))
            })
            .collect(),
        SearchTab::Albums => app
            .search_albums
            .iter()
            .enumerate()
            .map(|(i, a)| {
                let year = a
                    .release_date
                    .as_deref()
                    .and_then(|d| d.get(..4))
                    .unwrap_or("----");
                let badge = api::album_type_label(a.album_type);
                ListItem::new(Line::from(vec![
                    Span::styled(format!("{:>2}. ", i + 1), Style::default().fg(Color::DarkGray)),
                    Span::styled(
                        format!("[{badge}] "),
                        Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        a.title.clone(),
                        Style::default()
                            .fg(Color::White)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(" — ", Style::default().fg(Color::DarkGray)),
                    Span::styled(artists_line(&a.artists), Style::default().fg(Color::Gray)),
                    Span::styled(
                        format!(" · {year} ({} tracks)", a.number_of_tracks),
                        Style::default().fg(Color::DarkGray),
                    ),
                ]))
            })
            .collect(),
        SearchTab::PlaylistsAll | SearchTab::PlaylistsUser | SearchTab::PlaylistsTidal => app
            .search_playlists
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let is_user = api::is_user_playlist(p);
                let (badge_text, badge_color) = if is_user {
                    ("[USER] ", Color::Green)
                } else {
                    ("[TIDAL] ", ACCENT)
                };
                ListItem::new(Line::from(vec![
                    Span::styled(format!("{:>2}. ", i + 1), Style::default().fg(Color::DarkGray)),
                    Span::styled(
                        badge_text,
                        Style::default()
                            .fg(badge_color)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        p.title.clone(),
                        Style::default()
                            .fg(Color::White)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!(
                            "  ({} tracks · {})",
                            p.number_of_tracks,
                            fmt_duration(p.duration)
                        ),
                        Style::default().fg(Color::DarkGray),
                    ),
                ]))
            })
            .collect(),
    };

    let mut state = ListState::default();
    if !app.search_input_focused {
        state.select(Some(app.search_selected));
    }

    let list = List::new(items)
        .block(res_block)
        .highlight_style(
            Style::default()
                .bg(Color::Rgb(24, 52, 66))
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("▸ ");
    f.render_stateful_widget(list, chunks[2], &mut state);
}

pub fn render_liked_songs(f: &mut Frame, app: &App, area: Rect) {
    let title = if app.liked_tracks_loading {
        " ♥ Liked Songs (Loading all…) ".to_string()
    } else {
        format!(
            " ♥ Liked Songs ({}) · [Enter] Play  [P] Play All  [PgUp/PgDn] Page  [a] +Playlist  [l/d] Unlike  [r] Refresh ",
            app.liked_tracks.len()
        )
    };
    let block = Block::default()
        .title(title)
        .title_style(Style::default().fg(HEART_PINK).add_modifier(Modifier::BOLD))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(HEART_PINK));

    if !app.is_logged_in() {
        let p = Paragraph::new("Sign in via Account & Login [7] to view your Liked Songs.")
            .style(Style::default().fg(Color::DarkGray))
            .block(block);
        f.render_widget(p, area);
        return;
    }

    if app.liked_tracks.is_empty() {
        let msg = if app.liked_tracks_loading {
            "Fetching all of your Liked Songs…"
        } else {
            "No favorite tracks found."
        };
        let p = Paragraph::new(msg)
            .style(Style::default().fg(Color::DarkGray))
            .block(block);
        f.render_widget(p, area);
        return;
    }

    let current_id = app.player.current_track().map(|t| t.track_id);
    let idx_width = app.liked_tracks.len().to_string().len().max(3);
    let items: Vec<ListItem> = app
        .liked_tracks
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let playing = current_id == Some(t.id);
            let marker = if playing {
                Span::styled("▶ ", Style::default().fg(Color::Green))
            } else {
                Span::styled(
                    format!("{:>width$}. ", i + 1, width = idx_width),
                    Style::default().fg(Color::DarkGray),
                )
            };
            ListItem::new(Line::from(vec![
                marker,
                Span::styled("♥ ", Style::default().fg(HEART_PINK)),
                Span::styled(
                    t.title.clone(),
                    Style::default()
                        .fg(if playing { Color::Green } else { Color::White })
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(" — ", Style::default().fg(Color::DarkGray)),
                Span::styled(artists_line(&t.artists), Style::default().fg(Color::Gray)),
                Span::styled(
                    format!("  [{}]", fmt_duration(t.duration)),
                    Style::default().fg(Color::DarkGray),
                ),
            ]))
        })
        .collect();

    let mut state = ListState::default();
    state.select(Some(app.liked_selected));

    let list = List::new(items)
        .block(block)
        .highlight_style(
            Style::default()
                .bg(Color::Rgb(50, 24, 38))
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("▸ ");
    f.render_stateful_widget(list, area, &mut state);
}

pub fn render_queue(f: &mut Frame, app: &App, area: Rect) {
    let shuffle_badge = if app.player.shuffle {
        "⇄ SHUFFLE ON"
    } else {
        "Shuffle OFF"
    };
    let title = format!(
        " ≡ Playback Queue ({} tracks · {shuffle_badge}) · [Enter] Jump  [z] Shuffle  [r] Radio  [n/p] Skip  [s] Stop ",
        app.player.queue.len()
    );
    let block = Block::default()
        .title(title)
        .title_style(Style::default().fg(ACCENT).add_modifier(Modifier::BOLD))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(ACCENT));

    if app.player.queue.is_empty() {
        let p = Paragraph::new("Queue is empty. Play a track, album, or playlist to populate it.")
            .style(Style::default().fg(Color::DarkGray))
            .block(block);
        f.render_widget(p, area);
        return;
    }

    let items: Vec<ListItem> = app
        .player
        .queue
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let is_current = app.player.queue_index == Some(i);
            let marker = if is_current {
                Span::styled("▶ ", Style::default().fg(Color::Green))
            } else {
                Span::styled(format!("{:>3}. ", i + 1), Style::default().fg(Color::DarkGray))
            };
            let heart = if app.liked_ids.contains(&item.track_id) {
                Span::styled("♥ ", Style::default().fg(HEART_PINK))
            } else {
                Span::raw("  ")
            };
            ListItem::new(Line::from(vec![
                marker,
                heart,
                Span::styled(
                    item.title.clone(),
                    Style::default()
                        .fg(if is_current { Color::Green } else { Color::White })
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(" — ", Style::default().fg(Color::DarkGray)),
                Span::styled(item.artist.clone(), Style::default().fg(Color::Gray)),
                Span::styled(
                    format!("  [{}]", fmt_duration(item.duration)),
                    Style::default().fg(Color::DarkGray),
                ),
            ]))
        })
        .collect();

    let mut state = ListState::default();
    state.select(Some(app.queue_selected));

    let list = List::new(items)
        .block(block)
        .highlight_style(
            Style::default()
                .bg(Color::Rgb(24, 52, 66))
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("▸ ");
    f.render_stateful_widget(list, area, &mut state);
}

pub fn render_account(f: &mut Frame, app: &App, area: Rect) {
    let block = Block::default()
        .title(" ⚙ TIDAL Account & OAuth2 Device Flow Login ")
        .title_style(Style::default().fg(ACCENT).add_modifier(Modifier::BOLD))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(ACCENT));

    let inner = block.inner(area);
    f.render_widget(block, area);

    let mut lines: Vec<Line> = vec![Line::from("")];

    if let Some(auth) = &app.auth {
        lines.push(Line::from(vec![
            Span::styled(
                " ● LOGGED IN ",
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Green)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("  "),
            Span::styled(
                auth.username.as_deref().unwrap_or("<unknown>"),
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            ),
        ]));
        lines.push(Line::from(""));
        lines.push(Line::from(vec![
            Span::styled("User ID: ", Style::default().fg(Color::DarkGray)),
            Span::styled(auth.user_id.to_string(), Style::default().fg(Color::White)),
        ]));
        if let Some(email) = &auth.email {
            lines.push(Line::from(vec![
                Span::styled("Email:   ", Style::default().fg(Color::DarkGray)),
                Span::styled(email.clone(), Style::default().fg(Color::White)),
            ]));
        }
        lines.push(Line::from(vec![
            Span::styled("Country: ", Style::default().fg(Color::DarkGray)),
            Span::styled(
                auth.country_code.as_deref().unwrap_or("?"),
                Style::default().fg(Color::White),
            ),
        ]));
        lines.push(Line::from(""));
        lines.push(Line::from(vec![
            Span::styled("[Enter / L]", Style::default().fg(ACCENT)),
            Span::raw(" Re-authenticate via Device Flow    "),
            Span::styled("[o]", Style::default().fg(Color::Red)),
            Span::raw(" Log out (delete tokens.json)"),
        ]));
    } else {
        lines.push(Line::from(Span::styled(
            "Not logged in to TIDAL.",
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        )));
        lines.push(Line::from(""));
        lines.push(Line::from(
            "Uses the same TIDAL OAuth2 Device Flow as `termitide auth login`:",
        ));
        lines.push(Line::from(
            "opens your browser with a one-time code, stores tokens with 0600 permissions,",
        ));
        lines.push(Line::from("and refreshes tokens automatically."));
        lines.push(Line::from(""));
        lines.push(Line::from(vec![
            Span::styled(
                " Press [Enter] or [L] to start Device Flow Login ",
                Style::default()
                    .fg(Color::Black)
                    .bg(ACCENT)
                    .add_modifier(Modifier::BOLD),
            ),
        ]));
    }

    lines.push(Line::from(""));

    match &app.device_login {
        DeviceLoginState::Idle => {}
        DeviceLoginState::Starting => {
            lines.push(Line::from(Span::styled(
                "Requesting device authorization code from TIDAL…",
                Style::default().fg(ACCENT),
            )));
        }
        DeviceLoginState::WaitingForBrowser {
            url,
            user_code,
            expires_at,
        } => {
            let secs_left = expires_at
                .saturating_duration_since(Instant::now())
                .as_secs();
            lines.push(Line::from(Span::styled(
                "─── Authorize in your browser ───",
                Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
            )));
            lines.push(Line::from(vec![
                Span::styled("Visit URL:   ", Style::default().fg(Color::Gray)),
                Span::styled(
                    url.clone(),
                    Style::default()
                        .fg(ACCENT)
                        .add_modifier(Modifier::UNDERLINED),
                ),
            ]));
            lines.push(Line::from(vec![
                Span::styled("Device Code: ", Style::default().fg(Color::Gray)),
                Span::styled(
                    format!("  {user_code}  "),
                    Style::default()
                        .fg(Color::Black)
                        .bg(Color::Yellow)
                        .add_modifier(Modifier::BOLD),
                ),
            ]));
            lines.push(Line::from(Span::styled(
                format!("Waiting for authorization… ({secs_left}s remaining)"),
                Style::default().fg(Color::Gray),
            )));
        }
        DeviceLoginState::Failed(err) => {
            lines.push(Line::from(Span::styled(
                format!("Last login attempt failed: {err}"),
                Style::default().fg(Color::Red),
            )));
        }
    }

    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "─── Last.fm Scrobbling & Sync ───",
        Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
    )));
    lines.push(Line::from(""));

    if let Some(lfm) = &app.lastfm {
        let scrobble_span = if lfm.enabled {
            Span::styled("ON", Style::default().fg(Color::Green).add_modifier(Modifier::BOLD))
        } else {
            Span::styled("OFF", Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD))
        };
        let love_span = if lfm.sync_loved {
            Span::styled("ON", Style::default().fg(Color::Green).add_modifier(Modifier::BOLD))
        } else {
            Span::styled("OFF", Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD))
        };

        lines.push(Line::from(vec![
            Span::styled(
                " ● LAST.FM CONNECTED ",
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Green)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("  "),
            Span::styled(
                lfm.username.clone(),
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            ),
        ]));
        lines.push(Line::from(vec![
            Span::styled("Scrobbling: ", Style::default().fg(Color::DarkGray)),
            scrobble_span,
            Span::raw("   │   "),
            Span::styled("Loved Sync: ", Style::default().fg(Color::DarkGray)),
            love_span,
            Span::raw("   │   "),
            Span::styled("Pending Queue: ", Style::default().fg(Color::DarkGray)),
            Span::styled(
                app.lastfm_pending.to_string(),
                Style::default().fg(Color::White),
            ),
        ]));
        lines.push(Line::from(""));
        lines.push(Line::from(vec![
            Span::styled("[s]", Style::default().fg(ACCENT)),
            Span::raw(" Toggle Scrobbling   "),
            Span::styled("[v]", Style::default().fg(ACCENT)),
            Span::raw(" Toggle Loved Sync   "),
            Span::styled("[y]", Style::default().fg(ACCENT)),
            Span::raw(" Sync Now   "),
            Span::styled("[u]", Style::default().fg(Color::Red)),
            Span::raw(" Disconnect"),
        ]));
    } else {
        lines.push(Line::from(Span::styled(
            "Last.fm not connected.",
            Style::default().fg(Color::Gray),
        )));
        lines.push(Line::from(vec![Span::styled(
            " Press [c] to Connect Last.fm in your browser (no API key needed) ",
            Style::default()
                .fg(Color::Black)
                .bg(ACCENT)
                .add_modifier(Modifier::BOLD),
        )]));
    }

    match &app.lastfm_login {
        LastFmLoginState::Idle => {}
        LastFmLoginState::Starting => {
            lines.push(Line::from(Span::styled(
                "Requesting Last.fm authorization token…",
                Style::default().fg(ACCENT),
            )));
        }
        LastFmLoginState::WaitingForBrowser { url } => {
            lines.push(Line::from(vec![
                Span::styled("Authorize Last.fm: ", Style::default().fg(Color::Gray)),
                Span::styled(
                    url.clone(),
                    Style::default()
                        .fg(ACCENT)
                        .add_modifier(Modifier::UNDERLINED),
                ),
            ]));
            lines.push(Line::from(Span::styled(
                "Waiting for you to click \"Yes, allow access\" in your browser…",
                Style::default().fg(Color::Yellow),
            )));
        }
        LastFmLoginState::Failed(err) => {
            lines.push(Line::from(Span::styled(
                format!("Last.fm login failed: {err}"),
                Style::default().fg(Color::Red),
            )));
        }
    }

    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "─── System (PATH, Keybindings & Updates) ───",
        Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
    )));
    lines.push(Line::from(""));

    let path_badge = if app.path_configured {
        Span::styled("IN PATH", Style::default().fg(Color::Green).add_modifier(Modifier::BOLD))
    } else {
        Span::styled(
            "NOT IN PATH",
            Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD),
        )
    };
    let update_label = if app.update_in_progress {
        Span::styled(
            "Checking / Installing…",
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        )
    } else {
        Span::styled(
            format!("v{}", env!("CARGO_PKG_VERSION")),
            Style::default().fg(Color::White),
        )
    };
    lines.push(Line::from(vec![
        Span::styled("Version: ", Style::default().fg(Color::DarkGray)),
        update_label,
        Span::raw("   │   "),
        Span::styled("Global Command: ", Style::default().fg(Color::DarkGray)),
        path_badge,
    ]));
    lines.push(Line::from(vec![
        Span::styled("[p]", Style::default().fg(ACCENT)),
        Span::raw(if app.path_configured {
            " Remove from PATH   "
        } else {
            " Add to PATH   "
        }),
        Span::styled("[k]", Style::default().fg(ACCENT)),
        Span::raw(" Keybindings   "),
        Span::styled("[U]", Style::default().fg(ACCENT)),
        Span::raw(" Update   "),
        Span::styled("[K]", Style::default().fg(Color::Red)),
        Span::raw(" Kill Background"),
    ]));

    let p = Paragraph::new(lines)
        .alignment(Alignment::Center)
        .wrap(Wrap { trim: false });
    f.render_widget(p, inner);
}
