//! Editor pass 2's half of `Buffer` (a child module of `buffer.rs`, like
//! `daily.rs`): the changelist (`g;` / `g,`), `gv`, `gi`, `%` on quotes,
//! git hunk jumps (`]c` / `[c`, the rows the host computes), the `gl`
//! float request, increment / decrement, `:g` / `:v` / `:norm` / `:sort`,
//! snippet sessions, inlay hints, end-of-line virtual text, `scrolloff`,
//! `:set cuc`, trim on save, `.editorconfig` and the large-file plain
//! mode.
//!
//! The logic lives in the pure modules (`changelist`, `exg`, `number`,
//! `snippet`, `editorconfig`); this file wires them to keys and render.
//! Nothing here runs per render except the virtual-text and cursor-column
//! post-passes, which only touch the visible rows.

use super::*;
use crate::changelist::ChangeList;
use crate::editorconfig::{self, Props};
use crate::exg::{self, GCmd, LineEx};
use crate::snippet;
use std::time::{Duration, Instant};

/// How long after the last edit inlay hints are asked for again.
const INLAY_SETTLE: Duration = Duration::from_millis(500);

/// One tab stop of a live snippet: every place it appears, as
/// `(row, start_col, end_col)` (chars, end exclusive). The first range is
/// where typing goes; the others mirror it.
type StopRanges = Vec<(usize, usize, usize)>;

/// A snippet being filled in (insert mode, after accepting a completion
/// with `insertTextFormat = 2`).
#[derive(Clone, Debug)]
pub(super) struct SnippetSession {
    /// Visiting order; the last one is `$0`.
    stops: Vec<StopRanges>,
    idx: usize,
    /// The current placeholder still holds its default text: the next
    /// typed character replaces it.
    fresh: bool,
}

/// How a buffer is opened by the Editor.
#[derive(Clone, Copy, Debug)]
pub struct OpenOpts {
    /// Files bigger than this (KiB) open in plain mode; `0` never.
    pub large_file_kb: u64,
    /// Read `.editorconfig` files from the file's directory up.
    pub editorconfig: bool,
}

impl Default for OpenOpts {
    fn default() -> Self {
        Self {
            large_file_kb: 2048,
            editorconfig: false,
        }
    }
}

/// One inlay hint: row, UTF-16 column, label.
pub type InlayRow = (usize, u32, String);

/// The editing aids a buffer runs. [`BufferOpts::vim_full`] is what every
/// constructor gives a buffer - whichever host built it - so a host can't
/// forget it; a host opts out only where it genuinely must.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BufferOpts {
    /// Enter / `o` / `O` indent by the buffer's rules.
    pub auto_indent: bool,
    /// `( [ { " ' \`` insert their closer (by the buffer's syntax).
    pub auto_pairs: bool,
    /// `gq` wraps at this many columns.
    pub textwidth: usize,
}

impl BufferOpts {
    /// The full vim set: auto-indent, auto-pairs, `gq` at 80.
    #[must_use]
    pub fn vim_full() -> Self {
        Self {
            auto_indent: true,
            auto_pairs: true,
            textwidth: 80,
        }
    }
}

impl Default for BufferOpts {
    fn default() -> Self {
        Self::vim_full()
    }
}

/// The pass-2 fields of a `Buffer`.
#[derive(Default)]
pub(super) struct State {
    pub(super) changes: ChangeList,
    /// Where insert mode was last left (`gi`).
    pub(super) last_insert: Option<Index2>,
    /// The last visual selection: start, end, linewise (`gv`).
    pub(super) last_sel: Option<(Index2, Index2, bool)>,
    /// `gl` asked for the diagnostics float (the host draws it).
    pub(super) diag_float: bool,
    /// Rows git hunks start on, from the host (`]c` / `[c`).
    pub(super) hunk_rows: Vec<usize>,
    pub(super) snippet: Option<SnippetSession>,
    /// The host wants inlay hints for this buffer.
    pub(super) inlay_on: bool,
    pub(super) inlay: Vec<InlayRow>,
    /// When to ask again (an edit settling, a scroll).
    pub(super) inlay_due: Option<Instant>,
    /// The `(top, height)` the hints were last asked for.
    pub(super) inlay_asked: Option<(usize, usize)>,
    /// The `(top, height)` the last render showed.
    pub(super) view: (usize, usize),
    /// A host's end-of-line notes, `(row, text)` (the blame of the
    /// cursor line, the Editor's `N notes`), by row.
    pub(super) eol_notes: Vec<(usize, String)>,
    /// Plain mode: the file's size in bytes when it was over the
    /// large-file limit (no syntax, LSP, hints, git, brackets).
    pub(super) plain: Option<u64>,
    pub(super) ec: Props,
    /// `[editor] trim_trailing` / `:set tt` (an `.editorconfig`
    /// `trim_trailing_whitespace` wins).
    pub(super) trim_on_save: bool,
    /// The cursor `scrolloff` last adjusted for.
    pub(super) so_cursor: Option<Index2>,
    /// `gq`'s width (`BufferOpts::textwidth`).
    pub(super) textwidth: usize,
}

fn is_quote(c: char) -> bool {
    matches!(c, '"' | '\'' | '`')
}

/// The partner of the quote at `col` on `row` (same char, unescaped):
/// the next one when this one opens (an even count before it), the
/// previous one otherwise.
pub(crate) fn matching_quote(row: &[char], col: usize) -> Option<usize> {
    let q = *row.get(col)?;
    if !is_quote(q) {
        return None;
    }
    let escaped = |i: usize| {
        let mut n = 0;
        let mut j = i;
        while j > 0 && row[j - 1] == '\\' {
            n += 1;
            j -= 1;
        }
        n % 2 == 1
    };
    let quotes: Vec<usize> = (0..row.len())
        .filter(|&i| row[i] == q && !escaped(i))
        .collect();
    let k = quotes.iter().position(|&i| i == col)?;
    if k % 2 == 0 {
        quotes.get(k + 1).copied()
    } else {
        quotes.get(k - 1).copied()
    }
}

impl Buffer {
    // -----------------------------------------------------------------
    // Opening: the large-file guard and `.editorconfig`
    // -----------------------------------------------------------------

    /// Open `path` as the Editor does: [`Buffer::open`], except that a file
    /// over `opts.large_file_kb` opens in plain mode (no syntax, no LSP)
    /// and `.editorconfig` is read when asked.
    pub fn open_with(
        lsp: &kludge_lsp::LspManager,
        path: PathBuf,
        docs: Option<SharedDocs>,
        opts: &OpenOpts,
    ) -> std::io::Result<Self> {
        let size = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let plain = opts.large_file_kb > 0 && size > opts.large_file_kb * 1024;
        let mut b = Self::open_inner(if plain { None } else { Some(lsp) }, path, docs)?;
        if plain {
            b.p2.plain = Some(size);
            b.syntax_cache.set_syntax(None);
        }
        if opts.editorconfig {
            b.p2.ec = editorconfig::resolve(&b.path);
        }
        Ok(b)
    }

    /// Plain mode: the file's size when it opened over the large-file
    /// limit.
    #[must_use]
    pub fn plain_mode(&self) -> Option<u64> {
        self.p2.plain
    }

    /// Leave plain mode (`:set lsp`): attach the language server, turn
    /// syntax back on. The host re-enables its own per-buffer features
    /// (git signs, folding, brackets).
    pub fn leave_plain(&mut self, lsp: &kludge_lsp::LspManager) {
        if self.p2.plain.take().is_none() && self.lsp.is_some() {
            return;
        }
        if self.lsp.is_none() {
            let text = self.text();
            self.lsp = lsp.open_doc(&self.path, &text);
        }
        self.syntax_resolved_for = None;
        self.decor_dirty.unknown();
        self.text_rev += 1;
    }

    /// The `.editorconfig` properties in force.
    #[must_use]
    pub fn editorconfig(&self) -> &Props {
        &self.p2.ec
    }

    /// Replace the `.editorconfig` properties (tests, a re-read).
    pub fn set_editorconfig(&mut self, props: Props) {
        self.p2.ec = props;
    }

    /// Trim trailing whitespace on `:w` (an `.editorconfig` setting wins).
    pub fn set_trim_on_save(&mut self, on: bool) {
        self.p2.trim_on_save = on;
    }

    /// Whether `:w` trims trailing whitespace.
    #[must_use]
    pub fn trims_on_save(&self) -> bool {
        self.p2
            .ec
            .trim_trailing_whitespace
            .unwrap_or(self.p2.trim_on_save)
    }

    /// The colour scheme for this buffer's syntax spans.
    pub fn set_theme(&mut self, theme: crate::syntax::ThemeRef) {
        self.syntax_cache.set_theme(theme);
    }

    /// The text `:w` writes for `text`: trailing whitespace already
    /// trimmed in the buffer, here the final newline and line endings an
    /// `.editorconfig` asks for.
    pub(super) fn disk_text(&self, text: &str) -> String {
        let p = Props {
            trim_trailing_whitespace: None,
            ..self.p2.ec.clone()
        };
        p.apply_save_rules(text)
    }

    /// Before `:w`: trim trailing whitespace in the buffer (one undo
    /// step) when asked to.
    pub(super) fn trim_before_save(&mut self) {
        if !self.trims_on_save() || self.readonly {
            return;
        }
        let text = self.text();
        let trimmed = editorconfig::trim_trailing(&text);
        if trimmed != text {
            let cur = self.editor.cursor;
            self.set_text_undoable(&trimmed);
            let len = self.line_len(cur.row);
            self.editor.cursor = Index2::new(cur.row, cur.col.min(len.saturating_sub(1)));
        }
    }

    // -----------------------------------------------------------------
    // Keys: gv gi g; g, gl ]c [c %
    // -----------------------------------------------------------------

    pub(super) fn run_pass2(&mut self, cmd: Command, key: &KeyEvent) {
        match cmd {
            Command::Reselect => {
                let Some((a, b, line)) = self.p2.last_sel else {
                    self.set_status_info("no previous visual selection");
                    return;
                };
                let last = self.editor.lines.len().saturating_sub(1);
                let clamp = |p: Index2, lines: &Lines| {
                    let r = p.row.min(last);
                    let len = lines.len_col(r).unwrap_or(0);
                    Index2::new(r, p.col.min(len.saturating_sub(1)))
                };
                let (a, b) = (clamp(a, &self.editor.lines), clamp(b, &self.editor.lines));
                let mut sel = edtui::Selection::new(a, b);
                if line {
                    sel = sel.line_mode();
                }
                self.editor.selection = Some(sel);
                self.editor.cursor = b;
                self.editor.mode = EditorMode::Visual;
            }
            Command::InsertLast => {
                if self.readonly {
                    return;
                }
                let p = self.p2.last_insert.unwrap_or(self.editor.cursor);
                let last = self.editor.lines.len().saturating_sub(1);
                let r = p.row.min(last);
                let len = self.line_len(r);
                self.open_folds_touching(r, r);
                use edtui::actions::{Execute, SwitchMode};
                SwitchMode(EditorMode::Insert).execute(&mut self.editor);
                self.editor.cursor = Index2::new(r, p.col.min(len));
            }
            Command::ChangeJump { older, count } => {
                let to = if older {
                    self.p2.changes.older(count)
                } else {
                    self.p2.changes.newer(count)
                };
                match to {
                    Some(p) => self.jump_to(p.row, p.col),
                    None if older => self.set_status_info("at the oldest change"),
                    None => self.set_status_info("at the newest change"),
                }
            }
            Command::DiagFloat => {
                if self.lsp.is_none() {
                    self.set_status_info("no diagnostics (no LSP for this buffer)");
                } else {
                    self.p2.diag_float = true;
                }
            }
            Command::HunkJump { next } => self.hunk_jump(next),
            Command::Percent { count } => self.percent(count, key),
            _ => {}
        }
    }

    fn hunk_jump(&mut self, next: bool) {
        let mut rows = self.p2.hunk_rows.clone();
        rows.sort_unstable();
        rows.dedup();
        if rows.is_empty() {
            self.set_status_info("no git hunks");
            return;
        }
        let cur = self.editor.cursor.row;
        let pick = if next {
            rows.iter()
                .copied()
                .find(|r| *r > cur)
                .or(rows.first().copied())
        } else {
            rows.iter()
                .rev()
                .copied()
                .find(|r| *r < cur)
                .or(rows.last().copied())
        };
        let Some(r) = pick else { return };
        let from = self.editor.cursor;
        let first = self
            .editor
            .lines
            .get(edtui::RowIndex::new(r))
            .map_or(0, |row| {
                row.iter().position(|c| !c.is_whitespace()).unwrap_or(0)
            });
        self.jump_to(r, first);
        if self.editor.cursor != from {
            self.note_jump(from);
        }
        let n = rows.iter().position(|x| *x == r).map_or(0, |i| i + 1);
        self.set_status_info(&format!("hunk {n}/{}", rows.len()));
    }

    fn percent(&mut self, count: Option<usize>, key: &KeyEvent) {
        let from = self.editor.cursor;
        if let Some(n) = count {
            let total = self.editor.lines.len().max(1);
            let line = (n.min(100) * total).div_ceil(100).max(1);
            let r = line - 1;
            let first = self
                .editor
                .lines
                .get(edtui::RowIndex::new(r))
                .map_or(0, |row| {
                    row.iter().position(|c| !c.is_whitespace()).unwrap_or(0)
                });
            self.jump_to(r, first);
        } else {
            let row = self
                .editor
                .lines
                .get(edtui::RowIndex::new(from.row))
                .cloned()
                .unwrap_or_default();
            let is_bracket = |c: char| matches!(c, '(' | ')' | '[' | ']' | '{' | '}');
            match matching_quote(&row, from.col) {
                Some(c) => self.editor.cursor = Index2::new(from.row, c),
                // A lone quote: nothing to match.
                None if row.get(from.col).is_some_and(|c| is_quote(*c)) => {}
                // On a bracket: edtui's `%`.
                None if row.get(from.col).is_some_and(|c| is_bracket(*c)) => {
                    self.feed_edtui(key, 1)
                }
                // Before one (vim): the first bracket on the line after the
                // cursor, then its partner.
                None => {
                    if let Some(c) = (from.col..row.len()).find(|&i| is_bracket(row[i])) {
                        self.editor.cursor = Index2::new(from.row, c);
                        self.feed_edtui(key, 1);
                        if self.editor.cursor == Index2::new(from.row, c) {
                            // No partner: stay put, as vim does.
                            self.editor.cursor = from;
                        }
                    }
                }
            }
        }
        if self.editor.cursor != from {
            self.note_jump(from);
        }
    }

    /// Record the changelist entry and shift row-anchored state for a text
    /// change from `last_sent_text` to `new` (marks, changes, hints).
    pub(super) fn track_change(&mut self, new: &str) {
        let old_lines = self.last_sent_text.matches('\n').count();
        let new_lines = new.matches('\n').count();
        let delta = new_lines as isize - old_lines as isize;
        let rows = if delta != 0 || !self.x.marks.is_empty() {
            changed_rows(&self.last_sent_text, new)
        } else {
            None
        };
        self.track_rows(rows, delta);
    }

    /// [`Buffer::track_change`] with the change already known: rows
    /// `first..=last_old` of the old text changed and the row count moved
    /// by `delta`.
    pub(super) fn track_rows(&mut self, rows: Option<(usize, usize)>, delta: isize) {
        if let Some((first, last_old)) = rows {
            self.x.marks.shift(first, last_old, delta);
            if delta != 0 {
                self.p2.changes.shift(first, last_old, delta);
                // Hints on deleted rows go; the ones below move.
                if delta < 0 {
                    self.p2.inlay.retain(|h| !(h.0 > first && h.0 <= last_old));
                }
                for h in &mut self.p2.inlay {
                    if h.0 > last_old {
                        h.0 = (h.0 as isize + delta).max(0) as usize;
                    }
                }
            }
        }
        self.p2.changes.push(self.editor.cursor);
        if self.p2.inlay_on {
            self.p2.inlay_due = Some(Instant::now() + INLAY_SETTLE);
        }
    }

    /// The changelist, oldest first (tests).
    #[must_use]
    pub fn changelist(&self) -> &[Index2] {
        self.p2.changes.entries()
    }

    /// Before / after a key in visual or insert mode: remember the
    /// selection `gv` reselects and where `gi` goes back to.
    pub(super) fn note_mode_exit(
        &mut self,
        mode_before: EditorMode,
        sel_before: Option<(Index2, Index2, bool)>,
        cursor_before: Index2,
    ) {
        let now = self.editor.mode;
        if mode_before == EditorMode::Visual && now != EditorMode::Visual && sel_before.is_some() {
            self.p2.last_sel = sel_before;
        }
        if mode_before == EditorMode::Insert && now != EditorMode::Insert {
            self.p2.last_insert = Some(cursor_before);
            self.p2.snippet = None;
        }
    }

    // -----------------------------------------------------------------
    // Host hooks: hunks, the `gl` float, increments, counts
    // -----------------------------------------------------------------

    /// The rows git hunks start on (`]c` / `[c`), from the host.
    pub fn set_hunk_rows(&mut self, rows: Vec<usize>) {
        self.p2.hunk_rows = rows;
    }

    /// `gl` was pressed since the last call.
    pub fn take_diag_float_request(&mut self) -> bool {
        std::mem::take(&mut self.p2.diag_float)
    }

    /// Every diagnostic on `row`, one per entry, in full: `E source:
    /// message [code]`.
    #[must_use]
    pub fn diagnostics_on_row(&self, row: usize) -> Vec<String> {
        let Some(doc) = self.lsp.as_ref() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for d in doc.diagnostics() {
            let (a, b) = (d.range.start.line as usize, d.range.end.line as usize);
            if row < a || row > b {
                continue;
            }
            let sev = match d.severity {
                Some(DiagnosticSeverity::ERROR) => "error",
                Some(DiagnosticSeverity::WARNING) => "warning",
                Some(DiagnosticSeverity::INFORMATION) => "info",
                Some(DiagnosticSeverity::HINT) => "hint",
                _ => "note",
            };
            let src = d
                .source
                .as_deref()
                .map(|s| format!(" {s}"))
                .unwrap_or_default();
            let code = match &d.code {
                Some(lsp_types::NumberOrString::Number(n)) => format!(" [{n}]"),
                Some(lsp_types::NumberOrString::String(s)) => format!(" [{s}]"),
                None => String::new(),
            };
            out.push(format!(
                "{sev}{src} {}:{}{code}\n{}",
                d.range.start.line + 1,
                d.range.start.character + 1,
                d.message
            ));
        }
        out
    }

    /// A count typed before a host chord (`5 <leader> =`): true when only
    /// a count is pending in the grammar.
    #[must_use]
    pub fn count_pending(&self) -> bool {
        self.keys.vim.count_only_pending()
    }

    /// Take that count out of the grammar.
    pub fn take_count(&mut self) -> Option<usize> {
        self.keys.vim.take_count_only()
    }

    /// Add `delta` to the number under or after the cursor (vim's Ctrl-A /
    /// Ctrl-X: `<leader> =` / `<leader> -`). One undo step.
    pub fn increment(&mut self, delta: i64) {
        if self.readonly || !self.is_normal_mode() {
            return;
        }
        let cur = self.editor.cursor;
        let row: Vec<char> = self
            .editor
            .lines
            .get(edtui::RowIndex::new(cur.row))
            .cloned()
            .unwrap_or_default();
        let Some((new, col)) = crate::number::increment(&row, cur.col, delta) else {
            self.set_status_info("no number under or after the cursor");
            return;
        };
        self.open_folds_touching(cur.row, cur.row);
        self.editor.capture_undo();
        if let Some(r) = self.editor.lines.get_mut(edtui::RowIndex::new(cur.row)) {
            *r = new;
        }
        self.editor.cursor = Index2::new(cur.row, col);
        self.commit_text_change();
    }

    // -----------------------------------------------------------------
    // `:g` `:v` `:norm` `:sort`
    // -----------------------------------------------------------------

    /// Run `rest` (an ex command without `:`) as `:g` / `:v` / `:norm` /
    /// `:sort` if it is one. True when it was (an error is the status).
    pub(super) fn try_line_ex(&mut self, rest: &str) -> bool {
        let last_search = self.editor.search_pattern();
        let ctx = crate::substitute::Ctx {
            cursor_row: self.editor.cursor.row,
            last_row: self.editor.lines.len().saturating_sub(1),
            visual: self.x.last_visual,
            last_search: &last_search,
        };
        let ex = match exg::parse(rest, &ctx) {
            Ok(Some(ex)) => ex,
            Ok(None) => return false,
            Err(msg) => {
                self.status = Some((msg, StatusKind::Error));
                return true;
            }
        };
        if self.readonly {
            self.status = Some(("read-only buffer".into(), StatusKind::Error));
            return true;
        }
        let rows: Vec<String> = self.text().split('\n').map(String::from).collect();
        match ex {
            LineEx::Sort { range, opts } => {
                let (a, b) = range;
                let b = b.min(rows.len().saturating_sub(1));
                let sorted = exg::sort_rows(&rows[a..=b], opts);
                let n = b + 1 - a;
                let mut new = rows[..a].to_vec();
                new.extend(sorted);
                new.extend_from_slice(&rows[b + 1..]);
                self.replace_rows_undoable(&new, a);
                self.set_status_info(&format!("sorted {n} lines"));
            }
            LineEx::Global {
                range,
                invert,
                regex,
                cmd,
            } => {
                let hits = exg::matching_rows(&rows, range, &regex, invert);
                if hits.is_empty() {
                    self.status = Some((
                        format!("pattern not found: {}", regex.as_str()),
                        StatusKind::Error,
                    ));
                    return true;
                }
                match cmd {
                    GCmd::Count => self.set_status_info(&format!("{} matching lines", hits.len())),
                    GCmd::Delete => {
                        let new = exg::delete_rows(&rows, &hits);
                        self.replace_rows_undoable(&new, hits[0]);
                        self.set_status_info(&format!("{} fewer lines", hits.len()));
                    }
                    GCmd::Subst(s) => {
                        let full = format!("%{s}");
                        let s = match crate::substitute::parse(&full, &ctx) {
                            Ok(Some(s)) if !s.confirm => s,
                            Ok(Some(_)) => {
                                self.status = Some((
                                    ":g with :s///c is not supported".into(),
                                    StatusKind::Error,
                                ));
                                return true;
                            }
                            Ok(None) => return false,
                            Err(m) => {
                                self.status = Some((m, StatusKind::Error));
                                return true;
                            }
                        };
                        let all = crate::substitute::hits(&s, &rows);
                        let picked: Vec<_> = all
                            .into_iter()
                            .filter(|h| hits.binary_search(&h.row).is_ok())
                            .collect();
                        if picked.is_empty() {
                            self.status = Some((
                                format!("pattern not found: {}", s.regex.as_str()),
                                StatusKind::Error,
                            ));
                            return true;
                        }
                        self.apply_subst(&rows, &picked);
                    }
                    GCmd::Normal(keys) => self.normal_over(&hits, &keys),
                }
            }
            LineEx::Normal { range, keys } => {
                let rows: Vec<usize> = (range.0..=range.1).collect();
                self.normal_over(&rows, &keys);
            }
        }
        true
    }

    /// Replace the whole text with `rows` as one undo step, the cursor on
    /// `row` (first non-blank).
    fn replace_rows_undoable(&mut self, rows: &[String], row: usize) {
        let text = rows.join("\n");
        if text == self.text() {
            return;
        }
        self.editor.capture_undo();
        self.editor.lines = Lines::from(text.as_str());
        let r = row.min(self.editor.lines.len().saturating_sub(1));
        let first = self
            .editor
            .lines
            .get(edtui::RowIndex::new(r))
            .map_or(0, |v| {
                v.iter().position(|c| !c.is_whitespace()).unwrap_or(0)
            });
        self.editor.cursor = Index2::new(r, first);
        self.commit_text_change();
    }

    /// `:norm keys` on each of `rows` (top to bottom; rows below shift
    /// with any lines the keys add or remove), as one undo step.
    fn normal_over(&mut self, rows: &[usize], keys: &str) {
        let keys = exg::parse_keys(keys);
        let opened = self.editor.begin_undo_group();
        let playing = std::mem::replace(&mut self.x.macro_playing, true);
        let mut shift: isize = 0;
        let esc = Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        for &r in rows {
            let row = r as isize + shift;
            if row < 0 || row as usize >= self.editor.lines.len() {
                continue;
            }
            let before = self.editor.lines.len() as isize;
            self.editor.mode = EditorMode::Normal;
            self.editor.selection = None;
            self.keys.vim.reset();
            self.editor.cursor = Index2::new(row as usize, 0);
            for k in &keys {
                let _ = self.handle_event(&Event::Key(*k));
            }
            // An insert the keys left open ends, as vim's `:norm` does.
            if self.editor.mode != EditorMode::Normal || self.keys.vim.is_pending() {
                let _ = self.handle_event(&esc);
            }
            shift += self.editor.lines.len() as isize - before;
        }
        self.x.macro_playing = playing;
        if opened {
            self.editor.end_undo_group();
        }
        self.set_status_info(&format!(":norm on {} lines", rows.len()));
    }

    // -----------------------------------------------------------------
    // Snippets
    // -----------------------------------------------------------------

    /// Insert snippet `body` over `range` (chars, on the cursor's lines)
    /// and start a session on its first stop. Returns the cursor.
    pub(super) fn insert_snippet(&mut self, range: lsp_types::Range, body: &str) -> Index2 {
        let snip = snippet::parse(body);
        let start = Index2::new(range.start.line as usize, range.start.character as usize);
        let cur = replace_range_in_lines(&mut self.editor.lines, range, &snip.text);
        let abs = |n: usize| -> (usize, usize) {
            let (r, c) = snippet::offset_to_row_col(&snip.text, n);
            if r == 0 {
                (start.row, start.col + c)
            } else {
                (start.row + r, c)
            }
        };
        let stops: Vec<StopRanges> = snip
            .stops
            .iter()
            .map(|s| {
                s.ranges
                    .iter()
                    .map(|&(a, b)| {
                        let (r, c0) = abs(a);
                        let (r2, c1) = abs(b);
                        let end = if r2 == r { c1 } else { self.line_len(r) };
                        (r, c0, end)
                    })
                    .collect()
            })
            .collect();
        if snip.is_trivial() {
            let (r, c, _) = stops
                .last()
                .and_then(|s| s.first().copied())
                .unwrap_or((cur.row, cur.col, cur.col));
            self.p2.snippet = None;
            return Index2::new(r, c);
        }
        self.p2.snippet = Some(SnippetSession {
            stops,
            idx: 0,
            fresh: true,
        });
        self.snippet_select();
        self.editor.cursor
    }

    /// Put the cursor on the current stop (its start; a placeholder is
    /// "selected": the next character replaces it).
    fn snippet_select(&mut self) {
        let Some(s) = self.p2.snippet.as_mut() else {
            return;
        };
        let Some(&(r, a, _)) = s.stops.get(s.idx).and_then(|v| v.first()) else {
            self.p2.snippet = None;
            return;
        };
        s.fresh = true;
        let last_stop = s.idx + 1 == s.stops.len();
        self.editor.cursor = Index2::new(r, a);
        if last_stop {
            // `$0`: the session is done.
            self.p2.snippet = None;
        }
    }

    /// True while a snippet session is live (tests, the modeline).
    #[must_use]
    pub fn snippet_active(&self) -> bool {
        self.p2.snippet.is_some()
    }

    /// Replace `(row, a..b)` - inside the session range `owner`, which
    /// grows or shrinks with it - by `text`, and shift every other range
    /// on that row starting at or after `b`.
    fn snippet_replace(
        &mut self,
        row: usize,
        a: usize,
        b: usize,
        text: &str,
        owner: (usize, usize, usize),
    ) {
        let Some(line) = self.editor.lines.get_mut(edtui::RowIndex::new(row)) else {
            return;
        };
        let b = b.min(line.len());
        let a = a.min(b);
        let new: Vec<char> = text.chars().collect();
        let delta = new.len() as isize - (b - a) as isize;
        line.splice(a..b, new);
        if let Some(s) = self.p2.snippet.as_mut() {
            let mut owned = false;
            for stop in &mut s.stops {
                for rg in stop.iter_mut() {
                    if rg.0 != row {
                        continue;
                    }
                    if !owned && *rg == owner {
                        owned = true;
                        rg.2 = (rg.2 as isize + delta).max(rg.1 as isize) as usize;
                    } else if rg.1 >= b {
                        rg.1 = (rg.1 as isize + delta).max(0) as usize;
                        rg.2 = (rg.2 as isize + delta).max(0) as usize;
                    }
                }
            }
        }
    }

    /// Copy the current stop's text to its mirrors.
    fn snippet_mirror(&mut self) {
        let Some(s) = self.p2.snippet.as_ref() else {
            return;
        };
        let ranges = s.stops[s.idx].clone();
        let Some(&(r, a, b)) = ranges.first() else {
            return;
        };
        let text: String = self
            .editor
            .lines
            .get(edtui::RowIndex::new(r))
            .map(|l| l[a.min(l.len())..b.min(l.len())].iter().collect())
            .unwrap_or_default();
        for i in 1..ranges.len() {
            let cur = self.p2.snippet.as_ref().map(|s| s.stops[s.idx][i]);
            if let Some((mr, ma, mb)) = cur {
                self.snippet_replace(mr, ma, mb, &text, (mr, ma, mb));
            }
        }
    }

    /// An insert-mode key while a snippet session is live. True when the
    /// session handled it.
    pub(super) fn snippet_key(&mut self, key: &KeyEvent) -> bool {
        let Some(s) = self.p2.snippet.clone() else {
            return false;
        };
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return false;
        }
        let (r, a, b) = s.stops[s.idx][0];
        let cur = self.editor.cursor;
        match key.code {
            KeyCode::Tab => {
                if let Some(ss) = self.p2.snippet.as_mut() {
                    ss.idx += 1;
                }
                self.snippet_select();
                true
            }
            KeyCode::BackTab => {
                if let Some(ss) = self.p2.snippet.as_mut() {
                    ss.idx = ss.idx.saturating_sub(1);
                }
                self.snippet_select();
                true
            }
            KeyCode::Esc => {
                self.p2.snippet = None;
                false
            }
            KeyCode::Char(c) if cur.row == r && cur.col >= a && cur.col <= b => {
                let (at, end) = if s.fresh { (a, b) } else { (cur.col, cur.col) };
                self.snippet_replace(r, at, end, &c.to_string(), (r, a, b));
                if let Some(ss) = self.p2.snippet.as_mut() {
                    ss.fresh = false;
                }
                self.editor.cursor = Index2::new(r, at + 1);
                self.snippet_mirror();
                true
            }
            KeyCode::Backspace if cur.row == r && cur.col >= a && cur.col <= b => {
                if s.fresh {
                    self.snippet_replace(r, a, b, "", (r, a, b));
                    self.editor.cursor = Index2::new(r, a);
                } else if cur.col > a {
                    self.snippet_replace(r, cur.col - 1, cur.col, "", (r, a, b));
                    self.editor.cursor = Index2::new(r, cur.col - 1);
                } else {
                    return true;
                }
                if let Some(ss) = self.p2.snippet.as_mut() {
                    ss.fresh = false;
                }
                self.snippet_mirror();
                true
            }
            _ => {
                // Anything else (Enter, arrows, typing elsewhere) ends it.
                self.p2.snippet = None;
                false
            }
        }
    }

    /// The current placeholder, highlighted while it is "selected".
    pub(super) fn snippet_highlights(&self) -> Vec<Highlight> {
        let Some(s) = self.p2.snippet.as_ref() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (i, &(r, a, b)) in s.stops[s.idx].iter().enumerate() {
            if b <= a {
                continue;
            }
            let style = if i == 0 && s.fresh {
                Style::default().add_modifier(Modifier::REVERSED)
            } else {
                Style::default().add_modifier(Modifier::UNDERLINED)
            };
            out.push(Highlight::new(
                Index2::new(r, a),
                Index2::new(r, b - 1),
                style,
            ));
        }
        out
    }

    // -----------------------------------------------------------------
    // Inlay hints and end-of-line virtual text
    // -----------------------------------------------------------------

    /// Ask for inlay hints (and draw them, when the host's `RenderOpts`
    /// say so). Off unless the host turns it on.
    pub fn set_inlay_hints(&mut self, on: bool) {
        self.p2.inlay_on = on && self.p2.plain.is_none();
        if self.p2.inlay_on {
            self.p2.inlay_due = Some(Instant::now());
            self.p2.inlay_asked = None;
        } else {
            self.p2.inlay.clear();
            self.p2.inlay_due = None;
        }
    }

    /// The hints held now: `(row, utf16 col, label)`.
    #[must_use]
    pub fn inlay_hints(&self) -> &[InlayRow] {
        &self.p2.inlay
    }

    /// Set the hints directly (tests, a host with its own source).
    pub fn set_inlay_rows(&mut self, rows: Vec<InlayRow>) {
        self.p2.inlay = rows;
    }

    /// A note drawn after the end of `row` (the host's blame), or none:
    /// [`Buffer::set_eol_notes`] with one item (or none).
    pub fn set_eol_note(&mut self, note: Option<(usize, String)>) {
        self.set_eol_notes(note.into_iter().collect());
    }

    /// Notes drawn after the end of their rows (the Editor's `N notes` on
    /// every linked definition), replacing the ones set before; a row
    /// listed twice draws its first.
    pub fn set_eol_notes(&mut self, mut notes: Vec<(usize, String)>) {
        notes.sort_by_key(|(r, _)| *r);
        notes.dedup_by_key(|(r, _)| *r);
        self.p2.eol_notes = notes;
    }

    /// Fire the inlay-hint request when due (an edit settled, the view
    /// moved) and drain its answer. From the host's `Tab::poll`; true when
    /// the hints changed.
    pub fn poll_inlay(&mut self) -> bool {
        if !self.p2.inlay_on {
            return false;
        }
        let Some(doc) = self.lsp.as_mut() else {
            return false;
        };
        let mut changed = false;
        if let Some(kludge_lsp::LspReply::Ok(hints)) = doc.poll_inlay_hints() {
            let mut rows: Vec<InlayRow> = hints
                .into_iter()
                .map(|h| {
                    let label = match h.label {
                        lsp_types::InlayHintLabel::String(s) => s,
                        lsp_types::InlayHintLabel::LabelParts(p) => {
                            p.into_iter().map(|x| x.value).collect()
                        }
                    };
                    (
                        h.position.line as usize,
                        h.position.character,
                        label.trim().to_string(),
                    )
                })
                .collect();
            rows.sort();
            self.p2.inlay = rows;
            changed = true;
        }
        let (top, h) = self.p2.view;
        let moved = self.p2.inlay_asked.is_some_and(|v| v != (top, h));
        let due = self.p2.inlay_due.is_some_and(|t| Instant::now() >= t);
        // `request_inlay_hints` sends nothing (false) while the server is
        // starting - ask again next poll - or when it has no hints at all
        // - stop asking until the view or the text moves.
        if (due || moved)
            && h > 0
            && (doc.request_inlay_hints(top as u32, (top + h) as u32)
                || doc.supports_inlay_hints() == Some(false))
        {
            self.p2.inlay_due = None;
            self.p2.inlay_asked = Some((top, h));
        }
        changed
    }

    /// The virtual text after `row`'s end: hints, the first diagnostic,
    /// the host note. Empty when there's nothing.
    fn eol_parts(&self, row: usize, opts: &RenderOpts) -> Vec<(String, Style)> {
        let mut out: Vec<(String, Style)> = Vec::new();
        let dim = Style::default().fg(Color::DarkGray);
        if opts.inlay_hints && self.p2.inlay_on {
            let labels: Vec<&str> = self
                .p2
                .inlay
                .iter()
                .filter(|h| h.0 == row)
                .map(|h| h.2.as_str())
                .collect();
            if !labels.is_empty() {
                out.push((labels.join("  "), dim.add_modifier(Modifier::ITALIC)));
            }
        }
        if opts.diagnostic_eol
            && let Some(doc) = self.lsp.as_ref()
        {
            let first = doc
                .diagnostics()
                .iter()
                .filter(|d| d.range.start.line as usize == row)
                .min_by_key(|d| d.severity.map_or(9, severity_rank));
            if let Some(d) = first {
                let color = match d.severity {
                    Some(DiagnosticSeverity::ERROR) => Color::Red,
                    Some(DiagnosticSeverity::WARNING) => Color::Yellow,
                    _ => Color::DarkGray,
                };
                let msg = d.message.lines().next().unwrap_or("").to_string();
                out.push((msg, Style::default().fg(color).add_modifier(Modifier::DIM)));
            }
        }
        if let Ok(i) = self.p2.eol_notes.binary_search_by_key(&row, |(r, _)| *r) {
            out.push((self.p2.eol_notes[i].1.clone(), dim));
        }
        out
    }

    /// Whether any end-of-line virtual text can be drawn with `opts`.
    pub(super) fn eol_text_wanted(&self, opts: &RenderOpts) -> bool {
        (opts.inlay_hints && self.p2.inlay_on && !self.p2.inlay.is_empty())
            || (opts.diagnostic_eol
                && self
                    .lsp
                    .as_ref()
                    .is_some_and(|d| !d.diagnostics().is_empty()))
            || !self.p2.eol_notes.is_empty()
    }

    /// Paint the end-of-line virtual text after each visible row's last
    /// drawn character. Only blank cells are written, the text is ASCII
    /// (anything else becomes `?`) and cut to the pane; the real text and
    /// the cursor are never moved.
    pub(super) fn paint_eol_text(
        &self,
        buf: &mut ratatui::buffer::Buffer,
        area: Rect,
        map: &ScreenMap,
        opts: &RenderOpts,
    ) {
        let width = area.width as usize;
        let mut y = 0usize;
        while y < map.len() {
            let Some(r) = map.row(y) else { break };
            let src = r.src_row;
            // The last screen row of this document row.
            let mut last = y;
            while map.row(last + 1).is_some_and(|n| n.src_row == src) {
                last += 1;
            }
            y = last + 1;
            let parts = self.eol_parts(src, opts);
            if parts.is_empty() {
                continue;
            }
            let row = map.row(last).expect("row");
            let line_len = self.line_len(src);
            let end = row
                .cells
                .iter()
                .rposition(Option::is_some)
                .map_or(0, |i| i + 1);
            // Text that runs off a scrolled pane: no room after it.
            let shows_end =
                line_len == 0 || row.cells.iter().flatten().any(|(c, _)| *c + 1 == line_len);
            if !shows_end {
                continue;
            }
            let mut x = end + 2;
            for (i, (text, style)) in parts.iter().enumerate() {
                if i > 0 {
                    x += 2;
                }
                for ch in text.chars() {
                    if x + 1 >= width {
                        break;
                    }
                    let ch = if ch.is_ascii() && !ch.is_ascii_control() {
                        ch
                    } else {
                        '?'
                    };
                    let pos = ScreenPosition::new(area.x + x as u16, area.y + last as u16);
                    if let Some(cell) = buf.cell_mut(pos)
                        && cell.symbol() == " "
                    {
                        cell.set_char(ch);
                        cell.set_style(*style);
                    }
                    x += 1;
                }
            }
        }
    }

    // -----------------------------------------------------------------
    // scrolloff, cursor column
    // -----------------------------------------------------------------

    /// Before the view renders: when the cursor moved, scroll so it stays
    /// `so` rows from the top and bottom (vim's `scrolloff`; a file's end
    /// still lets it reach the last rows).
    pub(super) fn apply_scrolloff(&mut self, so: usize, height: usize) {
        let cursor = self.editor.cursor;
        let moved = self.p2.so_cursor != Some(cursor);
        self.p2.so_cursor = Some(cursor);
        let so = so.min(height.saturating_sub(1) / 2);
        if so == 0 || !moved || height == 0 {
            return;
        }
        let len = self.editor.lines.len();
        let hidden = &self.editor.hidden;
        let cur = hidden.snap(cursor.row);
        let (x, top0) = self.editor.viewport_offset();
        let mut top = hidden.snap(top0);
        let lowest = hidden.step(cur, so, true, len);
        if top > lowest {
            top = lowest;
        }
        let highest = hidden.step(cur, height - 1 - so, true, len);
        if top < highest {
            top = highest;
        }
        // Don't scroll past the end: the last row may sit at the bottom.
        let last = hidden.snap(len.saturating_sub(1));
        let max_top = hidden.step(last, height - 1, true, len);
        let was = hidden.snap(top0);
        if top > was {
            top = top.min(max_top.max(was));
        }
        if top != top0 {
            self.editor.set_viewport_offset(x, top);
        }
    }

    /// After the view rendered: tint the cursor's column (`:set cuc`).
    pub(super) fn paint_cursor_column(&self, buf: &mut ratatui::buffer::Buffer, area: Rect) {
        let Some(p) = self.editor.cursor_screen_position() else {
            return;
        };
        if p.x < area.x || p.x >= area.x + area.width {
            return;
        }
        for y in area.y..area.y + area.height {
            if y == p.y {
                continue;
            }
            if let Some(cell) = buf.cell_mut(ScreenPosition::new(p.x, y))
                && cell.bg == Color::Reset
            {
                cell.bg = crate::decorations::CURSOR_LINE_BG;
            }
        }
    }
}

impl Buffer {
    /// The editing aids in force.
    #[must_use]
    pub fn opts(&self) -> BufferOpts {
        BufferOpts {
            auto_indent: self.x.auto_indent,
            auto_pairs: self.x.auto_pairs,
            textwidth: self.p2.textwidth,
        }
    }

    /// Set the editing aids (every constructor starts at
    /// [`BufferOpts::vim_full`]).
    pub fn set_opts(&mut self, o: BufferOpts) {
        self.x.auto_indent = o.auto_indent;
        self.x.auto_pairs = o.auto_pairs;
        self.p2.textwidth = o.textwidth.max(10);
    }

    /// `gq`'s width (`[editor] textwidth` in the Editor).
    pub fn set_textwidth(&mut self, width: usize) {
        self.p2.textwidth = width.max(10);
    }

    /// `=` over rows `a..=b`: the buffer's indent rules (one undo step).
    pub(super) fn reindent_rows(&mut self, a: usize, b: usize) {
        let rows: Vec<String> = self.text().split('\n').map(String::from).collect();
        let b = b.min(rows.len().saturating_sub(1));
        let unit = self.indent_unit_now();
        let new = crate::indent::reindent(&rows, a, b, &unit, self.syntax_ext.as_deref());
        if new.as_slice() == &rows[a..=b] {
            return;
        }
        self.open_folds_touching(a, b);
        self.editor.capture_undo();
        for (i, line) in new.iter().enumerate() {
            if let Some(r) = self.editor.lines.get_mut(edtui::RowIndex::new(a + i)) {
                *r = line.chars().collect();
            }
        }
        let first = new.first().map_or(0, |l| {
            l.chars().position(|c| !c.is_whitespace()).unwrap_or(0)
        });
        self.editor.cursor = Index2::new(a, first);
    }

    /// `gq` over rows `a..=b`: reflow to the text width (one undo step).
    pub(super) fn format_rows(&mut self, a: usize, b: usize) {
        let rows: Vec<String> = self.text().split('\n').map(String::from).collect();
        let b = b.min(rows.len().saturating_sub(1));
        let width = if self.p2.textwidth == 0 {
            80
        } else {
            self.p2.textwidth
        };
        let new = crate::format::reflow(&rows[a..=b], width);
        if new.as_slice() == &rows[a..=b] {
            return;
        }
        self.open_folds_touching(a, b);
        self.editor.capture_undo();
        let mut all = rows[..a].to_vec();
        all.extend(new.iter().cloned());
        all.extend_from_slice(&rows[b + 1..]);
        self.editor.lines = Lines::from(all.join("\n").as_str());
        let last = a + new.len().saturating_sub(1);
        let first = new.last().map_or(0, |l| {
            l.chars().position(|c| !c.is_whitespace()).unwrap_or(0)
        });
        self.editor.cursor = Index2::new(last, first);
    }

    /// The file behind this buffer was renamed to `new` (the Editor's
    /// file tree `r`): follow it - the shared document moves to the new
    /// path, the language server gets a close + open, the grammar follows
    /// the extension. Text, cursor, undo and dirty state stay.
    pub fn retarget(&mut self, new: PathBuf, lsp: &kludge_lsp::LspManager) {
        let text = self.text();
        if let Some(store) = self.docs.as_ref() {
            let mut s = store.lock().unwrap_or_else(|e| e.into_inner());
            s.forget(&self.path);
            let _ = s.open(&new, self.original_text.clone());
            self.doc_version = s.publish(&new, &text, self.dirty);
        }
        self.path = new;
        self.syntax_ext = self
            .path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_lowercase());
        self.syntax_resolved_for = None;
        self.decor_dirty.unknown();
        self.lsp = None;
        if self.p2.plain.is_none() {
            self.lsp = lsp.open_doc(&self.path, &text);
        }
        self.git_branch = detect_git_branch(&self.path);
    }

    /// The selected text in visual mode (charwise or linewise) and its
    /// rows, or `None` outside visual mode.
    #[must_use]
    pub fn selection_text(&self) -> Option<(String, (usize, usize))> {
        if self.editor.mode != EditorMode::Visual {
            return None;
        }
        let sel = self.editor.selection.as_ref()?;
        let (s, e) = (sel.start(), sel.end());
        let row = |r: usize| -> Vec<char> {
            self.editor
                .lines
                .get(edtui::RowIndex::new(r))
                .cloned()
                .unwrap_or_default()
        };
        let mut out = String::new();
        if sel.line_mode {
            for r in s.row..=e.row {
                if r > s.row {
                    out.push('\n');
                }
                out.extend(row(r));
            }
        } else {
            for r in s.row..=e.row {
                let chars = row(r);
                let a = if r == s.row {
                    s.col.min(chars.len())
                } else {
                    0
                };
                let b = if r == e.row {
                    (e.col + 1).min(chars.len())
                } else {
                    chars.len()
                };
                if r > s.row {
                    out.push('\n');
                }
                out.extend(&chars[a..b.max(a)]);
            }
        }
        Some((out, (s.row, e.row)))
    }

    /// Leave visual mode (after a host acted on the selection).
    pub fn end_visual(&mut self) {
        if self.editor.mode == EditorMode::Visual {
            self.p2.last_sel = self
                .editor
                .selection
                .as_ref()
                .map(|s| (s.start(), s.end(), s.line_mode));
            self.editor.selection = None;
            self.editor.mode = EditorMode::Normal;
            self.x.block = None;
        }
    }
}

fn severity_rank(s: DiagnosticSeverity) -> u8 {
    match s {
        DiagnosticSeverity::ERROR => 0,
        DiagnosticSeverity::WARNING => 1,
        DiagnosticSeverity::INFORMATION => 2,
        _ => 3,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_match_their_partner() {
        let row: Vec<char> = "say \"hi \\\" there\" and 'x'".chars().collect();
        // The escaped quote at 9 is skipped.
        assert_eq!(matching_quote(&row, 4), Some(16));
        assert_eq!(matching_quote(&row, 16), Some(4));
        assert_eq!(matching_quote(&row, 22), Some(24));
        assert_eq!(matching_quote(&row, 0), None);
        let lone: Vec<char> = "it's".chars().collect();
        assert_eq!(matching_quote(&lone, 2), None);
    }
}
