//! First-run screen, shown when yoink launches with no vault at the
//! configured location. Lets the user either create a new vault or
//! adopt an existing one (typically synced down from a cloud drive on
//! a fresh machine).

use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};

use crate::keys::Scope;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CreateStep {
    Password,
    Confirm,
}

#[derive(Debug, Clone)]
pub struct CreateState {
    pub step: CreateStep,
    pub password: String,
    pub confirm: String,
    pub error: Option<String>,
}

impl CreateState {
    pub fn new() -> Self {
        Self {
            step: CreateStep::Password,
            password: String::new(),
            confirm: String::new(),
            error: None,
        }
    }

    pub fn field_mut(&mut self) -> &mut String {
        match self.step {
            CreateStep::Password => &mut self.password,
            CreateStep::Confirm => &mut self.confirm,
        }
    }
}

impl Default for CreateState {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, Default)]
pub struct AdoptState {
    pub path: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub enum FirstRunStep {
    Menu { cursor: usize },
    CreateNew(CreateState),
    AdoptExisting(AdoptState),
}

pub struct FirstRunState {
    pub step: FirstRunStep,
    pub default_vault_path: String,
}

impl FirstRunState {
    pub fn new(default_vault_path: String) -> Self {
        Self {
            step: FirstRunStep::Menu { cursor: 0 },
            default_vault_path,
        }
    }
}

pub const MENU_ITEMS: [&str; 2] = ["Create new vault", "Use existing vault"];

pub fn render(f: &mut Frame, area: Rect, state: &FirstRunState, page: usize) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(7),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .split(area);

    let banner = Paragraph::new(vec![
        Line::from(""),
        Line::from(Span::styled(
            "  welcome to yoink",
            Style::default()
                .fg(Color::Magenta)
                .add_modifier(Modifier::BOLD),
        ))
        .alignment(Alignment::Center),
        Line::from(""),
        Line::from(Span::styled(
            "  no vault found at this location.",
            Style::default().fg(Color::DarkGray),
        ))
        .alignment(Alignment::Center),
    ]);
    f.render_widget(banner, chunks[0]);

    match &state.step {
        FirstRunStep::Menu { cursor } => {
            render_menu(f, chunks[1], *cursor, &state.default_vault_path)
        }
        FirstRunStep::CreateNew(s) => render_create(f, chunks[1], s),
        FirstRunStep::AdoptExisting(s) => render_adopt(f, chunks[1], s),
    }

    let scope = match &state.step {
        FirstRunStep::Menu { .. } => Scope::FirstRun,
        FirstRunStep::CreateNew(_) => Scope::FirstRunNew,
        FirstRunStep::AdoptExisting(_) => Scope::FirstRunAdopt,
    };
    let help = crate::keys::footer(scope, chunks[2].width as usize, page, None);
    f.render_widget(
        Paragraph::new(help).style(Style::default().fg(Color::DarkGray)),
        chunks[2],
    );
}

fn render_menu(f: &mut Frame, area: Rect, cursor: usize, default_vault_path: &str) {
    let descriptions = [
        format!("create a new encrypted vault at {default_vault_path}"),
        "adopt a vault.db from another machine (vault.key beside it; asks its transfer password)"
            .to_string(),
    ];
    let lines: Vec<Line> = MENU_ITEMS
        .iter()
        .enumerate()
        .flat_map(|(i, item)| {
            let style = if i == cursor {
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Magenta)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::White)
            };
            let label = Line::from(Span::styled(format!("  {item}  "), style));
            let desc = Line::from(Span::styled(
                format!("    {}", descriptions[i]),
                Style::default().fg(Color::DarkGray),
            ));
            [label, desc, Line::from("")]
        })
        .collect();
    let block = Block::default().borders(Borders::ALL).title(" first run ");
    f.render_widget(Paragraph::new(lines).block(block), area);
}

fn render_create(f: &mut Frame, area: Rect, state: &CreateState) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Length(3),
            Constraint::Length(2),
            Constraint::Min(0),
        ])
        .split(area);

    let masked_field = |label: &str, value: &str, active: bool| {
        let mask = "•".repeat(value.chars().count());
        let style = if active {
            Style::default().fg(Color::Magenta)
        } else {
            Style::default().fg(Color::DarkGray)
        };
        Paragraph::new(mask).block(
            Block::default()
                .borders(Borders::ALL)
                .title(format!(" {label} "))
                .border_style(style),
        )
    };

    f.render_widget(
        masked_field(
            "transfer password (8+ characters)",
            &state.password,
            state.step == CreateStep::Password,
        ),
        chunks[0],
    );
    f.render_widget(
        masked_field(
            "confirm password",
            &state.confirm,
            state.step == CreateStep::Confirm,
        ),
        chunks[1],
    );
    if let Some(err) = &state.error {
        f.render_widget(
            Paragraph::new(err.as_str())
                .alignment(Alignment::Center)
                .style(Style::default().fg(Color::Red)),
            chunks[2],
        );
    }
}

fn render_adopt(f: &mut Frame, area: Rect, state: &AdoptState) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Length(2),
            Constraint::Length(4),
            Constraint::Min(0),
        ])
        .split(area);

    let input = Paragraph::new(state.path.as_str()).block(
        Block::default()
            .borders(Borders::ALL)
            .title(" path to vault.db (absolute, or ~/...) ")
            .border_style(Style::default().fg(Color::Magenta)),
    );
    f.render_widget(input, chunks[0]);

    if let Some(err) = &state.error {
        f.render_widget(
            Paragraph::new(err.as_str())
                .alignment(Alignment::Center)
                .style(Style::default().fg(Color::Red)),
            chunks[1],
        );
    }

    let note = Paragraph::new(vec![
        Line::from(Span::styled(
            "Copy vault.db and vault.key from the other machine into one folder,",
            Style::default().fg(Color::DarkGray),
        )),
        Line::from(Span::styled(
            "then point yoink at vault.db. It is copied into this machine's data folder.",
            Style::default().fg(Color::DarkGray),
        )),
    ]);
    f.render_widget(note, chunks[2]);
}
