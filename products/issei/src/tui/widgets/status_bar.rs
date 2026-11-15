//! The one-row status bar: `key action` hints on the left, an optional
//! middle message, a right-aligned badge.

use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Modifier, Style},
    widgets::Widget,
};

use crate::tui::{text, theme::Theme};

/// Gap between hint pairs.
const SEP: usize = 2;

/// Layout priority when the row is tight: the right badge (state the
/// user must see, e.g. `ollama ✗`) wins, then up to half of what is left
/// goes to the middle text, then hints fill the rest — whole pairs only.
pub struct StatusBar<'a> {
    pub hints: Vec<(&'a str, &'a str)>,
    pub middle: Option<String>,
    pub right: Option<String>,
    pub theme: Theme,
}

impl<'a> StatusBar<'a> {
    pub fn new(theme: Theme) -> Self {
        Self {
            hints: Vec::new(),
            middle: None,
            right: None,
            theme,
        }
    }

    pub fn hints(mut self, hints: Vec<(&'a str, &'a str)>) -> Self {
        self.hints = hints;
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
}

impl Widget for StatusBar<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.is_empty() {
            return;
        }
        let t = self.theme;
        let area = Rect { height: 1, ..area };
        buf.set_style(area, Style::default().fg(t.fg).bg(t.bg));
        let w = area.width as usize;
        let y = area.y;

        // Right badge.
        let mut right_start = area.right();
        if let Some(r) = self.right.as_deref().filter(|r| !r.is_empty()) {
            let badge = text::truncate(&format!(" {r} "), w);
            let bw = text::width(&badge) as u16;
            right_start = area.right() - bw;
            buf.set_stringn(
                right_start,
                y,
                &badge,
                bw as usize,
                Style::default().fg(t.fg).bg(t.selection),
            );
        }
        let left_budget = (right_start - area.x) as usize;

        // Middle text: reserve its width before the hints take the row.
        let middle = self
            .middle
            .as_deref()
            .filter(|m| !m.is_empty())
            .map(|m| text::truncate(m, (left_budget / 2).saturating_sub(SEP)));
        let middle_w = middle.as_deref().map_or(0, text::width);
        let hint_budget = left_budget.saturating_sub(if middle_w > 0 { middle_w + SEP } else { 0 });

        // Hints: ` key action  key action`, whole pairs only.
        let key_style = Style::default().fg(t.accent).add_modifier(Modifier::BOLD);
        let act_style = Style::default().fg(t.fg);
        let mut x = area.x as usize + 1;
        let limit = area.x as usize + hint_budget;
        for (i, (key, action)) in self.hints.iter().enumerate() {
            let gap = if i == 0 { 0 } else { SEP };
            let need = gap + text::width(key) + 1 + text::width(action);
            if x + need > limit {
                break;
            }
            x += gap;
            let (kx, _) = buf.set_stringn(x as u16, y, key, need, key_style);
            let (ax, _) = buf.set_stringn(kx + 1, y, action, need, act_style);
            x = ax as usize;
        }

        // Middle, centred in the gap between the hints and the badge.
        if let Some(m) = middle
            && middle_w > 0
        {
            let lo = x + SEP;
            let hi = right_start as usize;
            if hi > lo && hi - lo >= middle_w {
                let mx = lo + (hi - lo - middle_w) / 2;
                buf.set_stringn(mx as u16, y, &m, middle_w, Style::default().fg(t.muted));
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

    #[test]
    fn hints_left_badge_right() {
        let theme = Theme::default();
        let mut term = Terminal::new(TestBackend::new(40, 1)).unwrap();
        term.draw(|f| {
            let bar = StatusBar::new(theme)
                .hints(vec![("q", "quit"), ("?", "help")])
                .right(Some("ollama ✓".into()));
            f.render_widget(bar, f.area());
        })
        .unwrap();
        let buf = term.backend().buffer();
        let text = row(buf, 0);
        assert!(text.starts_with(" q quit  ? help"), "{text:?}");
        // Keys are in the accent colour, actions are not.
        assert_eq!(buf[(1, 0)].symbol(), "q");
        assert_eq!(buf[(1, 0)].fg, theme.accent);
        assert_eq!(buf[(3, 0)].symbol(), "q");
        assert_ne!(buf[(3, 0)].fg, theme.accent);
        assert_eq!(buf[(9, 0)].symbol(), "?");
        assert_eq!(buf[(9, 0)].fg, theme.accent);
        // " ollama ✓ " is 10 columns, flush right.
        assert_eq!(buf[(31, 0)].symbol(), "o");
        assert_eq!(buf[(38, 0)].symbol(), "✓");
        assert_eq!(buf[(30, 0)].bg, theme.selection);
        assert_eq!(buf[(39, 0)].bg, theme.selection);
        assert_ne!(buf[(29, 0)].bg, theme.selection);
    }

    #[test]
    fn tight_row_drops_whole_hints_and_keeps_middle() {
        let mut term = Terminal::new(TestBackend::new(30, 1)).unwrap();
        term.draw(|f| {
            let bar = StatusBar::new(Theme::default())
                .hints(vec![("q", "quit"), ("?", "help"), ("[ ]", "views")])
                .middle(Some("rec".into()))
                .right(Some("ok".into()));
            f.render_widget(bar, f.area());
        })
        .unwrap();
        let text = row(term.backend().buffer(), 0);
        assert!(text.contains("q quit"), "{text:?}");
        assert!(!text.contains("view"), "partial hint pair: {text:?}");
        assert!(text.contains("rec"), "{text:?}");
        assert!(text.ends_with(" ok "), "{text:?}");
    }
}
