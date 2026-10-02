//! A compact form popup: one or more single-line fields in a box
//! `fields + 3` rows tall (borders and a hint line), centred.
//!
//! ```text
//! +- add property under [editor] --------------------+
//! | key   [tab_width                               ] |
//! | value [4                                       ] |
//! |  Enter add   Tab next field   Esc cancel         |
//! +--------------------------------------------------+
//! ```
//!
//! Typing inserts at the cursor (like vim's insert mode, with no normal
//! mode to fall into); `Left` / `Right` / `Home` / `End` move,
//! `Backspace` / `Delete` erase, `Tab` / `S-Tab` (and `Down` / `Up`)
//! change field, `Enter` submits, `Esc` cancels. A paste goes into the
//! focused field (its first line). The host owns what submitting means.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};

/// One single-line field.
#[derive(Clone, Debug)]
pub struct FormField {
    pub label: String,
    pub text: String,
    /// Cursor position in chars.
    cursor: usize,
    /// Always drawn as `*`s.
    pub masked: bool,
}

impl FormField {
    fn new(label: &str, text: &str) -> Self {
        Self {
            label: label.to_string(),
            text: text.to_string(),
            cursor: text.chars().count(),
            masked: false,
        }
    }

    fn byte_at(&self, char_idx: usize) -> usize {
        self.text
            .char_indices()
            .nth(char_idx)
            .map_or(self.text.len(), |(b, _)| b)
    }

    fn insert(&mut self, s: &str) {
        let at = self.byte_at(self.cursor);
        self.text.insert_str(at, s);
        self.cursor += s.chars().count();
    }
}

/// What a key did to the form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormOutcome {
    /// Still open.
    Continue,
    /// `Enter`: the host reads the fields and closes (or keeps) it.
    Submit,
    /// `Esc`: close, change nothing.
    Cancel,
}

/// `(key_field, value_field, rule)` for [`Form::mask_rule`].
pub type MaskRule = (usize, usize, fn(&str) -> bool);

/// The form: a title, fields, the focused one.
#[derive(Clone, Debug)]
pub struct Form {
    pub title: String,
    pub fields: Vec<FormField>,
    pub focus: usize,
    /// The hint's verb for `Enter` (`add`, `set`, `create`, ...).
    pub submit: &'static str,
    /// `(key_field, value_field, rule)`: draw `value_field` as `*`s
    /// while `rule(key_field's text)` holds (a secret-looking key).
    pub mask_rule: Option<MaskRule>,
}

impl Form {
    /// An empty form; add fields with [`Form::field`].
    pub fn new(title: impl Into<String>, submit: &'static str) -> Self {
        Self {
            title: title.into(),
            fields: Vec::new(),
            focus: 0,
            submit,
            mask_rule: None,
        }
    }

    /// Add a field prefilled with `text`, cursor at its end.
    pub fn field(mut self, label: &str, text: &str) -> Self {
        self.fields.push(FormField::new(label, text));
        self
    }

    /// Add a field that is always drawn as `*`s.
    pub fn masked_field(mut self, label: &str, text: &str) -> Self {
        let mut f = FormField::new(label, text);
        f.masked = true;
        self.fields.push(f);
        self
    }

    /// Mask `value` while `rule(fields[key].text)` holds.
    pub fn mask_when(mut self, key: usize, value: usize, rule: fn(&str) -> bool) -> Self {
        self.mask_rule = Some((key, value, rule));
        self
    }

    /// Start with field `i` focused.
    pub fn focused(mut self, i: usize) -> Self {
        self.focus = i.min(self.fields.len().saturating_sub(1));
        self
    }

    /// Field `i`'s text (empty when there is no such field).
    pub fn value(&self, i: usize) -> &str {
        self.fields.get(i).map_or("", |f| f.text.as_str())
    }

    /// Replace field `i`'s text, cursor at its end.
    pub fn set_value(&mut self, i: usize, text: &str) {
        if let Some(f) = self.fields.get_mut(i) {
            f.text = text.to_string();
            f.cursor = f.text.chars().count();
        }
    }

    /// Field `i` is drawn as `*`s right now.
    pub fn is_masked(&self, i: usize) -> bool {
        let fixed = self.fields.get(i).is_some_and(|f| f.masked);
        let ruled = self
            .mask_rule
            .is_some_and(|(k, v, rule)| v == i && rule(self.value(k)));
        fixed || ruled
    }

    /// Handle a key.
    pub fn handle_key(&mut self, key: &KeyEvent) -> FormOutcome {
        let n = self.fields.len().max(1);
        match key.code {
            KeyCode::Esc => return FormOutcome::Cancel,
            KeyCode::Enter => return FormOutcome::Submit,
            KeyCode::Tab | KeyCode::Down => self.focus = (self.focus + 1) % n,
            KeyCode::BackTab | KeyCode::Up => self.focus = (self.focus + n - 1) % n,
            _ => {}
        }
        let Some(f) = self.fields.get_mut(self.focus) else {
            return FormOutcome::Continue;
        };
        let len = f.text.chars().count();
        match key.code {
            KeyCode::Left => f.cursor = f.cursor.saturating_sub(1),
            KeyCode::Right => f.cursor = (f.cursor + 1).min(len),
            KeyCode::Home => f.cursor = 0,
            KeyCode::End => f.cursor = len,
            KeyCode::Backspace if f.cursor > 0 => {
                let start = f.byte_at(f.cursor - 1);
                let end = f.byte_at(f.cursor);
                f.text.replace_range(start..end, "");
                f.cursor -= 1;
            }
            KeyCode::Delete if f.cursor < len => {
                let start = f.byte_at(f.cursor);
                let end = f.byte_at(f.cursor + 1);
                f.text.replace_range(start..end, "");
            }
            // Control characters (a literal tab, say) never enter a
            // one-line field: they would draw as nothing and shift it.
            KeyCode::Char(c)
                if !c.is_control()
                    && !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                f.insert(&c.to_string());
            }
            _ => {}
        }
        FormOutcome::Continue
    }

    /// A paste: its first line goes into the focused field at the cursor
    /// (a tab becomes a space, other control characters are dropped).
    pub fn paste(&mut self, text: &str) {
        let line = crate::paste::paste_line(text);
        if let Some(f) = self.fields.get_mut(self.focus) {
            f.insert(&line);
        }
    }

    /// Where the form draws inside `area`: centred, `fields + 3` rows,
    /// 52..=76 columns (never wider than `area`).
    pub fn rect(&self, area: Rect) -> Rect {
        let h = (self.fields.len() as u16 + 3).min(area.height);
        let w = (area.width * 7 / 10).clamp(52, 76).min(area.width);
        Rect {
            x: area.x + (area.width - w) / 2,
            y: area.y + (area.height - h) / 2,
            width: w,
            height: h,
        }
    }

    /// Draw the form centred in `area` (cleared through `overlay::clear`),
    /// the terminal cursor on the focused field's cursor cell.
    pub fn render(&self, frame: &mut Frame, area: Rect) {
        let r = self.rect(area);
        crate::overlay::clear(frame, r);
        let block = Block::default()
            .borders(Borders::ALL)
            .title(format!(" {} ", self.title.trim()))
            .border_style(Style::default().fg(Color::Cyan));
        let inner = block.inner(r);
        frame.render_widget(block, r);
        let label_w = self
            .fields
            .iter()
            .map(|f| f.label.chars().count())
            .max()
            .unwrap_or(0);
        // ` label [text] `
        let field_w = (inner.width as usize).saturating_sub(label_w + 4).max(1);
        let mut lines: Vec<Line> = Vec::with_capacity(self.fields.len() + 1);
        for (i, f) in self.fields.iter().enumerate() {
            let focused = i == self.focus;
            let chars: Vec<char> = if self.is_masked(i) {
                vec!['*'; f.text.chars().count()]
            } else {
                f.text.chars().collect()
            };
            // Keep the cursor in view: scroll the window right.
            let start = (f.cursor + 1).saturating_sub(field_w);
            let visible: Vec<char> = chars.iter().skip(start).take(field_w).copied().collect();
            let text_style = if focused {
                Style::default()
            } else {
                Style::default().fg(Color::DarkGray)
            };
            let mut spans = vec![
                Span::styled(
                    format!(" {:<w$} ", f.label, w = label_w),
                    Style::default().fg(if focused { Color::Cyan } else { Color::Reset }),
                ),
                Span::styled("[", Style::default().fg(Color::DarkGray)),
            ];
            let cur = f.cursor.saturating_sub(start);
            for c in &visible {
                spans.push(Span::styled(c.to_string(), text_style));
            }
            let used = visible.len();
            spans.push(Span::raw(" ".repeat(field_w.saturating_sub(used))));
            if focused {
                // ` label [` is label_w + 3 cells.
                let x = inner.x + (label_w + 3 + cur.min(field_w - 1)) as u16;
                crate::cursor::place_cursor(frame, inner, x, inner.y + i as u16);
            }
            spans.push(Span::styled("]", Style::default().fg(Color::DarkGray)));
            lines.push(Line::from(spans));
        }
        let mut hint = format!("  Enter {}", self.submit);
        if self.fields.len() > 1 {
            hint.push_str("   Tab next field");
        }
        hint.push_str("   Esc cancel");
        lines.push(Line::styled(hint, Style::default().fg(Color::DarkGray)));
        frame.render_widget(Paragraph::new(lines), inner);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    /// The glyph guard's rule: ASCII plus box drawing (the borders).
    fn glyphs_ok(s: &str) -> bool {
        s.chars()
            .all(|c| c.is_ascii() || ('\u{2500}'..='\u{259F}').contains(&c))
    }

    fn key(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    fn typed(f: &mut Form, s: &str) {
        for c in s.chars() {
            assert_eq!(f.handle_key(&key(KeyCode::Char(c))), FormOutcome::Continue);
        }
    }

    fn draw(f: &Form, w: u16, h: u16) -> String {
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        t.draw(|fr| f.render(fr, fr.area())).unwrap();
        let buf = t.backend().buffer().clone();
        (0..h)
            .map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn typing_moves_and_tab_switches_fields() {
        let mut f = Form::new("add property under [editor]", "add")
            .field("key", "")
            .field("value", "");
        typed(&mut f, "tab_widht");
        f.handle_key(&key(KeyCode::Backspace));
        f.handle_key(&key(KeyCode::Backspace));
        typed(&mut f, "th");
        f.handle_key(&key(KeyCode::Home));
        f.handle_key(&key(KeyCode::Delete));
        typed(&mut f, "T");
        f.handle_key(&key(KeyCode::End));
        assert_eq!(f.value(0), "Tab_width");
        assert_eq!(f.handle_key(&key(KeyCode::Tab)), FormOutcome::Continue);
        typed(&mut f, "4");
        f.paste("2\nignored");
        f.handle_key(&key(KeyCode::Char('\t')));
        f.handle_key(&key(KeyCode::Left));
        typed(&mut f, "x");
        assert_eq!(f.value(1), "4x2");
        assert_eq!(f.handle_key(&key(KeyCode::BackTab)), FormOutcome::Continue);
        assert_eq!(f.focus, 0);
        assert_eq!(f.handle_key(&key(KeyCode::Enter)), FormOutcome::Submit);
        assert_eq!(f.handle_key(&key(KeyCode::Esc)), FormOutcome::Cancel);
    }

    #[test]
    fn the_popup_is_compact_centred_ascii_and_masks() {
        let f = Form::new("add property under [editor]", "add")
            .field("key", "tab_width")
            .field("value", "4");
        let area = Rect::new(0, 0, 100, 40);
        let r = f.rect(area);
        assert!(r.height <= 5, "{r:?}");
        assert_eq!(r.height, 5);
        assert_eq!(r.y, (40 - 5) / 2, "centred");
        let one = Form::new("t", "set").field("value", "x");
        assert_eq!(one.rect(area).height, 4);

        let text = draw(&f, 60, 7);
        assert!(glyphs_ok(&text), "{text}");
        assert!(text.contains("key   [tab_width"), "{text}");
        assert!(text.contains("value [4"), "{text}");
        assert!(
            text.contains("Enter add   Tab next field   Esc cancel"),
            "{text}"
        );

        let mut s = Form::new("add var", "add")
            .field("key", "API_TOKEN")
            .field("value", "hunter2")
            .mask_when(0, 1, |k| k.contains("TOKEN"));
        let text = draw(&s, 60, 7);
        assert!(
            !text.contains("hunter2") && text.contains("*******"),
            "{text}"
        );
        s.set_value(0, "HOST");
        assert!(draw(&s, 60, 7).contains("hunter2"));
        let hidden = Form::new("edit", "set").masked_field("value", "abc");
        assert!(!draw(&hidden, 60, 6).contains("abc"));
    }

    #[test]
    fn a_paste_lands_in_the_focused_field_first_line_only() {
        let mut f = Form::new("add", "add").field("key", "").field("value", "");
        f.paste("API_URL\nsecond line");
        assert_eq!((f.value(0), f.value(1)), ("API_URL", ""));
        f.handle_key(&key(KeyCode::Tab));
        f.paste("https://x.invalid\r\n");
        assert_eq!(f.value(1), "https://x.invalid");
    }

    #[test]
    fn a_paste_into_a_masked_field_is_kept_and_stays_hidden() {
        let mut f = Form::new("edit", "set").masked_field("value", "");
        f.paste("s3cr3t-token\ntrailing");
        assert_eq!(f.value(0), "s3cr3t-token");
        let text = draw(&f, 60, 6);
        assert!(
            !text.contains("s3cr3t") && text.contains("************"),
            "{text}"
        );
    }

    #[test]
    fn the_terminal_cursor_sits_on_the_focused_field() {
        let mut f = Form::new("add", "add")
            .field("key", "ab")
            .field("value", "");
        // 60x7: rect is 52 wide at x 4, 5 tall at y 1; inner at (5, 2).
        let at = |f: &Form| crate::cursor::cursor_of(60, 7, |fr| f.render(fr, fr.area()));
        // ` key   [ab` -> cursor after `b`: inner x 5, label 8 cells, 2 chars.
        assert_eq!(at(&f), Some((5 + 8 + 2, 2)));
        f.handle_key(&key(KeyCode::Left));
        assert_eq!(at(&f), Some((5 + 8 + 1, 2)));
        f.handle_key(&key(KeyCode::Tab));
        assert_eq!(at(&f), Some((5 + 8, 3)));
        let mut m = Form::new("edit", "set").masked_field("value", "");
        m.paste("abc");
        // After the last `*`.
        let text = draw(&m, 60, 6);
        assert!(text.contains("[***"), "{text}");
        assert_eq!(
            crate::cursor::cursor_of(60, 6, |fr| m.render(fr, fr.area())),
            Some((5 + 8 + 3, 2))
        );
        // No reversed fake cursor left.
        let mut t = Terminal::new(TestBackend::new(60, 7)).unwrap();
        t.draw(|fr| f.render(fr, fr.area())).unwrap();
        let buf = t.backend().buffer();
        assert!(
            buf.content()
                .iter()
                .all(|c| !c.modifier.contains(ratatui::style::Modifier::REVERSED))
        );
        // A long value scrolls: the cursor stays inside the field.
        let long = Form::new("edit", "set").field("value", &"x".repeat(200));
        let (x, _) = crate::cursor::cursor_of(60, 6, |fr| long.render(fr, fr.area())).unwrap();
        assert!(x < 4 + 52 - 2, "{x}");
    }

    #[test]
    fn a_long_value_scrolls_to_keep_the_cursor_in_view() {
        let long = "x".repeat(200) + "END";
        let f = Form::new("edit", "set").field("value", &long);
        assert!(draw(&f, 60, 6).contains("END"));
    }
}
