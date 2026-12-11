//! The one-row status bar: the keys of the state in front on the left,
//! an optional middle message, a right-aligned badge.
//!
//! issei addition: the keys are one [`klug_help::one_line`] of the
//! state's table (`crate::tui::keys`), every entry whole, ending in `?
//! keys`; when they do not fit they are paged (`... 1/3`) and the tail
//! says `F2 more  ? keys`.

use klug_help::{Hint, HintLine, SEP, one_line};
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Modifier, Style},
    widgets::Widget,
};

use crate::tui::{keys::PAGE_KEY, text, theme::Theme};

/// The tail while the keys fit.
const TAIL: (&str, &str) = ("?", "keys");
/// The tail's page word, after [`PAGE_KEY`].
const MORE: &str = "more";

/// The keys line at `width` columns: one page of `hints` (`page` wraps)
/// with its tail; paged only when they do not all fit.
pub fn keys_line(hints: &[Hint], width: usize, page: usize) -> HintLine {
    let tail = Hint::new(TAIL.0, TAIL.1);
    let line = one_line(hints, width, Some(&tail), page);
    if line.pages <= 1 {
        return line;
    }
    let tail = Hint::new(PAGE_KEY, &format!("{MORE}{SEP}{} {}", TAIL.0, TAIL.1));
    one_line(hints, width, Some(&tail), page)
}

/// Layout priority when the row is tight: the right badge (state the
/// user must see, e.g. `ollama ✗`) wins, then up to half of what is left
/// goes to the middle text, then the keys take the rest.
pub struct StatusBar {
    pub hints: Vec<Hint>,
    pub page: usize,
    pub middle: Option<String>,
    pub right: Option<String>,
    pub theme: Theme,
}

impl StatusBar {
    pub fn new(theme: Theme) -> Self {
        Self {
            hints: Vec::new(),
            page: 0,
            middle: None,
            right: None,
            theme,
        }
    }

    /// The keys to show and which page of them.
    pub fn line(mut self, hints: Vec<Hint>, page: usize) -> Self {
        self.hints = hints;
        self.page = page;
        self
    }

    pub fn middle(mut self, middle: Option<String>) -> Self {
        self.middle = middle;
        self
    }

    pub fn right(mut self, right: Option<String>) -> Self {
        self.right = right;
        self
    }

    /// The row's pieces at `width`: (column, text, style).
    fn pieces(&self, width: usize) -> Vec<(usize, String, Style)> {
        let t = self.theme;
        let mut out = Vec::new();
        let mut right_start = width;
        if let Some(r) = self.right.as_deref().filter(|r| !r.is_empty()) {
            let badge = text::truncate(&format!(" {r} "), width);
            right_start = width - text::width(&badge);
            out.push((
                right_start,
                badge,
                Style::default().fg(t.fg).bg(t.selection),
            ));
        }
        let gap = SEP.len();
        let middle = self
            .middle
            .as_deref()
            .filter(|m| !m.is_empty())
            .map(|m| text::truncate(m, (right_start / 2).saturating_sub(gap)))
            .filter(|m| !m.is_empty());
        let middle_w = middle.as_deref().map_or(0, text::width);
        // ` keys...` then the middle, each with a gap before what follows.
        let keys_w = right_start
            .saturating_sub(1)
            .saturating_sub(if middle_w > 0 { middle_w + gap } else { 0 })
            .saturating_sub(if right_start < width { 1 } else { 0 });
        let line = keys_line(&self.hints, keys_w, self.page);
        let key = Style::default().fg(t.accent).add_modifier(Modifier::BOLD);
        let word = Style::default().fg(t.fg);
        let muted = Style::default().fg(t.muted);
        let mut x = 1;
        for &i in &line.shown {
            let h = &self.hints[i];
            out.push((x, h.key.clone(), key));
            x += text::width(&h.key);
            if !h.word.is_empty() {
                out.push((x, format!(" {}", h.word), word));
                x += 1 + text::width(&h.word);
            }
            x += gap;
        }
        if line.pages > 1 {
            let m = format!("{} {}/{}", klug_help::MORE, line.page + 1, line.pages);
            out.push((x, m, muted));
        }
        if !line.tail.is_empty() {
            let mut tx = 1 + keys_w - text::width(&line.tail);
            let parts: Vec<(&str, Style)> = if line.pages > 1 {
                vec![
                    (PAGE_KEY, key),
                    (" ", muted),
                    (MORE, muted),
                    (SEP, muted),
                    (TAIL.0, key),
                    (" ", muted),
                    (TAIL.1, muted),
                ]
            } else {
                vec![(TAIL.0, key), (" ", muted), (TAIL.1, muted)]
            };
            for (s, st) in parts {
                out.push((tx, s.to_string(), st));
                tx += text::width(s);
            }
        }
        if let Some(m) = middle {
            out.push((1 + keys_w + gap, m, muted));
        }
        out
    }

    /// The row as text, `width` columns (a test reads it).
    pub fn text(&self, width: u16) -> String {
        let mut row: Vec<String> = vec![" ".to_string(); width as usize];
        for (x, s, _) in self.pieces(width as usize) {
            for (i, c) in s.chars().enumerate() {
                if let Some(cell) = row.get_mut(x + i) {
                    *cell = c.to_string();
                }
            }
        }
        row.concat()
    }
}

impl Widget for StatusBar {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.is_empty() {
            return;
        }
        let t = self.theme;
        let area = Rect { height: 1, ..area };
        buf.set_style(area, Style::default().fg(t.fg).bg(t.bg));
        let w = area.width as usize;
        for (x, s, st) in self.pieces(w) {
            if x < w {
                buf.set_stringn(area.x + x as u16, area.y, &s, w - x, st);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    fn row(buf: &Buffer, y: u16) -> String {
        (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect()
    }

    fn hints(pairs: &[(&str, &str)]) -> Vec<Hint> {
        pairs.iter().map(|(k, w)| Hint::new(k, w)).collect()
    }

    #[test]
    fn keys_left_tail_and_badge_right() {
        let theme = Theme::default();
        let mut term = Terminal::new(TestBackend::new(40, 1)).unwrap();
        term.draw(|f| {
            let bar = StatusBar::new(theme)
                .line(hints(&[("a", "add"), ("d", "delete")]), 0)
                .right(Some("ollama ✓".into()));
            f.render_widget(bar, f.area());
        })
        .unwrap();
        let buf = term.backend().buffer();
        let text = row(buf, 0);
        assert!(text.starts_with(" a add  d delete"), "{text:?}");
        assert!(
            text.contains("? keys") && text.ends_with(" ollama ✓ "),
            "{text:?}"
        );
        // Keys are in the accent colour, words are not.
        assert_eq!(buf[(1, 0)].fg, theme.accent);
        assert_ne!(buf[(3, 0)].fg, theme.accent);
        // " ollama ✓ " is 10 columns, flush right.
        assert_eq!(buf[(30, 0)].bg, theme.selection);
        assert_eq!(buf[(39, 0)].bg, theme.selection);
        assert_ne!(buf[(29, 0)].bg, theme.selection);
    }

    /// Too many keys: pages, each entry whole, the page key in the tail;
    /// the middle text keeps its place.
    #[test]
    fn a_tight_row_pages_whole_entries_and_keeps_middle() {
        let hs = hints(&[
            ("a", "add"),
            ("e", "edit"),
            ("d", "delete"),
            ("r", "rescan"),
            ("o", "onboard"),
        ]);
        let bar = |page| {
            StatusBar::new(Theme::default())
                .line(hs.clone(), page)
                .middle(Some("rec".into()))
                .right(Some("ok".into()))
        };
        let first = bar(0).text(60);
        assert!(first.contains("... 1/"), "{first:?}");
        assert!(first.contains("F2 more  ? keys"), "{first:?}");
        assert!(first.contains("rec"), "{first:?}");
        assert!(first.ends_with(" ok "), "{first:?}");
        assert_eq!(first.chars().count(), 60);
        let mut seen = String::new();
        for p in 0..4 {
            seen.push_str(&bar(p).text(60));
        }
        for (k, w) in [("a", "add"), ("o", "onboard"), ("r", "rescan")] {
            assert!(seen.contains(&format!("{k} {w}")), "{k}: {seen}");
        }
    }
}
