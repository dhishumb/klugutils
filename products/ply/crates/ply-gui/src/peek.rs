//! The peek (`⌘g p`, `⌘g P`): another pane of this session, live, over
//! the focused one, and one line typed to it, without leaving the pane
//! you are in. The common case is a Claude session in another tab that
//! finished or is asking something: read it, answer it, carry on.
//!
//! The peek is a view, not a pane. It draws the window's own replica of
//! the other pane (`State::panes` keeps one for every pane of the
//! session, every tab's) at that pane's own size, cropped to what fits
//! and never resized, focused or re-laid out; plyd only hears which pane
//! it shows (`ClientMsg::Peek`), so a look clears that pane's mark as
//! showing its tab would. Nothing of it is saved, and nothing is kept
//! once it closes.
//!
//! Keys typed while it is open go to it, never to a pane. The one way to
//! a pane is the send field: `i` or Enter opens it, Enter sends the line
//! and a Return as one `SendInputTo` to the peeked pane alone (never
//! `SendInput`, which a synchronized tab copies into its other panes).
//!
//! This module is the model, pure: the picker's order, the keys, the
//! crop, the panel's geometry in cells and its text. `app.rs` wires it,
//! `render.rs` draws it.

use std::ops::Range;
use std::time::Instant;

use ply_mux::Rect;
use ply_protocol::{Mark, PaneId};

/// One pane the peek can show: what its picker row says and how it sorts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub pane: PaneId,
    /// Its tab, 0-based.
    pub tab: usize,
    /// The tab as the strip names it (`Tab 2` when unnamed).
    pub tab_name: String,
    /// Its foreground program (`claude`, `zsh`); empty when unknown.
    pub process: String,
    /// The pane's label, else the title its program set.
    pub title: String,
    /// Where it is working, for the title strip (`~/src/x`).
    pub cwd: String,
    pub mark: Option<Mark>,
    /// When this window first saw its current mark.
    pub marked_at: Option<Instant>,
    /// When it last printed anything.
    pub active_at: Option<Instant>,
}

/// The panes to offer, best first: never the focused pane; the marked
/// ones (finished, failed, asking) first, newest mark first; then the
/// most recently active; then tab order, so the list holds still.
pub fn order(mut c: Vec<Candidate>, focused: Option<PaneId>) -> Vec<Candidate> {
    c.retain(|x| Some(x.pane) != focused);
    c.sort_by(|a, b| {
        b.mark
            .is_some()
            .cmp(&a.mark.is_some())
            .then_with(|| b.marked_at.cmp(&a.marked_at))
            .then_with(|| b.active_at.cmp(&a.active_at))
            .then_with(|| (a.tab, a.pane).cmp(&(b.tab, b.pane)))
    });
    c
}

/// `⌘g P`: the pane with the newest mark, from an `order`ed list.
pub fn newest_marked(ordered: &[Candidate]) -> Option<PaneId> {
    ordered.first().filter(|c| c.mark.is_some()).map(|c| c.pane)
}

/// `peek <tab name>`: the best pane of the tab so named (its name, any
/// case, or its number), from an `order`ed list.
pub fn in_tab(ordered: &[Candidate], name: &str) -> Option<PaneId> {
    let want = name.trim();
    let number = want
        .strip_prefix("tab ")
        .or(Some(want))
        .and_then(|n| n.trim().parse::<usize>().ok());
    ordered
        .iter()
        .find(|c| c.tab_name.eq_ignore_ascii_case(want) || number == Some(c.tab + 1))
        .map(|c| c.pane)
}

/// A picker row: `tab · process · title`, the mark after it.
pub fn row_text(c: &Candidate) -> String {
    let mut parts = vec![c.tab_name.as_str()];
    if !c.process.is_empty() {
        parts.push(&c.process);
    }
    if !c.title.is_empty() && c.title != c.process {
        parts.push(&c.title);
    }
    parts.join(" · ")
}

/// The rows a query keeps: those holding every word of it, any case.
pub fn filter<'a>(ordered: &'a [Candidate], query: &str) -> Vec<&'a Candidate> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    ordered
        .iter()
        .filter(|c| {
            let text = row_text(c).to_lowercase();
            words.iter().all(|w| text.contains(w.as_str()))
        })
        .collect()
}

/// A one-line editor's text and its cursor (a byte offset).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Field {
    pub text: String,
    pub cursor: usize,
}

/// What a peek shows a line about at its foot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub text: String,
    /// A refusal (red), not news.
    pub refused: bool,
}

/// The picker: which pane to peek at.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Picker {
    pub query: Field,
    /// Index into the filtered rows.
    pub selected: usize,
}

/// A pane on show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    pub pane: PaneId,
    /// Rows above the live bottom (arrows, pages).
    pub up: u32,
    /// The first column shown (arrows left and right).
    pub left: u16,
    /// The send field, while it is open.
    pub field: Option<Field>,
    pub note: Option<Note>,
}

impl View {
    pub fn new(pane: PaneId) -> Self {
        View {
            pane,
            up: 0,
            left: 0,
            field: None,
            note: None,
        }
    }
}

/// The peek: picking, or showing a pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Peek {
    Pick(Picker),
    Show(View),
}

impl Peek {
    /// The pane on show, if one is.
    pub fn pane(&self) -> Option<PaneId> {
        match self {
            Peek::Show(v) => Some(v.pane),
            Peek::Pick(_) => None,
        }
    }
}

/// A key as the peek reads it. The app makes these from key events:
/// a character typed with ⌘ or Ctrl held is `Other` (a chord, not text),
/// ⌘v is `Paste` with the clipboard's text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Enter,
    Esc,
    Tab,
    BackTab,
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    Home,
    End,
    Backspace,
    Delete,
    WordLeft,
    WordRight,
    Paste(String),
    Other,
}

/// What a key asks of the app. Only `Send` reaches a pane, and only the
/// send field's Enter makes one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing for anyone else; draw again.
    Stay,
    /// Show this pane now (chosen in the picker, or Tab): tell plyd.
    Show(PaneId),
    /// Type these bytes into this pane: one `SendInputTo`, to it alone.
    Send { pane: PaneId, bytes: Vec<u8> },
    /// Go to the pane for real (its tab, its focus); the peek closes.
    Go(PaneId),
    /// The peek closed; nothing of it is kept.
    Close,
}

/// How far the view can move, from its crop.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Limits {
    pub max_up: u32,
    pub max_left: u16,
    /// Rows a PageUp moves.
    pub page: u32,
}

/// The bytes the send field types: the line, then Return (`\r`, what
/// the Return key sends; a `\n` would be Ctrl+J, a newline inside a
/// prompt like Claude's rather than an answer).
pub fn line_bytes(line: &str) -> Vec<u8> {
    let mut b = Vec::with_capacity(line.len() + 1);
    b.extend_from_slice(line.as_bytes());
    b.push(b'\r');
    b
}

/// A paste for the send field: one line, its trailing newline dropped
/// (a copied command usually has one), tabs as spaces, no control
/// characters. More than one line is refused, saying so: the field sends
/// one line, and a paste of several would run each as it went.
pub fn paste_line(text: &str) -> Result<String, String> {
    let one = text
        .strip_suffix("\r\n")
        .or_else(|| text.strip_suffix('\n'))
        .or_else(|| text.strip_suffix('\r'))
        .unwrap_or(text);
    if one.contains(['\n', '\r']) {
        let n = one.split(['\n', '\r']).filter(|l| !l.is_empty()).count();
        return Err(format!(
            "one line only: that paste has {n} lines, nothing was put in"
        ));
    }
    Ok(one
        .chars()
        .map(|c| if c == '\t' { ' ' } else { c })
        .filter(|c| !c.is_control())
        .collect())
}

/// Edit `f` with an editing key; false for a key that isn't one.
fn edit(f: &mut Field, key: &Key) -> bool {
    let at = f.cursor.min(f.text.len());
    let prev = |t: &str, i: usize| t[..i].char_indices().last().map_or(0, |(j, _)| j);
    let next = |t: &str, i: usize| t[i..].chars().next().map_or(t.len(), |c| i + c.len_utf8());
    match key {
        Key::Char(c) if !c.is_control() => {
            f.text.insert(at, *c);
            f.cursor = at + c.len_utf8();
        }
        Key::Backspace if at > 0 => {
            let from = prev(&f.text, at);
            f.text.replace_range(from..at, "");
            f.cursor = from;
        }
        Key::Delete if at < f.text.len() => {
            let to = next(&f.text, at);
            f.text.replace_range(at..to, "");
        }
        Key::Left => f.cursor = prev(&f.text, at),
        Key::Right => f.cursor = next(&f.text, at),
        Key::Home => f.cursor = 0,
        Key::End => f.cursor = f.text.len(),
        Key::WordLeft => {
            let head = f.text[..at].trim_end_matches(' ');
            f.cursor = head.rfind(' ').map_or(0, |i| i + 1);
        }
        Key::WordRight => {
            let tail = &f.text[at..];
            let skip = tail.len() - tail.trim_start_matches(' ').len();
            let rest = &tail[skip..];
            f.cursor = at + skip + rest.find(' ').unwrap_or(rest.len());
        }
        Key::Backspace | Key::Delete => {}
        _ => return false,
    }
    true
}

/// Put pasted text into `f` at its cursor.
fn insert(f: &mut Field, text: &str) {
    let at = f.cursor.min(f.text.len());
    f.text.insert_str(at, text);
    f.cursor = at + text.len();
}

/// The pane after (or before) `pane` in `ordered`, round; the first when
/// `pane` is no longer there.
fn step(ordered: &[Candidate], pane: PaneId, forward: bool) -> Option<PaneId> {
    let n = ordered.len();
    if n == 0 {
        return None;
    }
    let next = match ordered.iter().position(|c| c.pane == pane) {
        Some(i) if forward => (i + 1) % n,
        Some(i) => (i + n - 1) % n,
        None => 0,
    };
    Some(ordered[next].pane)
}

/// One key, while the peek is open. `ordered` is the session's other
/// panes (`order`), `lim` how far the view on show can move.
pub fn key(peek: &mut Peek, key: Key, ordered: &[Candidate], lim: Limits) -> Outcome {
    match peek {
        Peek::Pick(p) => match pick_key(p, key, ordered) {
            Ok(out) => out,
            Err(pane) => {
                *peek = Peek::Show(View::new(pane));
                Outcome::Show(pane)
            }
        },
        Peek::Show(v) => show_key(v, key, ordered, lim),
    }
}

/// The picker's keys: `Ok` an outcome, `Err` the pane chosen.
fn pick_key(p: &mut Picker, key: Key, ordered: &[Candidate]) -> Result<Outcome, PaneId> {
    let shown = filter(ordered, &p.query.text).len();
    match key {
        Key::Esc => return Ok(Outcome::Close),
        Key::Enter => {
            let rows = filter(ordered, &p.query.text);
            return match rows.get(p.selected.min(rows.len().saturating_sub(1))) {
                Some(c) => Err(c.pane),
                None => Ok(Outcome::Stay),
            };
        }
        Key::Up | Key::BackTab => p.selected = p.selected.saturating_sub(1),
        Key::Down | Key::Tab => p.selected = (p.selected + 1).min(shown.saturating_sub(1)),
        Key::Paste(text) => {
            let line: String = text
                .chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect();
            insert(&mut p.query, line.trim());
            p.selected = 0;
        }
        k => {
            let before = p.query.text.clone();
            if edit(&mut p.query, &k) && p.query.text != before {
                p.selected = 0;
            }
        }
    }
    Ok(Outcome::Stay)
}

/// The keys of a pane on show, the send field's when it is open.
fn show_key(v: &mut View, key: Key, ordered: &[Candidate], lim: Limits) -> Outcome {
    // Scrolling works with the field open too: read while you type.
    match key {
        Key::Up | Key::Down | Key::PageUp | Key::PageDown => {
            let page = lim.page.max(1);
            v.up = match key {
                Key::Up => v.up.saturating_add(1),
                Key::Down => v.up.saturating_sub(1),
                Key::PageUp => v.up.saturating_add(page),
                _ => v.up.saturating_sub(page),
            }
            .min(lim.max_up);
            return Outcome::Stay;
        }
        _ => {}
    }
    if let Some(f) = v.field.as_mut() {
        match key {
            Key::Esc => v.field = None,
            Key::Enter => {
                let line = std::mem::take(&mut f.text);
                v.field = None;
                v.note = Some(Note {
                    text: format!("sent: {line}"),
                    refused: false,
                });
                return Outcome::Send {
                    pane: v.pane,
                    bytes: line_bytes(&line),
                };
            }
            Key::Paste(text) => match paste_line(&text) {
                Ok(line) => {
                    insert(f, &line);
                    v.note = None;
                }
                Err(why) => {
                    v.note = Some(Note {
                        text: why,
                        refused: true,
                    })
                }
            },
            k => {
                if edit(f, &k) {
                    v.note = None;
                }
            }
        }
        return Outcome::Stay;
    }
    match key {
        Key::Esc | Key::Char('q') => return Outcome::Close,
        Key::Char('i') | Key::Enter => {
            v.field = Some(Field::default());
            v.note = None;
        }
        Key::Paste(text) => {
            let mut f = Field::default();
            match paste_line(&text) {
                Ok(line) => {
                    insert(&mut f, &line);
                    v.note = None;
                }
                Err(why) => {
                    v.note = Some(Note {
                        text: why,
                        refused: true,
                    })
                }
            }
            v.field = Some(f);
        }
        Key::Char('g') => return Outcome::Go(v.pane),
        Key::Tab | Key::BackTab => {
            if let Some(pane) = step(ordered, v.pane, key == Key::Tab)
                && pane != v.pane
            {
                *v = View::new(pane);
                return Outcome::Show(pane);
            }
        }
        Key::Char('k') => v.up = v.up.saturating_add(1).min(lim.max_up),
        Key::Char('j') => v.up = v.up.saturating_sub(1),
        Key::Left | Key::Char('h') => v.left = v.left.saturating_sub(1),
        Key::Right | Key::Char('l') => v.left = v.left.saturating_add(1).min(lim.max_left),
        Key::Home => v.up = lim.max_up,
        Key::End | Key::Char('G') => v.up = 0,
        _ => {}
    }
    Outcome::Stay
}

// ---- Geometry, in grid cells.

/// Where the panel sits in the grid, in cells: the whole panel, and the
/// part the pane's screen is drawn in (empty for the picker).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    pub panel: Rect,
    pub screen: Rect,
}

/// How much of the grid a panel may take: about 70 %, never less than
/// a usable size where the grid has it.
fn room(grid_cols: u16, grid_rows: u16) -> (u16, u16) {
    let w = ((grid_cols as u32 * 7 / 10) as u16).max(grid_cols.min(40));
    let h = ((grid_rows as u32 * 7 / 10) as u16).max(grid_rows.min(8));
    (w, h)
}

fn centred(grid_cols: u16, grid_rows: u16, w: u16, h: u16) -> Rect {
    Rect::new(
        grid_cols.saturating_sub(w) / 2,
        grid_rows.saturating_sub(h) / 2,
        w,
        h,
    )
}

/// The panel for a pane of `rows` x `cols`: its screen at its own size
/// plus a column either side, a title row above and a foot row below,
/// as far as the room allows (beyond that the screen is cropped); never
/// so narrow the title and the keys can't be read.
pub fn view_layout(grid_cols: u16, grid_rows: u16, rows: u16, cols: u16) -> Layout {
    let (max_w, max_h) = room(grid_cols, grid_rows);
    let min_w = grid_cols.min(50);
    let w = cols.saturating_add(2).clamp(min_w.min(max_w), max_w);
    let h = rows.saturating_add(2).clamp(3.min(max_h), max_h);
    let panel = centred(grid_cols, grid_rows, w, h);
    let screen = Rect::new(
        panel.x + 1,
        panel.y + 1,
        w.saturating_sub(2),
        h.saturating_sub(2),
    );
    Layout { panel, screen }
}

/// Picker rows the panel shows at most.
pub const PICKER_ROWS: usize = 12;

/// The picker's panel: title, query, `n` rows (up to `PICKER_ROWS`, one
/// at least for "no pane"), foot.
pub fn picker_layout(grid_cols: u16, grid_rows: u16, n: usize) -> Layout {
    let (max_w, max_h) = room(grid_cols, grid_rows);
    let rows = n.clamp(1, PICKER_ROWS) as u16;
    let h = rows.saturating_add(3).min(max_h);
    let w = max_w.min(80).max(grid_cols.min(40));
    let panel = centred(grid_cols, grid_rows, w, h);
    Layout {
        panel,
        screen: Rect::new(panel.x + 1, panel.y + 1, 0, 0),
    }
}

/// Which of the replica's rows and columns the screen shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Crop {
    /// The absolute row (`Term::abs_rows`) at the screen's top.
    pub top: u64,
    /// The replica's column at the screen's left.
    pub left: u16,
    /// Rows and columns drawn.
    pub rows: u16,
    pub cols: u16,
    /// The pane is bigger than the screen: part of it is not shown.
    pub cropped: bool,
    /// Rows above the live bottom, as clamped.
    pub up: u32,
    pub limits: Limits,
}

/// The crop of a replica of `size` (rows, cols) whose absolute rows run
/// `oldest..=last` (history, then the screen), for a screen of `screen`
/// (rows, cols) moved `up` rows from the bottom and `left` columns from
/// the left: the bottom left by default, where a prompt is.
pub fn crop(
    (oldest, last): (u64, u64),
    size: (u16, u16),
    screen: (u16, u16),
    up: u32,
    left: u16,
) -> Crop {
    let total = last.saturating_sub(oldest) + 1;
    let rows = (screen.0 as u64).min(total) as u16;
    let live_top = (last + 1).saturating_sub(rows as u64).max(oldest);
    let max_up = live_top.saturating_sub(oldest).min(u32::MAX as u64) as u32;
    let up = up.min(max_up);
    let max_left = size.1.saturating_sub(screen.1);
    let left = left.min(max_left);
    Crop {
        top: live_top - up as u64,
        left,
        rows,
        cols: size.1.saturating_sub(left).min(screen.1),
        cropped: size.0 > screen.0 || size.1 > screen.1,
        up,
        limits: Limits {
            max_up,
            max_left,
            page: (screen.0 as u32).saturating_sub(1).max(1),
        },
    }
}

// ---- The panel's text.

/// Span kinds of a `Card`, for the renderer's colours.
pub mod style {
    /// The title, on the accent strip.
    pub const TITLE: u8 = 0;
    pub const DIM: u8 = 1;
    pub const TEXT: u8 = 2;
    /// Keys and the field's prompt.
    pub const KEY: u8 = 3;
    /// `cropped`, a refusal.
    pub const WARN: u8 = 4;
    /// Marks: done, failed, attention (`render::mark_rgb`'s order).
    pub const MARK: u8 = 5;
}

/// The panel's text: one line per panel row (the screen's rows empty),
/// inside a column of margin either side, with what to draw it in.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Card {
    pub text: String,
    pub spans: Vec<(Range<usize>, u8)>,
    /// The picker's highlighted row, as a panel row.
    pub select_line: Option<usize>,
    /// The caret: panel row and byte within that row's line.
    pub caret: Option<(usize, usize)>,
}

/// Builds a `Card` line by line.
struct Lines {
    card: Card,
    /// Columns a line may use.
    width: usize,
    line: usize,
    line_start: usize,
}

impl Lines {
    fn new(width: usize) -> Self {
        Lines {
            card: Card::default(),
            width,
            line: 0,
            line_start: 0,
        }
    }

    fn cols(&self) -> usize {
        self.card.text[self.line_start..].chars().count()
    }

    /// Append `s` in `kind`, cut to what is left of the line. Returns
    /// its byte range.
    fn push(&mut self, s: &str, kind: u8) -> Range<usize> {
        let left = self.width.saturating_sub(self.cols());
        let s: String = s.chars().take(left).collect();
        let start = self.card.text.len();
        self.card.text.push_str(&s);
        let r = start..self.card.text.len();
        if !r.is_empty() {
            self.card.spans.push((r.clone(), kind));
        }
        r
    }

    /// A line break is a span too: the shaper takes only what the spans
    /// cover.
    fn end_line(&mut self) {
        let at = self.card.text.len();
        self.card.text.push('\n');
        self.card.spans.push((at..at + 1, style::DIM));
        self.line += 1;
        self.line_start = self.card.text.len();
    }

    /// Right-align `s` in what is left of the line.
    fn push_right(&mut self, s: &str, kind: u8) {
        let want = s.chars().count();
        let pad = self.width.saturating_sub(self.cols() + want);
        if pad > 0 {
            self.push(&" ".repeat(pad), style::DIM);
        }
        self.push(s, kind);
    }

    fn finish(mut self) -> Card {
        if self.card.text.ends_with('\n') {
            self.card.text.pop();
            self.card.spans.pop();
        }
        self.card
    }
}

fn mark_style(m: Mark) -> u8 {
    style::MARK
        + match m {
            Mark::Done => 0,
            Mark::Failed => 1,
            Mark::Attention => 2,
        }
}

/// `text` cut to `cols` columns, an ellipsis where it was cut.
fn clip(text: &str, cols: usize) -> String {
    if text.chars().count() <= cols {
        return text.to_string();
    }
    let mut s: String = text.chars().take(cols.saturating_sub(1)).collect();
    s.push('…');
    s
}

/// What the send field shows of `f` in `room` columns: the part around
/// the cursor, and where the cursor is in it (a byte offset).
fn field_window(f: &Field, room: usize) -> (String, usize) {
    let at = f.cursor.min(f.text.len());
    let before = f.text[..at].chars().count();
    let skip = (before + 1).saturating_sub(room.max(1));
    let shown: String = f.text.chars().skip(skip).take(room).collect();
    let caret: usize = shown
        .char_indices()
        .nth(before - skip)
        .map_or(shown.len(), |(i, _)| i);
    (shown, caret)
}

/// The panel of a pane on show: the title strip (`tab · process · cwd`,
/// what is cut off or scrolled at the right), the screen's rows left
/// empty for the replica, and the foot: the send field, a note, or the
/// keys.
pub fn view_card(v: &View, who: Option<&Candidate>, crop: &Crop, layout: &Layout) -> Card {
    let width = layout.panel.w.saturating_sub(2) as usize;
    let mut l = Lines::new(width);
    let mut right = Vec::new();
    if crop.up > 0 {
        right.push(format!("↑{}", crop.up));
    }
    if crop.cropped {
        right.push("cropped".to_string());
    }
    let right = right.join(" · ");
    let name = match who {
        Some(c) => {
            let mut parts = vec![c.tab_name.clone()];
            if !c.process.is_empty() {
                parts.push(c.process.clone());
            }
            if !c.cwd.is_empty() {
                parts.push(c.cwd.clone());
            }
            parts.join(" · ")
        }
        None => "a pane that has gone".to_string(),
    };
    let room = width.saturating_sub(right.chars().count() + 2);
    l.push(&clip(&name, room), style::TITLE);
    if let Some(m) = who.and_then(|c| c.mark) {
        l.push(" ", style::TITLE);
        l.push(crate::marks::symbol(m), mark_style(m));
    }
    l.push_right(&right, style::WARN);
    l.end_line();
    for _ in 0..layout.screen.h {
        l.end_line();
    }
    let tab = who.map_or("the pane", |c| c.tab_name.as_str());
    match (&v.field, &v.note) {
        (Some(f), note) => {
            let prompt = format!("send to {tab}: ");
            l.push(&prompt, style::KEY);
            let room = width.saturating_sub(prompt.chars().count() + 1);
            let (shown, caret) = field_window(f, room);
            let at = l.push(&shown, style::TEXT);
            l.card.caret = Some((l.line, at.start - l.line_start + caret));
            if let Some(n) = note.as_ref().filter(|n| n.refused) {
                l.push("  ", style::DIM);
                l.push(&n.text, style::WARN);
            }
        }
        (None, Some(n)) => {
            l.push(&n.text, if n.refused { style::WARN } else { style::DIM });
            l.push("   ", style::DIM);
            keys(&mut l, &[("i", "send"), ("Tab", "next"), ("Esc", "close")]);
        }
        (None, None) => keys(
            &mut l,
            &[
                ("i", "send a line"),
                ("Tab", "next pane"),
                ("g", "go there"),
                ("↑↓ PgUp PgDn", "scroll"),
                ("Esc", "close"),
            ],
        ),
    }
    l.finish()
}

/// `key what · key what`, as far as the line has room for whole ones.
fn keys(l: &mut Lines, pairs: &[(&str, &str)]) {
    for (i, (k, what)) in pairs.iter().enumerate() {
        let sep = if i == 0 { "" } else { " · " };
        let need = sep.chars().count() + k.chars().count() + 1 + what.chars().count();
        if l.cols() + need > l.width {
            break;
        }
        l.push(sep, style::DIM);
        l.push(k, style::KEY);
        l.push(&format!(" {what}"), style::DIM);
    }
}

/// The picker's panel: its title, the query with its caret, the rows
/// that match (the highlighted one kept in view), the keys.
pub fn picker_card(p: &Picker, rows: &[&Candidate], layout: &Layout) -> Card {
    let width = layout.panel.w.saturating_sub(2) as usize;
    let mut l = Lines::new(width);
    l.push("peek at a pane", style::TITLE);
    let count = match rows.len() {
        1 => "1 pane".to_string(),
        n => format!("{n} panes"),
    };
    l.push_right(&count, style::TITLE);
    l.end_line();
    l.push("› ", style::KEY);
    let (shown, caret) = field_window(&p.query, width.saturating_sub(3));
    let at = l.push(&shown, style::TEXT);
    l.card.caret = Some((l.line, at.start - l.line_start + caret));
    l.end_line();
    let slots = (layout.panel.h as usize).saturating_sub(3).max(1);
    if rows.is_empty() {
        l.push("no other pane in this session", style::DIM);
        l.end_line();
    } else {
        let sel = p.selected.min(rows.len() - 1);
        let first = (sel + 1).saturating_sub(slots);
        for (i, c) in rows.iter().enumerate().skip(first).take(slots) {
            if i == sel {
                l.card.select_line = Some(l.line);
            }
            let mark = c.mark.map(|m| (crate::marks::symbol(m), mark_style(m)));
            let room = width.saturating_sub(if mark.is_some() { 2 } else { 0 });
            l.push(&clip(&row_text(c), room), style::TEXT);
            if let Some((sym, kind)) = mark {
                l.push(" ", style::TEXT);
                l.push(sym, kind);
            }
            l.end_line();
        }
    }
    while l.line + 1 < layout.panel.h as usize {
        l.end_line();
    }
    keys(
        &mut l,
        &[
            ("Enter", "peek"),
            ("↑↓", "choose"),
            ("type", "to narrow"),
            ("Esc", "close"),
        ],
    );
    l.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn cand(pane: u64, tab: usize, name: &str) -> Candidate {
        Candidate {
            pane: PaneId(pane),
            tab,
            tab_name: name.to_string(),
            process: "zsh".into(),
            title: String::new(),
            cwd: "~/src".into(),
            mark: None,
            marked_at: None,
            active_at: None,
        }
    }

    fn panes() -> Vec<Candidate> {
        let t0 = Instant::now();
        let at = |s: u64| Some(t0 + Duration::from_secs(s));
        let mut v = vec![
            cand(1, 0, "Tab 1"),
            cand(2, 0, "Tab 1"),
            cand(3, 1, "claude"),
            cand(4, 2, "build"),
            cand(5, 3, "logs"),
        ];
        v[1].active_at = at(50);
        v[2].mark = Some(Mark::Attention);
        v[2].marked_at = at(10);
        v[2].process = "claude".into();
        v[3].mark = Some(Mark::Failed);
        v[3].marked_at = at(20);
        v[4].active_at = at(60);
        v
    }

    fn ids(v: &[Candidate]) -> Vec<u64> {
        v.iter().map(|c| c.pane.0).collect()
    }

    #[test]
    fn the_picker_puts_marked_panes_first_then_the_recently_active_never_the_focused() {
        let o = order(panes(), Some(PaneId(1)));
        // 4's mark is newer than 3's; then 5 (active at 60), 2 (at 50).
        assert_eq!(ids(&o), vec![4, 3, 5, 2]);
        assert_eq!(newest_marked(&o), Some(PaneId(4)));
        // The focused pane is never offered, marked or not.
        let o = order(panes(), Some(PaneId(4)));
        assert!(!ids(&o).contains(&4));
        assert_eq!(newest_marked(&o), Some(PaneId(3)));
        // No marks: no newest.
        let quiet: Vec<_> = panes()
            .into_iter()
            .map(|mut c| {
                c.mark = None;
                c.marked_at = None;
                c
            })
            .collect();
        assert_eq!(newest_marked(&order(quiet, None)), None);
    }

    #[test]
    fn peek_by_tab_name_or_number() {
        let o = order(panes(), Some(PaneId(1)));
        assert_eq!(in_tab(&o, "Claude"), Some(PaneId(3)));
        assert_eq!(in_tab(&o, "3"), Some(PaneId(4)));
        assert_eq!(in_tab(&o, "tab 4"), Some(PaneId(5)));
        // Tab 1's other pane, not the focused one.
        assert_eq!(in_tab(&o, "tab 1"), Some(PaneId(2)));
        assert_eq!(in_tab(&o, "nope"), None);
    }

    #[test]
    fn the_query_keeps_rows_holding_every_word() {
        let o = order(panes(), Some(PaneId(1)));
        let rows = filter(&o, "CLAUDE");
        assert_eq!(rows.len(), 1);
        assert_eq!(row_text(rows[0]), "claude · claude");
        assert_eq!(filter(&o, "tab zsh").len(), 1);
        assert_eq!(filter(&o, "").len(), 4);
    }

    /// Every key, in every state.
    fn all_keys() -> Vec<Key> {
        let mut v = vec![
            Key::Enter,
            Key::Esc,
            Key::Tab,
            Key::BackTab,
            Key::Up,
            Key::Down,
            Key::Left,
            Key::Right,
            Key::PageUp,
            Key::PageDown,
            Key::Home,
            Key::End,
            Key::Backspace,
            Key::Delete,
            Key::WordLeft,
            Key::WordRight,
            Key::Paste("ls -la\n".into()),
            Key::Paste("a\nb\n".into()),
            Key::Other,
        ];
        v.extend((' '..='~').map(Key::Char));
        v.extend(['é', '中', '\u{7f}'].map(Key::Char));
        v
    }

    fn states() -> Vec<Peek> {
        let mut with_field = View::new(PaneId(3));
        with_field.field = Some(Field {
            text: "yes".into(),
            cursor: 3,
        });
        vec![
            Peek::Pick(Picker::default()),
            Peek::Show(View::new(PaneId(3))),
            Peek::Show(with_field),
        ]
    }

    const LIM: Limits = Limits {
        max_up: 40,
        max_left: 20,
        page: 10,
    };

    #[test]
    fn no_key_types_into_a_pane_but_the_send_fields_enter() {
        let o = order(panes(), Some(PaneId(1)));
        for start in states() {
            for k in all_keys() {
                let mut p = start.clone();
                let out = key(&mut p, k.clone(), &o, LIM);
                match &out {
                    Outcome::Send { pane, bytes } => {
                        let Peek::Show(v) = &start else {
                            panic!("{k:?} sent from the picker")
                        };
                        assert!(v.field.is_some(), "{k:?} sent with no field open");
                        assert_eq!(k, Key::Enter, "only Enter sends");
                        assert_eq!(*pane, v.pane, "to the peeked pane");
                        assert_eq!(bytes, b"yes\r");
                    }
                    Outcome::Stay | Outcome::Show(_) | Outcome::Go(_) | Outcome::Close => {}
                }
            }
        }
    }

    #[test]
    fn the_send_field_sends_the_line_and_a_return_once_to_the_peeked_pane() {
        let o = order(panes(), Some(PaneId(1)));
        let mut p = Peek::Show(View::new(PaneId(3)));
        assert_eq!(key(&mut p, Key::Char('i'), &o, LIM), Outcome::Stay);
        for c in "ok go".chars() {
            assert_eq!(key(&mut p, Key::Char(c), &o, LIM), Outcome::Stay);
        }
        // Keys that mean something outside the field are text in it.
        for c in "qgij".chars() {
            assert_eq!(key(&mut p, Key::Char(c), &o, LIM), Outcome::Stay);
        }
        assert_eq!(key(&mut p, Key::Backspace, &o, LIM), Outcome::Stay);
        let sent = key(&mut p, Key::Enter, &o, LIM);
        assert_eq!(
            sent,
            Outcome::Send {
                pane: PaneId(3),
                bytes: b"ok goqgi\r".to_vec()
            }
        );
        // The field closed; the peek stays on the pane to watch the answer.
        let Peek::Show(v) = &p else { panic!() };
        assert_eq!((v.pane, v.field.is_none()), (PaneId(3), true));
        assert_eq!(
            v.note.as_ref().map(|n| n.text.as_str()),
            Some("sent: ok goqgi")
        );
        // Enter again opens a fresh field; it sends nothing by itself.
        assert_eq!(key(&mut p, Key::Enter, &o, LIM), Outcome::Stay);
        assert_eq!(
            key(&mut p, Key::Enter, &o, LIM),
            Outcome::Send {
                pane: PaneId(3),
                bytes: b"\r".to_vec()
            }
        );
    }

    #[test]
    fn a_paste_of_several_lines_is_refused_and_one_line_goes_in() {
        let o = order(panes(), Some(PaneId(1)));
        let mut p = Peek::Show(View::new(PaneId(3)));
        key(&mut p, Key::Char('i'), &o, LIM);
        key(&mut p, Key::Paste("rm -rf build\nmake\n".into()), &o, LIM);
        let Peek::Show(v) = &p else { panic!() };
        assert_eq!(v.field.as_ref().unwrap().text, "");
        let note = v.note.as_ref().unwrap();
        assert!(
            note.refused && note.text.contains("one line only"),
            "{note:?}"
        );
        // One line with its newline: the line, not the newline.
        key(&mut p, Key::Paste("cargo\ttest\r\n".into()), &o, LIM);
        let Peek::Show(v) = &p else { panic!() };
        assert_eq!(v.field.as_ref().unwrap().text, "cargo test");
        assert!(v.note.is_none());
        assert_eq!(
            paste_line("a\r\nb"),
            Err("one line only: that paste has 2 lines, nothing was put in".into())
        );
        assert_eq!(paste_line("\x1b[201~x"), Ok("[201~x".into()));
    }

    #[test]
    fn esc_closes_the_field_then_the_peek_and_q_closes_too() {
        let o = order(panes(), Some(PaneId(1)));
        let mut p = Peek::Show(View::new(PaneId(3)));
        key(&mut p, Key::Char('i'), &o, LIM);
        assert_eq!(key(&mut p, Key::Esc, &o, LIM), Outcome::Stay);
        assert_eq!(p, Peek::Show(View::new(PaneId(3))));
        assert_eq!(key(&mut p, Key::Esc, &o, LIM), Outcome::Close);
        let mut p = Peek::Show(View::new(PaneId(3)));
        assert_eq!(key(&mut p, Key::Char('q'), &o, LIM), Outcome::Close);
        let mut p = Peek::Pick(Picker::default());
        assert_eq!(key(&mut p, Key::Esc, &o, LIM), Outcome::Close);
    }

    #[test]
    fn tab_walks_the_order_and_g_goes_there() {
        let o = order(panes(), Some(PaneId(1)));
        let mut p = Peek::Show(View::new(PaneId(4)));
        assert_eq!(key(&mut p, Key::Tab, &o, LIM), Outcome::Show(PaneId(3)));
        assert_eq!(key(&mut p, Key::BackTab, &o, LIM), Outcome::Show(PaneId(4)));
        assert_eq!(key(&mut p, Key::BackTab, &o, LIM), Outcome::Show(PaneId(2)));
        assert_eq!(key(&mut p, Key::Char('g'), &o, LIM), Outcome::Go(PaneId(2)));
        // A pane that went: Tab starts again at the first.
        let mut p = Peek::Show(View::new(PaneId(99)));
        assert_eq!(key(&mut p, Key::Tab, &o, LIM), Outcome::Show(PaneId(4)));
    }

    #[test]
    fn the_picker_narrows_moves_and_enter_peeks() {
        let o = order(panes(), Some(PaneId(1)));
        let mut p = Peek::Pick(Picker::default());
        assert_eq!(key(&mut p, Key::Down, &o, LIM), Outcome::Stay);
        assert_eq!(key(&mut p, Key::Enter, &o, LIM), Outcome::Show(PaneId(3)));
        assert_eq!(p, Peek::Show(View::new(PaneId(3))));
        let mut p = Peek::Pick(Picker::default());
        for c in "logs".chars() {
            key(&mut p, Key::Char(c), &o, LIM);
        }
        assert_eq!(key(&mut p, Key::Enter, &o, LIM), Outcome::Show(PaneId(5)));
        let mut p = Peek::Pick(Picker::default());
        for c in "zzz".chars() {
            key(&mut p, Key::Char(c), &o, LIM);
        }
        assert_eq!(key(&mut p, Key::Enter, &o, LIM), Outcome::Stay);
    }

    #[test]
    fn arrows_pan_and_pages_scroll_within_the_limits() {
        let o = order(panes(), Some(PaneId(1)));
        let mut p = Peek::Show(View::new(PaneId(3)));
        let at = |p: &Peek| match p {
            Peek::Show(v) => (v.up, v.left),
            _ => panic!(),
        };
        key(&mut p, Key::PageUp, &o, LIM);
        key(&mut p, Key::Char('k'), &o, LIM);
        assert_eq!(at(&p), (11, 0));
        for _ in 0..10 {
            key(&mut p, Key::PageUp, &o, LIM);
        }
        assert_eq!(at(&p), (40, 0));
        key(&mut p, Key::End, &o, LIM);
        for _ in 0..30 {
            key(&mut p, Key::Char('l'), &o, LIM);
        }
        key(&mut p, Key::Left, &o, LIM);
        assert_eq!(at(&p), (0, 19));
        key(&mut p, Key::Home, &o, LIM);
        assert_eq!(at(&p).0, 40);
    }

    #[test]
    fn a_big_pane_is_cropped_to_its_bottom_left_and_panning_moves_the_crop() {
        // 300 rows of history, a 50 x 200 screen, in a 20 x 80 screen area.
        let (oldest, last) = (1000, 1000 + 300 + 49);
        let c = crop((oldest, last), (50, 200), (20, 80), 0, 0);
        assert_eq!((c.top, c.left, c.rows, c.cols), (last + 1 - 20, 0, 20, 80));
        assert!(c.cropped);
        assert_eq!(c.limits.max_left, 120);
        assert_eq!(c.limits.max_up as u64, last + 1 - 20 - oldest);
        let c = crop((oldest, last), (50, 200), (20, 80), 5, 30);
        assert_eq!((c.top, c.left, c.cols), (last + 1 - 25, 30, 80));
        // Past the ends: clamped.
        let c = crop((oldest, last), (50, 200), (20, 80), u32::MAX, 500);
        assert_eq!((c.top, c.left, c.cols), (oldest, 120, 80));
        // A pane that fits shows whole, from its first row, uncut.
        let c = crop((1350, 1350 + 23), (24, 80), (24, 80), 0, 0);
        assert_eq!((c.top, c.rows, c.cols, c.cropped), (1350, 24, 80, false));
    }

    #[test]
    fn the_panel_takes_about_seventy_percent_and_fits_a_small_pane() {
        let l = view_layout(200, 60, 100, 300);
        assert_eq!((l.panel.w, l.panel.h), (140, 42));
        assert_eq!((l.screen.w, l.screen.h), (138, 40));
        assert_eq!((l.panel.x, l.panel.y), (30, 9));
        let l = view_layout(200, 60, 20, 60);
        assert_eq!((l.screen.w, l.screen.h), (60, 20));
        // Narrow panes still get a panel the keys can be read in.
        let l = view_layout(200, 60, 10, 20);
        assert_eq!(l.panel.w, 50);
        // A tiny window: what there is.
        let l = view_layout(30, 6, 50, 200);
        assert!(l.panel.w <= 30 && l.panel.h <= 6);
        assert!(l.panel.x + l.panel.w <= 30 && l.panel.y + l.panel.h <= 6);
    }

    #[test]
    fn the_title_names_the_pane_and_says_cropped_and_the_foot_its_keys() {
        let o = order(panes(), Some(PaneId(1)));
        let who = o.iter().find(|c| c.pane == PaneId(3));
        let l = view_layout(120, 40, 50, 200);
        let c = crop((0, 49), (50, 200), (l.screen.h, l.screen.w), 0, 0);
        let card = view_card(&View::new(PaneId(3)), who, &c, &l);
        let lines: Vec<&str> = card.text.split('\n').collect();
        assert_eq!(lines.len(), l.panel.h as usize);
        assert!(
            lines[0].starts_with("claude · claude · ~/src •"),
            "{:?}",
            lines[0]
        );
        assert!(lines[0].ends_with("cropped"), "{:?}", lines[0]);
        let width = (l.panel.w - 2) as usize;
        assert_eq!(lines[0].chars().count(), width);
        let foot = lines.last().unwrap();
        assert!(
            foot.starts_with("i send a line · Tab next pane"),
            "{foot:?}"
        );
        assert!(foot.chars().count() <= width);
        // The send field: its prompt names the tab; the caret at the end.
        let mut v = View::new(PaneId(3));
        v.field = Some(Field {
            text: "yes".into(),
            cursor: 3,
        });
        let card = view_card(&v, who, &c, &l);
        let foot = card.text.split('\n').next_back().unwrap();
        assert_eq!(foot, "send to claude: yes");
        assert_eq!(card.caret, Some((l.panel.h as usize - 1, foot.len())));
        // Spans cover every byte, line breaks too (the shaper takes only
        // what they cover), in order.
        let covered: usize = card.spans.iter().map(|(r, _)| r.len()).sum();
        assert_eq!(covered, card.text.len());
        assert!(card.spans.windows(2).all(|w| w[0].0.end == w[1].0.start));
    }

    #[test]
    fn the_picker_card_lists_rows_with_marks_and_keeps_the_highlight_in_view() {
        let o = order(panes(), Some(PaneId(1)));
        let rows = filter(&o, "");
        let l = picker_layout(120, 40, rows.len());
        let p = Picker {
            query: Field::default(),
            selected: 1,
        };
        let card = picker_card(&p, &rows, &l);
        let lines: Vec<&str> = card.text.split('\n').collect();
        assert_eq!(lines.len(), l.panel.h as usize);
        assert!(lines[0].starts_with("peek at a pane") && lines[0].ends_with("4 panes"));
        assert_eq!(lines[1], "› ");
        assert_eq!(lines[2], "build · zsh ✗");
        assert_eq!(lines[3], "claude · claude •");
        assert_eq!(card.select_line, Some(3));
        assert!(lines.last().unwrap().starts_with("Enter peek"));
        // Far down a long list, the highlighted row is still shown.
        let many: Vec<Candidate> = (10..40).map(|i| cand(i, i as usize, "t")).collect();
        let rows: Vec<&Candidate> = many.iter().collect();
        let l = picker_layout(120, 40, rows.len());
        let p = Picker {
            query: Field::default(),
            selected: 25,
        };
        let card = picker_card(&p, &rows, &l);
        let sel = card.select_line.expect("highlight shown");
        assert!(sel >= 2 && sel < l.panel.h as usize - 1);
    }
}
