//! The key hint: one row, never more, of what the keys do from here.
//!
//! The which-key sheet used to pack every key of a level into columns,
//! as many rows as it took: ⌘ held was eighteen rows of forty chords at
//! 80 columns, and copy mode (`⌘g [`) seven to twenty rows of sentences
//! cut off mid-word. Nothing in it could be read at a glance. Now a
//! level is read like a tree, from the top:
//!
//! * a **level** (⌘ held, a group such as `⌘g`, a mode such as copy
//!   mode) has **topics**, each a list of **entries** (`key word`);
//! * the hint shows the whole level on its one row when it fits;
//! * when it doesn't, the first page is the level's **index** — the keys
//!   that open another level (`p +panes`, Kludge's and doom's spelling of
//!   a prefix) and the names of its topics — and each later page is
//!   topics' keys, as many whole topics as fit, a long topic continued
//!   on the next page under its name again;
//! * the paging key (`Tab`, or whatever the level leaves free) walks
//!   the pages, `?` opens the full list on this level's keys.
//!
//! An entry is never cut: pages break between entries. Everything here
//! is a pure function of the keymap (or a built-in mode's table) and the
//! width in cells, so the tests walk every level at every width.
//!
//! The data shape is Kludge's (`kludge-tab-api`'s `HereKey`: a key, the
//! short word the hint shows, the full line the help shows); the fitter
//! is [`pages`].

use ply_palette::{Action, Direction, FontSize as Step};

use crate::help::BuiltinMode;
use crate::keymap::{KeyChord, KeyName, Keymap};

/// How a piece of the line is drawn. Kludge's colours: the title and the
/// keys in the accent, a prefix's `+name` in the second accent, the
/// rest in the normal and the dim foreground.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    Title,
    Key,
    Word,
    /// `+panes`: the key opens another level.
    Prefix,
    /// A topic's name, on the index or before its keys.
    Topic,
    Dim,
}

/// One `key word` of the hint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// As shown: `h/j/k/l`, `⇧←/↓/↑/→`, `?,/`, `1-9`. Empty for a topic's
    /// name on the index.
    pub keys: String,
    /// One or two words: `focus`, `split →/↓`, `+panes`.
    pub word: String,
    /// Opens another level.
    pub prefix: bool,
    /// The chords it stands for, spelled the way keymap files spell them
    /// (`KeyChord::name`), so a test can find every binding.
    pub covers: Vec<String>,
}

impl Entry {
    pub fn text(&self) -> String {
        if self.keys.is_empty() {
            self.word.clone()
        } else {
            format!("{} {}", self.keys, self.word)
        }
    }

    fn style(&self) -> Style {
        if self.keys.is_empty() {
            Style::Topic
        } else if self.prefix {
            Style::Prefix
        } else {
            Style::Word
        }
    }
}

/// A named run of entries. An empty name draws no label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Topic {
    pub name: String,
    pub entries: Vec<Entry>,
}

/// Everything one level can say, before it meets a width.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Level {
    /// `⌘`, `⌘g go`, `copy mode`, `search: foo (2/9)`.
    pub title: String,
    /// Said instead when the title would crowd out the keys (a confirm's
    /// whole question).
    pub short_title: Option<String>,
    /// Keys that open another level: the index's first entries.
    pub groups: Vec<Entry>,
    pub topics: Vec<Topic>,
    /// The key that turns the page, if the level has one free.
    pub more: Option<String>,
    /// The key that opens the full list, if the level has one free.
    pub help: Option<String>,
    /// How to leave (`Esc back`), said when the one page has room.
    pub footer: String,
}

#[cfg(test)]
impl Level {
    /// Every entry, prefixes first.
    pub fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.groups
            .iter()
            .chain(self.topics.iter().flat_map(|t| t.entries.iter()))
    }
}

/// One row as drawn: styled pieces, and the entries on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    pub segs: Vec<(String, Style)>,
    pub shown: Vec<Entry>,
}

impl Page {
    pub fn text(&self) -> String {
        self.segs.iter().map(|(s, _)| s.as_str()).collect()
    }

    #[cfg(test)]
    pub fn width(&self) -> usize {
        cells(&self.text())
    }
}

/// Terminal cells of `s`: everything the hint draws is one cell a
/// character (`⌘ ⇧ ⌃ ⏎ ← …` included).
pub fn cells(s: &str) -> usize {
    s.chars().count()
}

const SEP: &str = "  ";
const TOPIC_SEP: &str = "   ";

/// How much the end of the line says: the longest that leaves every
/// entry room wins.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tail {
    /// `… Tab more (1/3)  ? all keys`, and the footer on a single page.
    Long,
    /// `Tab 1/3  ? keys`.
    Short,
}

fn tail_segs(level: &Level, tail: Tail, page: usize, n: usize) -> Vec<(String, Style)> {
    let mut out: Vec<(String, Style)> = Vec::new();
    if n > 1 {
        match (tail, &level.more) {
            (Tail::Long, Some(k)) => {
                if page + 1 < n {
                    out.push(("… ".into(), Style::Dim));
                }
                out.push((k.clone(), Style::Key));
                out.push((format!(" more ({}/{n})", page + 1), Style::Dim));
            }
            (Tail::Short, Some(k)) => {
                out.push((k.clone(), Style::Key));
                out.push((format!(" {}/{n}", page + 1), Style::Dim));
            }
            (_, None) => out.push((format!("({}/{n})", page + 1), Style::Dim)),
        }
    }
    if let Some(h) = &level.help {
        if !out.is_empty() {
            out.push((SEP.into(), Style::Dim));
        }
        out.push((h.clone(), Style::Key));
        let words = match tail {
            Tail::Long => " all keys",
            Tail::Short => " keys",
        };
        out.push((words.into(), Style::Dim));
    }
    out
}

fn segs_width(segs: &[(String, Style)]) -> usize {
    segs.iter().map(|(s, _)| cells(s)).sum()
}

/// The widest the tail of any of `n` pages gets.
fn tail_width(level: &Level, tail: Tail, n: usize) -> usize {
    (0..n.max(1))
        .filter(|&i| i == 0 || i + 1 == n)
        .map(|i| segs_width(&tail_segs(level, tail, i, n)))
        .max()
        .unwrap_or(0)
}

/// A run the packer places whole if it can: the index, or one topic.
struct Unit {
    label: Option<String>,
    entries: Vec<Entry>,
    /// The index: pages of its own, topics start on the next.
    alone: bool,
}

/// How the runs are laid out.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// Everything on the one row: the index is only the prefixes (every
    /// topic is there under its own name).
    Flat,
    /// Pages, the index naming the topics the paging key walks to.
    Named,
    /// Pages, the index only the prefixes: the topic names didn't fit
    /// on its one page (each topic's page still starts with its name).
    Bare,
}

fn units(level: &Level, shape: Shape) -> Vec<Unit> {
    let labelled = level
        .topics
        .iter()
        .filter(|t| !t.entries.is_empty())
        .count()
        > 1;
    let mut out = Vec::new();
    let mut index: Vec<Entry> = level.groups.clone();
    if labelled && shape == Shape::Named {
        index.extend(
            level
                .topics
                .iter()
                .filter(|t| !t.entries.is_empty())
                .map(|t| Entry {
                    keys: String::new(),
                    word: t.name.clone(),
                    prefix: false,
                    covers: Vec::new(),
                }),
        );
    }
    if !index.is_empty() {
        out.push(Unit {
            label: None,
            entries: index,
            alone: shape != Shape::Flat,
        });
    }
    for t in &level.topics {
        if t.entries.is_empty() {
            continue;
        }
        out.push(Unit {
            label: (labelled && !t.name.is_empty()).then(|| format!("{}:", t.name)),
            entries: t.entries.clone(),
            alone: false,
        });
    }
    out
}

type Body = (Vec<(String, Style)>, Vec<Entry>);

/// Pack `units` into rows of at most `avail` cells, breaking only
/// between entries. `None` when an entry can't fit a row of its own
/// (`strict`), so the caller can try a shorter tail.
fn pack(units: &[Unit], avail: usize, strict: bool) -> Option<Vec<Body>> {
    let mut pages: Vec<Body> = Vec::new();
    let mut cur: Body = (Vec::new(), Vec::new());
    let mut w = 0usize;
    let flush = |cur: &mut Body, w: &mut usize, pages: &mut Vec<Body>| {
        if *w > 0 {
            pages.push(std::mem::take(cur));
            *w = 0;
        }
    };
    for u in units {
        if u.alone {
            flush(&mut cur, &mut w, &mut pages);
        }
        let label_w = u.label.as_deref().map_or(0, |l| cells(l) + 1);
        let unit_w = label_w
            + u.entries.iter().map(|e| cells(&e.text())).sum::<usize>()
            + SEP.len() * u.entries.len().saturating_sub(1);
        // A topic that fits whole starts where it fits whole.
        if w > 0 && w + TOPIC_SEP.len() + unit_w > avail {
            flush(&mut cur, &mut w, &mut pages);
        }
        let mut first = true;
        for e in &u.entries {
            let ew = cells(&e.text());
            let lead_w = |w: usize, first: bool| {
                if first {
                    (if w > 0 { TOPIC_SEP.len() } else { 0 }) + label_w
                } else {
                    SEP.len()
                }
            };
            if w > 0 && w + lead_w(w, first) + ew > avail {
                flush(&mut cur, &mut w, &mut pages);
                first = true;
            }
            if strict && lead_w(w, first) + ew > avail {
                return None;
            }
            if first {
                if w > 0 {
                    cur.0.push((TOPIC_SEP.into(), Style::Dim));
                }
                if let Some(l) = &u.label {
                    cur.0.push((l.clone(), Style::Topic));
                    cur.0.push((" ".into(), Style::Dim));
                }
            } else {
                cur.0.push((SEP.into(), Style::Dim));
            }
            w += lead_w(w, first) + ew;
            if !e.keys.is_empty() {
                cur.0.push((e.keys.clone(), Style::Key));
                cur.0.push((" ".into(), Style::Dim));
            }
            cur.0.push((e.word.clone(), e.style()));
            cur.1.push(e.clone());
            first = false;
        }
        if u.alone {
            flush(&mut cur, &mut w, &mut pages);
        }
    }
    flush(&mut cur, &mut w, &mut pages);
    if pages.is_empty() {
        pages.push((Vec::new(), Vec::new()));
    }
    Some(pages)
}

/// Title, body, and the tail pushed to the right edge (where Kludge's
/// sheet puts its footer).
fn assemble(
    title: &str,
    body: Body,
    tail: Vec<(String, Style)>,
    footer: Option<&str>,
    width: usize,
) -> Page {
    let mut segs: Vec<(String, Style)> = Vec::new();
    if !title.is_empty() {
        segs.push((title.to_string(), Style::Title));
        if !body.0.is_empty() {
            segs.push((SEP.into(), Style::Dim));
        }
    }
    segs.extend(body.0);
    let mut end = tail;
    if let Some(f) = footer.filter(|f| !f.is_empty()) {
        if !end.is_empty() {
            end.push((SEP.into(), Style::Dim));
        }
        end.push((f.to_string(), Style::Dim));
    }
    let used = segs_width(&segs) + segs_width(&end);
    if !end.is_empty() {
        let gap = width.saturating_sub(used).max(SEP.len());
        segs.push((" ".repeat(gap), Style::Dim));
        segs.extend(end);
    }
    Page {
        segs,
        shown: body.1,
    }
}

/// `s` cut to `max` cells with `…`. Only ever a title: entries are never
/// cut.
fn cut(s: &str, max: usize) -> String {
    if cells(s) <= max {
        return s.to_string();
    }
    let mut t: String = s.chars().take(max.saturating_sub(1)).collect();
    t.push('…');
    t
}

/// The level as rows of at most `width` cells: one when it fits (with
/// the footer, if that fits too), else the index and then the topics.
///
/// Pages say `Tab more (2/5)  ? all keys` when that costs no extra page,
/// else `Tab 2/5  ? keys`; the index page says the long form whenever it
/// has the room, since it is the page that teaches the keys.
pub fn pages(level: &Level, width: usize) -> Vec<Page> {
    // The title gives way before any entry does: the short one, then cut,
    // then (a very narrow window) none at all.
    let mut titles: Vec<String> = vec![level.title.clone()];
    titles.extend(level.short_title.clone());
    let base = titles.last().cloned().unwrap_or_default();
    titles.push(cut(&base, (width / 3).max(4)));
    titles.push(cut(&base, 6));
    titles.push(String::new());
    titles.dedup();
    let head = |t: &str| {
        if t.is_empty() {
            0
        } else {
            cells(t) + SEP.len()
        }
    };

    // Everything on the one row.
    let flat = units(level, Shape::Flat);
    for title in &titles {
        for (tail, footer) in [
            (Tail::Long, true),
            (Tail::Long, false),
            (Tail::Short, false),
        ] {
            let end = tail_segs(level, tail, 0, 1);
            let mut end_w = segs_width(&end);
            if footer && !level.footer.is_empty() {
                end_w += cells(&level.footer) + if end.is_empty() { 0 } else { SEP.len() };
            }
            let end_w = if end_w > 0 { end_w + SEP.len() } else { 0 };
            let Some(avail) = width.checked_sub(head(title) + end_w) else {
                continue;
            };
            if let Some(mut bodies) = pack(&flat, avail, true)
                && bodies.len() == 1
            {
                let footer = footer.then_some(level.footer.as_str());
                return vec![assemble(title, bodies.remove(0), end, footer, width)];
            }
        }
    }

    // Pages: as many as it takes, the tail sized for their count.
    let attempt = |title: &str, tail: Tail, shape: Shape, strict: bool| -> Option<Vec<Body>> {
        let units = units(level, shape);
        let mut n = 2usize;
        for _ in 0..4 {
            let avail = width.checked_sub(head(title) + tail_width(level, tail, n) + SEP.len())?;
            let bodies = pack(&units, avail, strict)?;
            // The topic names are on the index only if all of it fits on
            // its one page; otherwise each topic's page names it.
            if shape == Shape::Named {
                let index = units.first().filter(|u| u.alone)?;
                let index_w = index
                    .entries
                    .iter()
                    .map(|e| cells(&e.text()))
                    .sum::<usize>()
                    + SEP.len() * index.entries.len().saturating_sub(1);
                if index_w > avail {
                    return None;
                }
            }
            if bodies.len().to_string().len() <= n.to_string().len() {
                return Some(bodies);
            }
            n = bodies.len();
        }
        // Still growing a digit (a very narrow row): the last packing,
        // which only the non-strict last resort takes.
        if strict {
            return None;
        }
        let avail = width.saturating_sub(head(title) + tail_width(level, tail, n * 10) + SEP.len());
        pack(&units, avail.max(1), false)
    };
    let finish = |title: &str, bodies: Vec<Body>, tail: Tail, indexed: bool| -> Vec<Page> {
        let total = bodies.len();
        bodies
            .into_iter()
            .enumerate()
            .map(|(i, b)| {
                // The index page teaches: the long words if they fit.
                let long = tail_segs(level, Tail::Long, i, total);
                let tail = if tail == Tail::Short
                    && i == 0
                    && indexed
                    && head(title) + segs_width(&b.0) + SEP.len() + segs_width(&long) <= width
                {
                    long
                } else {
                    tail_segs(level, tail, i, total)
                };
                assemble(title, b, tail, None, width)
            })
            .collect()
    };
    let indexed = !level.groups.is_empty() || level.topics.len() > 1;
    for title in &titles {
        for shape in [Shape::Named, Shape::Bare] {
            let short = attempt(title, Tail::Short, shape, true);
            let long = attempt(title, Tail::Long, shape, true);
            match (long, short) {
                (Some(l), Some(s)) if l.len() <= s.len() => {
                    return finish(title, l, Tail::Long, indexed);
                }
                (_, Some(s)) => return finish(title, s, Tail::Short, indexed),
                (Some(l), None) => return finish(title, l, Tail::Long, indexed),
                (None, None) => {}
            }
        }
    }
    // Narrower than the longest entry: it still gets a row of its own.
    let last = titles.last().map_or("", String::as_str);
    attempt(last, Tail::Short, Shape::Bare, false)
        .map(|b| finish(last, b, Tail::Short, indexed))
        .unwrap_or_default()
}

// ---- Levels from the keymap.

/// Where a direct chord's action goes on the ⌘ level, in the order the
/// topics are listed. An action nobody placed is `other`.
pub const TOPICS: [&str; 9] = [
    "pane", "move", "tab", "session", "find", "ai", "window", "help", "other",
];

pub fn topic_of(a: &Action) -> &'static str {
    use Action::*;
    match a {
        SplitRight | SplitDown | NewPane | ClosePane | RenamePane | Zoom | BreakPane
        | MovePaneTo | ToggleFloating | FloatPane | NewFloatingPane | StackPane
        | NewStackedPane | StackNext | StackPrev | Promote | Masters(_) | Layout(_) => "pane",
        Focus(_) | FocusNext | Resize(_) | ResizeGrow | ResizeShrink | MovePane(_)
        | MoveFloat(_) | ResizeFloatGrow | ResizeFloatShrink => "move",
        NewTab | CloseTab | NextTab | PrevTab | GoToTab(_) | RenameTab | SetTabName(_)
        | MoveTab(_) | ToggleSync => "tab",
        RenameSession(_) | NewSession(_) | ClearAllSessions => "session",
        Files | Ripgrep | Sessions | Search | History | Dirs | CopyMode | PromptPrev
        | PromptNext | CopyLastOutput | ClearHistory | ScrollUp | ScrollDown | ScrollPageUp
        | ScrollPageDown | ScrollHalfUp | ScrollHalfDown | ScrollBottom => "find",
        AiRight | AiDown | FixLast => "ai",
        ToggleDecorations | ToggleMaximize | ToggleFullscreen | Theme(_) | Themes | Fonts
        | Font(_) | FontSize(_) | Notify(_) | Quit => "window",
        Help | WhichKey | Palette | ProbeKeys | InspectPane => "help",
        _ => "other",
    }
}

/// One or two words for what an action does; the help says it in full.
pub fn word(a: &Action) -> String {
    use Action::*;
    match a {
        SplitRight => "split →".into(),
        SplitDown => "split ↓".into(),
        NewPane => "new pane".into(),
        ClosePane => "close".into(),
        Focus(_) => "focus".into(),
        FocusNext => "next pane".into(),
        Resize(_) => "resize".into(),
        ResizeGrow => "grow".into(),
        ResizeShrink => "shrink".into(),
        RenamePane => "rename".into(),
        RenameSession(_) => "rename session".into(),
        NewSession(_) => "new session".into(),
        CopyMode => "copy mode".into(),
        WhichKey => "keys".into(),
        Palette => "palette".into(),
        Files => "files".into(),
        Ripgrep => "ripgrep".into(),
        Sessions => "sessions".into(),
        ToggleDecorations => "borders".into(),
        ToggleMaximize => "maximize".into(),
        ToggleFullscreen => "fullscreen".into(),
        ClearAllSessions => "clear all".into(),
        AiRight => "AI →".into(),
        AiDown => "AI ↓".into(),
        Help => "help".into(),
        Copy => "copy".into(),
        Paste => "paste".into(),
        Quit => "quit".into(),
        ScrollUp => "scroll ↑".into(),
        ScrollDown => "scroll ↓".into(),
        ScrollPageUp => "page ↑".into(),
        ScrollPageDown => "page ↓".into(),
        ScrollHalfUp => "half ↑".into(),
        ScrollHalfDown => "half ↓".into(),
        ScrollBottom => "bottom".into(),
        Mode(m) => format!("+{m}"),
        NewTab => "new tab".into(),
        CloseTab => "close tab".into(),
        NextTab => "next tab".into(),
        PrevTab => "prev tab".into(),
        GoToTab(n) => format!("tab {n}"),
        RenameTab | SetTabName(_) => "rename tab".into(),
        ToggleSync => "sync".into(),
        Zoom => "zoom".into(),
        BreakPane => "break out".into(),
        MovePaneTo => "move to…".into(),
        MoveTab(_) => "move tab".into(),
        MovePane(Some(_)) => "swap".into(),
        MovePane(None) => "swap next".into(),
        ToggleFloating => "floats".into(),
        FloatPane => "float".into(),
        NewFloatingPane => "new float".into(),
        MoveFloat(_) => "move float".into(),
        ResizeFloatGrow => "float +".into(),
        ResizeFloatShrink => "float -".into(),
        PromptPrev => "prompt ↑".into(),
        PromptNext => "prompt ↓".into(),
        CopyLastOutput => "copy output".into(),
        FixLast => "fix last".into(),
        History => "history".into(),
        Dirs => "dirs".into(),
        ClearHistory => "clear history".into(),
        Search => "search".into(),
        Theme(_) => "theme".into(),
        Layout(n) if n == "next" => "next layout".into(),
        Layout(n) => format!("{n} layout"),
        Themes => "themes".into(),
        Diff(_) => "diff".into(),
        StackPane => "stack".into(),
        NewStackedPane => "new stacked".into(),
        StackNext => "stack ↓".into(),
        StackPrev => "stack ↑".into(),
        Promote => "promote".into(),
        Masters(d) if *d > 0 => "masters +".into(),
        Masters(_) => "masters -".into(),
        Fonts => "fonts".into(),
        Font(_) => "font".into(),
        FontSize(Step::Set(_)) => "font size".into(),
        FontSize(Step::Step(d)) if *d > 0 => "font +".into(),
        FontSize(Step::Step(_)) => "font -".into(),
        FontSize(Step::Reset) => "font reset".into(),
        Notify(true) => "notices on".into(),
        Notify(false) => "notices off".into(),
        Nop => "nothing".into(),
        Restart => "restart".into(),
        RestartNow => "restart now".into(),
        Upgrade => "upgrade".into(),
        Unlock => "unlock".into(),
        RestartAnyway => "restart anyway".into(),
        InspectPane => "inspect".into(),
        ProbeKeys => "probe keys".into(),
    }
}

fn words(actions: &[Action]) -> String {
    actions.iter().map(word).collect::<Vec<_>>().join(" + ")
}

/// Two actions that read as one entry when each has one key: `[/] prev/next
/// tab`, `d/s split →/↓`.
fn pair_word(a: &[Action], b: &[Action]) -> Option<&'static str> {
    use Action::*;
    Some(match (a, b) {
        ([PrevTab], [NextTab]) => "prev/next tab",
        ([PromptPrev], [PromptNext]) => "prompt ↑/↓",
        ([StackPrev], [StackNext]) => "stack ↑/↓",
        ([ResizeGrow], [ResizeShrink]) => "grow/shrink",
        ([ResizeFloatGrow], [ResizeFloatShrink]) => "float +/-",
        ([ScrollUp], [ScrollDown]) => "scroll ↑/↓",
        ([ScrollPageUp], [ScrollPageDown]) => "page ↑/↓",
        ([ScrollHalfUp], [ScrollHalfDown]) => "half ↑/↓",
        ([AiRight], [AiDown]) => "AI →/↓",
        ([SplitRight], [SplitDown]) => "split →/↓",
        _ => return None,
    })
}

fn dir_of(a: &Action) -> Option<Direction> {
    match a {
        Action::Focus(d)
        | Action::Resize(d)
        | Action::MoveTab(d)
        | Action::MovePane(Some(d))
        | Action::MoveFloat(d) => Some(*d),
        _ => None,
    }
}

fn dir_rank(d: Direction) -> usize {
    match d {
        Direction::Left => 0,
        Direction::Down => 1,
        Direction::Up => 2,
        Direction::Right => 3,
    }
}

/// A key's glyph, modifiers apart: a shifted letter is its capital.
fn key_glyph(c: &KeyChord) -> String {
    match c.key {
        KeyName::Char(ch) if c.shift && ch.is_alphabetic() => ch.to_uppercase().to_string(),
        KeyName::Char(ch) => ch.to_string(),
        KeyName::Enter => "⏎".into(),
        KeyName::Tab => "Tab".into(),
        KeyName::Escape => "Esc".into(),
        KeyName::Space => "Space".into(),
        KeyName::Backspace => "⌫".into(),
        KeyName::Up => "↑".into(),
        KeyName::Down => "↓".into(),
        KeyName::Left => "←".into(),
        KeyName::Right => "→".into(),
        KeyName::PageUp => "PgUp".into(),
        KeyName::PageDown => "PgDn".into(),
        KeyName::Home => "Home".into(),
        KeyName::End => "End".into(),
        KeyName::F(n) => format!("F{n}"),
    }
}

fn is_letter(c: &KeyChord) -> bool {
    matches!(c.key, KeyName::Char(ch) if ch.is_alphabetic())
}

/// `⌃⌥⌘⇧`, as macOS menus spell them; ⌘ left off at the ⌘-held level
/// (it is under your finger), ⇧ left off a letter (its capital says it).
fn mods(c: &KeyChord, strip_cmd: bool) -> String {
    let mut s = String::new();
    if c.ctrl {
        s.push('⌃');
    }
    if c.alt {
        s.push('⌥');
    }
    if c.cmd && !strip_cmd {
        s.push('⌘');
    }
    if c.shift && !is_letter(c) {
        s.push('⇧');
    }
    s
}

/// A chord as the hint shows it: `d`, `P`, `⌘p`, `⌃⌘f`, `⇧←`.
pub fn short(c: &KeyChord, strip_cmd: bool) -> String {
    mods(c, strip_cmd) + &key_glyph(c)
}

/// What makes bindings one entry.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Kind {
    /// `tab 1` … `tab 9`, one modifier set.
    Tabs(String),
    /// One action in several directions, one modifier set: its word.
    Dir(String, String),
    /// The same actions: any number of keys (`?,/`).
    Same(Vec<Action>),
}

struct Fold {
    kind: Kind,
    actions: Vec<Action>,
    chords: Vec<(KeyChord, usize)>,
}

/// One level's bindings folded the way the hint shows them, in the
/// keymap's order. The ctrl+shift twins of the ⌘ chords and the keys
/// that only leave a mode are left out (the help says each once).
fn folds(km: &Keymap, mode: Option<&str>) -> Vec<Fold> {
    let strip = mode.is_none();
    let alias = if strip {
        crate::help::aliases(km)
    } else {
        Vec::new()
    };
    let mut out: Vec<Fold> = Vec::new();
    for (chord, acts) in km.bindings(mode) {
        if alias.contains(&chord) {
            continue;
        }
        let actions = crate::help::doing(acts, mode);
        let fam = mods(&chord, strip)
            + if matches!(chord.key, KeyName::Char(_)) {
                ""
            } else {
                "named"
            };
        let (kind, rank) = match actions.as_slice() {
            [] => continue,
            [Action::GoToTab(n)] => (Kind::Tabs(fam), *n as usize),
            [a] if dir_of(a).is_some() => (
                Kind::Dir(
                    word(a),
                    format!("{fam}{}", chord.shift && is_letter(&chord)),
                ),
                dir_of(a).map_or(0, dir_rank),
            ),
            _ => (Kind::Same(actions.clone()), 0),
        };
        match out.iter_mut().find(|f| f.kind == kind) {
            Some(f) => f.chords.push((chord, rank)),
            None => out.push(Fold {
                kind,
                actions,
                chords: vec![(chord, rank)],
            }),
        }
    }
    out
}

impl Fold {
    fn entry(&self, strip: bool) -> Entry {
        let mut chords = self.chords.clone();
        chords.sort_by_key(|(_, r)| *r);
        let keys = match &self.kind {
            Kind::Same(_) => chords
                .iter()
                .map(|(c, _)| short(c, strip))
                .collect::<Vec<_>>()
                .join(","),
            Kind::Tabs(_) => {
                let mut ns: Vec<usize> = chords.iter().map(|(_, n)| *n).collect();
                ns.dedup();
                let pre = mods(&chords[0].0, strip);
                let run = ns.len() >= 3 && ns.windows(2).all(|w| w[1] == w[0] + 1);
                if run {
                    format!("{pre}{}-{}", ns[0], ns[ns.len() - 1])
                } else {
                    let ns: Vec<String> = ns.iter().map(usize::to_string).collect();
                    format!("{pre}{}", ns.join(","))
                }
            }
            Kind::Dir(..) => {
                let pre = mods(&chords[0].0, strip);
                let ks: Vec<String> = chords.iter().map(|(c, _)| key_glyph(c)).collect();
                format!("{pre}{}", ks.join("/"))
            }
        };
        let word = match &self.kind {
            Kind::Tabs(_) => "tab".to_string(),
            Kind::Dir(w, _) => w.clone(),
            Kind::Same(_) => words(&self.actions),
        };
        Entry {
            keys,
            word,
            prefix: matches!(self.actions.as_slice(), [Action::Mode(_)]),
            covers: self.chords.iter().map(|(c, _)| c.name()).collect(),
        }
    }

    /// The one key, when this fold is one plain binding.
    fn single(&self) -> Option<KeyChord> {
        match (&self.kind, self.chords.as_slice()) {
            (Kind::Same(_), [(c, _)]) => Some(*c),
            _ => None,
        }
    }
}

/// A level's entries with the actions behind them, pairs merged.
fn level_entries(km: &Keymap, mode: Option<&str>) -> Vec<(Vec<Action>, Entry)> {
    let strip = mode.is_none();
    let folds = folds(km, mode);
    let mut out: Vec<(Vec<Action>, Entry)> = Vec::new();
    let mut used = vec![false; folds.len()];
    for i in 0..folds.len() {
        if used[i] {
            continue;
        }
        used[i] = true;
        let mut entry = folds[i].entry(strip);
        if let Some(a) = folds[i].single() {
            let partner = (0..folds.len()).find_map(|j| {
                let b = folds[j].single()?;
                if used[j] {
                    return None;
                }
                let same_mods = a.ctrl == b.ctrl
                    && a.alt == b.alt
                    && a.cmd == b.cmd
                    && (a.shift == b.shift || (is_letter(&a) && is_letter(&b)));
                if !same_mods {
                    return None;
                }
                if let Some(w) = pair_word(&folds[i].actions, &folds[j].actions) {
                    Some((j, a, b, w))
                } else {
                    pair_word(&folds[j].actions, &folds[i].actions).map(|w| (j, b, a, w))
                }
            });
            if let Some((j, first, second, w)) = partner {
                used[j] = true;
                let bare = |c: &KeyChord| {
                    let m = mods(c, strip);
                    let all = short(c, strip);
                    // The shared ⌃⌥⌘ go in front once; ⇧ stays per key.
                    let shared: String = m.chars().filter(|ch| *ch != '⇧').collect();
                    all[shared.len()..].to_string()
                };
                let shared: String = mods(&first, strip).chars().filter(|c| *c != '⇧').collect();
                entry = Entry {
                    keys: format!("{shared}{}/{}", bare(&first), bare(&second)),
                    word: w.to_string(),
                    prefix: false,
                    covers: vec![first.name(), second.name()],
                };
            }
        }
        out.push((folds[i].actions.clone(), entry));
    }
    merge_same_words(out)
}

const MERGED_KEYS: usize = 20;

/// Entries that say the same word are one entry, their keys joined with
/// `,` (either key does it): `h/j/k/l,⇧←/↓/↑/→ focus`. Kept where the
/// first one was.
fn merge_same_words<T>(entries: Vec<(T, Entry)>) -> Vec<(T, Entry)> {
    let mut out: Vec<(T, Entry)> = Vec::new();
    for (tag, e) in entries {
        // Up to MERGED_KEYS cells of keys: past that the list stops
        // reading as "either of these" and starts a second entry.
        match out.iter_mut().rev().find(|(_, o)| {
            !e.prefix
                && !o.prefix
                && o.word == e.word
                && cells(&o.keys) + 1 + cells(&e.keys) <= MERGED_KEYS
        }) {
            Some((_, o)) => {
                o.keys = format!("{},{}", o.keys, e.keys);
                o.covers.extend(e.covers);
            }
            None => out.push((tag, e)),
        }
    }
    out
}

/// The free keys of a key mode for turning the hint's page: `Tab` /
/// `⇧Tab`, unless the mode binds them (the move mode's `Tab`), in which
/// case `⇧Tab` alone turns forward. A passthrough mode has none: every
/// key it doesn't bind belongs to the terminal.
pub fn mode_paging(km: &Keymap, mode: &str) -> (Option<KeyChord>, Option<KeyChord>) {
    if km.is_passthrough(mode) {
        return (None, None);
    }
    let tab = KeyChord::parse("tab").expect("tab");
    let back = KeyChord::parse("shift+tab").expect("shift+tab");
    let free = |c: &KeyChord| km.lookup(Some(mode), c).is_none();
    match (free(&tab), free(&back)) {
        (true, true) => (Some(tab), Some(back)),
        (true, false) => (Some(tab), None),
        (false, true) => (Some(back), None),
        (false, false) => (None, None),
    }
}

/// `?` opens the full list from a key mode that leaves it free.
pub fn mode_help_key(km: &Keymap, mode: &str) -> Option<KeyChord> {
    let q = KeyChord::parse("?").expect("?");
    (!km.is_passthrough(mode) && km.lookup(Some(mode), &q).is_none()).then_some(q)
}

/// The first chord of `level` that does `action` and nothing else.
fn chord_for(km: &Keymap, level: Option<&str>, action: &Action) -> Option<KeyChord> {
    km.bindings(level)
        .into_iter()
        .find(|(_, acts)| crate::help::doing(acts, level) == [action.clone()])
        .map(|(c, _)| c)
}

/// The chords that reach `mode`, as the hint spells them: `⌘p r`.
fn mode_way_in(km: &Keymap, mode: &str) -> String {
    let enters = |level: Option<&str>| {
        km.bindings(level)
            .into_iter()
            .find(|(_, acts)| {
                acts.iter()
                    .any(|a| matches!(a, Action::Mode(m) if m == mode))
            })
            .map(|(c, _)| c)
    };
    if let Some(c) = enters(None) {
        return short(&c, false);
    }
    for parent in km.mode_names() {
        if let (Some(k), Some(p)) = (
            enters(Some(parent)),
            km.bindings(None)
                .into_iter()
                .find(|(_, acts)| *acts == [Action::Mode(parent.clone())])
                .map(|(c, _)| c),
        ) {
            return format!("{} {}", short(&p, false), short(&k, false));
        }
    }
    String::new()
}

/// The ⌘-held level (`mode` `None`) or a key mode's, from the live
/// keymap. `pinned`: the hint was asked for (⌘.) and stays after ⌘ is
/// let go, so plain `Tab` / `?` are the hint's; while ⌘ is held only ⌘
/// chords reach Ply (⌘Tab is the app switcher), so ⌘. turns the page.
pub fn keymap_level(km: &Keymap, mode: Option<&str>, pinned: bool) -> Level {
    let entries = level_entries(km, mode);
    match mode {
        None => {
            let groups: Vec<Entry> = entries
                .iter()
                .filter(|(_, e)| e.prefix)
                .map(|(_, e)| e.clone())
                .collect();
            let topics = TOPICS
                .iter()
                .map(|t| Topic {
                    name: t.to_string(),
                    entries: entries
                        .iter()
                        .filter(|(a, e)| !e.prefix && topic_of(&a[0]) == *t)
                        .map(|(_, e)| e.clone())
                        .collect(),
                })
                .filter(|t| !t.entries.is_empty())
                .collect();
            // The tail spells whole chords (`⌘.`): a bare `.` at the
            // end of the row reads as punctuation, not as a key.
            let more = if pinned {
                Some("Tab".to_string())
            } else {
                chord_for(km, None, &Action::WhichKey).map(|c| short(&c, false))
            };
            let help = chord_for(km, None, &Action::Help).map(|c| {
                if pinned {
                    "?".to_string()
                } else {
                    short(&c, false)
                }
            });
            Level {
                title: "⌘".into(),
                short_title: None,
                groups,
                topics,
                more,
                help,
                footer: if pinned {
                    "Esc close".into()
                } else {
                    "release ⌘ close".into()
                },
            }
        }
        Some(m) => {
            let way = mode_way_in(km, m);
            let leaves = KeyChord::parse("esc")
                .and_then(|c| km.lookup(Some(m), &c))
                .is_some_and(|a| a == [Action::Mode("normal".into())]);
            Level {
                title: if way.is_empty() {
                    m.to_string()
                } else {
                    format!("{way} {m}")
                },
                short_title: None,
                groups: Vec::new(),
                topics: vec![Topic {
                    name: String::new(),
                    entries: entries.into_iter().map(|(_, e)| e).collect(),
                }],
                more: mode_paging(km, m).0.map(|c| short(&c, false)),
                help: mode_help_key(km, m).map(|c| short(&c, false)),
                footer: if leaves {
                    "Esc back".into()
                } else {
                    String::new()
                },
            }
        }
    }
}

/// A built-in mode's table key (`ctrl+u/d`, `shift+enter, up`) as the
/// hint shows it (`⌃u/d`, `⇧⏎,↑`).
pub fn short_spelling(keys: &str) -> String {
    keys.split(", ")
        .map(|alt| {
            alt.split('/')
                .map(|k| {
                    let mut s = k.to_string();
                    for (from, to) in [
                        ("ctrl+", "⌃"),
                        ("alt+", "⌥"),
                        ("cmd+", "⌘"),
                        ("shift+", "⇧"),
                    ] {
                        s = s.replace(from, to);
                    }
                    let (m, name) =
                        s.split_at(s.len() - s.trim_start_matches(['⌃', '⌥', '⌘', '⇧']).len());
                    let name = match name {
                        "left" => "←",
                        "down" => "↓",
                        "up" => "↑",
                        "right" => "→",
                        "enter" => "⏎",
                        "esc" => "Esc",
                        "tab" => "Tab",
                        "space" => "Space",
                        "pageup" => "PgUp",
                        "pagedown" => "PgDn",
                        "home" => "Home",
                        "end" => "End",
                        other => other,
                    };
                    format!("{m}{name}")
                })
                .collect::<Vec<_>>()
                .join("/")
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// A built-in mode (copy mode, the search, a confirm) from its table.
/// `paging`: Tab turns the page (no built-in mode takes Tab); `help`:
/// `?` opens the full list (copy mode: the search types it, a confirm
/// must be answered).
pub fn builtin_level(
    b: &BuiltinMode,
    title: String,
    short_title: Option<String>,
    footer: &str,
    help: bool,
) -> Level {
    Level {
        title,
        short_title,
        groups: Vec::new(),
        topics: b
            .topics
            .iter()
            .map(|t| Topic {
                name: t.name.to_string(),
                entries: merge_same_words(
                    t.keys
                        .iter()
                        .map(|(k, w, _)| {
                            (
                                (),
                                Entry {
                                    keys: short_spelling(k),
                                    word: (*w).to_string(),
                                    prefix: false,
                                    covers: klug_help::expand_keys(k),
                                },
                            )
                        })
                        .collect(),
                )
                .into_iter()
                .map(|(_, e)| e)
                .collect(),
            })
            .collect(),
        more: Some("Tab".into()),
        help: help.then(|| "?".to_string()),
        footer: footer.to_string(),
    }
}

/// Where a key sequence typed from the terminal lands: a level with a
/// hint, or the actions it runs. `ply hint` walks it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Walk {
    Top,
    Mode(String),
    Copy,
    Search,
    Runs(Vec<Action>),
}

pub fn walk(km: &Keymap, chords: &[KeyChord]) -> Result<Walk, String> {
    let mut at = Walk::Top;
    for c in chords {
        let mode = match &at {
            Walk::Top => None,
            Walk::Mode(m) => Some(m.as_str()),
            other => {
                return Err(format!(
                    "{other:?} has no keymap; {} goes nowhere",
                    c.name()
                ));
            }
        };
        let Some(acts) = km.lookup(mode, c) else {
            return Err(format!("{} is not bound here", c.name()));
        };
        let doing = crate::help::doing(acts, mode);
        let leaves = matches!(acts.last(), Some(Action::Mode(n)) if n == "normal");
        at = match (doing.as_slice(), mode) {
            (d, _) if d.contains(&Action::CopyMode) => Walk::Copy,
            (d, _) if d.contains(&Action::Search) => Walk::Search,
            ([Action::Mode(m)], _) => Walk::Mode(m.clone()),
            ([], _) if leaves => Walk::Top,
            // A sticky mode's key acts and the mode stays.
            (_, Some(m)) if !leaves => Walk::Mode(m.to_string()),
            _ => Walk::Runs(doing),
        };
    }
    Ok(at)
}

/// The level a walk ends on, as the window would build it.
pub fn walk_level(km: &Keymap, at: &Walk, pinned: bool) -> Option<Level> {
    use crate::help::{COPY_MODE, SEARCH_MODE};
    Some(match at {
        Walk::Top => keymap_level(km, None, pinned),
        Walk::Mode(m) => keymap_level(km, Some(m), pinned),
        Walk::Copy => builtin_level(&COPY_MODE, "copy mode".into(), None, "q leave", true),
        Walk::Search => builtin_level(
            &SEARCH_MODE,
            "search:".into(),
            Some("search".into()),
            "Esc close",
            false,
        ),
        Walk::Runs(_) => return None,
    })
}

/// `ply hint [--width N] [--pinned] [--preset P] [chord…]`: every page
/// of the hint the window shows after those keys (`cmd+g '['` is copy
/// mode), one per line, fitted to N cells (80). No window, no daemon:
/// the keymap is the config's (`[keys]`), or preset P.
pub fn run(args: &[String]) -> anyhow::Result<()> {
    let mut width = 80usize;
    let mut pinned = false;
    let mut preset: Option<String> = None;
    let mut chords = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--width" | "-w" => {
                width = it
                    .next()
                    .and_then(|w| w.parse().ok())
                    .ok_or_else(|| anyhow::anyhow!("--width takes a number of cells"))?;
            }
            "--pinned" => pinned = true,
            "--preset" => {
                preset = Some(
                    it.next()
                        .cloned()
                        .ok_or_else(|| anyhow::anyhow!("--preset takes a name"))?,
                )
            }
            c => {
                chords.push(KeyChord::parse(c).ok_or_else(|| anyhow::anyhow!("not a chord: {c}"))?)
            }
        }
    }
    let km = match preset {
        Some(p) => Keymap::preset(&p),
        None => Keymap::from_config(&ply_config::load(&ply_config::default_path()).keys),
    };
    let at = walk(&km, &chords).map_err(|e| anyhow::anyhow!(e))?;
    let Some(level) = walk_level(&km, &at, pinned) else {
        if let Walk::Runs(acts) = at {
            println!("runs: {}", words(&acts));
        }
        return Ok(());
    };
    for p in pages(&level, width) {
        println!("{}", p.text().trim_end());
    }
    Ok(())
}

#[cfg(test)]
mod tests;
