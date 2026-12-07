//! Syntax highlighting shared by the editor and the Files-tab preview.
//!
//! Two jobs:
//!
//! - **Which grammar.** [`syntax_set`] is bat's set via `two-face` (TOML,
//!   TypeScript, Dockerfile, … which syntect's stock set lacks), and
//!   [`syntax_for`] resolves a file by extension, then by whole file name
//!   (`Makefile`, `Dockerfile`, `.bashrc`, `COMMIT_EDITMSG`), then by its
//!   first line (shebangs).
//! - **Stateful highlighting.** edtui highlights each line with a fresh
//!   parser, so a `"""` docstring or `/* … */` comment is code again from
//!   its second line on. [`SyntaxCache`] carries syntect's parse state
//!   from line to line, checkpoints it every 32 rows, and keeps spans only
//!   for the rows on (and near) the screen, so a re-render with the same
//!   text re-parses nothing and a big file costs memory per screen, not
//!   per line.

use std::collections::BTreeMap;
use std::ops::Range;
use std::path::Path;
use std::sync::OnceLock;

use edtui::{Lines, RowIndex};
use ratatui::style::{Color, Modifier, Style};
use syntect::highlighting::{
    FontStyle, HighlightIterator, HighlightState, Highlighter, Style as SynStyle, Theme,
};
use syntect::parsing::{ParseState, ScopeStack, SyntaxReference, SyntaxSet};

/// Every how many rows [`SyntaxCache`] keeps a parser checkpoint. An edit
/// re-parses from the checkpoint at or before the changed row.
pub(crate) const CHECKPOINT_EVERY: usize = 32;

/// Lines longer than this (in chars) are not parsed — syntect's cost on a
/// minified one-line bundle is unbounded. The parser state carries over
/// them unchanged.
const MAX_PARSE_CHARS: usize = 8 * 1024;

/// The shared syntax set: bat's grammars, newline flavour.
pub fn syntax_set() -> &'static SyntaxSet {
    static S: OnceLock<SyntaxSet> = OnceLock::new();
    S.get_or_init(two_face::syntax::extra_newlines)
}

/// The shared theme — edtui's bundled `dracula`, which the editor has
/// always used, so reusing its dump adds nothing to the binary.
pub fn theme() -> &'static Theme {
    static T: OnceLock<Theme> = OnceLock::new();
    T.get_or_init(|| {
        edtui::THEME_SET
            .themes
            .get("dracula")
            .cloned()
            .unwrap_or_default()
    })
}

fn highlighter() -> &'static Highlighter<'static> {
    static H: OnceLock<Highlighter<'static>> = OnceLock::new();
    H.get_or_init(|| Highlighter::new(theme()))
}

/// The colour schemes `[editor] theme` / `:colorscheme` know by name
/// (any other two-face / bat theme name works too, lowercased with `-`
/// for spaces, as does a path to a `.tmTheme`).
pub const THEME_NAMES: &[&str] = &[
    "dracula",
    "github-dark",
    "github-light",
    "solarized-dark",
    "solarized-light",
    "gruvbox-dark",
];

/// A loaded colour scheme: the theme and its highlighter, both living for
/// the process (loaded once per name). Cheap to clone and compare.
#[derive(Clone, Copy)]
pub struct ThemeRef {
    pub name: &'static str,
    theme: &'static Theme,
    hl: &'static Highlighter<'static>,
}

impl std::fmt::Debug for ThemeRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ThemeRef({})", self.name)
    }
}

impl PartialEq for ThemeRef {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self.theme, other.theme)
    }
}

impl Default for ThemeRef {
    fn default() -> Self {
        Self {
            name: "dracula",
            theme: theme(),
            hl: highlighter(),
        }
    }
}

impl ThemeRef {
    /// The theme itself.
    #[must_use]
    pub fn theme(&self) -> &'static Theme {
        self.theme
    }
}

const GITHUB_DARK: &str = include_str!("themes/github-dark.tmTheme");

fn bundled_theme(name: &str) -> Option<Theme> {
    use two_face::theme::{EmbeddedLazyThemeSet, EmbeddedThemeName};
    let want = match name {
        "github-dark" => {
            let mut r = std::io::Cursor::new(GITHUB_DARK.as_bytes());
            return syntect::highlighting::ThemeSet::load_from_reader(&mut r).ok();
        }
        "dracula" => EmbeddedThemeName::Dracula,
        "github-light" | "github" => EmbeddedThemeName::Github,
        "solarized-dark" => EmbeddedThemeName::SolarizedDark,
        "solarized-light" => EmbeddedThemeName::SolarizedLight,
        "gruvbox-dark" => EmbeddedThemeName::GruvboxDark,
        other => *EmbeddedLazyThemeSet::theme_names().iter().find(|n| {
            let n = n.as_name().to_lowercase().replace([' ', '_', '.'], "-");
            n == other
        })?,
    };
    Some(two_face::theme::extra().get(want).clone())
}

/// Load the colour scheme `name` (a [`THEME_NAMES`] entry, another bat
/// theme name, or a path to a `.tmTheme`), once per name.
pub fn theme_named(name: &str) -> Result<ThemeRef, String> {
    use std::collections::HashMap;
    use std::sync::Mutex;
    static LOADED: OnceLock<Mutex<HashMap<String, ThemeRef>>> = OnceLock::new();
    let key = name.trim().to_string();
    if key.is_empty() || key == "dracula" {
        return Ok(ThemeRef::default());
    }
    let map = LOADED.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(t) = map.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
        return Ok(*t);
    }
    let theme = if key.ends_with(".tmTheme") || key.contains('/') {
        let path = if let Some(rest) = key.strip_prefix("~/") {
            std::env::var_os("HOME")
                .map(|h| std::path::PathBuf::from(h).join(rest))
                .unwrap_or_else(|| std::path::PathBuf::from(&key))
        } else {
            std::path::PathBuf::from(&key)
        };
        syntect::highlighting::ThemeSet::get_theme(&path)
            .map_err(|e| format!("theme {key}: {e}"))?
    } else {
        bundled_theme(&key.to_lowercase()).ok_or_else(|| {
            format!("unknown theme `{key}` - one of {}", THEME_NAMES.join(", "))
        })?
    };
    let theme: &'static Theme = Box::leak(Box::new(theme));
    let hl: &'static Highlighter<'static> = Box::leak(Box::new(Highlighter::new(theme)));
    let name: &'static str = Box::leak(key.clone().into_boxed_str());
    let t = ThemeRef { name, theme, hl };
    map.lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(key, t);
    Ok(t)
}

/// Grammar for a bare extension (`"rs"`, `"toml"`), `None` when unknown.
pub fn syntax_for_ext(ext: &str) -> Option<&'static SyntaxReference> {
    let ss = syntax_set();
    ss.find_syntax_by_extension(ext).filter(|s| !is_plain(s))
}

/// Grammar for a file: by extension, then whole file name, then first
/// line. `None` means plain text.
pub fn syntax_for(path: &Path, first_line: &str) -> Option<&'static SyntaxReference> {
    let ss = syntax_set();
    if let Some(s) = path
        .extension()
        .and_then(|e| e.to_str())
        .and_then(syntax_for_ext)
    {
        return Some(s);
    }
    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
        // Sublime grammars list whole names (`Makefile`, `Dockerfile`,
        // `.bashrc`) among their "extensions"; some list dotfiles without
        // the dot (`gitignore`).
        let bare = name.strip_prefix('.').unwrap_or(name);
        if let Some(s) = syntax_for_ext(name).or_else(|| syntax_for_ext(bare)) {
            return Some(s);
        }
    }
    ss.find_syntax_by_first_line(first_line)
        .filter(|s| !is_plain(s))
}

fn is_plain(s: &SyntaxReference) -> bool {
    s.name == "Plain Text"
}

/// Convert a syntect style to ratatui, dropping the theme background and
/// the theme's default foreground so plain text keeps the host
/// terminal's palette.
#[must_use]
pub fn to_ratatui_style(style: SynStyle) -> Style {
    to_ratatui_style_with(style, theme())
}

/// [`to_ratatui_style`] for spans highlighted with `theme`.
#[must_use]
pub fn to_ratatui_style_with(style: SynStyle, theme: &Theme) -> Style {
    let mut s = Style::default();
    let default_fg = theme.settings.foreground;
    let fg = style.foreground;
    if default_fg != Some(fg) {
        s = s.fg(Color::Rgb(fg.r, fg.g, fg.b));
    }
    if style.font_style.contains(FontStyle::BOLD) {
        s = s.add_modifier(Modifier::BOLD);
    }
    if style.font_style.contains(FontStyle::ITALIC) {
        s = s.add_modifier(Modifier::ITALIC);
    }
    if style.font_style.contains(FontStyle::UNDERLINE) {
        s = s.add_modifier(Modifier::UNDERLINED);
    }
    s
}

/// Highlight a whole text in one go (the Files-tab preview). Each item
/// is one line: `(text, style)` runs without the trailing newline.
#[must_use]
pub fn highlight_text(text: &str, syntax: Option<&SyntaxReference>) -> Vec<Vec<(String, Style)>> {
    let ss = syntax_set();
    let syntax = syntax.unwrap_or_else(|| ss.find_syntax_plain_text());
    let h = highlighter();
    let mut parse = ParseState::new(syntax);
    let mut hl = HighlightState::new(h, ScopeStack::new());
    let mut out = Vec::new();
    for line in syntect::util::LinesWithEndings::from(text) {
        let ops = parse.parse_line(line, ss).unwrap_or_default();
        let runs = HighlightIterator::new(&mut hl, &ops, line, h)
            .filter_map(|(st, t)| {
                let t = t.trim_end_matches(['\n', '\r']);
                (!t.is_empty()).then(|| (t.to_string(), to_ratatui_style(st)))
            })
            .collect();
        out.push(runs);
    }
    out
}

/// One styled run on a row: `cols` in chars, end exclusive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SynSpan {
    pub cols: Range<usize>,
    pub style: Style,
}

#[derive(Clone, PartialEq, Eq)]
struct LineState {
    parse: ParseState,
    highlight: HighlightState,
}

/// Rows kept on each side of a requested window, so a one-row scroll back
/// up doesn't re-parse from a checkpoint every step.
const SPAN_SLACK: usize = CHECKPOINT_EVERY / 2;

/// How far past an edit [`SyntaxCache::edit_rows`] parses looking for the
/// state to meet the old one before it ends the prefix there instead.
const CONVERGE_LIMIT: usize = 2 * CHECKPOINT_EVERY;

/// Per-buffer syntax spans with syntect state carried across lines.
///
/// The parse is a *prefix* of the document: `hashes[i]` is the hash of
/// row `i`'s text as parsed, `frontier` the parser state at the start of
/// row `hashes.len()`, and `checkpoints` `(row, state at its start)`
/// about every [`CHECKPOINT_EVERY`] rows (exactly, until an edit moved the
/// rows below it). Those are all the cache keeps per row — spans (and the
/// state each row started in, `states`) are only *materialised* for the
/// windows the last [`SyntaxCache::ensure`] asked for (plus [`SPAN_SLACK`]
/// rows each side). A window outside what is materialised re-parses from
/// the checkpoint at or before it, or from `tail`, the state where the
/// last materialised run stopped (so scrolling down one row parses one
/// row). An edit whose rows are known ([`SyntaxCache::edit_rows`])
/// re-parses those rows and stops where the state after them meets the
/// one already there (typing in a line: one row); otherwise
/// ([`SyntaxCache::invalidate_changed`]) the prefix rolls back to the
/// checkpoint at or before the first changed row.
pub struct SyntaxCache {
    syntax: Option<&'static SyntaxReference>,
    hashes: Vec<u64>,
    checkpoints: Vec<(usize, LineState)>,
    frontier: Option<LineState>,
    spans: BTreeMap<usize, Vec<SynSpan>>,
    states: BTreeMap<usize, LineState>,
    tail: Option<(usize, LineState)>,
    parses: usize,
    theme: ThemeRef,
    /// Keep every materialised row (the pre-window behaviour). Test-only:
    /// it is the reference the windowed output is compared against.
    #[cfg(test)]
    unbounded: bool,
}

impl Default for SyntaxCache {
    fn default() -> Self {
        Self::new()
    }
}

impl SyntaxCache {
    /// An empty, plain-text cache.
    #[must_use]
    pub fn new() -> Self {
        Self {
            syntax: None,
            hashes: Vec::new(),
            checkpoints: Vec::new(),
            frontier: None,
            spans: BTreeMap::new(),
            states: BTreeMap::new(),
            tail: None,
            parses: 0,
            theme: ThemeRef::default(),
            #[cfg(test)]
            unbounded: false,
        }
    }

    /// The grammar in use; `None` is plain text.
    #[must_use]
    pub fn syntax(&self) -> Option<&'static SyntaxReference> {
        self.syntax
    }

    /// The colour scheme in use.
    #[must_use]
    pub fn theme(&self) -> ThemeRef {
        self.theme
    }

    /// Switch colour scheme. A different one drops everything cached
    /// (spans carry their colours, highlight state its scope stack).
    pub fn set_theme(&mut self, theme: ThemeRef) {
        if self.theme != theme {
            self.theme = theme;
            self.clear();
        }
    }

    /// Switch grammar. A different one drops everything cached.
    pub fn set_syntax(&mut self, syntax: Option<&'static SyntaxReference>) {
        let same = match (self.syntax, syntax) {
            (None, None) => true,
            (Some(a), Some(b)) => std::ptr::eq(a, b),
            _ => false,
        };
        if !same {
            self.syntax = syntax;
            self.clear();
        }
    }

    fn clear(&mut self) {
        self.hashes.clear();
        self.checkpoints.clear();
        self.frontier = None;
        self.spans.clear();
        self.states.clear();
        self.tail = None;
    }

    /// Drop the materialised spans (a detached session sheds them). The
    /// checkpoints stay, so the next render re-parses at most one
    /// checkpoint interval before its window.
    pub fn shed(&mut self) {
        self.spans = BTreeMap::new();
        self.states = BTreeMap::new();
        self.tail = None;
    }

    #[cfg(test)]
    pub(crate) fn set_unbounded(&mut self, on: bool) {
        self.unbounded = on;
    }

    /// How many lines have been parsed over this cache's life. Test hook —
    /// it is what makes "a cursor move re-parses nothing" checkable.
    #[must_use]
    pub fn parses(&self) -> usize {
        self.parses
    }

    /// How many rows currently hold materialised spans. Test hook — it is
    /// what makes "memory follows the screen, not the file" checkable.
    #[must_use]
    pub fn span_rows(&self) -> usize {
        self.spans.len()
    }

    /// Drop everything from the first row whose text no longer matches
    /// what was parsed. `O(first changed row)` hashes; call once per text
    /// change, not per render. Returns how many leading rows are known
    /// unchanged — the bracket table resumes from there. `0` for plain
    /// text, which keeps no hashes.
    pub fn invalidate_changed(&mut self, lines: &Lines) -> usize {
        let total = lines.len();
        let first_bad = self
            .hashes
            .iter()
            .enumerate()
            .find(|(row, h)| *row >= total || row_hash(lines, *row) != **h)
            .map(|(row, _)| row);
        match first_bad {
            Some(row) => {
                self.truncate_to(row);
                row
            }
            None => self.hashes.len(),
        }
    }

    fn truncate_to(&mut self, row: usize) {
        let k = self.checkpoints.partition_point(|(r, _)| *r <= row);
        if k == 0 {
            // No checkpoint that early can exist without the rows before
            // it; start over.
            self.clear();
            return;
        }
        let keep = self.checkpoints[k - 1].0;
        self.checkpoints.truncate(k);
        self.hashes.truncate(keep);
        self.frontier = Some(self.checkpoints[k - 1].1.clone());
        self.spans.split_off(&keep);
        self.states.split_off(&keep);
        if self.tail.as_ref().is_some_and(|(t, _)| *t > keep) {
            self.tail = None;
        }
    }

    /// The parser state at the start of `row` when the cache knows it
    /// without parsing: a materialised row, a checkpoint, the frontier.
    fn known_start(&self, row: usize) -> Option<&LineState> {
        if row == self.hashes.len() {
            return self.frontier.as_ref();
        }
        if let Some(st) = self.states.get(&row) {
            return Some(st);
        }
        let k = self.checkpoints.partition_point(|(r, _)| *r < row);
        self.checkpoints
            .get(k)
            .filter(|(r, _)| *r == row)
            .map(|(_, st)| st)
    }

    /// Take a text change whose rows are known: rows `e.first..e.old_end`
    /// became `e.first..e.new_end`. Re-parses from the first changed row
    /// and stops as soon as the state at the start of a row equals the
    /// state that row started in before (from there on every row parses
    /// as it did; its spans only move by the change in row count): typing
    /// inside a line costs that one line, where rolling back to a
    /// checkpoint re-parsed up to the end of the screen. When the state
    /// does not meet the old one within [`CONVERGE_LIMIT`] rows (an opened
    /// block comment) or the old one is not known, the parse so far
    /// becomes the end of the prefix. The spans that come out are the
    /// same as after [`SyntaxCache::invalidate_changed`]: a row's spans
    /// are a pure function of its text and the state it starts in.
    pub fn edit_rows(&mut self, lines: &Lines, e: crate::rowedit::RowEdit) {
        let len = self.hashes.len();
        if self.syntax.is_none() || e.first >= len {
            // Nothing parsed at or after the edit: the prefix stands.
            return;
        }
        if e.old_end > len {
            self.truncate_to(e.first);
            return;
        }
        let Some(start) = self.known_start(e.first).cloned() else {
            self.truncate_to(e.first);
            return;
        };
        let ss = syntax_set();
        let (h, th) = (self.theme.hl, self.theme.theme);
        let delta = e.delta();
        let mut text = String::new();
        let mut st = start;
        // Per new row from `e.first`: spans, hash, the state it started in.
        let mut parsed: Vec<(Vec<SynSpan>, u64, LineState)> = Vec::new();
        let mut row = e.first;
        let met = loop {
            if row >= e.new_end {
                let old_row = (row as isize - delta) as usize;
                if old_row >= len {
                    // The old prefix ended here: so does the new one.
                    break false;
                }
                match self.known_start(old_row) {
                    Some(old) if *old == st => break true,
                    Some(_) if row < e.new_end + CONVERGE_LIMIT => {}
                    _ => break false,
                }
            }
            let chars = row_slice(lines, row);
            let begin = st.clone();
            let spans = parse_chars(&mut st, chars, &mut text, ss, h, th);
            self.parses += 1;
            parsed.push((spans, hash_chars(chars), begin));
            row += 1;
        };
        let first = e.first;
        let old_end = (row as isize - delta) as usize;
        // Rows past the edit keep their place shifted by `delta` when the
        // state met the old one; otherwise they are dropped and the prefix
        // ends at `row`.
        let shift = |r: usize| (r as isize + delta) as usize;
        let mut cps = std::mem::take(&mut self.checkpoints);
        let after: Vec<(usize, LineState)> = if met {
            cps.iter()
                .filter(|(r, _)| *r >= old_end)
                .map(|(r, st)| (shift(*r), st.clone()))
                .collect()
        } else {
            Vec::new()
        };
        cps.retain(|(r, _)| *r <= first);
        let mut last = cps.last().map_or(0, |(r, _)| *r);
        for (i, (_, _, begin)) in parsed.iter().enumerate() {
            let r = first + i;
            if r > first && r >= last + CHECKPOINT_EVERY {
                cps.push((r, begin.clone()));
                last = r;
            }
        }
        cps.extend(after);
        self.checkpoints = cps;

        let moved_spans = self.spans.split_off(&first);
        let moved_states = self.states.split_off(&first);
        if met {
            self.spans.extend(
                moved_spans
                    .into_iter()
                    .filter(|(r, _)| *r >= old_end)
                    .map(|(r, v)| (shift(r), v)),
            );
            self.states.extend(
                moved_states
                    .into_iter()
                    .filter(|(r, _)| *r >= old_end)
                    .map(|(r, v)| (shift(r), v)),
            );
        }
        let mut hashes = Vec::with_capacity(parsed.len());
        for (i, (spans, hash, begin)) in parsed.into_iter().enumerate() {
            self.spans.insert(first + i, spans);
            self.states.insert(first + i, begin);
            hashes.push(hash);
        }
        if met {
            self.hashes.splice(first..old_end, hashes);
        } else {
            self.hashes.truncate(first);
            self.hashes.extend(hashes);
            self.frontier = Some(st);
        }
        self.tail = match self.tail.take() {
            Some((t, s)) if t <= first => Some((t, s)),
            Some((t, s)) if met && t >= old_end => Some((shift(t), s)),
            _ => None,
        };
        debug_assert!(!met || self.hashes.len() == shift(len));
    }

    /// Materialise spans for every row in `windows` (clamped to the
    /// document), parsing the prefix forward as far as the furthest one.
    /// Rows already materialised cost nothing; rows outside every window
    /// (± [`SPAN_SLACK`]) are dropped afterwards.
    pub fn ensure(&mut self, lines: &Lines, windows: &[Range<usize>]) {
        let Some(syntax) = self.syntax else { return };
        let total = lines.len();
        let wins: Vec<Range<usize>> = windows
            .iter()
            .map(|w| w.start.min(total)..w.end.min(total))
            .filter(|w| !w.is_empty())
            .collect();
        let Some(hi) = wins.iter().map(|w| w.end).max() else {
            return;
        };
        #[cfg(test)]
        let all = self.unbounded;
        #[cfg(not(test))]
        let all = false;
        let keep = |row: usize| {
            all || wins
                .iter()
                .any(|w| row + SPAN_SLACK >= w.start && row < w.end + SPAN_SLACK)
        };
        let ss = syntax_set();
        let h = self.theme.hl;
        let th = self.theme.theme;
        let mut text = String::new();

        // 1. Extend the parsed prefix, materialising window rows on the way.
        if self.hashes.len() < hi {
            let mut st = self.frontier.take().unwrap_or_else(|| LineState {
                parse: ParseState::new(syntax),
                highlight: HighlightState::new(h, ScopeStack::new()),
            });
            while self.hashes.len() < hi {
                let row = self.hashes.len();
                if self
                    .checkpoints
                    .last()
                    .is_none_or(|(r, _)| row >= r + CHECKPOINT_EVERY)
                {
                    self.checkpoints.push((row, st.clone()));
                }
                if keep(row) {
                    self.states.insert(row, st.clone());
                }
                let chars = row_slice(lines, row);
                let spans = parse_chars(&mut st, chars, &mut text, ss, h, th);
                self.parses += 1;
                self.hashes.push(hash_chars(chars));
                if keep(row) && !self.spans.contains_key(&row) {
                    self.spans.insert(row, spans);
                }
            }
            self.frontier = Some(st);
        }

        // 2. Fill the gaps inside each window from the nearest known state.
        for w in &wins {
            let mut row = w.start;
            while row < w.end {
                if self.spans.contains_key(&row) {
                    row += 1;
                    continue;
                }
                let gap_end = (row..w.end)
                    .find(|r| self.spans.contains_key(r))
                    .unwrap_or(w.end);
                self.fill(lines, row, gap_end, &keep, &mut text);
                row = gap_end;
            }
        }

        // 3. Drop what no window wants.
        self.spans.retain(|row, _| keep(*row));
        self.states.retain(|row, _| keep(*row));
    }

    /// Parse rows `a..b` (all inside the prefix) from the nearest state at
    /// or before `a`, keeping spans for every row `keep` wants.
    fn fill(
        &mut self,
        lines: &Lines,
        a: usize,
        b: usize,
        keep: &dyn Fn(usize) -> bool,
        text: &mut String,
    ) {
        let ss = syntax_set();
        let h = self.theme.hl;
        let th = self.theme.theme;
        let k = self.checkpoints.partition_point(|(r, _)| *r <= a);
        let Some((cp_row, cp_st)) = k.checked_sub(1).map(|k| &self.checkpoints[k]) else {
            return;
        };
        let cp_row = *cp_row;
        let (mut row, mut st) = match self.tail.take() {
            Some((t, st)) if t <= a && t >= cp_row => (t, st),
            _ => (cp_row, cp_st.clone()),
        };
        while row < b {
            if keep(row) {
                self.states.insert(row, st.clone());
            }
            let chars = row_slice(lines, row);
            let spans = parse_chars(&mut st, chars, text, ss, h, th);
            self.parses += 1;
            if keep(row) && !self.spans.contains_key(&row) {
                self.spans.insert(row, spans);
            }
            row += 1;
        }
        self.tail = Some((b, st));
    }

    /// Materialised spans for `row`, `None` when it isn't materialised (or
    /// the buffer is plain text).
    #[must_use]
    pub fn spans(&self, row: usize) -> Option<&[SynSpan]> {
        self.spans.get(&row).map(Vec::as_slice)
    }
}

fn row_slice(lines: &Lines, row: usize) -> &[char] {
    lines.get(RowIndex::new(row)).map_or(&[][..], Vec::as_slice)
}

/// One row through the parser: over-long rows are skipped (state carries
/// over unchanged), everything else is parsed with its newline.
fn parse_chars(
    st: &mut LineState,
    chars: &[char],
    text: &mut String,
    ss: &SyntaxSet,
    h: &Highlighter<'_>,
    th: &Theme,
) -> Vec<SynSpan> {
    if chars.len() > MAX_PARSE_CHARS {
        return Vec::new();
    }
    text.clear();
    text.extend(chars.iter());
    text.push('\n');
    parse_row(st, text, ss, h, th)
}

fn parse_row(
    st: &mut LineState,
    text: &str,
    ss: &SyntaxSet,
    h: &Highlighter<'_>,
    th: &Theme,
) -> Vec<SynSpan> {
    let Ok(ops) = st.parse.parse_line(text, ss) else {
        return Vec::new();
    };
    let mut out: Vec<SynSpan> = Vec::new();
    let mut col = 0usize;
    for (style, piece) in HighlightIterator::new(&mut st.highlight, &ops, text, h) {
        let piece = piece.trim_end_matches('\n');
        let n = piece.chars().count();
        if n == 0 {
            continue;
        }
        let style = to_ratatui_style_with(style, th);
        if style != Style::default() {
            match out.last_mut() {
                Some(last) if last.cols.end == col && last.style == style => last.cols.end += n,
                _ => out.push(SynSpan {
                    cols: col..col + n,
                    style,
                }),
            }
        }
        col += n;
    }
    out
}

fn row_hash(lines: &Lines, row: usize) -> u64 {
    hash_chars(row_slice(lines, row))
}

/// A row's hash, for finding the rows an edit changed (the syntax
/// prefix here, the folds' line hashes). FNV-1a over the chars and the
/// length: `[char]`'s `Hash` feeds SipHash one `write_u32` per char,
/// and both callers hash every row of the file on each text change - on
/// an 11,000-line file that was a fifth of a typed key's frame. Compared
/// only within one process, never stored.
pub(crate) fn hash_chars(chars: &[char]) -> u64 {
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut h: u64 = 0xcbf2_9ce4_8422_2325 ^ chars.len() as u64;
    for &c in chars {
        h = (h ^ u64::from(u32::from(c))).wrapping_mul(PRIME);
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(s: Option<&SyntaxReference>) -> &str {
        s.map_or("<plain>", |s| s.name.as_str())
    }

    #[test]
    fn resolves_toml_markdown_makefile_and_shebang() {
        assert_eq!(name(syntax_for(Path::new("Cargo.toml"), "")), "TOML");
        assert_eq!(name(syntax_for(Path::new("README.md"), "# hi")), "Markdown");
        assert_eq!(
            name(syntax_for(Path::new("/x/Makefile"), "all:")),
            "Makefile"
        );
        let sh = syntax_for(Path::new("/usr/local/bin/deploy"), "#!/usr/bin/env bash");
        assert!(name(sh).to_lowercase().contains("bash"), "got {}", name(sh));
    }

    #[test]
    fn resolves_extensionless_system_files() {
        assert_eq!(
            name(syntax_for(Path::new("Dockerfile"), "FROM x")),
            "Dockerfile"
        );
        assert_ne!(
            name(syntax_for(Path::new("/home/u/.bashrc"), "")),
            "<plain>"
        );
        assert_ne!(
            name(syntax_for(Path::new(".gitignore"), "target/")),
            "<plain>"
        );
        assert_ne!(name(syntax_for(Path::new("x.ts"), "")), "<plain>");
        assert!(syntax_for(Path::new("notes.txt"), "hello").is_none());
    }

    /// Plan test 7 (themes): a keyword's colour follows the scheme, every
    /// named scheme loads, a bad name says which ones exist, and a
    /// `.tmTheme` path loads.
    #[test]
    fn themes_switch_the_span_colours() {
        let lines = Lines::from("fn main() { let x = \"s\"; }");
        let style_with = |t: ThemeRef| {
            let mut c = SyntaxCache::new();
            c.set_syntax(syntax_for_ext("rs"));
            c.set_theme(t);
            c.ensure(&lines, &[0..1]);
            c.spans(0).unwrap().first().unwrap().style
        };
        let dracula = style_with(ThemeRef::default());
        let gruvbox = style_with(theme_named("gruvbox-dark").unwrap());
        let github = style_with(theme_named("github-dark").unwrap());
        assert_ne!(dracula, gruvbox, "`fn` is coloured by the theme");
        assert_ne!(gruvbox, github);
        for n in THEME_NAMES {
            assert!(theme_named(n).is_ok(), "{n} loads");
        }
        assert!(theme_named("nord").is_ok(), "other bat themes by name");
        let err = theme_named("no-such-theme").unwrap_err();
        assert!(err.contains("gruvbox-dark"), "{err}");
        // Same name, same theme: loaded once.
        assert_eq!(theme_named("gruvbox-dark").unwrap(), theme_named("gruvbox-dark").unwrap());
        let dir = std::env::temp_dir().join(format!("kludge-theme-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("mine.tmTheme");
        std::fs::write(&path, GITHUB_DARK).unwrap();
        let mine = theme_named(path.to_str().unwrap()).unwrap();
        assert_eq!(style_with(mine), github, "a .tmTheme path loads");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `edit_rows` under random edits (and pairs of edits composed before
    /// a render) materialises exactly the spans a fresh cache parses from
    /// row 0 for the same windows - in Rust and Python, where an opened
    /// `/*` or `"""` keeps the state from meeting the old one.
    #[test]
    fn edit_rows_spans_match_a_fresh_parse_under_random_edits() {
        use crate::rowedit::tests::{Rng, random_edit, rows_of};
        use crate::rowedit::{RowEdit, row_diff};
        let docs = [
            (
                "rs",
                "fn a() {\n    let s = \"x\"; // c\n    /* b */\n}\n".repeat(30),
            ),
            (
                "py",
                "def a():\n    \"\"\"doc\n    more\"\"\"\n    return 'x'  # c\n\n".repeat(30),
            ),
        ];
        let mut rng = Rng(0x51_7cc1_b727_220a);
        for (ext, text) in docs {
            for _ in 0..12 {
                let mut rows = rows_of(&text);
                let mut cache = SyntaxCache::new();
                cache.set_syntax(syntax_for_ext(ext));
                let mut pending: Option<RowEdit> = None;
                for step in 0..60 {
                    let before = rows.clone();
                    random_edit(&mut rows, &mut rng);
                    let lines = Lines::new(rows.clone());
                    if let Some(e) = row_diff(&before, &lines) {
                        pending = Some(pending.map_or(e, |p| p.then(e)));
                    }
                    if step % 3 == 2 {
                        continue; // two edits before the next render
                    }
                    if let Some(e) = pending.take() {
                        cache.edit_rows(&lines, e);
                    }
                    let n = lines.len();
                    let at = rng.below(n);
                    let window = at.saturating_sub(20)..(at + 20).min(n);
                    let windows = std::slice::from_ref(&window);
                    cache.ensure(&lines, windows);
                    let mut fresh = SyntaxCache::new();
                    fresh.set_syntax(syntax_for_ext(ext));
                    fresh.ensure(&lines, windows);
                    for r in window.clone() {
                        assert_eq!(cache.spans(r), fresh.spans(r), "{ext} step {step} row {r}");
                    }
                    assert!(cache.hashes.len() <= n);
                    for (r, h) in cache.hashes.iter().enumerate() {
                        assert_eq!(*h, hash_chars(&rows[r]), "{ext} step {step} hash {r}");
                    }
                }
            }
        }
    }

    #[test]
    fn default_foreground_is_left_to_the_terminal() {
        let fg = theme().settings.foreground.unwrap();
        let s = to_ratatui_style(SynStyle {
            foreground: fg,
            ..SynStyle::default()
        });
        assert_eq!(s.fg, None);
    }
}
