//! The Editor's location pickers: LSP references, document / workspace
//! symbols and the diagnostics list. One overlay type, filled from a
//! worker answer the tab drains in `Tab::poll` (never in `render`).
//!
//! Typing filters (a case-insensitive subsequence match on the label and
//! the detail), `Up` / `Down` / `PgUp` / `PgDn` move, `Enter` jumps (and
//! records the jump), `Esc` closes. ASCII only.

use std::path::PathBuf;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph},
};

/// One row a picker offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PickItem {
    /// The main text (a symbol, a diagnostic message, a line of code).
    pub label: String,
    /// Dim text after it (`path:line`, a symbol kind).
    pub detail: String,
    pub path: PathBuf,
    /// 0-based row / char column.
    pub line: usize,
    pub col: usize,
}

/// What a key did.
#[derive(Debug, PartialEq, Eq)]
pub enum PickOutcome {
    Consumed,
    Close,
    Jump(PickItem),
}

/// A filterable list of locations.
#[derive(Clone, Debug)]
pub struct Picker {
    pub title: String,
    pub items: Vec<PickItem>,
    pub query: String,
    pub selected: usize,
    filtered: Vec<usize>,
    /// Rows drawn dim (`items` indexes): the workspace list's rows that
    /// are not the open debug set's.
    dimmed: Vec<bool>,
    /// What `Enter` does, in the footer (`jump`, `switch`).
    verb: &'static str,
}

/// `query` as a case-insensitive subsequence of `hay`.
fn subsequence(query: &str, hay: &str) -> bool {
    let mut it = hay.chars().flat_map(char::to_lowercase);
    query
        .chars()
        .flat_map(char::to_lowercase)
        .all(|q| it.any(|h| h == q))
}

impl Picker {
    /// A picker titled `title` over `items`.
    #[must_use]
    pub fn new(title: impl Into<String>, items: Vec<PickItem>) -> Self {
        let mut p = Self {
            title: title.into(),
            items,
            query: String::new(),
            selected: 0,
            filtered: Vec::new(),
            dimmed: Vec::new(),
            verb: "jump",
        };
        p.refilter();
        p
    }

    /// The footer's word for `Enter` (default `jump`).
    #[must_use]
    pub fn with_verb(mut self, verb: &'static str) -> Self {
        self.verb = verb;
        self
    }

    /// Draw the rows at `rows` (indexes into `items`) dim.
    #[must_use]
    pub fn with_dimmed(mut self, rows: impl IntoIterator<Item = usize>) -> Self {
        self.dimmed = vec![false; self.items.len()];
        for i in rows {
            if let Some(d) = self.dimmed.get_mut(i) {
                *d = true;
            }
        }
        self
    }

    /// Is row `i` of `items` drawn dim?
    #[must_use]
    pub fn is_dimmed(&self, i: usize) -> bool {
        self.dimmed.get(i).copied().unwrap_or(false)
    }

    fn refilter(&mut self) {
        self.filtered = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, it)| {
                self.query.is_empty()
                    || subsequence(&self.query, &format!("{} {}", it.label, it.detail))
            })
            .map(|(i, _)| i)
            .collect();
        if self.selected >= self.filtered.len() {
            self.selected = self.filtered.len().saturating_sub(1);
        }
    }

    /// The rows shown, after the filter.
    #[cfg(test)]
    #[must_use]
    pub fn visible(&self) -> Vec<&PickItem> {
        self.filtered.iter().map(|&i| &self.items[i]).collect()
    }

    /// The selected row.
    #[must_use]
    pub fn current(&self) -> Option<&PickItem> {
        self.filtered.get(self.selected).map(|&i| &self.items[i])
    }

    fn step(&mut self, d: isize) {
        let n = self.filtered.len();
        if n == 0 {
            return;
        }
        self.selected = (self.selected as isize + d).clamp(0, n as isize - 1) as usize;
    }

    /// The key state machine.
    pub fn handle_key(&mut self, key: &KeyEvent) -> PickOutcome {
        match key.code {
            KeyCode::Esc => return PickOutcome::Close,
            KeyCode::Enter => {
                return match self.current() {
                    Some(it) => PickOutcome::Jump(it.clone()),
                    None => PickOutcome::Consumed,
                };
            }
            KeyCode::Up => self.step(-1),
            KeyCode::Down => self.step(1),
            KeyCode::PageUp => self.step(-10),
            KeyCode::PageDown => self.step(10),
            KeyCode::Home => self.selected = 0,
            KeyCode::End => self.selected = self.filtered.len().saturating_sub(1),
            KeyCode::Backspace => {
                if self.query.pop().is_some() {
                    self.refilter();
                }
            }
            KeyCode::Char(_)
                if key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {}
            KeyCode::Char(c) => {
                self.query.push(c);
                self.selected = 0;
                self.refilter();
            }
            _ => {}
        }
        PickOutcome::Consumed
    }

    /// Draw centred over `area`.
    pub fn render(&self, frame: &mut Frame, area: Rect) {
        let w = (area.width * 4 / 5).max(30).min(area.width);
        let h = (area.height * 7 / 10).max(8).min(area.height);
        let r = Rect::new(
            area.x + (area.width - w) / 2,
            area.y + (area.height - h) / 2,
            w,
            h,
        );
        kludge_tab_api::overlay::clear(frame, r);
        let shown = self.filtered.len();
        let title = format!(" {} ({shown}/{}) ", self.title, self.items.len());
        let block = Block::default()
            .borders(Borders::ALL)
            .title(Span::styled(title, Style::default().fg(Color::LightCyan)))
            .border_style(Style::default().fg(Color::DarkGray));
        let inner = block.inner(r);
        frame.render_widget(block, r);
        let rows = Layout::vertical([
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(1),
        ])
        .split(inner);
        let q = Line::from(vec![
            Span::styled("> ", Style::default().fg(Color::DarkGray)),
            Span::raw(self.query.clone()),
        ]);
        let qw = q.width() as u16;
        frame.render_widget(Paragraph::new(q), rows[0]);
        kludge_tab_api::place_cursor(frame, rows[0], rows[0].x + qw, rows[0].y);
        let width = rows[1].width as usize;
        let items: Vec<ListItem> = self
            .filtered
            .iter()
            .map(|&i| {
                let it = &self.items[i];
                let label = ascii_clip(&it.label, width.saturating_sub(2));
                let room = width.saturating_sub(label.chars().count() + 3);
                let detail = ascii_clip(&it.detail, room);
                let label_style = if self.is_dimmed(i) {
                    Style::default().fg(Color::DarkGray)
                } else {
                    Style::default()
                };
                ListItem::new(Line::from(vec![
                    Span::styled(label, label_style),
                    Span::raw("  "),
                    Span::styled(detail, Style::default().fg(Color::DarkGray)),
                ]))
            })
            .collect();
        let empty = items.is_empty();
        let list = List::new(items)
            .highlight_style(Style::default().add_modifier(Modifier::REVERSED))
            .highlight_symbol("> ");
        let mut st = ListState::default();
        if !empty {
            st.select(Some(self.selected));
        }
        frame.render_stateful_widget(list, rows[1], &mut st);
        if empty {
            frame.render_widget(
                Paragraph::new(Span::styled(
                    "no matches",
                    Style::default().fg(Color::DarkGray),
                )),
                rows[1],
            );
        }
        frame.render_widget(
            Paragraph::new(Span::styled(
                format!("type filter  Up/Down move  Enter {}  Esc close", self.verb),
                Style::default().fg(Color::DarkGray),
            )),
            rows[2],
        );
    }
}

/// `s` with non-ASCII replaced by `?` and cut to `max` chars (`...`).
#[must_use]
pub fn ascii_clip(s: &str, max: usize) -> String {
    let flat: String = s
        .chars()
        .map(|c| {
            if c.is_ascii() && !c.is_ascii_control() {
                c
            } else if c == '\t' {
                ' '
            } else {
                '?'
            }
        })
        .collect();
    if flat.chars().count() <= max {
        return flat;
    }
    if max <= 3 {
        return flat.chars().take(max).collect();
    }
    let mut out: String = flat.chars().take(max - 3).collect();
    out.push_str("...");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(label: &str, line: usize) -> PickItem {
        PickItem {
            label: label.into(),
            detail: format!("a.rs:{}", line + 1),
            path: PathBuf::from("/x/a.rs"),
            line,
            col: 0,
        }
    }

    fn k(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    #[test]
    fn filter_move_and_jump() {
        let mut p = Picker::new(
            "symbols",
            vec![item("main", 0), item("helper", 4), item("make_x", 9)],
        );
        assert_eq!(p.visible().len(), 3);
        p.handle_key(&k(KeyCode::Char('m')));
        p.handle_key(&k(KeyCode::Char('x')));
        assert_eq!(p.visible().len(), 1);
        assert_eq!(
            p.handle_key(&k(KeyCode::Enter)),
            PickOutcome::Jump(item("make_x", 9))
        );
        p.handle_key(&k(KeyCode::Backspace));
        p.handle_key(&k(KeyCode::Backspace));
        p.handle_key(&k(KeyCode::Down));
        assert_eq!(p.current().map(|i| i.line), Some(4));
        assert_eq!(p.handle_key(&k(KeyCode::Esc)), PickOutcome::Close);
    }

    #[test]
    fn clips_to_ascii() {
        assert_eq!(ascii_clip("caf\u{e9} au lait", 8), "caf? ...");
    }
}
