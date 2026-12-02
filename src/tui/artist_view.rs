use crate::api;
use crate::output::{artists_line, fmt_duration};
use crate::tui::app::{App, ArtistPane, ArtistTab};
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap},
    Frame,
};

const ACCENT: Color = Color::Cyan;
const HEART_PINK: Color = Color::Rgb(255, 85, 130);

pub fn render(f: &mut Frame, app: &App, area: Rect) {
    if app.artist_loading && app.artist_profile.is_none() {
        let block = Block::default()
            .title(" ♫ Artist Profile (Loading…) ")
            .title_style(Style::default().fg(ACCENT).add_modifier(Modifier::BOLD))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(ACCENT));
        let p = Paragraph::new("Fetching artist profile, albums, EPs & singles, and top tracks…")
            .style(Style::default().fg(Color::Gray))
            .block(block);
        f.render_widget(p, area);
        return;
    }

    let Some(profile) = &app.artist_profile else {
        let block = Block::default()
            .title(" ♫ Artist Profile ")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::DarkGray));
        let p = Paragraph::new("No artist selected. Search for an artist and press Enter, or press [g] on a track.")
            .style(Style::default().fg(Color::DarkGray))
            .block(block);
        f.render_widget(p, area);
        return;
    };

    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(5), // Artist header & bio
            Constraint::Length(3), // Tabs: Albums | EPs & Singles | Top Tracks
            Constraint::Min(8),    // Content
            Constraint::Length(3), // Help bar
        ])
        .split(area);

    render_artist_header(f, profile, vertical[0]);
    render_artist_tabs(f, app, profile, vertical[1]);

    match app.artist_tab {
        ArtistTab::Albums | ArtistTab::Eps => {
            let cols = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Percentage(44), Constraint::Percentage(56)])
                .split(vertical[2]);
            render_release_list(f, app, cols[0]);
            render_release_tracks(f, app, cols[1]);
        }
        ArtistTab::TopTracks => {
            render_top_tracks(f, app, profile, vertical[2]);
        }
    }

    render_help_bar(f, app, vertical[3]);
}

fn render_artist_header(f: &mut Frame, profile: &api::ArtistProfile, area: Rect) {
    let block = Block::default()
        .title(" ♫ Artist Profile ")
        .title_style(Style::default().fg(ACCENT).add_modifier(Modifier::BOLD))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(ACCENT));

    let mut meta_spans = vec![Span::styled(
        profile.artist.name.clone(),
        Style::default()
            .fg(Color::White)
            .add_modifier(Modifier::BOLD),
    )];

    if !profile.artist.artist_roles.is_empty() {
        let roles: Vec<&str> = profile
            .artist
            .artist_roles
            .iter()
            .take(3)
            .map(|r| r.category.as_str())
            .collect();
        meta_spans.push(Span::styled("  ·  ", Style::default().fg(Color::DarkGray)));
        meta_spans.push(Span::styled(roles.join(", "), Style::default().fg(ACCENT)));
    }

    if let Some(pop) = profile.artist.popularity {
        meta_spans.push(Span::styled(
            format!("  ·  Popularity {pop}/100"),
            Style::default().fg(Color::Gray),
        ));
    }

    let counts = format!(
        "{} Albums · {} EPs & Singles · {} Top Tracks",
        profile.albums.len(),
        profile.eps_and_singles.len(),
        profile.top_tracks.len()
    );

    let mut lines = vec![
        Line::from(meta_spans),
        Line::from(Span::styled(counts, Style::default().fg(Color::DarkGray))),
    ];
    if let Some(bio) = &profile.bio {
        lines.push(Line::from(Span::styled(
            bio.clone(),
            Style::default().fg(Color::Gray),
        )));
    }

    let p = Paragraph::new(lines)
        .wrap(Wrap { trim: true })
        .block(block);
    f.render_widget(p, area);
}

fn render_artist_tabs(f: &mut Frame, app: &App, profile: &api::ArtistProfile, area: Rect) {
    let tabs = [
        (
            ArtistTab::Albums,
            format!(" [1] Albums ({}) ", profile.albums.len()),
        ),
        (
            ArtistTab::Eps,
            format!(" [2] EPs & Singles ({}) ", profile.eps_and_singles.len()),
        ),
        (
            ArtistTab::TopTracks,
            format!(" [3] Top Tracks ({}) ", profile.top_tracks.len()),
        ),
    ];

    let mut spans = vec![Span::raw(" ")];
    for (i, (tab, label)) in tabs.into_iter().enumerate() {
        if i > 0 {
            spans.push(Span::styled("  │  ", Style::default().fg(Color::DarkGray)));
        }
        let style = if app.artist_tab == tab {
            Style::default()
                .fg(Color::Black)
                .bg(ACCENT)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::Gray)
        };
        spans.push(Span::styled(label, style));
    }

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::DarkGray));
    f.render_widget(Paragraph::new(Line::from(spans)).block(block), area);
}

fn render_release_list(f: &mut Frame, app: &App, area: Rect) {
    let focused = app.artist_pane == ArtistPane::Releases;
    let border = if focused { ACCENT } else { Color::DarkGray };
    let releases = app.current_artist_releases();

    let heading = match app.artist_tab {
        ArtistTab::Albums => format!(" Albums ({}) ", releases.len()),
        ArtistTab::Eps => format!(" EPs & Singles ({}) ", releases.len()),
        ArtistTab::TopTracks => " Releases ".to_string(),
    };

    let block = Block::default()
        .title(heading)
        .title_style(Style::default().fg(border).add_modifier(Modifier::BOLD))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(border));

    if releases.is_empty() {
        let msg = match app.artist_tab {
            ArtistTab::Albums => "No studio albums found for this artist. Try [2] EPs & Singles.",
            ArtistTab::Eps => "No EPs or singles found for this artist. Try [1] Albums.",
            ArtistTab::TopTracks => "",
        };
        let p = Paragraph::new(msg)
            .style(Style::default().fg(Color::DarkGray))
            .block(block);
        f.render_widget(p, area);
        return;
    }

    let items: Vec<ListItem> = releases
        .iter()
        .map(|album| {
            let year = album
                .release_date
                .as_deref()
                .and_then(|d| d.get(..4))
                .unwrap_or("----");
            let badge = api::album_type_label(album.album_type);
            let badge_color = match album.album_type {
                tidalrs::AlbumType::Ep | tidalrs::AlbumType::EpsAndSingles => Color::Magenta,
                tidalrs::AlbumType::Single => Color::Yellow,
                _ => ACCENT,
            };
            let line1 = Line::from(vec![
                Span::styled(
                    format!("[{badge}] "),
                    Style::default()
                        .fg(badge_color)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    album.title.clone(),
                    Style::default()
                        .fg(Color::White)
                        .add_modifier(Modifier::BOLD),
                ),
            ]);
            let line2 = Line::from(Span::styled(
                format!(
                    "  {year} · {} tracks · {}",
                    album.number_of_tracks,
                    fmt_duration(album.duration)
                ),
                Style::default().fg(Color::DarkGray),
            ));
            ListItem::new(vec![line1, line2])
        })
        .collect();

    let mut state = ListState::default();
    state.select(Some(app.current_artist_release_index()));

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

fn render_release_tracks(f: &mut Frame, app: &App, area: Rect) {
    let focused = app.artist_pane == ArtistPane::Tracks;
    let border = if focused { ACCENT } else { Color::DarkGray };

    let title = match app.selected_artist_release() {
        Some(album) if app.artist_album_tracks_loading => {
            format!(" {} (Loading tracks…) ", album.title)
        }
        Some(album) => format!(
            " {} ({} tracks) ",
            album.title,
            app.artist_album_tracks.len()
        ),
        None => " Tracks ".to_string(),
    };

    let block = Block::default()
        .title(title)
        .title_style(Style::default().fg(border).add_modifier(Modifier::BOLD))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(border));

    if app.artist_album_tracks.is_empty() {
        let msg = if app.artist_album_tracks_loading {
            "Fetching release tracklist…"
        } else if app.selected_artist_release().is_some() {
            "No tracks found for this release."
        } else {
            "Select an album or EP on the left to inspect its tracks."
        };
        let p = Paragraph::new(msg)
            .style(Style::default().fg(Color::DarkGray))
            .block(block);
        f.render_widget(p, area);
        return;
    }

    let current_playing_id = app.player.current_track().map(|t| t.track_id);
    let items: Vec<ListItem> = app
        .artist_album_tracks
        .iter()
        .enumerate()
        .map(|(i, track)| {
            let liked = app.liked_ids.contains(&track.id);
            let playing = current_playing_id == Some(track.id);
            let marker = if playing {
                Span::styled("▶ ", Style::default().fg(Color::Green))
            } else {
                Span::styled(format!("{:>2}. ", i + 1), Style::default().fg(Color::DarkGray))
            };
            let heart = if liked {
                Span::styled("♥ ", Style::default().fg(HEART_PINK))
            } else {
                Span::raw("  ")
            };
            ListItem::new(Line::from(vec![
                marker,
                heart,
                Span::styled(
                    track.title.clone(),
                    Style::default()
                        .fg(if playing { Color::Green } else { Color::White })
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("  [{}]", fmt_duration(track.duration)),
                    Style::default().fg(Color::DarkGray),
                ),
            ]))
        })
        .collect();

    let mut state = ListState::default();
    if focused {
        state.select(Some(app.artist_album_track_selected));
    }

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

fn render_top_tracks(f: &mut Frame, app: &App, profile: &api::ArtistProfile, area: Rect) {
    let block = Block::default()
        .title(format!(" Top Tracks ({}) ", profile.top_tracks.len()))
        .title_style(Style::default().fg(ACCENT).add_modifier(Modifier::BOLD))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(ACCENT));

    if profile.top_tracks.is_empty() {
        let p = Paragraph::new("No top tracks available for this artist.")
            .style(Style::default().fg(Color::DarkGray))
            .block(block);
        f.render_widget(p, area);
        return;
    }

    let current_playing_id = app.player.current_track().map(|t| t.track_id);
    let items: Vec<ListItem> = profile
        .top_tracks
        .iter()
        .enumerate()
        .map(|(i, track)| {
            let liked = app.liked_ids.contains(&track.id);
            let playing = current_playing_id == Some(track.id);
            let marker = if playing {
                Span::styled("▶ ", Style::default().fg(Color::Green))
            } else {
                Span::styled(format!("{:>2}. ", i + 1), Style::default().fg(Color::DarkGray))
            };
            let heart = if liked {
                Span::styled("♥ ", Style::default().fg(HEART_PINK))
            } else {
                Span::raw("  ")
            };
            ListItem::new(Line::from(vec![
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
                    format!(" · {} [{}]", track.album.title, fmt_duration(track.duration)),
                    Style::default().fg(Color::DarkGray),
                ),
            ]))
        })
        .collect();

    let mut state = ListState::default();
    state.select(Some(app.artist_top_track_selected));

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

fn render_help_bar(f: &mut Frame, app: &App, area: Rect) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::DarkGray));

    let line = match app.artist_tab {
        ArtistTab::TopTracks => Line::from(vec![
            Span::styled(" [1/2/3]", Style::default().fg(ACCENT)),
            Span::raw(" Albums/EPs/Top  "),
            Span::styled("[Enter/P]", Style::default().fg(Color::Green)),
            Span::raw(" Play  "),
            Span::styled("[z]", Style::default().fg(ACCENT)),
            Span::raw(" Shuffle  "),
            Span::styled("[A]", Style::default().fg(ACCENT)),
            Span::raw(" Queue  "),
            Span::styled("[a]", Style::default().fg(ACCENT)),
            Span::raw(" +List  "),
            Span::styled("[l]", Style::default().fg(HEART_PINK)),
            Span::raw(" Like  "),
            Span::styled("[R]", Style::default().fg(ACCENT)),
            Span::raw(" Artist Radio  "),
            Span::styled("[Esc]", Style::default().fg(ACCENT)),
            Span::raw(" Back"),
        ]),
        ArtistTab::Albums | ArtistTab::Eps => match app.artist_pane {
            ArtistPane::Releases => Line::from(vec![
                Span::styled(" [1/2/3]", Style::default().fg(ACCENT)),
                Span::raw(" Albums/EPs/Top  "),
                Span::styled("[Enter/→]", Style::default().fg(ACCENT)),
                Span::raw(" Tracks  "),
                Span::styled("[P]", Style::default().fg(Color::Green)),
                Span::raw(" Play Release  "),
                Span::styled("[z]", Style::default().fg(ACCENT)),
                Span::raw(" Shuffle  "),
                Span::styled("[A]", Style::default().fg(ACCENT)),
                Span::raw(" Queue  "),
                Span::styled("[r/R]", Style::default().fg(ACCENT)),
                Span::raw(" Artist Radio  "),
                Span::styled("[Esc]", Style::default().fg(ACCENT)),
                Span::raw(" Back"),
            ]),
            ArtistPane::Tracks => Line::from(vec![
                Span::styled(" [Enter]", Style::default().fg(Color::Green)),
                Span::raw(" Play from Track  "),
                Span::styled("[P]", Style::default().fg(Color::Green)),
                Span::raw(" Play All  "),
                Span::styled("[A]", Style::default().fg(ACCENT)),
                Span::raw(" Queue  "),
                Span::styled("[a]", Style::default().fg(ACCENT)),
                Span::raw(" +List  "),
                Span::styled("[l]", Style::default().fg(HEART_PINK)),
                Span::raw(" Like  "),
                Span::styled("[r]", Style::default().fg(ACCENT)),
                Span::raw(" Radio  "),
                Span::styled("[←/Esc]", Style::default().fg(ACCENT)),
                Span::raw(" Releases"),
            ]),
        },
    };

    f.render_widget(Paragraph::new(line).block(block), area);
}
