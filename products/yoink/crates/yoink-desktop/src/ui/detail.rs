use chrono::Utc;
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};
use uuid::Uuid;
use yoink_core::model::{CardFields, Category, Entry};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    View,
    Edit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditMode {
    Insert,
    Normal,
}

#[derive(Debug, Clone)]
pub struct FormField {
    pub label: &'static str,
    pub value: String,
    pub secret: bool,
    pub reveal: bool,
}

#[derive(Debug, Clone)]
pub struct DetailState {
    pub mode: Mode,
    pub edit_mode: EditMode,
    pub category: Category,
    pub original_id: Option<Uuid>,
    pub fields: Vec<FormField>,
    pub cursor: usize,
    pub status: Option<String>,
}

impl DetailState {
    pub fn for_view(entry: &Entry) -> Self {
        let fields = fields_for(entry);
        Self {
            mode: Mode::View,
            edit_mode: EditMode::Insert,
            category: entry.category.clone(),
            original_id: Some(entry.id),
            fields,
            cursor: 0,
            status: None,
        }
    }

    pub fn for_edit(entry: &Entry) -> Self {
        let mut s = Self::for_view(entry);
        s.mode = Mode::Edit;
        s.edit_mode = EditMode::Insert;
        s
    }

    pub fn for_new(category: Category) -> Self {
        let fields = fields_for_category(&category);
        Self {
            mode: Mode::Edit,
            edit_mode: EditMode::Insert,
            category,
            original_id: None,
            fields,
            cursor: 0,
            status: None,
        }
    }

    /// Which rows of the key table apply now.
    pub fn scope(&self) -> crate::keys::Scope {
        use crate::keys::Scope;
        match (self.mode, self.edit_mode) {
            (Mode::View, _) => Scope::View,
            (Mode::Edit, EditMode::Insert) => Scope::Insert,
            (Mode::Edit, EditMode::Normal) => Scope::Normal,
        }
    }

    pub fn move_down(&mut self) {
        if self.cursor + 1 < self.fields.len() {
            self.cursor += 1;
        }
    }

    pub fn move_up(&mut self) {
        if self.cursor > 0 {
            self.cursor -= 1;
        }
    }

    pub fn current_value(&self) -> Option<&str> {
        self.fields.get(self.cursor).map(|f| f.value.as_str())
    }

    pub fn current_is_secret(&self) -> bool {
        self.fields.get(self.cursor).is_some_and(|f| f.secret)
    }

    pub fn toggle_reveal(&mut self) {
        if let Some(f) = self.fields.get_mut(self.cursor)
            && f.secret
        {
            f.reveal = !f.reveal;
        }
    }

    pub fn push_char(&mut self, c: char) {
        if let Some(f) = self.fields.get_mut(self.cursor) {
            f.value.push(c);
        }
    }

    pub fn pop_char(&mut self) {
        if let Some(f) = self.fields.get_mut(self.cursor) {
            f.value.pop();
        }
    }

    pub fn set_current(&mut self, v: String) {
        if let Some(f) = self.fields.get_mut(self.cursor) {
            f.value = v;
        }
    }

    pub fn to_entry(&self) -> Entry {
        let mut e = Entry::new(self.category.clone(), "");
        if let Some(id) = self.original_id {
            e.id = id;
        }
        e.updated_at = Utc::now();
        apply_fields(&mut e, &self.fields);
        e
    }
}

fn fields_for(entry: &Entry) -> Vec<FormField> {
    let mut f = fields_for_category(&entry.category);
    write_into_fields(&mut f, entry);
    f
}

fn fields_for_category(category: &Category) -> Vec<FormField> {
    let mut f = vec![FormField {
        label: "title",
        value: String::new(),
        secret: false,
        reveal: false,
    }];
    match category {
        Category::CreditCard => {
            f.push(FormField {
                label: "cardholder",
                value: String::new(),
                secret: false,
                reveal: false,
            });
            f.push(FormField {
                label: "number",
                value: String::new(),
                secret: true,
                reveal: false,
            });
            f.push(FormField {
                label: "expiry",
                value: String::new(),
                secret: false,
                reveal: false,
            });
            f.push(FormField {
                label: "cvv",
                value: String::new(),
                secret: true,
                reveal: false,
            });
            f.push(FormField {
                label: "notes",
                value: String::new(),
                secret: false,
                reveal: false,
            });
            f.push(FormField {
                label: "tags (csv)",
                value: String::new(),
                secret: false,
                reveal: false,
            });
        }
        Category::SecureNote => {
            f.push(FormField {
                label: "notes",
                value: String::new(),
                secret: false,
                reveal: false,
            });
            f.push(FormField {
                label: "tags (csv)",
                value: String::new(),
                secret: false,
                reveal: false,
            });
        }
        _ => {
            f.push(FormField {
                label: "username",
                value: String::new(),
                secret: false,
                reveal: false,
            });
            f.push(FormField {
                label: "password",
                value: String::new(),
                secret: true,
                reveal: false,
            });
            f.push(FormField {
                label: "url",
                value: String::new(),
                secret: false,
                reveal: false,
            });
            f.push(FormField {
                label: "notes",
                value: String::new(),
                secret: false,
                reveal: false,
            });
            f.push(FormField {
                label: "tags (csv)",
                value: String::new(),
                secret: false,
                reveal: false,
            });
        }
    }
    f
}

fn write_into_fields(fields: &mut [FormField], entry: &Entry) {
    let opt = |s: &Option<String>| s.clone().unwrap_or_default();
    for f in fields.iter_mut() {
        f.value = match f.label {
            "title" => entry.title.clone(),
            "username" => opt(&entry.username),
            "password" => entry.password.clone(),
            "url" => opt(&entry.url),
            "notes" => opt(&entry.notes),
            "tags (csv)" => entry.tags.join(", "),
            "cardholder" => entry
                .card
                .as_ref()
                .and_then(|c| c.holder.clone())
                .unwrap_or_default(),
            "number" => entry
                .card
                .as_ref()
                .and_then(|c| c.number.clone())
                .unwrap_or_default(),
            "expiry" => entry
                .card
                .as_ref()
                .and_then(|c| c.expiry.clone())
                .unwrap_or_default(),
            "cvv" => entry
                .card
                .as_ref()
                .and_then(|c| c.cvv.clone())
                .unwrap_or_default(),
            _ => String::new(),
        };
    }
}

fn apply_fields(entry: &mut Entry, fields: &[FormField]) {
    let to_opt = |s: &str| {
        if s.is_empty() {
            None
        } else {
            Some(s.to_string())
        }
    };
    let mut card = CardFields::default();
    let mut has_card = false;
    for f in fields {
        match f.label {
            "title" => entry.title = f.value.clone(),
            "username" => entry.username = to_opt(&f.value),
            "password" => entry.password = f.value.clone(),
            "url" => entry.url = to_opt(&f.value),
            "notes" => entry.notes = to_opt(&f.value),
            "tags (csv)" => {
                entry.tags = f
                    .value
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
            }
            "cardholder" => {
                card.holder = to_opt(&f.value);
                has_card = true;
            }
            "number" => {
                card.number = to_opt(&f.value);
                has_card = true;
            }
            "expiry" => {
                card.expiry = to_opt(&f.value);
                has_card = true;
            }
            "cvv" => {
                card.cvv = to_opt(&f.value);
                has_card = true;
            }
            _ => {}
        }
    }
    if has_card {
        entry.card = Some(card);
    }
}

pub fn render(f: &mut Frame, area: Rect, state: &DetailState) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .split(area);

    let (mode_label, mode_color) = match (state.mode, state.edit_mode) {
        (Mode::View, _) => ("VIEW", Color::Yellow),
        (Mode::Edit, EditMode::Insert) => ("INSERT", Color::Green),
        (Mode::Edit, EditMode::Normal) => ("NORMAL", Color::Cyan),
    };
    let header = Paragraph::new(Line::from(vec![
        Span::styled(
            format!(" {} ", state.category.label()),
            Style::default()
                .bg(Color::Magenta)
                .fg(Color::Black)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
        Span::styled(
            mode_label,
            Style::default().fg(mode_color).add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
        Span::styled(
            state
                .original_id
                .map(|id| id.to_string())
                .unwrap_or_else(|| "(new)".into()),
            Style::default().fg(Color::DarkGray),
        ),
    ]));
    f.render_widget(header, chunks[0]);

    let constraints: Vec<Constraint> = state.fields.iter().map(|_| Constraint::Length(3)).collect();
    let field_chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints(constraints)
        .split(chunks[1]);

    for (i, fld) in state.fields.iter().enumerate() {
        let focused = i == state.cursor;
        let display = if fld.secret && !fld.reveal {
            "•".repeat(fld.value.chars().count())
        } else {
            fld.value.clone()
        };
        let title = if fld.secret {
            format!(
                " {} {} ",
                fld.label,
                if fld.reveal { "(visible)" } else { "(hidden)" }
            )
        } else {
            format!(" {} ", fld.label)
        };
        let border_style = if focused {
            Style::default().fg(Color::Magenta)
        } else {
            Style::default().fg(Color::DarkGray)
        };
        let para = Paragraph::new(display).block(
            Block::default()
                .borders(Borders::ALL)
                .title(title)
                .border_style(border_style),
        );
        if i < field_chunks.len() {
            f.render_widget(para, field_chunks[i]);
        }
    }

    let help_line = state
        .status
        .clone()
        .unwrap_or_else(|| crate::keys::footer(state.scope()));
    let footer = Paragraph::new(help_line).style(Style::default().fg(Color::DarkGray));
    f.render_widget(footer, chunks[2]);
}
