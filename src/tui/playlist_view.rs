use crate::output::{artists_line, fmt_duration};
use crate::tui::app::{App, PlaylistPane};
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
            .title(" ♫ Playlists ")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(ACCENT));
        let p = Paragraph::new(vec![
            Line::from(""),
            Line::from(Span::styled(
                "Sign in to access and manage your TIDAL playlists.",
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(""),
            Line::from(Span::styled(
                "Return to Main Menu [Esc] and open Account & Login [6], or run `termitide auth login`.",
                Style::default().fg(Color::Gray),
            )),
        ])
        .block(block);
        f.render_widget(p, area);
        return;
    }

    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(8), Constraint::Length(3)])
        .split(area);

    let columns = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(36), Constraint::Percentage(64)])
        .split(vertical[0]);

    render_playlists_list(f, app, columns[0]);
    render_playlist_tracks(f, app, columns[1]);
    render_action_bar(f, app, vertical[1]);
}

fn render_playlists_list(f: &mut Frame, app: &App, area: Rect) {
    let focused = app.playlist_pane == PlaylistPane::List;
    let border_style = if focused {
        Style::default().fg(ACCENT)
    } else {
        Style::default().fg(Color::DarkGray)
    };

    let title = if app.playlists_loading {
        " ♫ Your Playlists (Loading…) ".to_string()
    } else {
        format!(" ♫ Your Playlists ({}) ", app.playlists.len())
    };

    let block = Block::default()
        .title(title)
        .title_style(if focused {
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::Gray)
        })
        .borders(Borders::ALL)
        .border_style(border_style);

    if app.playlists.is_empty() {
        let msg = if app.playlists_loading {
            "Loading your playlists…"
        } else {
            "No playlists yet. Press [c] to create one!"
        };
        let p = Paragraph::new(msg)
            .style(Style::default().fg(Color::DarkGray))
            .block(block);
        f.render_widget(p, area);
        return;
    }

    let items: Vec<ListItem> = app
        .playlists
        .iter()
        .map(|pl| {
            let line1 = Line::from(Span::styled(
                pl.title.clone(),
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            ));
            let line2 = Line::from(Span::styled(
                format!(
                    "  {} tracks · {}",
                    pl.number_of_tracks,
                    fmt_duration(pl.duration)
                ),
                Style::default().fg(Color::DarkGray),
            ));
            ListItem::new(vec![line1, line2])
        })
        .collect();

    let mut state = ListState::default();
    state.select(Some(app.playlist_selected));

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

fn render_playlist_tracks(f: &mut Frame, app: &App, area: Rect) {
    let focused = app.playlist_pane == PlaylistPane::Tracks;
    let border_style = if focused {
        Style::default().fg(ACCENT)
    } else {
        Style::default().fg(Color::DarkGray)
    };

    let selected_pl = app.playlists.get(app.playlist_selected);
    let title = match selected_pl {
        Some(pl) if app.playlist_tracks_loading => format!(" {} (Loading tracks…) ", pl.title),
        Some(pl) => format!(" {} ({} tracks) ", pl.title, app.playlist_tracks.len()),
        None => " Tracks ".to_string(),
    };

    let block = Block::default()
        .title(title)
        .title_style(if focused {
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::Gray)
        })
        .borders(Borders::ALL)
        .border_style(border_style);

    if app.playlist_tracks.is_empty() {
        let msg = if app.playlist_tracks_loading {
            "Fetching tracks…"
        } else if selected_pl.is_some() {
            "Playlist is empty. Press [+] to search & add tracks, or [t] to add the currently playing track."
        } else {
            "Select a playlist on the left."
        };
        let p = Paragraph::new(msg)
            .style(Style::default().fg(Color::DarkGray))
            .block(block);
        f.render_widget(p, area);
        return;
    }

    let current_playing_id = app.player.current_track().map(|t| t.track_id);

    let items: Vec<ListItem> = app
        .playlist_tracks
        .iter()
        .enumerate()
        .map(|(i, track)| {
            let liked = app.liked_ids.contains(&track.id);
            let playing = current_playing_id == Some(track.id);
            let heart = if liked {
                Span::styled("♥ ", Style::default().fg(HEART_PINK))
            } else {
                Span::styled("  ", Style::default())
            };
            let marker = if playing {
                Span::styled("▶ ", Style::default().fg(Color::Green))
            } else {
                Span::styled(format!("{:>2}. ", i + 1), Style::default().fg(Color::DarkGray))
            };
            let line = Line::from(vec![
                marker,
                heart,
                Span::styled(
                    track.title.clone(),
                    Style::default()
                        .fg(if playing { Color::Green } else { Color::White })
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(" — ", Style::default().fg(Color::DarkGray)),
                Span::styled(artists_line(&track.artists), Style::default().fg(Color::Gray)),
                Span::styled(
                    format!("  [{}]", fmt_duration(track.duration)),
                    Style::default().fg(Color::DarkGray),
                ),
            ]);
            ListItem::new(line)
        })
        .collect();

    let mut state = ListState::default();
    state.select(Some(app.playlist_track_selected));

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

fn render_action_bar(f: &mut Frame, app: &App, area: Rect) {
    let block = Block::default()
        .title(" Playlist Management Controls ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::DarkGray));

    let line = match app.playlist_pane {
        PlaylistPane::List => Line::from(vec![
            Span::styled("[c]", Style::default().fg(ACCENT)),
            Span::raw(" Create  "),
            Span::styled("[e]", Style::default().fg(ACCENT)),
            Span::raw(" Edit  "),
            Span::styled("[Shift+D]", Style::default().fg(Color::Red)),
            Span::raw(" Delete  "),
            Span::styled("[+]", Style::default().fg(ACCENT)),
            Span::raw(" Add Track  "),
            Span::styled("[t]", Style::default().fg(ACCENT)),
            Span::raw(" Add Playing  "),
            Span::styled("[P]", Style::default().fg(Color::Green)),
            Span::raw(" Play All  "),
            Span::styled("[Tab/→]", Style::default().fg(ACCENT)),
            Span::raw(" Tracks  "),
            Span::styled("[r]", Style::default().fg(ACCENT)),
            Span::raw(" Refresh"),
        ]),
        PlaylistPane::Tracks => Line::from(vec![
            Span::styled("[Enter]", Style::default().fg(Color::Green)),
            Span::raw(" Play  "),
            Span::styled("[a]", Style::default().fg(ACCENT)),
            Span::raw(" Queue  "),
            Span::styled("[+]", Style::default().fg(ACCENT)),
            Span::raw(" Add Track  "),
            Span::styled("[d]", Style::default().fg(Color::Red)),
            Span::raw(" Remove Track  "),
            Span::styled("[l]", Style::default().fg(HEART_PINK)),
            Span::raw(" Like  "),
            Span::styled("[Tab/←]", Style::default().fg(ACCENT)),
            Span::raw(" Playlists"),
        ]),
    };

    f.render_widget(Paragraph::new(line).block(block), area);
}
