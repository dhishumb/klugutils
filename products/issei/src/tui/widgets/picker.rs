//! A multi-select list dialog: `Space` toggles, `a` all/none, Enter
//! posts the chosen indices, Esc posts `None`. (issei addition.)

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, List, ListItem, ListState, Padding},
};

use crate::tui::{
    app::{KeyOutcome, View},
    event::UiSender,
    overlay,
    theme::Theme,
};

/// What a picker posts when it closes.
type OnDone<M> = Box<dyn FnOnce(Option<Vec<usize>>) -> Option<M>>;

pub struct Picker<M> {
    title: String,
    items: Vec<String>,
    checked: Vec<bool>,
    cursor: usize,
    tx: UiSender<M>,
    on_done: Option<OnDone<M>>,
    /// One choice: Enter posts the row under the cursor.
    single: bool,
}

impl<M: 'static> Picker<M> {
    pub fn new(
        title: impl Into<String>,
        items: Vec<String>,
        checked: Vec<bool>,
        tx: UiSender<M>,
        on_done: impl FnOnce(Option<Vec<usize>>) -> Option<M> + 'static,
    ) -> Self {
        let n = items.len();
        let mut checked = checked;
        checked.resize(n, false);
        Self {
            title: title.into(),
            items,
            checked,
            cursor: 0,
            tx,
            on_done: Some(Box::new(on_done)),
            single: false,
        }
    }

    /// One choice instead of a checklist: Enter (or Space) posts the
    /// row under the cursor as the only index.
    pub fn single(mut self) -> Self {
        self.single = true;
        self
    }

    fn finish(&mut self, value: Option<Vec<usize>>) -> KeyOutcome<M> {
        if let Some(f) = self.on_done.take()
            && let Some(m) = f(value)
        {
            self.tx.app(m);
        }
        KeyOutcome::Close
    }
}

impl<M: 'static> View<M> for Picker<M> {
    fn title(&self) -> &str {
        &self.title
    }

    fn captures_input(&self) -> bool {
        true
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        if self.single {
            return vec![("j/k", "move"), ("Enter", "choose"), ("Esc", "cancel")];
        }
        vec![
            ("Space", "toggle"),
            ("a", "all/none"),
            ("Enter", "ok"),
            ("Esc", "cancel"),
        ]
    }

    fn render(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let w = (area.width * 3 / 4).clamp(30.min(area.width), 90);
        let h = (self.items.len() as u16 + 4).min(area.height);
        let rect = overlay::centered(area, w, h);
        overlay::clear(f, rect, theme);
        let block = Block::bordered()
            .title(Span::styled(
                format!(" {} ", self.title),
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ))
            .border_style(Style::default().fg(theme.accent))
            .padding(Padding::horizontal(1));
        let items: Vec<ListItem> = self
            .items
            .iter()
            .zip(&self.checked)
            .map(|(label, on)| {
                if self.single {
                    return ListItem::new(Line::from(Span::raw(label.clone())));
                }
                ListItem::new(Line::from(vec![
                    Span::styled(
                        if *on { "[x] " } else { "[ ] " },
                        Style::default().fg(if *on { theme.ok } else { theme.muted }),
                    ),
                    Span::raw(label.clone()),
                ]))
            })
            .collect();
        let mut state = ListState::default().with_selected(Some(self.cursor));
        f.render_stateful_widget(
            List::new(items)
                .block(block)
                .highlight_style(Style::default().bg(theme.selection)),
            rect,
            &mut state,
        );
    }

    fn on_key(&mut self, key: KeyEvent) -> KeyOutcome<M> {
        let n = self.items.len();
        match key.code {
            KeyCode::Enter | KeyCode::Char(' ') if self.single && n > 0 => {
                let at = self.cursor;
                self.finish(Some(vec![at]))
            }
            KeyCode::Enter => {
                let picked = (0..n).filter(|i| self.checked[*i]).collect();
                self.finish(Some(picked))
            }
            KeyCode::Esc => self.finish(None),
            KeyCode::Char(' ') if n > 0 => {
                self.checked[self.cursor] = !self.checked[self.cursor];
                KeyOutcome::Consumed
            }
            KeyCode::Char('a') => {
                let all = self.checked.iter().all(|c| *c);
                self.checked.iter_mut().for_each(|c| *c = !all);
                KeyOutcome::Consumed
            }
            KeyCode::Char('j') | KeyCode::Down if n > 0 => {
                self.cursor = (self.cursor + 1).min(n - 1);
                KeyOutcome::Consumed
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.cursor = self.cursor.saturating_sub(1);
                KeyOutcome::Consumed
            }
            KeyCode::Char('g') | KeyCode::Home => {
                self.cursor = 0;
                KeyOutcome::Consumed
            }
            KeyCode::Char('G') | KeyCode::End => {
                self.cursor = n.saturating_sub(1);
                KeyOutcome::Consumed
            }
            KeyCode::Char('J') | KeyCode::PageDown => {
                self.cursor = (self.cursor + 10).min(n.saturating_sub(1));
                KeyOutcome::Consumed
            }
            KeyCode::Char('K') | KeyCode::PageUp => {
                self.cursor = self.cursor.saturating_sub(10);
                KeyOutcome::Consumed
            }
            _ => KeyOutcome::Consumed,
        }
    }
}
