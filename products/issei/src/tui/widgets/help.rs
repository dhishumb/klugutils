//! The `?` overlay: every key the focused view and the shell offer.
//!
//! issei addition: the overlay shows a [`klug_help::Help`] (Type, Shared
//! keys, Issei keys: the one klugutils layout, built by
//! [`crate::tui::keys::help`]), filtered as you type and scrolled with the
//! arrows when it does not fit. Upstream's was a fixed key/action table.

use crossterm::event::{KeyCode, KeyEvent};
use klug_help::Line as HelpLine;
use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Padding, Paragraph},
};

use super::plain;
use crate::tui::{
    app::{KeyOutcome, View},
    keys, overlay, text,
    theme::Theme,
};

/// The help overlay. Printable keys filter it (every word typed must
/// match), Backspace edits the filter, Esc clears it and then closes, `?`
/// and Enter close it while the filter is empty; the arrows, PgUp / PgDn
/// and Home / End scroll. Every other key is swallowed so it cannot act
/// on the view underneath.
pub struct Help {
    title: String,
    help: klug_help::Help,
    query: String,
    scroll: usize,
    /// Rows of help the last frame had room for (a page).
    page: usize,
}

impl Help {
    /// A popup view's own `?` (Browse): its hints as Issei keys, what can
    /// be typed from it, and `?`. `title` is `keys: <view>`.
    pub fn new(title: impl Into<String>, hints: Vec<(&'static str, &'static str)>) -> Self {
        let title = title.into();
        let view = title.strip_prefix("keys: ").unwrap_or(&title).to_string();
        Self::with(title, keys::help(&view, &hints, false))
    }

    /// The overlay over a help already built (the shell's `?`).
    pub fn with(title: impl Into<String>, help: klug_help::Help) -> Self {
        Self {
            title: title.into(),
            help,
            query: String::new(),
            scroll: 0,
            page: 0,
        }
    }

    /// The whole help, unfiltered.
    pub fn help(&self) -> &klug_help::Help {
        &self.help
    }

    /// What has been typed.
    pub fn query(&self) -> &str {
        &self.query
    }

    /// The help the filter leaves.
    pub fn shown(&self) -> klug_help::Help {
        self.help.filter(&self.query)
    }

    /// The first line shown.
    pub fn scroll(&self) -> usize {
        self.scroll
    }

    fn styled(help: &klug_help::Help, theme: &Theme) -> Vec<Line<'static>> {
        let col = help.key_column();
        help.lines()
            .into_iter()
            .map(|l| match l {
                HelpLine::Heading(t) => Line::from(Span::styled(
                    t,
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                )),
                HelpLine::Group(g) => Line::from(Span::styled(
                    format!("  {g}"),
                    Style::default().add_modifier(Modifier::BOLD),
                )),
                HelpLine::Key { keys, what, nested } => {
                    let pad = if nested { 4 } else { 2 };
                    let gap = col.saturating_sub(pad + text::width(&keys)) + 2;
                    Line::from(vec![
                        Span::raw(" ".repeat(pad)),
                        Span::styled(keys, Style::default().fg(theme.accent)),
                        Span::raw(" ".repeat(gap)),
                        Span::styled(what, Style::default().fg(theme.fg)),
                    ])
                }
            })
            .collect()
    }

    fn scroll_by(&mut self, down: bool, n: usize) {
        self.scroll = if down {
            self.scroll.saturating_add(n)
        } else {
            self.scroll.saturating_sub(n)
        };
    }
}

impl<M> View<M> for Help {
    fn title(&self) -> &str {
        &self.title
    }

    fn render(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        // Sized by the whole help, so the box stays put while filtering.
        let full = self.help.lines();
        let natural = self
            .help
            .render(usize::MAX)
            .lines()
            .map(text::width)
            .max()
            .unwrap_or(0);
        // Borders (2) + padding (2), at least wide enough for the title.
        let w = (natural + 4).max(text::width(&self.title) + 20);
        // Borders (2) + the filter line (1).
        let h = full.len() + 3;
        let r = overlay::centered(
            area,
            w.min(u16::MAX as usize) as u16,
            h.min(u16::MAX as usize) as u16,
        );
        overlay::clear(f, r, theme);
        let shown = self.shown();
        let lines = Self::styled(&shown, theme);
        let inner_h = r.height.saturating_sub(2) as usize;
        let body = inner_h.saturating_sub(1);
        self.page = body.max(1);
        self.scroll = self.scroll.min(lines.len().saturating_sub(body));
        let mut block = Block::bordered()
            .title(format!(" {} ", self.title))
            .title_top(Line::from(" Esc close ").right_aligned())
            .border_style(Style::default().fg(theme.accent))
            .padding(Padding::horizontal(1));
        if lines.len() > body {
            let last = (self.scroll + body).min(lines.len());
            block = block.title_bottom(
                Line::from(format!(
                    " {}-{} of {}, arrows scroll ",
                    self.scroll + 1,
                    last,
                    lines.len()
                ))
                .right_aligned(),
            );
        }
        let inner = block.inner(r);
        f.render_widget(block, r);
        let filter = if self.query.is_empty() {
            Line::from(Span::styled(
                "type to filter",
                Style::default().fg(theme.muted),
            ))
        } else {
            Line::from(vec![
                Span::styled("filter: ", Style::default().fg(theme.muted)),
                Span::raw(self.query.clone()),
                Span::styled("_", Style::default().fg(theme.accent)),
            ])
        };
        let mut out = vec![filter];
        if lines.is_empty() {
            out.push(Line::from(Span::styled(
                format!("nothing matches `{}`", self.query),
                Style::default().fg(theme.muted),
            )));
        }
        out.extend(lines.into_iter().skip(self.scroll).take(body));
        f.render_widget(Paragraph::new(out), inner);
    }

    fn on_key(&mut self, key: KeyEvent) -> KeyOutcome<M> {
        if !plain(&key) {
            return KeyOutcome::Consumed;
        }
        let page = self.page.max(1);
        match key.code {
            KeyCode::Esc if !self.query.is_empty() => {
                self.query.clear();
                self.scroll = 0;
            }
            KeyCode::Esc => return KeyOutcome::Close,
            KeyCode::Enter | KeyCode::Char('?') if self.query.is_empty() => {
                return KeyOutcome::Close;
            }
            KeyCode::Backspace => {
                self.query.pop();
                self.scroll = 0;
            }
            KeyCode::Char(c) => {
                self.query.push(c);
                self.scroll = 0;
            }
            KeyCode::Down => self.scroll_by(true, 1),
            KeyCode::Up => self.scroll_by(false, 1),
            KeyCode::PageDown => self.scroll_by(true, page),
            KeyCode::PageUp => self.scroll_by(false, page),
            KeyCode::Home => self.scroll = 0,
            // `render` brings it back to the last page.
            KeyCode::End => self.scroll = usize::MAX,
            _ => {}
        }
        KeyOutcome::Consumed
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("type", "filter"),
            ("arrows PgUp PgDn", "scroll"),
            ("Esc", "clear / close"),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;
    use ratatui::{Terminal, backend::TestBackend};

    fn k(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    fn press(h: &mut Help, c: KeyCode) -> KeyOutcome<()> {
        <Help as View<()>>::on_key(h, k(c))
    }

    fn draw(h: &mut Help, w: u16, ht: u16) -> String {
        let mut term = Terminal::new(TestBackend::new(w, ht)).unwrap();
        term.draw(|f| <Help as View<()>>::render(h, f, f.area(), &Theme::default()))
            .unwrap();
        let buf = term.backend().buffer();
        (0..ht)
            .map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn sample() -> Help {
        Help::with(
            "keys: env",
            keys::help("env", &[("a", "add key"), ("d", "delete key")], true),
        )
    }

    #[test]
    fn typing_filters_backspace_edits_esc_clears_then_closes() {
        let mut h = sample();
        for c in "quit".chars() {
            assert!(matches!(
                press(&mut h, KeyCode::Char(c)),
                KeyOutcome::Consumed
            ));
        }
        assert_eq!(h.query(), "quit");
        assert!(h.shown().covers("q") && !h.shown().covers("d"));
        press(&mut h, KeyCode::Backspace);
        assert_eq!(h.query(), "qui");
        // `?` is filter text while something is typed.
        press(&mut h, KeyCode::Char('?'));
        assert_eq!(h.query(), "qui?");
        assert!(matches!(press(&mut h, KeyCode::Esc), KeyOutcome::Consumed));
        assert_eq!(h.query(), "");
        assert!(matches!(press(&mut h, KeyCode::Esc), KeyOutcome::Close));
        assert!(matches!(
            press(&mut h, KeyCode::Char('?')),
            KeyOutcome::Close
        ));
        assert!(matches!(press(&mut h, KeyCode::Enter), KeyOutcome::Close));
    }

    #[test]
    fn scrolls_when_it_does_not_fit() {
        let mut h = sample();
        let tall = draw(&mut h, 100, 60);
        assert!(
            !tall.contains("arrows scroll"),
            "fits: no position shown\n{tall}"
        );
        let short = draw(&mut h, 100, 12);
        // 12 rows: two borders, the filter line, nine of help.
        assert!(short.contains(" 1-9 of 25, arrows scroll "), "{short}");
        assert!(short.contains("│ Type"), "{short}");
        press(&mut h, KeyCode::PageDown);
        let paged = draw(&mut h, 100, 12);
        assert!(paged.contains(" 10-18 of 25"), "{paged}");
        assert!(!paged.contains("│ Type"), "{paged}");
        press(&mut h, KeyCode::Up);
        assert!(draw(&mut h, 100, 12).contains(" 9-17 of 25"));
        press(&mut h, KeyCode::End);
        let end = draw(&mut h, 100, 12);
        assert!(end.contains(" 17-25 of 25"), "{end}");
        assert!(end.contains("back; closes a popup"), "the last row: {end}");
        press(&mut h, KeyCode::Home);
        assert_eq!(h.scroll(), 0);
        // Typing starts at the top again.
        press(&mut h, KeyCode::Down);
        press(&mut h, KeyCode::Char('t'));
        assert_eq!(h.scroll(), 0);
    }

    #[test]
    fn nothing_matching_says_so() {
        let mut h = sample();
        for c in "zzqx".chars() {
            press(&mut h, KeyCode::Char(c));
        }
        assert!(h.shown().is_empty());
        assert!(draw(&mut h, 100, 30).contains("nothing matches `zzqx`"));
    }

    #[test]
    fn a_popups_own_help_is_the_same_layout() {
        let h = Help::new("keys: browse", vec![("Enter", "add selected")]);
        let text = h.shown().render(100);
        assert!(text.starts_with("Type\n"), "{text}");
        assert!(text.contains("Issei keys\n  Browse\n"), "{text}");
    }
}
