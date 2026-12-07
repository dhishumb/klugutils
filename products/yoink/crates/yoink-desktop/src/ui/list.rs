use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph},
};
use uuid::Uuid;
use yoink_core::model::{Category, Entry, Vault};

use crate::keys::{self, Scope};

#[derive(Debug, Clone)]
pub enum ListOverlay {
    /// Choose a category before opening the new-entry form.
    Picker {
        selected: usize,
        options: Vec<Category>,
    },
    /// Confirm deleting an entry.
    Delete { id: Uuid, title: String },
    /// Read-only popup showing the entry's fields.
    Detail { id: Uuid },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListMode {
    Normal,
    Search,
}

pub struct ListScreenState {
    pub query: String,
    /// Index into the flat visible-entry list (after filtering, before grouping).
    pub selected_entry: usize,
    pub overlay: Option<ListOverlay>,
    pub status: Option<String>,
    pub mode: ListMode,
}

impl ListScreenState {
    pub fn new() -> Self {
        Self {
            query: String::new(),
            selected_entry: 0,
            overlay: None,
            status: None,
            mode: ListMode::Normal,
        }
    }

    pub fn visible<'a>(&self, vault: &'a Vault) -> Vec<&'a Entry> {
        let mut v: Vec<&'a Entry> = if self.query.is_empty() {
            vault.entries.iter().collect()
        } else {
            vault.find(&self.query)
        };
        v.sort_by(|a, b| {
            category_sort_key(&a.category)
                .cmp(&category_sort_key(&b.category))
                .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
        });
        v
    }

    pub fn selected_entry_ref<'a>(&self, vault: &'a Vault) -> Option<&'a Entry> {
        self.visible(vault).into_iter().nth(self.selected_entry)
    }

    pub fn move_down(&mut self, total: usize) {
        if total > 0 && self.selected_entry + 1 < total {
            self.selected_entry += 1;
        }
    }

    pub fn move_up(&mut self) {
        self.selected_entry = self.selected_entry.saturating_sub(1);
    }

    pub fn clamp_selection(&mut self, total: usize) {
        if total == 0 {
            self.selected_entry = 0;
        } else if self.selected_entry >= total {
            self.selected_entry = total - 1;
        }
    }

    pub fn open_picker(&mut self, options: Vec<Category>) {
        self.overlay = Some(ListOverlay::Picker {
            selected: 0,
            options,
        });
    }

    pub fn open_delete(&mut self, id: Uuid, title: String) {
        self.overlay = Some(ListOverlay::Delete { id, title });
    }

    pub fn open_detail(&mut self, id: Uuid) {
        self.overlay = Some(ListOverlay::Detail { id });
    }

    pub fn close_overlay(&mut self) {
        self.overlay = None;
    }

    /// Which rows of the key table apply now.
    pub fn scope(&self) -> Scope {
        match (&self.overlay, self.mode) {
            (Some(ListOverlay::Picker { .. }), _) => Scope::Picker,
            (Some(ListOverlay::Delete { .. }), _) => Scope::Delete,
            (Some(ListOverlay::Detail { .. }), _) => Scope::Popup,
            (None, ListMode::Normal) => Scope::List,
            (None, ListMode::Search) => Scope::ListSearch,
        }
    }
}

impl Default for ListScreenState {
    fn default() -> Self {
        Self::new()
    }
}

fn category_sort_key(c: &Category) -> (u8, String) {
    match c {
        Category::Login => (0, String::new()),
        Category::CreditCard => (1, String::new()),
        Category::SecureNote => (2, String::new()),
        Category::Custom(n) => (3, n.to_lowercase()),
    }
}

enum Row<'a> {
    Header(String, usize),
    Entry(&'a Entry),
}

fn build_rows<'a>(entries: &[&'a Entry]) -> (Vec<Row<'a>>, Vec<usize>) {
    let mut rows: Vec<Row<'a>> = Vec::new();
    let mut entry_positions: Vec<usize> = Vec::with_capacity(entries.len());
    let mut current_label: Option<String> = None;
    let mut group_count: usize = 0;
    let mut header_idx: Option<usize> = None;

    for e in entries {
        let label = e.category.label().to_string();
        if Some(&label) != current_label.as_ref() {
            if let (Some(idx), Some(prev)) = (header_idx, current_label.as_ref()) {
                rows[idx] = Row::Header(prev.clone(), group_count);
            }
            header_idx = Some(rows.len());
            rows.push(Row::Header(label.clone(), 0));
            current_label = Some(label);
            group_count = 0;
        }
        group_count += 1;
        entry_positions.push(rows.len());
        rows.push(Row::Entry(e));
    }
    if let (Some(idx), Some(prev)) = (header_idx, current_label.as_ref()) {
        rows[idx] = Row::Header(prev.clone(), group_count);
    }
    (rows, entry_positions)
}

pub fn render(f: &mut Frame, area: Rect, vault: &Vault, state: &mut ListScreenState) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .split(area);

    let (search_title, search_border) = match state.mode {
        ListMode::Search => (" search (active — Esc to exit) ", Color::Magenta),
        ListMode::Normal => (" search [press / to edit] ", Color::DarkGray),
    };
    let search = Paragraph::new(state.query.as_str()).block(
        Block::default()
            .borders(Borders::ALL)
            .title(search_title)
            .border_style(Style::default().fg(search_border)),
    );
    f.render_widget(search, chunks[0]);

    let visible = state.visible(vault);
    let visible_count = visible.len();
    state.clamp_selection(visible_count);

    let (rows, entry_positions) = build_rows(&visible);
    let items: Vec<ListItem> = rows
        .iter()
        .map(|r| match r {
            Row::Header(label, count) => ListItem::new(Line::from(vec![
                Span::styled(
                    format!("── {label} "),
                    Style::default()
                        .fg(Color::Magenta)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(format!("({count}) "), Style::default().fg(Color::DarkGray)),
                Span::styled("─".repeat(40), Style::default().fg(Color::DarkGray)),
            ])),
            Row::Entry(e) => {
                let user = e.username.as_deref().unwrap_or("");
                ListItem::new(Line::from(vec![
                    Span::raw("  "),
                    Span::raw(format!("{:<30} ", e.title)),
                    Span::styled(user.to_string(), Style::default().fg(Color::DarkGray)),
                ]))
            }
        })
        .collect();

    let list = List::new(items)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(format!(" entries ({visible_count}) ")),
        )
        .highlight_style(
            Style::default()
                .bg(Color::DarkGray)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("› ");

    let mut ls = ListState::default();
    if let Some(row_idx) = entry_positions.get(state.selected_entry) {
        ls.select(Some(*row_idx));
    } else {
        ls.select(None);
    }
    f.render_stateful_widget(list, chunks[1], &mut ls);

    // The list's own keys, also under a popup (it has its own bar).
    let footer_text = state.status.clone().unwrap_or_else(|| {
        keys::footer(match state.mode {
            ListMode::Normal => Scope::List,
            ListMode::Search => Scope::ListSearch,
        })
    });
    let footer = Paragraph::new(footer_text).style(Style::default().fg(Color::DarkGray));
    f.render_widget(footer, chunks[2]);

    if let Some(overlay) = state.overlay.clone() {
        render_overlay(f, area, &overlay, vault);
    }
}

fn render_overlay(f: &mut Frame, area: Rect, overlay: &ListOverlay, vault: &Vault) {
    match overlay {
        ListOverlay::Picker { selected, options } => {
            let popup = centered(50, 30, area);
            f.render_widget(Clear, popup);
            let lines: Vec<Line> = options
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    let style = if i == *selected {
                        Style::default()
                            .fg(Color::Black)
                            .bg(Color::Magenta)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(Color::White)
                    };
                    Line::from(Span::styled(format!("  {}  ", c.label()), style))
                })
                .collect();
            let block = Block::default()
                .borders(Borders::ALL)
                .title(" new entry — choose category ")
                .border_style(Style::default().fg(Color::Magenta));
            let p = Paragraph::new(lines).block(block);
            f.render_widget(p, popup);
        }
        ListOverlay::Delete { title, .. } => {
            let popup = centered(50, 30, area);
            f.render_widget(Clear, popup);
            let body = vec![
                Line::from(""),
                Line::from(Span::raw(format!("delete \"{title}\"?"))).alignment(Alignment::Center),
                Line::from(""),
                Line::from(Span::styled(
                    "y to confirm, n to cancel",
                    Style::default().fg(Color::Yellow),
                ))
                .alignment(Alignment::Center),
            ];
            let block = Block::default()
                .borders(Borders::ALL)
                .title(" confirm delete ")
                .border_style(Style::default().fg(Color::Red));
            let p = Paragraph::new(body).block(block);
            f.render_widget(p, popup);
        }
        ListOverlay::Detail { id } => {
            let popup = centered(70, 70, area);
            f.render_widget(Clear, popup);
            let entry = vault.get(*id);
            let body = entry.map(detail_lines).unwrap_or_else(|| {
                vec![Line::from(Span::styled(
                    "  entry not found",
                    Style::default().fg(Color::Red),
                ))]
            });
            let title = entry
                .map(|e| format!(" {} — {} ", e.category.label(), e.title))
                .unwrap_or_else(|| " entry ".into());
            let block = Block::default()
                .borders(Borders::ALL)
                .title(title)
                .border_style(Style::default().fg(Color::Magenta));
            let body_p = Paragraph::new(body).block(block);
            f.render_widget(body_p, popup);

            // Help bar at the bottom of the popup.
            let inner_height = popup.height.saturating_sub(2);
            let help_rect = Rect {
                x: popup.x + 1,
                y: popup.y + inner_height,
                width: popup.width.saturating_sub(2),
                height: 1,
            };
            let help = Paragraph::new(keys::footer(Scope::Popup))
                .style(Style::default().fg(Color::DarkGray))
                .alignment(Alignment::Center);
            f.render_widget(help, help_rect);
        }
    }
}

fn detail_lines(e: &Entry) -> Vec<Line<'static>> {
    let mut lines: Vec<Line<'static>> = Vec::new();
    lines.push(Line::from(""));
    lines.push(field_line("title", &e.title, false));
    if let Some(u) = &e.username {
        lines.push(field_line("username", u, false));
    }
    if !e.password.is_empty() {
        let mask = "•".repeat(e.password.chars().count().min(40));
        lines.push(field_line("password", &mask, true));
    }
    if let Some(u) = &e.url {
        lines.push(field_line("url", u, false));
    }
    if let Some(card) = &e.card {
        if let Some(h) = &card.holder {
            lines.push(field_line("cardholder", h, false));
        }
        if let Some(n) = &card.number {
            let mask = mask_card_number(n);
            lines.push(field_line("number", &mask, true));
        }
        if let Some(x) = &card.expiry {
            lines.push(field_line("expiry", x, false));
        }
        if let Some(_c) = &card.cvv {
            lines.push(field_line("cvv", "•••", true));
        }
    }
    if let Some(n) = &e.notes {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "  notes:",
            Style::default().fg(Color::DarkGray),
        )));
        for chunk in n.split('\n') {
            lines.push(Line::from(format!("    {chunk}")));
        }
    }
    if !e.tags.is_empty() {
        lines.push(Line::from(""));
        lines.push(Line::from(vec![
            Span::styled("  tags: ", Style::default().fg(Color::DarkGray)),
            Span::raw(e.tags.join(", ")),
        ]));
    }
    lines
}

fn field_line(label: &str, value: &str, secret: bool) -> Line<'static> {
    let value_style = if secret {
        Style::default().fg(Color::Yellow)
    } else {
        Style::default().fg(Color::White)
    };
    Line::from(vec![
        Span::styled(
            format!("  {label:<11} "),
            Style::default().fg(Color::DarkGray),
        ),
        Span::styled(value.to_string(), value_style),
    ])
}

fn mask_card_number(n: &str) -> String {
    let digit_count = n.chars().filter(|c| c.is_ascii_digit()).count();
    match digit_count {
        0 => String::new(),
        15 => "••• •••••• •••••".into(), // amex 4-6-5
        16 => "•••• •••• •••• ••••".into(),
        other => "•".repeat(other),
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
