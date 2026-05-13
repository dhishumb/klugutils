use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};

pub struct UnlockState {
    pub password: String,
    pub error: Option<String>,
    pub attempts: u32,
}

impl UnlockState {
    pub fn new() -> Self {
        Self {
            password: String::new(),
            error: None,
            attempts: 0,
        }
    }
}

impl Default for UnlockState {
    fn default() -> Self {
        Self::new()
    }
}

pub fn render(f: &mut Frame, area: Rect, state: &UnlockState) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(7),
            Constraint::Length(3),
            Constraint::Length(2),
            Constraint::Min(0),
        ])
        .split(area);

    let banner = vec![
        Line::from(""),
        Line::from(Span::styled(
            "  ██╗   ██╗ ██████╗ ██╗███╗   ██╗██╗  ██╗",
            Style::default().fg(Color::Magenta),
        )),
        Line::from(Span::styled(
            "  ╚██╗ ██╔╝██╔═══██╗██║████╗  ██║██║ ██╔╝",
            Style::default().fg(Color::Magenta),
        )),
        Line::from(Span::styled(
            "   ╚████╔╝ ██║   ██║██║██╔██╗ ██║█████╔╝ ",
            Style::default().fg(Color::Magenta),
        )),
        Line::from(Span::styled(
            "    ╚██╔╝  ██║   ██║██║██║╚██╗██║██╔═██╗ ",
            Style::default().fg(Color::Magenta),
        )),
        Line::from(Span::styled(
            "     ██║   ╚██████╔╝██║██║ ╚████║██║  ██╗",
            Style::default().fg(Color::Magenta),
        )),
    ];
    let banner = Paragraph::new(banner).alignment(Alignment::Center);
    f.render_widget(banner, chunks[0]);

    let mask: String = "•".repeat(state.password.chars().count());
    let input = Paragraph::new(mask)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(" master password "),
        )
        .style(Style::default().fg(Color::White));
    f.render_widget(input, chunks[1]);

    if let Some(err) = &state.error {
        let msg = Paragraph::new(err.as_str())
            .alignment(Alignment::Center)
            .style(Style::default().fg(Color::Red));
        f.render_widget(msg, chunks[2]);
    } else {
        let hint = Paragraph::new("press Enter to unlock, Esc to quit")
            .alignment(Alignment::Center)
            .style(Style::default().fg(Color::DarkGray));
        f.render_widget(hint, chunks[2]);
    }
}
