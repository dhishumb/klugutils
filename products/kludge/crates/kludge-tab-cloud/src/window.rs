//! The windowed list pane every view has three of (well, two lists and a
//! detail): rows on screen are the only ones built, the `/` filter runs
//! live per keystroke over a lowercased copy of each row's search text
//! (incrementally when the query grows), and a prompt row shows what is
//! being typed. The detail pane is `detail.rs`.

use std::collections::HashSet;

use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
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

/// What the pane's prompt row is typing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Prompt {
    /// `/`: the live filter.
    Filter,
    /// `?`: a Valkey value search (runs on `Enter`).
    Values,
    /// `a` in the Vault view: an application (ap number) to list.
    App,
}

/// A filterable, windowed list: `rows` are the display labels, `hay` the
/// lowercased text the filter matches (the label unless the view gave
/// more, e.g. a DynamoDB item's every attribute), `shown` the indexes
/// that pass the filter (and `only`, when set), `cursor` / `top` index
/// into `shown`.
#[derive(Clone, Debug, Default)]
pub struct Pane {
    pub rows: Vec<String>,
    hay: Vec<String>,
    pub shown: Vec<usize>,
    pub filter: String,
    /// Rows allowed regardless of the filter's result (a value search's
    /// hits): `None` = every row.
    pub only: Option<HashSet<usize>>,
    pub cursor: usize,
    pub top: usize,
    /// The prompt row being typed, and its text.
    pub prompt: Option<(Prompt, String)>,
    /// Rows the list had on the last frame (page moves).
    pub height: usize,
    /// How many row lines the last frame built (the windowing check).
    pub built: usize,
    /// Drawn on the bottom border (a DynamoDB query's condition and
    /// counts).
    pub footer: Option<String>,
}

impl Pane {
    /// Replace the rows; the cursor stays on the same index when `keep`,
    /// else goes to the top. The search text is each label.
    pub fn set_rows(&mut self, rows: Vec<String>, keep: bool) {
        let hay = rows.iter().map(|r| r.to_ascii_lowercase()).collect();
        self.set_rows_with(rows, hay, keep);
    }

    /// [`Pane::set_rows`] with explicit (lowercased) search text per row.
    pub fn set_rows_with(&mut self, rows: Vec<String>, hay: Vec<String>, keep: bool) {
        debug_assert_eq!(rows.len(), hay.len());
        self.rows = rows;
        self.hay = hay;
        self.only = None;
        if !keep {
            self.cursor = 0;
            self.top = 0;
        }
        self.refilter();
    }

    /// Append rows (a next page); labels are the search text.
    pub fn extend(&mut self, rows: Vec<String>) {
        let hay = rows.iter().map(|r| r.to_ascii_lowercase()).collect();
        self.extend_with(rows, hay);
    }

    /// Append rows with explicit (lowercased) search text.
    pub fn extend_with(&mut self, rows: Vec<String>, hay: Vec<String>) {
        let base = self.rows.len();
        let f = self.filter.to_ascii_lowercase();
        for (i, h) in hay.iter().enumerate() {
            if (f.is_empty() || h.contains(&f))
                && self.only.as_ref().is_none_or(|o| o.contains(&(base + i)))
            {
                self.shown.push(base + i);
            }
        }
        self.rows.extend(rows);
        self.hay.extend(hay);
    }

    /// Set the (case-insensitive substring) filter. A query that extends
    /// the last one narrows what is shown instead of rescanning every row
    /// (the per-keystroke path). The cursor stays on its row when that row
    /// still passes, else goes to the first.
    pub fn set_filter(&mut self, f: &str) {
        let was = self.selected();
        let old = std::mem::replace(&mut self.filter, f.to_string());
        let f = f.to_ascii_lowercase();
        if !old.is_empty() && f.starts_with(&old.to_ascii_lowercase()) {
            let hay = &self.hay;
            self.shown.retain(|&i| hay[i].contains(&f));
        } else {
            self.refilter();
        }
        self.reselect(was);
    }

    /// Restrict the list to `rows` (a value search's hits), or lift it.
    pub fn set_only(&mut self, only: Option<HashSet<usize>>) {
        let was = self.selected();
        self.only = only;
        self.refilter();
        self.reselect(was);
    }

    fn reselect(&mut self, was: Option<usize>) {
        self.cursor = was
            .and_then(|r| self.shown.binary_search(&r).ok())
            .unwrap_or_default();
        if self.cursor < self.top {
            self.top = self.cursor;
        }
    }

    fn refilter(&mut self) {
        let f = self.filter.to_ascii_lowercase();
        let only = self.only.as_ref();
        self.shown = (0..self.rows.len())
            .filter(|&i| {
                (f.is_empty() || self.hay[i].contains(&f)) && only.is_none_or(|o| o.contains(&i))
            })
            .collect();
        self.cursor = self.cursor.min(self.shown.len().saturating_sub(1));
    }

    /// Change row `i`'s label (its search text stays).
    pub fn set_label(&mut self, i: usize, label: String) {
        if let Some(r) = self.rows.get_mut(i) {
            *r = label;
        }
    }

    /// The row indexes shown, in order (what "the listed rows" means).
    pub fn shown_rows(&self) -> &[usize] {
        &self.shown
    }

    /// The row index under the cursor.
    pub fn selected(&self) -> Option<usize> {
        self.shown.get(self.cursor).copied()
    }

    /// Put the cursor on row `r` when it is shown.
    pub fn select_row(&mut self, r: usize) {
        if let Ok(i) = self.shown.binary_search(&r) {
            self.cursor = i;
        }
    }

    /// Is the cursor on the last shown row?
    pub fn at_end(&self) -> bool {
        !self.shown.is_empty() && self.cursor + 1 >= self.shown.len()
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
    /// view are built; the prompt (when typing) takes the last row.
    pub fn render(&mut self, frame: &mut Frame, area: Rect, title: &str, focused: bool) {
        let mut title = title.to_string();
        if self.prompt.is_none() && !self.filter.is_empty() {
            title.push_str(&format!("  /{}", self.filter));
        }
        let mut block = Block::default()
            .borders(Borders::ALL)
            .title(format!(
                " {} ",
                sanitize(&title, 0, area.width.saturating_sub(4) as usize)
            ))
            .border_style(border(focused));
        if let Some(f) = &self.footer {
            block = block.title_bottom(format!(
                " {} ",
                sanitize(f, 0, area.width.saturating_sub(4) as usize)
            ));
        }
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let typing = self.prompt.is_some() as usize;
        let h = (inner.height as usize).saturating_sub(typing);
        self.height = h.max(1);
        if self.cursor < self.top {
            self.top = self.cursor;
        } else if h > 0 && self.cursor >= self.top + h {
            self.top = self.cursor + 1 - h;
        }
        let w = inner.width as usize;
        let mut lines: Vec<Line> = self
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
        if let Some((kind, q)) = &self.prompt {
            while lines.len() < h {
                lines.push(Line::raw(""));
            }
            let (lead, hint) = match kind {
                Prompt::Filter => ("/", "  Enter keep  Esc clear"),
                Prompt::Values => ("?", "  Enter search values  Esc cancel"),
                Prompt::App => ("ap ", "  Enter lists it  Esc cancel"),
            };
            let q = sanitize(q, q.chars().count().saturating_sub(w.saturating_sub(3)), w);
            lines.push(Line::from(vec![
                Span::styled(lead, Style::default().fg(Color::LightMagenta)),
                Span::raw(q.clone()),
                // The terminal cursor's cell.
                Span::raw(" "),
                Span::styled(
                    sanitize(hint, 0, w.saturating_sub(q.len() + 2)),
                    Style::default().fg(Color::DarkGray),
                ),
            ]));
            if focused {
                let row = Rect {
                    y: inner.y + h as u16,
                    height: 1,
                    ..inner
                };
                let col = lead.len() + Span::raw(q.as_str()).width();
                kludge_tab_api::place_cursor_at_col(frame, row, col);
            }
        }
        frame.render_widget(Paragraph::new(lines), inner);
    }
}

/// The border colour of a pane.
pub fn border(focused: bool) -> Style {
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
        // Narrowing keeps the cursor's row.
        p.set_filter("user:2");
        assert_eq!((p.shown.clone(), p.selected()), (vec![2], Some(2)));
        p.set_filter("");
        assert_eq!(p.shown.len(), 5);
        assert_eq!(p.selected(), Some(2), "widening keeps it too");
        p.set_only(Some([1, 4].into_iter().collect()));
        assert_eq!(p.shown, vec![1, 4]);
        p.set_only(None);
        assert_eq!(p.shown.len(), 5);
    }

    #[test]
    fn hay_is_separate_from_the_label() {
        let mut p = Pane::default();
        p.set_rows_with(
            vec!["pk=1".into(), "pk=2".into()],
            vec!["{\"pk\":1,\"city\":\"oslo\"}".into(), "{\"pk\":2}".into()],
            false,
        );
        p.set_filter("oslo");
        assert_eq!(p.shown, vec![0]);
    }
}
