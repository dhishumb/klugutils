//! The `?` overlay: every key issei has, by topic.
//!
//! issei addition: the overlay is a [`klug_help::HelpNav`] over
//! [`crate::tui::keys::help`] (the one klugutils layout): topics on the
//! left - `Here: <tab › state>` first, then Type, Shared and one per key
//! table, each with its count - the topic's keys on the right, one line
//! each (the table's short word), and the selected key's full text under
//! them. Typing filters across every topic, each hit naming its topic.
//! Upstream's was a fixed key/action table.

use crossterm::event::{KeyCode, KeyEvent};
use klug_help::{Escape, HelpNav};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Padding, Paragraph, Wrap},
};

use super::plain;
use crate::tui::{
    app::{KeyOutcome, View},
    keys::{self, Key, Table, k, quiet},
    overlay, text,
    theme::Theme,
};

const ROWS: &[Key] = &[
    k(
        "Left, Right, Tab, S-Tab",
        "topic",
        "the previous / next topic",
    ),
    k("Up, Down", "move", "the previous / next key"),
    quiet(
        "PgUp, PgDn, Home, End",
        "a page up / down, the first / last key",
    ),
    k(
        keys::TYPE,
        "filter",
        "filter every topic: every word must match",
    ),
    quiet("Backspace", "delete the filter's last character"),
    k("Esc", "clear", "clear the filter; with none, close"),
    k("Enter, ?", "close", "close (with no filter typed)"),
];

/// The help overlay's keys.
pub static KEYS: Table = Table {
    here: "popup › help",
    parts: &[ROWS],
};

/// Widest the topics column gets.
const TOPICS_W: u16 = 30;

/// The help overlay. Every key it does not use is swallowed so it cannot
/// act on the view underneath.
pub struct Help {
    title: String,
    help: klug_help::Help,
    nav: HelpNav,
    /// Rows the last frame had room for (a page).
    page: usize,
}

impl Help {
    /// The whole help, opened on `here` (a table's `tab › state`).
    pub fn open(title: impl Into<String>, here: &str) -> Self {
        let here = (!here.is_empty()).then_some(here);
        Self {
            title: title.into(),
            help: keys::help(),
            nav: HelpNav::new(here),
            page: 10,
        }
    }

    /// The whole help, unfiltered.
    pub fn help(&self) -> &klug_help::Help {
        &self.help
    }

    /// Where the overlay is: topic, row, filter.
    pub fn nav(&self) -> &HelpNav {
        &self.nav
    }

    /// What it shows now.
    pub fn visible(&self) -> klug_help::Visible<'_> {
        self.nav.visible(&self.help)
    }

    fn topic_lines(&self, theme: &Theme, height: usize, width: usize) -> Vec<Line<'static>> {
        let v = self.visible();
        let filtering = self.nav.filtering();
        let sel = v.topic.unwrap_or(0);
        let skip = if filtering {
            0
        } else {
            (sel + 1).saturating_sub(height)
        };
        v.topics
            .iter()
            .enumerate()
            .skip(skip)
            .take(height)
            .map(|(i, t)| {
                let count = format!(" {}", t.count);
                let name = text::truncate(&t.title, width.saturating_sub(count.len() + 1));
                let pad = width.saturating_sub(text::width(&name) + count.len());
                let style = if !filtering && i == sel {
                    Style::default()
                        .bg(theme.selection)
                        .add_modifier(Modifier::BOLD)
                } else if filtering && t.count == 0 || t.here && filtering {
                    Style::default().fg(theme.muted)
                } else if t.here {
                    Style::default().fg(theme.accent)
                } else {
                    Style::default()
                };
                Line::from(vec![
                    Span::styled(format!("{name}{}", " ".repeat(pad)), style),
                    Span::styled(count, style.fg(theme.muted)),
                ])
            })
            .collect()
    }

    fn row_lines(&mut self, theme: &Theme, height: usize, width: usize) -> Vec<Line<'static>> {
        let filtering = self.nav.filtering();
        let v = self.nav.visible(&self.help);
        if v.rows.is_empty() {
            let what = if filtering {
                format!("nothing matches `{}`", self.nav.filter)
            } else {
                "no keys".to_string()
            };
            return vec![Line::from(Span::styled(
                what,
                Style::default().fg(theme.muted),
            ))];
        }
        let key_w = v
            .rows
            .iter()
            .map(|h| text::width(&h.row.keys))
            .max()
            .unwrap_or(0)
            .min(width / 2);
        let skip = (v.row + 1).saturating_sub(height);
        v.rows
            .iter()
            .enumerate()
            .skip(skip)
            .take(height)
            .map(|(i, h)| {
                let base = if i == v.row {
                    Style::default().bg(theme.selection)
                } else {
                    Style::default()
                };
                let keys = text::truncate(&h.row.keys, key_w);
                let pad = " ".repeat(key_w.saturating_sub(text::width(&keys)) + 2);
                let mut spans = vec![
                    Span::styled(keys, base.fg(theme.accent).add_modifier(Modifier::BOLD)),
                    Span::styled(pad, base),
                    Span::styled(keys::short_of(h.row).to_string(), base),
                ];
                if filtering {
                    spans.push(Span::styled(format!("  {}", h.topic), base.fg(theme.muted)));
                }
                crate::tui::views::fit_line(Line::from(spans), width)
            })
            .collect()
    }
}

impl<M> View<M> for Help {
    fn title(&self) -> &str {
        &self.title
    }

    fn keys(&self) -> &'static Table {
        &KEYS
    }

    fn captures_input(&self) -> bool {
        true
    }

    fn render(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let w = area.width.saturating_sub(4).min(120);
        let h = area.height.saturating_sub(2).min(40);
        let r = overlay::centered(area, w, h);
        overlay::clear(f, r, theme);
        let block = Block::bordered()
            .title(format!(" {} ", self.title))
            .title_top(Line::from(" Esc close ").right_aligned())
            .border_style(Style::default().fg(theme.accent))
            .padding(Padding::horizontal(1));
        let inner = block.inner(r);
        f.render_widget(block, r);
        let [filter, body, detail] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(2),
        ])
        .areas(inner);
        let line = if self.nav.filtering() {
            Line::from(vec![
                Span::styled("filter: ", Style::default().fg(theme.muted)),
                Span::raw(self.nav.filter.clone()),
                Span::styled("_", Style::default().fg(theme.accent)),
            ])
        } else {
            Line::from(Span::styled(
                "type to filter   Left/Right topic   Up/Down key",
                Style::default().fg(theme.muted),
            ))
        };
        f.render_widget(Paragraph::new(line), filter);
        let [topics, rows] = Layout::horizontal([
            Constraint::Length(TOPICS_W.min(body.width / 3)),
            Constraint::Min(10),
        ])
        .areas(body);
        let rows = Rect {
            x: rows.x + 1,
            width: rows.width.saturating_sub(1),
            ..rows
        };
        let height = body.height as usize;
        self.page = height.max(1);
        let tl = self.topic_lines(theme, height, topics.width as usize);
        f.render_widget(Paragraph::new(tl), topics);
        let rl = self.row_lines(theme, height, rows.width as usize);
        f.render_widget(Paragraph::new(rl), rows);
        let v = self.visible();
        let full = v
            .rows
            .get(v.row)
            .map(|h| format!("{}: {}", h.row.keys, h.row.what))
            .unwrap_or_default();
        f.render_widget(
            Paragraph::new(Span::styled(full, Style::default().fg(theme.muted)))
                .wrap(Wrap { trim: true }),
            detail,
        );
    }

    fn on_key(&mut self, key: KeyEvent) -> KeyOutcome<M> {
        if !plain(&key) {
            return KeyOutcome::Consumed;
        }
        let page = self.page.max(1);
        let typed = self.nav.filtering();
        match key.code {
            KeyCode::Esc => {
                if self.nav.clear_or_close() == Escape::Closed {
                    return KeyOutcome::Close;
                }
            }
            KeyCode::Enter | KeyCode::Char('?') if !typed => return KeyOutcome::Close,
            KeyCode::Right | KeyCode::Tab => self.nav.next_topic(&self.help),
            KeyCode::Left | KeyCode::BackTab => self.nav.prev_topic(&self.help),
            KeyCode::Down => self.nav.down(&self.help, 1),
            KeyCode::Up => self.nav.up(1),
            KeyCode::PageDown => self.nav.page_down(&self.help, page),
            KeyCode::PageUp => self.nav.page_up(page),
            KeyCode::Home => self.nav.first(),
            KeyCode::End => self.nav.last(&self.help),
            KeyCode::Backspace => self.nav.backspace(),
            KeyCode::Char(c) => self.nav.type_char(c),
            _ => {}
        }
        KeyOutcome::Consumed
    }

    fn on_paste(&mut self, s: &str) -> bool {
        self.nav.type_str(s);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;
    use ratatui::{Terminal, backend::TestBackend};

    fn press(h: &mut Help, c: KeyCode) -> KeyOutcome<()> {
        h.on_key(KeyEvent::new(c, KeyModifiers::NONE))
    }

    fn draw(h: &mut Help, w: u16, ht: u16) -> String {
        let mut term = Terminal::new(TestBackend::new(w, ht)).unwrap();
        term.draw(|f| View::<()>::render(h, f, f.area(), &Theme::default()))
            .unwrap();
        let buf = term.backend().buffer();
        (0..ht)
            .map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// It opens on Here, with that table's rows; Right / Tab / Left
    /// change the topic; Up / Down move and the detail line follows.
    #[test]
    fn opens_on_here_and_moves_by_topic_and_row() {
        let mut h = Help::open("keys: run", "run › apps");
        let v = h.visible();
        assert_eq!(v.topics[0].title, "Here: run › apps");
        assert_eq!(v.topic, Some(0));
        assert_eq!(v.rows[0].row.keys, "Enter");
        let s = draw(&mut h, 100, 30);
        assert!(s.contains("Here: run › apps"), "{s}");
        assert!(s.contains("Enter: run the app"), "{s}");
        press(&mut h, KeyCode::Down);
        assert_eq!(h.visible().row, 1);
        press(&mut h, KeyCode::Right);
        assert_eq!(h.visible().topics[h.visible().topic.unwrap()].name, "Type");
        press(&mut h, KeyCode::Tab);
        assert_eq!(
            h.visible().topics[h.visible().topic.unwrap()].name,
            "Shared"
        );
        press(&mut h, KeyCode::Left);
        press(&mut h, KeyCode::BackTab);
        assert_eq!(h.visible().topic, Some(0));
    }

    /// Typing filters across topics, each hit with its topic; Esc
    /// clears, then closes; `?` is filter text while typing.
    #[test]
    fn typing_filters_every_topic_and_esc_clears_then_closes() {
        let mut h = Help::open("keys: env", "env › grid");
        for c in "mask secret".chars() {
            press(&mut h, KeyCode::Char(c));
        }
        let v = h.visible();
        assert!(v.topic.is_none());
        let topics: Vec<&str> = v.rows.iter().map(|r| r.topic.as_str()).collect();
        assert!(topics.contains(&"env › grid"), "{topics:?}");
        assert!(topics.contains(&"env › master"), "{topics:?}");
        let s = draw(&mut h, 120, 30);
        assert!(s.contains("filter: mask secret_"), "{s}");
        assert!(s.contains("env › master"), "{s}");
        assert!(matches!(
            press(&mut h, KeyCode::Char('?')),
            KeyOutcome::Consumed
        ));
        assert!(matches!(press(&mut h, KeyCode::Esc), KeyOutcome::Consumed));
        assert!(!h.nav().filtering());
        assert!(matches!(press(&mut h, KeyCode::Esc), KeyOutcome::Close));
    }

    #[test]
    fn nothing_matching_says_so() {
        let mut h = Help::open("keys", "");
        for c in "zzqx".chars() {
            press(&mut h, KeyCode::Char(c));
        }
        assert!(draw(&mut h, 90, 20).contains("nothing matches `zzqx`"));
        assert!(matches!(
            press(&mut h, KeyCode::Enter),
            KeyOutcome::Consumed
        ));
    }
}
