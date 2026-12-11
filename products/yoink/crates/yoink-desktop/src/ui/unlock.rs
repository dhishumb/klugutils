use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};
use zeroize::Zeroizing;

/// What Enter does on the unlock screen.
#[derive(Debug, Clone)]
pub enum UnlockMode {
    /// Locked with the key in the keystore: Enter reads it again.
    Keystore,
    /// The keystore did not give the key: the transfer password unwraps
    /// `vault.key`, and the key goes into the keystore when there is one
    /// (`store`) or stays in memory.
    Password { why: String, store: bool },
    /// A Yoink 1.x vault: its master password migrates it.
    Migrate { from: String },
    /// `adopt <path>`: that vault's transfer password.
    Adopt { path: std::path::PathBuf },
}

pub struct UnlockState {
    pub mode: UnlockMode,
    pub password: String,
    /// [`UnlockMode::Migrate`]: the first answer, while the second is
    /// typed to confirm it.
    pub first: Option<Zeroizing<String>>,
    pub error: Option<String>,
    pub attempts: u32,
}

impl UnlockState {
    pub fn new(mode: UnlockMode) -> Self {
        Self {
            mode,
            password: String::new(),
            first: None,
            error: None,
            attempts: 0,
        }
    }

    /// Whether this mode types a password.
    pub fn wants_password(&self) -> bool {
        !matches!(self.mode, UnlockMode::Keystore)
    }
}

pub fn render(f: &mut Frame, area: Rect, state: &UnlockState, page: usize) {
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

    let (title, note) = match &state.mode {
        UnlockMode::Keystore => (
            " locked ",
            "the key is in this machine's keystore".to_string(),
        ),
        UnlockMode::Password { why, .. } => (" transfer password ", why.clone()),
        UnlockMode::Migrate { .. } if state.first.is_some() => (
            " confirm the master password ",
            "type the master password again".to_string(),
        ),
        UnlockMode::Migrate { from } => (
            " master password (Yoink 1.x) ",
            format!(
                "{from} is a 1.x vault: its master password migrates it to 2.0 and becomes the transfer password"
            ),
        ),
        UnlockMode::Adopt { path } => (
            " transfer password of that vault ",
            format!("adopt {}", path.display()),
        ),
    };
    let shown = if state.wants_password() {
        "•".repeat(state.password.chars().count())
    } else {
        "press Enter to unlock".to_string()
    };
    let input = Paragraph::new(shown)
        .block(Block::default().borders(Borders::ALL).title(title))
        .style(Style::default().fg(Color::White));
    f.render_widget(input, chunks[1]);
    if state.error.is_none() {
        f.render_widget(
            Paragraph::new(note)
                .alignment(Alignment::Center)
                .style(Style::default().fg(Color::DarkGray)),
            chunks[3],
        );
    }

    if let Some(err) = &state.error {
        let msg = Paragraph::new(err.as_str())
            .alignment(Alignment::Center)
            .style(Style::default().fg(Color::Red));
        f.render_widget(msg, chunks[2]);
    } else {
        // The keys, from the table: the line itself (no padding), centred.
        let keys =
            crate::keys::footer_line(crate::keys::Scope::Unlock, chunks[2].width as usize, page);
        let hint = Paragraph::new(keys.text)
            .alignment(Alignment::Center)
            .style(Style::default().fg(Color::DarkGray));
        f.render_widget(hint, chunks[2]);
    }
}
