use crate::output::{artists_line, fmt_duration};
use crate::tui::app::{App, MixPane};
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph},
    Frame,
};

const ACCENT: Color = Color::Cyan;
const HEART_PINK: Color = Color::Rgb(255, 85, 130);

pub fn render(f: &mut Frame, app: &App, area: Rect) {
    if !app.is_logged_in() {
        let block = Block::default()
            .title(" ✦ TIDAL Mixes & Radio ")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(ACCENT));
        let p = Paragraph::new(vec![
            Line::from(""),
            Line::from(Span::styled(
                "Sign in to browse your personalized TIDAL mixes and start radio stations.",
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(""),
            Line::from(Span::styled(
                "Return to Main Menu [Esc] and open Account & Login [7], or run `termitide auth login`.",
                Style::default().fg(Color::Gray),
            )),
        ])
        .block(block);
        f.render_widget(p, area);
        return;
    }

    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(10), Constraint::Length(4)])
        .split(area);

    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(38), Constraint::Percentage(62)])
        .split(vertical[0]);

    render_mix_list(f, app, cols[0]);
    render_mix_tracks(f, app, cols[1]);
    render_mix_help(f, app, vertical[1]);
}

fn render_mix_list(f: &mut Frame, app: &App, area: Rect) {
    let focused = app.mix_pane == MixPane::List;
    let border = if focused { ACCENT } else { Color::DarkGray };
    let title = if app.mixes_loading {
        " ✦ Your TIDAL Mixes (Loading…) ".to_string()
    } else {
        format!(" ✦ Your TIDAL Mixes ({}) ", app.mixes.len())
    };
    let block = Block::default()
        .title(title)
        .title_style(Style::default().fg(border).add_modifier(Modifier::BOLD))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(border));

    if app.mixes.is_empty() {
        let msg = if app.mixes_loading {
            "Loading your personalized mixes from TIDAL…"
        } else {
            "No mixes returned. Press [R] to refresh, or press [r] on any track for Track Radio."
        };
        let p = Paragraph::new(msg)
            .style(Style::default().fg(Color::DarkGray))
            .block(block);
        f.render_widget(p, area);
        return;
    }

    let items: Vec<ListItem> = app
        .mixes
        .iter()
        .map(|mix| {
            let mut lines = vec![Line::from(vec![
                Span::styled(
                    mix.title.clone(),
                    Style::default()
                        .fg(Color::White)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("  [{}]", mix.mix_type),
                    Style::default().fg(Color::DarkGray),
                ),
            ])];
            if !mix.subtitle.is_empty() {
                lines.push(Line::from(Span::styled(
                    format!("  {}", mix.subtitle),
                    Style::default().fg(Color::Gray),
                )));
            }
            ListItem::new(lines)
        })
        .collect();

    let mut state = ListState::default();
    state.select(Some(app.mix_selected));

    let list = List::new(items)
        .block(block)
        .highlight_style(
            Style::default()
                .bg(Color::Rgb(24, 52, 66))
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("▸ ");
    f.render_stateful_widget(list, area, &mut state);
}

fn render_mix_tracks(f: &mut Frame, app: &App, area: Rect) {
    let focused = app.mix_pane == MixPane::Tracks;
    let border = if focused { ACCENT } else { Color::DarkGray };

    let header = match app.selected_mix() {
        Some(mix) => {
            if app.mix_tracks_loading {
                format!(" {} (Loading tracks…) ", mix.title)
            } else {
                format!(" {} ({} tracks) ", mix.title, app.mix_tracks.len())
            }
        }
        None => " Mix Tracks ".to_string(),
    };

    let block = Block::default()
        .title(header)
        .title_style(Style::default().fg(border).add_modifier(Modifier::BOLD))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(border));

    if app.mix_tracks.is_empty() {
        let msg = if app.mix_tracks_loading {
            "Fetching mix tracks…"
        } else if app.selected_mix().is_some() {
            "No tracks loaded for this mix."
        } else {
            "Select a mix on the left to inspect and play its tracks."
        };
        let p = Paragraph::new(msg)
            .style(Style::default().fg(Color::DarkGray))
            .block(block);
        f.render_widget(p, area);
        return;
    }

    let items: Vec<ListItem> = app
        .mix_tracks
        .iter()
        .enumerate()
        .map(|(i, track)| {
            let liked = app.liked_ids.contains(&track.id);
            let heart = if liked {
                Span::styled("♥ ", Style::default().fg(HEART_PINK))
            } else {
                Span::raw("  ")
            };
            let artist = artists_line(&track.artists);
            let dur = fmt_duration(track.duration);
            ListItem::new(Line::from(vec![
                Span::styled(format!("{:>2}. ", i + 1), Style::default().fg(Color::DarkGray)),
                heart,
                Span::styled(
                    track.title.clone(),
                    Style::default()
                        .fg(Color::White)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(" — ", Style::default().fg(Color::DarkGray)),
                Span::styled(artist, Style::default().fg(Color::Gray)),
                Span::styled(format!("  [{dur}]"), Style::default().fg(Color::DarkGray)),
            ]))
        })
        .collect();

    let mut state = ListState::default();
    state.select(Some(app.mix_track_selected));

    let list = List::new(items)
        .block(block)
        .highlight_style(
            Style::default()
                .bg(Color::Rgb(24, 52, 66))
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("▸ ");
    f.render_stateful_widget(list, area, &mut state);
}

fn render_mix_help(f: &mut Frame, app: &App, area: Rect) {
    let block = Block::default()
        .title(" Mixes & Radio Controls ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::DarkGray));

    let lines = match app.mix_pane {
        MixPane::List => vec![
            Line::from(vec![
                Span::styled("[Enter / P]", Style::default().fg(ACCENT)),
                Span::raw(" Play Mix   "),
                Span::styled("[z / S]", Style::default().fg(ACCENT)),
                Span::raw(" Play Shuffled   "),
                Span::styled("[a]", Style::default().fg(ACCENT)),
                Span::raw(" Append to Queue   "),
                Span::styled("[R]", Style::default().fg(ACCENT)),
                Span::raw(" Refresh"),
            ]),
            Line::from(vec![
                Span::styled("[Tab / →]", Style::default().fg(ACCENT)),
                Span::raw(" Inspect Tracks   "),
                Span::styled("[Esc]", Style::default().fg(ACCENT)),
                Span::raw(" Main Menu"),
            ]),
        ],
        MixPane::Tracks => vec![
            Line::from(vec![
                Span::styled("[Enter]", Style::default().fg(ACCENT)),
                Span::raw(" Play from Track   "),
                Span::styled("[z / S]", Style::default().fg(ACCENT)),
                Span::raw(" Play Mix Shuffled   "),
                Span::styled("[r]", Style::default().fg(ACCENT)),
                Span::raw(" Start Track Radio   "),
                Span::styled("[a]", Style::default().fg(ACCENT)),
                Span::raw(" Queue Track"),
            ]),
            Line::from(vec![
                Span::styled("[l]", Style::default().fg(HEART_PINK)),
                Span::raw(" Toggle Like   "),
                Span::styled("[Tab / ←]", Style::default().fg(ACCENT)),
                Span::raw(" Back to Mixes   "),
                Span::styled("[w]", Style::default().fg(ACCENT)),
                Span::raw(" Player Window"),
            ]),
        ],
    };

    f.render_widget(Paragraph::new(lines).block(block), area);
}
