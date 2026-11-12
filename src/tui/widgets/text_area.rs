//! A multi-line text field for the plan file and a story's text:
//! insert, newline, delete, the arrows, Home / End, PgUp / PgDn, and a
//! visible cursor. Long lines are soft-wrapped at the pane's width (by
//! display width, never inside a char); Up / Down move by lines of the
//! text. Plain keys only: no Ctrl or Alt chord does anything here, and
//! Esc is left to the view (it saves and stops editing). Also a
//! read-only pager: [`TextArea::scroll`] and [`TextArea::render`] with
//! no cursor.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    Frame,
    layout::Rect,
    style::Style,
    text::{Line, Span},
    widgets::Paragraph,
};

use crate::tui::text;

/// Spaces a Tab inserts.
const TAB: &str = "    ";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextArea {
    lines: Vec<String>,
    /// The cursor: a line of the text and a char index in it.
    row: usize,
    col: usize,
    /// The first visual row shown.
    top: usize,
    /// The height of the last render (what PgUp / PgDn move).
    page: usize,
    /// The width of the last render (what wrapping used).
    width: usize,
}

impl Default for TextArea {
    fn default() -> Self {
        Self::new("")
    }
}

impl TextArea {
    pub fn new(text: &str) -> Self {
        let mut t = Self {
            lines: Vec::new(),
            row: 0,
            col: 0,
            top: 0,
            page: 10,
            width: 80,
        };
        t.set_text(text);
        t
    }

    /// The text, lines joined with `\n` (a trailing newline is kept as
    /// an empty last line).
    pub fn text(&self) -> String {
        self.lines.join("\n")
    }

    /// Replace the text; the cursor goes to the start.
    pub fn set_text(&mut self, text: &str) {
        let text = text.replace("\r\n", "\n");
        self.lines = text.split('\n').map(str::to_string).collect();
        self.row = 0;
        self.col = 0;
        self.top = 0;
    }

    /// The cursor as (line, char).
    pub fn cursor(&self) -> (usize, usize) {
        (self.row, self.col)
    }

    fn line_len(&self, row: usize) -> usize {
        self.lines[row].chars().count()
    }

    fn byte_at(line: &str, chars: usize) -> usize {
        line.char_indices()
            .nth(chars)
            .map(|(i, _)| i)
            .unwrap_or(line.len())
    }

    /// Insert `s` at the cursor (a paste: its newlines split lines).
    pub fn insert(&mut self, s: &str) {
        let s = s.replace("\r\n", "\n").replace('\r', "\n");
        for (i, part) in s.split('\n').enumerate() {
            if i > 0 {
                self.newline();
            }
            let line = &mut self.lines[self.row];
            let at = Self::byte_at(line, self.col);
            line.insert_str(at, part);
            self.col += part.chars().count();
        }
    }

    fn newline(&mut self) {
        let line = &mut self.lines[self.row];
        let at = Self::byte_at(line, self.col);
        let rest = line.split_off(at);
        self.lines.insert(self.row + 1, rest);
        self.row += 1;
        self.col = 0;
    }

    fn backspace(&mut self) {
        if self.col > 0 {
            let line = &mut self.lines[self.row];
            let from = Self::byte_at(line, self.col - 1);
            let to = Self::byte_at(line, self.col);
            line.replace_range(from..to, "");
            self.col -= 1;
        } else if self.row > 0 {
            let line = self.lines.remove(self.row);
            self.row -= 1;
            self.col = self.line_len(self.row);
            self.lines[self.row].push_str(&line);
        }
    }

    fn delete(&mut self) {
        if self.col < self.line_len(self.row) {
            let line = &mut self.lines[self.row];
            let from = Self::byte_at(line, self.col);
            let to = Self::byte_at(line, self.col + 1);
            line.replace_range(from..to, "");
        } else if self.row + 1 < self.lines.len() {
            let next = self.lines.remove(self.row + 1);
            self.lines[self.row].push_str(&next);
        }
    }

    fn up(&mut self, n: usize) {
        self.row = self.row.saturating_sub(n);
        self.col = self.col.min(self.line_len(self.row));
    }

    fn down(&mut self, n: usize) {
        self.row = (self.row + n).min(self.lines.len() - 1);
        self.col = self.col.min(self.line_len(self.row));
    }

    /// Handle a key while editing; `true` = used. Esc and every Ctrl /
    /// Alt chord are not used (the view decides what Esc means).
    pub fn on_key(&mut self, key: KeyEvent) -> bool {
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER)
        {
            return false;
        }
        match key.code {
            KeyCode::Char(c) => self.insert(&c.to_string()),
            KeyCode::Tab => self.insert(TAB),
            KeyCode::Enter => self.newline(),
            KeyCode::Backspace => self.backspace(),
            KeyCode::Delete => self.delete(),
            KeyCode::Left => {
                if self.col > 0 {
                    self.col -= 1;
                } else if self.row > 0 {
                    self.row -= 1;
                    self.col = self.line_len(self.row);
                }
            }
            KeyCode::Right => {
                if self.col < self.line_len(self.row) {
                    self.col += 1;
                } else if self.row + 1 < self.lines.len() {
                    self.row += 1;
                    self.col = 0;
                }
            }
            KeyCode::Up => self.up(1),
            KeyCode::Down => self.down(1),
            KeyCode::Home => self.col = 0,
            KeyCode::End => self.col = self.line_len(self.row),
            KeyCode::PageUp => self.up(self.page.max(1)),
            KeyCode::PageDown => self.down(self.page.max(1)),
            _ => return false,
        }
        true
    }

    /// The visual rows of the text at `width`: (line, first char, chars).
    fn rows(&self, width: usize) -> Vec<(usize, usize, usize)> {
        let width = width.max(1);
        let mut out = Vec::new();
        for (i, line) in self.lines.iter().enumerate() {
            let mut start = 0;
            let mut n = 0;
            let mut w = 0;
            for c in line.chars() {
                let cw = text::width(c.encode_utf8(&mut [0; 4]));
                if w + cw > width && n > 0 {
                    out.push((i, start, n));
                    start += n;
                    n = 0;
                    w = 0;
                }
                n += 1;
                w += cw;
            }
            out.push((i, start, n));
        }
        out
    }

    /// The visual row and column of the cursor among `rows`.
    fn cursor_at(&self, rows: &[(usize, usize, usize)]) -> (usize, usize) {
        let mut found = 0;
        for (v, &(line, start, n)) in rows.iter().enumerate() {
            if line != self.row {
                continue;
            }
            found = v;
            if self.col < start + n {
                break;
            }
        }
        let (_, start, _) = rows[found];
        let before: String = self.lines[self.row]
            .chars()
            .skip(start)
            .take(self.col.saturating_sub(start))
            .collect();
        (found, text::width(&before))
    }

    /// Scroll a read-only view by `delta` visual rows.
    pub fn scroll(&mut self, delta: isize) {
        let max = self.rows(self.width).len().saturating_sub(self.page.max(1));
        self.top = (self.top as isize + delta).clamp(0, max as isize) as usize;
    }

    pub fn scroll_top(&mut self) {
        self.top = 0;
    }

    pub fn scroll_bottom(&mut self) {
        self.scroll(isize::MAX / 2);
    }

    /// The rows a page key moves (the last render's height).
    pub fn page(&self) -> usize {
        self.page.max(1)
    }

    /// Draw into `area`; with `cursor` the view follows the cursor and
    /// the terminal cursor is placed on it.
    pub fn render(&mut self, f: &mut Frame, area: Rect, style: Style, cursor: bool) {
        let width = area.width.max(1) as usize;
        let height = area.height as usize;
        self.width = width;
        self.page = height.max(1);
        let rows = self.rows(width);
        let max_top = rows.len().saturating_sub(height.max(1));
        if cursor {
            let (vr, _) = self.cursor_at(&rows);
            if vr < self.top {
                self.top = vr;
            } else if height > 0 && vr >= self.top + height {
                self.top = vr + 1 - height;
            }
        }
        if !cursor {
            self.top = self.top.min(max_top);
        }
        let lines: Vec<Line> = rows
            .iter()
            .skip(self.top)
            .take(height)
            .map(|&(line, start, n)| {
                let s: String = self.lines[line].chars().skip(start).take(n).collect();
                Line::from(Span::styled(s, style))
            })
            .collect();
        f.render_widget(Paragraph::new(lines), area);
        if cursor && height > 0 {
            let (vr, vc) = self.cursor_at(&rows);
            if vr >= self.top && vr < self.top + height {
                let x = area.x + vc.min(width - 1) as u16;
                let y = area.y + (vr - self.top) as u16;
                f.set_cursor_position((x, y));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    fn k(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    fn typed(t: &mut TextArea, s: &str) {
        for c in s.chars() {
            let code = if c == '\n' {
                KeyCode::Enter
            } else {
                KeyCode::Char(c)
            };
            assert!(t.on_key(k(code)));
        }
    }

    fn draw(t: &mut TextArea, w: u16, h: u16, cursor: bool) -> (Vec<String>, (u16, u16)) {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        let frame = term
            .draw(|f| t.render(f, f.area(), Style::default(), cursor))
            .unwrap();
        let _ = frame;
        let pos = term.get_cursor_position().unwrap();
        let buf = term.backend().buffer().clone();
        let rows = (0..h)
            .map(|y| {
                (0..w)
                    .map(|x| buf[(x, y)].symbol().to_string())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect();
        (rows, (pos.x, pos.y))
    }

    #[test]
    fn types_lines_and_joins_them_back() {
        let mut t = TextArea::new("");
        typed(&mut t, "one\ntwo");
        assert_eq!(t.text(), "one\ntwo");
        assert_eq!(t.cursor(), (1, 3));
        // Backspace at a line start joins it to the one above.
        t.on_key(k(KeyCode::Home));
        t.on_key(k(KeyCode::Backspace));
        assert_eq!(t.text(), "onetwo");
        assert_eq!(t.cursor(), (0, 3));
        // Enter splits; Delete at a line end joins.
        t.on_key(k(KeyCode::Enter));
        assert_eq!(t.text(), "one\ntwo");
        t.on_key(k(KeyCode::Up));
        t.on_key(k(KeyCode::End));
        t.on_key(k(KeyCode::Delete));
        assert_eq!(t.text(), "onetwo");
        t.on_key(k(KeyCode::Delete));
        assert_eq!(t.text(), "onewo");
    }

    #[test]
    fn digits_q_and_letters_are_text_and_chords_are_not() {
        let mut t = TextArea::new("");
        typed(&mut t, "q1[]?jkhl");
        assert_eq!(t.text(), "q1[]?jkhl");
        let ctrl = KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL);
        let alt = KeyEvent::new(KeyCode::Char('x'), KeyModifiers::ALT);
        assert!(!t.on_key(ctrl));
        assert!(!t.on_key(alt));
        assert!(!t.on_key(k(KeyCode::Esc)), "Esc is the view's");
        assert_eq!(t.text(), "q1[]?jkhl");
        // Shift is a plain key.
        assert!(t.on_key(KeyEvent::new(KeyCode::Char('Q'), KeyModifiers::SHIFT)));
        assert!(t.text().ends_with('Q'));
    }

    #[test]
    fn unicode_is_edited_by_chars_never_inside_one() {
        let mut t = TextArea::new("héllo 世界");
        t.on_key(k(KeyCode::End));
        t.on_key(k(KeyCode::Backspace));
        assert_eq!(t.text(), "héllo 世");
        t.on_key(k(KeyCode::Home));
        t.on_key(k(KeyCode::Right));
        t.on_key(k(KeyCode::Delete));
        assert_eq!(t.text(), "hllo 世");
        typed(&mut t, "é→");
        assert_eq!(t.text(), "hé→llo 世");
        // Up / Down keep the column within the shorter line.
        let mut t = TextArea::new("世界世界\nab");
        t.on_key(k(KeyCode::End));
        t.on_key(k(KeyCode::Down));
        assert_eq!(t.cursor(), (1, 2));
        t.on_key(k(KeyCode::Up));
        assert_eq!(t.cursor(), (0, 2));
        // Left at a line start goes to the end of the one above.
        let mut t = TextArea::new("ab\ncd");
        t.on_key(k(KeyCode::Down));
        t.on_key(k(KeyCode::Home));
        t.on_key(k(KeyCode::Left));
        assert_eq!(t.cursor(), (0, 2));
        t.on_key(k(KeyCode::Right));
        assert_eq!(t.cursor(), (1, 0));
    }

    #[test]
    fn a_paste_splits_lines_and_tab_is_spaces() {
        let mut t = TextArea::new("ab");
        t.on_key(k(KeyCode::Right));
        t.insert("1\r\n2\n3");
        assert_eq!(t.text(), "a1\n2\n3b");
        assert_eq!(t.cursor(), (2, 1));
        t.on_key(k(KeyCode::Tab));
        assert_eq!(t.text(), "a1\n2\n3    b");
    }

    #[test]
    fn long_lines_wrap_and_the_cursor_is_shown_on_screen() {
        let mut t = TextArea::new("abcdefghij\nxy");
        let (rows, _) = draw(&mut t, 4, 5, false);
        assert_eq!(rows, vec!["abcd", "efgh", "ij", "xy", ""]);
        // The cursor on `g` (line 0, char 6) is row 1, column 2.
        t.on_key(k(KeyCode::Home));
        for _ in 0..6 {
            t.on_key(k(KeyCode::Right));
        }
        let (_, pos) = draw(&mut t, 4, 5, true);
        assert_eq!(pos, (2, 1));
        // Wide chars wrap whole.
        let mut t = TextArea::new("世界世");
        let (rows, _) = draw(&mut t, 5, 2, false);
        // (the test buffer shows a wide char's second cell as a space)
        assert_eq!(rows, vec!["世 界", "世"]);
    }

    #[test]
    fn the_view_follows_the_cursor_and_pages() {
        let text: Vec<String> = (0..30).map(|i| format!("line {i}")).collect();
        let mut t = TextArea::new(&text.join("\n"));
        let (rows, _) = draw(&mut t, 10, 5, true);
        assert_eq!(rows[0], "line 0");
        t.on_key(k(KeyCode::PageDown));
        assert_eq!(t.cursor(), (5, 0));
        for _ in 0..10 {
            t.on_key(k(KeyCode::Down));
        }
        let (rows, pos) = draw(&mut t, 10, 5, true);
        assert_eq!(rows[4], "line 15");
        assert_eq!(pos, (0, 4));
        // Read-only: scroll moves the view, clamped to the end.
        let mut t = TextArea::new(&text.join("\n"));
        draw(&mut t, 10, 5, false);
        t.scroll(3);
        let (rows, _) = draw(&mut t, 10, 5, false);
        assert_eq!(rows[0], "line 3");
        t.scroll_bottom();
        let (rows, _) = draw(&mut t, 10, 5, false);
        assert_eq!(rows[4], "line 29");
        t.scroll_top();
        let (rows, _) = draw(&mut t, 10, 5, false);
        assert_eq!(rows[0], "line 0");
    }
}
