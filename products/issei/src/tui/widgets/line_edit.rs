//! A single-line text field: cursor movement, insert, delete, paste.
//! (issei addition: the vendored shell has no text input.)

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    Frame,
    layout::Rect,
    style::Style,
    text::{Line, Span},
    widgets::Paragraph,
};

use crate::tui::text;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LineEdit {
    text: String,
    /// In chars.
    cursor: usize,
    /// Show `*` instead of the text (secret values).
    pub masked: bool,
}

impl LineEdit {
    pub fn new(initial: impl Into<String>) -> Self {
        let text = initial.into();
        let cursor = text.chars().count();
        Self {
            text,
            cursor,
            masked: false,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn into_text(self) -> String {
        self.text
    }

    pub fn set_text(&mut self, s: impl Into<String>) {
        self.text = s.into();
        self.cursor = self.text.chars().count();
    }

    fn byte_at(&self, chars: usize) -> usize {
        self.text
            .char_indices()
            .nth(chars)
            .map(|(i, _)| i)
            .unwrap_or(self.text.len())
    }

    pub fn insert(&mut self, s: &str) {
        let at = self.byte_at(self.cursor);
        self.text.insert_str(at, s);
        self.cursor += s.chars().count();
    }

    /// Handle a key; `true` = used. Plain characters are inserted even
    /// with Shift; Ctrl/Alt chords are not ours (except the usual
    /// Ctrl-A / Ctrl-E / Ctrl-U / Ctrl-W line editing).
    pub fn on_key(&mut self, key: KeyEvent) -> bool {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Char(c) if !ctrl && !key.modifiers.contains(KeyModifiers::ALT) => {
                self.insert(&c.to_string());
            }
            KeyCode::Char('a') if ctrl => self.cursor = 0,
            KeyCode::Char('e') if ctrl => self.cursor = self.text.chars().count(),
            KeyCode::Char('u') if ctrl => {
                let at = self.byte_at(self.cursor);
                self.text.drain(..at);
                self.cursor = 0;
            }
            KeyCode::Char('w') if ctrl => {
                let at = self.byte_at(self.cursor);
                let head = &self.text[..at];
                let trimmed = head.trim_end();
                let cut = trimmed
                    .rfind(char::is_whitespace)
                    .map(|i| i + 1)
                    .unwrap_or(0);
                let removed = self.text[cut..at].chars().count();
                self.text.replace_range(cut..at, "");
                self.cursor -= removed;
            }
            KeyCode::Backspace => {
                if self.cursor > 0 {
                    let from = self.byte_at(self.cursor - 1);
                    let to = self.byte_at(self.cursor);
                    self.text.replace_range(from..to, "");
                    self.cursor -= 1;
                }
            }
            KeyCode::Delete => {
                if self.cursor < self.text.chars().count() {
                    let from = self.byte_at(self.cursor);
                    let to = self.byte_at(self.cursor + 1);
                    self.text.replace_range(from..to, "");
                }
            }
            KeyCode::Left => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Right => self.cursor = (self.cursor + 1).min(self.text.chars().count()),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = self.text.chars().count(),
            _ => return false,
        }
        true
    }

    /// Draw into `area` (one row) with `style`, scrolled so the cursor is
    /// visible, and place the terminal cursor.
    pub fn render(&self, f: &mut Frame, area: Rect, style: Style) {
        let shown: String = if self.masked {
            "*".repeat(self.text.chars().count())
        } else {
            self.text.clone()
        };
        let width = area.width as usize;
        let before: String = shown.chars().take(self.cursor).collect();
        let cursor_col = text::width(&before);
        // Scroll by whole chars until the cursor fits.
        let mut skip = 0;
        let mut skipped_w = 0;
        let mut chars = shown.chars();
        while cursor_col - skipped_w >= width.max(1) {
            match chars.next() {
                Some(c) => {
                    skip += 1;
                    skipped_w += text::width(&c.to_string());
                }
                None => break,
            }
        }
        let visible: String = shown.chars().skip(skip).collect();
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(visible, style))).style(style),
            area,
        );
        let x = area.x + (cursor_col - skipped_w).min(width.saturating_sub(1)) as u16;
        f.set_cursor_position((x, area.y));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    #[test]
    fn editing() {
        let mut e = LineEdit::new("héllo");
        assert_eq!(e.cursor, 5);
        e.on_key(key(KeyCode::Backspace));
        e.on_key(key(KeyCode::Home));
        e.on_key(key(KeyCode::Char('>')));
        assert_eq!(e.text(), ">héll");
        e.on_key(key(KeyCode::Right));
        e.on_key(key(KeyCode::Delete));
        assert_eq!(e.text(), ">hll");
        e.on_key(key(KeyCode::End));
        e.insert(" wörld");
        assert_eq!(e.text(), ">hll wörld");
        e.on_key(ctrl('w'));
        assert_eq!(e.text(), ">hll ");
        e.on_key(ctrl('u'));
        assert_eq!(e.text(), "");
        assert!(!e.on_key(key(KeyCode::F(1))));
    }
}
