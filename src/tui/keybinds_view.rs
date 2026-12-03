use crate::config;
use crate::keybindings::BindAction;
use crate::tui::app::App;
use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap},
    Frame,
};

const ACCENT: Color = Color::Cyan;

pub fn render(f: &mut Frame, app: &App, area: Rect) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3), // Storage info banner
            Constraint::Min(8),    // Actions list
            Constraint::Length(3), // Help bar
        ])
        .split(area);

    let storage_path = config::keybindings_path()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "keybindings.json".to_string());
    let banner = Paragraph::new(Line::from(vec![
        Span::styled(" Saved in: ", Style::default().fg(Color::DarkGray)),
        Span::styled(storage_path, Style::default().fg(Color::White)),
        Span::styled(
            "  (persists automatically across termitide updates)",
            Style::default().fg(Color::Green),
        ),
    ]))
    .block(
        Block::default()
            .title(" ⌨ Keybindings ")
            .title_style(Style::default().fg(ACCENT).add_modifier(Modifier::BOLD))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::DarkGray)),
    );
    f.render_widget(banner, chunks[0]);

    let items: Vec<ListItem> = BindAction::ALL
        .iter()
        .map(|&action| {
            let cat = action.category();
            let cat_color = match cat {
                "Global" => ACCENT,
                "Playback" => Color::Green,
                _ => Color::Magenta,
            };
            let current = app.keybinds.label(action);
            let default = action.default_bind().display_label();
            let is_custom = app.keybinds.is_custom(action);

            let mut spans = vec![
                Span::styled(
                    format!(" [{cat:<8}] "),
                    Style::default().fg(cat_color).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("{:<28}", action.label()),
                    Style::default()
                        .fg(Color::White)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("  {current:<12}"),
                    Style::default()
                        .fg(if is_custom { Color::Yellow } else { ACCENT })
                        .add_modifier(Modifier::BOLD),
                ),
            ];
            if is_custom {
                spans.push(Span::styled(
                    format!("  (custom · default: {default})"),
                    Style::default().fg(Color::DarkGray),
                ));
            } else {
                spans.push(Span::styled(
                    "  (default)",
                    Style::default().fg(Color::DarkGray),
                ));
            }
            ListItem::new(Line::from(spans))
        })
        .collect();

    let mut state = ListState::default();
    state.select(Some(app.keybind_selected));

    let list = List::new(items)
        .block(
            Block::default()
                .title(format!(
                    " Actions ({}) — Select an action and press [Enter] to rebind ",
                    BindAction::ALL.len()
                ))
                .borders(Borders::ALL)
                .border_style(Style::default().fg(ACCENT)),
        )
        .highlight_style(
            Style::default()
                .bg(Color::Rgb(24, 52, 66))
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("▸ ");
    f.render_stateful_widget(list, chunks[1], &mut state);

    let help = Paragraph::new(Line::from(vec![
        Span::styled(" [Enter]", Style::default().fg(Color::Green)),
        Span::raw(" Rebind Selected   "),
        Span::styled("[r / Backspace]", Style::default().fg(ACCENT)),
        Span::raw(" Reset Selected   "),
        Span::styled("[Shift+R]", Style::default().fg(Color::Yellow)),
        Span::raw(" Reset All to Defaults   "),
        Span::styled("[Esc]", Style::default().fg(ACCENT)),
        Span::raw(" Back"),
    ]))
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::DarkGray)),
    );
    f.render_widget(help, chunks[2]);

    if app.keybind_capturing {
        if let Some(&action) = BindAction::ALL.get(app.keybind_selected) {
            render_capture_popup(f, action, &app.keybinds.label(action));
        }
    }
}

fn render_capture_popup(f: &mut Frame, action: BindAction, current_label: &str) {
    let r = f.area();
    let popup_h = 9u16.min(r.height.saturating_sub(2)).max(5);
    let top = r.height.saturating_sub(popup_h) / 2;
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(top),
            Constraint::Length(popup_h),
            Constraint::Min(0),
        ])
        .split(r);
    let horizontal = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage(20),
            Constraint::Percentage(60),
            Constraint::Percentage(20),
        ])
        .split(vertical[1]);
    let popup = horizontal[1];

    f.render_widget(Clear, popup);
    let block = Block::default()
        .title(" Rebind Key ")
        .title_style(Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Yellow));

    let text = Paragraph::new(vec![
        Line::from(""),
        Line::from(vec![
            Span::raw("Press any key for "),
            Span::styled(
                format!("\"{}\"", action.label()),
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(Span::styled(
            format!("(Current: {current_label} · supports Ctrl / Alt / Shift / F-keys / Arrows)"),
            Style::default().fg(Color::Gray),
        )),
        Line::from(""),
        Line::from(Span::styled(
            "Press [Esc] to cancel",
            Style::default().fg(Color::DarkGray),
        )),
    ])
    .alignment(Alignment::Center)
    .wrap(Wrap { trim: true })
    .block(block);

    f.render_widget(text, popup);
}
