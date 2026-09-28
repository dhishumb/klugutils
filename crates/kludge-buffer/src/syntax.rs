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
use std::hash::{Hash, Hasher};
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
    let mut s = Style::default();
    let default_fg = theme().settings.foreground;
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

#[derive(Clone)]
struct LineState {
    parse: ParseState,
    highlight: HighlightState,
}

/// Rows kept on each side of a requested window, so a one-row scroll back
/// up doesn't re-parse from a checkpoint every step.
const SPAN_SLACK: usize = CHECKPOINT_EVERY / 2;

/// Per-buffer syntax spans with syntect state carried across lines.
///
/// The parse is a *prefix* of the document: `hashes[i]` is the hash of
/// row `i`'s text as parsed, `frontier` the parser state at the start of
/// row `hashes.len()`, and `checkpoints[k]` the state at the start of row
/// `k * CHECKPOINT_EVERY`. Those are all the cache keeps per row — spans
/// are only *materialised* for the windows the last [`SyntaxCache::ensure`]
/// asked for (plus [`SPAN_SLACK`] rows each side). A window outside what
/// is materialised re-parses from the checkpoint at or before it, or from
/// `tail`, the state where the last materialised run stopped (so scrolling
/// down one row parses one row). An edit at row `r` rolls the prefix back
/// to the checkpoint at or before `r`.
pub struct SyntaxCache {
    syntax: Option<&'static SyntaxReference>,
    hashes: Vec<u64>,
    checkpoints: Vec<LineState>,
    frontier: Option<LineState>,
    spans: BTreeMap<usize, Vec<SynSpan>>,
    tail: Option<(usize, LineState)>,
    parses: usize,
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
            tail: None,
            parses: 0,
            #[cfg(test)]
            unbounded: false,
        }
    }

    /// The grammar in use; `None` is plain text.
    #[must_use]
    pub fn syntax(&self) -> Option<&'static SyntaxReference> {
        self.syntax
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
        self.tail = None;
    }

    /// Drop the materialised spans (a detached session sheds them). The
    /// checkpoints stay, so the next render re-parses at most one
    /// checkpoint interval before its window.
    pub fn shed(&mut self) {
        self.spans = BTreeMap::new();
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
        let k = row / CHECKPOINT_EVERY;
        if k >= self.checkpoints.len() {
            // No checkpoint that early can exist without the rows before
            // it; start over.
            self.clear();
            return;
        }
        let keep = k * CHECKPOINT_EVERY;
        self.checkpoints.truncate(k + 1);
        self.hashes.truncate(keep);
        self.frontier = Some(self.checkpoints[k].clone());
        self.spans.split_off(&keep);
        if self.tail.as_ref().is_some_and(|(t, _)| *t > keep) {
            self.tail = None;
        }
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
        let h = highlighter();
        let mut text = String::new();

        // 1. Extend the parsed prefix, materialising window rows on the way.
        if self.hashes.len() < hi {
            let mut st = self.frontier.take().unwrap_or_else(|| LineState {
                parse: ParseState::new(syntax),
                highlight: HighlightState::new(h, ScopeStack::new()),
            });
            while self.hashes.len() < hi {
                let row = self.hashes.len();
                if row.is_multiple_of(CHECKPOINT_EVERY)
                    && self.checkpoints.len() == row / CHECKPOINT_EVERY
                {
                    self.checkpoints.push(st.clone());
                }
                let chars = row_slice(lines, row);
                let spans = parse_chars(&mut st, chars, &mut text, ss, h);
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
        let h = highlighter();
        let k = (a / CHECKPOINT_EVERY).min(self.checkpoints.len().saturating_sub(1));
        let cp_row = k * CHECKPOINT_EVERY;
        let (mut row, mut st) = match self.tail.take() {
            Some((t, st)) if t <= a && t >= cp_row => (t, st),
            _ => match self.checkpoints.get(k) {
                Some(st) => (cp_row, st.clone()),
                None => return,
            },
        };
        while row < b {
            let chars = row_slice(lines, row);
            let spans = parse_chars(&mut st, chars, text, ss, h);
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
) -> Vec<SynSpan> {
    if chars.len() > MAX_PARSE_CHARS {
        return Vec::new();
    }
    text.clear();
    text.extend(chars.iter());
    text.push('\n');
    parse_row(st, text, ss, h)
}

fn parse_row(st: &mut LineState, text: &str, ss: &SyntaxSet, h: &Highlighter<'_>) -> Vec<SynSpan> {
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
        let style = to_ratatui_style(style);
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

fn hash_chars(chars: &[char]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    chars.hash(&mut h);
    h.finish()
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
