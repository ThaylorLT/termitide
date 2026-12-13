use crate::remote::FirewallStatus;
use crate::tui::app::App;
use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Wrap},
    Frame,
};

const ACCENT: Color = Color::Cyan;

pub fn render(f: &mut Frame, app: &App, area: Rect) {
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(12), Constraint::Length(3)])
        .split(area);

    if let Some(info) = &app.remote_info {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(48), Constraint::Percentage(52)])
            .split(vertical[0]);

        // Left: Scannable QR Code
        let qr_block = Block::default()
            .title(" 📱 Scan QR Code with Your Phone ")
            .title_style(Style::default().fg(ACCENT).add_modifier(Modifier::BOLD))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(ACCENT));

        let qr_lines: Vec<Line> = info
            .qr_lines
            .iter()
            .map(|row| {
                Line::from(Span::styled(
                    row.clone(),
                    Style::default().fg(Color::White).bg(Color::Black),
                ))
            })
            .collect();
        let qr_para = Paragraph::new(qr_lines)
            .alignment(Alignment::Center)
            .block(qr_block);
        f.render_widget(qr_para, cols[0]);

        // Right: Connection details, firewall status & instructions
        let info_block = Block::default()
            .title(" Phone Web Remote (Background Daemon) ")
            .title_style(Style::default().fg(ACCENT).add_modifier(Modifier::BOLD))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::DarkGray));

        let mut info_lines = vec![
            Line::from(""),
            Line::from(vec![
                Span::styled(
                    " ● SERVER RUNNING ",
                    Style::default()
                        .fg(Color::Black)
                        .bg(Color::Green)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw("  "),
                Span::styled(
                    format!("{}:{}", info.lan_ip, info.port),
                    Style::default()
                        .fg(Color::White)
                        .add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(""),
            Line::from(Span::styled(
                "Direct URL:",
                Style::default().fg(Color::DarkGray),
            )),
            Line::from(Span::styled(
                info.url.clone(),
                Style::default()
                    .fg(ACCENT)
                    .add_modifier(Modifier::UNDERLINED),
            )),
            Line::from(""),
            Line::from(vec![
                Span::styled("Pairing Token: ", Style::default().fg(Color::DarkGray)),
                Span::styled(
                    info.token.clone(),
                    Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD),
                ),
            ]),
        ];

        let idx = info
            .interfaces
            .iter()
            .position(|i| i.ip == info.lan_ip)
            .map(|i| i + 1)
            .unwrap_or(1);
        let device_label = if info.interfaces.len() > 1 {
            format!(
                "{} ({idx}/{} — press [i] to switch)",
                info.interface_name,
                info.interfaces.len()
            )
        } else {
            info.interface_name.clone()
        };
        info_lines.push(Line::from(vec![
            Span::styled("Network Device: ", Style::default().fg(Color::DarkGray)),
            Span::styled(device_label, Style::default().fg(Color::Yellow)),
        ]));

        info_lines.push(Line::from(""));
        match info.firewall {
            FirewallStatus::Allowed => {
                info_lines.push(Line::from(vec![
                    Span::styled(
                        " ✓ FIREWALL OK ",
                        Style::default()
                            .fg(Color::Black)
                            .bg(Color::Green)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!("  TCP port {} open for phone", info.port),
                        Style::default().fg(Color::Gray),
                    ),
                ]));
            }
            FirewallStatus::BlockedOrMissing => {
                info_lines.push(Line::from(vec![
                    Span::styled(
                        " ⚠ FIREWALL MAY BLOCK PHONE ",
                        Style::default()
                            .fg(Color::Black)
                            .bg(Color::Yellow)
                            .add_modifier(Modifier::BOLD),
                    ),
                ]));
                info_lines.push(Line::from(Span::styled(
                    "Press [f] to allow TCP port in your OS firewall (Windows / Linux ufw / firewalld).",
                    Style::default().fg(Color::Yellow),
                )));
            }
            FirewallStatus::NotApplicable => {}
        }

        info_lines.extend([
            Line::from(""),
            Line::from(Span::styled(
                "How to connect:",
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(
                "1. Connect phone to the same Wi-Fi network.",
                Style::default().fg(Color::Gray),
            )),
            Line::from(Span::styled(
                "2. Scan the QR code with your phone camera.",
                Style::default().fg(Color::Gray),
            )),
            Line::from(Span::styled(
                "3. Runs in background — safe to exit TUI or close terminal!",
                Style::default().fg(Color::DarkGray),
            )),
        ]);

        let info_para = Paragraph::new(info_lines)
            .wrap(Wrap { trim: true })
            .block(info_block);
        f.render_widget(info_para, cols[1]);
    } else {
        let block = Block::default()
            .title(" 📱 Phone Web Remote ")
            .title_style(Style::default().fg(ACCENT).add_modifier(Modifier::BOLD))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(ACCENT));

        let status = if app.remote_starting {
            "Starting background Phone Remote daemon…"
        } else {
            "Phone Remote server is currently stopped."
        };
        let p = Paragraph::new(vec![
            Line::from(""),
            Line::from(Span::styled(
                status,
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(""),
            Line::from(Span::styled(
                "Control playback, queue, search, and synced lyrics from your phone browser via QR code.",
                Style::default().fg(Color::Gray),
            )),
            Line::from(""),
            Line::from(Span::styled(
                " Press [Enter] or [s] to Start Phone Remote Daemon ",
                Style::default()
                    .fg(Color::Black)
                    .bg(ACCENT)
                    .add_modifier(Modifier::BOLD),
            )),
        ])
        .alignment(Alignment::Center)
        .wrap(Wrap { trim: true })
        .block(block);
        f.render_widget(p, vertical[0]);
    }

    let help = Paragraph::new(Line::from(vec![
        Span::styled(" [Enter/s]", Style::default().fg(Color::Green)),
        Span::raw(if app.remote_info.is_some() {
            " Stop  "
        } else {
            " Start  "
        }),
        Span::styled("[r]", Style::default().fg(ACCENT)),
        Span::raw(" New QR  "),
        Span::styled("[i]", Style::default().fg(ACCENT)),
        Span::raw(" Switch IP  "),
        Span::styled("[f]", Style::default().fg(Color::Yellow)),
        Span::raw(" Allow Firewall  "),
        Span::styled("[w]", Style::default().fg(ACCENT)),
        Span::raw(" Player  "),
        Span::styled("[Esc]", Style::default().fg(ACCENT)),
        Span::raw(" Menu"),
    ]))
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::DarkGray)),
    );
    f.render_widget(help, vertical[1]);
}
