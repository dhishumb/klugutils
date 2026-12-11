//! A scrolling tail over [`LogLine`]s, plus [`LogView`], a ready-made
//! "logs" view built on it.

use std::collections::VecDeque;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    buffer::Buffer,
    layout::Rect,
    style::{Modifier, Style},
    widgets::{Block, StatefulWidget, Widget},
};

use super::plain;
use crate::tui::{
    app::{KeyOutcome, View},
    event::LogLine,
    keys::{Key, TYPE, Table, k, quiet},
    text,
    theme::Theme,
};

/// Renders the tail of a log ring: one line per record, `LEVEL target:
/// text`, the level in its colour, cut (not wrapped) to the width so
/// scrolling stays line-for-line.
pub struct LogTail<'a> {
    lines: &'a VecDeque<LogLine>,
    theme: Theme,
    block: Option<Block<'a>>,
    show_target: bool,
}

impl<'a> LogTail<'a> {
    pub fn new(lines: &'a VecDeque<LogLine>, theme: Theme) -> Self {
        Self {
            lines,
            theme,
            block: None,
            show_target: true,
        }
    }

    pub fn block(mut self, block: Block<'a>) -> Self {
        self.block = Some(block);
        self
    }

    pub fn show_target(mut self, show: bool) -> Self {
        self.show_target = show;
        self
    }
}

/// Scroll position and filter. In follow mode (the default) the newest
/// line is always visible; scrolling up leaves it, `G` (or scrolling back
/// to the bottom) returns to it.
#[derive(Clone, Debug)]
pub struct LogTailState {
    follow: bool,
    /// First visible line (index into the filtered lines) when not
    /// following.
    top: usize,
    filter: Option<String>,
    /// From the last render, for key handling between frames.
    last_height: usize,
    last_total: usize,
}

impl Default for LogTailState {
    fn default() -> Self {
        Self {
            follow: true,
            top: 0,
            filter: None,
            last_height: 0,
            last_total: 0,
        }
    }
}

impl LogTailState {
    pub fn following(&self) -> bool {
        self.follow
    }

    /// Jump to the newest line and stay there.
    pub fn follow(&mut self) {
        self.follow = true;
    }

    /// Show only lines whose text or target contains `filter`
    /// (case-insensitive); `None` or `""` shows everything.
    pub fn set_filter(&mut self, filter: Option<String>) {
        self.filter = filter.filter(|f| !f.is_empty());
        self.top = 0;
    }

    pub fn filter(&self) -> Option<&str> {
        self.filter.as_deref()
    }

    /// Whether `line` passes the current filter.
    pub fn matches(&self, line: &LogLine) -> bool {
        let Some(f) = &self.filter else {
            return true;
        };
        let f = f.to_lowercase();
        line.text.to_lowercase().contains(&f) || line.target.to_lowercase().contains(&f)
    }

    /// `j/k` and arrows scroll a line, PageUp/PageDown a screen, `g` /
    /// Home jumps to the oldest line, `G` / End back to follow mode.
    /// Returns whether the key was used.
    pub fn on_key(&mut self, key: KeyEvent) -> bool {
        if !plain(&key) {
            return false;
        }
        let page = self.last_height.max(1) as isize;
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => self.scroll(1),
            KeyCode::Char('k') | KeyCode::Up => self.scroll(-1),
            KeyCode::PageDown => self.scroll(page),
            KeyCode::PageUp => self.scroll(-page),
            KeyCode::Char('g') | KeyCode::Home => {
                self.follow = false;
                self.top = 0;
            }
            KeyCode::Char('G') | KeyCode::End => self.follow = true,
            _ => return false,
        }
        true
    }

    fn max_top(&self) -> usize {
        self.last_total.saturating_sub(self.last_height)
    }

    fn scroll(&mut self, delta: isize) {
        let max_top = self.max_top();
        let cur = if self.follow {
            max_top
        } else {
            self.top.min(max_top)
        };
        let new = cur.saturating_add_signed(delta).min(max_top);
        self.top = new;
        // Scrolling down onto the last page resumes following.
        self.follow = delta > 0 && new == max_top;
    }
}

impl StatefulWidget for LogTail<'_> {
    type State = LogTailState;

    fn render(self, area: Rect, buf: &mut Buffer, state: &mut LogTailState) {
        let inner = match self.block {
            Some(b) => {
                let inner = b.inner(area);
                b.render(area, buf);
                inner
            }
            None => area,
        };
        let shown: Vec<&LogLine> = self.lines.iter().filter(|l| state.matches(l)).collect();
        let height = inner.height as usize;
        state.last_height = height;
        state.last_total = shown.len();
        let max_top = state.max_top();
        let top = if state.follow {
            max_top
        } else {
            state.top.min(max_top)
        };
        state.top = top;

        let t = self.theme;
        let width = inner.width as usize;
        for (row, line) in shown.iter().skip(top).take(height).enumerate() {
            let y = inner.y + row as u16;
            let mut x = inner.x;
            let mut left = width;
            let mut put = |s: &str, style: Style, x: &mut u16, left: &mut usize| {
                if *left == 0 {
                    return;
                }
                let cut = text::truncate(s, *left);
                let (nx, _) = buf.set_stringn(*x, y, &cut, *left, style);
                *left -= (nx - *x) as usize;
                *x = nx;
            };
            let level = format!("{:>5} ", line.level);
            put(
                &level,
                Style::default()
                    .fg(t.level(line.level))
                    .add_modifier(Modifier::BOLD),
                &mut x,
                &mut left,
            );
            if self.show_target {
                put(
                    &format!("{}: ", line.target),
                    Style::default().fg(t.muted),
                    &mut x,
                    &mut left,
                );
            }
            put(&line.text, Style::default().fg(t.fg), &mut x, &mut left);
        }
    }
}

/// Default ring size for [`LogView`].
pub const LOG_VIEW_CAP: usize = 500;

/// A "logs" view: keeps its own ring of the lines the shell fans out via
/// [`View::on_log`] and shows them in a [`LogTail`]. `/` edits the
/// filter inline (Enter keeps it, Esc clears it).
pub struct LogView {
    title: String,
    lines: VecDeque<LogLine>,
    cap: usize,
    state: LogTailState,
    /// The filter being typed, while `/` is active.
    editing: Option<String>,
}

const LOG_ROWS: &[Key] = &[
    k("/", "filter", "filter the log as you type"),
    k("G, End", "follow", "follow the end of the log"),
    quiet("g, Home", "the first line (stops following)"),
    quiet("j/k, Down/Up, PgDn/PgUp", "scroll"),
];

const FILTER_ROWS: &[Key] = &[
    k(
        TYPE,
        "filter",
        "type the filter: lines holding it are shown",
    ),
    quiet("Backspace", "delete the filter's last character"),
    k("Enter", "keep", "keep the filter"),
    k("Esc", "clear", "clear the filter"),
];

/// The logs tab (issei addition).
pub static LOGS: Table = Table {
    here: "logs › log",
    parts: &[LOG_ROWS],
};

/// The logs tab while its filter is typed (issei addition).
pub static FILTER: Table = Table {
    here: "logs › filter",
    parts: &[FILTER_ROWS],
};

impl LogView {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            lines: VecDeque::new(),
            cap: LOG_VIEW_CAP,
            state: LogTailState::default(),
            editing: None,
        }
    }

    pub fn lines(&self) -> &VecDeque<LogLine> {
        &self.lines
    }

    pub fn state(&self) -> &LogTailState {
        &self.state
    }
}

impl<M> View<M> for LogView {
    fn title(&self) -> &str {
        &self.title
    }

    fn render(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let title = match (&self.editing, self.state.filter()) {
            (Some(e), _) => format!(" {} /{e}▏ ", self.title),
            (None, Some(flt)) => format!(" {} /{flt} ", self.title),
            (None, None) if self.state.following() => format!(" {} ", self.title),
            (None, None) => format!(" {} (G to follow) ", self.title),
        };
        let block = Block::bordered()
            .title(title)
            .border_style(Style::default().fg(theme.muted));
        let tail = LogTail::new(&self.lines, *theme).block(block);
        f.render_stateful_widget(tail, area, &mut self.state);
    }

    fn on_key(&mut self, key: KeyEvent) -> KeyOutcome<M> {
        if let Some(edit) = &mut self.editing {
            match key.code {
                KeyCode::Char(c) if plain(&key) => edit.push(c),
                KeyCode::Backspace => {
                    edit.pop();
                }
                KeyCode::Enter => {
                    self.editing = None;
                    return KeyOutcome::Consumed;
                }
                KeyCode::Esc => {
                    self.editing = None;
                    self.state.set_filter(None);
                    return KeyOutcome::Consumed;
                }
                _ => return KeyOutcome::Consumed,
            }
            let f = edit.clone();
            self.state.set_filter(Some(f));
            return KeyOutcome::Consumed;
        }
        if plain(&key) && key.code == KeyCode::Char('/') {
            self.editing = Some(self.state.filter().unwrap_or_default().to_string());
            return KeyOutcome::Consumed;
        }
        if self.state.on_key(key) {
            KeyOutcome::Consumed
        } else {
            KeyOutcome::Pass
        }
    }

    fn on_log(&mut self, line: &LogLine) -> bool {
        self.lines.push_back(line.clone());
        while self.lines.len() > self.cap {
            self.lines.pop_front();
        }
        self.state.matches(line)
    }

    fn keys(&self) -> &'static Table {
        if self.editing.is_some() {
            &FILTER
        } else {
            &LOGS
        }
    }

    fn captures_input(&self) -> bool {
        self.editing.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;
    use ratatui::{Terminal, backend::TestBackend};
    use tracing::Level;

    fn ring(n: usize) -> VecDeque<LogLine> {
        (0..n)
            .map(|i| {
                let lvl = if i % 3 == 0 { Level::WARN } else { Level::INFO };
                LogLine::new(lvl, "t", format!("line {i}"))
            })
            .collect()
    }

    fn screen(term: &Terminal<TestBackend>) -> Vec<String> {
        let buf = term.backend().buffer();
        (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect()
    }

    fn draw(term: &mut Terminal<TestBackend>, lines: &VecDeque<LogLine>, st: &mut LogTailState) {
        term.draw(|f| {
            let w = LogTail::new(lines, Theme::default());
            f.render_stateful_widget(w, f.area(), st);
        })
        .unwrap();
    }

    fn key(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    #[test]
    fn follow_mode_shows_the_last_lines() {
        let mut lines = ring(20);
        let mut st = LogTailState::default();
        let mut term = Terminal::new(TestBackend::new(30, 5)).unwrap();
        draw(&mut term, &lines, &mut st);
        let s = screen(&term);
        assert!(s[0].contains("line 15"), "{s:?}");
        assert!(s[4].contains("line 19"), "{s:?}");
        // Level colouring: line 15 is WARN.
        let theme = Theme::default();
        assert_eq!(term.backend().buffer()[(1, 0)].fg, theme.warn);
        assert_eq!(term.backend().buffer()[(1, 1)].fg, theme.ok);

        // New lines keep the tail in view while following...
        lines.push_back(LogLine::new(Level::INFO, "t", "line 20"));
        draw(&mut term, &lines, &mut st);
        assert!(screen(&term)[4].contains("line 20"));

        // ...scrolling up leaves follow mode and pins the view...
        assert!(st.on_key(key('k')));
        assert!(!st.following());
        lines.push_back(LogLine::new(Level::INFO, "t", "line 21"));
        draw(&mut term, &lines, &mut st);
        let s = screen(&term);
        assert!(s[4].contains("line 19"), "{s:?}");

        // ...and `G` jumps back to the tail.
        assert!(st.on_key(key('G')));
        draw(&mut term, &lines, &mut st);
        assert!(screen(&term)[4].contains("line 21"));
        assert!(st.following());
    }

    #[test]
    fn filter_hides_non_matching_lines() {
        let mut lines = ring(10);
        lines.push_back(LogLine::new(Level::ERROR, "sono::whisper", "model missing"));
        let mut st = LogTailState::default();
        st.set_filter(Some("WHISPER".into()));
        let mut term = Terminal::new(TestBackend::new(40, 4)).unwrap();
        draw(&mut term, &lines, &mut st);
        let s = screen(&term);
        assert!(s[0].contains("model missing"), "{s:?}");
        assert!(s[1..].iter().all(|r| r.trim().is_empty()), "{s:?}");

        st.set_filter(Some("line 7".into()));
        draw(&mut term, &lines, &mut st);
        let s = screen(&term);
        assert!(s[0].contains("line 7"));
        assert!(!s.iter().any(|r| r.contains("line 6")));
    }

    #[test]
    fn log_view_filters_inline_and_captures_input_while_typing() {
        let mut v = LogView::new("logs");
        for l in ring(5) {
            View::<()>::on_log(&mut v, &l);
        }
        let _: KeyOutcome<()> = v.on_key(key('/'));
        assert!(View::<()>::captures_input(&v));
        for c in "line 3".chars() {
            let _: KeyOutcome<()> = v.on_key(key(c));
        }
        assert_eq!(v.state().filter(), Some("line 3"));
        let _: KeyOutcome<()> = v.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(!View::<()>::captures_input(&v));
        assert_eq!(v.state().filter(), Some("line 3"));
    }
}
