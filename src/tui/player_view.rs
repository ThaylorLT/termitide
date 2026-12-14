use crate::output::fmt_duration;
use crate::tui::app::{App, LyricsState};
use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Gauge, LineGauge, Paragraph, Wrap},
    Frame,
};

const ACCENT: Color = Color::Cyan;
const HEART_PINK: Color = Color::Rgb(255, 85, 130);
const MUTED: Color = Color::DarkGray;

pub fn render(f: &mut Frame, app: &App, area: Rect) {
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(12),   // Top split: Track Info + Lyrics
            Constraint::Length(5), // Play Progression bar
        ])
        .split(area);

    let columns = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(38), Constraint::Percentage(62)])
        .split(vertical[0]);

    render_left_column(f, app, columns[0]);
    render_lyrics_panel(f, app, columns[1]);
    render_progression_panel(f, app, vertical[1]);
}

fn render_left_column(f: &mut Frame, app: &App, area: Rect) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(8),    // Now Playing Track Card
            Constraint::Length(4), // Next Up in Queue
            Constraint::Length(4), // Liked Songs Status
            Constraint::Length(5), // Volume & Controls
        ])
        .split(area);

    render_track_card(f, app, chunks[0]);
    render_next_up_card(f, app, chunks[1]);
    render_liked_status_card(f, app, chunks[2]);
    render_controls_card(f, app, chunks[3]);
}

fn render_next_up_card(f: &mut Frame, app: &App, area: Rect) {
    let block = Block::default()
        .title(" ⏭ Next Up ")
        .title_style(Style::default().fg(ACCENT).add_modifier(Modifier::BOLD))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::DarkGray));

    let lines = if let Some(next) = app.player.next_track() {
        vec![
            Line::from(vec![
                Span::styled(
                    format!(" {}", next.title),
                    Style::default()
                        .fg(Color::White)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("  [{}]", fmt_duration(next.duration)),
                    Style::default().fg(MUTED),
                ),
            ]),
            Line::from(vec![
                Span::styled(format!(" {}", next.artist), Style::default().fg(ACCENT)),
                if next.album.is_empty() {
                    Span::raw("")
                } else {
                    Span::styled(format!(" · {}", next.album), Style::default().fg(MUTED))
                },
            ]),
        ]
    } else if app.player.current_track().is_some() {
        vec![Line::from(Span::styled(
            " End of queue — press [r] for Track Radio",
            Style::default().fg(MUTED),
        ))]
    } else {
        vec![Line::from(Span::styled(
            " Queue is empty",
            Style::default().fg(MUTED),
        ))]
    };

    let p = Paragraph::new(lines)
        .block(block)
        .wrap(Wrap { trim: false });
    f.render_widget(p, area);
}

fn render_track_card(f: &mut Frame, app: &App, area: Rect) {
    let block = Block::default()
        .title(" ▶ Now Playing ")
        .title_style(Style::default().fg(ACCENT).add_modifier(Modifier::BOLD))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(ACCENT));

    let inner = block.inner(area);
    f.render_widget(block, area);

    let Some(track) = app.player.current_track() else {
        let heading = if app.player.running {
            "   ♫  Player Idle  ♫"
        } else {
            "   ⏹  Player Stopped  ⏹"
        };
        let idle = Paragraph::new(vec![
            Line::from(""),
            Line::from(Span::styled(
                heading,
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(""),
            Line::from(Span::styled(
                "Start a song from Playlists (2),",
                Style::default().fg(MUTED),
            )),
            Line::from(Span::styled(
                "Search (3), Liked Songs (4), or",
                Style::default().fg(MUTED),
            )),
            Line::from(Span::styled(
                "`termitide play <query>` in another shell.",
                Style::default().fg(MUTED),
            )),
        ])
        .alignment(Alignment::Center)
        .wrap(Wrap { trim: true });
        f.render_widget(idle, inner);
        return;
    };

    let (status_badge, badge_color) = if app.player.buffering {
        (" ⏳ BUFFERING ", Color::Cyan)
    } else if app.player.paused {
        (" ⏸ PAUSED ", Color::Yellow)
    } else {
        (" ▶ PLAYING ", Color::Green)
    };

    let queue_pos = app
        .player
        .queue_index
        .map(|i| format!("Track {} of {}", i + 1, app.player.queue.len()))
        .unwrap_or_default();

    let album_line = if track.album.is_empty() {
        "—".to_string()
    } else {
        track.album.clone()
    };

    let format_span = if let Some(label) = app.player.stream_format_label() {
        if app.player.is_hires() {
            Span::styled(
                format!(" ✦ {label} "),
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            )
        } else {
            Span::styled(
                label,
                Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
            )
        }
    } else {
        Span::styled(
            app.quality_label,
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        )
    };

    let mut top_badges = vec![
        Span::styled(
            status_badge,
            Style::default()
                .fg(Color::Black)
                .bg(badge_color)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
        format_span,
    ];
    if app.player.shuffle {
        top_badges.push(Span::raw("  "));
        top_badges.push(Span::styled(
            " ⇄ SHUFFLE ",
            Style::default()
                .fg(Color::Black)
                .bg(Color::Magenta)
                .add_modifier(Modifier::BOLD),
        ));
    }
    if app.player.lastfm_enabled {
        top_badges.push(Span::raw("  "));
        if app.player.lastfm_scrobbled {
            top_badges.push(Span::styled(
                " ♪ SCROBBLED ",
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Green)
                    .add_modifier(Modifier::BOLD),
            ));
        } else {
            top_badges.push(Span::styled(
                " ♪ LAST.FM ",
                Style::default().fg(Color::Cyan),
            ));
        }
    }

    let mut lines = vec![
        Line::from(top_badges),
        Line::from(""),
        Line::from(Span::styled(
            track.title.clone(),
            Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            track.artist.clone(),
            Style::default().fg(ACCENT),
        )),
        Line::from(""),
        Line::from(vec![
            Span::styled("Album: ", Style::default().fg(MUTED)),
            Span::styled(album_line, Style::default().fg(Color::Gray)),
        ]),
        Line::from(vec![
            Span::styled("Queue: ", Style::default().fg(MUTED)),
            Span::styled(queue_pos, Style::default().fg(Color::Gray)),
        ]),
    ];

    if let Some(err) = &app.player.last_error {
        lines.push(Line::from(Span::styled(
            err.clone(),
            Style::default().fg(Color::Red),
        )));
    }

    let p = Paragraph::new(lines).wrap(Wrap { trim: false });
    f.render_widget(p, inner);
}

fn render_liked_status_card(f: &mut Frame, app: &App, area: Rect) {
    let current = app.player.current_track();
    let liked_state = current.and_then(|t| app.is_track_liked(t.track_id));

    let (border_color, content) = match (current, liked_state) {
        (None, _) => (
            MUTED,
            Line::from(Span::styled(
                "♡ No active track",
                Style::default().fg(MUTED),
            )),
        ),
        (Some(_), Some(true)) => (
            HEART_PINK,
            Line::from(vec![
                Span::styled(
                    " ♥ IN LIKED SONGS ",
                    Style::default()
                        .fg(Color::White)
                        .bg(HEART_PINK)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled("   [l] Unlike", Style::default().fg(Color::Gray)),
            ]),
        ),
        (Some(_), Some(false)) => (
            Color::Gray,
            Line::from(vec![
                Span::styled(
                    "♡ Not in Liked Songs",
                    Style::default().fg(Color::Gray),
                ),
                Span::styled("   [l] Like ♥", Style::default().fg(ACCENT)),
            ]),
        ),
        (Some(_), None) => (
            MUTED,
            Line::from(Span::styled(
                if app.is_logged_in() {
                    "… Checking Liked Songs…"
                } else {
                    "♡ Log in to check Liked Songs"
                },
                Style::default().fg(MUTED),
            )),
        ),
    };

    let block = Block::default()
        .title(" ♥ Liked Songs ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(border_color));

    let p = Paragraph::new(vec![Line::from(""), content])
        .block(block)
        .alignment(Alignment::Center);
    f.render_widget(p, area);
}

fn render_controls_card(f: &mut Frame, app: &App, area: Rect) {
    let block = Block::default()
        .title(" ⚙ Controls & Volume ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::DarkGray));
    let inner = block.inner(area);
    f.render_widget(block, area);

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(2)])
        .split(inner);

    let vol_ratio = (app.player.volume as f64 / 100.0).clamp(0.0, 1.0);
    let vol_gauge = Gauge::default()
        .gauge_style(Style::default().fg(ACCENT).bg(Color::Rgb(30, 35, 45)))
        .label(format!("Volume {}%", app.player.volume))
        .ratio(vol_ratio);
    f.render_widget(vol_gauge, rows[0]);

    let hints = Paragraph::new(vec![
        Line::from(vec![
            Span::styled("[Space]", Style::default().fg(ACCENT)),
            Span::raw(" Play/Pause "),
            Span::styled("[n/p]", Style::default().fg(ACCENT)),
            Span::raw(" Skip "),
            Span::styled("[z]", Style::default().fg(ACCENT)),
            Span::raw(" Shuffle"),
        ]),
        Line::from(vec![
            Span::styled("[←/→]", Style::default().fg(ACCENT)),
            Span::raw(" Seek "),
            Span::styled("[+/-]", Style::default().fg(ACCENT)),
            Span::raw(" Vol "),
            Span::styled("[r]", Style::default().fg(ACCENT)),
            Span::raw(" Radio "),
            Span::styled("[a]", Style::default().fg(ACCENT)),
            Span::raw(" +List"),
        ]),
    ]);
    f.render_widget(hints, rows[1]);
}

fn render_lyrics_panel(f: &mut Frame, app: &App, area: Rect) {
    let title = match &app.lyrics {
        LyricsState::Loaded(data) if data.is_synced() => {
            let follow = if app.lyrics_auto_scroll {
                "AUTO"
            } else {
                "MANUAL · press [c] to sync"
            };
            format!(" ♫ Lyrics [SYNCED · {} · {follow}] ", data.provider)
        }
        LyricsState::Loaded(data) => format!(" ♫ Lyrics [PLAIN · {}] ", data.provider),
        LyricsState::Loading(_) => " ♫ Lyrics [Loading…] ".to_string(),
        LyricsState::NotFound(_) => " ♫ Lyrics [Unavailable] ".to_string(),
        LyricsState::Idle => " ♫ Lyrics ".to_string(),
    };

    let block = Block::default()
        .title(title)
        .title_style(Style::default().fg(ACCENT).add_modifier(Modifier::BOLD))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Gray));

    let inner = block.inner(area);
    f.render_widget(block, area);

    let viewport_h = inner.height as usize;
    if viewport_h == 0 {
        return;
    }

    match &app.lyrics {
        LyricsState::Idle => {
            let p = Paragraph::new(vec![
                Line::from(""),
                Line::from(Span::styled(
                    "Play a track to display live lyrics here.",
                    Style::default().fg(MUTED),
                )),
            ])
            .alignment(Alignment::Center);
            f.render_widget(p, inner);
        }
        LyricsState::Loading(_) => {
            let dots = ".".repeat(((app.tick_count / 2) % 4) as usize);
            let p = Paragraph::new(vec![
                Line::from(""),
                Line::from(Span::styled(
                    format!("Fetching lyrics{dots}"),
                    Style::default().fg(ACCENT),
                )),
            ])
            .alignment(Alignment::Center);
            f.render_widget(p, inner);
        }
        LyricsState::NotFound(_) => {
            let p = Paragraph::new(vec![
                Line::from(""),
                Line::from(Span::styled(
                    "No lyrics found for this track.",
                    Style::default().fg(MUTED),
                )),
                Line::from(""),
                Line::from(Span::styled(
                    "Press [r] to retry.",
                    Style::default().fg(Color::DarkGray),
                )),
            ])
            .alignment(Alignment::Center);
            f.render_widget(p, inner);
        }
        LyricsState::Loaded(data) if data.is_synced() => {
            let active = data.active_line_index(app.player.position_secs);
            let total_lines = data.synced.len();

            let scroll = if app.lyrics_auto_scroll {
                active
                    .unwrap_or(0)
                    .saturating_sub(viewport_h / 2)
                    .min(total_lines.saturating_sub(viewport_h))
            } else {
                app.lyrics_scroll
                    .min(total_lines.saturating_sub(viewport_h))
            };

            let visible_lines: Vec<Line> = data
                .synced
                .iter()
                .enumerate()
                .skip(scroll)
                .take(viewport_h)
                .map(|(idx, l)| {
                    let display = if l.text.is_empty() {
                        "♪  ♪  ♪".to_string()
                    } else {
                        l.text.clone()
                    };
                    if Some(idx) == active {
                        Line::from(vec![
                            Span::styled(
                                "▸ ",
                                Style::default()
                                    .fg(ACCENT)
                                    .add_modifier(Modifier::BOLD),
                            ),
                            Span::styled(
                                display,
                                Style::default()
                                    .fg(Color::White)
                                    .add_modifier(Modifier::BOLD),
                            ),
                        ])
                    } else if active.is_some_and(|a| idx < a) {
                        Line::from(Span::styled(
                            format!("  {display}"),
                            Style::default().fg(Color::DarkGray),
                        ))
                    } else {
                        Line::from(Span::styled(
                            format!("  {display}"),
                            Style::default().fg(Color::Gray),
                        ))
                    }
                })
                .collect();

            let p = Paragraph::new(visible_lines).wrap(Wrap { trim: false });
            f.render_widget(p, inner);
        }
        LyricsState::Loaded(data) => {
            let total = data.plain.len();
            let scroll = app.lyrics_scroll.min(total.saturating_sub(viewport_h));
            let visible_lines: Vec<Line> = data
                .plain
                .iter()
                .skip(scroll)
                .take(viewport_h)
                .map(|l| Line::from(Span::styled(l.clone(), Style::default().fg(Color::White))))
                .collect();
            let p = Paragraph::new(visible_lines).wrap(Wrap { trim: false });
            f.render_widget(p, inner);
        }
    }
}

fn render_progression_panel(f: &mut Frame, app: &App, area: Rect) {
    let block = Block::default()
        .title(" Play Progression ")
        .title_style(Style::default().fg(ACCENT).add_modifier(Modifier::BOLD))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(ACCENT));

    let inner = block.inner(area);
    f.render_widget(block, area);

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1), // Timestamps + percentage
            Constraint::Length(1), // Spacer
            Constraint::Length(1), // LineGauge bar
        ])
        .split(inner);

    let elapsed = fmt_duration(app.player.position_secs.max(0.0) as u32);
    let total_secs = app.player.effective_duration();
    let total = fmt_duration(total_secs.max(0.0) as u32);
    let ratio = app.player.progress_ratio();
    let pct = (ratio * 100.0).round() as u16;

    let remaining_secs = (total_secs - app.player.position_secs).max(0.0) as u32;
    let remaining = fmt_duration(remaining_secs);

    let time_line = Line::from(vec![
        Span::styled(
            format!(" {elapsed} "),
            Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(" /  {total}   (-{remaining} remaining)   {pct}%"),
            Style::default().fg(Color::Gray),
        ),
    ]);
    f.render_widget(Paragraph::new(time_line), rows[0]);

    let gauge = LineGauge::default()
        .filled_style(Style::default().fg(ACCENT).add_modifier(Modifier::BOLD))
        .unfilled_style(Style::default().fg(Color::DarkGray))
        .line_set(ratatui::symbols::line::THICK)
        .label(Span::styled(
            format!("{pct:>3}%"),
            Style::default().fg(Color::White),
        ))
        .ratio(ratio);
    f.render_widget(gauge, rows[2]);
}
