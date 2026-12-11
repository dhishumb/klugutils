//! A one-line input dialog, pushed as an overlay. Enter posts the text,
//! Esc posts `None`; either closes it. (issei addition.)

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Padding, Paragraph},
};

use super::LineEdit;
use crate::tui::{
    app::{KeyOutcome, View},
    event::UiSender,
    keys::{Key, TYPE, Table, k, quiet},
    overlay,
    theme::Theme,
};

/// What a prompt posts when it closes.
type OnDone<M> = Box<dyn FnOnce(Option<String>) -> Option<M>>;

pub struct Prompt<M> {
    title: String,
    hint: String,
    edit: LineEdit,
    tx: UiSender<M>,
    on_done: Option<OnDone<M>>,
}

const ROWS: &[Key] = &[
    k(
        TYPE,
        "text",
        "type the answer (Left / Right / Home / End move in it)",
    ),
    quiet("Backspace", "delete the character before the cursor"),
    k("Enter", "ok", "use the answer"),
    k("Esc", "cancel", "cancel: nothing changes"),
];

/// A question's keys (issei addition).
pub static KEYS: Table = Table {
    here: "popup › prompt",
    parts: &[ROWS],
};

impl<M: 'static> Prompt<M> {
    /// `on_done(Some(text))` on Enter, `on_done(None)` on Esc; what it
    /// returns is posted on the bus.
    pub fn new(
        title: impl Into<String>,
        initial: impl Into<String>,
        tx: UiSender<M>,
        on_done: impl FnOnce(Option<String>) -> Option<M> + 'static,
    ) -> Self {
        Self {
            title: title.into(),
            hint: String::new(),
            edit: LineEdit::new(initial),
            tx,
            on_done: Some(Box::new(on_done)),
        }
    }

    /// A line of help under the field.
    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = hint.into();
        self
    }

    pub fn masked(mut self, masked: bool) -> Self {
        self.edit.masked = masked;
        self
    }

    fn finish(&mut self, value: Option<String>) -> KeyOutcome<M> {
        if let Some(f) = self.on_done.take()
            && let Some(m) = f(value)
        {
            self.tx.app(m);
        }
        KeyOutcome::Close
    }
}

impl<M: 'static> View<M> for Prompt<M> {
    fn title(&self) -> &str {
        &self.title
    }

    fn captures_input(&self) -> bool {
        true
    }

    fn keys(&self) -> &'static Table {
        &KEYS
    }

    fn render(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let w = (area.width * 3 / 4).clamp(30.min(area.width), 100);
        let h = if self.hint.is_empty() { 5 } else { 6 };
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
        let inner = block.inner(rect);
        f.render_widget(block, rect);
        if inner.height == 0 {
            return;
        }
        let field = Rect::new(inner.x, inner.y + 1.min(inner.height - 1), inner.width, 1);
        self.edit.render(f, field, Style::default().fg(theme.fg));
        if !self.hint.is_empty() && inner.height >= 4 {
            f.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    self.hint.clone(),
                    Style::default().fg(theme.muted),
                ))),
                Rect::new(inner.x, inner.y + 3, inner.width, 1),
            );
        }
    }

    fn on_key(&mut self, key: KeyEvent) -> KeyOutcome<M> {
        match key.code {
            KeyCode::Enter => self.finish(Some(self.edit.text().to_string())),
            KeyCode::Esc => self.finish(None),
            _ => {
                self.edit.on_key(key);
                KeyOutcome::Consumed
            }
        }
    }

    fn on_paste(&mut self, s: &str) -> bool {
        self.edit.insert(&s.replace(['\n', '\r'], " "));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::event::{EventBus, UiEvent};
    use crossterm::event::KeyModifiers;

    #[test]
    fn enter_posts_text_and_closes() {
        let bus: EventBus<String> = EventBus::new();
        let mut p = Prompt::new("path", "/a", bus.sender(), |v| {
            v.map(|s| format!("got {s}"))
        });
        p.on_key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE));
        let out = p.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(matches!(out, KeyOutcome::Close));
        match bus.rx.try_recv().unwrap() {
            UiEvent::App(m) => assert_eq!(m, "got /ab"),
            _ => panic!(),
        }
        // Esc after Enter posts nothing more.
        let mut p = Prompt::new("x", "", bus.sender(), |v: Option<String>| v);
        p.on_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(bus.rx.try_recv().is_err());
    }
}
