//! The daily-driver half of `Buffer` (a child module of `buffer.rs`, so it
//! reaches the private fields): auto-indent and auto-pairs on insert,
//! `gc` comments, surround, the kludge text objects, `:s`, registers,
//! marks, the jump origins the host's jump list records, macros, visual
//! block mode and the LSP requests whose answers the host turns into
//! pickers or cross-file edits.
//!
//! Nothing here runs per render: every hook is on a key, an ex command or
//! the host's `Tab::poll`.

use super::*;
use crate::block::{self, Block};
use crate::comment;
use crate::edits;
use crate::goto::{self, FileTarget};
use crate::macros::MacroRecorder;
use crate::marks::{MarkRequest, Marks};
use crate::pairs::{self, PairAction};
use crate::registers::Registers;
use crate::substitute::{self, Hit};
use crate::surround::{self, Wrap};
use crate::textobj::{self, KObject};
use crate::vim::{Case, OpTarget};
use edtui::actions::kludge::{Motion, Operate, Operator, Span as ESpan, Target, TextObject};
use kludge_lsp::{Goto, LspReply, SymbolEntry};
use lsp_types::{Location, WorkspaceEdit};

/// What an LSP request this buffer made came back with, for the host
/// (pickers, cross-file edits). Formatting is applied by the buffer
/// itself; a missing capability or a failure becomes the status line.
#[derive(Clone, Debug)]
pub enum LspAnswer {
    /// `textDocument/rename`: the edit to apply across files.
    Rename(WorkspaceEdit),
    /// `textDocument/references`.
    References(Vec<Location>),
    /// `textDocument/documentSymbol` (`workspace = false`) or
    /// `workspace/symbol`.
    Symbols {
        workspace: bool,
        items: Vec<SymbolEntry>,
    },
    /// A go-to request (`gd` `gD` `gy`, `<leader> r d` / `r t` / `r i`)
    /// ended: `word` was under the cursor when it was asked.
    Goto {
        kind: Goto,
        word: String,
        result: GotoResult,
    },
}

/// How a go-to request ended.
#[derive(Clone, Debug, PartialEq)]
pub enum GotoResult {
    /// The server's locations (one or more).
    Found(Vec<Location>),
    /// Nothing from the server, and why, for the status line: `the
    /// server had none`, `the server has no type definition`,
    /// `definition: <error>`, `no language server: pyright-langserver
    /// not on PATH`, `no language server for this file`. The host may
    /// look elsewhere first (the Editor: this file, the code index).
    Nothing(String),
}

/// What `gf` / `gx` ask the host for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostRequest {
    /// `gf`: open this file (relative to the buffer's directory, then
    /// the project root), at its `:line[:col]` when given.
    OpenFile(FileTarget),
    /// `gx`: open this URL with the OS opener.
    OpenUrl(String),
}

/// A `:s///c` in progress.
pub(super) struct SubstConfirm {
    rows: Vec<String>,
    hits: Vec<Hit>,
    accepted: Vec<bool>,
    idx: usize,
}

/// A block-mode `I` / `A` / `c` waiting for its `Esc`.
#[derive(Clone, Copy, Debug)]
pub(super) struct BlockInsert {
    top: usize,
    bottom: usize,
    /// Column the other rows get the text at (`usize::MAX`: their ends).
    col: usize,
    /// Where typing started on the top row.
    start: Index2,
    pad: bool,
}

/// The daily-driver fields of a `Buffer`.
#[derive(Default)]
pub(super) struct Extras {
    pub(super) auto_indent: bool,
    pub(super) auto_pairs: bool,
    /// Closers auto-pairs inserted and that typing may step over.
    pub(super) auto_closers: Vec<Index2>,
    pub(super) registers: Registers,
    pub(super) marks: Marks,
    pub(super) mark_requests: Vec<MarkRequest>,
    /// Jump origins since the host last drained them.
    pub(super) jumps: Vec<Index2>,
    /// Where the last jump started (`''`).
    pub(super) last_jump_from: Option<Index2>,
    pub(super) search_origin: Option<Index2>,
    pub(super) macro_rec: MacroRecorder,
    pub(super) macro_playing: bool,
    pub(super) block: Option<Block>,
    pub(super) block_insert: Option<BlockInsert>,
    pub(super) subst: Option<SubstConfirm>,
    /// The last visual selection's rows (`'<,'>`).
    pub(super) last_visual: Option<(usize, usize)>,
    pub(super) format_on_save: bool,
    /// A formatting request in flight: the text revision it was asked at
    /// and whether to write the file again once it lands.
    pub(super) formatting: Option<(u64, bool)>,
    pub(super) resaving: bool,
    /// The search being typed came from `?`: `Enter` lands on the hit
    /// before where it started, and `n` / `N` keep going up / down.
    pub(super) search_back: bool,
    /// The word under the cursor when the go-to request in flight was
    /// asked (the fallback looks it up).
    pub(super) goto_word: String,
    /// A go-to answer known on the key (no LSP for the buffer), handed
    /// out by the next `poll_lsp_requests`.
    pub(super) goto_ready: Option<LspAnswer>,
    /// `gf` / `gx`, for the host ([`Buffer::take_host_request`]).
    pub(super) host_request: Option<HostRequest>,
}

impl Extras {
    /// Forget view state tied to the old text (`Buffer::replace`).
    pub(super) fn reset_view(&mut self) {
        self.auto_closers.clear();
        self.marks = Marks::default();
        self.block = None;
        self.block_insert = None;
        self.subst = None;
        self.last_visual = None;
        self.last_jump_from = None;
        self.search_origin = None;
        self.formatting = None;
    }
}

/// Whether a command moves the cursor as a jump (recorded for the jump
/// list and `''`).
pub(super) fn is_jump(cmd: &Command, key: &KeyEvent) -> bool {
    match cmd {
        Command::Move { motion, .. } => matches!(
            motion,
            Motion::GotoLine(_)
                | Motion::FirstRow
                | Motion::LastRow
                | Motion::SearchNext
                | Motion::SearchPrevious
                | Motion::MatchingBracket
        ),
        Command::PassThrough { .. } => matches!(plain_char(key), Some('n' | 'N' | '*' | '#' | '%')),
        _ => false,
    }
}

/// Whether a command yanks (so `"0` follows it).
pub(super) fn is_yank(cmd: &Command, key: &KeyEvent) -> bool {
    match cmd {
        Command::Operate { op, .. } | Command::KOperate { op, .. } => *op == Operator::Yank,
        Command::PassThrough { .. } => matches!(plain_char(key), Some('y' | 'Y')),
        _ => false,
    }
}

fn first_non_blank(row: &[char]) -> usize {
    row.iter().position(|c| !c.is_whitespace()).unwrap_or(0)
}

impl Buffer {
    /// `Self` with its register clipboard installed on edtui.
    pub(super) fn installed(mut b: Self) -> Self {
        b.reinstall_registers();
        // Every editable buffer is a full vim buffer: auto-indent,
        // auto-pairs, `gq` at 80 - whichever host built it.
        b.set_opts(crate::buffer::BufferOpts::vim_full());
        b
    }

    /// Point edtui's clipboard at this buffer's registers (after the
    /// `EditorState` was rebuilt).
    pub(super) fn reinstall_registers(&mut self) {
        self.editor.set_clipboard(self.x.registers.clipboard());
    }

    /// Share `regs` with this buffer (the Editor hands one store to every
    /// buffer, so `"a` crosses files).
    pub fn set_registers(&mut self, regs: Registers) {
        self.x.registers = regs;
        self.reinstall_registers();
    }

    /// This buffer's register store.
    #[must_use]
    pub fn registers(&self) -> &Registers {
        &self.x.registers
    }

    /// Turn auto-indent (Enter, `o`, `O`) and auto-pairs on or off. Off
    /// by default; the Editor turns them on from `[editor]`.
    pub fn set_auto_edit(&mut self, indent: bool, pairs: bool) {
        self.x.auto_indent = indent;
        self.x.auto_pairs = pairs;
    }

    /// Ask the language server to format after every `:w`.
    pub fn set_format_on_save(&mut self, on: bool) {
        self.x.format_on_save = on;
    }

    /// Jump origins (cursor positions a jump left) since the last call.
    pub fn take_jumps(&mut self) -> Vec<Index2> {
        std::mem::take(&mut self.x.jumps)
    }

    /// Global-mark requests (`mA`, `'A`) since the last call.
    pub fn take_mark_requests(&mut self) -> Vec<MarkRequest> {
        std::mem::take(&mut self.x.mark_requests)
    }

    /// The register a macro is being recorded into, if any.
    #[must_use]
    pub fn recording_macro(&self) -> Option<char> {
        self.x.macro_rec.recording()
    }

    /// True while visual block mode is up.
    #[must_use]
    pub fn in_block_mode(&self) -> bool {
        self.x.block.is_some()
    }

    pub(super) fn note_jump(&mut self, from: Index2) {
        self.x.last_jump_from = Some(from);
        self.x.jumps.push(from);
    }

    /// Take the full set of bookkeeping a text change needs, for edits
    /// made outside the key path (ex commands, LSP edits).
    pub(super) fn commit_text_change(&mut self) {
        self.text_rev += 1;
        self.decor_dirty.unknown();
        let new_text = String::from(self.editor.lines.clone());
        self.track_change(&new_text);
        if !self.readonly {
            self.dirty = new_text != self.original_text;
        }
        self.publish_shared(&new_text);
        self.lsp_changed(&new_text);
        self.last_sent_text = new_text;
        self.refresh_folds();
    }

    /// Replace the whole text as one undoable edit and do the bookkeeping.
    /// The cursor stays where it was (clamped).
    pub fn set_text_undoable(&mut self, text: &str) {
        if text == String::from(self.editor.lines.clone()) {
            return;
        }
        self.editor.capture_undo();
        self.editor.lines = Lines::from(text);
        clamp_cursor_to(&mut self.editor, text);
        self.commit_text_change();
    }

    fn row_chars(&self, r: usize) -> Vec<char> {
        self.editor
            .lines
            .get(edtui::RowIndex::new(r))
            .cloned()
            .unwrap_or_default()
    }

    fn set_row_chars(&mut self, r: usize, v: Vec<char>) {
        if let Some(x) = self.editor.lines.get_mut(edtui::RowIndex::new(r)) {
            *x = v;
        }
    }

    pub(super) fn indent_unit_now(&self) -> String {
        // `.editorconfig` overrides the detected indent.
        if let Some(unit) = self.p2.ec.indent_unit() {
            return unit;
        }
        let tab = if self.fold.tab_width == 0 {
            4
        } else {
            self.fold.tab_width
        };
        let width = self
            .indent_width_cache
            .map(|(_, w)| w)
            .unwrap_or_else(|| decorations::detect_indent_width(&self.editor.lines, tab));
        crate::indent::indent_unit(&self.editor.lines, width)
    }

    // -----------------------------------------------------------------
    // Insert mode: auto-indent, auto-pairs, block insert
    // -----------------------------------------------------------------

    /// One insert-mode key, before edtui sees it. True when handled here.
    pub(super) fn insert_hook(&mut self, key: &KeyEvent) -> bool {
        if key.code == KeyCode::Esc {
            self.x.auto_closers.clear();
            self.finish_block_insert();
            return false;
        }
        let modified = key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        if modified || self.readonly {
            return false;
        }
        if self.editor.lines.is_empty() {
            self.editor.lines.push(Vec::new());
        }
        let cur = self.editor.cursor;
        match key.code {
            KeyCode::Enter if self.x.auto_indent && !self.editor.is_single_line() => {
                let row = self.row_chars(cur.row);
                let unit = self.indent_unit_now();
                let (rows, (dr, col)) =
                    crate::indent::plan_enter(&row, cur.col, &unit, self.syntax_ext.as_deref());
                let mut it = rows.into_iter();
                if let Some(first) = it.next() {
                    self.set_row_chars(cur.row, first);
                }
                for (i, r) in it.enumerate() {
                    self.editor
                        .lines
                        .insert(edtui::RowIndex::new(cur.row + 1 + i), r);
                }
                self.editor.cursor = Index2::new(cur.row + dr, col);
                self.x.auto_closers.clear();
                true
            }
            KeyCode::Char(c) if self.x.auto_pairs => {
                let row = self.row_chars(cur.row);
                let col = cur.col.min(row.len());
                let prev = col.checked_sub(1).and_then(|i| row.get(i)).copied();
                let next = row.get(col).copied();
                let auto = self.x.auto_closers.contains(&Index2::new(cur.row, col));
                match pairs::on_char(c, prev, next, self.syntax_ext.as_deref(), auto) {
                    PairAction::StepOver => {
                        self.x
                            .auto_closers
                            .retain(|p| *p != Index2::new(cur.row, col));
                        self.editor.cursor.col = col + 1;
                        true
                    }
                    PairAction::Pair(o, cl) => {
                        let mut v = row;
                        v.insert(col, cl);
                        v.insert(col, o);
                        self.set_row_chars(cur.row, v);
                        self.shift_closers(cur.row, col, 2);
                        self.x.auto_closers.push(Index2::new(cur.row, col + 1));
                        self.editor.cursor.col = col + 1;
                        true
                    }
                    PairAction::Plain => {
                        self.shift_closers(cur.row, col, 1);
                        false
                    }
                }
            }
            KeyCode::Backspace if self.x.auto_pairs => {
                let row = self.row_chars(cur.row);
                let col = cur.col.min(row.len());
                if col == 0 {
                    self.x.auto_closers.clear();
                    return false;
                }
                let prev = row.get(col - 1).copied();
                let next = row.get(col).copied();
                if pairs::on_backspace(prev, next) {
                    let mut v = row;
                    v.drain(col - 1..=col);
                    self.set_row_chars(cur.row, v);
                    self.x
                        .auto_closers
                        .retain(|p| *p != Index2::new(cur.row, col));
                    self.shift_closers(cur.row, col, -2);
                    self.editor.cursor.col = col - 1;
                    return true;
                }
                self.shift_closers(cur.row, col, -1);
                false
            }
            KeyCode::Char(_) | KeyCode::Backspace => false,
            _ => {
                self.x.auto_closers.clear();
                false
            }
        }
    }

    fn shift_closers(&mut self, row: usize, from: usize, by: isize) {
        for p in &mut self.x.auto_closers {
            if p.row == row && p.col >= from {
                p.col = (p.col as isize + by).max(0) as usize;
            }
        }
    }

    /// `o` / `O` just opened a line: give it the auto-indent.
    pub(super) fn auto_indent_open_line(&mut self, below: bool) {
        if !self.x.auto_indent || self.editor.mode != EditorMode::Insert || self.readonly {
            return;
        }
        let r = self.editor.cursor.row;
        let reference = if below { r.checked_sub(1) } else { Some(r + 1) };
        let Some(reference) = reference.filter(|i| *i < self.editor.lines.len()) else {
            return;
        };
        let refrow = self.row_chars(reference);
        let unit = self.indent_unit_now();
        let ind =
            crate::indent::open_line_indent(&refrow, below, &unit, self.syntax_ext.as_deref());
        if ind.is_empty() {
            return;
        }
        let mut v: Vec<char> = ind.chars().collect();
        v.extend(self.row_chars(r));
        self.set_row_chars(r, v);
        self.editor.cursor = Index2::new(r, ind.chars().count());
    }

    // -----------------------------------------------------------------
    // Normal / visual commands
    // -----------------------------------------------------------------

    /// The span an operator target covers (`op` decides vim's special
    /// cases, as in edtui's `operator_span`).
    fn target_span(&mut self, op: Operator, target: OpTarget, count: usize) -> Option<ESpan> {
        match target {
            OpTarget::Edtui(t) => {
                edtui::actions::kludge::operator_span(&mut self.editor, op, t, count)
            }
            OpTarget::K { obj, around } => {
                textobj::span(&self.editor.lines, self.editor.cursor, obj, around, count)
            }
        }
    }

    pub(super) fn run_daily(&mut self, cmd: Command) {
        let mutating = !matches!(
            cmd,
            Command::SelectObject { .. }
                | Command::SelectK { .. }
                | Command::Mark(_)
                | Command::GotoMark { .. }
                | Command::MacroStart(_)
                | Command::MacroPlay { .. }
                | Command::DiagJump { .. }
                | Command::References
                | Command::Definition
                | Command::Declaration
                | Command::TypeDefinition
                | Command::FileUnderCursor
                | Command::UrlUnderCursor
        ) && !matches!(
            cmd,
            Command::KOperate {
                op: Operator::Yank,
                ..
            }
        );
        if mutating && self.readonly {
            return;
        }
        match cmd {
            Command::KOperate {
                op,
                obj,
                around,
                count,
            } => {
                let Some(span) =
                    textobj::span(&self.editor.lines, self.editor.cursor, obj, around, count)
                else {
                    return;
                };
                if op != Operator::Yank {
                    self.open_folds_touching(span.start.row, span.end.row);
                }
                self.editor.execute(Operate {
                    op,
                    target: Target::Span(span),
                    count: 1,
                });
            }
            Command::Comment { target, count } => {
                let rows = match target {
                    OpTarget::Edtui(Target::Lines) => {
                        let r = self.editor.cursor.row;
                        Some((
                            r,
                            (r + count.max(1) - 1).min(self.editor.lines.len().saturating_sub(1)),
                        ))
                    }
                    t => self
                        .target_span(Operator::Delete, t, count)
                        .map(|s| (s.start.row, s.end.row)),
                };
                if let Some((a, b)) = rows {
                    self.comment_rows(a, b);
                }
            }
            Command::CommentVisual => {
                let Some(sel) = self.editor.selection.take() else {
                    return;
                };
                self.editor.mode = EditorMode::Normal;
                self.comment_rows(sel.start().row, sel.end().row);
            }
            Command::Reindent { target, count } => {
                if let Some((a, b)) = self.op_rows(target, count) {
                    self.reindent_rows(a, b);
                }
            }
            Command::Format { target, count } => {
                if let Some((a, b)) = self.op_rows(target, count) {
                    self.format_rows(a, b);
                }
            }
            Command::ReindentVisual | Command::FormatVisual => {
                let Some(sel) = self.editor.selection.take() else {
                    return;
                };
                self.editor.mode = EditorMode::Normal;
                let (a, b) = (sel.start().row, sel.end().row);
                if matches!(cmd, Command::ReindentVisual) {
                    self.reindent_rows(a, b);
                } else {
                    self.format_rows(a, b);
                }
            }
            Command::SurroundAdd {
                target,
                count,
                with,
            } => {
                let span = match target {
                    OpTarget::Edtui(Target::Lines) => {
                        let r = self.editor.cursor.row;
                        let len = self.line_len(r);
                        (len > 0).then(|| ESpan {
                            start: Index2::new(r, 0),
                            end: Index2::new(r, len),
                            linewise: true,
                            empty: false,
                        })
                    }
                    t => self.target_span(Operator::Yank, t, count),
                };
                let Some(span) = span.filter(|s| !s.empty) else {
                    return;
                };
                self.open_folds_touching(span.start.row, span.end.row);
                self.editor.capture_undo();
                let at = surround::add(&mut self.editor.lines, &span, &with);
                self.editor.cursor = at;
            }
            Command::SurroundVisual(with) => {
                let Some(sel) = self.editor.selection.take() else {
                    return;
                };
                self.editor.mode = EditorMode::Normal;
                let (s, e) = (sel.start(), sel.end());
                let span = ESpan {
                    start: s,
                    end: Index2::new(e.row, e.col.min(self.line_len(e.row).saturating_sub(1))),
                    linewise: sel.line_mode,
                    empty: false,
                };
                self.editor.capture_undo();
                let at = surround::add(&mut self.editor.lines, &span, &with);
                self.editor.cursor = at;
            }
            Command::SurroundDelete(ch) => self.surround_change(ch, None),
            Command::SurroundChange { old, new } => self.surround_change(old, Some(new)),
            Command::SelectObject { object, around } => {
                self.editor
                    .execute(edtui::actions::kludge::SelectObject { object, around });
            }
            Command::SelectK { obj, around } => {
                let Some(span) =
                    textobj::span(&self.editor.lines, self.editor.cursor, obj, around, 1)
                else {
                    return;
                };
                if span.empty {
                    return;
                }
                let end = Index2::new(
                    span.end.row,
                    span.end
                        .col
                        .min(self.line_len(span.end.row).saturating_sub(1)),
                );
                let mut sel = edtui::Selection::new(span.start, end);
                if span.linewise {
                    sel = sel.line_mode();
                }
                self.editor.selection = Some(sel);
                self.editor.cursor = end;
                self.editor.mode = EditorMode::Visual;
            }
            Command::Mark(c) => {
                let p = self.editor.cursor;
                if c.is_ascii_lowercase() {
                    self.x.marks.set(c, p);
                } else {
                    self.x.mark_requests.push(MarkRequest::Set {
                        mark: c,
                        row: p.row,
                        col: p.col,
                    });
                }
            }
            Command::GotoMark { mark, exact } => self.goto_mark(mark, exact),
            Command::MacroStart(r) => {
                self.x.macro_rec.start(r);
            }
            Command::MacroPlay { reg, count } => self.play_macro(reg, count),
            Command::DiagJump { next } => self.diag_jump(next),
            Command::References => self.request_references(),
            Command::Definition => self.request_goto(Goto::Definition),
            Command::Declaration => self.request_goto(Goto::Declaration),
            Command::TypeDefinition => self.request_goto(Goto::TypeDefinition),
            Command::FileUnderCursor => {
                let row = self.row_chars(self.editor.cursor.row);
                match goto::file_target(&row, self.editor.cursor.col) {
                    Some(t) => self.x.host_request = Some(HostRequest::OpenFile(t)),
                    None => self.set_status_info("gf: no file name under the cursor"),
                }
            }
            Command::UrlUnderCursor => {
                let row = self.row_chars(self.editor.cursor.row);
                match goto::url_at(&row, self.editor.cursor.col) {
                    Some(u) => self.x.host_request = Some(HostRequest::OpenUrl(u)),
                    None => self.set_status_info("gx: no URL under the cursor"),
                }
            }
            Command::Case {
                case,
                target,
                count,
            } => {
                let span = match target {
                    OpTarget::Edtui(Target::Lines) => {
                        let r = self.editor.cursor.row;
                        let end =
                            (r + count.max(1) - 1).min(self.editor.lines.len().saturating_sub(1));
                        Some(ESpan {
                            start: Index2::new(r, 0),
                            end: Index2::new(end, self.line_len(end)),
                            linewise: true,
                            empty: false,
                        })
                    }
                    t => self.target_span(Operator::Yank, t, count),
                };
                if let Some(span) = span.filter(|s| !s.empty) {
                    let col = self.editor.cursor.col;
                    self.recase(&span, case);
                    self.editor.cursor = if span.linewise {
                        Index2::new(
                            span.start.row,
                            col.min(self.line_len(span.start.row).saturating_sub(1)),
                        )
                    } else {
                        span.start
                    };
                }
            }
            Command::CaseVisual(case) => {
                let Some(sel) = self.editor.selection.take() else {
                    return;
                };
                self.editor.mode = EditorMode::Normal;
                let (s, e) = (sel.start(), sel.end());
                let span = ESpan {
                    start: if sel.line_mode {
                        Index2::new(s.row, 0)
                    } else {
                        s
                    },
                    end: if sel.line_mode {
                        Index2::new(e.row, self.line_len(e.row))
                    } else {
                        e
                    },
                    linewise: sel.line_mode,
                    empty: false,
                };
                self.recase(&span, case);
                self.editor.cursor = Index2::new(
                    s.row,
                    if sel.line_mode {
                        0
                    } else {
                        s.col.min(self.line_len(s.row).saturating_sub(1))
                    },
                );
            }
            _ => {}
        }
    }

    /// Change the case of every char `span` covers (its end inclusive;
    /// linewise: whole rows), as one undo step. Nothing happens (and no
    /// undo step is taken) when no char changes.
    fn recase(&mut self, span: &ESpan, case: Case) {
        let (a, b) = (span.start.row, span.end.row);
        self.open_folds_touching(a, b);
        let mut rows: Vec<(usize, Vec<char>)> = Vec::new();
        for r in a..=b.min(self.editor.lines.len().saturating_sub(1)) {
            let old = self.row_chars(r);
            let from = if span.linewise || r > a {
                0
            } else {
                span.start.col
            };
            let to = if span.linewise || r < b {
                old.len()
            } else {
                (span.end.col + 1).min(old.len())
            };
            let mut new = old.clone();
            for c in new.iter_mut().take(to).skip(from) {
                *c = case.apply(*c);
            }
            if new != old {
                rows.push((r, new));
            }
        }
        if rows.is_empty() {
            return;
        }
        self.editor.capture_undo();
        for (r, v) in rows {
            self.set_row_chars(r, v);
        }
    }

    /// `gf` / `gx`: what the host should open, once.
    pub fn take_host_request(&mut self) -> Option<HostRequest> {
        self.x.host_request.take()
    }

    /// A go-to request (`gd` `gD` `gy`, `<leader> r d` / `r t` / `r i`) at
    /// the cursor. With no LSP for the buffer, or a server that is not
    /// running, the answer says so on the next
    /// [`Buffer::poll_lsp_requests`] (the host can then look elsewhere);
    /// the status line says it at once.
    pub fn request_goto(&mut self, kind: Goto) {
        let word = self.word_under_cursor();
        let label = kind.label();
        let (row, col) = self.lsp_position_at_cursor();
        let failed = self.lsp.as_ref().map(|d| d.server_failure());
        let why = match failed {
            None => Some("no language server for this file".to_string()),
            Some(Some(why)) => Some(format!("no language server: {why}")),
            Some(None) => None,
        };
        if let Some(why) = why {
            self.set_status_info(&format!("{label}: {why}"));
            self.x.goto_ready = Some(LspAnswer::Goto {
                kind,
                word,
                result: GotoResult::Nothing(why),
            });
            return;
        }
        if let Some(doc) = self.lsp.as_mut() {
            doc.request_goto(kind, row, col);
        }
        self.x.goto_word = word;
        self.set_status_info(&format!("{label}..."));
    }

    /// The rows an operator's target covers (a doubled operator: the
    /// cursor's line and `count - 1` more).
    fn op_rows(&mut self, target: OpTarget, count: usize) -> Option<(usize, usize)> {
        match target {
            OpTarget::Edtui(Target::Lines) => {
                let r = self.editor.cursor.row;
                Some((
                    r,
                    (r + count.max(1) - 1).min(self.editor.lines.len().saturating_sub(1)),
                ))
            }
            t => self
                .target_span(Operator::Delete, t, count)
                .map(|s| (s.start.row, s.end.row)),
        }
    }

    fn comment_rows(&mut self, a: usize, b: usize) {
        // The grammar the render resolved; before a first render, the
        // same resolution `refresh_syntax` runs (extension, whole file
        // name, first line), so `Dockerfile` / `Makefile` work at once.
        let scope = self
            .syntax_cache
            .syntax()
            .or_else(|| {
                self.syntax_ext
                    .as_deref()
                    .and_then(crate::syntax::syntax_for_ext)
                    .or_else(|| {
                        let first: String = self.row_chars(0).iter().collect();
                        crate::syntax::syntax_for(&self.path, &first)
                    })
            })
            .map(|s| s.scope.to_string());
        let style = comment::style_for(scope.as_deref(), self.syntax_ext.as_deref())
            .or_else(|| comment::style_for_path(None, &self.path));
        let Some(style) = style else {
            let name = self.path.file_name().map_or_else(
                || self.path.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            );
            self.set_status_info(&format!("no comment syntax for {name}"));
            return;
        };
        let b = b.min(self.editor.lines.len().saturating_sub(1));
        let mut rows: Vec<String> = (a..=b)
            .map(|r| self.row_chars(r).iter().collect())
            .collect();
        if !comment::toggle(&mut rows, style) {
            return;
        }
        self.open_folds_touching(a, b);
        self.editor.capture_undo();
        for (i, r) in rows.into_iter().enumerate() {
            self.set_row_chars(a + i, r.chars().collect());
        }
        let first = first_non_blank(&self.row_chars(a));
        self.editor.cursor = Index2::new(a, first);
    }

    fn surround_change(&mut self, old: char, new: Option<Wrap>) {
        let cur = self.editor.cursor;
        let found: Option<(Index2, usize, Index2, usize, bool)> = if old == 't' {
            textobj::enclosing_element(&self.editor.lines, cur).map(|(e, _)| {
                let o = textobj::flat_pos(&self.editor.lines, e.o0);
                let c = textobj::flat_pos(&self.editor.lines, e.c0);
                (o, e.o1 - e.o0 + 1, c, e.c1 - e.c0 + 1, false)
            })
        } else if let Some((open, close)) = surround::bracket_pair(old) {
            edtui::actions::kludge::text_object_span(
                &self.editor,
                TextObject::Block { open, close },
                true,
                1,
            )
            .map(|s| (s.start, 1, s.end, 1, surround::is_opening(old)))
        } else {
            surround::quote_positions(&self.editor.lines, cur, old)
                .map(|(o, c)| (o, 1, c, 1, false))
        };
        let Some((o, ol, c, cl, trim)) = found else {
            self.set_status_info("no surrounding pair here");
            return;
        };
        self.open_folds_touching(o.row, c.row);
        self.editor.capture_undo();
        match new {
            None => surround::delete_pair(&mut self.editor.lines, o, ol, c, cl, trim),
            Some(w) => surround::replace_pair(&mut self.editor.lines, o, ol, c, cl, trim, &w),
        }
        let len = self.line_len(o.row);
        self.editor.cursor = Index2::new(o.row, o.col.min(len.saturating_sub(1)));
    }

    fn goto_mark(&mut self, mark: char, exact: bool) {
        let target = match mark {
            '\'' | '`' => self.x.last_jump_from,
            c if c.is_ascii_lowercase() => self.x.marks.get(c),
            c => {
                self.x
                    .mark_requests
                    .push(MarkRequest::Jump { mark: c, exact });
                return;
            }
        };
        let Some(p) = target else {
            self.status = Some((format!("mark `{mark}` not set"), StatusKind::Error));
            return;
        };
        let from = self.editor.cursor;
        let col = if exact {
            p.col
        } else {
            first_non_blank(&self.row_chars(p.row.min(self.editor.lines.len().saturating_sub(1))))
        };
        self.jump_to(p.row, col);
        self.note_jump(from);
    }

    /// `q` while recording: save the keys into the register.
    pub(super) fn stop_macro(&mut self) {
        if let Some((r, keys)) = self.x.macro_rec.stop() {
            let n = keys.len();
            self.x.registers.set_macro(r, keys);
            self.set_status_info(&format!("recorded @{r} ({n} keys)"));
        }
    }

    fn play_macro(&mut self, reg: char, count: usize) {
        if self.x.macro_playing {
            return;
        }
        let Some((r, keys)) = self.x.registers.macro_keys(reg) else {
            self.status = Some((format!("no macro in @{reg}"), StatusKind::Error));
            return;
        };
        self.x.registers.played(r);
        self.x.macro_playing = true;
        for _ in 0..count.max(1) {
            for k in &keys {
                let _ = self.handle_event(&Event::Key(*k));
            }
        }
        self.x.macro_playing = false;
    }

    fn diag_jump(&mut self, next: bool) {
        let Some(doc) = self.lsp.as_ref() else {
            self.set_status_info("no diagnostics (no LSP for this buffer)");
            return;
        };
        let mut pos: Vec<(Index2, String)> = doc
            .diagnostics()
            .iter()
            .map(|d| {
                let r = d.range.start.line as usize;
                let c = utf16_col_to_char(&self.editor.lines, r, d.range.start.character);
                (Index2::new(r, c), d.message.clone())
            })
            .collect();
        if pos.is_empty() {
            self.set_status_info("no diagnostics");
            return;
        }
        pos.sort_by_key(|p| (p.0.row, p.0.col));
        let cur = self.editor.cursor;
        let pick = if next {
            pos.iter().find(|(p, _)| *p > cur).or(pos.first())
        } else {
            pos.iter().rev().find(|(p, _)| *p < cur).or(pos.last())
        };
        let Some((p, msg)) = pick.cloned() else {
            return;
        };
        let from = self.editor.cursor;
        self.jump_to(p.row, p.col);
        if self.editor.cursor != from {
            self.note_jump(from);
        }
        let first = msg.lines().next().unwrap_or("").to_string();
        self.status = Some((first, StatusKind::Info));
    }

    // -----------------------------------------------------------------
    // Visual block
    // -----------------------------------------------------------------

    /// `<leader> v`: start visual block mode at the cursor (normal mode
    /// only).
    pub fn start_block(&mut self) {
        if !self.is_normal_mode() {
            return;
        }
        self.x.block = Some(Block {
            anchor: self.editor.cursor,
            to_eol: false,
        });
        self.editor.selection = None;
        self.editor.mode = EditorMode::Visual;
    }

    /// Block mode's own keys. True when handled.
    pub(super) fn block_key(&mut self, key: &KeyEvent) -> bool {
        let Some(b) = self.x.block else { return false };
        if self.editor.mode != EditorMode::Visual {
            self.x.block = None;
            return false;
        }
        if self.keys.vim.is_pending() {
            return false;
        }
        let rect = b.rect(self.editor.cursor);
        match (key.code, plain_char(key)) {
            (KeyCode::Esc, _) => {
                self.x.block = None;
                self.editor.mode = EditorMode::Normal;
            }
            (_, Some('$')) => {
                self.x.block = Some(Block { to_eol: true, ..b });
                let r = self.editor.cursor.row;
                self.editor.cursor.col = self.line_len(r).saturating_sub(1);
            }
            (_, Some('o')) => {
                let c = self.editor.cursor;
                self.x.block = Some(Block { anchor: c, ..b });
                self.editor.cursor = b.anchor;
            }
            (_, Some(c @ ('d' | 'x' | 'y'))) => {
                if c != 'y' && self.readonly {
                    return true;
                }
                let text = if c == 'y' {
                    block::yank(&self.editor.lines, rect)
                } else {
                    self.open_folds_touching(rect.top, rect.bottom);
                    self.editor.capture_undo();
                    block::delete(&mut self.editor.lines, rect)
                };
                let reg = self.keys.vim.take_register();
                self.x.registers.set(reg, text, c == 'y');
                self.x.block = None;
                self.editor.mode = EditorMode::Normal;
                let len = self.line_len(rect.top);
                self.editor.cursor = Index2::new(rect.top, rect.left.min(len.saturating_sub(1)));
            }
            (_, Some(c @ ('I' | 'A' | 'c'))) => {
                if self.readonly {
                    return true;
                }
                self.open_folds_touching(rect.top, rect.bottom);
                self.editor.capture_undo();
                if c == 'c' {
                    let text = block::delete(&mut self.editor.lines, rect);
                    self.x.registers.set(None, text, false);
                }
                let (col, pad, start) = match c {
                    'A' if b.to_eol => {
                        let len = self.line_len(rect.top);
                        (usize::MAX, false, Index2::new(rect.top, len))
                    }
                    'A' => {
                        let at = rect.right + 1;
                        let mut v = self.row_chars(rect.top);
                        if v.len() < at {
                            v.resize(at, ' ');
                            self.set_row_chars(rect.top, v);
                        }
                        (at, true, Index2::new(rect.top, at))
                    }
                    _ => (
                        rect.left,
                        false,
                        Index2::new(rect.top, rect.left.min(self.line_len(rect.top))),
                    ),
                };
                self.x.block_insert = Some(BlockInsert {
                    top: rect.top,
                    bottom: rect.bottom,
                    col,
                    start,
                    pad,
                });
                self.x.block = None;
                self.editor.selection = None;
                self.editor.cursor = start;
                // Directly, not via `SwitchMode`: the snapshot above is the
                // one undo step for the whole block edit.
                self.editor.mode = EditorMode::Insert;
            }
            _ => return false,
        }
        // Block edits bypass `handle_event_inner`'s bookkeeping.
        self.commit_if_changed();
        true
    }

    fn commit_if_changed(&mut self) {
        let now = String::from(self.editor.lines.clone());
        if now != self.last_sent_text {
            self.commit_text_change();
        }
    }

    /// `Esc` ending a block insert: copy what was typed on the top row to
    /// the other rows.
    fn finish_block_insert(&mut self) {
        let Some(bi) = self.x.block_insert.take() else {
            return;
        };
        let cur = self.editor.cursor;
        if cur.row != bi.start.row || cur.col < bi.start.col {
            return;
        }
        let row = self.row_chars(bi.start.row);
        let typed: String = row[bi.start.col.min(row.len())..cur.col.min(row.len())]
            .iter()
            .collect();
        if typed.is_empty() || typed.contains('\n') {
            return;
        }
        block::insert(
            &mut self.editor.lines,
            bi.top..=bi.bottom,
            bi.top,
            bi.col,
            &typed,
            bi.pad,
        );
    }

    // -----------------------------------------------------------------
    // `:s`
    // -----------------------------------------------------------------

    /// `:` from visual mode: remember the rows, back to normal, prefill
    /// `:'<,'>`.
    pub(super) fn visual_to_command(&mut self) {
        let rows = match (self.x.block, self.editor.selection.as_ref()) {
            (Some(b), _) => {
                let r = b.rect(self.editor.cursor);
                Some((r.top, r.bottom))
            }
            (None, Some(sel)) => Some((sel.start().row, sel.end().row)),
            (None, None) => None,
        };
        self.x.last_visual = rows;
        self.x.block = None;
        self.editor.selection = None;
        self.editor.mode = EditorMode::Normal;
        self.command = Some(":'<,'>".into());
    }

    /// Run `rest` (an ex command without `:`) as `:s` if it is one.
    pub(super) fn try_substitute(&mut self, rest: &str) -> bool {
        let last_search = self.editor.search_pattern();
        let ctx = substitute::Ctx {
            cursor_row: self.editor.cursor.row,
            last_row: self.editor.lines.len().saturating_sub(1),
            visual: self.x.last_visual,
            last_search: &last_search,
        };
        let s = match substitute::parse(rest, &ctx) {
            Ok(Some(s)) => s,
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
        let rows: Vec<String> = String::from(self.editor.lines.clone())
            .split('\n')
            .map(String::from)
            .collect();
        let hits = substitute::hits(&s, &rows);
        if hits.is_empty() {
            self.status = Some((
                format!("pattern not found: {}", s.regex.as_str()),
                StatusKind::Error,
            ));
            return true;
        }
        if s.confirm {
            let n = hits.len();
            self.x.subst = Some(SubstConfirm {
                rows,
                accepted: vec![false; n],
                hits,
                idx: 0,
            });
            self.subst_prompt();
            return true;
        }
        self.apply_subst(&rows, &hits);
        true
    }

    pub(super) fn apply_subst(&mut self, rows: &[String], hits: &[Hit]) {
        let new_rows = substitute::apply(rows, hits);
        let mut lines_hit: Vec<usize> = hits.iter().map(|h| h.row).collect();
        lines_hit.dedup();
        let (first, last) = (hits[0].row, hits[hits.len() - 1].row);
        self.open_folds_touching(first, last);
        self.editor.capture_undo();
        let text = new_rows.join("\n");
        self.editor.lines = Lines::from(text.as_str());
        // The last substituted line, first non-blank (vim) - shifted by
        // any line breaks a replacement added above it.
        let added: usize = hits.iter().map(|h| h.with.matches('\n').count()).sum();
        let r = (last + added).min(self.editor.lines.len().saturating_sub(1));
        let c = first_non_blank(&self.row_chars(r));
        self.editor.cursor = Index2::new(r, c);
        self.commit_text_change();
        self.status = Some((
            format!(
                "{} substitution{} on {} line{}",
                hits.len(),
                if hits.len() == 1 { "" } else { "s" },
                lines_hit.len(),
                if lines_hit.len() == 1 { "" } else { "s" }
            ),
            StatusKind::Info,
        ));
    }

    fn subst_prompt(&mut self) {
        let Some(sc) = self.x.subst.as_ref() else {
            return;
        };
        let Some(h) = sc.hits.get(sc.idx) else { return };
        let row = &sc.rows[h.row];
        let col = row[..h.start].chars().count();
        let with = h.with.replace('\n', "^M");
        let msg = format!("replace with {with} (y/n/a/q/l)?");
        let r = h.row;
        self.jump_to(r, col);
        self.status = Some((msg, StatusKind::Info));
    }

    pub(super) fn subst_confirm_key(&mut self, key: &KeyEvent) {
        let Some(mut sc) = self.x.subst.take() else {
            return;
        };
        let mut done = false;
        match (key.code, plain_char(key)) {
            (_, Some('y')) => {
                sc.accepted[sc.idx] = true;
                sc.idx += 1;
            }
            (_, Some('n')) => sc.idx += 1,
            (_, Some('a')) => {
                for a in &mut sc.accepted[sc.idx..] {
                    *a = true;
                }
                done = true;
            }
            (_, Some('l')) => {
                sc.accepted[sc.idx] = true;
                done = true;
            }
            (KeyCode::Esc, _) | (_, Some('q')) => done = true,
            _ => {
                self.x.subst = Some(sc);
                self.subst_prompt();
                return;
            }
        }
        if !done && sc.idx < sc.hits.len() {
            self.x.subst = Some(sc);
            self.subst_prompt();
            return;
        }
        let hits: Vec<Hit> = sc
            .hits
            .iter()
            .zip(&sc.accepted)
            .filter(|(_, a)| **a)
            .map(|(h, _)| h.clone())
            .collect();
        if hits.is_empty() {
            self.set_status_info("no substitutions");
            return;
        }
        self.apply_subst(&sc.rows, &hits);
    }

    /// Highlights only block mode and `:s///c` add: the rectangle, the
    /// match being asked about.
    pub(super) fn daily_highlights(&self) -> Vec<Highlight> {
        let mut out = Vec::new();
        let style = Style::default().add_modifier(Modifier::REVERSED);
        if let Some(b) = self.x.block
            && self.editor.mode == EditorMode::Visual
        {
            let r = b.rect(self.editor.cursor);
            for row in r.top..=r.bottom.min(self.editor.lines.len().saturating_sub(1)) {
                let len = self.line_len(row);
                if len == 0 || r.left >= len {
                    continue;
                }
                let right = r.right.min(len - 1);
                out.push(Highlight::new(
                    Index2::new(row, r.left),
                    Index2::new(row, right),
                    style,
                ));
            }
        }
        if let Some(sc) = self.x.subst.as_ref()
            && let Some(h) = sc.hits.get(sc.idx)
            && h.end > h.start
        {
            let row = &sc.rows[h.row];
            let a = row[..h.start].chars().count();
            let b = row[..h.end].chars().count();
            out.push(Highlight::new(
                Index2::new(h.row, a),
                Index2::new(h.row, b - 1),
                Style::default().fg(Color::Black).bg(Color::LightYellow),
            ));
        }
        out
    }

    // -----------------------------------------------------------------
    // LSP: rename, references, formatting, symbols
    // -----------------------------------------------------------------

    /// The identifier under (or right after) the cursor, for the rename
    /// prompt and the workspace-symbol query.
    #[must_use]
    pub fn word_under_cursor(&self) -> String {
        let row = self.row_chars(self.editor.cursor.row);
        let is_w = |c: char| c.is_alphanumeric() || c == '_';
        let col = self.editor.cursor.col.min(row.len());
        let Some(at) = (col..row.len()).find(|&i| is_w(row[i])) else {
            return String::new();
        };
        let mut s = at;
        while s > 0 && is_w(row[s - 1]) {
            s -= 1;
        }
        let mut e = at;
        while e < row.len() && is_w(row[e]) {
            e += 1;
        }
        row[s..e].iter().collect()
    }

    fn need_lsp(&mut self) -> bool {
        if self.lsp.is_none() {
            self.set_status_info("no LSP for this buffer");
            return false;
        }
        true
    }

    /// `textDocument/rename` at the cursor.
    pub fn request_rename(&mut self, new_name: &str) {
        if !self.need_lsp() {
            return;
        }
        let (row, col) = self.lsp_position_at_cursor();
        if let Some(doc) = self.lsp.as_mut() {
            doc.request_rename(row, col, new_name.to_string());
        }
        self.set_status_info("rename...");
    }

    /// `textDocument/references` at the cursor.
    pub fn request_references(&mut self) {
        if !self.need_lsp() {
            return;
        }
        let (row, col) = self.lsp_position_at_cursor();
        if let Some(doc) = self.lsp.as_mut() {
            doc.request_references(row, col);
        }
        self.set_status_info("references...");
    }

    /// `textDocument/formatting` for the whole buffer.
    pub fn request_format(&mut self) {
        self.request_format_inner(false);
    }

    fn request_format_inner(&mut self, resave: bool) {
        if !self.need_lsp() {
            return;
        }
        let unit = self.indent_unit_now();
        let spaces = unit != "\t";
        let size = if spaces { unit.len() as u32 } else { 4 };
        if let Some(doc) = self.lsp.as_mut() {
            doc.request_formatting(size, spaces);
        }
        self.x.formatting = Some((self.text_rev, resave));
        if !resave {
            self.set_status_info("formatting...");
        }
    }

    /// `textDocument/documentSymbol`.
    pub fn request_document_symbols(&mut self) {
        if !self.need_lsp() {
            return;
        }
        if let Some(doc) = self.lsp.as_mut() {
            doc.request_document_symbols();
        }
        self.set_status_info("symbols...");
    }

    /// `workspace/symbol` for `query`.
    pub fn request_workspace_symbols(&mut self, query: &str) {
        if !self.need_lsp() {
            return;
        }
        if let Some(doc) = self.lsp.as_mut() {
            doc.request_workspace_symbols(query.to_string());
        }
        self.set_status_info("workspace symbols...");
    }

    /// After a successful `:w`: ask for formatting when format-on-save is
    /// on (the answer writes the file again).
    pub(super) fn after_save(&mut self) {
        if self.x.resaving || !self.x.format_on_save || self.lsp.is_none() {
            return;
        }
        self.request_format_inner(true);
    }

    fn reply<T>(&mut self, what: &str, r: LspReply<T>) -> Option<T> {
        match r {
            LspReply::Ok(v) => Some(v),
            LspReply::Unsupported(cap) => {
                self.status = Some((format!("LSP: this server has no {cap}"), StatusKind::Info));
                None
            }
            LspReply::Failed(e) => {
                let first = e.lines().next().unwrap_or("").to_string();
                self.status = Some((format!("{what} failed: {first}"), StatusKind::Error));
                None
            }
            LspReply::NoServer(why) => {
                self.status = Some((
                    format!("{what}: no language server: {why}"),
                    StatusKind::Error,
                ));
                None
            }
        }
    }

    /// A go-to reply as the host sees it; the status line says what
    /// happened until the host (maybe after its own lookup) says more.
    fn goto_answer(&mut self, kind: Goto, r: LspReply<Vec<Location>>) -> LspAnswer {
        let word = std::mem::take(&mut self.x.goto_word);
        let label = kind.label();
        let result = match r {
            LspReply::Ok(locs) if !locs.is_empty() => GotoResult::Found(locs),
            LspReply::Ok(_) => GotoResult::Nothing("the server had none".into()),
            LspReply::Unsupported(cap) => GotoResult::Nothing(format!("the server has no {cap}")),
            LspReply::Failed(e) => GotoResult::Nothing(format!(
                "{label}: {}",
                e.lines().next().unwrap_or("").trim()
            )),
            LspReply::NoServer(why) => GotoResult::Nothing(format!("no language server: {why}")),
        };
        match &result {
            GotoResult::Found(_) => self.status = None,
            GotoResult::Nothing(why) if word.is_empty() => {
                self.set_status_info(&format!("no {label} here: {why}"));
            }
            GotoResult::Nothing(why) => {
                self.set_status_info(&format!("no {label} for `{word}`: {why}"));
            }
        }
        LspAnswer::Goto { kind, word, result }
    }

    /// Drain this buffer's rename / references / formatting / symbol /
    /// go-to answers. Formatting is applied here; the rest is returned
    /// for the host. Call from `Tab::poll`.
    pub fn poll_lsp_requests(&mut self) -> Vec<LspAnswer> {
        let mut out = Vec::new();
        if let Some(a) = self.x.goto_ready.take() {
            out.push(a);
        }
        if let Some((kind, r)) = self.lsp.as_mut().and_then(LspDoc::poll_goto) {
            let a = self.goto_answer(kind, r);
            out.push(a);
        }
        let Some(doc) = self.lsp.as_mut() else {
            return out;
        };
        let rename = doc.poll_rename();
        let refs = doc.poll_references();
        let fmt = doc.poll_formatting();
        let dsym = doc.poll_document_symbols();
        let wsym = doc.poll_workspace_symbols();
        if let Some(r) = rename
            && let Some(edit) = self.reply("rename", r)
        {
            match edit {
                Some(e) => {
                    self.status = None;
                    out.push(LspAnswer::Rename(e));
                }
                None => self.set_status_info("rename: nothing to rename here"),
            }
        }
        if let Some(r) = refs
            && let Some(locs) = self.reply("references", r)
        {
            if locs.is_empty() {
                self.set_status_info("no references");
            } else {
                self.status = None;
                out.push(LspAnswer::References(locs));
            }
        }
        if let Some(r) = dsym
            && let Some(items) = self.reply("document symbols", r)
        {
            self.status = None;
            out.push(LspAnswer::Symbols {
                workspace: false,
                items,
            });
        }
        if let Some(r) = wsym
            && let Some(items) = self.reply("workspace symbols", r)
        {
            self.status = None;
            out.push(LspAnswer::Symbols {
                workspace: true,
                items,
            });
        }
        if let Some(r) = fmt {
            let asked = self.x.formatting.take();
            if let Some(edits) = self.reply("formatting", r) {
                self.apply_formatting(&edits, asked);
            }
        }
        out
    }

    fn apply_formatting(&mut self, lsp_edits: &[lsp_types::TextEdit], asked: Option<(u64, bool)>) {
        let (rev, resave) = asked.unwrap_or((self.text_rev, false));
        if rev != self.text_rev {
            // Typed since the request: the edits are for a stale text.
            self.set_status_info("formatting skipped: the buffer changed");
            return;
        }
        let text = String::from(self.editor.lines.clone());
        let new = edits::apply(&text, &edits::from_lsp(&text, lsp_edits));
        if new == text {
            if !resave {
                self.set_status_info("formatted: no changes");
            }
            return;
        }
        self.set_text_undoable(&new);
        if resave {
            self.x.resaving = true;
            self.save();
            self.x.resaving = false;
            self.set_status_info(&format!("\"{}\" formatted + written", self.path.display()));
        } else {
            self.set_status_info("formatted");
        }
    }

    /// Apply char-addressed edits to this buffer as one undo step (a
    /// rename or project replace landing in an open file). Returns how
    /// many edits went in.
    pub fn apply_char_edits(&mut self, e: &[edits::CharEdit]) -> usize {
        if e.is_empty() || self.readonly {
            return 0;
        }
        let text = String::from(self.editor.lines.clone());
        let new = edits::apply(&text, e);
        self.set_text_undoable(&new);
        e.len()
    }

    /// Apply LSP edits computed against this buffer's text (UTF-16).
    pub fn apply_lsp_edits(&mut self, e: &[lsp_types::TextEdit]) -> usize {
        let text = String::from(self.editor.lines.clone());
        let ce = edits::from_lsp(&text, e);
        self.apply_char_edits(&ce)
    }

    /// Whether the kludge-side object `obj` exists at the cursor (tests).
    #[must_use]
    pub fn has_object(&self, obj: KObject, around: bool) -> bool {
        textobj::span(&self.editor.lines, self.editor.cursor, obj, around, 1).is_some()
    }
}
