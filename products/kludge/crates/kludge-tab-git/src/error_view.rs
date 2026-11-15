//! The error view: a failed write's whole output (a pre-commit hook's
//! report, a rejected push) in a popup over the tab body, a read-only
//! vim viewer (`ViewerKeys` over the lines, as the ship pipeline's
//! output pane). It opens by itself when a failure's text has more than
//! one line; a one-line failure stays on the footer. `ge` reopens the
//! last one from any pane but the Log (whose `g` is reset).

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};

use kludge_buffer::viewer::{ViewerAct, ViewerKeys};

use super::{GitTab, Pane, centered};

/// The error view's keys (Here and the `?` modal).
pub(crate) const KEYS: &[(&str, &str)] = &[
    (
        "j k gg G PgUp PgDn zz",
        "move through the output (read-only; h l w b e 0 $ and counts too)",
    ),
    ("/ ? n N", "search the output"),
    (
        "v / V, y / yy / Y",
        "select, copy the selection / the line / the whole output",
    ),
    ("Esc", "drop the selection, else close"),
    ("q", "close"),
    ("ge", "reopen the last error later (any pane but the Log)"),
];

/// The popup's footer while nothing is typed.
const FOOTER: &str = " Esc / q close  y yank  / search ";

/// `text` on one line: its non-empty lines joined with ` | ` (a load's
/// error, which never opens the view).
pub(crate) fn one_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" | ")
}

/// The footer line for an error: itself when it is one line, else its
/// first line and how much more `ge` shows.
pub(crate) fn footer_text(msg: &str) -> String {
    let n = msg.lines().count();
    if n <= 1 {
        return msg.to_string();
    }
    let first = msg.lines().next().unwrap_or_default();
    format!("{first} ({n} lines - ge)")
}

/// The open error view.
pub(crate) struct ErrorUi {
    /// The error's first line (the popup's title).
    pub title: String,
    /// The rest (all of it for a one-line error).
    pub lines: Vec<String>,
    pub keys: ViewerKeys,
    /// Cursor row in `lines`.
    pub row: usize,
    scroll: usize,
    /// Body rows at the last render (`PgUp` / `PgDn`, `zz`).
    viewport: usize,
    /// The `/` (or `?`) prompt while typed.
    pub search: Option<String>,
    search_back: bool,
    last_search: Option<(String, bool)>,
    /// A one-shot note in the footer (`yanked 2 line(s)`, `not found`).
    pub message: Option<String>,
}

/// What a key asks of the tab.
pub(crate) enum ErrorKey {
    Stay,
    Close,
    Copy { text: String, lines: usize },
}

impl ErrorUi {
    /// The view over `text`: title = its first line, body = the rest.
    pub fn new(text: &str) -> Self {
        let all: Vec<String> = text.lines().map(|l| l.replace('\t', "    ")).collect();
        let title = all.first().cloned().unwrap_or_default();
        let lines = if all.len() > 1 {
            all[1..].to_vec()
        } else {
            all
        };
        Self {
            title,
            lines,
            keys: ViewerKeys::default(),
            row: 0,
            scroll: 0,
            viewport: 10,
            search: None,
            search_back: false,
            last_search: None,
            message: None,
        }
    }

    /// A terminal paste: the search prompt takes its first line.
    pub fn paste(&mut self, text: &str) {
        if let Some(q) = self.search.as_mut() {
            q.push_str(text.lines().next().unwrap_or_default());
        }
    }

    /// One key.
    pub fn key(&mut self, key: &KeyEvent) -> ErrorKey {
        self.message = None;
        if let Some(q) = self.search.as_mut() {
            match key.code {
                KeyCode::Esc => self.search = None,
                KeyCode::Enter => {
                    let q = std::mem::take(q);
                    self.search = None;
                    if !q.is_empty() {
                        self.find(&q, self.search_back);
                        self.last_search = Some((q, self.search_back));
                    }
                }
                KeyCode::Backspace => {
                    q.pop();
                }
                KeyCode::Char(c)
                    if !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                {
                    q.push(c)
                }
                _ => {}
            }
            return ErrorKey::Stay;
        }
        let idle = self.keys.sel.is_none() && !self.keys.is_pending();
        match key.code {
            KeyCode::Esc if idle => return ErrorKey::Close,
            KeyCode::Char('q') if !self.keys.is_pending() => return ErrorKey::Close,
            _ => {}
        }
        let page = self.viewport.saturating_sub(1).max(1);
        let mut keys = std::mem::take(&mut self.keys);
        let mut row = self.row;
        let act = keys.key(key, &mut row, &self.lines, page);
        self.keys = keys;
        self.row = row;
        match act {
            ViewerAct::Yank { text, lines } => ErrorKey::Copy { text, lines },
            ViewerAct::YankAll => ErrorKey::Copy {
                text: self.lines.join("\n"),
                lines: self.lines.len(),
            },
            ViewerAct::Search { back } => {
                self.search = Some(String::new());
                self.search_back = back;
                ErrorKey::Stay
            }
            ViewerAct::Next { back } => {
                if let Some((q, was_back)) = self.last_search.clone() {
                    self.find(&q, was_back != back);
                }
                ErrorKey::Stay
            }
            ViewerAct::Chord('z', 'z') => {
                self.scroll = self.row.saturating_sub(self.viewport / 2);
                ErrorKey::Stay
            }
            _ => ErrorKey::Stay,
        }
    }

    /// The cursor to the next row matching `q` (smart case, wrapping),
    /// backward when `back`.
    fn find(&mut self, q: &str, back: bool) {
        let n = self.lines.len();
        if n == 0 {
            return;
        }
        let smart = q.chars().any(char::is_uppercase);
        let needle = if smart {
            q.to_string()
        } else {
            q.to_lowercase()
        };
        for d in 1..=n {
            let i = if back {
                (self.row + n - d % n) % n
            } else {
                (self.row + d) % n
            };
            let line = &self.lines[i];
            let hit = if smart {
                line.find(&needle)
            } else {
                line.to_lowercase().find(&needle)
            };
            if let Some(b) = hit {
                self.row = i;
                // `b` is a byte offset into the folded text: count chars
                // up to it, never slicing at a non-boundary.
                self.keys.col = line.get(..b).map_or(0, |s| s.chars().count());
                return;
            }
        }
        self.message = Some(format!("not found: {q}"));
    }

    /// The popup's title, cut to `width` cells.
    fn title_text(&self, width: usize) -> String {
        let t = format!(" git | {} ", self.title);
        if t.chars().count() <= width {
            return t;
        }
        let keep = width.saturating_sub(4);
        format!("{}... ", t.chars().take(keep).collect::<String>())
    }

    fn render(&mut self, frame: &mut Frame, full: Rect) {
        let area = centered(full, 80, 70);
        kludge_tab_api::overlay::clear(frame, area);
        let red = Style::default().fg(Color::LightRed);
        let block = Block::default()
            .borders(Borders::ALL)
            .title(Span::styled(
                self.title_text(area.width.saturating_sub(2) as usize),
                red.add_modifier(Modifier::BOLD),
            ))
            .border_style(red);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        if inner.height == 0 || inner.width == 0 {
            return;
        }
        let h = inner.height.saturating_sub(1).max(1) as usize;
        self.viewport = h;
        let last = self.lines.len().saturating_sub(1);
        self.row = self.row.min(last);
        if self.row < self.scroll {
            self.scroll = self.row;
        } else if self.row >= self.scroll + h {
            self.scroll = self.row + 1 - h;
        }
        let width = inner.width as usize;
        // Sideways so the cursor's column stays on screen.
        let left = self.keys.col.saturating_sub(width.saturating_sub(1));
        let sel = self.keys.row_range(self.row);
        let mut out: Vec<Line> = self
            .lines
            .iter()
            .enumerate()
            .skip(self.scroll)
            .take(h)
            .map(|(i, l)| {
                let text: String = l.chars().skip(left).take(width).collect();
                let mut st = Style::default().fg(Color::Gray);
                if sel.is_some_and(|(a, b)| i >= a && i <= b) {
                    st = st.bg(Color::Blue);
                }
                if i != self.row {
                    return Line::from(Span::styled(text, st));
                }
                let c = self.keys.col.saturating_sub(left).min(text.chars().count());
                let a: String = text.chars().take(c).collect();
                let mut rest = text.chars().skip(c);
                let cur = rest.next().map_or(" ".to_string(), |c| c.to_string());
                Line::from(vec![
                    Span::styled(a, st),
                    Span::styled(cur, st.add_modifier(Modifier::REVERSED)),
                    Span::styled(rest.collect::<String>(), st),
                ])
            })
            .collect();
        while out.len() < h {
            out.push(Line::raw(""));
        }
        let footer = if let Some(q) = &self.search {
            Span::styled(
                format!(" {}{q}", if self.search_back { '?' } else { '/' }),
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            )
        } else if let Some(m) = &self.message {
            Span::styled(format!(" {m}"), Style::default().fg(Color::LightYellow))
        } else {
            Span::styled(FOOTER, Style::default().fg(Color::DarkGray))
        };
        out.push(Line::from(footer));
        frame.render_widget(Paragraph::new(out), inner);
    }
}

impl GitTab {
    /// A failure: kept for `ge`, on the footer (its first line and the
    /// count when there is more), and the view opened when it has more
    /// than one line.
    pub(crate) fn note_error(&mut self, msg: String) {
        self.last_status_msg = Some(footer_text(&msg));
        if msg.lines().count() > 1 {
            self.pending_g = false;
            self.error_ui = Some(ErrorUi::new(&msg));
        }
        self.last_error = Some(msg);
    }

    /// `ge`: the last error in the view again.
    pub(crate) fn reopen_error(&mut self) {
        match &self.last_error {
            Some(msg) => self.error_ui = Some(ErrorUi::new(msg)),
            None => self.last_status_msg = Some("no git error recorded".into()),
        }
    }

    /// The `ge` chord in the list panes (the Log's `g` is reset): a `g`
    /// waits, `e` then reopens the error; any other key drops the `g`
    /// and goes on as usual. True when the key was taken.
    pub(crate) fn error_chord_key(&mut self, key: &KeyEvent) -> bool {
        let plain = !key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        if std::mem::take(&mut self.pending_g) {
            if plain && key.code == KeyCode::Char('e') {
                self.reopen_error();
                return true;
            }
            return false;
        }
        if plain && key.code == KeyCode::Char('g') && self.focus != Pane::Log {
            self.pending_g = true;
            return true;
        }
        false
    }

    /// A key while the error view is open.
    pub(crate) fn handle_error_key(&mut self, key: &KeyEvent) {
        let Some(ui) = self.error_ui.as_mut() else {
            return;
        };
        match ui.key(key) {
            ErrorKey::Stay => {}
            ErrorKey::Close => self.error_ui = None,
            ErrorKey::Copy { text, lines } => {
                let note = match (self.clipboard)(&text) {
                    Ok(()) => format!("yanked {lines} line(s)"),
                    Err(e) => e,
                };
                if let Some(ui) = self.error_ui.as_mut() {
                    ui.message = Some(note);
                }
                self.last_copied = Some(text);
            }
        }
    }

    /// The error view over the tab body, when open.
    pub(crate) fn render_error_view(&mut self, frame: &mut Frame, area: Rect) {
        if let Some(ui) = self.error_ui.as_mut() {
            ui.render(frame, area);
        }
    }

    /// Open the error view on `text` as a failure would (the glyph
    /// guard's fixture; not used by the tab itself).
    pub fn show_sample_error(&mut self, text: &str) {
        self.note_error(text.to_string());
    }
}
