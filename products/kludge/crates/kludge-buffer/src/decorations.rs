//! Editor decorations — whitespace glyphs, indent guides, cursor line,
//! trailing whitespace, rainbow brackets, ruler columns.
//!
//! Two mechanisms, chosen by what the feature changes:
//!
//! * **Style-only** decorations (trailing whitespace, bracket colours) go
//!   in as `edtui::Highlight`s before the `EditorView` render. Document
//!   coordinates are wrap-aware for free and edtui already splits syntax
//!   spans around highlights.
//! * **Glyph** decorations (`·`, `→`, guide `│`, the cursor-line band and
//!   the ruler tint) are a post-pass over the ratatui cells *after*
//!   `EditorView` has drawn, because a `Highlight` cannot change a symbol.
//!   The post-pass needs a screen map: which source `(row, col)` each cell
//!   shows. [`ScreenMap::build`] re-implements edtui's layout, and
//!   `screen_map_matches_edtui_*` pins it to edtui's real output.
//!
//! Nothing here runs unless the Editor tab asks for it:
//! [`RenderOpts::default`] turns every decoration off, which is what
//! `Buffer::render` (git commit box, PR body, notes editor) uses.

use std::ops::Range;

use edtui::{EditorMode, EditorState, HiddenRows, Highlight, Index2, Lines, RowIndex};
use ratatui::{
    buffer::Buffer as CellBuffer,
    layout::{Position, Rect},
    style::{Color, Modifier, Style},
};
use unicode_width::UnicodeWidthChar;

/// Background tints. 256-colour indexes so nothing paints a full-pane
/// background; they assume a dark terminal (see `[editor]` in the config).
pub(crate) const CURSOR_LINE_BG: Color = Color::Indexed(236);
const TRAILING_BG: Color = Color::Indexed(52);
const RULER_BG: Color = Color::Indexed(235);
const GLYPH_FG: Color = Color::DarkGray;
const ACTIVE_GUIDE_FG: Color = Color::Gray;
/// An indent guide is a shaded column: the ruler's shade under the cell,
/// whatever glyph it holds (a dot, an arrow, or the bar where none).
const GUIDE_BG: Color = Color::Indexed(235);
/// The cursor's own block's guide, a step brighter.
const ACTIVE_GUIDE_BG: Color = Color::Indexed(237);
/// Bracket colours cycled by nesting depth.
const BRACKET_COLORS: [Color; 3] = [Color::Yellow, Color::Magenta, Color::Cyan];
const UNMATCHED_BRACKET: Color = Color::Red;

// ASCII on purpose. `·` (U+00B7) and `→` (U+2192) are East-Asian
// *ambiguous* width: a terminal may advance the cursor two cells for
// them while ratatui budgeted one, and these are painted on every
// indented row of every loaded file — so an open buffer pushed its
// pane's right border out while an empty one looked fine. `│` is
// box-drawing (U+2500 block), which every terminal draws narrow.
// `[editor] unicode_whitespace_glyphs = true` opts back in.
const SPACE_GLYPH: &str = ".";
const TAB_GLYPH: &str = ">";
const SPACE_GLYPH_UNICODE: &str = "·";
const TAB_GLYPH_UNICODE: &str = "→";
const GUIDE_GLYPH: &str = "│";

/// How far out of the visible window the blank-line guide rule and the
/// cursor's bracket-partner search are allowed to walk.
const BLANK_LOOKAROUND: usize = 500;
const PARTNER_LOOKAROUND: usize = 2_000;

/// Which whitespace runs get a glyph. Mirrors VS Code's
/// `editor.renderWhitespace`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum WhitespaceMode {
    /// No glyphs at all.
    None,
    /// Leading and trailing runs, plus any run of two or more spaces.
    /// Never a single space between words.
    #[default]
    Boundary,
    /// Only the trailing run.
    Trailing,
    /// Only whitespace inside the current selection.
    Selection,
    /// Every space and tab.
    All,
}

impl WhitespaceMode {
    /// Parse a config string; `None` when the value is not a known mode.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "none" | "off" => Some(Self::None),
            "boundary" => Some(Self::Boundary),
            "trailing" => Some(Self::Trailing),
            "selection" => Some(Self::Selection),
            "all" => Some(Self::All),
            _ => None,
        }
    }

    /// Parse a config string, falling back to `boundary` on anything
    /// unrecognised (the loader warns separately).
    #[must_use]
    pub fn parse_or_default(s: &str) -> Self {
        Self::parse(s).unwrap_or(Self::Boundary)
    }
}

/// Indent-guide spacing: detected from the buffer, or pinned.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum IndentWidth {
    /// First indented line decides.
    #[default]
    Auto,
    /// Explicit column count.
    Fixed(usize),
}

impl IndentWidth {
    /// Parse `"auto"` or an integer; `None` when neither.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        if s.eq_ignore_ascii_case("auto") {
            return Some(Self::Auto);
        }
        s.parse::<usize>().ok().filter(|n| *n > 0).map(Self::Fixed)
    }
}

/// Everything the Editor tab can turn on for one buffer render.
/// [`Default`] is the pre-decorations look — every feature off, edtui's
/// own `tab_width` of 2 and `wrap` of true.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderOpts {
    pub whitespace: WhitespaceMode,
    pub indent_guides: bool,
    pub indent_width: IndentWidth,
    pub cursor_line: bool,
    pub trailing_whitespace: bool,
    pub bracket_pairs: bool,
    pub rulers: Vec<u16>,
    pub tab_width: usize,
    pub wrap: bool,
    /// Draw whitespace with `·` / `→` instead of the ASCII `.` / `>`.
    /// Off by default: those two are ambiguous-width (see the glyph
    /// constants above).
    pub unicode_glyphs: bool,
    /// Wrapped continuation rows start at the line's indent (vim's
    /// `breakindent`; edtui's `break_indent`).
    pub break_indent: bool,
    /// Keep this many rows between the cursor and the top / bottom edge
    /// when the cursor moves (vim's `scrolloff`).
    pub scrolloff: usize,
    /// Band the cursor's column (`:set cuc`).
    pub cursor_column: bool,
    /// The line's first diagnostic as dim text after its end.
    pub diagnostic_eol: bool,
    /// Inlay hints (the buffer's, from the language server) as dim text
    /// after the line's end - never inside it, so columns never shift.
    pub inlay_hints: bool,
}

impl Default for RenderOpts {
    fn default() -> Self {
        Self {
            whitespace: WhitespaceMode::None,
            indent_guides: false,
            indent_width: IndentWidth::Auto,
            cursor_line: false,
            trailing_whitespace: false,
            bracket_pairs: false,
            rulers: Vec::new(),
            tab_width: 2,
            wrap: true,
            unicode_glyphs: false,
            break_indent: false,
            scrolloff: 0,
            cursor_column: false,
            diagnostic_eol: false,
            inlay_hints: false,
        }
    }
}

impl RenderOpts {
    /// True when nothing at all would be drawn by the post-pass, so the
    /// caller can skip building a [`ScreenMap`].
    #[must_use]
    pub fn glyph_pass_needed(&self) -> bool {
        self.whitespace != WhitespaceMode::None
            || self.indent_guides
            || self.cursor_line
            || !self.rulers.is_empty()
    }

    /// True when any document-coordinate highlight would be produced.
    #[must_use]
    pub fn highlight_pass_needed(&self) -> bool {
        self.trailing_whitespace || self.bracket_pairs
    }
}

/// edtui's `helper::char_width`, reproduced: a tab is `tab_width` cells,
/// anything else is its unicode width.
#[must_use]
pub fn char_width(ch: char, tab_width: usize) -> usize {
    if ch == '\t' {
        return tab_width;
    }
    ch.width().unwrap_or(0)
}

// ---------------------------------------------------------------------
// Screen map
// ---------------------------------------------------------------------

/// One rendered terminal row: which document row it came from, and which
/// source column each of its cells shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScreenRow {
    /// Document row this visual row belongs to.
    pub src_row: usize,
    /// `Some((src_col, first))` per cell; `first` marks the leading cell
    /// of a tab or a wide character. `None` is padding past end-of-line.
    pub cells: Vec<Option<(usize, bool)>>,
}

/// The cell-to-source map for one `EditorView` render.
///
/// Reproduces edtui's layout: `wrap_spans`' greedy break rule for
/// `wrap = true`, and the `col_skips` *char* skip for `wrap = false`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScreenMap {
    rows: Vec<ScreenRow>,
    width: usize,
}

impl ScreenMap {
    /// Build the map for `area`, given the viewport offset edtui settled
    /// on during the render that just happened.
    ///
    /// `area` must be the rect the `EditorView` itself was given, with no
    /// edtui block, status line or line-number gutter configured — kludge
    /// draws its own gutter, so `content_main == area` inside edtui.
    #[must_use]
    pub fn build(
        lines: &Lines,
        offset: (usize, usize),
        area: Rect,
        wrap: bool,
        tab_width: usize,
    ) -> Self {
        Self::build_with_hidden(lines, offset, area, wrap, tab_width, &HiddenRows::default())
    }

    /// [`ScreenMap::build`], skipping the rows a closed fold hides —
    /// exactly as the (patched) `EditorView` does.
    #[must_use]
    pub fn build_with_hidden(
        lines: &Lines,
        offset: (usize, usize),
        area: Rect,
        wrap: bool,
        tab_width: usize,
        hidden: &HiddenRows,
    ) -> Self {
        Self::build_full(lines, offset, area, wrap, tab_width, hidden, false)
    }

    /// [`ScreenMap::build_with_hidden`], with edtui's `break_indent`: the
    /// continuation rows of a wrapped line start at the line's indent
    /// (`edtui::break_indent_width`).
    #[must_use]
    pub fn build_full(
        lines: &Lines,
        offset: (usize, usize),
        area: Rect,
        wrap: bool,
        tab_width: usize,
        hidden: &HiddenRows,
        break_indent: bool,
    ) -> Self {
        let width = area.width as usize;
        let height = area.height as usize;
        let mut map = Self {
            rows: Vec::new(),
            width,
        };
        if width == 0 || height == 0 {
            return map;
        }

        let mut segment: Vec<(usize, char)> = Vec::new();
        for (src_row, line) in (offset.1..).zip(lines.iter_row().skip(offset.1)) {
            if map.rows.len() >= height {
                break;
            }
            if hidden.is_hidden(src_row) {
                continue;
            }
            if wrap {
                // The same rows the display-row motions step through
                // (`wrapmotion::display_segments`; an empty line takes
                // a row, as `RenderLine::num_lines` reserves one).
                let segs =
                    crate::wrapmotion::display_segments(line, width, tab_width, break_indent);
                for seg in segs {
                    if map.rows.len() >= height {
                        break;
                    }
                    segment.clear();
                    segment.extend((seg.start_col..seg.end_col).map(|col| (col, line[col])));
                    map.push_row(src_row, &segment, tab_width, seg.x0);
                }
            } else {
                segment.clear();
                segment.extend(
                    line.iter()
                        .enumerate()
                        .skip(offset.0)
                        .map(|(col, &ch)| (col, ch)),
                );
                map.push_row(src_row, &segment, tab_width, 0);
            }
        }
        map
    }

    fn push_row(&mut self, src_row: usize, segment: &[(usize, char)], tab_width: usize, x0: usize) {
        let mut cells: Vec<Option<(usize, bool)>> = vec![None; self.width];
        let mut x = x0;
        for &(col, ch) in segment {
            if x >= self.width {
                break;
            }
            let cw = char_width(ch, tab_width);
            for k in 0..cw {
                if x + k >= self.width {
                    break;
                }
                cells[x + k] = Some((col, k == 0));
            }
            x += cw;
        }
        self.rows.push(ScreenRow { src_row, cells });
    }

    /// Visual rows produced, capped at the area height.
    #[must_use]
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// True when nothing is visible.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// The map row for visual row `y`.
    #[must_use]
    pub fn row(&self, y: usize) -> Option<&ScreenRow> {
        self.rows.get(y)
    }

    /// The source position shown at `(x, y)`, if any.
    #[must_use]
    pub fn at(&self, x: usize, y: usize) -> Option<(usize, usize, bool)> {
        let row = self.rows.get(y)?;
        let (col, first) = (*row.cells.get(x)?)?;
        Some((row.src_row, col, first))
    }

    /// Document rows touched by this map, as a half-open range.
    #[must_use]
    pub fn visible_rows(&self) -> Range<usize> {
        match (self.rows.first(), self.rows.last()) {
            (Some(a), Some(b)) => a.src_row..b.src_row + 1,
            _ => 0..0,
        }
    }
}

// ---------------------------------------------------------------------
// Indent width
// ---------------------------------------------------------------------

/// Guess the indent width from the first indented line: a leading tab
/// means `tab_width`, otherwise the space count snapped to 2 / 4 / 8.
/// Falls back to 4 for a buffer with no indentation.
#[must_use]
pub fn detect_indent_width(lines: &Lines, tab_width: usize) -> usize {
    for line in lines.iter_row().take(200) {
        match line.first() {
            Some('\t') => return tab_width.max(1),
            Some(' ') => {
                if line.iter().all(|c| c.is_whitespace()) {
                    continue;
                }
                let n = line.iter().take_while(|c| **c == ' ').count();
                return if n <= 2 {
                    2
                } else if n <= 4 {
                    4
                } else {
                    8
                };
            }
            _ => {}
        }
    }
    4
}

// ---------------------------------------------------------------------
// Brackets
// ---------------------------------------------------------------------

/// The bracket characters the scanner tracks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BracketKind {
    Open(char),
    Close(char),
}

/// One bracket found on a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BracketHit {
    pub col: usize,
    pub kind: BracketKind,
    /// Nesting level, counted from zero at the outermost pair.
    pub depth: u32,
    /// False for a closer with nothing open — drawn red.
    pub matched: bool,
}

/// Which quote the scanner is inside.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quote {
    Double,
    Single,
    TripleDouble,
    TripleSingle,
}

impl Quote {
    /// The closing delimiter.
    fn closer(self) -> &'static str {
        match self {
            Quote::Double => "\"",
            Quote::Single => "'",
            Quote::TripleDouble => "\"\"\"",
            Quote::TripleSingle => "'''",
        }
    }
}

/// What the bracket scanner skips in a file, derived from its extension.
///
/// Unknown extensions skip nothing, which is the safe default: a missed
/// comment only mis-colours a bracket.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lang {
    pub line_comment: Option<&'static str>,
    pub block_comment: Option<(&'static str, &'static str)>,
    /// `'…'` is a string. False for Rust and the C family, where `'`
    /// opens a char literal (and, in Rust, a lifetime).
    pub single_quote_strings: bool,
    /// `"""…"""` / `'''…'''` docstrings.
    pub triple_quotes: bool,
    /// A plain `"…"` / `'…'` string may run past the end of a line.
    /// False for the languages where it can't, so an unterminated quote
    /// ends at EOL instead of de-colouring every bracket below it while
    /// the user is still typing the line.
    pub multiline_plain_strings: bool,
}

impl Lang {
    /// Skip nothing — the fallback for an extension we don't know.
    pub const NONE: Lang = Lang {
        line_comment: None,
        block_comment: None,
        single_quote_strings: false,
        triple_quotes: false,
        multiline_plain_strings: true,
    };
}

/// The comment / string rules for a file extension.
#[must_use]
pub fn lang_for(ext: Option<&str>) -> Lang {
    let Some(ext) = ext else { return Lang::NONE };
    match ext.to_ascii_lowercase().as_str() {
        "rs" => Lang {
            line_comment: Some("//"),
            block_comment: Some(("/*", "*/")),
            single_quote_strings: false,
            triple_quotes: false,
            multiline_plain_strings: true,
        },
        "c" | "cpp" | "h" | "js" | "ts" | "go" | "java" | "kt" | "swift" | "css" => Lang {
            line_comment: Some("//"),
            block_comment: Some(("/*", "*/")),
            single_quote_strings: false,
            triple_quotes: false,
            multiline_plain_strings: false,
        },
        "py" => Lang {
            line_comment: Some("#"),
            block_comment: None,
            single_quote_strings: true,
            triple_quotes: true,
            multiline_plain_strings: false,
        },
        "rb" | "sh" => Lang {
            line_comment: Some("#"),
            block_comment: None,
            single_quote_strings: true,
            triple_quotes: false,
            multiline_plain_strings: true,
        },
        "toml" | "yaml" => Lang {
            line_comment: Some("#"),
            block_comment: None,
            single_quote_strings: true,
            triple_quotes: false,
            multiline_plain_strings: false,
        },
        "lua" => Lang {
            line_comment: Some("--"),
            block_comment: Some(("--[[", "]]")),
            single_quote_strings: true,
            triple_quotes: false,
            multiline_plain_strings: false,
        },
        "sql" | "hs" => Lang {
            line_comment: Some("--"),
            block_comment: None,
            single_quote_strings: false,
            triple_quotes: false,
            multiline_plain_strings: true,
        },
        _ => Lang::NONE,
    }
}

/// The scanner's carried state: everything a line inherits from the one
/// above it.
///
/// Resetting this per line is what made a bracket inside a docstring or
/// a block comment count as code — and because the depth table is
/// cumulative, one such bracket shifted every colour for the rest of the
/// file and painted a spurious red closer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScanState {
    /// Nesting depth at this point.
    pub depth: u32,
    /// Inside a string literal, and which kind.
    pub in_string: Option<Quote>,
    /// Inside a `/* … */` (or lua `--[[ … ]]`) block comment.
    pub in_block_comment: bool,
}

impl ScanState {
    /// The state at the top of a file.
    #[must_use]
    pub fn start() -> Self {
        Self::default()
    }
}

/// `chars[i..]` starts with `pat`.
fn starts_with_str(chars: &[char], i: usize, pat: &str) -> bool {
    let mut k = i;
    for want in pat.chars() {
        match chars.get(k) {
            Some(c) if *c == want => k += 1,
            _ => return false,
        }
    }
    true
}

/// Scan one line for brackets, carrying [`ScanState`] in from the line
/// above and out to the line below.
///
/// Strings (double, and — per [`Lang`] — single and triple quoted, with
/// backslash escapes), line comments and block comments are skipped.
/// In a language without single-quoted strings a `'x'` / `'\x'` / `'\''`
/// char literal is stepped over, while a bare `'` (a Rust lifetime) is
/// left alone.
///
/// A plain quote still open at the end of the line only carries into the
/// next one where [`Lang::multiline_plain_strings`] says it can. The
/// depth is kept as scanned either way: brackets after the unterminated
/// quote on *that* line stay skipped, because that line is mid-edit.
#[must_use]
pub fn scan_line(chars: &[char], state: ScanState, lang: Lang) -> (Vec<BracketHit>, ScanState) {
    let mut hits = Vec::new();
    let mut st = state;

    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];

        if st.in_block_comment {
            if let Some((_, close)) = lang.block_comment
                && starts_with_str(chars, i, close)
            {
                st.in_block_comment = false;
                i += close.chars().count();
            } else {
                i += 1;
            }
            continue;
        }

        if let Some(q) = st.in_string {
            if ch == '\\' {
                // Escape: the next char is never a delimiter. A trailing
                // backslash escapes the newline, and `i + 2` just runs
                // off the end, which ends the line with the string open.
                i += 2;
                continue;
            }
            let closer = q.closer();
            if starts_with_str(chars, i, closer) {
                st.in_string = None;
                i += closer.chars().count();
            } else {
                i += 1;
            }
            continue;
        }

        // Block comment before line comment: lua's `--[[` starts with
        // its own line-comment leader.
        if let Some((open, _)) = lang.block_comment
            && starts_with_str(chars, i, open)
        {
            st.in_block_comment = true;
            i += open.chars().count();
            continue;
        }
        if let Some(leader) = lang.line_comment
            && starts_with_str(chars, i, leader)
        {
            break;
        }

        if lang.triple_quotes {
            if starts_with_str(chars, i, "\"\"\"") {
                st.in_string = Some(Quote::TripleDouble);
                i += 3;
                continue;
            }
            if starts_with_str(chars, i, "'''") {
                st.in_string = Some(Quote::TripleSingle);
                i += 3;
                continue;
            }
        }

        match ch {
            '"' => {
                st.in_string = Some(Quote::Double);
                i += 1;
                continue;
            }
            '\'' => {
                if lang.single_quote_strings {
                    st.in_string = Some(Quote::Single);
                    i += 1;
                } else if let Some(n) = char_literal_len(chars, i) {
                    // Not a string language: `'` is either a char
                    // literal or a Rust lifetime. Step over the literal
                    // shapes and leave anything else an ordinary char,
                    // so `fn f<'a>(x: &'a str)` still sees its brackets.
                    i += n;
                } else {
                    i += 1;
                }
                continue;
            }
            '(' | '[' | '{' => {
                hits.push(BracketHit {
                    col: i,
                    kind: BracketKind::Open(ch),
                    depth: st.depth,
                    matched: true,
                });
                st.depth += 1;
            }
            ')' | ']' | '}' => {
                let matched = st.depth > 0;
                st.depth = st.depth.saturating_sub(1);
                hits.push(BracketHit {
                    col: i,
                    kind: BracketKind::Close(ch),
                    depth: st.depth,
                    matched,
                });
            }
            _ => {}
        }
        i += 1;
    }
    if !lang.multiline_plain_strings && matches!(st.in_string, Some(Quote::Double | Quote::Single))
    {
        // Half-typed `x = '` shouldn't de-colour the rest of the file.
        // Triple quotes and block comments do carry.
        st.in_string = None;
    }
    (hits, st)
}

/// Length in chars of a char literal starting at `i` (`'x'`, `'\x'`,
/// `'\''`), or `None` when this `'` isn't one — a Rust lifetime, say.
fn char_literal_len(chars: &[char], i: usize) -> Option<usize> {
    match chars.get(i + 1)? {
        // `'\n'`, `'\''`, `'\\'` — four chars.
        '\\' => (chars.get(i + 3) == Some(&'\'')).then_some(4),
        // `''` is not a literal.
        '\'' => None,
        // `'x'` — three chars.
        _ => (chars.get(i + 2) == Some(&'\'')).then_some(3),
    }
}

/// Per-buffer prefix table of the scanner state *after* each line.
/// Rebuilt only when the buffer's text changed, because the scan is
/// `O(file)` and must not run per render. Each row is packed into one
/// `u32` ([`pack_state`]) — 4 bytes a line, not a hit list.
#[derive(Clone, Debug, Default)]
pub struct BracketCache {
    state_after: Vec<u32>,
    /// Rows from here on may be stale; `None` when the table is clean.
    dirty_from: Option<usize>,
    rebuilds: usize,
}

/// Depth bits left after the quote (3 bits) and comment (1 bit) flags.
const DEPTH_MAX: u32 = (1 << 28) - 1;

/// `depth << 4 | quote << 1 | in_block_comment`. Depth saturates at
/// [`DEPTH_MAX`], far beyond anything a real file nests.
fn pack_state(st: ScanState) -> u32 {
    let q = match st.in_string {
        None => 0,
        Some(Quote::Double) => 1,
        Some(Quote::Single) => 2,
        Some(Quote::TripleDouble) => 3,
        Some(Quote::TripleSingle) => 4,
    };
    (st.depth.min(DEPTH_MAX) << 4) | (q << 1) | u32::from(st.in_block_comment)
}

fn unpack_state(v: u32) -> ScanState {
    ScanState {
        depth: v >> 4,
        in_string: match (v >> 1) & 0b111 {
            1 => Some(Quote::Double),
            2 => Some(Quote::Single),
            3 => Some(Quote::TripleDouble),
            4 => Some(Quote::TripleSingle),
            _ => None,
        },
        in_block_comment: v & 1 == 1,
    }
}

impl BracketCache {
    /// A cache that will rebuild on its first use.
    #[must_use]
    pub fn new() -> Self {
        Self {
            state_after: Vec::new(),
            dirty_from: Some(0),
            rebuilds: 0,
        }
    }

    /// Mark the table stale — call wherever the buffer text changes.
    pub fn mark_dirty(&mut self) {
        self.dirty_from = Some(0);
    }

    /// Mark rows `row..` stale: rows before `row` are known unchanged, so
    /// their states stay and the next scan resumes there.
    pub fn mark_dirty_from(&mut self, row: usize) {
        self.dirty_from = Some(self.dirty_from.map_or(row, |r| r.min(row)));
    }

    /// Free the table; the next [`BracketCache::ensure`] rebuilds it.
    pub fn shed(&mut self) {
        self.state_after = Vec::new();
        self.dirty_from = Some(0);
    }

    /// Rows the table currently holds. Test hook.
    #[must_use]
    pub fn rows(&self) -> usize {
        self.state_after.len()
    }

    /// How many rescans from the top of the file have happened. Test hook.
    #[must_use]
    pub fn rebuilds(&self) -> usize {
        self.rebuilds
    }

    /// Bring the whole table up to date.
    pub fn ensure(&mut self, lines: &Lines, ext: Option<&str>) {
        self.ensure_upto(lines, ext, usize::MAX);
    }

    /// Bring rows `..upto` up to date (clamped to the document): drop
    /// what is stale, then scan forward from the last good row. Rows
    /// past `upto` are left for a later call, so an edit mid-file costs
    /// the rows up to the screen, not the rest of the file.
    pub fn ensure_upto(&mut self, lines: &Lines, ext: Option<&str>, upto: usize) {
        if let Some(from) = self.dirty_from.take() {
            self.state_after.truncate(from);
            if from == 0 {
                self.rebuilds += 1;
            }
        }
        let upto = upto.min(lines.len());
        if self.state_after.len() >= upto {
            return;
        }
        let lang = lang_for(ext);
        let mut st = self.state_before(self.state_after.len());
        self.state_after
            .reserve_exact(upto - self.state_after.len());
        for row in self.state_after.len()..upto {
            let chars = lines.get(RowIndex::new(row)).map_or(&[][..], Vec::as_slice);
            let (_, after) = scan_line(chars, st, lang);
            st = after;
            self.state_after.push(pack_state(st));
        }
    }

    /// Take a text change whose rows are known (rows `e.first..e.old_end`
    /// became `e.first..e.new_end`): rescan from the first changed row
    /// until the state after a row is the one the table held after the
    /// matching old row - from there the old states hold, moved by the
    /// change in row count. Typing inside a line rescans that line; the
    /// table is exactly what a rescan from `e.first` would give. An edit
    /// past the scanned rows, or a table already stale, falls back to
    /// [`BracketCache::mark_dirty_from`].
    pub fn edit_rows(&mut self, lines: &Lines, ext: Option<&str>, e: crate::rowedit::RowEdit) {
        let len = self.state_after.len();
        if self.dirty_from.is_some() || e.old_end > len {
            self.mark_dirty_from(e.first);
            return;
        }
        if e.first >= len {
            // Nothing scanned at or after the edit.
            return;
        }
        let lang = lang_for(ext);
        let delta = e.delta();
        let mut st = self.state_before(e.first);
        let mut fresh: Vec<u32> = Vec::new();
        let mut row = e.first;
        let met = loop {
            if row >= e.new_end {
                let old_row = (row as isize - delta) as usize;
                if old_row >= len || row >= e.new_end + 64 {
                    break false;
                }
                let old = if old_row == 0 {
                    pack_state(ScanState::start())
                } else {
                    self.state_after[old_row - 1]
                };
                if old == pack_state(st) {
                    break true;
                }
            }
            if row >= lines.len() {
                break false;
            }
            let chars = lines.get(RowIndex::new(row)).map_or(&[][..], Vec::as_slice);
            let (_, after) = scan_line(chars, st, lang);
            st = after;
            fresh.push(pack_state(st));
            row += 1;
        };
        if met {
            let old_end = (row as isize - delta) as usize;
            self.state_after.splice(e.first..old_end, fresh);
        } else {
            self.state_after.truncate(e.first);
            self.state_after.extend(fresh);
        }
    }

    /// Scanner state at the *start* of `row`.
    #[must_use]
    pub fn state_before(&self, row: usize) -> ScanState {
        if row == 0 {
            return ScanState::start();
        }
        self.state_after
            .get(row - 1)
            .copied()
            .map_or_else(ScanState::start, unpack_state)
    }
}

// ---------------------------------------------------------------------
// Highlights
// ---------------------------------------------------------------------

fn row_chars(lines: &Lines, row: usize) -> Option<&Vec<char>> {
    lines.get(RowIndex::new(row))
}

/// First column of the line's trailing whitespace run, or `None` when the
/// line has no trailing whitespace.
fn trailing_start(chars: &[char]) -> Option<usize> {
    let end = chars.len();
    let start = chars
        .iter()
        .rposition(|c| !c.is_whitespace())
        .map_or(0, |i| i + 1);
    if start < end { Some(start) } else { None }
}

fn covered(existing: &[&Highlight], row: usize, col: usize) -> bool {
    let pos = Index2::new(row, col);
    existing.iter().any(|h| h.contains(&pos))
}

/// The highlights that could possibly cover a row in `rows`.
///
/// [`covered`] runs once per candidate decoration, and `existing` is the
/// buffer's LSP diagnostic list — which can be hundreds of entries for a
/// file with errors, none of them near the visible window. Filtering
/// once up front turns `O(rows × existing)` into `O(existing + rows ×
/// nearby)`.
#[must_use]
pub fn overlapping<'a>(existing: &'a [Highlight], rows: &Range<usize>) -> Vec<&'a Highlight> {
    existing
        .iter()
        .filter(|h| h.start().row <= rows.end && h.end().row >= rows.start)
        .collect()
}

/// Build the document-coordinate decorations for one render: the
/// trailing-whitespace tint and the depth-coloured brackets.
///
/// `existing` is the buffer's own highlight list (LSP diagnostics, DAP
/// markers); a position it already covers is left alone so diagnostics
/// keep priority whichever span-merge path edtui takes.
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn decoration_highlights(
    state: &EditorState,
    opts: &RenderOpts,
    focused: bool,
    visible_rows: Range<usize>,
    ext: Option<&str>,
    cache: &mut BracketCache,
    existing: &[Highlight],
) -> Vec<Highlight> {
    let mut out = Vec::new();
    let lines = &state.lines;
    let last_row = lines.len();
    let rows = visible_rows.start..visible_rows.end.min(last_row);
    // Narrow the buffer's own highlights to the window once, rather
    // than walking all of them per candidate decoration.
    let existing = overlapping(existing, &rows);
    let existing = existing.as_slice();

    if opts.trailing_whitespace {
        for row in rows.clone() {
            // While typing on the cursor's own line you are usually
            // about to fill that space in — VS Code's
            // `trimTrailingWhitespace` leaves it alone too.
            if state.mode == EditorMode::Insert && row == state.cursor.row {
                continue;
            }
            let Some(chars) = row_chars(lines, row) else {
                continue;
            };
            let Some(start) = trailing_start(chars) else {
                continue;
            };
            if covered(existing, row, start) {
                continue;
            }
            out.push(Highlight::new(
                Index2::new(row, start),
                Index2::new(row, chars.len().saturating_sub(1)),
                Style::default().bg(TRAILING_BG),
            ));
        }
    }

    if opts.bracket_pairs {
        // The window's first row seeds the scan; the cursor pair looks up
        // to `PARTNER_LOOKAROUND` rows below the cursor.
        let upto = rows.start.max(state.cursor.row + PARTNER_LOOKAROUND + 1);
        cache.ensure_upto(lines, ext, upto);
        let lang = lang_for(ext);
        // Seed from the prefix table so a string / comment still open at
        // the top of the window is carried in, not reset.
        let mut st = cache.state_before(rows.start);
        let cursor_pair = if focused {
            cursor_bracket_pair(lines, state.cursor, lang, cache)
        } else {
            None
        };
        for row in rows {
            let Some(chars) = row_chars(lines, row) else {
                continue;
            };
            let (hits, after) = scan_line(chars, st, lang);
            st = after;
            for hit in hits {
                if covered(existing, row, hit.col) {
                    continue;
                }
                let fg = if hit.matched {
                    BRACKET_COLORS[(hit.depth as usize) % BRACKET_COLORS.len()]
                } else {
                    UNMATCHED_BRACKET
                };
                let mut style = Style::default().fg(fg);
                if cursor_pair.is_some_and(|(a, b)| {
                    let here = Index2::new(row, hit.col);
                    a == here || b == here
                }) {
                    style = style.add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
                }
                let at = Index2::new(row, hit.col);
                out.push(Highlight::new(at, at, style));
            }
        }
    }

    out
}

fn bracket_partner(ch: char) -> Option<(char, bool)> {
    match ch {
        '(' => Some((')', false)),
        '[' => Some((']', false)),
        '{' => Some(('}', false)),
        ')' => Some(('(', true)),
        ']' => Some(('[', true)),
        '}' => Some(('{', true)),
        _ => None,
    }
}

fn hit_char(hit: &BracketHit) -> char {
    match hit.kind {
        BracketKind::Open(c) | BracketKind::Close(c) => c,
    }
}

/// If the cursor sits on a bracket, return both ends of the pair.
/// The search walks at most [`PARTNER_LOOKAROUND`] lines each way and
/// scans each line once, ignoring brackets in strings and comments.
#[must_use]
pub fn cursor_bracket_pair(
    lines: &Lines,
    cursor: Index2,
    lang: Lang,
    cache: &BracketCache,
) -> Option<(Index2, Index2)> {
    let chars = row_chars(lines, cursor.row)?;
    let here = *chars.get(cursor.col)?;
    let (want, reverse) = bracket_partner(here)?;
    // A bracket inside a string or a comment isn't code — don't pair it.
    // Every row is seeded from the prefix table, so a `}` sitting below
    // a `// }` comment line is still found, and one inside a docstring
    // still isn't.
    let (hits, _) = scan_line(chars, cache.state_before(cursor.row), lang);
    if !hits.iter().any(|h| h.col == cursor.col) {
        return None;
    }

    let from = Index2::new(cursor.row, cursor.col);
    let mut nesting = 0i32;
    let rows: Box<dyn Iterator<Item = usize>> = if reverse {
        Box::new((cursor.row.saturating_sub(PARTNER_LOOKAROUND)..=cursor.row).rev())
    } else {
        Box::new(cursor.row..lines.len().min(cursor.row + PARTNER_LOOKAROUND + 1))
    };

    for row in rows {
        let Some(chars) = row_chars(lines, row) else {
            continue;
        };
        let (hits, _) = scan_line(chars, cache.state_before(row), lang);
        let ordered: Box<dyn Iterator<Item = &BracketHit>> = if reverse {
            Box::new(hits.iter().rev())
        } else {
            Box::new(hits.iter())
        };
        for hit in ordered {
            if row == cursor.row {
                let skip = if reverse {
                    hit.col >= cursor.col
                } else {
                    hit.col <= cursor.col
                };
                if skip {
                    continue;
                }
            }
            let ch = hit_char(hit);
            if ch == here {
                nesting += 1;
            } else if ch == want {
                if nesting == 0 {
                    return Some((from, Index2::new(row, hit.col)));
                }
                nesting -= 1;
            }
        }
    }
    None
}

// ---------------------------------------------------------------------
// Glyph post-pass
// ---------------------------------------------------------------------

/// Reusable per-source-row scratch so the post-pass allocates once per
/// render rather than per row (and never per cell).
#[derive(Default)]
struct RowScratch {
    /// True when the source row holds nothing but whitespace.
    blank: bool,
    /// Visual column of each char, plus the line's total width.
    prefix: Vec<usize>,
    /// Per char: should a whitespace glyph be drawn here.
    marks: Vec<bool>,
    /// Visual columns carrying an indent guide.
    guides: Vec<usize>,
}

/// Visual width of the leading whitespace run.
fn leading_visual(chars: &[char], tab_width: usize) -> usize {
    chars
        .iter()
        .take_while(|c| **c == ' ' || **c == '\t')
        .map(|c| char_width(*c, tab_width))
        .sum()
}

fn is_blank(chars: &[char]) -> bool {
    chars.iter().all(|c| c.is_whitespace())
}

/// Indent a blank line inherits: the deeper of its nearest non-blank
/// neighbours, so a guide runs through the gaps inside a block.
fn effective_indent(lines: &Lines, row: usize, tab_width: usize) -> usize {
    let Some(chars) = row_chars(lines, row) else {
        return 0;
    };
    if !is_blank(chars) {
        return leading_visual(chars, tab_width);
    }
    let mut up = 0;
    for r in (0..row).rev().take(BLANK_LOOKAROUND) {
        if let Some(c) = row_chars(lines, r)
            && !is_blank(c)
        {
            up = leading_visual(c, tab_width);
            break;
        }
    }
    let mut down = 0;
    for r in (row + 1..lines.len()).take(BLANK_LOOKAROUND) {
        if let Some(c) = row_chars(lines, r)
            && !is_blank(c)
        {
            down = leading_visual(c, tab_width);
            break;
        }
    }
    up.max(down)
}

/// Columns (char indexes) that should carry a whitespace glyph.
fn mark_whitespace(
    chars: &[char],
    mode: WhitespaceMode,
    selection: Option<(usize, usize)>,
    out: &mut Vec<bool>,
) {
    out.clear();
    out.resize(chars.len(), false);
    if mode == WhitespaceMode::None || chars.is_empty() {
        return;
    }
    let is_ws = |c: char| c == ' ' || c == '\t';
    let lead = chars.iter().take_while(|c| is_ws(**c)).count();
    let trail = trailing_start(chars).unwrap_or(chars.len());
    for (i, &ch) in chars.iter().enumerate() {
        if !is_ws(ch) {
            continue;
        }
        let on = match mode {
            WhitespaceMode::None => false,
            WhitespaceMode::All => true,
            WhitespaceMode::Trailing => i >= trail,
            WhitespaceMode::Selection => selection.is_some_and(|(a, b)| i >= a && i <= b),
            WhitespaceMode::Boundary => {
                // Tabs always show; a single space between words never does.
                ch == '\t' || i < lead || i >= trail || run_len(chars, i) >= 2
            }
        };
        out[i] = on;
    }
}

/// Length of the space run `i` belongs to.
fn run_len(chars: &[char], i: usize) -> usize {
    if chars[i] != ' ' {
        return 1;
    }
    let mut a = i;
    while a > 0 && chars[a - 1] == ' ' {
        a -= 1;
    }
    let mut b = i;
    while b + 1 < chars.len() && chars[b + 1] == ' ' {
        b += 1;
    }
    b - a + 1
}

/// Selection columns on `row`, as an inclusive char range. edtui's
/// `Selection` type isn't re-exported, so this goes through its public
/// `contains` rather than naming it.
fn selection_cols(state: &EditorState, row: usize, len: usize) -> Option<(usize, usize)> {
    let sel = state.selection.as_ref()?;
    let mut first = None;
    let mut last = 0;
    for col in 0..len {
        if sel.contains(&Index2::new(row, col)) {
            first.get_or_insert(col);
            last = col;
        }
    }
    Some((first?, last))
}

/// Paint the glyph decorations over the cells `EditorView` just drew.
///
/// Only touches cells the map resolves, and only when the cell still
/// holds the symbol the map predicts — if the map and edtui ever
/// disagree, the pass skips rather than corrupting the pane.
///
/// An indent guide is a shaded column under the dots: a guide cell gets
/// `GUIDE_BG` (`ACTIVE_GUIDE_BG` on the cursor's block) when nothing else
/// painted its background. Its glyph is the whitespace glyph when one
/// applies (a dot, a tab's arrow, in `GLYPH_FG` like every glyph), else
/// the guide `│`. The cursor band, painted after, wins on its row.
pub fn paint_glyphs(
    buf: &mut CellBuffer,
    area: Rect,
    map: &ScreenMap,
    state: &EditorState,
    opts: &RenderOpts,
    focused: bool,
    indent_width: usize,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let lines = &state.lines;
    let iw = indent_width.max(1);
    let tab_width = opts.tab_width.max(1);
    let mut scratch = RowScratch::default();
    let mut current_row: Option<usize> = None;
    let mut row_is_first_segment;

    // The indent level the cursor's own block sits at — its guide is
    // drawn brighter.
    let active_guide = if opts.indent_guides {
        let indent = effective_indent(lines, state.cursor.row, tab_width);
        if indent == 0 {
            None
        } else {
            Some(((indent - 1) / iw) * iw)
        }
    } else {
        None
    };

    for y in 0..map.len().min(area.height as usize) {
        let Some(srow) = map.row(y) else { break };
        row_is_first_segment = current_row != Some(srow.src_row);
        if row_is_first_segment {
            current_row = Some(srow.src_row);
            rebuild_scratch(&mut scratch, state, srow.src_row, opts, iw, tab_width);
        }

        let sy = area.y + y as u16;

        // Whitespace glyphs and indent guides.
        if opts.whitespace != WhitespaceMode::None || opts.indent_guides {
            let chars = row_chars(lines, srow.src_row);
            for x in 0..area.width as usize {
                let Some(Some((col, first))) = srow.cells.get(x).copied() else {
                    continue;
                };
                if !first {
                    continue;
                }
                let Some(chars) = chars else { continue };
                let Some(&ch) = chars.get(col) else { continue };
                if ch != ' ' && ch != '\t' {
                    continue;
                }
                let visual = scratch.prefix.get(col).copied().unwrap_or(0);
                let marked = scratch.marks.get(col).copied().unwrap_or(false);
                // The guide is a background shade, so a whitespace glyph
                // keeps its cell: a space keeps its dot (so every space is
                // a dot, as VS Code draws them), a tab its arrow, both in
                // the glyph colour. The guide's bar is drawn only where no
                // glyph applies - whitespace `none`, a `trailing` /
                // `selection` run elsewhere - so tab-indented files with
                // glyphs off still get guides.
                let guide = opts.indent_guides && scratch.guides.contains(&visual);
                if !guide && !marked {
                    continue;
                }
                let active = active_guide == Some(visual);
                let (glyph, fg) = if !marked {
                    (GUIDE_GLYPH, if active { ACTIVE_GUIDE_FG } else { GLYPH_FG })
                } else if ch == '\t' {
                    (
                        if opts.unicode_glyphs {
                            TAB_GLYPH_UNICODE
                        } else {
                            TAB_GLYPH
                        },
                        GLYPH_FG,
                    )
                } else {
                    (
                        if opts.unicode_glyphs {
                            SPACE_GLYPH_UNICODE
                        } else {
                            SPACE_GLYPH
                        },
                        GLYPH_FG,
                    )
                };
                let pos = Position::new(area.x + x as u16, sy);
                let Some(cell) = buf.cell_mut(pos) else {
                    continue;
                };
                // edtui renders a space for both ' ' and each cell of a
                // tab, so that is what must be there for the map to be
                // trustworthy.
                if cell.symbol() != " " {
                    continue;
                }
                cell.set_symbol(glyph);
                cell.fg = fg;
                if guide && cell.bg == Color::Reset {
                    cell.bg = guide_bg(active);
                }
            }
        }

        // Indent guides on a blank line land past end-of-line, where the
        // map has nothing — paint them by visual column instead. Only
        // blank lines need this; on a real line every guide column is a
        // leading-whitespace char the loop above already saw.
        if opts.indent_guides && row_is_first_segment && scratch.blank {
            let offset_visual = first_visual_offset(&scratch, srow);
            for &g in &scratch.guides {
                if g < offset_visual {
                    continue;
                }
                let x = g - offset_visual;
                if x >= area.width as usize {
                    continue;
                }
                let pos = Position::new(area.x + x as u16, sy);
                let Some(cell) = buf.cell_mut(pos) else {
                    continue;
                };
                if cell.symbol() != " " {
                    continue;
                }
                let active = active_guide == Some(g);
                cell.set_symbol(GUIDE_GLYPH);
                cell.fg = if active { ACTIVE_GUIDE_FG } else { GLYPH_FG };
                if cell.bg == Color::Reset {
                    cell.bg = guide_bg(active);
                }
            }
        }

        // Cursor line: a band across the whole pane, like VS Code. It
        // wins over the guide shade on its row.
        if opts.cursor_line && focused && srow.src_row == state.cursor.row {
            for x in 0..area.width {
                let Some(cell) = buf.cell_mut(Position::new(area.x + x, sy)) else {
                    continue;
                };
                if matches!(cell.bg, Color::Reset | GUIDE_BG | ACTIVE_GUIDE_BG) {
                    cell.bg = CURSOR_LINE_BG;
                }
            }
        }
    }

    // Rulers, last: a column tint that yields to anything already
    // painted (trailing run, DAP line, the cursor band).
    if !opts.rulers.is_empty() {
        let h_offset = horizontal_visual_offset(state, opts, map);
        for &col in &opts.rulers {
            let col = col as usize;
            if col < h_offset {
                continue;
            }
            let x = col - h_offset;
            if x >= area.width as usize {
                continue;
            }
            for y in 0..area.height {
                let Some(cell) = buf.cell_mut(Position::new(area.x + x as u16, area.y + y)) else {
                    continue;
                };
                if cell.bg == Color::Reset {
                    cell.bg = RULER_BG;
                }
            }
        }
    }
}

fn guide_bg(active: bool) -> Color {
    if active { ACTIVE_GUIDE_BG } else { GUIDE_BG }
}

/// Dim text drawn after a closed fold's header.
pub const FOLD_TAIL_FG: Color = Color::DarkGray;

/// The `  ... N lines` tail after a closed fold's header.
#[must_use]
pub fn fold_tail(hidden: usize) -> String {
    let unit = if hidden == 1 { "line" } else { "lines" };
    format!("  ... {hidden} {unit}")
}

/// Paint the fold tail after each closed header on screen. `tails` is
/// `(header row, rows hidden)`. Writes only past the header's last
/// drawn cell, and only over blank cells.
pub fn paint_fold_tails(
    buf: &mut CellBuffer,
    area: Rect,
    map: &ScreenMap,
    tails: &[(usize, usize)],
) {
    for &(header, hidden) in tails {
        // The header's last wrapped segment.
        let Some(y) = (0..map.len())
            .rev()
            .find(|&y| map.row(y).is_some_and(|r| r.src_row == header))
        else {
            continue;
        };
        let Some(row) = map.row(y) else { continue };
        let x0 = row
            .cells
            .iter()
            .rposition(Option::is_some)
            .map_or(0, |i| i + 1);
        let sy = area.y + y as u16;
        for (i, ch) in fold_tail(hidden).chars().enumerate() {
            let x = x0 + i;
            if x >= area.width as usize {
                break;
            }
            let Some(cell) = buf.cell_mut(Position::new(area.x + x as u16, sy)) else {
                break;
            };
            if cell.symbol() != " " {
                continue;
            }
            let mut tmp = [0u8; 4];
            cell.set_symbol(ch.encode_utf8(&mut tmp));
            cell.fg = FOLD_TAIL_FG;
        }
    }
}

/// Visual column the first visible cell of `srow` starts at — non-zero
/// only when `wrap = false` and the pane is scrolled right.
fn first_visual_offset(scratch: &RowScratch, srow: &ScreenRow) -> usize {
    srow.cells
        .iter()
        .flatten()
        .next()
        .and_then(|(col, _)| scratch.prefix.get(*col).copied())
        .unwrap_or(0)
}

fn horizontal_visual_offset(state: &EditorState, opts: &RenderOpts, map: &ScreenMap) -> usize {
    if opts.wrap {
        return 0;
    }
    let skip = state.viewport_offset().0;
    if skip == 0 {
        return 0;
    }
    let Some(row) = map.row(0) else { return 0 };
    let Some(chars) = row_chars(&state.lines, row.src_row) else {
        return 0;
    };
    chars
        .iter()
        .take(skip)
        .map(|c| char_width(*c, opts.tab_width.max(1)))
        .sum()
}

fn rebuild_scratch(
    scratch: &mut RowScratch,
    state: &EditorState,
    row: usize,
    opts: &RenderOpts,
    iw: usize,
    tab_width: usize,
) {
    let lines = &state.lines;
    let empty: Vec<char> = Vec::new();
    let chars = row_chars(lines, row).unwrap_or(&empty);
    scratch.blank = is_blank(chars);

    scratch.prefix.clear();
    let mut w = 0;
    for &ch in chars {
        scratch.prefix.push(w);
        w += char_width(ch, tab_width);
    }
    scratch.prefix.push(w);

    let selection = if opts.whitespace == WhitespaceMode::Selection {
        selection_cols(state, row, chars.len())
    } else {
        None
    };
    mark_whitespace(chars, opts.whitespace, selection, &mut scratch.marks);

    scratch.guides.clear();
    if opts.indent_guides {
        let indent = effective_indent(lines, row, tab_width);
        let mut g = 0;
        while g < indent {
            scratch.guides.push(g);
            g += iw;
        }
    }
}

#[cfg(test)]
mod tests;
