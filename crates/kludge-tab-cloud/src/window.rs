//! Windowed display models: a list pane that only builds the rows on
//! screen, and a text document indexed by line offsets.
//!
//! Local, not shared: the HTTP tab's response-view row model lives in
//! `kludge-tab-http`, which a tab crate can't depend on, and nothing in
//! `kludge-tab-api` offers one. This is the same shape (line starts once,
//! rows sliced out by offset per frame, nothing materialised per line).

use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::Line,
    widgets::{Block, Borders, Paragraph},
};

/// Display text for a cell run: printable ASCII kept, a tab becomes a
/// space, other control characters `.`, anything else `?` (cloud data is
/// the user's; a wide or combining character would push the pane's
/// right border out). `y` copies the real text.
pub fn sanitize(s: &str, skip: usize, width: usize) -> String {
    s.chars()
        .skip(skip)
        .take(width)
        .map(|c| match c {
            ' '..='~' => c,
            '\t' => ' ',
            c if c.is_control() => '.',
            _ => '?',
        })
        .collect()
}

/// A text document with its line starts computed once.
#[derive(Clone, Debug, Default)]
pub struct TextDoc {
    text: String,
    starts: Vec<usize>,
}

impl TextDoc {
    /// Index `text` by line.
    pub fn new(text: String) -> Self {
        let mut starts = vec![0];
        starts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
        if starts.len() > 1 && *starts.last().unwrap_or(&0) == text.len() {
            starts.pop();
        }
        Self { text, starts }
    }

    /// Number of lines.
    pub fn lines(&self) -> usize {
        self.starts.len()
    }

    /// Line `i` without its newline.
    pub fn line(&self, i: usize) -> &str {
        let Some(&s) = self.starts.get(i) else {
            return "";
        };
        let e = self.starts.get(i + 1).copied().unwrap_or(self.text.len());
        let l = &self.text[s..e];
        let l = l.strip_suffix('\n').unwrap_or(l);
        l.strip_suffix('\r').unwrap_or(l)
    }

    /// The whole text.
    pub fn text(&self) -> &str {
        &self.text
    }
}

/// A filterable, windowed list: `rows` are the display labels, `shown`
/// the indexes that pass the filter (recomputed on a change, not per
/// frame), `cursor` / `top` index into `shown`.
#[derive(Clone, Debug, Default)]
pub struct Pane {
    pub rows: Vec<String>,
    pub shown: Vec<usize>,
    pub filter: String,
    pub cursor: usize,
    pub top: usize,
    /// Rows the list had on the last frame (page moves).
    pub height: usize,
    /// How many row lines the last frame built (the windowing check).
    pub built: usize,
}

impl Pane {
    /// Replace the rows (cursor kept when `keep`, else reset).
    pub fn set_rows(&mut self, rows: Vec<String>, keep: bool) {
        self.rows = rows;
        if !keep {
            self.cursor = 0;
            self.top = 0;
        }
        self.refilter();
    }

    /// Append rows (a next page).
    pub fn extend(&mut self, rows: Vec<String>) {
        let base = self.rows.len();
        let f = self.filter.to_ascii_lowercase();
        for (i, r) in rows.iter().enumerate() {
            if f.is_empty() || r.to_ascii_lowercase().contains(&f) {
                self.shown.push(base + i);
            }
        }
        self.rows.extend(rows);
    }

    /// Set the (case-insensitive substring) filter.
    pub fn set_filter(&mut self, f: &str) {
        self.filter = f.to_string();
        self.cursor = 0;
        self.top = 0;
        self.refilter();
    }

    fn refilter(&mut self) {
        let f = self.filter.to_ascii_lowercase();
        self.shown = (0..self.rows.len())
            .filter(|&i| f.is_empty() || self.rows[i].to_ascii_lowercase().contains(&f))
            .collect();
        self.cursor = self.cursor.min(self.shown.len().saturating_sub(1));
    }

    /// The row index under the cursor.
    pub fn selected(&self) -> Option<usize> {
        self.shown.get(self.cursor).copied()
    }

    /// Move the cursor by `delta` rows (clamped).
    pub fn move_by(&mut self, delta: isize) {
        let n = self.shown.len();
        if n == 0 {
            return;
        }
        self.cursor = (self.cursor as isize + delta).clamp(0, n as isize - 1) as usize;
    }

    /// First / last row.
    pub fn home(&mut self, end: bool) {
        self.cursor = if end {
            self.shown.len().saturating_sub(1)
        } else {
            0
        };
    }

    /// Draw into `area` with a border titled `title`: only the rows in
    /// view are built.
    pub fn render(&mut self, frame: &mut Frame, area: Rect, title: &str, focused: bool) {
        let block = Block::default()
            .borders(Borders::ALL)
            .title(format!(
                " {} ",
                sanitize(title, 0, area.width.saturating_sub(4) as usize)
            ))
            .border_style(border(focused));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let h = inner.height as usize;
        self.height = h.max(1);
        if self.cursor < self.top {
            self.top = self.cursor;
        } else if h > 0 && self.cursor >= self.top + h {
            self.top = self.cursor + 1 - h;
        }
        let w = inner.width as usize;
        let lines: Vec<Line> = self
            .shown
            .iter()
            .enumerate()
            .skip(self.top)
            .take(h)
            .map(|(i, &r)| {
                let text = format!("{:<w$}", sanitize(&self.rows[r], 0, w));
                if i == self.cursor {
                    let st = if focused {
                        Style::default().add_modifier(Modifier::REVERSED)
                    } else {
                        Style::default().add_modifier(Modifier::BOLD)
                    };
                    Line::styled(text, st)
                } else {
                    Line::raw(text)
                }
            })
            .collect();
        self.built = lines.len();
        frame.render_widget(Paragraph::new(lines), inner);
    }
}

/// The detail pane: a titled [`TextDoc`] scrolled by `top`.
#[derive(Clone, Debug, Default)]
pub struct Detail {
    pub title: String,
    pub doc: TextDoc,
    pub top: usize,
    pub height: usize,
}

impl Detail {
    /// A detail over `text`.
    pub fn new(title: impl Into<String>, text: String) -> Self {
        Self {
            title: title.into(),
            doc: TextDoc::new(text),
            top: 0,
            height: 1,
        }
    }

    /// Scroll by `delta` lines (clamped).
    pub fn scroll(&mut self, delta: isize) {
        let max = self.doc.lines().saturating_sub(1) as isize;
        self.top = (self.top as isize + delta).clamp(0, max.max(0)) as usize;
    }

    /// Draw the lines in view.
    pub fn render(&mut self, frame: &mut Frame, area: Rect, focused: bool) {
        let block = Block::default()
            .borders(Borders::ALL)
            .title(format!(
                " {} ",
                sanitize(&self.title, 0, area.width.saturating_sub(4) as usize)
            ))
            .border_style(border(focused));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        self.height = (inner.height as usize).max(1);
        let w = inner.width as usize;
        let lines: Vec<Line> = (self.top..self.doc.lines())
            .take(inner.height as usize)
            .map(|i| Line::raw(sanitize(self.doc.line(i), 0, w)))
            .collect();
        frame.render_widget(Paragraph::new(lines), inner);
    }
}

fn border(focused: bool) -> Style {
    if focused {
        Style::default().fg(Color::Cyan)
    } else {
        Style::default().fg(Color::DarkGray)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doc_lines_by_offset() {
        let d = TextDoc::new("a\nbb\r\n\nccc\n".into());
        assert_eq!(d.lines(), 4);
        assert_eq!(
            (0..4).map(|i| d.line(i)).collect::<Vec<_>>(),
            ["a", "bb", "", "ccc"]
        );
        assert_eq!(TextDoc::new(String::new()).lines(), 1);
        assert_eq!(TextDoc::new("x".into()).line(0), "x");
        assert_eq!(d.line(9), "");
    }

    #[test]
    fn sanitize_is_ascii() {
        assert_eq!(sanitize("a\tb\u{1}c\u{e9}\u{4e2d}", 0, 10), "a b.c??");
        assert_eq!(sanitize("abcdef", 2, 3), "cde");
    }

    #[test]
    fn pane_filters_and_moves() {
        let mut p = Pane::default();
        p.set_rows(
            vec!["user:1".into(), "session:1".into(), "USER:2".into()],
            false,
        );
        p.set_filter("user");
        assert_eq!(p.shown, vec![0, 2]);
        p.move_by(5);
        assert_eq!(p.selected(), Some(2));
        p.extend(vec!["user:3".into(), "other".into()]);
        assert_eq!(p.shown, vec![0, 2, 3]);
        p.set_filter("");
        assert_eq!(p.shown.len(), 5);
    }
}
