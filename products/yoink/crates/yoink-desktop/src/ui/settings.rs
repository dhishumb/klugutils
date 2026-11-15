use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasswordStep {
    Current,
    New,
    Confirm,
}

#[derive(Debug, Clone)]
pub struct PasswordChangeState {
    pub step: PasswordStep,
    pub current: String,
    pub new: String,
    pub confirm: String,
    pub error: Option<String>,
}

impl PasswordChangeState {
    pub fn new() -> Self {
        Self {
            step: PasswordStep::Current,
            current: String::new(),
            new: String::new(),
            confirm: String::new(),
            error: None,
        }
    }

    pub fn current_field_mut(&mut self) -> &mut String {
        match self.step {
            PasswordStep::Current => &mut self.current,
            PasswordStep::New => &mut self.new,
            PasswordStep::Confirm => &mut self.confirm,
        }
    }
}

impl Default for PasswordChangeState {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhichTimeout {
    IdleLock,
    ClipboardClear,
}

impl WhichTimeout {
    pub fn label(self) -> &'static str {
        match self {
            WhichTimeout::IdleLock => "idle auto-lock (seconds)",
            WhichTimeout::ClipboardClear => "clipboard clear (seconds)",
        }
    }
}

#[derive(Debug, Clone)]
pub struct TimeoutEditState {
    pub which: WhichTimeout,
    pub value: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct VaultLocationState {
    pub value: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ManageCategoriesState {
    pub cursor: usize,
    pub overlay: Option<CategoryOverlay>,
}

#[derive(Debug, Clone)]
pub enum CategoryOverlay {
    Add {
        input: String,
        error: Option<String>,
    },
    Delete {
        name: String,
    },
}

#[derive(Debug, Clone)]
pub enum SettingsView {
    Menu { cursor: usize },
    ChangePassword(PasswordChangeState),
    EditTimeout(TimeoutEditState),
    EditVaultLocation(VaultLocationState),
    ManageCategories(ManageCategoriesState),
}

pub struct SettingsState {
    pub view: SettingsView,
    pub status: Option<String>,
}

impl SettingsState {
    pub fn new() -> Self {
        Self {
            view: SettingsView::Menu { cursor: 0 },
            status: None,
        }
    }
}

impl Default for SettingsState {
    fn default() -> Self {
        Self::new()
    }
}

pub const MENU_ITEMS: [&str; 5] = [
    "Change master password",
    "Idle auto-lock timeout",
    "Clipboard clear timeout",
    "Manage categories",
    "Vault location",
];

pub struct MenuContext<'a> {
    pub idle_secs: u64,
    pub clip_secs: u64,
    pub vault_path: &'a str,
    pub custom_category_count: usize,
    pub custom_categories: &'a [String],
}

pub fn render(f: &mut Frame, area: Rect, state: &SettingsState, ctx: MenuContext) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .split(area);

    let header = Paragraph::new(Line::from(vec![Span::styled(
        " settings ",
        Style::default()
            .bg(Color::Magenta)
            .fg(Color::Black)
            .add_modifier(Modifier::BOLD),
    )]));
    f.render_widget(header, chunks[0]);

    match &state.view {
        SettingsView::Menu { cursor } => render_menu(f, chunks[1], *cursor, &ctx),
        SettingsView::ChangePassword(s) => render_password_change(f, chunks[1], s),
        SettingsView::EditTimeout(s) => render_timeout_edit(f, chunks[1], s),
        SettingsView::EditVaultLocation(s) => render_vault_location(f, chunks[1], s),
        SettingsView::ManageCategories(s) => {
            render_manage_categories(f, chunks[1], s, ctx.custom_categories)
        }
    }

    let help = match &state.view {
        SettingsView::Menu { .. } => state
            .status
            .clone()
            .unwrap_or_else(|| "↑/↓ select  Enter open  Esc back to list".into()),
        SettingsView::ChangePassword(_) => "Enter next  Esc cancel".into(),
        SettingsView::EditTimeout(_) => "Enter save  Esc cancel".into(),
        SettingsView::EditVaultLocation(_) => "Enter save  Esc cancel".into(),
        SettingsView::ManageCategories(s) => match &s.overlay {
            Some(CategoryOverlay::Add { .. }) => "Enter add  Esc cancel".into(),
            Some(CategoryOverlay::Delete { .. }) => "y delete  n cancel".into(),
            None => "↑/↓ select  a add  d delete  Esc back".into(),
        },
    };
    let footer = Paragraph::new(help).style(Style::default().fg(Color::DarkGray));
    f.render_widget(footer, chunks[2]);
}

fn render_menu(f: &mut Frame, area: Rect, cursor: usize, ctx: &MenuContext) {
    let descriptions = [
        String::new(),
        format!("currently {}s", ctx.idle_secs),
        format!("currently {}s", ctx.clip_secs),
        format!("{} custom", ctx.custom_category_count),
        ctx.vault_path.to_string(),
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
            let desc = if descriptions[i].is_empty() {
                Line::from("")
            } else {
                Line::from(Span::styled(
                    format!("    {}", descriptions[i]),
                    Style::default().fg(Color::DarkGray),
                ))
            };
            [label, desc]
        })
        .collect();
    let block = Block::default().borders(Borders::ALL).title(" menu ");
    f.render_widget(Paragraph::new(lines).block(block), area);
}

fn render_password_change(f: &mut Frame, area: Rect, state: &PasswordChangeState) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Length(3),
            Constraint::Length(3),
            Constraint::Length(2),
            Constraint::Min(0),
        ])
        .split(area);

    let step_field = |label, value: &str, active| -> Paragraph<'static> {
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
        step_field(
            "current master password",
            &state.current,
            state.step == PasswordStep::Current,
        ),
        chunks[0],
    );
    f.render_widget(
        step_field(
            "new master password",
            &state.new,
            state.step == PasswordStep::New,
        ),
        chunks[1],
    );
    f.render_widget(
        step_field(
            "confirm new password",
            &state.confirm,
            state.step == PasswordStep::Confirm,
        ),
        chunks[2],
    );

    if let Some(err) = &state.error {
        let msg = Paragraph::new(err.as_str())
            .alignment(Alignment::Center)
            .style(Style::default().fg(Color::Red));
        f.render_widget(msg, chunks[3]);
    }
}

fn render_timeout_edit(f: &mut Frame, area: Rect, state: &TimeoutEditState) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Length(2),
            Constraint::Min(0),
        ])
        .split(area);

    let input = Paragraph::new(state.value.as_str()).block(
        Block::default()
            .borders(Borders::ALL)
            .title(format!(" {} ", state.which.label()))
            .border_style(Style::default().fg(Color::Magenta)),
    );
    f.render_widget(input, chunks[0]);

    if let Some(err) = &state.error {
        let msg = Paragraph::new(err.as_str())
            .alignment(Alignment::Center)
            .style(Style::default().fg(Color::Red));
        f.render_widget(msg, chunks[1]);
    }
}

fn render_vault_location(f: &mut Frame, area: Rect, state: &VaultLocationState) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Length(2),
            Constraint::Length(4),
            Constraint::Min(0),
        ])
        .split(area);

    let input = Paragraph::new(state.value.as_str()).block(
        Block::default()
            .borders(Borders::ALL)
            .title(" vault path (absolute file path) ")
            .border_style(Style::default().fg(Color::Magenta)),
    );
    f.render_widget(input, chunks[0]);

    if let Some(err) = &state.error {
        let msg = Paragraph::new(err.as_str())
            .alignment(Alignment::Center)
            .style(Style::default().fg(Color::Red));
        f.render_widget(msg, chunks[1]);
    }

    let note = Paragraph::new(vec![
        Line::from(Span::styled(
            "Saving will rename the existing vault file (and its .bak) to the new location.",
            Style::default().fg(Color::DarkGray),
        )),
        Line::from(Span::styled(
            "Cross-filesystem moves are not supported — do those manually.",
            Style::default().fg(Color::DarkGray),
        )),
    ]);
    f.render_widget(note, chunks[2]);
}

fn render_manage_categories(
    f: &mut Frame,
    area: Rect,
    state: &ManageCategoriesState,
    categories: &[String],
) {
    let block = Block::default()
        .borders(Borders::ALL)
        .title(" custom categories ");
    if categories.is_empty() {
        let p = Paragraph::new(vec![
            Line::from(""),
            Line::from(Span::styled(
                "  (no custom categories yet)",
                Style::default().fg(Color::DarkGray),
            )),
            Line::from(""),
            Line::from(Span::styled(
                "  press a to add",
                Style::default().fg(Color::DarkGray),
            )),
        ])
        .block(block);
        f.render_widget(p, area);
    } else {
        let items: Vec<ListItem> = categories
            .iter()
            .map(|c| ListItem::new(format!("  {c}  ")))
            .collect();
        let list = List::new(items)
            .block(block)
            .highlight_style(
                Style::default()
                    .bg(Color::DarkGray)
                    .add_modifier(Modifier::BOLD),
            )
            .highlight_symbol("› ");
        let mut ls = ListState::default();
        ls.select(Some(state.cursor.min(categories.len().saturating_sub(1))));
        f.render_stateful_widget(list, area, &mut ls);
    }

    if let Some(overlay) = &state.overlay {
        render_category_overlay(f, area, overlay);
    }
}

fn render_category_overlay(f: &mut Frame, area: Rect, overlay: &CategoryOverlay) {
    let popup = centered(50, 30, area);
    f.render_widget(Clear, popup);
    match overlay {
        CategoryOverlay::Add { input, error } => {
            let mut body = vec![
                Line::from(""),
                Line::from(Span::styled(
                    format!("  {input}_  "),
                    Style::default()
                        .fg(Color::White)
                        .add_modifier(Modifier::BOLD),
                )),
            ];
            if let Some(err) = error {
                body.push(Line::from(""));
                body.push(Line::from(Span::styled(
                    format!("  {err}"),
                    Style::default().fg(Color::Red),
                )));
            }
            let p = Paragraph::new(body).block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(" new category name ")
                    .border_style(Style::default().fg(Color::Magenta)),
            );
            f.render_widget(p, popup);
        }
        CategoryOverlay::Delete { name } => {
            let body = vec![
                Line::from(""),
                Line::from(Span::raw(format!("delete category \"{name}\"?")))
                    .alignment(Alignment::Center),
                Line::from(""),
                Line::from(Span::styled(
                    "y to confirm, n to cancel",
                    Style::default().fg(Color::Yellow),
                ))
                .alignment(Alignment::Center),
            ];
            let p = Paragraph::new(body).block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(" confirm delete category ")
                    .border_style(Style::default().fg(Color::Red)),
            );
            f.render_widget(p, popup);
        }
    }
}

fn centered(percent_x: u16, percent_y: u16, area: Rect) -> Rect {
    let v = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(area);
    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(v[1])[1]
}
