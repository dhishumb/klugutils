use std::{
    fs,
    path::{Path, PathBuf},
};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use edtui::{
    EditorEventHandler, EditorMode, EditorState, EditorTheme, EditorView, Highlight, Index2, Lines,
};
use lsp_types::{
    CompletionItem, CompletionItemKind, CompletionTextEdit, Diagnostic, DiagnosticSeverity, Hover,
    HoverContents, MarkedString,
};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Position as ScreenPosition, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap},
};

use crate::decorations::{self, IndentWidth, RenderOpts, ScreenMap};
use crate::folds::{FoldSource, FoldView};
use crate::rowedit::{Change, ChangeLog, RowEdit};
use crate::shared::SharedDocs;
use crate::vim::{Command, KeyState, Outcome, normalize, plain_char};

#[path = "daily.rs"]
mod daily;
pub use daily::{GotoResult, HostRequest, LspAnswer};
#[path = "pass2.rs"]
mod pass2;
pub use pass2::{BufferOpts, InlayRow, OpenOpts};
#[path = "disk.rs"]
mod disk;
pub use disk::DiskChange;
#[cfg(test)]
#[path = "disk_tests.rs"]
mod disk_tests;
use kludge_lsp::LspDoc;
use kludge_tab_api::TabAction;

/// One open file in the kludge editor — an edtui buffer plus the bookkeeping
/// needed to drive vim ex-commands, dirty tracking, and LSP diagnostics.
pub struct Buffer {
    pub editor: EditorState,
    pub handler: EditorEventHandler,
    pub path: PathBuf,
    pub original_text: String,
    pub last_sent_text: String,
    pub dirty: bool,
    pub command: Option<String>,
    pub z_pending: bool,
    pub status: Option<(String, StatusKind)>,
    pub syntax_ext: Option<String>,
    pub lsp: Option<LspDoc>,
    /// Read-only buffer (e.g. Git diff/show output). Mutating keys and `:w`
    /// are dropped; `path` is treated as a label, not a write target.
    pub readonly: bool,
    /// Cached git branch (or short detached-HEAD sha) for the file's repo.
    /// Computed lazily on open / replace; surfaced in the modeline.
    pub git_branch: Option<String>,
    /// LSP completion popup (insert mode). Populated when a completion
    /// response arrives; cleared on accept / dismiss.
    pub completion: Option<CompletionUi>,
    /// LSP hover popup (normal mode, `K`). Populated when a hover response
    /// arrives; cleared on the next keystroke.
    pub hover: Option<HoverUi>,
    /// LSP signature-help popup (insert mode, after `(` or `,`). Cleared
    /// on `)` / Esc / cursor leaving the call expression.
    pub signature_help: Option<SignatureHelpUi>,
    /// LSP code-actions popup (normal mode, `<leader> a`). Same UX as
    /// completion: Up/Down navigate, Enter applies, Esc dismisses.
    pub code_actions: Option<CodeActionUi>,
    /// "Host-persisted" mode — `:w` / `:wq` / `ZZ` skip the built-in
    /// file-write path and either no-op (for `:w`) or emit
    /// `EditOutcome::Quit { force: false }` (for `:wq` / `ZZ`).
    /// The host tab is responsible for reading the buffer text via
    /// [`Buffer::text`] and persisting it through its own backend
    /// (a database, network, …). Used by the Notes tab so editing
    /// markdown notes doesn't leak `.md` files to disk.
    pub host_persistence: bool,
    /// 1-based line numbers in this file that have a DAP breakpoint
    /// set. Rendered as a dim red full-line highlight so the user
    /// can see them at a glance. Set by `EditorTab` whenever the
    /// per-file breakpoint set changes.
    pub dap_breakpoints: std::collections::BTreeSet<u32>,
    /// 1-based line in this file the debugger is currently stopped
    /// at. Rendered as a yellow full-line highlight. `None` when
    /// nothing's paused, the program is paused in a different file,
    /// or the buffer isn't part of an active session.
    pub dap_exec_line: Option<u32>,
    /// Optional debug-state badge appended to the modeline. Set by
    /// `EditorTab` per render tick from `DapState`. Example:
    /// `"RUNNING"` / `"STOPPED 42"` / `None`.
    pub dap_state_label: Option<String>,
    /// Shared text for this path, when the buffer is backed by one.
    ///
    /// Scratch / host-persisted buffers (Notes, commit messages) have
    /// no meaningful path and stay `None` — they're per-view by nature.
    docs: Option<SharedDocs>,
    /// Version of the shared document this view has already seen. A
    /// cheap integer compare against the store decides whether to pull.
    doc_version: u64,
    /// The file's `(mtime, len)` when this view last read or wrote it
    /// (`None`: no file then). `Buffer::check_disk` compares a fresh
    /// stat against it and reads the file only when it moved.
    disk_stamp: Option<(std::time::SystemTime, u64)>,
    /// Set wherever the text changes, so the decorations' bracket-depth
    /// prefix table and the syntax cache catch up at the next render.
    /// Cheap to over-set — a missed set costs a stale bracket colour,
    /// never a crash, because the visible-window scan clamps its indices.
    /// A key's change carries its rows (`ChangeLog::rows`), so the caches
    /// redo only those; any other change is `unknown()` and they fall
    /// back to finding the first changed row themselves.
    pub(crate) decor_dirty: ChangeLog,
    /// The text changes the fold hashes have not taken yet (keyed on
    /// `text_rev` like the folds themselves).
    fold_log: ChangeLog,
    /// Bracket nesting depth per line, rebuilt only when `decor_dirty`.
    bracket_cache: crate::decorations::BracketCache,
    /// Auto-detected indent width, as `(tab_width, width)`. Invalidated
    /// by `decor_dirty` and by a `tab_width` change — `:set ts=` changes
    /// the answer for a tab-indented file. Detection walks the whole
    /// buffer when nothing is indented, so it must not run per render.
    indent_width_cache: Option<(usize, usize)>,
    /// How many times the indent width was actually computed. Test hook.
    indent_width_computes: usize,
    /// Syntax spans with parser state carried across lines. Invalidated
    /// from the first changed row when `decor_dirty` is consumed.
    syntax_cache: crate::syntax::SyntaxCache,
    /// The `(syntax_ext, path)` the cache's grammar was resolved for.
    syntax_resolved_for: Option<(Option<String>, PathBuf)>,
    /// Code folds for this view. Off unless the host turns it on
    /// (`set_folding`) — only the Editor tab does.
    pub fold: FoldView,
    /// Counts, operator-pending, find-char and `.` (see `crate::vim`).
    keys: KeyState,
    /// The daily-driver state: auto-indent / pairs, registers, marks,
    /// jumps, macros, block mode, `:s` confirm, LSP requests.
    x: daily::Extras,
    /// Bumped on every real text change. Folds and `.` key on it — the
    /// over-set `decor_dirty` would recompute on cursor moves.
    text_rev: u64,
    /// The rows of `last_sent_text` and the `text_rev` they were taken at:
    /// a key that changed no text (a motion) is then one compare of the
    /// rows, not a copy of the whole document into a `String` and two
    /// string compares (1.2 ms per `j` on an 11,800-line file). Valid
    /// only while `text_rev` is unchanged (every writer of
    /// `last_sent_text` bumps it); a cache, dropped by `shed_caches`.
    seen_lines: Option<(u64, Vec<Vec<char>>)>,
    /// Text rows the last render drew into, and which document row (and
    /// whether its first wrapped segment) each screen row shows. Filled
    /// only when folding is on; the Editor's gutter reads it.
    screen_rows: Vec<Option<(usize, bool)>>,
    text_area: Rect,
    /// The wrap geometry of the last render: what the display-row
    /// `j` / `k` step through. `None` until the first render.
    view_geom: Option<crate::wrapmotion::ViewGeom>,
    /// The sticky screen x of the last display-row step (vim's
    /// `curswant`), with the cursor and `text_rev` it left: valid only
    /// while both are unchanged.
    disp_want: Option<(Index2, u64, usize)>,
    /// Editor pass 2: changelist, snippets, hints, plain mode, ...
    p2: pass2::State,
}

/// Selection state for the completion popup.
pub struct CompletionUi {
    pub items: Vec<CompletionItem>,
    pub selected: usize,
}

/// Hover popup contents.
pub struct HoverUi {
    pub text: String,
}

/// Signature-help popup state. We render `signatures[active_signature]`
/// with the active parameter range underlined.
pub struct SignatureHelpUi {
    pub label: String,
    pub active_param: Option<(u32, u32)>,
}

/// Code-actions popup state.
pub struct CodeActionUi {
    pub items: Vec<lsp_types::CodeAction>,
    pub selected: usize,
}

#[derive(Clone, Copy)]
pub enum StatusKind {
    Info,
    Error,
}

pub enum EditOutcome {
    Continue,
    /// User asked to close the buffer / inline editor. `force = true` means
    /// `:q!` (discard dirty content); `force = false` means the buffer
    /// already passed its own dirty check (or wasn't dirty).
    Quit { force: bool },
    QuitAndRun(TabAction),
    /// Buffer didn't recognize this ex command — host tab routes it
    /// (used for multi-buffer / split / set commands the EditorTab handles).
    Command(String),
}

/// What a plain `Esc` means in a host modal that closes on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EscOutcome {
    /// Nothing else wants the key and the buffer is clean — close, as `:q`.
    Close,
    /// Nothing else wants the key but there's unsaved work — stay open, warn.
    WarnDirty,
    /// Esc keeps its vim meaning (leave insert/visual, cancel a chord or prompt).
    PassThrough,
}

/// Status shown when `Esc` would have closed a dirty buffer.
pub const ESC_DIRTY_MSG: &str = "unsaved changes | :wq to save, :q! to discard";

/// Decide a plain `Esc` for a host modal that closes on it. Only a buffer
/// that was already in normal mode, with nothing pending, may close — and
/// only when clean.
pub fn esc_closes(mode_was_normal: bool, pending: bool, clean: bool) -> EscOutcome {
    if !mode_was_normal || pending {
        EscOutcome::PassThrough
    } else if clean {
        EscOutcome::Close
    } else {
        EscOutcome::WarnDirty
    }
}

/// A view of a shared document closing counts itself out of it
/// ([`crate::shared::DocStore::close`]): the last view of a clean entry
/// releases it. `try_lock`: a drop never waits on (or deadlocks with) the
/// store's lock; a view missed here is released by the hourly sweep.
impl Drop for Buffer {
    fn drop(&mut self) {
        if let Some(store) = self.docs.as_ref()
            && let Ok(mut s) = store.try_lock()
        {
            s.close(&self.path);
        }
    }
}

impl Buffer {
    /// Open `path` in a fresh buffer, kicking off an LSP `didOpen` if a
    /// language server is registered for the extension. If the file does
    /// not exist yet the buffer starts empty and `:w` will create it (vim
    /// convention).
    pub fn open(
        lsp: &kludge_lsp::LspManager,
        path: PathBuf,
        docs: Option<SharedDocs>,
    ) -> std::io::Result<Self> {
        Self::open_inner(Some(lsp), path, docs)
    }

    /// [`Buffer::open`], with no language server when `lsp` is `None`
    /// (the large-file plain mode).
    fn open_inner(
        lsp: Option<&kludge_lsp::LspManager>,
        path: PathBuf,
        docs: Option<SharedDocs>,
    ) -> std::io::Result<Self> {
        let on_disk = match fs::read_to_string(&path) {
            Ok(c) => c,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e),
        };
        // Join the shared document if one exists. Another session may
        // have unsaved work in this file — that text wins over what's
        // on disk, otherwise opening it here would show stale content
        // and saving would clobber their edits.
        let (content, doc_version, dirty, base) = match docs.as_ref() {
            Some(store) => {
                let entry = store.lock().unwrap_or_else(|e| e.into_inner()).open(&path, on_disk.clone());
                (entry.text, entry.version, entry.dirty, entry.base)
            }
            None => (on_disk.clone(), 0, false, None),
        };
        let syntax_ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_lowercase());
        let lsp_doc = lsp.and_then(|l| l.open_doc(&path, &content));
        let git_branch = detect_git_branch(&path);
        // Joining text another view merged with the file: its baseline is
        // the file as that merge saw it. When the file has moved on since,
        // no stamp, so the first `check_disk` merges the newer change.
        let (on_disk, stamp) = match base {
            Some(base) if dirty => {
                let stamp = (base == on_disk).then(|| disk::stamp_of(&path)).flatten();
                (base, stamp)
            }
            _ => (on_disk, disk::stamp_of(&path)),
        };
        let mut b = Self::installed(Self {
            editor: EditorState::new(Lines::from(content.as_str())),
            handler: EditorEventHandler::vim_mode(),
            path,
            last_sent_text: content.clone(),
            // `original_text` is the on-disk baseline that `dirty` is
            // measured against. When we joined someone else's unsaved
            // work, the content we're showing is ahead of disk, so the
            // baseline has to stay the disk text for `dirty` to mean
            // anything.
            original_text: on_disk,
            dirty,
            command: None,
            z_pending: false,
            status: None,
            syntax_ext,
            lsp: lsp_doc,
            readonly: false,
            git_branch,
            completion: None,
            hover: None,
            signature_help: None,
            code_actions: None,
            host_persistence: false,
            dap_breakpoints: std::collections::BTreeSet::new(),
            dap_exec_line: None,
            dap_state_label: None,
            docs,
            doc_version,
            disk_stamp: None,
            decor_dirty: ChangeLog::default(),
            fold_log: ChangeLog::default(),
            bracket_cache: crate::decorations::BracketCache::new(),
            indent_width_cache: None,
            indent_width_computes: 0,
            syntax_cache: crate::syntax::SyntaxCache::new(),
            syntax_resolved_for: None,
            fold: FoldView::default(),
            keys: KeyState::default(),
            text_rev: 0,
            seen_lines: None,
            screen_rows: Vec::new(),
            text_area: Rect::default(),
            view_geom: None,
            disp_want: None,
            x: daily::Extras::default(),
            p2: pass2::State::default(),
        });
        b.disk_stamp = stamp;
        Ok(b)
    }

    /// Open `path` without an LSP — used by inline modals (commit message,
    /// PR body) where language-server features would be irrelevant. Same
    /// vim-modal editing as `open`; `:w` writes to disk.
    pub fn open_plain(path: PathBuf) -> std::io::Result<Self> {
        let content = match fs::read_to_string(&path) {
            Ok(c) => c,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e),
        };
        let syntax_ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_lowercase());
        Ok(Self::installed(Self {
            editor: EditorState::new(Lines::from(content.as_str())),
            handler: EditorEventHandler::vim_mode(),
            path,
            last_sent_text: content.clone(),
            original_text: content,
            dirty: false,
            command: None,
            z_pending: false,
            status: None,
            syntax_ext,
            lsp: None,
            readonly: false,
            git_branch: None,
            completion: None,
            hover: None,
            signature_help: None,
            code_actions: None,
            host_persistence: false,
            dap_breakpoints: std::collections::BTreeSet::new(),
            dap_exec_line: None,
            dap_state_label: None,
            docs: None,
            doc_version: 0,
            disk_stamp: None,
            decor_dirty: ChangeLog::default(),
            fold_log: ChangeLog::default(),
            bracket_cache: crate::decorations::BracketCache::new(),
            indent_width_cache: None,
            indent_width_computes: 0,
            syntax_cache: crate::syntax::SyntaxCache::new(),
            syntax_resolved_for: None,
            fold: FoldView::default(),
            keys: KeyState::default(),
            text_rev: 0,
            seen_lines: None,
            screen_rows: Vec::new(),
            text_area: Rect::default(),
            view_geom: None,
            disp_want: None,
            x: daily::Extras::default(),
            p2: pass2::State::default(),
        }))
    }

    /// Build a scratch buffer whose `:w` / `:wq` / `ZZ` flow goes
    /// through the host tab instead of writing to disk. Used by
    /// Notes so editing markdown notes doesn't leak `.md` files.
    /// The host reads the text via [`Buffer::text`] on the
    /// `Quit { force: false }` outcome and persists through its
    /// own backend (a database, network, …).
    ///
    /// `initial_text` seeds the buffer; `label` is the cosmetic
    /// path string shown in the modeline (kept in `[...]` form so
    /// vim conventions still mark it as unnamed).
    pub fn scratch_host_persisted(label: String, initial_text: String) -> Self {
        let mut b = Self::scratch(label);
        b.host_persistence = true;
        b.editor = EditorState::new(Lines::from(initial_text.as_str()));
        b.reinstall_registers();
        b.decor_dirty.unknown();
        // What the text is now — otherwise the first key of any kind
        // reads as a text change.
        b.last_sent_text = initial_text.clone();
        b.original_text = initial_text;
        b
    }

    /// An unnamed scratch buffer labelled `label` holding `text`, clean,
    /// with the `ext` grammar. `:w <path>` saves it like `:enew`'s. Used
    /// for text another tab hands the Editor (`TabAction::OpenScratch`).
    pub fn scratch_with_text(label: String, text: &str, ext: Option<String>) -> Self {
        let mut b = Self::scratch(label);
        b.editor = EditorState::new(Lines::from(text));
        b.reinstall_registers();
        b.decor_dirty.unknown();
        b.last_sent_text = text.to_string();
        b.original_text = text.to_string();
        b.syntax_ext = ext;
        b
    }

    /// A read-only viewer over `text` (labelled `label`, the `ext`
    /// grammar): the viewer vocabulary (motions, `v` / `V`, `y` / `yy` /
    /// `Y`, `/` `?` `n` `N`) and no edits; the modeline says `read-only`.
    pub fn readonly(label: String, text: &str, ext: Option<String>) -> Self {
        let mut b = Self::scratch_with_text(label, text, ext);
        b.readonly = true;
        b
    }

    /// Bumped on every real text change (a host's cache key: the
    /// Editor's markdown preview re-lays out only when it moves).
    pub fn text_rev(&self) -> u64 {
        self.text_rev
    }

    /// Extract the current text: the rows joined by `\n`. While the rows
    /// still equal the snapshot of `last_sent_text` (nothing changed since
    /// the last key - one compare of the rows) it is a copy of that;
    /// otherwise it is built straight from the rows, with no copy of every
    /// row first. Used by host-persisted buffers and the Editor's git diff
    /// to read the buffer's content out of band of the save flow.
    pub fn text(&self) -> String {
        if let Some((rev, rows)) = &self.seen_lines
            && *rev == self.text_rev
            && crate::rowedit::row_diff(rows, &self.editor.lines).is_none()
        {
            return self.last_sent_text.clone();
        }
        lines_text(&self.editor.lines)
    }

    /// Push this view's text into the shared document.
    ///
    /// Called from the three places that already recompute `dirty`, so
    /// the text is materialized once and reused rather than polled.
    fn publish_shared(&mut self, text: &str) {
        let Some(store) = self.docs.as_ref() else { return };
        let version = store.lock().unwrap_or_else(|e| e.into_inner()).publish(&self.path, text, self.dirty);
        // Record the version we just created so `sync_shared` doesn't
        // immediately pull our own edit straight back in.
        self.doc_version = version;
    }

    /// Adopt any edit another session made to this file.
    ///
    /// Called once per tick. The common case is an integer compare
    /// against the store's version — the text is only cloned when
    /// something actually changed, so an idle buffer costs nothing.
    ///
    /// Returns true when the view was updated, so the caller can
    /// refresh anything derived from the text.
    pub fn sync_shared(&mut self) -> bool {
        let Some(store) = self.docs.clone() else {
            return false;
        };
        {
            let guard = store.lock().unwrap_or_else(|e| e.into_inner());
            match guard.version(&self.path) {
                Some(v) if v == self.doc_version => return false,
                Some(_) => {}
                // Somebody forgot the document (`:bd!` elsewhere). Keep
                // showing what we have rather than blanking the view.
                None => return false,
            }
        }
        let Some(entry) = store.lock().unwrap_or_else(|e| e.into_inner()).snapshot(&self.path) else {
            return false;
        };
        self.adopt_text(&entry.text);
        self.dirty = entry.dirty;
        // A clean entry is what is on disk (another view saved or
        // reloaded it): that is this view's baseline now too. A dirty one
        // another view merged with the file carries the file's text it
        // merged: this view must not merge that change a second time.
        if !entry.dirty {
            self.original_text = entry.text;
        } else if let Some(base) = entry.base {
            self.original_text = base;
        }
        self.doc_version = entry.version;
        true
    }

    /// Replace the rope in place, keeping this view's cursor and mode.
    ///
    /// Deliberately not `replace()`, which resets the path, the LSP
    /// attachment and the dirty flag — here the document is the same
    /// document, just further along. Assigning `editor.lines` rather
    /// than rebuilding `EditorState` is what preserves the cursor and
    /// the current vim mode; the cursor is then clamped, since the new
    /// text may be shorter than where this view was sitting.
    fn adopt_text(&mut self, text: &str) {
        // An edit landing on rows this view has folded away would change
        // text nobody here can see: open those folds first.
        if self.fold.enabled
            && let Some((from, to)) = changed_rows(&self.last_sent_text, text)
        {
            self.open_folds_touching(from, to);
        }
        self.editor.lines = Lines::from(text);
        self.text_rev += 1;
        self.decor_dirty.unknown();
        self.lsp_changed(text);
        self.last_sent_text = text.to_string();
        clamp_cursor_to(&mut self.editor, text);
        self.refresh_folds();
    }

    /// Tell the language server the text went from `last_sent_text` to
    /// `new`: the changed range to an incremental server, the whole text
    /// otherwise. Call before updating `last_sent_text`.
    pub(super) fn lsp_changed(&mut self, new: &str) {
        if let Some(doc) = self.lsp.as_mut() {
            doc.did_change_edit(&self.last_sent_text, new);
        }
    }

    /// Replace the whole text as an edit (a host's reformat: the HTTP
    /// tab's `=`): the cursor is clamped, `dirty` compares against the
    /// saved text, folds and highlighting refresh. Not undoable with `u`
    /// (edtui's undo capture is private to it).
    pub fn set_text_edited(&mut self, text: &str) {
        self.editor.lines = Lines::from(text);
        self.text_rev += 1;
        self.decor_dirty.unknown();
        self.lsp_changed(text);
        self.last_sent_text = text.to_string();
        self.dirty = text != self.original_text;
        clamp_cursor_to(&mut self.editor, text);
        self.refresh_folds();
    }

    /// Drop this document's shared entry, discarding any unsaved text
    /// in it. Only for `:bd!`-style forced closes — a plain close
    /// leaves the entry so re-opening the path finds the work again.
    pub fn forget_shared(&mut self) {
        if let Some(store) = self.docs.as_ref() {
            store.lock().unwrap_or_else(|e| e.into_inner()).forget(&self.path);
        }
    }

    /// Update the set of DAP breakpoint lines for this buffer (1-
    /// based) and re-paint the highlight overlay. Called by
    /// `EditorTab` whenever the per-file breakpoint set changes
    /// (toggle, session-init flush, etc.).
    pub fn set_dap_breakpoints(&mut self, lines: impl IntoIterator<Item = u32>) {
        self.dap_breakpoints = lines.into_iter().collect();
        self.refresh_dap_highlights();
    }

    /// Set / clear the current execution-line highlight (1-based).
    /// Pass `None` on `Continued` / `Terminated` / `Exited`.
    pub fn set_dap_exec_line(&mut self, line: Option<u32>) {
        self.dap_exec_line = line;
        self.refresh_dap_highlights();
    }

    pub fn set_dap_state_label(&mut self, label: Option<String>) {
        self.dap_state_label = label;
    }

    fn refresh_dap_highlights(&mut self) {
        // Re-derive the full highlight set from current diagnostics +
        // current DAP markers. `editor.highlights` is the shared
        // sink for both layers, so we have to rebuild as a unit on
        // every change.
        let diags: Vec<Diagnostic> = self
            .lsp
            .as_ref()
            .map(|d| d.diagnostics().to_vec())
            .unwrap_or_default();
        rebuild_highlights(
            &mut self.editor,
            &diags,
            &self.dap_breakpoints,
            self.dap_exec_line,
        );
    }

    /// Build an empty unnamed scratch buffer. `:w` on a scratch refuses
    /// (the label-style path isn't a sensible filename); use `:w <path>`
    /// to give it a name and save.
    pub fn scratch(label: String) -> Self {
        Self::installed(Self {
            editor: EditorState::new(Lines::from("")),
            handler: EditorEventHandler::vim_mode(),
            path: PathBuf::from(label),
            last_sent_text: String::new(),
            original_text: String::new(),
            dirty: false,
            command: None,
            z_pending: false,
            status: None,
            syntax_ext: None,
            lsp: None,
            readonly: false,
            git_branch: None,
            completion: None,
            hover: None,
            signature_help: None,
            code_actions: None,
            host_persistence: false,
            dap_breakpoints: std::collections::BTreeSet::new(),
            dap_exec_line: None,
            dap_state_label: None,
            docs: None,
            doc_version: 0,
            disk_stamp: None,
            decor_dirty: ChangeLog::default(),
            fold_log: ChangeLog::default(),
            bracket_cache: crate::decorations::BracketCache::new(),
            indent_width_cache: None,
            indent_width_computes: 0,
            syntax_cache: crate::syntax::SyntaxCache::new(),
            syntax_resolved_for: None,
            fold: FoldView::default(),
            keys: KeyState::default(),
            text_rev: 0,
            seen_lines: None,
            screen_rows: Vec::new(),
            text_area: Rect::default(),
            view_geom: None,
            disp_want: None,
            x: daily::Extras::default(),
            p2: pass2::State::default(),
        })
    }

    /// True for `:new` / `:enew` buffers with no on-disk path. Public
    /// because the editor's workspace switch must treat these
    /// differently: a scratch buffer has no shared document to fall
    /// back on, so dropping it dirty loses the text outright.
    pub fn is_scratch(&self) -> bool {
        let s = self.path.to_string_lossy();
        s.starts_with('[') && s.ends_with(']')
    }

    /// Replace the buffer's contents in-place. Keeps the same
    /// readonly flag. Resets cursor to the top.
    pub fn replace(&mut self, label: impl Into<PathBuf>, text: String, syntax_ext: Option<String>) {
        let label_path: PathBuf = label.into();
        self.git_branch = detect_git_branch(&label_path);
        self.path = label_path;
        self.editor = EditorState::new(Lines::from(text.as_str()));
        self.reinstall_registers();
        self.x.reset_view();
        self.decor_dirty.unknown();
        self.text_rev += 1;
        let enabled = self.fold.enabled;
        self.fold = FoldView::default();
        self.fold.enabled = enabled;
        self.keys = KeyState::default();
        self.last_sent_text = text.clone();
        self.original_text = text;
        self.dirty = false;
        self.command = None;
        self.z_pending = false;
        self.status = None;
        self.syntax_ext = syntax_ext;
        self.lsp = None;
        self.completion = None;
        self.hover = None;
        self.signature_help = None;
        self.code_actions = None;
    }

    /// True when `:q` would refuse — the single definition of "not clean".
    /// For a shared document this is the store's dirty flag once
    /// `sync_shared` has run, so another session's unsaved work counts.
    pub fn has_unsaved_changes(&self) -> bool {
        self.dirty
    }

    /// True in vim normal mode (not insert, visual, or the `/` search prompt).
    pub fn is_normal_mode(&self) -> bool {
        matches!(self.editor.mode, EditorMode::Normal)
    }

    /// True when a key would be consumed by something in flight: an ex
    /// prompt, a `Z` / edtui operator chord (`d`, `g`, `c`…), or a popup.
    pub fn has_pending_input(&self) -> bool {
        self.command.is_some()
            || self.z_pending
            || self.keys.vim.is_pending()
            || self.completion.is_some()
            || self.hover.is_some()
            || self.signature_help.is_some()
            || self.code_actions.is_some()
            || self.edtui_chord_pending()
    }

    /// Hand `key` to edtui - unless it is one edtui has no key for: its
    /// crossterm conversion panics (`unimplemented!`) on those (`F2`,
    /// `F6`, `S-Tab`, `Insert`, media keys ...), and a panic on the key
    /// path ends the whole session (`escape_tests` found `F6` in a buffer
    /// and `S-Tab` in insert mode). Such a key is ignored here, as vim
    /// ignores a key it has no mapping for.
    fn send_edtui(&mut self, key: KeyEvent) {
        if edtui_knows(key.code) {
            self.handler.on_key_event(key, &mut self.editor);
        }
    }

    /// edtui keeps its partial key sequence private, so ask it: a cloned
    /// handler fed `i` on a scratch state switches to insert only if no
    /// sequence was pending (`d` + `i` waits for `diw`, `g` + `i` resets).
    /// Clones the keymap, so it runs only on the Esc path.
    fn edtui_chord_pending(&self) -> bool {
        if !self.is_normal_mode() {
            return false;
        }
        let mut handler = self.handler.clone();
        let mut probe = EditorState::default();
        handler.on_key_event(
            crossterm::event::KeyEvent::from(KeyCode::Char('i')),
            &mut probe,
        );
        !matches!(probe.mode, EditorMode::Insert)
    }

    /// `handle_event` for host modals where `Esc` in settled normal mode
    /// closes the buffer (Files `I` inline edit, Notes editing). A clean
    /// close runs `:q` itself, so it is exactly `:q`; a dirty one warns.
    pub fn handle_event_closing_on_esc(&mut self, event: &Event) -> EditOutcome {
        if let Event::Key(key) = event
            && key.is_press()
            && key.code == KeyCode::Esc
            && key.modifiers == KeyModifiers::NONE
        {
            let normal = self.is_normal_mode();
            let pending = normal && self.has_pending_input();
            match esc_closes(normal, pending, !self.has_unsaved_changes()) {
                EscOutcome::Close => return self.execute_command(":q"),
                EscOutcome::WarnDirty => {
                    self.status = Some((ESC_DIRTY_MSG.into(), StatusKind::Error));
                    return EditOutcome::Continue;
                }
                EscOutcome::PassThrough => {}
            }
        }
        self.handle_event(event)
    }

    pub fn handle_event(&mut self, event: &Event) -> EditOutcome {
        // Fold ranges may have been shed (`shed_caches`); the `z` keys and
        // the edit-opens-folds guard need them before the key runs.
        self.refresh_folds();
        // `.` records the keys of each change: from a key that arrives
        // with the buffer settled in normal mode, to the next time it's
        // settled again.
        let record = !self.keys.replaying
            && !self.x.macro_playing
            && matches!(event, Event::Key(k) if k.is_press());
        if let Event::Key(k) = event
            && k.is_press()
            && !self.x.macro_playing
        {
            self.x.macro_rec.push(normalize(k));
        }
        if record {
            if self.settled() {
                self.keys.dot.start(self.text_rev);
                self.keys.recording = true;
            }
            if self.keys.recording
                && let Event::Key(k) = event
            {
                self.keys.dot.push(normalize(k));
            }
        }
        let out = self.handle_event_inner(event);
        if record && self.keys.recording && self.settled() {
            self.keys.dot.finish(self.text_rev);
            self.keys.recording = false;
        }
        out
    }

    /// Normal mode with nothing in flight — where a `.` recording starts
    /// and ends.
    fn settled(&self) -> bool {
        self.is_normal_mode()
            && !self.keys.vim.is_pending()
            && self.command.is_none()
            && !self.z_pending
    }

    /// A terminal paste (bracketed paste: the whole text at once, not a
    /// keystroke burst). The `:` line and `/` search take its first
    /// line. Insert mode inserts it at the cursor; normal mode *after*
    /// the cursor character (vim's `p` for charwise text; column 0 on an
    /// empty line) and leaves the cursor on the last pasted character.
    /// Newlines included, one undo step either way. Visual mode and
    /// read-only buffers ignore it.
    /// edtui's own paste handler is not used: it overwrites the yank
    /// register.
    fn paste(&mut self, text: &str) {
        if let Some(cmd) = self.command.as_mut() {
            cmd.push_str(&kludge_tab_api::paste_line(text));
            return;
        }
        let mode = self.editor.mode;
        if mode == EditorMode::Search {
            for c in kludge_tab_api::paste_line(text).chars() {
                let key = KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
                self.handler.on_key_event(key, &mut self.editor);
            }
            return;
        }
        if self.readonly || !matches!(mode, EditorMode::Normal | EditorMode::Insert) {
            return;
        }
        let text = kludge_tab_api::paste_text(text);
        if text.is_empty() {
            return;
        }
        use edtui::actions::{Execute, InsertChar, LineBreak, SwitchMode};
        self.hover = None;
        self.completion = None;
        let row = self.editor.cursor.row;
        self.open_folds_touching(row, row);
        // Entering insert from normal takes the undo snapshot, so the
        // paste undoes on its own even mid-insert.
        SwitchMode(EditorMode::Normal).execute(&mut self.editor);
        SwitchMode(EditorMode::Insert).execute(&mut self.editor);
        let normal = mode == EditorMode::Normal;
        if normal {
            // `p`: after the character under the cursor.
            let len = self.line_len(row);
            if len > 0 {
                self.editor.cursor.col = (self.editor.cursor.col + 1).min(len);
            }
        }
        for ch in text.chars() {
            if ch == '\n' {
                LineBreak(1).execute(&mut self.editor);
            } else {
                InsertChar(ch).execute(&mut self.editor);
            }
        }
        if normal {
            // Onto the last pasted character (a trailing newline's is
            // the end of the row it ended).
            let c = self.editor.cursor;
            self.editor.cursor = if c.col > 0 {
                Index2::new(c.row, c.col - 1)
            } else if c.row > 0 {
                Index2::new(c.row - 1, self.line_len(c.row - 1).saturating_sub(1))
            } else {
                c
            };
        }
        SwitchMode(mode).execute(&mut self.editor);
        self.dirty = true;
        self.text_rev += 1;
        self.decor_dirty.unknown();
    }

    fn line_len(&self, row: usize) -> usize {
        self.editor
            .lines
            .get(edtui::RowIndex::new(row))
            .map_or(0, |r| r.len())
    }

    fn handle_event_inner(&mut self, event: &Event) -> EditOutcome {
        if let Event::Paste(text) = event {
            self.paste(text);
            return EditOutcome::Continue;
        }
        let Event::Key(key) = event else {
            return EditOutcome::Continue;
        };
        if !key.is_press() {
            return EditOutcome::Continue;
        }
        let key = &normalize(key);
        self.status = None;

        // Hover is ephemeral — any keystroke clears it before doing anything
        // else (including the keystroke that opened it, which is filtered
        // out below before reaching this point).
        self.hover = None;

        // Code-actions popup intercepts in NORMAL mode (we triggered it
        // from <leader> a). Up/Down navigate, Enter applies the
        // selected action's WorkspaceEdit, Esc dismisses.
        if matches!(self.editor.mode, EditorMode::Normal) && self.code_actions.is_some() {
            match key.code {
                KeyCode::Up | KeyCode::BackTab => {
                    if let Some(c) = self.code_actions.as_mut() {
                        if c.selected == 0 {
                            c.selected = c.items.len().saturating_sub(1);
                        } else {
                            c.selected -= 1;
                        }
                    }
                    return EditOutcome::Continue;
                }
                KeyCode::Down | KeyCode::Tab => {
                    if let Some(c) = self.code_actions.as_mut() {
                        c.selected = (c.selected + 1) % c.items.len().max(1);
                    }
                    return EditOutcome::Continue;
                }
                KeyCode::Enter => {
                    if let Some(c) = self.code_actions.take() {
                        if let Some(action) = c.items.get(c.selected).cloned() {
                            self.apply_code_action(&action);
                        }
                    }
                    return EditOutcome::Continue;
                }
                KeyCode::Esc => {
                    self.code_actions = None;
                    return EditOutcome::Continue;
                }
                _ => {}
            }
        }

        // Completion popup intercepts in INSERT mode. Up/Down navigate, Enter
        // accepts, Esc dismisses (one tap dismisses only — second tap leaves
        // insert mode the usual way).
        if matches!(self.editor.mode, EditorMode::Insert) && self.completion.is_some() {
            match key.code {
                KeyCode::Up | KeyCode::BackTab => {
                    if let Some(c) = self.completion.as_mut() {
                        if c.selected == 0 {
                            c.selected = c.items.len().saturating_sub(1);
                        } else {
                            c.selected -= 1;
                        }
                    }
                    return EditOutcome::Continue;
                }
                KeyCode::Down | KeyCode::Tab => {
                    if let Some(c) = self.completion.as_mut() {
                        c.selected = (c.selected + 1) % c.items.len().max(1);
                    }
                    return EditOutcome::Continue;
                }
                KeyCode::Enter => {
                    if let Some(c) = self.completion.take() {
                        if let Some(item) = c.items.get(c.selected).cloned() {
                            self.accept_completion(&item);
                        }
                    }
                    return EditOutcome::Continue;
                }
                KeyCode::Esc => {
                    self.completion = None;
                    if let Some(doc) = self.lsp.as_mut() {
                        doc.cancel_completion();
                    }
                    return EditOutcome::Continue;
                }
                _ => {}
            }
        }

        // Normal-mode `K` (Shift+k) requests hover at the cursor.
        if matches!(self.editor.mode, EditorMode::Normal)
            && !self.keys.vim.is_pending()
            && key.modifiers == KeyModifiers::SHIFT
            && matches!(key.code, KeyCode::Char('K'))
        {
            let (row, col) = self.lsp_position_at_cursor();
            match self.lsp.as_mut() {
                Some(doc) => match doc.server_failure() {
                    Some(why) => self.set_status_info(&format!("hover: no language server: {why}")),
                    None => {
                        doc.request_hover(row, col);
                        self.set_status_info("hover...");
                    }
                },
                None if self.readonly || self.host_persistence => {}
                None => self.set_status_info("hover: no language server for this file"),
            }
            return EditOutcome::Continue;
        }

        // In read-only mode only motions, selections, yanks, searches and
        // ex-commands run; insert and edits are silently dropped. `:w`
        // returns a status, never writes.
        if self.readonly && matches!(self.editor.mode, EditorMode::Insert) {
            self.editor.mode = EditorMode::Normal;
        }
        if self.readonly
            && matches!(self.editor.mode, EditorMode::Visual)
            && !self.keys.vim.is_pending()
            && matches!(plain_char(key), Some(c) if VISUAL_EDIT_KEYS.contains(c))
        {
            return EditOutcome::Continue;
        }

        // `:s///c` asks per match; it owns every key until it's done.
        if self.x.subst.is_some() {
            self.subst_confirm_key(key);
            return EditOutcome::Continue;
        }
        // Visual block mode's own keys (`I` `A` `d` `c` `y` `$` `o` Esc).
        if self.block_key(key) {
            return EditOutcome::Continue;
        }

        if let Some(buf) = self.command.as_mut() {
            match key.code {
                KeyCode::Char(c) => buf.push(c),
                KeyCode::Backspace => {
                    buf.pop();
                    if buf.is_empty() {
                        self.command = None;
                    }
                }
                KeyCode::Esc => self.command = None,
                KeyCode::Enter => {
                    let cmd = self.command.take().unwrap();
                    return self.execute_command(&cmd);
                }
                _ => {}
            }
            return EditOutcome::Continue;
        }

        // A pending vim sequence owns the next key: `f:` finds a colon,
        // it doesn't open the command line.
        // `:` from visual mode works on the selected lines (`:'<,'>s/...`).
        if matches!(self.editor.mode, EditorMode::Visual)
            && !self.keys.vim.is_pending()
            && key.code == KeyCode::Char(':')
        {
            self.visual_to_command();
            return EditOutcome::Continue;
        }
        if matches!(self.editor.mode, EditorMode::Normal) && !self.keys.vim.is_pending() {
            match key.code {
                // `q` while recording stops the macro.
                KeyCode::Char('q') if self.x.macro_rec.recording().is_some() => {
                    self.stop_macro();
                    return EditOutcome::Continue;
                }
                KeyCode::Char(':') => {
                    self.command = Some(":".into());
                    self.z_pending = false;
                    return EditOutcome::Continue;
                }
                KeyCode::Char('Z') => {
                    if self.z_pending {
                        self.z_pending = false;
                        return self.execute_command(":wq");
                    }
                    self.z_pending = true;
                    return EditOutcome::Continue;
                }
                KeyCode::Char('Q') if self.z_pending => {
                    self.z_pending = false;
                    return self.execute_command(":q!");
                }
                // `?`: a backward search (edtui's `/`, then the hit before
                // the start on `Enter`).
                KeyCode::Char('?') => {
                    self.z_pending = false;
                    self.x.search_back = true;
                    let slash = KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE);
                    self.dispatch_key(&slash);
                    return EditOutcome::Continue;
                }
                // A viewer's `Y`: the whole text (an editor's is `y$`).
                KeyCode::Char('Y') if self.readonly => {
                    self.z_pending = false;
                    let text = self.text();
                    let n = text.lines().count().max(1);
                    self.x.registers.set(None, text, true);
                    self.set_status_info(&format!("yanked the whole text ({n} lines)"));
                    return EditOutcome::Continue;
                }
                // Block keys that switch out of Normal mode in a read-only
                // buffer — i/I/a/A/o/O/c/s and friends. Motions go through.
                KeyCode::Char(
                    'i' | 'I' | 'a' | 'A' | 'o' | 'O' | 'c' | 's' | 'C' | 'S' | 'r' | 'R' | 'x'
                    | 'X' | 'D' | 'p' | 'P' | 'd' | '>' | '<' | '~' | 'J' | '.' | 'u' | 'U',
                ) if self.readonly => {
                    self.z_pending = false;
                    return EditOutcome::Continue;
                }
                _ => self.z_pending = false,
            }
        } else {
            self.z_pending = false;
        }

        let mode_before = self.editor.mode;
        self.dispatch_key(key);
        let text_changed = self.note_key_change();
        self.after_dispatch();

        // Auto-trigger completion: in INSERT mode, after a keystroke that
        // mutated the text (typing a char, backspace). Anything else
        // (cursor moves, mode changes) dismisses any open popup.
        let now_insert = matches!(self.editor.mode, EditorMode::Insert);
        if now_insert && text_changed && self.lsp.is_some() && !self.readonly {
            if completion_trigger_char(key.code) {
                let (row, col) = self.lsp_position_at_cursor();
                if let Some(doc) = self.lsp.as_mut() {
                    doc.request_completion(row, col);
                }
            } else {
                self.completion = None;
            }
        } else if !now_insert || !matches!(mode_before, EditorMode::Insert) {
            // Left insert mode (or never entered it) → drop any popup.
            self.completion = None;
            if let Some(doc) = self.lsp.as_mut() {
                doc.cancel_completion();
            }
        }

        // Auto-trigger signature help on `(` and `,` in INSERT mode;
        // dismiss on `)` or when leaving insert mode.
        if now_insert && text_changed && self.lsp.is_some() && !self.readonly {
            match key.code {
                KeyCode::Char(c @ ('(' | ',')) => {
                    let (row, col) = self.lsp_position_at_cursor();
                    if let Some(doc) = self.lsp.as_mut() {
                        doc.request_signature_help(row, col, Some(c));
                    }
                }
                KeyCode::Char(')') => {
                    self.signature_help = None;
                    if let Some(doc) = self.lsp.as_mut() {
                        doc.cancel_signature_help();
                    }
                }
                _ => {}
            }
        } else if !now_insert {
            self.signature_help = None;
            if let Some(doc) = self.lsp.as_mut() {
                doc.cancel_signature_help();
            }
        }

        EditOutcome::Continue
    }

    /// After a key: did it change the text? The rows are compared with
    /// `seen_lines` (the rows of `last_sent_text`); a change is then
    /// carried as the rows it touched - spliced into `last_sent_text` and
    /// the snapshot, sent to the language server as one range, noted for
    /// the syntax / bracket / fold caches - so a key costs the rows it
    /// changed plus a few memory-speed passes (compare, copy), never a
    /// rebuild of the document. Without a valid snapshot it takes the
    /// whole-text path. Either way: `track_change`, `text_rev`, `dirty`,
    /// the shared store and the LSP move exactly as before.
    fn note_key_change(&mut self) -> bool {
        let Some((rev, rows)) = self.seen_lines.as_ref() else {
            return self.note_key_change_whole();
        };
        if *rev != self.text_rev {
            return self.note_key_change_whole();
        }
        let old_rows = rows.len();
        let Some(e) = crate::rowedit::row_diff(rows, &self.editor.lines) else {
            return false;
        };
        let Some(sp) =
            crate::rowedit::text_splice(&self.last_sent_text, old_rows, &self.editor.lines, e)
        else {
            return self.note_key_change_whole();
        };
        let old_part = &self.last_sent_text[sp.lo..sp.old_hi];
        if old_part == sp.rep {
            // The rows moved but not the text (no row vs one empty row).
            if let Some((_, rows)) = self.seen_lines.as_mut() {
                crate::rowedit::splice_rows(rows, &self.editor.lines, e);
            }
            // The row count changed without a text change: the per-row
            // caches must not keep a row the document no longer has.
            self.decor_dirty.unknown();
            return false;
        }
        let delta = sp.rep.matches('\n').count() as isize - old_part.matches('\n').count() as isize;
        self.track_rows(
            Some((e.first, e.old_end.saturating_sub(1).max(e.first))),
            delta,
        );
        self.text_rev += 1;
        self.decor_dirty.rows(e, self.text_rev);
        self.fold_log.rows(e, self.text_rev);
        if self.readonly {
            // As before: a read-only buffer's text is not taken in (the
            // snapshot goes stale with the revision).
            return true;
        }
        let edit = self
            .lsp
            .as_ref()
            .filter(|d| d.wants_changes())
            .and_then(|_| {
                kludge_lsp::text_edit_spliced(
                    &self.last_sent_text,
                    sp.lo,
                    sp.old_hi,
                    &sp.rep,
                    lsp_types::Position {
                        line: sp.lo_row as u32,
                        character: sp.lo_utf16 as u32,
                    },
                )
            });
        let mut text = std::mem::take(&mut self.last_sent_text);
        text.replace_range(sp.lo..sp.old_hi, &sp.rep);
        self.dirty = text != self.original_text;
        self.publish_shared(&text);
        if let Some(doc) = self.lsp.as_mut()
            && edit.is_some()
        {
            doc.did_change_known(edit, || text.clone());
        }
        self.last_sent_text = text;
        if let Some((rev, rows)) = self.seen_lines.as_mut() {
            crate::rowedit::splice_rows(rows, &self.editor.lines, e);
            *rev = self.text_rev;
        }
        true
    }

    /// [`Buffer::note_key_change`] by the whole text: build it, compare,
    /// and take a fresh snapshot of the rows.
    fn note_key_change_whole(&mut self) -> bool {
        #[cfg(test)]
        WHOLE_TEXT_PASSES.with(|n| n.set(n.get() + 1));
        let new_text = lines_text(&self.editor.lines);
        let text_changed = new_text != self.last_sent_text;
        if text_changed {
            self.track_change(&new_text);
            self.text_rev += 1;
            self.decor_dirty.unknown();
        }
        if !self.readonly {
            self.dirty = new_text != self.original_text;
            if text_changed {
                self.publish_shared(&new_text);
                self.lsp_changed(&new_text);
                self.last_sent_text = new_text;
            }
        }
        if !text_changed || !self.readonly {
            let rows = self.editor.lines.iter_row().cloned().collect();
            self.seen_lines = Some((self.text_rev, rows));
        }
        text_changed
    }

    // -----------------------------------------------------------------
    // Key dispatch: the vim grammar (`crate::vim`) in front of edtui
    // -----------------------------------------------------------------

    /// Run one key through the vim grammar and edtui. Shared by live keys
    /// and `.` replays; the caller does the text-change bookkeeping.
    fn dispatch_key(&mut self, key: &KeyEvent) {
        let mode_before = self.editor.mode;
        let sel_before = if mode_before == EditorMode::Visual && self.x.block.is_none() {
            self.editor
                .selection
                .as_ref()
                .map(|s| (s.start(), s.end(), s.line_mode))
        } else {
            None
        };
        let cursor_before = self.editor.cursor;
        self.dispatch_key_inner(key);
        self.note_mode_exit(mode_before, sel_before, cursor_before);
    }

    fn dispatch_key_inner(&mut self, key: &KeyEvent) {
        match self.editor.mode {
            EditorMode::Normal | EditorMode::Visual => {
                let visual = self.editor.mode == EditorMode::Visual;
                let before = self.editor.cursor;
                let mode_before = self.editor.mode;
                match self.keys.vim.feed(key, visual) {
                    Outcome::Pending | Outcome::Cancelled => {}
                    Outcome::Run(cmd) => {
                        let jump = daily::is_jump(&cmd, key);
                        let reg = self.keys.vim.take_register();
                        let yank = daily::is_yank(&cmd, key);
                        let routed = reg.is_some() || yank;
                        if routed {
                            self.x.registers.begin(reg, yank);
                        }
                        self.run_command(cmd, key);
                        if routed {
                            self.x.registers.end();
                        }
                        if jump && self.editor.cursor != before {
                            self.note_jump(before);
                        }
                    }
                }
                if mode_before != EditorMode::Search && self.editor.mode == EditorMode::Search {
                    self.x.search_origin = Some(before);
                }
                if self.x.block.is_some() {
                    if self.editor.mode == EditorMode::Visual {
                        self.editor.selection = None;
                    } else {
                        self.x.block = None;
                    }
                }
            }
            EditorMode::Insert => {
                if self.fold.enabled {
                    let r = self.editor.cursor.row;
                    let span = match key.code {
                        KeyCode::Backspace if self.editor.cursor.col == 0 => {
                            Some((r.saturating_sub(1), r))
                        }
                        KeyCode::Delete => Some((r, r + 1)),
                        KeyCode::Char(_) | KeyCode::Enter | KeyCode::Tab | KeyCode::Backspace => {
                            Some((r, r))
                        }
                        _ => None,
                    };
                    if let Some((a, b)) = span {
                        self.open_folds_touching(a, b);
                    }
                }
                if self.snippet_key(key) || self.insert_hook(key) {
                    return;
                }
                if let Some(down) = vertical_key(key, false)
                    && self.display_row_motion(down, 1)
                {
                    return;
                }
                self.send_edtui(*key);
            }
            EditorMode::Search => {
                if key.code == KeyCode::Enter {
                    self.keys.jumped = true;
                }
                self.send_edtui(*key);
                match key.code {
                    KeyCode::Enter if std::mem::take(&mut self.x.search_back) => {
                        self.editor.execute(edtui::actions::kludge::ReverseSearch);
                    }
                    KeyCode::Esc => self.x.search_back = false,
                    _ => {}
                }
                match key.code {
                    KeyCode::Enter => {
                        if let Some(from) = self.x.search_origin.take()
                            && self.editor.cursor != from
                        {
                            self.note_jump(from);
                        }
                    }
                    KeyCode::Esc => self.x.search_origin = None,
                    _ => {}
                }
            }
        }
    }

    fn run_command(&mut self, cmd: Command, key: &KeyEvent) {
        use edtui::actions::kludge::{
            JoinLines, Motion, MoveBy, Operate, Operator, ReplaceChars, operator_span,
        };
        let row = self.editor.cursor.row;
        match cmd {
            Command::PassThrough { count } => {
                if let Some(down) = vertical_key(key, true)
                    && self.display_row_motion(down, count)
                {
                    return;
                }
                let normal = self.is_normal_mode();
                if normal && mutating_key(key) {
                    if self.readonly {
                        return;
                    }
                    self.open_folds_touching(row, row);
                }
                // A visual operator over a closed fold opens it first,
                // like any other edit touching one.
                if self.editor.mode == EditorMode::Visual
                    && mutating_key(key)
                    && let Some(sel) = self.editor.selection.as_ref()
                {
                    let (a, b) = (sel.start().row, sel.end().row);
                    self.open_folds_touching(a, b);
                }
                if matches!(plain_char(key), Some('n' | 'N' | '*' | '#')) {
                    self.keys.jumped = true;
                }
                // A visual `i` / `a` starts an edtui text-object chord;
                // replaying it would eat the object key.
                let count = if !normal && matches!(plain_char(key), Some('i' | 'a')) {
                    1
                } else {
                    count
                };
                self.feed_edtui(key, count);
                if normal && matches!(plain_char(key), Some('o' | 'O')) {
                    self.auto_indent_open_line(plain_char(key) == Some('o'));
                }
            }
            Command::Move { motion, count } => {
                if matches!(
                    motion,
                    Motion::GotoLine(_) | Motion::SearchNext | Motion::SearchPrevious
                ) {
                    self.keys.jumped = true;
                }
                self.editor.execute(MoveBy(motion, count));
            }
            Command::Operate { op, target, count } => {
                if self.readonly && op != Operator::Yank {
                    return;
                }
                if op != Operator::Yank
                    && let Some(span) = operator_span(&mut self.editor, op, target, count)
                {
                    self.open_folds_touching(span.start.row, span.end.row);
                }
                self.editor.execute(Operate { op, target, count });
            }
            Command::Replace { ch, count } => {
                if self.readonly {
                    return;
                }
                self.open_folds_touching(row, row);
                self.editor.execute(ReplaceChars { ch, count });
            }
            Command::Join { spaces, count } => {
                if self.readonly {
                    return;
                }
                self.open_folds_touching(row, row + count.max(2) - 1);
                self.editor.execute(JoinLines { spaces, count });
            }
            Command::Z(c) => self.z_command(c),
            Command::FoldEdge { end } => self.fold_edge(end),
            Command::DisplayRow { down, count } => {
                if !self.display_row_motion(down, count) {
                    let c = if down { 'j' } else { 'k' };
                    self.feed_edtui(&KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE), count);
                }
            }
            Command::Dot { count } => self.repeat_last_change(count),
            cmd @ (Command::Reselect
            | Command::InsertLast
            | Command::ChangeJump { .. }
            | Command::DiagFloat
            | Command::HunkJump { .. }
            | Command::Percent { .. }) => self.run_pass2(cmd, key),
            other => self.run_daily(other),
        }
    }

    /// `count` display rows down / up in a wrapped buffer (`j` / `k` /
    /// `Down` / `Up` / `gj` / `gk`), with a sticky screen x. False when
    /// the logical motion applies instead: wrap off, no render yet, block
    /// mode, or the cursor in a hidden row.
    fn display_row_motion(&mut self, down: bool, count: usize) -> bool {
        let Some(geom) = self.view_geom.filter(|g| g.wrap && g.width > 0) else {
            return false;
        };
        if self.x.block.is_some() {
            return false;
        }
        let cur = self.editor.cursor;
        let want = self
            .disp_want
            .filter(|(at, rev, _)| *at == cur && *rev == self.text_rev)
            .map(|(_, _, x)| x);
        let insert = self.editor.mode == EditorMode::Insert;
        let Some((row, col, want)) = crate::wrapmotion::step(
            &self.editor.lines,
            &self.editor.hidden,
            geom,
            (cur.row, cur.col),
            want,
            down,
            count,
            insert,
        ) else {
            return false;
        };
        let to = Index2::new(row, col);
        self.editor.execute(edtui::actions::kludge::MoveTo(to));
        self.disp_want = Some((to, self.text_rev, want));
        true
    }

    /// Feed a key to edtui `count` times, as one undo group. Stops early
    /// once the key switched to insert or search (`3i` inserts once).
    fn feed_edtui(&mut self, key: &KeyEvent, count: usize) {
        let opened = count > 1 && self.editor.begin_undo_group();
        for _ in 0..count.max(1) {
            let before = self.editor.mode;
            self.send_edtui(*key);
            let now = self.editor.mode;
            if now != before && matches!(now, EditorMode::Insert | EditorMode::Search) {
                break;
            }
        }
        if opened {
            self.editor.end_undo_group();
        }
    }

    /// `.`: replay the last change's keys, as one undo group.
    fn repeat_last_change(&mut self, count: Option<usize>) {
        if self.keys.replaying || self.keys.dot.last().is_empty() {
            return;
        }
        let keys = crate::vim::with_count(self.keys.dot.last(), count);
        self.keys.replaying = true;
        let opened = self.editor.begin_undo_group();
        for k in &keys {
            self.dispatch_key(k);
        }
        // A replayed insert that never saw its Esc (it always does, as
        // recorded) would leave the grammar mid-sequence.
        self.keys.vim.reset();
        if opened {
            self.editor.end_undo_group();
        }
        self.keys.replaying = false;
    }

    // -----------------------------------------------------------------
    // Folding
    // -----------------------------------------------------------------

    /// Turn code folding on for this view (the Editor tab does; host
    /// editors don't). Requests LSP ranges straight away when attached.
    pub fn set_folding(&mut self, on: bool) {
        self.fold.enabled = on;
        self.fold.computed_rev = None;
        if on {
            self.fold.lsp_due = self.lsp.is_some().then(std::time::Instant::now);
            self.refresh_folds();
        } else {
            self.fold.state = crate::folds::FoldState::default();
            self.editor.hidden = edtui::HiddenRows::default();
        }
    }

    /// Whether folding is on for this view.
    #[must_use]
    pub fn folding(&self) -> bool {
        self.fold.enabled
    }

    /// The current folds (ranges, closed headers, source).
    #[must_use]
    pub fn folds(&self) -> &crate::folds::FoldState {
        &self.fold.state
    }

    /// How many times fold ranges were recomputed. Test hook — it is
    /// what makes "not on a cursor move" checkable.
    #[must_use]
    pub fn fold_computes(&self) -> usize {
        self.fold.computes
    }

    /// True while `z` waits for its second key (which-key level).
    #[must_use]
    pub fn z_chord_pending(&self) -> bool {
        self.keys.vim.z_pending()
    }

    /// True while `g` waits for its second key in normal mode (the
    /// which-key level).
    #[must_use]
    pub fn g_chord_pending(&self) -> bool {
        self.editor.mode == EditorMode::Normal && self.keys.vim.g_pending()
    }

    /// True when the next key belongs to something in flight here — a
    /// count, operator, find-char, `z` / `Z` chord or the `:` prompt —
    /// so a host must not take it as its own (`f<Space>` finds a space;
    /// it doesn't arm the leader). Cheap; no edtui probe.
    #[must_use]
    pub fn awaiting_key(&self) -> bool {
        self.keys.vim.is_pending() || self.z_pending || self.command.is_some()
    }

    /// Screen rows of the last render: `Some((doc_row, first_segment))`
    /// per text row, `None` past the end. Filled when folding is on.
    #[must_use]
    pub fn screen_rows(&self) -> &[Option<(usize, bool)>] {
        &self.screen_rows
    }

    /// The rect the text was drawn into last render (inside the border).
    #[must_use]
    pub fn text_area(&self) -> Rect {
        self.text_area
    }

    fn sync_hidden(&mut self) {
        self.editor.hidden = self.fold.state.hidden_rows();
    }

    /// Open closed folds whose rows intersect `from..=to`.
    fn open_folds_touching(&mut self, from: usize, to: usize) {
        if self.fold.enabled && self.fold.state.open_touching(from, to) {
            self.sync_hidden();
        }
    }

    /// Open the folds hiding `row`, if any.
    pub fn reveal_row(&mut self, row: usize) {
        if self.fold.enabled && self.fold.state.open_containing(row) {
            self.sync_hidden();
        }
    }

    /// Open the folds hiding the cursor.
    pub fn reveal_cursor(&mut self) {
        self.reveal_row(self.editor.cursor.row);
    }

    /// Put the cursor on `(row, col)` (clamped) and open any fold hiding
    /// it. Every jump — `:N`, search results, go-to-definition,
    /// workspace-search hits, DAP stops — lands through here.
    pub fn jump_to(&mut self, row: usize, col: usize) {
        let last = self.editor.lines.len().saturating_sub(1);
        let row = row.min(last);
        let len = self.editor.lines.len_col(row).unwrap_or(0);
        self.editor.cursor = Index2::new(row, col.min(len.saturating_sub(1)));
        self.reveal_cursor();
    }

    /// After a key: fold ranges follow the text, and a cursor that ended
    /// up inside a closed fold either opens it (a jump) or is shown on
    /// the fold's header (a motion).
    fn after_dispatch(&mut self) {
        self.refresh_folds();
        let jumped = std::mem::take(&mut self.keys.jumped);
        let row = self.editor.cursor.row;
        if self.editor.hidden.is_hidden(row) {
            if jumped {
                self.reveal_row(row);
            } else {
                let r = self.editor.hidden.snap(row);
                let len = self.editor.lines.len_col(r).unwrap_or(0);
                self.editor.cursor =
                    Index2::new(r, self.editor.cursor.col.min(len.saturating_sub(1)));
            }
        }
    }

    /// Recompute fold ranges if the text changed since the last compute:
    /// shift closed headers across the edit, recompute, keep the headers
    /// a range still starts at. Once per change — never per render.
    pub(crate) fn refresh_folds(&mut self) {
        if !self.fold.enabled || self.fold.computed_rev == Some(self.text_rev) {
            return;
        }
        // A key's edit re-hashes its rows only; anything else all of them.
        // The hashes are the last compute's even when something since
        // asked for a recompute (an LSP answer, a tab width): the log
        // holds every change after them.
        let edit = match self.fold_log.take_strict(self.text_rev) {
            Change::Rows(e)
                if e.old_end <= self.fold.hashes.len()
                    && self.fold.hashes.len() as isize + e.delta()
                        == self.editor.lines.len() as isize =>
            {
                Some(e)
            }
            _ => None,
        };
        // The state is the last compute's, and the edit moved no row: a
        // source whose answer cannot have moved leaves it as it is.
        let state_ok = self.fold.computed_rev.is_some();
        let same_rows = edit.is_some_and(|e| e.delta() == 0);
        let hashes = match edit {
            Some(e) => {
                let mut h = Vec::with_capacity(self.editor.lines.len());
                h.extend_from_slice(&self.fold.hashes[..e.first]);
                h.extend((e.first..e.new_end).map(|r| {
                    crate::syntax::hash_chars(
                        self.editor
                            .lines
                            .get(edtui::RowIndex::new(r))
                            .map_or(&[][..], Vec::as_slice),
                    )
                }));
                h.extend_from_slice(&self.fold.hashes[e.old_end..]);
                h
            }
            _ => crate::folds::line_hashes(&self.editor.lines),
        };
        if self.fold.computed_rev.is_some() && hashes != self.fold.hashes {
            let (first, delta) = crate::folds::first_change(&self.fold.hashes, &hashes);
            self.fold.state.shift_for_edit(first, delta);
            if self.fold.lsp_ranges.is_some() && !same_rows {
                // Stale until the next answer; keep them aligned (with no
                // row moved, nothing to align).
                self.fold.lsp_ranges = Some(self.fold.state.ranges.clone());
            }
            if self.lsp.is_some() {
                self.fold.lsp_due =
                    Some(std::time::Instant::now() + std::time::Duration::from_millis(500));
            }
        }
        self.fold.hashes = hashes;
        let tab_width = if self.fold.tab_width == 0 {
            4
        } else {
            self.fold.tab_width
        };
        // `None`: a fallback whose ranges did not move - the state (and
        // the hidden rows) are already what setting them would give.
        let next = match &self.fold.lsp_ranges {
            // The server's ranges, already set and not shifted.
            Some(_) if state_ok && same_rows && self.fold.state.source == FoldSource::Lsp => {
                self.fold.fallback_cache = None;
                None
            }
            Some(r) => {
                self.fold.fallback_cache = None;
                Some((r.clone(), FoldSource::Lsp))
            }
            None if matches!(self.syntax_ext.as_deref(), Some("md" | "markdown")) => self
                .fallback_fold_ranges(crate::folds::FallbackKind::Markdown, edit, state_ok)
                .map(|r| (r, FoldSource::Markdown)),
            None => self
                .fallback_fold_ranges(
                    crate::folds::FallbackKind::Indent(tab_width.max(1)),
                    edit,
                    state_ok,
                )
                .map(|r| (r, FoldSource::Indent)),
        };
        self.fold.computes += 1;
        self.fold.computed_rev = Some(self.text_rev);
        if let Some((ranges, source)) = next {
            self.fold.state.set_ranges(ranges, source);
            self.sync_hidden();
        }
    }

    /// The fallback fold ranges (`indent_folds` / `markdown_folds`) for
    /// the text now. When `edit` (since the last compute) is known, from
    /// the last compute's row signatures: only the edit's rows are measured
    /// again, and a change that moved no row and no signature (typing
    /// inside a line) leaves the ranges as they are: `None` when the state
    /// set from them last time stands (`state_ok`), else the same ranges.
    fn fallback_fold_ranges(
        &mut self,
        kind: crate::folds::FallbackKind,
        edit: Option<RowEdit>,
        state_ok: bool,
    ) -> Option<Vec<crate::folds::FoldRange>> {
        let lines = &self.editor.lines;
        let row = |r: usize| {
            lines
                .get(edtui::RowIndex::new(r))
                .map_or(&[][..], Vec::as_slice)
        };
        if let (Some(e), Some(c)) = (edit, self.fold.fallback_cache.as_mut())
            && c.kind == kind
            && e.old_end <= c.sigs.len()
            && c.sigs.len() as isize + e.delta() == lines.len() as isize
        {
            let fresh: Vec<u32> = (e.first..e.new_end).map(|r| kind.sig(row(r))).collect();
            if e.delta() == 0 && c.sigs[e.first..e.old_end] == fresh[..] {
                return (!state_ok).then(|| c.ranges.clone());
            }
            c.sigs.splice(e.first..e.old_end, fresh);
            c.ranges = kind.ranges(&c.sigs);
            return Some(c.ranges.clone());
        }
        let sigs: Vec<u32> = (0..lines.len()).map(|r| kind.sig(row(r))).collect();
        let ranges = kind.ranges(&sigs);
        self.fold.fallback_cache = Some(crate::folds::FoldCache {
            kind,
            sigs,
            ranges: ranges.clone(),
        });
        Some(ranges)
    }

    /// Drain LSP folding-range answers and fire the debounced request.
    /// Called from the host's `Tab::poll`, never from `render`. Returns
    /// whether the folds changed (so the host redraws).
    pub fn poll_folds(&mut self) -> bool {
        if !self.fold.enabled {
            return false;
        }
        let mut changed = false;
        if let Some(doc) = self.lsp.as_mut() {
            let answer = doc.poll_folding_ranges();
            if self
                .fold
                .lsp_due
                .is_some_and(|t| std::time::Instant::now() >= t)
            {
                self.fold.lsp_due = None;
                doc.request_folding_ranges();
            }
            if let Some(answer) = answer {
                self.apply_lsp_folds(answer);
                changed = true;
            }
        }
        changed
    }

    /// Take an LSP `foldingRange` answer. `None` (the server doesn't
    /// fold, or the request failed) falls back to indent / markdown.
    fn apply_lsp_folds(&mut self, answer: Option<Vec<lsp_types::FoldingRange>>) {
        self.fold.lsp_ranges = answer.map(|r| crate::folds::from_lsp(&r));
        self.fold.computed_rev = None;
        self.refresh_folds();
    }

    /// `z` + key: folds, and the `zz` / `zt` / `zb` scrolls.
    fn z_command(&mut self, c: char) {
        let row = self.editor.cursor.row;
        match c {
            'z' | 't' | 'b' => {
                let height = self.text_area.height.max(1) as usize;
                let len = self.editor.lines.len();
                let hidden = &self.editor.hidden;
                let row = hidden.snap(row);
                let top = match c {
                    't' => row,
                    'b' => hidden.step(row, height - 1, true, len),
                    _ => hidden.step(row, (height - 1) / 2, true, len),
                };
                let x = self.editor.viewport_offset().0;
                self.editor.set_viewport_offset(x, top);
                return;
            }
            'a' | 'o' | 'c' | 'v' | 'R' | 'M' | 'j' | 'k' | 'J' | 'K' if !self.fold.enabled => {
                self.set_status_info("folding is off in this editor");
                return;
            }
            _ => {}
        }
        let st = &mut self.fold.state;
        match c {
            'a' => match st.innermost_closed_containing(row) {
                Some(f) => {
                    st.closed.remove(&f.start);
                }
                None => match st.innermost_open_containing(row) {
                    Some(f) => {
                        st.closed.insert(f.start);
                    }
                    None => self.status = Some(("no fold at cursor".into(), StatusKind::Info)),
                },
            },
            'o' => match st.innermost_closed_containing(row) {
                Some(f) => {
                    st.closed.remove(&f.start);
                }
                None if st.innermost_containing(row).is_none() => {
                    self.status = Some(("no fold at cursor".into(), StatusKind::Info));
                }
                None => {}
            },
            'c' => match st.innermost_open_containing(row) {
                Some(f) => {
                    st.closed.insert(f.start);
                }
                None if st.innermost_containing(row).is_none() => {
                    self.status = Some(("no fold at cursor".into(), StatusKind::Info));
                }
                None => {}
            },
            'R' => st.open_all(),
            'M' => st.close_all(),
            // Every fold is closed? Still one keystroke per header: the
            // hops only land on headers that are on screen.
            'v' => {
                // Open every fold the cursor is in, its own header's too.
                if !st.open_touching(row, row) {
                    self.status = Some(("no closed fold at cursor".into(), StatusKind::Info));
                }
            }
            'j' | 'k' | 'J' | 'K' => {
                let closed_only = c.is_uppercase();
                let next = if c.eq_ignore_ascii_case(&'j') {
                    st.next_header(row, closed_only)
                } else {
                    st.prev_header(row, closed_only)
                };
                match next {
                    Some(r) => self.editor.cursor = Index2::new(r, 0),
                    None => {
                        let what = if closed_only { "closed fold" } else { "fold" };
                        let dir = if c.eq_ignore_ascii_case(&'j') {
                            "below"
                        } else {
                            "above"
                        };
                        self.status = Some((format!("no {what} {dir}"), StatusKind::Info));
                    }
                }
            }
            // Anything else just cancels the chord.
            _ => return,
        }
        self.sync_hidden();
        // Closing a fold around the cursor puts it on the header.
        let r = self.editor.cursor.row;
        if self.editor.hidden.is_hidden(r) {
            self.editor.cursor = Index2::new(self.editor.hidden.snap(r), 0);
        }
    }

    /// `]z` / `[z`: to the last line / the header of the innermost open
    /// fold around the cursor.
    fn fold_edge(&mut self, end: bool) {
        if !self.fold.enabled {
            self.set_status_info("folding is off in this editor");
            return;
        }
        let row = self.editor.cursor.row;
        let st = &self.fold.state;
        let to = if end {
            st.open_fold_end(row)
        } else {
            st.open_fold_start(row)
        };
        match to {
            Some(r) => {
                self.editor.cursor = Index2::new(r, 0);
                // An open fold's last line can still sit in a closed
                // inner fold; snap like any other motion.
                if self.editor.hidden.is_hidden(r) {
                    self.editor.cursor = Index2::new(self.editor.hidden.snap(r), 0);
                }
            }
            None => self.status = Some(("no open fold at cursor".into(), StatusKind::Info)),
        }
    }

    /// Drain the LSP's streamed answers: diagnostics, completion, hover,
    /// signature help, code actions. Call from the host's `Tab::poll`,
    /// never from `render` (the shell only draws within a settle window
    /// of a change, so an answer drained there waits for a keypress).
    /// True when anything arrived. The go-to family and the other
    /// requests drain in [`Buffer::poll_lsp_requests`].
    pub fn refresh_lsp(&mut self) -> bool {
        let Some(doc) = self.lsp.as_mut() else {
            return false;
        };
        let mut got = false;
        if doc.poll_diagnostics() {
            got = true;
            rebuild_highlights(
                &mut self.editor,
                doc.diagnostics(),
                &self.dap_breakpoints,
                self.dap_exec_line,
            );
        }
        if let Some(items) = doc.poll_completion() {
            got = true;
            if items.is_empty() {
                self.completion = None;
            } else {
                let prev = self.completion.as_ref().map(|c| c.selected).unwrap_or(0);
                let selected = prev.min(items.len() - 1);
                self.completion = Some(CompletionUi { items, selected });
            }
        }
        if let Some(h) = doc.poll_hover() {
            got = true;
            let text = h.as_ref().map(render_hover_contents).unwrap_or_default();
            if text.trim().is_empty() {
                self.status = Some(("no hover information here".into(), StatusKind::Info));
            } else {
                self.hover = Some(HoverUi { text });
                self.status = None;
            }
        }
        if let Some(sh) = doc.poll_signature_help() {
            got = true;
            self.signature_help = build_signature_help_ui(&sh);
        }
        if let Some(actions) = doc.poll_code_actions() {
            got = true;
            if actions.is_empty() {
                self.code_actions = None;
                self.status = Some(("no code actions".into(), StatusKind::Info));
            } else {
                self.code_actions = Some(CodeActionUi {
                    items: actions,
                    selected: 0,
                });
            }
        }
        got
    }

    /// Go to definition at the cursor (`gd`, `<leader> r d`): the answer,
    /// or why there is none, comes out of [`Buffer::poll_lsp_requests`]
    /// as an [`LspAnswer::Goto`].
    pub fn request_definition(&mut self) {
        self.request_goto(kludge_lsp::Goto::Definition);
    }

    /// Fire `textDocument/codeAction` at the cursor. Same lifecycle as
    /// completion: response → popup → Up/Down/Enter to apply.
    pub fn request_code_actions(&mut self) {
        let (row, col) = self.lsp_position_at_cursor();
        if let Some(doc) = self.lsp.as_mut() {
            doc.request_code_actions(row, col);
            self.set_status_info("code actions...");
        } else {
            self.set_status_info("no LSP for this buffer");
        }
    }

    /// `(line, utf16_col)` for the editor's current cursor — the form
    /// LSP requests want by default. All `request_*` paths funnel
    /// through here so non-ASCII source produces correct positions.
    fn lsp_position_at_cursor(&self) -> (u32, u32) {
        let row = self.editor.cursor.row;
        let col = self.editor.cursor.col;
        (
            row as u32,
            char_col_to_utf16(&self.editor.lines, row, col),
        )
    }

    /// Apply a CodeAction's embedded WorkspaceEdit. v1 scope: only
    /// edits targeting THIS buffer's URI are applied. Cross-file edits
    /// surface a clear skip status — the user can re-run from the
    /// other buffer.
    fn apply_code_action(&mut self, action: &lsp_types::CodeAction) {
        use lsp_types::Url;
        let Some(edit) = action.edit.as_ref() else {
            self.status = Some((
                "code action has no edit (commands not supported yet)".into(),
                StatusKind::Error,
            ));
            return;
        };
        let Some(changes) = edit.changes.as_ref() else {
            self.status = Some((
                "code action uses document_changes - not supported yet".into(),
                StatusKind::Error,
            ));
            return;
        };

        let my_uri = Url::from_file_path(&self.path).ok();
        let mut applied = 0usize;
        let mut skipped_other_files = 0usize;
        for (uri, edits) in changes.iter() {
            if Some(uri) != my_uri.as_ref() {
                skipped_other_files += edits.len();
                continue;
            }
            // Apply in reverse-document order so earlier ranges keep
            // their positions valid as later text is rewritten.
            let mut sorted = edits.clone();
            sorted.sort_by(|a, b| {
                b.range
                    .start
                    .line
                    .cmp(&a.range.start.line)
                    .then_with(|| b.range.start.character.cmp(&a.range.start.character))
            });
            for te in sorted {
                let char_range = lsp_range_to_char_range(&self.editor.lines, te.range);
                let new_cursor = replace_range_in_lines(&mut self.editor.lines, char_range, &te.new_text);
                self.decor_dirty.unknown();
                self.editor.cursor = new_cursor;
                applied += 1;
            }
        }

        if applied > 0 {
            self.text_rev += 1;
            self.refresh_folds();
            let new_text = String::from(self.editor.lines.clone());
            self.dirty = new_text != self.original_text;
            self.publish_shared(&new_text);
            self.lsp_changed(&new_text);
            self.last_sent_text = new_text;
        }

        let title = action.title.as_str();
        let msg = match (applied, skipped_other_files) {
            (0, 0) => format!("\"{title}\": no edits"),
            (n, 0) => format!("\"{title}\": applied {n} edit(s)"),
            (0, m) => format!("\"{title}\": {m} edit(s) target other files - open them and re-run"),
            (n, m) => format!("\"{title}\": applied {n}, skipped {m} (other files)"),
        };
        self.status = Some((msg, StatusKind::Info));
    }

    pub fn set_status_info(&mut self, msg: &str) {
        self.status = Some((msg.to_string(), StatusKind::Info));
    }

    /// Apply a completion item: replace the appropriate range with the
    /// item's text, move the cursor to the end of the inserted text,
    /// notify the LSP, and recompute dirty state.
    fn accept_completion(&mut self, item: &CompletionItem) {
        let cursor = self.editor.cursor;
        let row = cursor.row as u32;
        let col = cursor.col as u32;

        // Resolve the (range, new_text) pair. Prefer the server's own
        // text edit when present — rust-analyzer in particular embeds
        // the exact range to replace, including any prefix the user has
        // typed. Otherwise fall back to "replace the identifier
        // immediately before the cursor".
        let (range, new_text) = match item.text_edit.as_ref() {
            Some(CompletionTextEdit::Edit(te)) => (
                lsp_range_to_char_range(&self.editor.lines, te.range),
                te.new_text.clone(),
            ),
            Some(CompletionTextEdit::InsertAndReplace(ire)) => (
                lsp_range_to_char_range(&self.editor.lines, ire.replace),
                ire.new_text.clone(),
            ),
            None => {
                let text = item
                    .insert_text
                    .clone()
                    .unwrap_or_else(|| item.label.clone());
                let word_start = current_word_start_col(&self.editor.lines, cursor.row, cursor.col);
                let range = lsp_types::Range {
                    start: lsp_types::Position {
                        line: row,
                        character: word_start as u32,
                    },
                    end: lsp_types::Position {
                        line: row,
                        character: col,
                    },
                };
                (range, text)
            }
        };

        // `insertTextFormat = 2`: a snippet - its stops become a session
        // (`Tab` / `S-Tab` walk them, typing fills a placeholder).
        let new_cursor = if item.insert_text_format == Some(lsp_types::InsertTextFormat::SNIPPET) {
            self.insert_snippet(range, &new_text)
        } else {
            replace_range_in_lines(&mut self.editor.lines, range, &new_text)
        };
        self.decor_dirty.unknown();
        self.text_rev += 1;
        self.editor.cursor = new_cursor;
        self.refresh_folds();

        let new_text_str = String::from(self.editor.lines.clone());
        self.dirty = new_text_str != self.original_text;
        self.publish_shared(&new_text_str);
        self.lsp_changed(&new_text_str);
        self.last_sent_text = new_text_str;
    }

    fn execute_command(&mut self, cmd: &str) -> EditOutcome {
        // `:NN` — jump to absolute line number (1-based, vim style).
        // `:$` — jump to the last line.
        // Works in both host-persisted and normal buffers since it's
        // pure cursor movement and doesn't touch the on-disk path.
        if let Some(rest) = cmd.strip_prefix(':') {
            let trimmed = rest.trim();
            let target_row: Option<usize> = if trimmed == "$" {
                Some(self.editor.lines.len().saturating_sub(1))
            } else if let Ok(n) = trimmed.parse::<usize>() {
                // 1-based → 0-based; clamp to the last row.
                let last = self.editor.lines.len().saturating_sub(1);
                Some(n.saturating_sub(1).min(last))
            } else {
                None
            };
            if let Some(row) = target_row {
                let from = self.editor.cursor;
                self.jump_to(row, 0);
                if self.editor.cursor != from {
                    self.note_jump(from);
                }
                return EditOutcome::Continue;
            }
        }

        // Host-persisted buffers (Notes-tab-style) skip the built-in
        // file-write path entirely. `:w` flags the buffer clean and
        // status-messages; `:wq` / `:x` emit `Quit { force: false }`
        // immediately so the host can read text via `Buffer::text`
        // and persist however it likes (a database, network, …).
        if self.host_persistence {
            match cmd {
                ":w" | ":write" => {
                    // The host writes on `Quit { force: false }`, not
                    // on `:w` — but vim users hit `:w` for a save-only
                    // checkpoint all the time. Mark the buffer clean
                    // so it stops nagging, and surface a status hint.
                    self.dirty = false;
                    self.status = Some((
                        "use :wq to persist (host-managed)".into(),
                        StatusKind::Info,
                    ));
                    return EditOutcome::Continue;
                }
                ":wq" | ":x" => {
                    self.dirty = false;
                    return EditOutcome::Quit { force: false };
                }
                ":q" => {
                    if self.has_unsaved_changes() {
                        self.status = Some((
                            "no write since last change (use :q! to discard)".into(),
                            StatusKind::Error,
                        ));
                        return EditOutcome::Continue;
                    }
                    return EditOutcome::Quit { force: false };
                }
                ":q!" => return EditOutcome::Quit { force: true },
                _ => {}
            }
        }
        // `:w` and `:w <path>` (save-as).
        if cmd == ":w" || cmd == ":write" {
            self.save();
            return EditOutcome::Continue;
        }
        if let Some(rest) = cmd
            .strip_prefix(":w ")
            .or_else(|| cmd.strip_prefix(":write "))
            .or_else(|| cmd.strip_prefix(":saveas "))
        {
            let target = rest.trim();
            if target.is_empty() {
                self.status = Some((":w needs a path".into(), StatusKind::Error));
                return EditOutcome::Continue;
            }
            self.path = PathBuf::from(target);
            // Recompute syntax extension for the new name so highlighting
            // updates after `:w foo.rs` on a scratch.
            self.syntax_ext = self
                .path
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_lowercase());
            self.save();
            return EditOutcome::Continue;
        }
        match cmd {
            ":q" => {
                if self.has_unsaved_changes() {
                    self.status = Some((
                        "no write since last change (use :q! to override)".into(),
                        StatusKind::Error,
                    ));
                    EditOutcome::Continue
                } else {
                    EditOutcome::Quit { force: false }
                }
            }
            ":q!" => EditOutcome::Quit { force: true },
            ":wq" | ":x" => {
                if self.save() {
                    EditOutcome::Quit { force: false }
                } else {
                    EditOutcome::Continue
                }
            }
            ":e!" | ":edit!" => {
                self.reload_from_disk();
                EditOutcome::Continue
            }
            ":open" => {
                if self.dirty && !self.save() {
                    return EditOutcome::Continue;
                }
                let (program, mut args) = editor_command();
                args.push(self.path.display().to_string());
                let cwd = self
                    .path
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| PathBuf::from("."));
                EditOutcome::QuitAndRun(TabAction::SuspendAndRun {
                    program,
                    args,
                    cwd,
                })
            }
            // Markdown formatting affordances. Useful in any markdown
            // context — Notes, git commit messages, PR bodies — so
            // they live on the Buffer rather than per-tab. Each is a
            // pure rewrite of the line under the cursor; no special
            // selection handling for v1.
            ":heading" | ":head" | ":H" => {
                let (new_line, new_col) =
                    cycle_heading_prefix(&self.current_line_text());
                self.replace_current_line(&new_line, new_col);
                EditOutcome::Continue
            }
            ":list" | ":li" | ":L" => {
                let (new_line, new_col) =
                    toggle_bullet_prefix(&self.current_line_text());
                self.replace_current_line(&new_line, new_col);
                EditOutcome::Continue
            }
            ":check" | ":chk" | ":C" => {
                let (new_line, new_col) =
                    cycle_checkbox_prefix(&self.current_line_text());
                self.replace_current_line(&new_line, new_col);
                EditOutcome::Continue
            }
            ":reg" | ":registers" => {
                self.status = Some((self.x.registers.listing(), StatusKind::Info));
                EditOutcome::Continue
            }
            ":link" | ":ln" | ":K" => {
                // Insert `[text](url)` at the cursor and place the
                // caret on the `t` of `text` so the user can
                // immediately type a label.
                self.insert_link_template();
                EditOutcome::Continue
            }
            other => {
                if let Some(rest) = other.strip_prefix(':')
                    && (self.try_line_ex(rest) || self.try_substitute(rest))
                {
                    return EditOutcome::Continue;
                }
                EditOutcome::Command(other.to_string())
            }
        }
    }

    /// Read the line under the cursor as a `String`. Empty if the
    /// cursor row is past the end of the buffer.
    fn current_line_text(&self) -> String {
        let text = String::from(self.editor.lines.clone());
        let row = self.editor.cursor.row;
        text.split('\n')
            .nth(row)
            .map(String::from)
            .unwrap_or_default()
    }

    /// Replace the entire current line with `new_text` and seek the
    /// cursor to (current_row, `new_col`). Clamps to the row count
    /// and the new line's char length.
    fn replace_current_line(&mut self, new_text: &str, new_col: usize) {
        let buf = String::from(self.editor.lines.clone());
        let mut lines: Vec<&str> = buf.split('\n').collect();
        let row = self.editor.cursor.row.min(lines.len().saturating_sub(1));
        // Edge case: buffer is one empty line; ensure index is valid.
        if lines.is_empty() {
            lines.push("");
        }
        let mut out = String::new();
        for (i, line) in lines.iter().enumerate() {
            if i > 0 {
                out.push('\n');
            }
            if i == row {
                out.push_str(new_text);
            } else {
                out.push_str(line);
            }
        }
        self.editor.lines = edtui::Lines::from(out.as_str());
        self.decor_dirty.unknown();
        self.editor.cursor.row = row;
        self.editor.cursor.col = new_col.min(new_text.chars().count());
        self.dirty = true;
        self.text_rev += 1;
        self.refresh_folds();
    }

    /// Insert `[text](url)` at the cursor and seek the caret onto
    /// the `t` of `text`. Doesn't touch any surrounding characters.
    fn insert_link_template(&mut self) {
        const TEMPLATE: &str = "[text](url)";
        let buf = String::from(self.editor.lines.clone());
        let mut lines: Vec<String> = buf.split('\n').map(String::from).collect();
        if lines.is_empty() {
            lines.push(String::new());
        }
        let row = self.editor.cursor.row.min(lines.len() - 1);
        let line = &mut lines[row];
        let col = self.editor.cursor.col.min(line.chars().count());
        let mut new_line = String::with_capacity(line.len() + TEMPLATE.len());
        for (i, ch) in line.chars().enumerate() {
            if i == col {
                new_line.push_str(TEMPLATE);
            }
            new_line.push(ch);
        }
        if col >= line.chars().count() {
            new_line.push_str(TEMPLATE);
        }
        *line = new_line;
        let joined = lines.join("\n");
        self.editor.lines = edtui::Lines::from(joined.as_str());
        self.decor_dirty.unknown();
        self.editor.cursor.row = row;
        // Land the cursor on the `t` of `text` — one past `[`.
        self.editor.cursor.col = col + 1;
        self.dirty = true;
        self.text_rev += 1;
        self.refresh_folds();
    }

    fn save(&mut self) -> bool {
        self.write_file().is_ok()
    }

    /// Write the buffer to its file exactly as `:w` does (save rules, the
    /// shared-document publish, format on save); `Err` is the reason, also
    /// left on the status line. The host's `:wa` calls it per buffer.
    pub fn write_file(&mut self) -> Result<(), String> {
        if self.readonly {
            self.status = Some(("read-only buffer".into(), StatusKind::Error));
            return Err("read-only buffer".into());
        }
        if self.is_scratch() {
            self.status = Some((
                "scratch buffer - use `:w <path>` to save it under a name".into(),
                StatusKind::Error,
            ));
            return Err("scratch buffer".into());
        }
        // `[editor] trim_trailing` / `.editorconfig`: trimmed in the buffer
        // (one undo step); the final newline and line endings only on disk.
        self.trim_before_save();
        let text = String::from(self.editor.lines.clone());
        let disk = self.disk_text(&text);
        match fs::write(&self.path, &disk) {
            Ok(()) => {
                // Our own write is not a change on disk.
                self.disk_stamp = disk::stamp_of(&self.path);
                self.original_text = text.clone();
                self.dirty = false;
                // Other views of this file are still showing it as
                // modified until they hear the save landed.
                self.publish_shared(&text);
                self.status = Some((
                    format!("\"{}\" written", self.path.display()),
                    StatusKind::Info,
                ));
                self.after_save();
                Ok(())
            }
            Err(e) => {
                self.status = Some((format!("write failed: {e}"), StatusKind::Error));
                Err(e.to_string())
            }
        }
    }

    /// Render the buffer into `area`. Lighter chrome — a thin border for
    /// pane separation, no per-pane title; file path lives in the modeline
    /// at the bottom along with mode, line:col, git branch, and LSP
    /// diagnostics. Inherits the terminal palette.
    pub fn render(&mut self, frame: &mut Frame, area: Rect) {
        // Subtle border just for pane separation. Color picked by the
        // host (focused vs. unfocused) via Buffer::render_with_focus —
        // direct callers default to a quiet DarkGray. The host (EditorTab)
        // calls render_with_focus to bump it for the active pane.
        self.render_with_focus(frame, area, false)
    }

    /// Render with every decoration off. This is what the git commit /
    /// PR / notes inline editors use — a commit box full of `·` is noise.
    pub fn render_with_focus(&mut self, frame: &mut Frame, area: Rect, focused: bool) {
        self.render_with_opts(frame, area, focused, &RenderOpts::default());
    }

    /// The auto-detected indent width, memoised on `(tab_width, width)`.
    fn auto_indent_width(&mut self, tab_width: usize) -> usize {
        if let Some((tw, w)) = self.indent_width_cache
            && tw == tab_width
        {
            return w;
        }
        let w = decorations::detect_indent_width(&self.editor.lines, tab_width);
        self.indent_width_cache = Some((tab_width, w));
        self.indent_width_computes += 1;
        w
    }

    /// How many times the indent width was recomputed. Test hook — it
    /// is what makes "not once per render" checkable.
    #[must_use]
    pub fn indent_width_computes(&self) -> usize {
        self.indent_width_computes
    }

    /// Re-resolve the grammar when the path / extension hint changed, or
    /// the text did (a shebang can appear on line 1). The caller then
    /// drops (or redoes) the cached rows the change touched.
    fn refresh_syntax(&mut self, text_dirty: bool) {
        let same_key = matches!(
            &self.syntax_resolved_for,
            Some((ext, path)) if *ext == self.syntax_ext && *path == self.path
        );
        if text_dirty || !same_key {
            let first_line: String = self
                .editor
                .lines
                .get(edtui::RowIndex::new(0))
                .map(|r| r.iter().collect())
                .unwrap_or_default();
            // Plain mode (a large file): no grammar at all.
            let syntax = if self.p2.plain.is_some() {
                None
            } else {
                self.syntax_ext
                    .as_deref()
                    .and_then(crate::syntax::syntax_for_ext)
                    .or_else(|| crate::syntax::syntax_for(&self.path, &first_line))
            };
            self.syntax_cache.set_syntax(syntax);
            if !same_key {
                self.syntax_resolved_for = Some((self.syntax_ext.clone(), self.path.clone()));
            }
        }
    }

    /// Lines parsed by the syntax cache so far. Test hook — it is what
    /// makes "a cursor move re-parses nothing" checkable.
    #[must_use]
    pub fn syntax_parses(&self) -> usize {
        self.syntax_cache.parses()
    }

    /// Rows that currently hold materialised syntax spans. Test hook — it
    /// is what makes "spans follow the screen, not the file" checkable.
    #[must_use]
    pub fn syntax_span_rows(&self) -> usize {
        self.syntax_cache.span_rows()
    }

    /// Drop the render caches a detached session doesn't need: syntax
    /// spans, the bracket prefix table, the gutter's screen rows and —
    /// when no fold is closed, so nothing depends on them — the fold
    /// ranges. Text, cursor, mode and closed folds stay; the next render
    /// (or key) rebuilds the rest.
    pub fn shed_caches(&mut self) {
        self.seen_lines = None;
        self.syntax_cache.shed();
        self.bracket_cache.shed();
        self.indent_width_cache = None;
        self.screen_rows = Vec::new();
        if self.fold.enabled && self.fold.state.closed.is_empty() {
            self.fold.state.ranges = Vec::new();
            self.fold.hashes = Vec::new();
            self.fold.fallback_cache = None;
            self.fold.computed_rev = None;
        }
    }

    /// Render with the Editor tab's decorations applied.
    ///
    /// Two passes: style-only decorations go in as `edtui` highlights
    /// before the `EditorView` render, glyph decorations are a post-pass
    /// over the cells afterwards. See `crate::decorations`.
    pub fn render_with_opts(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        focused: bool,
        opts: &RenderOpts,
    ) {
        // Border stays a quiet DarkGray regardless of focus — the
        // focus indicator lives in the modeline's mode-badge background
        // colour, which is already vivid when focused and grey when
        // not. A bright magenta border on top of that was too loud.
        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::DarkGray));
        let inner = block.inner(area);
        frame.render_widget(block, area);

        let layout = Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).split(inner);

        // Disable edtui's built-in status line — the kludge modeline below
        // is the single source of mode/path/git info, so the duplicate "--
        // INSERT --" overlay would just add noise.
        let mut theme = EditorTheme::default()
            .base(Style::default())
            .line_numbers_style(Style::default().fg(Color::DarkGray))
            .hide_status_line();
        // Insert mode in the pane with the keys gets the real terminal
        // cursor (placed after the render), so edtui's painted block
        // would be a second cursor on the same cell. Normal / visual
        // keep the block, vim-like.
        let real_cursor = self.wants_real_cursor(focused);
        if real_cursor && matches!(self.editor.mode, EditorMode::Insert) {
            theme = theme.cursor_style(Style::default());
        }

        // Consume the dirty flag once, before either pass: which passes
        // run depends on `opts`, so clearing it inside one of them left
        // the other's cache stale whenever that pass was switched off.
        let change = self.decor_dirty.take(self.text_rev);
        let text_dirty = change != Change::Clean;
        if text_dirty {
            self.indent_width_cache = None;
        }
        self.refresh_syntax(text_dirty);
        match change {
            Change::Clean => {}
            // A key's edit: both caches redo its rows and stop where the
            // state after them matches what was there.
            Change::Rows(e) => {
                self.syntax_cache.edit_rows(&self.editor.lines, e);
                let ext = self.syntax_ext.clone();
                self.bracket_cache
                    .edit_rows(&self.editor.lines, ext.as_deref(), e);
            }
            // Rows the syntax prefix proves unchanged keep their bracket
            // states; everything below rescans lazily.
            Change::Unknown => {
                let unchanged = self.syntax_cache.invalidate_changed(&self.editor.lines);
                self.bracket_cache.mark_dirty_from(unchanged);
            }
        }
        if self.fold.enabled {
            // The indent fallback measures tabs at the pane's tab width.
            if self.fold.tab_width != opts.tab_width {
                self.fold.tab_width = opts.tab_width;
                self.fold.computed_rev = None;
            }
            self.refresh_folds();
        }
        self.text_area = layout[0];
        self.view_geom = Some(crate::wrapmotion::ViewGeom {
            width: layout[0].width as usize,
            tab_width: opts.tab_width,
            wrap: opts.wrap,
            break_indent: opts.break_indent && opts.wrap,
        });
        // `scrolloff`: settle the viewport before edtui looks at it (edtui
        // only scrolls when the cursor is off screen).
        if opts.scrolloff > 0 {
            self.apply_scrolloff(opts.scrolloff, layout[0].height as usize);
        }

        // The viewport offset is last frame's; pad the window by a
        // screen so a scroll doesn't leave a row undecorated.
        let height = layout[0].height as usize;
        let top = self.editor.viewport_offset().1;
        let rows = top.saturating_sub(height)..top.saturating_add(height * 2);

        // Style-only decorations ride in as highlights. Built against the
        // buffer's own highlights (diagnostics, DAP) so those keep
        // priority.
        let mut extra = if opts.highlight_pass_needed() {
            let ext = self.syntax_ext.clone();
            decorations::decoration_highlights(
                &self.editor,
                opts,
                focused,
                rows.clone(),
                ext.as_deref(),
                &mut self.bracket_cache,
                &self.editor.highlights,
            )
        } else {
            Vec::new()
        };

        // Block-mode rectangle and the `:s///c` match: style-only overlays,
        // only while those modes are up.
        extra.extend(self.daily_highlights());
        // A snippet's current placeholder.
        extra.extend(self.snippet_highlights());

        // Syntax spans + overlays flattened into one disjoint set for the
        // window, swapped in for the render and swapped back out after so
        // nothing leaks into the next frame. The window also covers the
        // cursor: edtui scrolls to it during this render, and last frame's
        // offset alone would leave a `G` jump uncoloured for a frame.
        let windows = crate::syntax_overlay::syntax_windows(
            &rows,
            self.editor.cursor.row,
            height,
            self.editor.lines.len(),
        );
        let flat = crate::syntax_overlay::flatten(
            &self.editor.lines,
            &windows,
            &mut self.syntax_cache,
            &self.editor.highlights,
            &extra,
        );
        let saved = flat.map(|f| std::mem::replace(&mut self.editor.highlights, f));
        // With `flat` in place every visible char is covered by a
        // highlight, so this plain-text highlighter only switches edtui to
        // its span-splitting path; its own Rgb foreground never shows.
        let highlighter = saved
            .as_ref()
            .map(|_| crate::syntax_overlay::splitting_highlighter());
        let view = EditorView::new(&mut self.editor)
            .theme(theme)
            .syntax_highlighter(highlighter)
            .tab_width(opts.tab_width)
            .wrap(opts.wrap)
            .break_indent(opts.break_indent && opts.wrap);
        frame.render_widget(view, layout[0]);
        if let Some(saved) = saved {
            self.editor.highlights = saved;
        }
        // The rows inlay hints are asked for (`poll_inlay`).
        self.p2.view = (self.editor.viewport_offset().1, height);

        // Glyph decorations: a post-pass over the cells edtui just drew.
        // `viewport_offset()` is read *after* the render because edtui
        // updates the viewport while rendering.
        let eol_text = self.eol_text_wanted(opts);
        let map = (opts.glyph_pass_needed() || self.fold.enabled || eol_text).then(|| {
            ScreenMap::build_full(
                &self.editor.lines,
                self.editor.viewport_offset(),
                layout[0],
                opts.wrap,
                opts.tab_width,
                &self.editor.hidden,
                opts.break_indent && opts.wrap,
            )
        });
        if let Some(map) = map.as_ref()
            && opts.glyph_pass_needed()
        {
            let indent_width = match opts.indent_width {
                IndentWidth::Fixed(n) => n,
                IndentWidth::Auto => self.auto_indent_width(opts.tab_width),
            };
            decorations::paint_glyphs(
                frame.buffer_mut(),
                layout[0],
                map,
                &self.editor,
                opts,
                focused,
                indent_width,
            );
        }
        if let Some(map) = map.as_ref()
            && self.fold.enabled
        {
            let visible = map.visible_rows();
            let tails: Vec<(usize, usize)> = self
                .fold
                .state
                .ranges
                .iter()
                .filter(|r| visible.contains(&r.start) && self.editor.hidden.is_hidden(r.start + 1))
                .filter(|r| self.fold.state.is_closed(r.start))
                .map(|r| (r.start, r.hidden_len()))
                .collect();
            decorations::paint_fold_tails(frame.buffer_mut(), layout[0], map, &tails);
            self.screen_rows = (0..layout[0].height as usize)
                .map(|y| {
                    let row = map.row(y)?;
                    let first = y == 0 || map.row(y - 1).is_none_or(|p| p.src_row != row.src_row);
                    Some((row.src_row, first))
                })
                .collect();
        }
        // Inlay hints, the line's diagnostic, a host note: after the text.
        if let Some(map) = map.as_ref()
            && eol_text
        {
            self.paint_eol_text(frame.buffer_mut(), layout[0], map, opts);
        }
        if opts.cursor_column && focused {
            self.paint_cursor_column(frame.buffer_mut(), layout[0]);
        }

        let modeline = fit_modeline(self.modeline(focused), layout[1].width as usize);
        let modeline_w = modeline.width() as u16;
        frame.render_widget(Paragraph::new(modeline), layout[1]);
        if real_cursor {
            self.place_real_cursor(frame, layout[0], layout[1], modeline_w);
        }

        // Overlay popups go on top of the buffer view. They only render in
        // the focused pane — popups in unfocused panes would just be noise.
        if focused {
            let cursor = self.editor.cursor_screen_position();
            if let Some(ui) = self.signature_help.as_ref() {
                render_signature_popup(frame, layout[0], cursor, ui);
            }
            if let Some(ui) = self.completion.as_ref() {
                render_completion_popup(frame, layout[0], cursor, ui);
            }
            if let Some(ui) = self.code_actions.as_ref() {
                render_code_actions_popup(frame, layout[0], cursor, ui);
            }
            if let Some(ui) = self.hover.as_ref() {
                render_hover_popup(frame, layout[0], cursor, &ui.text);
            }
        }
    }

    /// The real terminal cursor goes in this pane on this draw: it has
    /// the keys (`focused`, and the shell has not turned the cursor
    /// off) and is typing - insert mode, a `:` command or a `/` search.
    fn wants_real_cursor(&self, focused: bool) -> bool {
        focused
            && !kludge_tab_api::cursor::cursor_suppressed()
            && (self.command.is_some()
                || matches!(self.editor.mode, EditorMode::Insert | EditorMode::Search))
    }

    /// Place the terminal cursor: at the end of the modeline while a `:`
    /// command or `/` search is typed (both end it), else on the cell
    /// edtui drew its cursor on (which already accounts for the gutter,
    /// hidden rows and the horizontal scroll).
    fn place_real_cursor(&self, frame: &mut Frame, text: Rect, modeline: Rect, modeline_w: u16) {
        if self.command.is_some() || matches!(self.editor.mode, EditorMode::Search) {
            let x = modeline.x.saturating_add(modeline_w);
            kludge_tab_api::place_cursor(frame, modeline, x, modeline.y);
        } else if let Some(p) = self.editor.cursor_screen_position() {
            kludge_tab_api::place_cursor(frame, text, p.x, p.y);
        }
    }

    /// Build the bottom-of-pane modeline. Vim/emacs-style: mode badge,
    /// path (relative to cwd if possible), dirty marker, line:col, git
    /// branch when in a repo, LSP diagnostic counts.
    fn modeline(&self, focused: bool) -> Line<'static> {
        let mode_label = match self.editor.mode {
            EditorMode::Normal => ("NORMAL", Color::LightCyan),
            EditorMode::Insert => ("INSERT", Color::LightGreen),
            EditorMode::Visual if self.x.block.is_some() => ("V-BLOCK", Color::LightYellow),
            EditorMode::Visual => ("VISUAL", Color::LightYellow),
            EditorMode::Search => ("SEARCH", Color::LightMagenta),
        };
        let mut spans: Vec<Span<'static>> = Vec::new();
        let mode_bg = if focused { mode_label.1 } else { Color::DarkGray };
        spans.push(Span::styled(
            format!(" {} ", mode_label.0),
            Style::default().fg(Color::Black).bg(mode_bg).bold(),
        ));
        spans.push(Span::raw(" "));

        // Path: relative to cwd when possible.
        let path_label = display_path(&self.path);
        let path_color = if focused { Color::Gray } else { Color::DarkGray };
        spans.push(Span::styled(path_label, Style::default().fg(path_color)));
        if self.dirty {
            spans.push(Span::styled(
                " [+]",
                Style::default().fg(Color::LightYellow).bold(),
            ));
        }
        if self.readonly {
            spans.push(Span::styled(
                " read-only",
                Style::default().fg(Color::DarkGray),
            ));
        }
        spans.push(Span::raw("  "));

        // Cursor row:col (1-based for human eyes).
        let row = self.editor.cursor.row + 1;
        let col = self.editor.cursor.col + 1;
        spans.push(Span::styled(
            format!("{row}:{col}"),
            Style::default().fg(Color::DarkGray),
        ));

        if let Some(r) = self.x.macro_rec.recording() {
            spans.push(Span::raw("  "));
            spans.push(Span::styled(
                format!("recording @{r}"),
                Style::default().fg(Color::LightRed).bold(),
            ));
        }
        if let Some(bytes) = self.p2.plain {
            spans.push(Span::raw("  "));
            spans.push(Span::styled(
                format!(
                    "large file ({:.1} MB): plain mode",
                    bytes as f64 / (1024.0 * 1024.0)
                ),
                Style::default().fg(Color::LightYellow),
            ));
        }
        if self.p2.snippet.is_some() {
            spans.push(Span::raw("  "));
            spans.push(Span::styled(
                "snippet: Tab next",
                Style::default().fg(Color::LightCyan),
            ));
        }

        // Git branch.
        if let Some(branch) = &self.git_branch {
            spans.push(Span::raw("  "));
            spans.push(Span::styled(
                format!("git:{branch}"),
                Style::default().fg(Color::LightMagenta),
            ));
        }

        // Where the fold ranges came from (Editor only — folding is off
        // in the host editors, which keep their exact look).
        if self.fold.enabled && !self.fold.state.ranges.is_empty() {
            spans.push(Span::raw("  "));
            spans.push(Span::styled(
                self.fold.state.source.label(),
                Style::default().fg(Color::DarkGray),
            ));
        }

        // LSP diagnostics.
        if let Some(doc) = self.lsp.as_ref() {
            let (errs, warns) = count_diagnostics(doc.diagnostics());
            spans.push(Span::raw("  "));
            if errs > 0 {
                spans.push(Span::styled(
                    format!("E:{errs} "),
                    Style::default().fg(Color::LightRed).bold(),
                ));
            }
            if warns > 0 {
                spans.push(Span::styled(
                    format!("W:{warns} "),
                    Style::default().fg(Color::LightYellow).bold(),
                ));
            }
            if errs == 0 && warns == 0 {
                spans.push(Span::styled(
                    "LSP ok",
                    Style::default().fg(Color::LightGreen),
                ));
            }
        }

        // DAP state badge. EditorTab sets `dap_state_label` per
        // render tick from its `DapState`. Always renders to the
        // right of LSP counts so the eye can scan left→right
        // through editor / vcs / diagnostics / debugger.
        if let Some(label) = &self.dap_state_label {
            spans.push(Span::raw("  "));
            let color = if label.contains("STOPPED")
            {
                Color::LightYellow
            } else if label.contains("RUNNING") {
                Color::LightGreen
            } else {
                Color::LightMagenta
            };
            spans.push(Span::styled(
                label.clone(),
                Style::default().fg(color).bold(),
            ));
        }
        if !self.dap_breakpoints.is_empty() {
            spans.push(Span::raw("  "));
            spans.push(Span::styled(
                format!("bp {}", self.dap_breakpoints.len()),
                Style::default().fg(Color::LightRed),
            ));
        }

        // Right-of-modeline status: in-progress command, the `/` search
        // being typed, or last-message. The command / search must stay
        // last: the terminal cursor goes after it.
        if let Some(cmd) = &self.command {
            spans.push(Span::raw("  "));
            spans.push(Span::styled(
                cmd.clone(),
                Style::default().fg(Color::White),
            ));
        } else if matches!(self.editor.mode, EditorMode::Search) {
            spans.push(Span::raw("  "));
            spans.push(Span::styled(
                format!("/{}", self.editor.search_pattern()),
                Style::default().fg(Color::White),
            ));
        } else if let Some((msg, kind)) = &self.status {
            spans.push(Span::raw("  "));
            let color = match kind {
                StatusKind::Info => Color::LightGreen,
                StatusKind::Error => Color::LightRed,
            };
            spans.push(Span::styled(msg.clone(), Style::default().fg(color)));
        } else if let Some(diag_msg) = self
            .lsp
            .as_ref()
            .and_then(|d| diag_at_cursor(&self.editor.lines, d.diagnostics(), self.editor.cursor))
        {
            spans.push(Span::raw("  "));
            spans.push(Span::styled(
                diag_msg,
                Style::default().fg(Color::LightRed).italic(),
            ));
        }

        Line::from(spans)
    }
}

/// The span of `modeline`'s path: after the mode badge and its gap.
const MODELINE_PATH_SPAN: usize = 2;

/// Shorten the modeline's path from the left (`...` + its tail, never
/// less than the file name) when the line is wider than `width`, so what
/// follows it - the position, a status message, the `:` line - stays on
/// screen. A long absolute path (the daemon's cwd is not the user's) used
/// to push `no comment syntax for ...` off the pane.
fn fit_modeline(mut line: Line<'static>, width: usize) -> Line<'static> {
    let over = line.width().saturating_sub(width);
    if over == 0 {
        return line;
    }
    let Some(span) = line.spans.get_mut(MODELINE_PATH_SPAN) else {
        return line;
    };
    let path: Vec<char> = span.content.chars().collect();
    let name = path
        .iter()
        .rposition(|c| *c == '/')
        .map_or(path.len(), |i| path.len() - i - 1);
    let keep = path.len().saturating_sub(over + 3).max(name);
    if keep + 3 >= path.len() {
        return line;
    }
    let tail: String = path[path.len() - keep..].iter().collect();
    span.content = format!("...{tail}").into();
    line
}

/// Render `path` relative to the current working directory when possible —
/// otherwise display as-is. Keeps the modeline tight on long absolute paths.
///
/// The last remaining process-cwd read outside `SessionCtx`. Under the
/// daemon that's the server's directory, so a modeline may show an
/// absolute path where it would have shown a relative one — cosmetic
/// only. Threading a `SessionCtx` this far down means touching every
/// `Buffer` constructor, which is better done alongside the
/// shared-buffer split rather than ahead of it.
/// Pull the cursor back inside `text`.
///
/// After adopting a remote edit the document may be shorter than where
/// this view was sitting, and edtui will happily index out of bounds.
/// Derived from the text rather than the `Jagged` API so it doesn't
/// depend on edtui internals.
/// Whether a normal-mode key that edtui handles may change the text —
/// such a key must first open a closed fold under the cursor. Motions,
/// mode switches into visual/search, undo/redo and yanks don't.
/// Keys that edit from visual mode; a read-only buffer drops them (`y`,
/// `o` - the other end - and the text objects still work).
const VISUAL_EDIT_KEYS: &str = "dxXcsSrRpPJ<>~uUDC";

/// The keys edtui's crossterm conversion has a variant for (the rest
/// panic there: `vendor/edtui/src/events/key/input.rs`).
fn edtui_knows(code: KeyCode) -> bool {
    matches!(
        code,
        KeyCode::Char(_)
            | KeyCode::Enter
            | KeyCode::Esc
            | KeyCode::Backspace
            | KeyCode::Delete
            | KeyCode::Tab
            | KeyCode::Left
            | KeyCode::Right
            | KeyCode::Up
            | KeyCode::Down
            | KeyCode::Home
            | KeyCode::End
            | KeyCode::PageUp
            | KeyCode::PageDown
    )
}

fn mutating_key(key: &KeyEvent) -> bool {
    match key.code {
        KeyCode::Delete => true,
        KeyCode::Char(c) if (key.modifiers - KeyModifiers::SHIFT).is_empty() => {
            !"hjklwbeWBE0^$_HML%{}nN*#vV/?uUY".contains(c)
        }
        _ => false,
    }
}

/// The first and last row (in `new`) where `old` and `new` differ, or
/// `None` when they're equal.
fn changed_rows(old: &str, new: &str) -> Option<(usize, usize)> {
    if old == new {
        return None;
    }
    let a: Vec<&str> = old.split('\n').collect();
    let b: Vec<&str> = new.split('\n').collect();
    let first = a
        .iter()
        .zip(&b)
        .position(|(x, y)| x != y)
        .unwrap_or(a.len().min(b.len()));
    let common_tail = a
        .iter()
        .rev()
        .zip(b.iter().rev())
        .take_while(|(x, y)| x == y)
        .count()
        .min(a.len().min(b.len()) - first);
    // Rows in the old text that changed: a fold there must open.
    let last_old = a.len().saturating_sub(common_tail + 1).max(first);
    Some((first, last_old))
}

#[cfg(test)]
thread_local! {
    /// Keys that took the whole-text path (`note_key_change_whole`), per
    /// test thread.
    static WHOLE_TEXT_PASSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The rows joined by `\n` - `String::from(lines.clone())` without the
/// copy of every row first.
fn lines_text(lines: &Lines) -> String {
    let mut s = String::with_capacity(lines.iter_row().map(|r| r.len() + 1).sum());
    for (i, row) in lines.iter_row().enumerate() {
        if i > 0 {
            s.push('\n');
        }
        s.extend(row.iter());
    }
    s
}

fn clamp_cursor_to(editor: &mut EditorState, text: &str) {
    let lines: Vec<&str> = text.split('\n').collect();
    let max_row = lines.len().saturating_sub(1);
    let row = editor.cursor.row.min(max_row);
    let max_col = lines.get(row).map_or(0, |l| l.chars().count());
    editor.cursor.row = row;
    editor.cursor.col = editor.cursor.col.min(max_col);
}

fn display_path(path: &Path) -> String {
    if let Ok(cwd) = std::env::current_dir()
        && let Ok(rel) = path.strip_prefix(&cwd)
    {
        return rel.display().to_string();
    }
    path.display().to_string()
}

/// Walk up from `file_path`'s parent looking for `.git/HEAD`. Returns the
/// branch name (`refs/heads/<X>`), or a 7-char prefix of the SHA when in
/// detached-HEAD state. None if no git repo is found.
fn detect_git_branch(file_path: &Path) -> Option<String> {
    let mut dir = file_path.parent()?.to_path_buf();
    loop {
        let head = dir.join(".git").join("HEAD");
        if head.is_file() {
            let s = fs::read_to_string(head).ok()?;
            let s = s.trim();
            if let Some(rest) = s.strip_prefix("ref: refs/heads/") {
                return Some(rest.to_string());
            }
            return Some(s.chars().take(7).collect());
        }
        if !dir.pop() {
            return None;
        }
    }
}

fn count_diagnostics(diags: &[Diagnostic]) -> (usize, usize) {
    let mut errs = 0;
    let mut warns = 0;
    for d in diags {
        match d.severity {
            Some(DiagnosticSeverity::ERROR) => errs += 1,
            Some(DiagnosticSeverity::WARNING) => warns += 1,
            _ => {}
        }
    }
    (errs, warns)
}

fn diag_at_cursor(lines: &Lines, diags: &[Diagnostic], cursor: Index2) -> Option<String> {
    let row = cursor.row as u32;
    let col = cursor.col as u32;
    diags
        .iter()
        .find(|d| {
            let s = lsp_range_to_char_range(lines, d.range).start;
            let e = lsp_range_to_char_range(lines, d.range).end;
            if row < s.line || row > e.line {
                return false;
            }
            if row == s.line && col < s.character {
                return false;
            }
            if row == e.line && col > e.character {
                return false;
            }
            true
        })
        .map(|d| d.message.lines().next().unwrap_or("").to_string())
}

fn rebuild_highlights(
    editor: &mut EditorState,
    diags: &[Diagnostic],
    dap_breakpoints: &std::collections::BTreeSet<u32>,
    dap_exec_line: Option<u32>,
) {
    editor.highlights.clear();
    // DAP markers go first so LSP underlines render on top.
    push_dap_markers(editor, dap_breakpoints, dap_exec_line);
    // LSP diagnostic underlines.
    for d in diags {
        let style = match d.severity {
            Some(DiagnosticSeverity::ERROR) => Style::default()
                .fg(Color::LightRed)
                .add_modifier(Modifier::UNDERLINED),
            Some(DiagnosticSeverity::WARNING) => Style::default()
                .fg(Color::LightYellow)
                .add_modifier(Modifier::UNDERLINED),
            _ => Style::default()
                .fg(Color::LightCyan)
                .add_modifier(Modifier::UNDERLINED),
        };
        let char_range = lsp_range_to_char_range(&editor.lines, d.range);
        let start = Index2::new(char_range.start.line as usize, char_range.start.character as usize);
        let end_col = (char_range.end.character as usize).saturating_sub(1);
        let end = Index2::new(char_range.end.line as usize, end_col);
        editor.highlights.push(Highlight::new(start, end, style));
    }
}

fn push_dap_markers(
    editor: &mut EditorState,
    dap_breakpoints: &std::collections::BTreeSet<u32>,
    dap_exec_line: Option<u32>,
) {
    // Breakpoints — dim red full-line tint, easy to spot but
    // doesn't drown the syntax highlighting underneath.
    let bp_style = Style::default()
        .bg(Color::Rgb(70, 20, 22))
        .fg(Color::LightRed);
    // Execution line — bright, saturated yellow + bold so the eye
    // lands here first. This is the user's "where am I right
    // now" indicator.
    let exec_style = Style::default()
        .bg(Color::Rgb(200, 160, 30))
        .fg(Color::Black)
        .add_modifier(Modifier::BOLD);
    let row_count = editor.lines.len();
    for &line_1based in dap_breakpoints {
        let row = (line_1based.saturating_sub(1)) as usize;
        if row >= row_count {
            continue;
        }
        push_full_line_highlight(editor, row, bp_style);
    }
    if let Some(exec) = dap_exec_line {
        let row = (exec.saturating_sub(1)) as usize;
        if row < row_count {
            push_full_line_highlight(editor, row, exec_style);
        }
    }
}

fn push_full_line_highlight(editor: &mut EditorState, row: usize, style: Style) {
    let cols = editor.lines.len_col(row).unwrap_or(0);
    let end_col = cols.saturating_sub(1);
    let start = Index2::new(row, 0);
    let end = Index2::new(row, end_col.max(0));
    editor.highlights.push(Highlight::new(start, end, style));
}

/// LSP positions use UTF-16 code units by default. edtui stores chars
/// (one Vec<char> per row) and the cursor `col` is a char index. These
/// helpers convert between the two, so we round-trip correctly when
/// the source contains characters outside the BMP (most emoji, some
/// CJK ranges).

/// Char index → UTF-16 code-unit offset within `row`.
fn char_col_to_utf16(lines: &Lines, row: usize, char_col: usize) -> u32 {
    let mut sum = 0u32;
    for c in 0..char_col {
        match lines.get(Index2::new(row, c)) {
            Some(ch) => sum += ch.len_utf16() as u32,
            None => break,
        }
    }
    sum
}

/// UTF-16 code-unit offset → char index within `row`. Stops at the
/// row's edge.
fn utf16_col_to_char(lines: &Lines, row: usize, utf16_col: u32) -> usize {
    let mut sum = 0u32;
    let mut col = 0usize;
    while sum < utf16_col {
        match lines.get(Index2::new(row, col)) {
            Some(ch) => {
                sum += ch.len_utf16() as u32;
                col += 1;
            }
            None => break,
        }
    }
    col
}

/// Convert an LSP Range (UTF-16 character offsets) into one expressed
/// in char indices, suitable for `replace_range_in_lines` and friends.
fn lsp_range_to_char_range(lines: &Lines, range: lsp_types::Range) -> lsp_types::Range {
    lsp_types::Range {
        start: lsp_types::Position {
            line: range.start.line,
            character: utf16_col_to_char(lines, range.start.line as usize, range.start.character) as u32,
        },
        end: lsp_types::Position {
            line: range.end.line,
            character: utf16_col_to_char(lines, range.end.line as usize, range.end.character) as u32,
        },
    }
}

/// Whether a keystroke in INSERT mode should kick off (or refresh) a
/// completion request. Identifier characters and the common member-access
/// punctuation trigger; everything else dismisses any open popup.
fn completion_trigger_char(code: KeyCode) -> bool {
    match code {
        KeyCode::Char(c) => c.is_alphanumeric() || c == '_' || c == '.' || c == ':',
        KeyCode::Backspace => true,
        _ => false,
    }
}

/// Walk back along `row` from `col` while characters look like identifier
/// chars; return the column of the first non-identifier character (i.e.
/// the start of the word the user is currently typing).
fn current_word_start_col(lines: &Lines, row: usize, col: usize) -> usize {
    let mut c = col;
    while c > 0 {
        match lines.get(Index2::new(row, c - 1)) {
            Some(ch) if ch.is_alphanumeric() || *ch == '_' => c -= 1,
            _ => break,
        }
    }
    c
}

/// Replace the LSP range `[range.start, range.end)` in `lines` with
/// `new_text`. Returns the cursor position at the end of the inserted
/// text. Multi-line inserts (e.g. snippet-style completions delivered as
/// plain text) are handled.
/// Split leading whitespace (spaces / tabs) from the rest of a line.
/// Used by the markdown formatters so they preserve indentation when
/// toggling prefixes.
fn split_indent(line: &str) -> (&str, &str) {
    let end = line
        .char_indices()
        .find(|(_, c)| *c != ' ' && *c != '\t')
        .map(|(i, _)| i)
        .unwrap_or(line.len());
    (&line[..end], &line[end..])
}

/// Cycle the current line through heading levels:
/// plain → `# ` → `## ` → `### ` → plain. Preserves indentation.
/// Returns the new line and the column the cursor should land on
/// (one past the closing space, so further typing extends the
/// heading text). Public for direct unit testing.
pub fn cycle_heading_prefix(line: &str) -> (String, usize) {
    let (indent, rest) = split_indent(line);
    let hashes = rest.chars().take_while(|c| *c == '#').count();
    let after_hashes = rest
        .chars()
        .skip(hashes)
        .collect::<String>();
    // Trim exactly one leading space after the hashes (the
    // canonical `# foo` form). Anything else is preserved verbatim.
    let body = after_hashes.strip_prefix(' ').unwrap_or(&after_hashes);
    let next = match hashes {
        0 => 1,
        1 => 2,
        2 => 3,
        _ => 0, // 3+ wraps back to plain
    };
    let new_line = if next == 0 {
        format!("{indent}{body}")
    } else {
        format!("{indent}{} {body}", "#".repeat(next))
    };
    let cursor = indent.chars().count()
        + if next == 0 { 0 } else { next + 1 };
    (new_line, cursor)
}

/// Toggle a `- ` bullet prefix on the current line. Idempotent
/// behaviour: if the line already starts with `- `, `* `, or `+ `,
/// strip it; otherwise prepend `- `. Indentation preserved.
pub fn toggle_bullet_prefix(line: &str) -> (String, usize) {
    let (indent, rest) = split_indent(line);
    // Strip an existing bullet (any of -, *, +).
    if let Some(after) = rest
        .strip_prefix("- ")
        .or_else(|| rest.strip_prefix("* "))
        .or_else(|| rest.strip_prefix("+ "))
    {
        let new_line = format!("{indent}{after}");
        let cursor = indent.chars().count();
        return (new_line, cursor);
    }
    let new_line = format!("{indent}- {rest}");
    let cursor = indent.chars().count() + 2;
    (new_line, cursor)
}

/// Cycle a checkbox prefix on the current line. Standard markdown
/// task-list convention:
/// plain → `- [ ] ` → `- [x] ` → plain. Accepts `[X]` as a synonym
/// for `[x]` on read. Indentation preserved.
pub fn cycle_checkbox_prefix(line: &str) -> (String, usize) {
    let (indent, rest) = split_indent(line);
    let lower = rest.to_lowercase();
    if let Some(body) = lower.strip_prefix("- [ ] ") {
        // Unchecked → checked. Re-slice the ORIGINAL line to
        // preserve the body's case (lower was just for matching).
        let body = &rest[6..6 + body.len()];
        return (
            format!("{indent}- [x] {body}"),
            indent.chars().count() + 6,
        );
    }
    if let Some(body) = lower.strip_prefix("- [x] ") {
        let body = &rest[6..6 + body.len()];
        return (
            format!("{indent}{body}"),
            indent.chars().count(),
        );
    }
    // Plain → unchecked. If the line already had a `- ` bullet
    // strip that first so we don't end up with `- - [ ] foo`.
    let body_start = rest
        .strip_prefix("- ")
        .or_else(|| rest.strip_prefix("* "))
        .or_else(|| rest.strip_prefix("+ "))
        .unwrap_or(rest);
    (
        format!("{indent}- [ ] {body_start}"),
        indent.chars().count() + 6,
    )
}

fn replace_range_in_lines(
    lines: &mut Lines,
    range: lsp_types::Range,
    new_text: &str,
) -> Index2 {
    let s_line = range.start.line as usize;
    let s_char = range.start.character as usize;
    let e_line = range.end.line as usize;
    let e_char = range.end.character as usize;

    let buf = String::from(lines.clone());
    let original_lines: Vec<&str> = buf.split('\n').collect();

    let mut out = String::new();
    for (i, line) in original_lines.iter().enumerate() {
        if i > 0 && i <= s_line {
            out.push('\n');
        }
        if i < s_line {
            out.push_str(line);
        } else if i == s_line {
            let prefix: String = line.chars().take(s_char).collect();
            out.push_str(&prefix);
            out.push_str(new_text);
            if e_line == s_line {
                let suffix: String = line.chars().skip(e_char).collect();
                out.push_str(&suffix);
            }
        } else if i > s_line && i < e_line {
            // skip — these lines fall inside the deleted range
        } else if i == e_line && e_line > s_line {
            let suffix: String = line.chars().skip(e_char).collect();
            out.push_str(&suffix);
        } else if i > e_line {
            out.push('\n');
            out.push_str(line);
        }
    }

    *lines = Lines::from(out.as_str());

    let inserted: Vec<&str> = new_text.split('\n').collect();
    let new_row = s_line + inserted.len() - 1;
    let new_col = if inserted.len() == 1 {
        s_char + inserted[0].chars().count()
    } else {
        inserted.last().unwrap().chars().count()
    };
    Index2::new(new_row, new_col)
}

/// Render the LSP completion popup as an overlay anchored under the
/// cursor (or above when there isn't enough room below). Falls back to
/// a corner of `area` when the cursor's screen position isn't known.
fn render_completion_popup(
    frame: &mut Frame,
    area: Rect,
    cursor: Option<ScreenPosition>,
    ui: &CompletionUi,
) {
    let max_label = ui
        .items
        .iter()
        .map(|i| i.label.chars().count())
        .max()
        .unwrap_or(0);
    let detail_width = ui
        .items
        .iter()
        .filter_map(|i| i.detail.as_ref().map(|d| d.chars().count()))
        .max()
        .unwrap_or(0);
    let kind_width = 4; // " fn ", " var", etc.
    let inner_width = (max_label + 1 + kind_width + 1 + detail_width).max(20);
    let popup_w = (inner_width as u16 + 2).min(area.width.saturating_sub(2)).min(80);
    let popup_h = (ui.items.len() as u16 + 2).min(10).min(area.height);

    let (anchor_x, anchor_y) = match cursor {
        Some(p) => (p.x as u16, p.y as u16),
        None => (area.x + 2, area.y + 2),
    };
    // Prefer below-and-to-the-right of the cursor; flip up if no room.
    let mut x = anchor_x;
    if x + popup_w > area.x + area.width {
        x = (area.x + area.width).saturating_sub(popup_w);
    }
    let below_y = anchor_y.saturating_add(1);
    let y = if below_y + popup_h <= area.y + area.height {
        below_y
    } else {
        anchor_y.saturating_sub(popup_h)
    };
    let popup = Rect {
        x,
        y,
        width: popup_w,
        height: popup_h,
    };

    // Only the rows the popup shows: the rows a `List` scrolled to the
    // selection draws (one-row items: the selection last when past the
    // first screenful). A server's answer can hold thousands of items,
    // and building a row for each was most of a frame while the list
    // was up.
    let rows = popup_h.saturating_sub(2) as usize;
    let first = ui.selected.saturating_sub(rows.saturating_sub(1));
    let (list, mut state) = completion_list(ui, first, rows.max(1));
    kludge_tab_api::overlay::clear(frame, popup);
    frame.render_stateful_widget(list, popup, &mut state);
}

/// The completion popup's list over items `first..first + take`, the
/// selection among them.
fn completion_list(ui: &CompletionUi, first: usize, take: usize) -> (List<'_>, ListState) {
    let items: Vec<ListItem> = ui
        .items
        .iter()
        .skip(first)
        .take(take)
        .map(|item| {
            let kind = kind_short(item.kind);
            let detail = item.detail.as_deref().unwrap_or("");
            let line = Line::from(vec![
                Span::styled(format!(" {:<3} ", kind), Style::default().fg(Color::DarkGray)),
                Span::raw(item.label.clone()),
                Span::raw("  "),
                Span::styled(detail.to_string(), Style::default().fg(Color::DarkGray)),
            ]);
            ListItem::new(line)
        })
        .collect();

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::LightCyan));
    let list = List::new(items).block(block).highlight_style(
        Style::default()
            .bg(Color::DarkGray)
            .fg(Color::White)
            .add_modifier(Modifier::BOLD),
    );
    let mut state = ListState::default();
    state.select(Some(ui.selected - first));
    (list, state)
}

/// Render the LSP hover popup. Anchored just above the cursor (where
/// reading order naturally lands) with a soft cyan border.
fn render_hover_popup(
    frame: &mut Frame,
    area: Rect,
    cursor: Option<ScreenPosition>,
    text: &str,
) {
    let lines: Vec<&str> = text.lines().collect();
    let max_w = lines.iter().map(|l| l.chars().count()).max().unwrap_or(20);
    let popup_w = (max_w as u16 + 2).min(area.width.saturating_sub(2)).min(80);
    let popup_h = (lines.len() as u16 + 2).min(area.height).min(15);

    let (anchor_x, anchor_y) = match cursor {
        Some(p) => (p.x as u16, p.y as u16),
        None => (area.x + 2, area.y + 2),
    };
    let mut x = anchor_x;
    if x + popup_w > area.x + area.width {
        x = (area.x + area.width).saturating_sub(popup_w);
    }
    let above_y = anchor_y.saturating_sub(popup_h);
    let y = if anchor_y >= popup_h && above_y >= area.y {
        above_y
    } else {
        anchor_y.saturating_add(1)
    };
    let popup = Rect {
        x,
        y,
        width: popup_w,
        height: popup_h,
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::LightCyan))
        .title(Span::styled(" hover ", Style::default().fg(Color::LightCyan).bold()));
    let para = Paragraph::new(text.to_string())
        .block(block)
        .wrap(Wrap { trim: false });
    kludge_tab_api::overlay::clear(frame, popup);
    frame.render_widget(para, popup);
}

/// Render the signature-help popup. A single-row line above the
/// cursor showing `signature(label)` with the active parameter
/// underlined. Uses the same anchoring math as the hover popup.
fn render_signature_popup(
    frame: &mut Frame,
    area: Rect,
    cursor: Option<ScreenPosition>,
    ui: &SignatureHelpUi,
) {
    let label_chars = ui.label.chars().count() as u16;
    let popup_w = (label_chars + 2).min(area.width.saturating_sub(2)).min(120);
    let popup_h = 3u16;
    let (anchor_x, anchor_y) = match cursor {
        Some(p) => (p.x, p.y),
        None => (area.x + 2, area.y + 2),
    };
    let mut x = anchor_x;
    if x + popup_w > area.x + area.width {
        x = (area.x + area.width).saturating_sub(popup_w);
    }
    let above_y = anchor_y.saturating_sub(popup_h);
    let y = if anchor_y >= popup_h && above_y >= area.y {
        above_y
    } else {
        anchor_y.saturating_add(1)
    };
    let popup = Rect {
        x,
        y,
        width: popup_w,
        height: popup_h,
    };

    // Build the line: highlight the active-parameter slice in bold/yellow.
    let mut spans: Vec<Span<'static>> = Vec::new();
    if let Some((s, e)) = ui.active_param {
        let s = s as usize;
        let e = e as usize;
        let chars: Vec<char> = ui.label.chars().collect();
        let pre: String = chars.iter().take(s.min(chars.len())).collect();
        let mid: String = chars
            .iter()
            .skip(s.min(chars.len()))
            .take(e.saturating_sub(s).min(chars.len().saturating_sub(s)))
            .collect();
        let post: String = chars.iter().skip(e.min(chars.len())).collect();
        spans.push(Span::styled(pre, Style::default().fg(Color::Gray)));
        spans.push(Span::styled(
            mid,
            Style::default()
                .fg(Color::LightYellow)
                .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
        ));
        spans.push(Span::styled(post, Style::default().fg(Color::Gray)));
    } else {
        spans.push(Span::styled(ui.label.clone(), Style::default().fg(Color::Gray)));
    }
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::DarkGray));
    let para = Paragraph::new(Line::from(spans)).block(block);
    kludge_tab_api::overlay::clear(frame, popup);
    frame.render_widget(para, popup);
}

/// Render the code-actions popup. Same shape as completion but the
/// rows are `<index>  <kind>  <title>` and there's no
/// kind-abbreviation column.
fn render_code_actions_popup(
    frame: &mut Frame,
    area: Rect,
    cursor: Option<ScreenPosition>,
    ui: &CodeActionUi,
) {
    let max_title = ui
        .items
        .iter()
        .map(|a| a.title.chars().count())
        .max()
        .unwrap_or(0);
    let popup_w = ((max_title + 6) as u16).min(area.width.saturating_sub(2)).min(80);
    let popup_h = (ui.items.len() as u16 + 2).min(10).min(area.height);
    let (anchor_x, anchor_y) = match cursor {
        Some(p) => (p.x, p.y),
        None => (area.x + 2, area.y + 2),
    };
    let mut x = anchor_x;
    if x + popup_w > area.x + area.width {
        x = (area.x + area.width).saturating_sub(popup_w);
    }
    let below_y = anchor_y.saturating_add(1);
    let y = if below_y + popup_h <= area.y + area.height {
        below_y
    } else {
        anchor_y.saturating_sub(popup_h)
    };
    let popup = Rect {
        x,
        y,
        width: popup_w,
        height: popup_h,
    };

    let items: Vec<ListItem> = ui
        .items
        .iter()
        .map(|a| ListItem::new(Line::from(vec![Span::raw(a.title.clone())])))
        .collect();
    let block = Block::default()
        .borders(Borders::ALL)
        .title(Span::styled(
            " code actions ",
            Style::default().fg(Color::LightGreen).bold(),
        ))
        .border_style(Style::default().fg(Color::LightGreen));
    let list = List::new(items).block(block).highlight_style(
        Style::default()
            .bg(Color::DarkGray)
            .fg(Color::White)
            .add_modifier(Modifier::BOLD),
    );
    let mut state = ListState::default();
    state.select(Some(ui.selected));
    kludge_tab_api::overlay::clear(frame, popup);
    frame.render_stateful_widget(list, popup, &mut state);
}

/// Build the UI state for a SignatureHelp response. We pick the
/// active signature (or 0) and capture the active-parameter range so
/// the popup can underline it. Returns None when the server returned
/// an empty list.
fn build_signature_help_ui(sh: &lsp_types::SignatureHelp) -> Option<SignatureHelpUi> {
    use lsp_types::ParameterLabel;
    let active_sig = sh.active_signature.unwrap_or(0) as usize;
    let sig = sh.signatures.get(active_sig)?;
    let label = sig.label.clone();
    // Per-signature active_parameter overrides the top-level one.
    let active_param_idx = sig
        .active_parameter
        .or(sh.active_parameter)
        .map(|i| i as usize);
    let active_param = active_param_idx.and_then(|i| {
        let p = sig.parameters.as_ref()?.get(i)?;
        match &p.label {
            ParameterLabel::LabelOffsets(o) => Some((o[0], o[1])),
            ParameterLabel::Simple(s) => {
                let start = label.find(s)? as u32;
                Some((start, start + s.chars().count() as u32))
            }
        }
    });
    Some(SignatureHelpUi { label, active_param })
}

/// Flatten LSP `Hover` contents into plain text for display. Markdown
/// is shown verbatim — terminals don't do bold/italic over markdown
/// syntax, but the structure is still readable.
fn render_hover_contents(h: &Hover) -> String {
    match &h.contents {
        HoverContents::Scalar(MarkedString::String(s)) => s.clone(),
        HoverContents::Scalar(MarkedString::LanguageString(ls)) => ls.value.clone(),
        HoverContents::Array(v) => v
            .iter()
            .map(|m| match m {
                MarkedString::String(s) => s.clone(),
                MarkedString::LanguageString(ls) => ls.value.clone(),
            })
            .collect::<Vec<_>>()
            .join("\n\n"),
        HoverContents::Markup(mc) => mc.value.clone(),
    }
}

/// Three-letter abbreviation for the completion item kind. Keeps the
/// popup narrow and consistent with how vim/coc displays them.
fn kind_short(kind: Option<CompletionItemKind>) -> &'static str {
    match kind {
        Some(CompletionItemKind::FUNCTION | CompletionItemKind::METHOD) => "fn",
        Some(CompletionItemKind::VARIABLE) => "var",
        Some(CompletionItemKind::FIELD | CompletionItemKind::PROPERTY) => "fld",
        Some(CompletionItemKind::CLASS | CompletionItemKind::STRUCT) => "cls",
        Some(CompletionItemKind::ENUM) => "enm",
        Some(CompletionItemKind::ENUM_MEMBER) => "ev",
        Some(CompletionItemKind::INTERFACE) => "if",
        Some(CompletionItemKind::MODULE) => "mod",
        Some(CompletionItemKind::CONSTANT) => "cst",
        Some(CompletionItemKind::KEYWORD) => "kw",
        Some(CompletionItemKind::SNIPPET) => "sn",
        Some(CompletionItemKind::TYPE_PARAMETER) => "typ",
        Some(_) | None => "-",
    }
}

/// Resolve the user's external editor: `$VISUAL` → `$EDITOR` → `vi`. Returns
/// the program plus any args parsed off the command string (e.g. `code -w`).
/// Used by the Files-tab `e` key and the editor's `:open` ex-command.
pub fn editor_command() -> (String, Vec<String>) {
    let raw = std::env::var("VISUAL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| std::env::var("EDITOR").ok().filter(|s| !s.trim().is_empty()))
        .unwrap_or_else(|| "vi".to_string());
    let mut parts = raw.split_whitespace();
    let program = parts.next().unwrap_or("vi").to_string();
    let args: Vec<String> = parts.map(String::from).collect();
    (program, args)
}

/// `Down` / `Up` (and, outside insert mode, `j` / `k`) with no modifier:
/// `Some(down)`.
fn vertical_key(key: &KeyEvent, letters: bool) -> Option<bool> {
    if key.modifiers != KeyModifiers::NONE {
        return None;
    }
    match key.code {
        KeyCode::Down => Some(true),
        KeyCode::Up => Some(false),
        KeyCode::Char('j') if letters => Some(true),
        KeyCode::Char('k') if letters => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod all_buffer_command_tests {
    use super::*;

    /// `:wa` / `:wqa` / `:qa` and friends are the host's (the Editor
    /// writes / closes every buffer): neither a plain nor a host-persisted
    /// buffer takes them as its own `:w` / `:q`, and nothing is written.
    #[test]
    fn all_buffer_commands_pass_up_to_the_host() {
        let cmds = [
            ":wa", ":wall", ":wqa", ":wqall", ":xa", ":xall", ":qa", ":qall", ":qa!", ":qall!",
        ];
        for host in [false, true] {
            for cmd in cmds {
                let mut b = if host {
                    Buffer::scratch_host_persisted("[note]".into(), "x\n".into())
                } else {
                    Buffer::scratch("[scratch]".into())
                };
                b.dirty = true;
                assert!(
                    matches!(b.execute_command(cmd), EditOutcome::Command(c) if c == cmd),
                    "{cmd} (host-persisted: {host})"
                );
                assert!(b.dirty, "{cmd} wrote nothing (host-persisted: {host})");
            }
        }
    }
}

#[cfg(test)]
mod md_format_tests {
    use super::*;

    #[test]
    fn heading_cycle_walks_levels() {
        let (l, c) = cycle_heading_prefix("hello");
        assert_eq!((l.as_str(), c), ("# hello", 2));
        let (l, c) = cycle_heading_prefix("# hello");
        assert_eq!((l.as_str(), c), ("## hello", 3));
        let (l, c) = cycle_heading_prefix("## hello");
        assert_eq!((l.as_str(), c), ("### hello", 4));
        let (l, c) = cycle_heading_prefix("### hello");
        assert_eq!((l.as_str(), c), ("hello", 0));
    }

    #[test]
    fn heading_preserves_indent() {
        let (l, c) = cycle_heading_prefix("  hello");
        assert_eq!((l.as_str(), c), ("  # hello", 4));
        let (l, c) = cycle_heading_prefix("  ### hello");
        assert_eq!((l.as_str(), c), ("  hello", 2));
    }

    #[test]
    fn bullet_toggle_adds_then_removes() {
        let (l, c) = toggle_bullet_prefix("item");
        assert_eq!((l.as_str(), c), ("- item", 2));
        let (l, c) = toggle_bullet_prefix("- item");
        assert_eq!((l.as_str(), c), ("item", 0));
        // Alt-bullets remove too.
        let (l, _) = toggle_bullet_prefix("* starred");
        assert_eq!(l, "starred");
        let (l, _) = toggle_bullet_prefix("+ plus");
        assert_eq!(l, "plus");
    }

    #[test]
    fn bullet_preserves_indent() {
        let (l, c) = toggle_bullet_prefix("    nested");
        assert_eq!((l.as_str(), c), ("    - nested", 6));
    }

    #[test]
    fn checkbox_cycles_three_states() {
        let (l, c) = cycle_checkbox_prefix("task");
        assert_eq!((l.as_str(), c), ("- [ ] task", 6));
        let (l, c) = cycle_checkbox_prefix("- [ ] task");
        assert_eq!((l.as_str(), c), ("- [x] task", 6));
        let (l, c) = cycle_checkbox_prefix("- [x] task");
        assert_eq!((l.as_str(), c), ("task", 0));
    }

    #[test]
    fn checkbox_strips_existing_bullet_first() {
        // Plain bullet → unchecked task (not `- - [ ] foo`).
        let (l, _) = cycle_checkbox_prefix("- foo");
        assert_eq!(l, "- [ ] foo");
    }

    #[test]
    fn checkbox_capital_x_recognised() {
        let (l, _) = cycle_checkbox_prefix("- [X] task");
        assert_eq!(l, "task");
    }
}

#[cfg(test)]
mod host_render_tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    /// The fixture every non-Editor host (git commit box, PR body, notes
    /// inline editor) stands in for: a host-persisted scratch buffer, no
    /// syntax extension, no LSP, unfocused.
    const HOST_FIXTURE: &str = "fix: tighten the parser\n\n  body line with  gaps  \n\ttabbed\n";

    /// Render through the plain `Buffer::render` entry point and dump the
    /// resulting cells (symbols + every non-default style) as a string.
    fn dump_render(b: &mut Buffer, w: u16, h: u16, focused: bool) -> String {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| {
            let area = f.area();
            if focused {
                b.render_with_focus(f, area, true);
            } else {
                b.render(f, area);
            }
        })
        .unwrap();
        dump_cells(term.backend().buffer())
    }

    /// Symbols row by row, then one style-key row per line plus a legend.
    /// The legend keeps the snapshot short enough to live in the test while
    /// still failing on any style change anywhere in the pane.
    fn dump_cells(buf: &ratatui::buffer::Buffer) -> String {
        const KEYS: &[u8] = b".abcdefghijklmnopqrstuvwxyz0123456789";
        let mut legend: Vec<(Color, Color, Modifier)> = Vec::new();
        let mut out = String::new();
        for y in 0..buf.area.height {
            let mut line = String::new();
            for x in 0..buf.area.width {
                line.push_str(buf[(x, y)].symbol());
            }
            out.push('|');
            out.push_str(line.trim_end());
            out.push('\n');
        }
        out.push_str("-- styles --\n");
        for y in 0..buf.area.height {
            let mut line = String::new();
            for x in 0..buf.area.width {
                let c = &buf[(x, y)];
                let key = (c.fg, c.bg, c.modifier);
                let idx = match legend.iter().position(|k| *k == key) {
                    Some(i) => i,
                    None => {
                        legend.push(key);
                        legend.len() - 1
                    }
                };
                line.push(KEYS[idx.min(KEYS.len() - 1)] as char);
            }
            out.push('|');
            out.push_str(&line);
            out.push('\n');
        }
        out.push_str("-- legend --\n");
        for (i, (fg, bg, m)) in legend.iter().enumerate() {
            out.push_str(&format!(
                "{} {fg:?} {bg:?} {m:?}\n",
                KEYS[i.min(KEYS.len() - 1)] as char
            ));
        }
        out
    }

    /// Captured from `main` (commit 634c3e0) *before* decorations existed.
    /// Notes / explorer inline edits call `Buffer::render`.
    const SNAPSHOT_UNFOCUSED: &str = "\
|┌──────────────────────────────────────┐
|│fix: tighten the parser               │
|│                                      │
|│  body line with  gaps                │
|│  tabbed                              │
|│                                      │
|│ NORMAL  [note]  1:1                  │
|└──────────────────────────────────────┘
-- styles --
|........................................
|.abbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb.
|.bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb.
|.bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb.
|.bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb.
|.bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb.
|.ccccccccb......bb...bbbbbbbbbbbbbbbbbb.
|........................................
-- legend --
. DarkGray Reset NONE
a Rgb(0, 0, 0) Rgb(255, 255, 255) NONE
b Reset Reset NONE
c Black DarkGray BOLD
";

    /// Same, for the Git tab's commit / PR modal, which renders focused.
    const SNAPSHOT_FOCUSED: &str = "\
|┌──────────────────────────────────────┐
|│fix: tighten the parser               │
|│                                      │
|│  body line with  gaps                │
|│  tabbed                              │
|│                                      │
|│ NORMAL  [note]  1:1                  │
|└──────────────────────────────────────┘
-- styles --
|........................................
|.abbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb.
|.bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb.
|.bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb.
|.bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb.
|.bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb.
|.ccccccccbddddddbb...bbbbbbbbbbbbbbbbbb.
|........................................
-- legend --
. DarkGray Reset NONE
a Rgb(0, 0, 0) Rgb(255, 255, 255) NONE
b Reset Reset NONE
c Black LightCyan BOLD
d Gray Reset NONE
";

    /// The decorations work must leave every non-Editor `Buffer` host
    /// pixel-identical: `Buffer::render` / `render_with_focus` use
    /// `RenderOpts::default()`, which turns every decoration off.
    #[test]
    fn host_render_matches_pre_decorations_snapshot() {
        let mut b = Buffer::scratch_host_persisted("[note]".into(), HOST_FIXTURE.into());
        assert_eq!(dump_render(&mut b, 40, 8, false), SNAPSHOT_UNFOCUSED);
        let mut b = Buffer::scratch_host_persisted("[note]".into(), HOST_FIXTURE.into());
        assert_eq!(dump_render(&mut b, 40, 8, true), SNAPSHOT_FOCUSED);
    }

    /// `detect_indent_width` walks the whole buffer when no line is
    /// indented, so running it per render is the expensive case. It must
    /// run once per text change, not once per frame.
    #[test]
    fn indent_width_is_detected_once_per_text_change() {
        let opts = RenderOpts {
            indent_guides: true,
            indent_width: IndentWidth::Auto,
            ..RenderOpts::default()
        };
        let mut b = Buffer::scratch_host_persisted("[note]".into(), HOST_FIXTURE.into());

        let render = |b: &mut Buffer, opts: &RenderOpts| {
            let mut term = Terminal::new(TestBackend::new(40, 8)).unwrap();
            term.draw(|f| {
                let area = f.area();
                b.render_with_opts(f, area, false, opts);
            })
            .unwrap();
        };

        render(&mut b, &opts);
        assert_eq!(b.indent_width_computes(), 1);
        render(&mut b, &opts);
        render(&mut b, &opts);
        assert_eq!(b.indent_width_computes(), 1, "no text change, no rescan");

        // A text change invalidates it.
        b.decor_dirty.unknown();
        render(&mut b, &opts);
        assert_eq!(b.indent_width_computes(), 2);

        // So does a `:set ts=` — the answer differs for a tab-indented
        // file, and the cache keys on `tab_width` for exactly that.
        let mut wider = opts.clone();
        wider.tab_width = 8;
        render(&mut b, &wider);
        assert_eq!(b.indent_width_computes(), 3);
        render(&mut b, &wider);
        assert_eq!(b.indent_width_computes(), 3);
    }

    /// Render `b` at `w`×`h` with default opts and return the cells.
    fn render_cells(b: &mut Buffer, w: u16, h: u16) -> ratatui::buffer::Buffer {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| {
            let area = f.area();
            b.render_with_opts(f, area, false, &RenderOpts::default());
        })
        .unwrap();
        term.backend().buffer().clone()
    }

    /// Cell for document `(row, col)`: the pane border takes one cell.
    fn cell(buf: &ratatui::buffer::Buffer, row: u16, col: u16) -> &ratatui::buffer::Cell {
        &buf[(col + 1, row + 1)]
    }

    fn code_buffer(name: &str, text: &str) -> Buffer {
        let mut b = Buffer::scratch("[scratch]".into());
        b.replace(name, text.to_string(), None);
        b
    }

    const PY_DOCSTRING: &str = "x = 1\n\"\"\"doc\nmiddle\nend\"\"\"\ny = 2\n";

    #[test]
    fn python_docstring_keeps_string_style_across_lines() {
        let mut b = code_buffer("m.py", PY_DOCSTRING);
        let buf = render_cells(&mut b, 40, 10);
        let doc_fg = cell(&buf, 1, 3).fg; // `d` of `"""doc`
        assert!(
            matches!(doc_fg, Color::Rgb(..)),
            "docstring is coloured: {doc_fg:?}"
        );
        assert_eq!(
            cell(&buf, 2, 0).fg,
            doc_fg,
            "middle line is still the docstring"
        );
        assert_eq!(cell(&buf, 3, 0).fg, doc_fg, "closing line too");
        assert_ne!(
            cell(&buf, 4, 0).fg,
            doc_fg,
            "code after the docstring is code"
        );
    }

    #[test]
    fn rust_block_comment_keeps_comment_style_across_lines() {
        let mut b = code_buffer("m.rs", "fn a() {}\n/* start\nmid\nend */\nfn b() {}\n");
        let buf = render_cells(&mut b, 40, 10);
        let comment_fg = cell(&buf, 1, 3).fg;
        assert!(matches!(comment_fg, Color::Rgb(..)));
        assert_eq!(cell(&buf, 2, 0).fg, comment_fg);
        assert_eq!(cell(&buf, 3, 0).fg, comment_fg);
        assert_ne!(
            cell(&buf, 4, 0).fg,
            comment_fg,
            "`fn` after the comment is a keyword"
        );
    }

    #[test]
    fn editing_inside_a_docstring_restyles_following_lines() {
        let mut b = code_buffer("m.py", PY_DOCSTRING);
        let buf = render_cells(&mut b, 40, 10);
        let doc_fg = cell(&buf, 1, 3).fg;
        assert_ne!(cell(&buf, 4, 0).fg, doc_fg);
        // Drop the closing quotes: everything below is now inside it.
        b.editor.lines = Lines::from("x = 1\n\"\"\"doc\nmiddle\nend\ny = 2\n");
        b.decor_dirty.unknown();
        let buf = render_cells(&mut b, 40, 10);
        assert_eq!(
            cell(&buf, 4, 0).fg,
            doc_fg,
            "unterminated docstring swallows `y = 2`"
        );
    }

    #[test]
    fn cursor_only_rerender_does_not_reparse() {
        let text: String = (0..200)
            .map(|i| format!("let x{i} = {i}; // c\n"))
            .collect();
        let mut b = code_buffer("m.rs", &text);
        render_cells(&mut b, 40, 10);
        let parsed = b.syntax_parses();
        assert!(parsed > 0);
        assert!(
            parsed < 60,
            "only the window is parsed, not the file: {parsed}"
        );
        b.editor.cursor.row = 3;
        // The key handler over-sets this on every event, cursor moves
        // included — same text must still hit the cache.
        b.decor_dirty.unknown();
        render_cells(&mut b, 40, 10);
        render_cells(&mut b, 40, 10);
        assert_eq!(b.syntax_parses(), parsed, "no text change, no re-parse");
    }

    #[test]
    fn overlay_patches_token_foreground_instead_of_replacing_it() {
        let mut b = code_buffer("m.py", PY_DOCSTRING);
        let buf = render_cells(&mut b, 40, 10);
        let doc_fg = cell(&buf, 1, 3).fg;
        let bg = Color::Rgb(1, 2, 3);
        b.editor.highlights.push(Highlight::new(
            Index2::new(1, 0),
            Index2::new(1, 5),
            Style::default().bg(bg),
        ));
        let buf = render_cells(&mut b, 40, 10);
        assert_eq!(cell(&buf, 1, 3).bg, bg);
        assert_eq!(cell(&buf, 1, 3).fg, doc_fg, "token fg survives the overlay");
        assert_eq!(b.editor.highlights.len(), 1, "nothing leaks across frames");
    }

    #[test]
    fn unstyled_text_keeps_the_terminal_foreground() {
        let mut b = code_buffer("m.py", PY_DOCSTRING);
        let buf = render_cells(&mut b, 40, 10);
        // ` ` between `x` and `=` is plain source text.
        assert_eq!(cell(&buf, 0, 1).fg, Color::Reset);
    }
}

#[cfg(test)]
mod esc_close_tests {
    use super::*;
    use crossterm::event::KeyEvent;

    fn key(code: KeyCode) -> Event {
        Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn esc(b: &mut Buffer) -> EditOutcome {
        b.handle_event_closing_on_esc(&key(KeyCode::Esc))
    }

    fn host(text: &str) -> Buffer {
        Buffer::scratch_host_persisted("[t]".into(), text.into())
    }

    #[test]
    fn esc_closes_truth_table() {
        use EscOutcome::*;
        for pending in [false, true] {
            for clean in [false, true] {
                assert_eq!(esc_closes(false, pending, clean), PassThrough);
            }
        }
        assert_eq!(esc_closes(true, true, true), PassThrough);
        assert_eq!(esc_closes(true, true, false), PassThrough);
        assert_eq!(esc_closes(true, false, true), Close);
        assert_eq!(esc_closes(true, false, false), WarnDirty);
    }

    #[test]
    fn edtui_chord_probe_tracks_operator_pending() {
        let mut b = host("one two\n");
        assert!(!b.has_pending_input());
        b.handle_event(&key(KeyCode::Char('d')));
        assert!(b.has_pending_input(), "`d` waits for a motion");
        b.handle_event(&key(KeyCode::Esc));
        assert!(!b.has_pending_input(), "Esc cancels the chord");
        b.handle_event(&key(KeyCode::Char('g')));
        assert!(b.has_pending_input(), "`g` waits for `gg`");
        b.handle_event(&key(KeyCode::Char('g')));
        assert!(!b.has_pending_input());
        b.handle_event(&key(KeyCode::Char('Z')));
        assert!(b.has_pending_input(), "`Z` waits for `ZZ` / `ZQ`");
    }

    #[test]
    fn clean_normal_esc_is_quit() {
        let mut b = host("hello\n");
        assert!(matches!(esc(&mut b), EditOutcome::Quit { force: false }));
    }

    #[test]
    fn esc_from_insert_only_leaves_insert() {
        let mut b = host("hello\n");
        b.handle_event(&key(KeyCode::Char('i')));
        b.handle_event(&key(KeyCode::Char('x')));
        assert!(matches!(esc(&mut b), EditOutcome::Continue));
        assert!(matches!(b.editor.mode, EditorMode::Normal));
    }

    #[test]
    fn dirty_normal_esc_warns_and_keeps_text() {
        let mut b = host("hello\n");
        b.handle_event(&key(KeyCode::Char('x')));
        assert!(b.has_unsaved_changes());
        assert!(matches!(esc(&mut b), EditOutcome::Continue));
        assert_eq!(b.status.as_ref().map(|s| s.0.as_str()), Some(ESC_DIRTY_MSG));
        assert_eq!(b.text(), "ello\n");
    }

    #[test]
    fn esc_cancels_prompt_and_chord_before_closing() {
        let mut b = host("hello\n");
        b.handle_event(&key(KeyCode::Char(':')));
        assert!(matches!(esc(&mut b), EditOutcome::Continue));
        assert!(b.command.is_none());
        b.handle_event(&key(KeyCode::Char('d')));
        assert!(matches!(esc(&mut b), EditOutcome::Continue));
        // Chord gone — the next Esc closes.
        assert!(matches!(esc(&mut b), EditOutcome::Quit { force: false }));
    }

    #[test]
    fn esc_from_search_prompt_does_not_close() {
        let mut b = host("hello\n");
        b.handle_event(&key(KeyCode::Char('/')));
        assert!(matches!(b.editor.mode, EditorMode::Search));
        assert!(matches!(esc(&mut b), EditOutcome::Continue));
        assert!(matches!(b.editor.mode, EditorMode::Normal));
    }
}

#[cfg(test)]
mod vim_fold_tests {
    //! Plan tests 6–9, 13–24: folds and the vim grammar, driven through
    //! `Buffer::handle_event` the way a host drives it.
    use super::*;
    use crossterm::event::KeyEvent;
    use ratatui::{Terminal, backend::TestBackend};
    use std::{cell::RefCell, rc::Rc};

    /// A register the test can read back (edtui's own is crate-private).
    #[derive(Clone, Default)]
    struct Reg(Rc<RefCell<String>>);
    impl edtui::clipboard::ClipboardTrait for Reg {
        fn set_text(&mut self, text: String) {
            *self.0.borrow_mut() = text;
        }
        fn get_text(&mut self) -> String {
            self.0.borrow().clone()
        }
    }

    fn buf(text: &str) -> (Buffer, Reg) {
        let mut b = Buffer::scratch_host_persisted("[t]".into(), text.into());
        let reg = Reg::default();
        b.editor.set_clipboard(reg.clone());
        (b, reg)
    }

    fn folded(text: &str) -> (Buffer, Reg) {
        let (mut b, r) = buf(text);
        b.set_folding(true);
        (b, r)
    }

    fn ev(code: KeyCode) -> Event {
        Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    /// Feed keys; `<Esc>` and `<CR>` are the only named keys needed.
    fn feed(b: &mut Buffer, keys: &str) {
        let mut rest = keys;
        while !rest.is_empty() {
            if let Some(r) = rest.strip_prefix("<Esc>") {
                b.handle_event(&ev(KeyCode::Esc));
                rest = r;
            } else if let Some(r) = rest.strip_prefix("<CR>") {
                b.handle_event(&ev(KeyCode::Enter));
                rest = r;
            } else {
                let c = rest.chars().next().unwrap();
                let m = if c.is_uppercase() {
                    KeyModifiers::SHIFT
                } else {
                    KeyModifiers::NONE
                };
                b.handle_event(&Event::Key(KeyEvent::new(KeyCode::Char(c), m)));
                rest = &rest[c.len_utf8()..];
            }
        }
    }

    fn at(b: &mut Buffer, row: usize, col: usize) {
        b.editor.cursor = Index2::new(row, col);
    }

    fn cur(b: &Buffer) -> (usize, usize) {
        (b.editor.cursor.row, b.editor.cursor.col)
    }

    fn render(b: &mut Buffer, opts: &RenderOpts) -> ratatui::buffer::Buffer {
        let mut term = Terminal::new(TestBackend::new(40, 12)).unwrap();
        term.draw(|f| {
            let a = f.area();
            b.render_with_opts(f, a, true, opts);
        })
        .unwrap();
        term.backend().buffer().clone()
    }

    fn screen(buf: &ratatui::buffer::Buffer) -> Vec<String> {
        (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
            .collect()
    }

    const BLOCKS: &str = "top\na:\n  b1\n  b2\nc:\n  d1\nend";

    // ---- Part A --------------------------------------------------------

    /// Plan test 6.
    #[test]
    fn z_keys_toggle_open_close_and_cancel() {
        let (mut b, _) = folded(BLOCKS);
        at(&mut b, 1, 0);
        feed(&mut b, "za");
        assert!(b.folds().is_closed(1));
        assert!(b.editor.hidden.is_hidden(2));
        feed(&mut b, "za");
        assert!(!b.folds().is_closed(1));
        feed(&mut b, "zM");
        assert_eq!(b.folds().closed.len(), 2);
        feed(&mut b, "zR");
        assert!(b.folds().closed.is_empty());

        at(&mut b, 0, 0);
        feed(&mut b, "zc");
        assert!(b.folds().closed.is_empty(), "no fold on `top`");
        assert_eq!(
            b.status.as_ref().map(|s| s.0.as_str()),
            Some("no fold at cursor")
        );

        feed(&mut b, "zx");
        assert_eq!(b.text(), BLOCKS, "`z` then `x` deletes nothing");
        assert!(!b.has_pending_input());

        feed(&mut b, "z");
        assert!(b.has_pending_input(), "a pending `z` is pending input");
        let out = b.handle_event_closing_on_esc(&ev(KeyCode::Esc));
        assert!(
            matches!(out, EditOutcome::Continue),
            "Esc cancels `z`, doesn't close"
        );
        assert!(!b.has_pending_input());
    }

    /// Five top-level folds (headers 0, 3, 6, 10, 13); the third nests a
    /// fold of its own (header 7).
    const FIVE: &str =
        "f0:\n  a\n  b\nf1:\n  a\n  b\nf2:\n  g:\n    x\n  c\nf4:\n  a\n  b\nf5:\n  a\n  b";

    #[test]
    fn zj_and_zk_hop_header_to_header_with_everything_closed() {
        let (mut b, _) = folded(FIVE);
        let headers: Vec<usize> = b.folds().ranges.iter().map(|r| r.start).collect();
        assert_eq!(headers, vec![0, 3, 6, 7, 10, 13], "{:?}", b.folds().ranges);
        feed(&mut b, "zMgg");
        let mut seen = vec![cur(&b).0];
        for _ in 0..4 {
            feed(&mut b, "zj");
            seen.push(cur(&b).0);
        }
        // The nested header (7) is inside a closed fold: not on screen, skipped.
        assert_eq!(seen, vec![0, 3, 6, 10, 13]);
        feed(&mut b, "zj");
        assert_eq!(cur(&b).0, 13, "no fold below: stays");
        assert_eq!(
            b.status.as_ref().map(|s| s.0.as_str()),
            Some("no fold below")
        );
        for want in [10, 6, 3, 0] {
            feed(&mut b, "zk");
            assert_eq!(cur(&b).0, want);
        }
        // Open the third fold: now its nested header is a stop too.
        feed(&mut b, "zjzjzv");
        assert_eq!(cur(&b).0, 6);
        assert!(
            !b.folds().is_closed(6),
            "zv opened the fold under the cursor"
        );
        feed(&mut b, "zj");
        assert_eq!(cur(&b).0, 7, "nested header, now visible");
        feed(&mut b, "zj");
        assert_eq!(cur(&b).0, 10);
    }

    #[test]
    fn capital_zj_zk_skip_open_folds() {
        let (mut b, _) = folded(FIVE);
        feed(&mut b, "zMgg");
        // Open folds 3 and 10.
        at(&mut b, 3, 0);
        feed(&mut b, "zo");
        at(&mut b, 10, 0);
        feed(&mut b, "zo");
        at(&mut b, 0, 0);
        feed(&mut b, "zJ");
        assert_eq!(cur(&b).0, 6, "skips open fold 3");
        feed(&mut b, "zJ");
        assert_eq!(cur(&b).0, 13, "skips open fold 10 (and hidden 7)");
        feed(&mut b, "zK");
        assert_eq!(cur(&b).0, 6);
        feed(&mut b, "zK");
        assert_eq!(cur(&b).0, 0);
        feed(&mut b, "zK");
        assert_eq!(
            b.status.as_ref().map(|s| s.0.as_str()),
            Some("no closed fold above")
        );
    }

    #[test]
    fn bracket_z_lands_on_the_edges_of_the_current_fold() {
        let (mut b, _) = folded(FIVE);
        // Inside fold 6..=9, in its nested fold 7..=8.
        at(&mut b, 8, 2);
        feed(&mut b, "]z");
        assert_eq!(cur(&b).0, 9, "8 ends the inner fold, so the outer end");
        at(&mut b, 4, 0);
        feed(&mut b, "]z");
        assert_eq!(cur(&b), (5, 0), "last line of fold 3..=5");
        feed(&mut b, "[z");
        assert_eq!(cur(&b).0, 3, "its header");
        at(&mut b, 8, 0);
        feed(&mut b, "[z");
        assert_eq!(cur(&b).0, 7, "innermost header first");
        // A closed fold isn't "current": `]z` on a closed header uses
        // the open fold around it, or says there is none.
        feed(&mut b, "zMgg");
        feed(&mut b, "]z");
        assert_eq!(cur(&b).0, 0);
        assert_eq!(
            b.status.as_ref().map(|s| s.0.as_str()),
            Some("no open fold at cursor")
        );
        // `]` then anything else is cancelled, and deletes nothing.
        feed(&mut b, "]x");
        assert_eq!(b.text(), FIVE);
        assert!(!b.has_pending_input());
    }

    /// Plan test 7.
    #[test]
    fn closed_folds_survive_and_open_for_edits() {
        let (mut b, _) = folded(BLOCKS);
        at(&mut b, 1, 0);
        feed(&mut b, "zc");
        at(&mut b, 0, 0);
        feed(&mut b, "yy3p");
        assert!(
            b.folds().is_closed(4),
            "header shifted 1 → 4: {:?}",
            b.folds().closed
        );
        assert!(b.editor.hidden.is_hidden(5) && b.editor.hidden.is_hidden(6));

        // `dd` on the closed header opens it, then deletes one line.
        at(&mut b, 4, 0);
        feed(&mut b, "dd");
        assert!(b.folds().closed.is_empty());
        assert_eq!(b.text(), "top\ntop\ntop\ntop\n  b1\n  b2\nc:\n  d1\nend");

        // A remote change inside a closed fold opens it.
        let (mut b, _) = folded(BLOCKS);
        at(&mut b, 4, 0);
        feed(&mut b, "zc");
        at(&mut b, 1, 0);
        feed(&mut b, "zc");
        b.adopt_text("top\na:\n  b1\n  b2\nc:\n  CHANGED\nend");
        assert!(!b.folds().is_closed(4), "the touched fold opened");
        assert!(b.folds().is_closed(1), "an untouched fold stays closed");
    }

    /// Plan test 8.
    #[test]
    fn jumps_into_a_closed_fold_open_it() {
        let (mut b, _) = folded("x\na:\n  hay\n  needle\nz");
        at(&mut b, 1, 0);
        feed(&mut b, "zc");
        at(&mut b, 0, 0);
        feed(&mut b, "/needle<CR>");
        assert_eq!(cur(&b), (3, 2), "cursor on the match");
        assert!(b.folds().closed.is_empty(), "the fold opened");

        // `open_path_at` / go-to-def / DAP stops land through `jump_to`.
        at(&mut b, 1, 0);
        feed(&mut b, "zc");
        b.jump_to(3, 2);
        assert_eq!(cur(&b), (3, 2));
        assert!(b.folds().closed.is_empty());

        // A plain motion into a fold is shown on the header instead.
        feed(&mut b, "zc");
        assert_eq!(cur(&b), (1, 0));
    }

    /// Plan test 9.
    #[test]
    fn folds_recompute_once_per_edit_not_per_move() {
        let text: String = (0..60).map(|i| format!("f{i}:\n  body {i}\n")).collect();
        let (mut b, _) = folded(&text);
        let opts = RenderOpts::default();
        render(&mut b, &opts);
        let base = b.fold_computes();
        for i in 0..50 {
            feed(&mut b, if i % 2 == 0 { "j" } else { "k" });
            render(&mut b, &opts);
        }
        assert_eq!(
            b.fold_computes(),
            base,
            "cursor moves and renders recompute nothing"
        );
        feed(&mut b, "x");
        render(&mut b, &opts);
        assert_eq!(b.fold_computes(), base + 1);
    }

    /// Plan test 13.
    #[test]
    fn two_views_of_one_document_fold_independently() {
        let docs = crate::shared::new_shared_docs();
        let path = PathBuf::from("/tmp/kludge-fold-iso.txt");
        let mk = || {
            let mut b = Buffer::scratch("[x]".into());
            b.path = path.clone();
            let entry = docs.lock().unwrap().open(&path, BLOCKS.into());
            b.editor = EditorState::new(Lines::from(entry.text.as_str()));
            b.last_sent_text = entry.text;
            b.doc_version = entry.version;
            b.docs = Some(docs.clone());
            b.set_folding(true);
            b
        };
        let (mut one, mut two) = (mk(), mk());
        let opts = RenderOpts::default();
        let before = screen(&render(&mut two, &opts));
        at(&mut one, 1, 0);
        feed(&mut one, "zc");
        assert!(one.folds().is_closed(1));
        assert!(!two.folds().is_closed(1));
        two.sync_shared();
        assert_eq!(
            screen(&render(&mut two, &opts)),
            before,
            "the other view is untouched"
        );
        assert!(screen(&render(&mut one, &opts))[2].contains("... 2 lines"));
    }

    #[test]
    fn closed_header_shows_its_tail_and_modeline_its_source() {
        let (mut b, _) = folded(BLOCKS);
        at(&mut b, 1, 0);
        feed(&mut b, "zc");
        let rows = screen(&render(&mut b, &RenderOpts::default()));
        assert!(rows[2].starts_with("│a:  ... 2 lines"), "{:?}", rows[2]);
        assert!(
            rows[3].starts_with("│c:"),
            "the body rows are gone: {:?}",
            rows[3]
        );
        assert!(rows.iter().any(|r| r.contains("fold:indent")));
        assert_eq!(b.screen_rows()[1], Some((1, true)));
        assert_eq!(b.screen_rows()[2], Some((4, true)));
    }

    /// Plan test 11 (buffer half): LSP ranges win while present; a
    /// server that can't fold leaves the indent fallback in charge.
    #[test]
    fn lsp_folds_replace_indent_and_fall_back() {
        let (mut b, _) = folded(BLOCKS);
        assert_eq!(b.folds().source, crate::folds::FoldSource::Indent);
        let r = lsp_types::FoldingRange {
            start_line: 0,
            end_line: 6,
            ..Default::default()
        };
        b.apply_lsp_folds(Some(vec![r]));
        assert_eq!(b.folds().source, crate::folds::FoldSource::Lsp);
        assert_eq!(
            b.folds().ranges,
            vec![crate::folds::FoldRange { start: 0, end: 6 }]
        );
        b.apply_lsp_folds(None);
        assert_eq!(b.folds().source, crate::folds::FoldSource::Indent);
        assert_eq!(b.folds().ranges.len(), 2);
    }

    // ---- Part B --------------------------------------------------------

    /// Plan test 14.
    #[test]
    fn counts() {
        let text: String = (0..20).map(|i| format!("line {i}\n")).collect();
        let (mut b, _) = buf(&text);
        feed(&mut b, "5j");
        assert_eq!(cur(&b).0, 5);
        feed(&mut b, "3dd");
        assert!(
            b.text()
                .starts_with("line 0\nline 1\nline 2\nline 3\nline 4\nline 8\n")
        );
        feed(&mut b, "u");
        assert_eq!(b.text(), text, "one `u` restores all three");
        feed(&mut b, "10G");
        assert_eq!(cur(&b).0, 9);
        feed(&mut b, "$0");
        assert_eq!(cur(&b), (9, 0), "a lone `0` is still start-of-line");

        let (mut b, _) = buf("one two three four");
        feed(&mut b, "2dw");
        assert_eq!(b.text(), "three four");
        feed(&mut b, "3x");
        assert_eq!(b.text(), "ee four");
        feed(&mut b, "u");
        assert_eq!(b.text(), "three four", "`3x` undoes as one change");
    }

    /// Plan test 15.
    #[test]
    fn find_in_line() {
        let (mut b, _) = buf("foo(bar, baz, qux)");
        feed(&mut b, "f,");
        assert_eq!(cur(&b).1, 7);
        feed(&mut b, ";");
        assert_eq!(cur(&b).1, 12);
        feed(&mut b, ",");
        assert_eq!(cur(&b).1, 7);
        feed(&mut b, "$F,");
        assert_eq!(cur(&b).1, 12);
        feed(&mut b, "T(");
        assert_eq!(cur(&b).1, 4);
        feed(&mut b, "0t(");
        assert_eq!(cur(&b).1, 2);

        let (mut b, _) = buf("foo(bar, baz)");
        at(&mut b, 0, 4);
        feed(&mut b, "dt)");
        assert_eq!(b.text(), "foo()");
        let (mut b, _) = buf("a, b, c");
        feed(&mut b, "cf,X<Esc>");
        assert_eq!(b.text(), "X b, c");
    }

    /// Plan test 16: each operator + motion against vim's result.
    #[test]
    fn operator_motion_table() {
        const T: &str = "one two three\nfour five\nsix";
        // keys, cursor, text after, register after
        let cases: &[(&str, (usize, usize), &str, &str)] = &[
            ("dw", (0, 4), "one three\nfour five\nsix", "two "),
            ("de", (0, 4), "one  three\nfour five\nsix", "two"),
            ("db", (0, 4), "two three\nfour five\nsix", "one "),
            ("d$", (0, 4), "one \nfour five\nsix", "two three"),
            ("d0", (0, 4), "two three\nfour five\nsix", "one "),
            ("cw<Esc>", (0, 4), "one  three\nfour five\nsix", "two"),
            ("ce<Esc>", (0, 4), "one  three\nfour five\nsix", "two"),
            ("c$<Esc>", (0, 4), "one \nfour five\nsix", "two three"),
            ("yw", (0, 4), T, "two "),
            ("y$", (0, 4), T, "two three"),
            ("dG", (0, 4), "", "\none two three\nfour five\nsix"),
            ("dgg", (1, 0), "six", "\none two three\nfour five"),
            ("dj", (0, 4), "six", "\none two three\nfour five"),
            ("dk", (1, 2), "six", "\none two three\nfour five"),
            ("dw", (0, 8), "one two \nfour five\nsix", "three"),
        ];
        for (keys, (r, c), want, reg_want) in cases {
            let (mut b, reg) = buf(T);
            at(&mut b, *r, *c);
            feed(&mut b, keys);
            assert_eq!(b.text(), *want, "{keys} text");
            assert_eq!(reg.0.borrow().as_str(), *reg_want, "{keys} register");
        }
    }

    /// Plan test 17.
    #[test]
    fn text_objects() {
        let run = |text: &str, col: usize, keys: &str| {
            let (mut b, reg) = buf(text);
            at(&mut b, 0, col);
            feed(&mut b, keys);
            let r = reg.0.borrow().clone();
            (b.text(), r, b.editor.mode)
        };
        assert_eq!(run("foo bar baz", 5, "diw").0, "foo  baz");
        assert_eq!(run("foo bar baz", 5, "daw").0, "foo baz");
        assert_eq!(run("f(a, b)", 3, "di(").0, "f()");
        assert_eq!(run("f(a, b)", 1, "di(").0, "f()", "cursor on the opener");
        assert_eq!(run("f(a, b)", 6, "di)").0, "f()", "cursor on the closer");
        assert_eq!(run("f(a, b)", 3, "da(").0, "f");
        let (t, _, mode) = run("x = \"hi\" y", 6, "ci\"");
        assert_eq!(t, "x = \"\" y");
        assert_eq!(mode, EditorMode::Insert);
        assert_eq!(
            run("x = \"hi\" y", 4, "ci\"").0,
            "x = \"\" y",
            "on the quote"
        );
        assert_eq!(run("x = \"hi\" y", 6, "ca\"").0, "x = y");
        assert_eq!(run("{ a }", 2, "yi{").1, " a ");
        assert_eq!(run("f(a) g", 2, "dib").0, "f() g");
        assert_eq!(run("x {a} y", 3, "daB").0, "x  y");
        assert_eq!(run("f(a, b)", 3, "va(d").0, "f");
        assert_eq!(run("a.b c", 1, "diW").0, " c");
        assert_eq!(run("a.b c", 1, "daW").0, "c");
        // Multi-line block: vim deletes the lines between, whole.
        let (mut b, _) = buf("fn a() {\n    x;\n    y;\n}");
        at(&mut b, 1, 4);
        feed(&mut b, "di{");
        assert_eq!(b.text(), "fn a() {\n}");
    }

    /// Plan test 18.
    #[test]
    fn dot_repeats_the_last_change() {
        let (mut b, _) = buf("one two three");
        feed(&mut b, "ciwfoo<Esc>w.");
        assert_eq!(b.text(), "foo foo three");

        let text: String = (0..8).map(|i| format!("l{i}\n")).collect();
        let (mut b, _) = buf(&text);
        feed(&mut b, "dd3.");
        assert!(b.text().starts_with("l4\n"), "{}", b.text());
        feed(&mut b, "u");
        assert!(b.text().starts_with("l1\n"), "`3.` undoes in one step");

        let (mut b, _) = buf("x\ny");
        feed(&mut b, ">>.");
        assert_eq!(b.text(), "    x\ny");
    }

    /// Plan test 19.
    #[test]
    fn star_and_hash_search_whole_words() {
        let (mut b, _) = buf("alpha beta alphabet alpha");
        feed(&mut b, "*");
        assert_eq!(cur(&b).1, 20, "skips `alphabet`");
        feed(&mut b, "n");
        assert_eq!(cur(&b).1, 0, "`n` wraps to the first");
        feed(&mut b, "$#");
        assert_eq!(cur(&b).1, 0, "`#` searches backward");
        feed(&mut b, "n");
        assert_eq!(
            cur(&b).1,
            20,
            "after `#`, `n` keeps going backward (wrapping)"
        );
    }

    /// Plan test 20.
    #[test]
    fn indent_and_outdent() {
        let opts = RenderOpts {
            tab_width: 4,
            ..RenderOpts::default()
        };
        let (mut b, _) = buf("a\nb\nc\nd");
        render(&mut b, &opts);
        feed(&mut b, ">>");
        assert_eq!(b.text(), "    a\nb\nc\nd");
        feed(&mut b, "j3>>");
        assert_eq!(b.text(), "    a\n    b\n    c\n    d");
        feed(&mut b, "Vj<");
        assert_eq!(b.text(), "    a\nb\nc\n    d");
        let (mut b, _) = buf("\tx\ny");
        render(&mut b, &opts);
        feed(&mut b, "j>>");
        assert_eq!(
            b.text(),
            "\tx\n\ty",
            "a tab-indented file indents with tabs"
        );
    }

    /// Plan test 21.
    #[test]
    fn small_edits() {
        let (mut b, _) = buf("abcd");
        feed(&mut b, "rx");
        assert_eq!(b.text(), "xbcd");
        feed(&mut b, "03~");
        assert_eq!(b.text(), "XBCd");
        let (mut b, _) = buf("one two");
        feed(&mut b, "ywwP");
        assert_eq!(b.text(), "one one two");
        let (mut b, _) = buf("foo\n  bar");
        feed(&mut b, "gJ");
        assert_eq!(b.text(), "foo  bar");
        feed(&mut b, "u");
        assert_eq!(b.text(), "foo\n  bar");
        feed(&mut b, "U");
        assert_eq!(b.text(), "foo  bar", "`U` redoes");
        let (mut b, _) = buf("foo\n  bar");
        feed(&mut b, "J");
        assert_eq!(b.text(), "foo bar");
    }

    /// Plan test 22: no key kludge added uses Ctrl or Alt.
    #[test]
    fn no_ctrl_or_alt_in_added_keys() {
        use edtui::events::KeyInput;
        let plain = [KeyInput::new('a').modifiers, KeyInput::shift('A').modifiers];
        let seqs = edtui::events::kludge_key_sequences();
        assert!(
            seqs.len() > 40,
            "the registrations are there: {}",
            seqs.len()
        );
        for (keys, mode) in &seqs {
            for k in keys {
                assert!(
                    plain.contains(&k.modifiers),
                    "{keys:?} in {mode:?} uses a modifier"
                );
            }
        }
        // The kludge-buffer grammar only ever matches plain characters:
        // with Ctrl or Alt, every key it knows falls through untouched.
        // Includes the daily-driver keys: `"` registers, `m` `'` `` ` ``
        // marks, `q` `@` macros, `[` `]` (`]d`), and visual `i` `a` `S`.
        // Editor pass 2 adds `%` and `=` (and `gv gi gl g; g, gq ]c` as
        // second keys, below).
        for (keys, visual) in [
            ("0123456789gzfFtT;,GrdcyJ.YSCsD<>\"mq@'`[]%=", false),
            ("iaSg\"=", true),
        ] {
            for c in keys.chars() {
                for m in [KeyModifiers::CONTROL, KeyModifiers::ALT] {
                    let mut v = crate::vim::VimKeys::default();
                    let got = v.feed(&KeyEvent::new(KeyCode::Char(c), m), visual);
                    assert_eq!(
                        got,
                        Outcome::Run(Command::PassThrough { count: 1 }),
                        "{c} with {m:?}"
                    );
                    assert!(!v.is_pending());
                }
            }
        }
        // Second keys too: `gc`, `ys`, `]d` with Ctrl don't complete.
        for (first, second) in [
            ('g', 'c'),
            ('y', 's'),
            (']', 'd'),
            ('"', 'a'),
            ('g', 'v'),
            ('g', 'i'),
            ('g', 'l'),
            ('g', ';'),
            ('g', ','),
            ('g', 'q'),
            (']', 'c'),
            ('=', '='),
        ] {
            let mut v = crate::vim::VimKeys::default();
            v.feed(&KeyEvent::new(KeyCode::Char(first), KeyModifiers::NONE), false);
            let got = v.feed(&KeyEvent::new(KeyCode::Char(second), KeyModifiers::CONTROL), false);
            assert!(
                matches!(got, Outcome::Cancelled | Outcome::Pending),
                "{first}{second} with Ctrl: {got:?}"
            );
        }
        for token in crate::vim::Z_KEYS {
            assert!(token.chars().all(|c| c.is_ascii_graphic()), "{token}");
        }
    }

    /// Plan test 23.
    #[test]
    fn pending_sequences_block_esc_to_close() {
        for keys in ["3", "d", "f", "g", "z", "di"] {
            let (mut b, _) = buf("hello");
            feed(&mut b, keys);
            assert!(b.has_pending_input(), "{keys} is pending");
            let out = b.handle_event_closing_on_esc(&ev(KeyCode::Esc));
            assert!(
                matches!(out, EditOutcome::Continue),
                "{keys}: Esc cancels, doesn't close"
            );
            assert!(!b.has_pending_input(), "{keys}: cancelled");
            assert_eq!(b.text(), "hello");
        }
    }

    #[test]
    fn visual_delete_over_a_closed_fold_opens_it_first() {
        let (mut b, _) = folded(BLOCKS);
        at(&mut b, 1, 0);
        feed(&mut b, "zcVd");
        assert!(b.folds().closed.is_empty());
        assert_eq!(
            b.text(),
            "top\n  b1\n  b2\nc:\n  d1\nend",
            "only the visible line went"
        );
    }

    /// Plan test 24.
    #[test]
    fn counted_motion_and_operator_across_a_fold() {
        let (mut b, _) = folded(BLOCKS);
        at(&mut b, 1, 0);
        feed(&mut b, "zc");
        at(&mut b, 0, 0);
        feed(&mut b, "3j");
        assert_eq!(cur(&b).0, 5, "top → a: (fold) → c: → d1");
        at(&mut b, 1, 0);
        feed(&mut b, "dj");
        assert!(
            !b.folds().is_closed(1),
            "`dj` from the header opened the fold"
        );
        assert_eq!(b.text(), "top\n  b2\nc:\n  d1\nend");
    }
}

#[cfg(test)]
mod fold_probes {
    //! Measurement probes for the folding / motions plan. `#[ignore]`d:
    //! run with `CARGO_TARGET_DIR=target/probe cargo test --release -p
    //! kludge-buffer fold_probe -- --ignored --nocapture`. Pane 120×50,
    //! the Editor's default decorations, no LSP.
    use super::*;
    use crate::decorations::WhitespaceMode;
    use crossterm::event::KeyEvent;
    use ratatui::{Terminal, backend::TestBackend};
    use std::time::{Duration, Instant};

    fn rust_file(fns: usize) -> String {
        (0..fns)
            .map(|i| {
                format!(
                    "fn f{i}(x: u32) -> u32 {{\n    let mut y = x;\n    if y > 1 {{\n        y += {i};\n    }}\n    y\n}}\n\n"
                )
            })
            .collect()
    }

    fn editor_opts() -> RenderOpts {
        RenderOpts {
            whitespace: WhitespaceMode::Boundary,
            indent_guides: true,
            indent_width: IndentWidth::Auto,
            cursor_line: true,
            trailing_whitespace: true,
            bracket_pairs: true,
            rulers: Vec::new(),
            tab_width: 2,
            wrap: true,
            unicode_glyphs: false,
            ..RenderOpts::default()
        }
    }

    fn editor_buffer(text: &str) -> Buffer {
        let mut b = Buffer::scratch("[probe]".into());
        b.replace("probe.rs", text.to_string(), Some("rs".into()));
        b.editor
            .set_clipboard(edtui::clipboard::InternalClipboard::default());
        b.set_folding(true);
        b
    }

    fn key(c: char) -> Event {
        let m = if c.is_uppercase() {
            KeyModifiers::SHIFT
        } else {
            KeyModifiers::NONE
        };
        Event::Key(KeyEvent::new(KeyCode::Char(c), m))
    }

    fn feed(b: &mut Buffer, s: &str) {
        for c in s.chars() {
            b.handle_event(&key(c));
        }
    }

    fn frame(term: &mut Terminal<TestBackend>, b: &mut Buffer, opts: &RenderOpts) -> Duration {
        let t = Instant::now();
        term.draw(|f| {
            let a = f.area();
            b.render_with_opts(f, a, true, opts);
        })
        .unwrap();
        t.elapsed()
    }

    fn median(mut v: Vec<Duration>) -> Duration {
        v.sort();
        v[v.len() / 2]
    }

    fn cached_render(b: &mut Buffer, opts: &RenderOpts) -> Duration {
        let mut term = Terminal::new(TestBackend::new(120, 50)).unwrap();
        for _ in 0..5 {
            frame(&mut term, b, opts);
        }
        median((0..101).map(|_| frame(&mut term, b, opts)).collect())
    }

    #[test]
    #[ignore]
    fn fold_probe_render_cost() {
        let text = rust_file(1250);
        let opts = editor_opts();
        let mut off = editor_buffer(&text);
        off.set_folding(false);
        let mut open = editor_buffer(&text);
        let mut closed = editor_buffer(&text);
        feed(&mut closed, "zM");
        assert!(closed.editor.hidden.ranges().len() >= 1250);
        let (a, b, c) = (
            cached_render(&mut off, &opts),
            cached_render(&mut open, &opts),
            cached_render(&mut closed, &opts),
        );
        println!(
            "PROBE render 10k lines 120x50: folding off {a:?}, on no folds closed {b:?}, zM {c:?} (lines={})",
            off.editor.lines.len()
        );
    }

    #[test]
    #[ignore]
    fn fold_probe_recompute() {
        let text = rust_file(1250);
        let mut b = editor_buffer(&text);
        let t = Instant::now();
        let n = 50;
        for _ in 0..n {
            let _ = crate::folds::indent_folds(&b.editor.lines, 2);
        }
        let indent_only = t.elapsed() / n;
        let mut full = Vec::new();
        for _ in 0..n {
            b.text_rev += 1;
            let t = Instant::now();
            b.refresh_folds();
            full.push(t.elapsed());
        }
        println!(
            "PROBE recompute 10k lines: indent_folds {indent_only:?}, full refresh (hash + ranges + hidden) median {:?} max {:?}",
            median(full.clone()),
            full.iter().max().unwrap()
        );
    }

    #[test]
    #[ignore]
    fn fold_probe_j_across_200_closed_folds() {
        let text = rust_file(200);
        let opts = editor_opts();
        let mut b = editor_buffer(&text);
        feed(&mut b, "zMgg");
        assert_eq!(b.editor.hidden.ranges().len(), 200);
        let mut term = Terminal::new(TestBackend::new(120, 50)).unwrap();
        frame(&mut term, &mut b, &opts);
        let mut frames = Vec::new();
        for _ in 0..450 {
            let t = Instant::now();
            b.handle_event(&key('j'));
            term.draw(|f| {
                let a = f.area();
                b.render_with_opts(f, a, true, &opts);
            })
            .unwrap();
            frames.push(t.elapsed());
        }
        let max = *frames.iter().max().unwrap();
        println!(
            "PROBE j x450 over 200 closed folds (key + frame): median {:?} max {max:?} (cursor row {})",
            median(frames),
            b.editor.cursor.row
        );
    }

    #[test]
    #[ignore]
    fn fold_probe_counted_motion_and_dot() {
        let text = rust_file(1250);
        let mut b = editor_buffer(&text);
        b.set_folding(false);
        let t = Instant::now();
        feed(&mut b, "100j");
        let j = t.elapsed();
        assert_eq!(b.editor.cursor.row, 100);
        feed(&mut b, "gg");
        feed(&mut b, "dd");
        let before = b.text();
        let t = Instant::now();
        feed(&mut b, "100.");
        let dot = t.elapsed();
        assert_eq!(b.editor.lines.len(), text.split('\n').count() - 101);
        feed(&mut b, "u");
        assert_eq!(b.text(), before, "one undo reverts `100.`");
        println!("PROBE 10k lines: `100j` {j:?}, `100.` after dd {dot:?} (one `u` reverts it)");
    }
}

#[cfg(test)]
mod window_tests {
    //! The windowed syntax cache and `shed_caches` (editor-diet plan,
    //! tests 1–3). A 10k-line Rust file in a 120×40 pane with the
    //! Editor's decorations and folding on.
    use super::*;
    use crate::decorations::WhitespaceMode;
    use crossterm::event::KeyEvent;
    use ratatui::{Terminal, backend::TestBackend};

    const W: u16 = 120;
    const H: u16 = 40;
    /// Text rows in the pane: the border takes two, the modeline one.
    const VIEW: usize = H as usize - 3;

    fn rust_file(fns: usize) -> String {
        (0..fns)
            .map(|i| {
                format!(
                    "/// Doc for f{i} (with [brackets]).\nfn f{i}(x: u32) -> u32 {{\n    /* block {{ comment\n       still */ let s = \"{{{i}}}\";\n    if x > 1 {{ x + {i} }} else {{ s.len() as u32 }}\n}}\n\n\n"
                )
            })
            .collect()
    }

    fn opts() -> RenderOpts {
        RenderOpts {
            whitespace: WhitespaceMode::Boundary,
            indent_guides: true,
            indent_width: IndentWidth::Auto,
            cursor_line: true,
            trailing_whitespace: true,
            bracket_pairs: true,
            rulers: vec![100],
            tab_width: 4,
            wrap: true,
            unicode_glyphs: false,
            ..RenderOpts::default()
        }
    }

    fn buffer(text: &str) -> Buffer {
        let mut b = Buffer::scratch("[diet]".into());
        b.replace("diet.rs", text.to_string(), Some("rs".into()));
        b.editor
            .set_clipboard(edtui::clipboard::InternalClipboard::default());
        b.set_folding(true);
        b
    }

    fn feed(b: &mut Buffer, s: &str) {
        for c in s.chars() {
            let m = if c.is_uppercase() {
                KeyModifiers::SHIFT
            } else {
                KeyModifiers::NONE
            };
            b.handle_event(&Event::Key(KeyEvent::new(KeyCode::Char(c), m)));
        }
    }

    fn frame(b: &mut Buffer) -> ratatui::buffer::Buffer {
        let mut term = Terminal::new(TestBackend::new(W, H)).unwrap();
        // Three draws: edtui learns the pane height on its first render and
        // scrolls on the next, and the decorations use last frame's
        // viewport — so the third is the settled frame.
        for _ in 0..3 {
            term.draw(|f| {
                let a = f.area();
                b.render_with_opts(f, a, true, &opts());
            })
            .unwrap();
        }
        term.backend().buffer().clone()
    }

    fn big() -> (Buffer, Buffer) {
        let text = rust_file(1250);
        let windowed = buffer(&text);
        let mut reference = buffer(&text);
        reference.syntax_cache.set_unbounded(true);
        assert_eq!(windowed.editor.lines.len(), 10_001);
        (windowed, reference)
    }

    /// Test 1: spans are held for about a screen, and the output is
    /// cell-for-cell what the keep-everything cache draws, at the top,
    /// the middle and the end — including after jumps that force a
    /// re-parse from a checkpoint.
    #[test]
    fn windowed_cache_renders_identically_and_stays_bounded() {
        let (mut win, mut full) = big();
        for (label, keys) in [
            ("top", ""),
            ("end", "G"),
            ("top again", "gg"),
            ("middle", "5000G"),
            ("end again", "G"),
            ("near middle", "4990G"),
        ] {
            feed(&mut win, keys);
            feed(&mut full, keys);
            let a = frame(&mut win);
            let b = frame(&mut full);
            assert_eq!(a, b, "{label}: windowed render differs from unbounded");
            assert!(
                win.syntax_span_rows() <= 3 * (3 * VIEW),
                "{label}: {} span rows for a {VIEW}-row view",
                win.syntax_span_rows()
            );
            if label.starts_with("end") {
                assert!(
                    win.syntax_span_rows() <= 3 * VIEW,
                    "{label}: {} span rows at the end for a {VIEW}-row view",
                    win.syntax_span_rows()
                );
            }
        }
        assert!(
            full.syntax_span_rows() > 10 * win.syntax_span_rows(),
            "the reference really is unbounded: {} vs {}",
            full.syntax_span_rows(),
            win.syntax_span_rows()
        );
    }

    /// An edit mid-file rolls the prefix back to a checkpoint; what is
    /// drawn after it still matches the keep-everything cache, both at
    /// the edit and far below it (an opened `/*` swallows the rest).
    #[test]
    fn edits_mid_file_match_the_unbounded_cache() {
        let (mut win, mut full) = big();
        let esc = Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        for b in [&mut win, &mut full] {
            feed(b, "G");
            frame(b);
            feed(b, "5000G");
            frame(b);
            feed(b, "O/* open");
            b.handle_event(&esc);
        }
        assert_eq!(frame(&mut win), frame(&mut full), "at the edit");
        feed(&mut win, "G");
        feed(&mut full, "G");
        assert_eq!(frame(&mut win), frame(&mut full), "below the edit");
        assert!(win.syntax_span_rows() <= 3 * VIEW);
    }

    /// Typing carries its rows to the caches (`ChangeLog::rows`): the
    /// syntax cache, the bracket table and the fold hashes redo only those
    /// rows, and every frame is cell-for-cell what a twin draws whose
    /// caches take each change the old way (`unknown()`: first changed
    /// row found by hashing, rolled back to a checkpoint, folds re-hashed
    /// whole) - through letters, Enter, Backspace joining rows, an opened
    /// and closed block comment and string, `dd` / `p` / `J` / `u`, with
    /// several keys between frames too.
    #[test]
    fn typing_redoes_only_its_rows_and_draws_what_a_rescan_draws() {
        let text = rust_file(120);
        let mut fast = buffer(&text);
        let mut slow = buffer(&text);
        let code = |c: KeyCode| Event::Key(KeyEvent::new(c, KeyModifiers::NONE));
        let ch = |c: char| {
            let m = if c.is_uppercase() {
                KeyModifiers::SHIFT
            } else {
                KeyModifiers::NONE
            };
            Event::Key(KeyEvent::new(KeyCode::Char(c), m))
        };
        let mut script: Vec<(Event, bool)> = Vec::new();
        let mut keys = |s: &str, draw: bool| {
            for c in s.chars() {
                let ev = match c {
                    '\n' => code(KeyCode::Enter),
                    '\u{8}' => code(KeyCode::Backspace),
                    '\u{1b}' => code(KeyCode::Esc),
                    c => ch(c),
                };
                script.push((ev, draw));
            }
        };
        // Every fold closed first: the hidden rows must follow too.
        keys("zM", true);
        keys("500G", true);
        keys("A let y = 1;\nfoo(\"bar\")", true);
        keys("\u{8}\u{8}\u{8}\u{8}\u{8}\u{8}", true);
        keys("\n/* opened", true);
        keys("\n still open", false);
        keys(" */ closed", true);
        keys("\u{1b}0i\u{8}\u{8}", true);
        keys("\u{1b}ddjp", true);
        keys("kJx", false);
        keys("u", true);
        keys("Gox \"half", true);
        keys("\u{8}\u{8}\u{8}\u{8}\u{8}\u{1b}", true);
        keys("ggOfn top() {}\u{1b}", true);
        keys("300Gi{{\u{1b}", true);
        for (i, (ev, draw)) in script.iter().enumerate() {
            fast.handle_event(ev);
            slow.decor_dirty.unknown();
            slow.fold_log.unknown();
            slow.handle_event(ev);
            slow.decor_dirty.unknown();
            if *draw {
                assert_eq!(frame(&mut fast), frame(&mut slow), "key {i}: {ev:?}");
                assert_eq!(fast.fold.state, slow.fold.state, "key {i}");
                assert_eq!(fast.editor.hidden, slow.editor.hidden, "key {i}");
                assert_eq!(fast.fold.hashes, slow.fold.hashes, "key {i}");
            }
        }
        assert_eq!(fast.text(), slow.text());
        assert_eq!(fast.last_sent_text, lines_text(&fast.editor.lines));

        // A letter typed inside a line re-parses that one row, and no key
        // of an insert - letters, Backspace, Enter - builds the whole text.
        feed(&mut fast, "400GA");
        frame(&mut fast);
        let whole = WHOLE_TEXT_PASSES.with(std::cell::Cell::get);
        for c in "abc".chars() {
            let before = fast.syntax_parses();
            feed(&mut fast, &c.to_string());
            frame(&mut fast);
            assert_eq!(fast.syntax_parses() - before, 1, "typing `{c}`");
        }
        for ev in [code(KeyCode::Backspace), code(KeyCode::Enter), ch('x')] {
            fast.handle_event(&ev);
            frame(&mut fast);
        }
        assert_eq!(WHOLE_TEXT_PASSES.with(std::cell::Cell::get), whole);
        assert_eq!(fast.last_sent_text, lines_text(&fast.editor.lines));
    }

    /// The fallback folds (indent, Markdown) after every key of an insert
    /// session - letters, a new heading, a fence opened and closed,
    /// indenting, Backspace and Enter - equal a fresh `indent_folds` /
    /// `markdown_folds` of the text, though most keys reuse the cached
    /// ranges.
    #[test]
    fn fallback_folds_follow_typing_like_a_rescan() {
        let md =
            "# Top\n\nintro\n\n## One\n\ntext\n\n```\n# not a heading\n```\n\n## Two\n\nmore\n"
                .repeat(20);
        let py = "def a():\n    x = 1\n    if x:\n        y = 2\n\n    return y\n\n".repeat(20);
        for (name, ext, text, keys) in [
            (
                "notes.md",
                "md",
                md,
                "40GA words\n# New\n\n```\n# in code\n```\u{8}\u{8}\u{8}\u{8}\u{8}\nmore #x",
            ),
            (
                "a.py",
                "py",
                py,
                "30GA more\n    deeper\nback\u{8}\u{8}\u{8}\u{8}\u{8}\u{8}\u{8}\u{8}\u{8}z",
            ),
        ] {
            let mut b = Buffer::scratch("[folds]".into());
            b.replace(name, text, Some(ext.into()));
            b.set_folding(true);
            frame(&mut b);
            for c in keys.chars() {
                let ev = match c {
                    '\n' => Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
                    '\u{8}' => Event::Key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE)),
                    c => Event::Key(KeyEvent::new(
                        KeyCode::Char(c),
                        if c.is_uppercase() {
                            KeyModifiers::SHIFT
                        } else {
                            KeyModifiers::NONE
                        },
                    )),
                };
                b.handle_event(&ev);
                let want = if ext == "md" {
                    crate::folds::markdown_folds(&b.editor.lines)
                } else {
                    crate::folds::indent_folds(&b.editor.lines, 4)
                };
                let mut fresh = crate::folds::FoldState::default();
                fresh.set_ranges(want, b.fold.state.source);
                assert_eq!(b.fold.state.ranges, fresh.ranges, "{name}: after {c:?}");
            }
        }
    }

    /// Server fold ranges (and folding off and on, a fresh answer, a
    /// fallback answer) under typing: the fold state and hidden rows after
    /// every key equal a twin's that re-hashes and re-sets everything.
    #[test]
    fn lsp_folds_follow_typing_like_a_recompute() {
        let text = rust_file(60);
        let mut fast = buffer(&text);
        let mut slow = buffer(&text);
        let lsp: Vec<lsp_types::FoldingRange> = (0..60)
            .map(|i| lsp_types::FoldingRange {
                start_line: i * 8 + 1,
                end_line: i * 8 + 5,
                ..Default::default()
            })
            .collect();
        for b in [&mut fast, &mut slow] {
            frame(b);
            b.apply_lsp_folds(Some(lsp.clone()));
            feed(b, "zM100G");
        }
        let code = |c: KeyCode| Event::Key(KeyEvent::new(c, KeyModifiers::NONE));
        let mut steps: Vec<Event> = "A abc"
            .chars()
            .map(|c| Event::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)))
            .collect();
        steps.extend([
            code(KeyCode::Enter),
            code(KeyCode::Backspace),
            code(KeyCode::Backspace),
        ]);
        steps.extend(
            "xyz"
                .chars()
                .map(|c| Event::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE))),
        );
        for (i, ev) in steps.iter().enumerate() {
            fast.handle_event(ev);
            slow.fold_log.unknown();
            slow.handle_event(ev);
            if i == 4 {
                // A new answer mid-typing, then folding off and on.
                for b in [&mut fast, &mut slow] {
                    b.apply_lsp_folds(Some(lsp[..30].to_vec()));
                    b.set_folding(false);
                    b.set_folding(true);
                }
            }
            if i == 8 {
                for b in [&mut fast, &mut slow] {
                    b.apply_lsp_folds(None);
                }
            }
            frame(&mut fast);
            slow.fold_log.unknown();
            frame(&mut slow);
            assert_eq!(fast.fold.state, slow.fold.state, "step {i}");
            assert_eq!(fast.editor.hidden, slow.editor.hidden, "step {i}");
            assert_eq!(fast.fold.hashes, slow.fold.hashes, "step {i}");
        }
    }

    /// Test 2: once the prefix has been parsed, `G` / `gg` re-parse only
    /// the new window plus at most one checkpoint interval before it.
    #[test]
    fn jumps_after_the_first_pass_parse_from_checkpoints() {
        let (mut b, _) = big();
        frame(&mut b);
        let before = b.syntax_parses();
        feed(&mut b, "G");
        frame(&mut b);
        let first = b.syntax_parses() - before;
        assert!(first >= 9_000, "the first G parses the prefix: {first}");
        feed(&mut b, "gg");
        frame(&mut b);
        for keys in ["G", "gg", "G", "gg"] {
            let before = b.syntax_parses();
            feed(&mut b, keys);
            frame(&mut b);
            let delta = b.syntax_parses() - before;
            let limit = b.syntax_span_rows() + crate::syntax::CHECKPOINT_EVERY;
            assert!(
                delta <= limit,
                "`{keys}` parsed {delta} rows; window + one checkpoint is {limit}"
            );
        }
    }

    /// Test 3: `shed_caches` empties the render caches and keeps text,
    /// cursor and mode; the next frame rebuilds them and matches.
    #[test]
    fn shed_caches_drops_and_rebuilds_to_the_same_frame() {
        let (mut b, _) = big();
        feed(&mut b, "5000G");
        let before = frame(&mut b);
        let text = b.text();
        let cursor = b.editor.cursor;
        assert!(b.syntax_span_rows() > 0);
        assert!(b.bracket_cache.rows() > 0);
        assert!(!b.fold.state.ranges.is_empty());
        assert!(!b.screen_rows.is_empty());

        b.shed_caches();
        assert_eq!(b.syntax_span_rows(), 0);
        assert_eq!(b.bracket_cache.rows(), 0);
        assert!(b.fold.state.ranges.is_empty());
        assert!(b.fold.hashes.is_empty());
        assert!(b.screen_rows.is_empty());
        assert_eq!(b.text(), text);
        assert_eq!(b.editor.cursor, cursor);

        let after = frame(&mut b);
        assert_eq!(after, before, "rebuilt frame matches the pre-shed one");
        assert!(b.syntax_span_rows() > 0);
        assert!(b.bracket_cache.rows() > 0);
        assert!(!b.fold.state.ranges.is_empty());
        assert_eq!(b.text(), text);
        assert_eq!(b.editor.cursor, cursor);
    }

    /// Test 8 (probe): keystroke -> frame p99 on the 10k-line file, for
    /// motions, jumps and edits. `#[ignore]`d; run in release:
    /// `CARGO_TARGET_DIR=target/probe cargo test --release -p
    /// kludge-buffer diet_probe -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn diet_probe_key_to_frame_p99() {
        use std::time::{Duration, Instant};
        let (mut b, _) = big();
        fn draw(term: &mut Terminal<TestBackend>, b: &mut Buffer) {
            term.draw(|f| {
                let a = f.area();
                b.render_with_opts(f, a, true, &opts());
            })
            .unwrap();
        }
        fn run(term: &mut Terminal<TestBackend>, b: &mut Buffer, keys: &[Event]) -> Vec<Duration> {
            keys.iter()
                .map(|k| {
                    let t = Instant::now();
                    b.handle_event(k);
                    draw(term, b);
                    t.elapsed()
                })
                .collect()
        }
        let mut term = Terminal::new(TestBackend::new(W, 50)).unwrap();
        for _ in 0..3 {
            draw(&mut term, &mut b);
        }
        let esc = Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        let ch = |c: char| {
            let m = if c.is_uppercase() {
                KeyModifiers::SHIFT
            } else {
                KeyModifiers::NONE
            };
            Event::Key(KeyEvent::new(KeyCode::Char(c), m))
        };
        let pct = |mut v: Vec<Duration>, p: f64| {
            v.sort();
            v[((v.len() as f64 - 1.0) * p).round() as usize]
        };
        // Warm the prefix once (the first `G` parses 10k rows).
        feed(&mut b, "G");
        draw(&mut term, &mut b);
        feed(&mut b, "gg");
        draw(&mut term, &mut b);

        let mut motions: Vec<Event> = Vec::new();
        motions.extend(std::iter::repeat_n(ch('j'), 400));
        motions.extend(std::iter::repeat_n(ch('k'), 200));
        motions.extend(std::iter::repeat_n(ch('w'), 200));
        let nav = run(&mut term, &mut b, &motions);

        let mut jumps: Vec<Event> = Vec::new();
        for _ in 0..50 {
            jumps.extend([ch('G'), ch('g'), ch('g')]);
        }
        let jmp = run(&mut term, &mut b, &jumps);

        feed(&mut b, "5000G");
        draw(&mut term, &mut b);
        let mut edits: Vec<Event> = vec![ch('o')];
        for _ in 0..40 {
            edits.extend("let x = (1 + 2);".chars().map(ch));
            edits.push(Event::Key(KeyEvent::new(
                KeyCode::Enter,
                KeyModifiers::NONE,
            )));
        }
        edits.push(esc);
        let ed = run(&mut term, &mut b, &edits);

        let all: Vec<Duration> = nav.iter().chain(&jmp).chain(&ed).copied().collect();
        println!(
            "PROBE key->frame 10k lines {W}x50: motions p50 {:?} p99 {:?} | G/gg p50 {:?} p99 {:?} | typing p50 {:?} p99 {:?} | all p99 {:?} max {:?} | span rows {}",
            pct(nav.clone(), 0.5),
            pct(nav, 0.99),
            pct(jmp.clone(), 0.5),
            pct(jmp, 0.99),
            pct(ed.clone(), 0.5),
            pct(ed, 0.99),
            pct(all.clone(), 0.99),
            all.iter().max().unwrap(),
            b.syntax_span_rows(),
        );
        assert!(pct(all, 0.99) <= Duration::from_millis(5), "p99 over 5 ms");
    }

    /// A closed fold is view state: shedding keeps it (and the ranges it
    /// needs), so the frame is unchanged.
    #[test]
    fn shed_caches_keeps_closed_folds() {
        let (mut b, _) = big();
        feed(&mut b, "zM");
        let before = frame(&mut b);
        let closed = b.fold.state.closed.len();
        assert!(closed > 1000);
        b.shed_caches();
        assert_eq!(b.fold.state.closed.len(), closed);
        assert_eq!(frame(&mut b), before);
    }

    /// A key that arrives before any render after a shed still sees the
    /// fold ranges (`zc` needs them).
    #[test]
    fn keys_after_a_shed_rebuild_folds_first() {
        let (mut b, _) = big();
        feed(&mut b, "2G");
        frame(&mut b);
        b.shed_caches();
        feed(&mut b, "zc");
        assert!(!b.fold.state.closed.is_empty(), "zc closed a fold");
    }
}

#[cfg(test)]
mod paste_tests {
    use super::*;

    fn key(c: KeyCode) -> Event {
        Event::Key(KeyEvent::new(c, KeyModifiers::NONE))
    }

    fn typed(b: &mut Buffer, s: &str) {
        for c in s.chars() {
            b.handle_event(&key(KeyCode::Char(c)));
        }
    }

    #[test]
    fn a_paste_in_insert_mode_lands_at_the_cursor_with_its_newlines() {
        let mut b = Buffer::scratch_host_persisted("[t]".into(), "ab".into());
        typed(&mut b, "liQ");
        b.handle_event(&Event::Paste("X=1\r\nY=2\n".into()));
        assert_eq!(b.text(), "aQX=1\nY=2\nb");
        assert!(matches!(b.editor.mode, EditorMode::Insert));
        assert!(b.dirty);
        // The paste is its own undo step: undo keeps what was typed
        // before it, a second undo takes that too.
        b.handle_event(&key(KeyCode::Esc));
        typed(&mut b, "u");
        assert_eq!(b.text(), "aQb");
        typed(&mut b, "u");
        assert_eq!(b.text(), "ab");
    }

    #[test]
    fn a_paste_in_normal_mode_inserts_after_the_cursor_and_undoes_in_one_step() {
        let mut b = Buffer::scratch_host_persisted("[t]".into(), "KEEP=1".into());
        b.handle_event(&Event::Paste("A=1\nB=2\n".into()));
        assert_eq!(b.text(), "KA=1\nB=2\nEEP=1");
        assert!(b.is_normal_mode());
        // On the last pasted character: the end of the row the trailing
        // newline ended.
        assert_eq!(b.editor.cursor, Index2::new(1, 2));
        typed(&mut b, "u");
        assert_eq!(b.text(), "KEEP=1");
    }

    /// The user's case: `CLOUD_USER=` with the cursor on `=` (after `$`).
    #[test]
    fn a_normal_mode_paste_on_the_last_char_appends_after_it() {
        let mut b = Buffer::scratch_host_persisted("[t]".into(), "CLOUD_USER=\nX=1".into());
        typed(&mut b, "$");
        b.handle_event(&Event::Paste("value".into()));
        assert_eq!(b.text(), "CLOUD_USER=value\nX=1");
        assert!(b.is_normal_mode());
        assert_eq!(b.editor.cursor, Index2::new(0, 15), "on the `e` of `value`");
        // `u` restores it, `U` (redo) brings it back.
        typed(&mut b, "u");
        assert_eq!(b.text(), "CLOUD_USER=\nX=1");
        typed(&mut b, "U");
        assert_eq!(b.text(), "CLOUD_USER=value\nX=1");
    }

    #[test]
    fn a_normal_mode_paste_mid_line_and_on_an_empty_line() {
        let mut b = Buffer::scratch_host_persisted("[t]".into(), "ac\n\nz".into());
        b.handle_event(&Event::Paste("b".into()));
        assert_eq!(b.text(), "abc\n\nz");
        assert_eq!(b.editor.cursor, Index2::new(0, 1));
        typed(&mut b, "j");
        b.handle_event(&Event::Paste("xy".into()));
        assert_eq!(b.text(), "abc\nxy\nz", "column 0 on an empty line");
        assert_eq!(b.editor.cursor, Index2::new(1, 1));
        typed(&mut b, "u");
        assert_eq!(b.text(), "abc\n\nz");
        typed(&mut b, "u");
        assert_eq!(b.text(), "ac\n\nz");
    }

    #[test]
    fn the_command_line_takes_the_first_line_and_readonly_ignores_it() {
        let mut b = Buffer::scratch_host_persisted("[t]".into(), "x".into());
        typed(&mut b, ":");
        b.handle_event(&Event::Paste("set nu\nrm -rf".into()));
        assert_eq!(b.command.as_deref(), Some(":set nu"));
        let mut r = Buffer::scratch_host_persisted("[t]".into(), "x".into());
        r.readonly = true;
        r.handle_event(&Event::Paste("y".into()));
        assert_eq!(r.text(), "x");
    }
}

#[cfg(test)]
#[path = "daily_tests.rs"]
mod daily_tests;

#[cfg(test)]
#[path = "pass2_tests.rs"]
mod pass2_tests;

#[cfg(test)]
#[path = "wrap_motion_tests.rs"]
mod wrap_motion_tests;

/// A key edtui has no variant for (`F6`, `S-Tab`, `Insert`, a media key)
/// used to panic in its crossterm conversion and end the session; a
/// buffer ignores it now, in every mode, and the text stays as it was.
#[cfg(test)]
mod unknown_key_tests {
    use super::*;
    use crossterm::event::{MediaKeyCode, ModifierKeyCode};

    #[test]
    fn keys_edtui_lacks_are_ignored_in_every_mode() {
        let odd = [
            KeyCode::F(2),
            KeyCode::F(6),
            KeyCode::F(12),
            KeyCode::BackTab,
            KeyCode::Insert,
            KeyCode::Null,
            KeyCode::CapsLock,
            KeyCode::Menu,
            KeyCode::KeypadBegin,
            KeyCode::Media(MediaKeyCode::Play),
            KeyCode::Modifier(ModifierKeyCode::LeftShift),
        ];
        let key = |code| Event::Key(KeyEvent::new(code, KeyModifiers::NONE));
        // Normal, insert (`i`), search (`/`), the `:` line, visual (`v`).
        for enter in ["", "i", "/", ":", "v"] {
            let mut b = Buffer::scratch_with_text("[t]".into(), "hello\nworld\n", None);
            for c in enter.chars() {
                b.handle_event(&key(KeyCode::Char(c)));
            }
            for code in odd {
                b.handle_event(&key(code));
            }
            b.handle_event(&key(KeyCode::Esc));
            assert_eq!(b.text(), "hello\nworld\n", "after `{enter}`");
        }
    }
}

/// A key that changes no text costs a compare of the rows (`seen_lines`),
/// and every change - by a key, a paste, an edit off the key path - is
/// still published, counted and reflected in `dirty`.
/// The completion popup builds rows for what it shows only, and draws
/// exactly what the list of every item drew: 3,000 items, the selection
/// at the top, inside the first screen, at its edge, past it, at the end;
/// a list shorter than the popup; a popup squeezed by a short pane.
#[cfg(test)]
mod completion_popup_tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    fn ui(n: usize, selected: usize) -> CompletionUi {
        CompletionUi {
            items: (0..n)
                .map(|i| CompletionItem {
                    label: format!("item_{i}"),
                    kind: Some(CompletionItemKind::FUNCTION),
                    detail: (i % 3 == 0).then(|| format!("fn() -> T{i}")),
                    ..CompletionItem::default()
                })
                .collect(),
            selected,
        }
    }

    fn draw(h: u16, f: impl Fn(&mut Frame, Rect)) -> ratatui::buffer::Buffer {
        let mut term = Terminal::new(TestBackend::new(60, h)).unwrap();
        term.draw(|fr| {
            let a = fr.area();
            f(fr, a)
        })
        .unwrap();
        term.backend().buffer().clone()
    }

    #[test]
    fn the_popup_draws_what_the_whole_list_drew() {
        let cursor = Some(ScreenPosition { x: 3, y: 2 });
        for (n, h) in [(3000usize, 30u16), (5, 30), (3000, 6)] {
            for selected in [0, 3, 7, 8, 9, 1500, n - 1] {
                if selected >= n {
                    continue;
                }
                let u = ui(n, selected);
                let windowed = draw(h, |f, a| render_completion_popup(f, a, cursor, &u));
                // The old way: every item in the list, scrolled by ratatui.
                let whole = draw(h, |f, a| {
                    let max_label = u
                        .items
                        .iter()
                        .map(|i| i.label.chars().count())
                        .max()
                        .unwrap();
                    let detail = u
                        .items
                        .iter()
                        .filter_map(|i| i.detail.as_ref().map(|d| d.chars().count()))
                        .max()
                        .unwrap_or(0);
                    let inner = (max_label + 1 + 4 + 1 + detail).max(20);
                    let pw = (inner as u16 + 2).min(a.width.saturating_sub(2)).min(80);
                    let ph = (u.items.len() as u16 + 2).min(10).min(a.height);
                    let y = if 3 + ph <= a.height {
                        3
                    } else {
                        2u16.saturating_sub(ph)
                    };
                    let popup = Rect {
                        x: 3,
                        y,
                        width: pw,
                        height: ph,
                    };
                    let (list, mut state) = completion_list(&u, 0, u.items.len());
                    kludge_tab_api::overlay::clear(f, popup);
                    f.render_stateful_widget(list, popup, &mut state);
                });
                assert_eq!(windowed, whole, "{n} items, pane {h}, selected {selected}");
            }
        }
    }
}

#[cfg(test)]
mod seen_lines_tests {
    use super::*;
    use crossterm::event::KeyEvent;

    fn key(b: &mut Buffer, c: char) {
        b.handle_event(&Event::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)));
    }

    fn in_step(b: &Buffer) {
        assert_eq!(b.last_sent_text, lines_text(&b.editor.lines));
        assert_eq!(b.text(), lines_text(&b.editor.lines));
        assert_eq!(b.dirty, b.text() != b.original_text);
    }

    #[test]
    fn a_motion_copies_nothing_and_every_change_is_still_seen() {
        let mut b = Buffer::scratch_host_persisted("[t]".into(), "one\ntwo\nthree\n".into());
        key(&mut b, 'j');
        assert!(b.seen_lines.is_some());
        let rev = b.text_rev();
        key(&mut b, 'j');
        assert_eq!(b.text_rev(), rev, "a motion is no change");
        in_step(&b);
        key(&mut b, 'x');
        assert_eq!(b.text_rev(), rev + 1);
        assert_eq!(b.last_sent_text, "one\ntwo\nhree\n");
        in_step(&b);
        // A paste changes the rows off the key path; the next key sees it.
        b.handle_event(&Event::Paste("Z".into()));
        key(&mut b, 'k');
        in_step(&b);
        assert!(b.text().contains('Z'));
        // A host's edit, then a motion: nothing stale.
        b.set_text_edited("one\ntwo\nthree\n");
        key(&mut b, 'j');
        in_step(&b);
        assert!(!b.dirty);
        // Undo back through the host edit and the paste.
        key(&mut b, 'u');
        in_step(&b);
        // Shed, then a key: rebuilt, same answers.
        b.shed_caches();
        key(&mut b, 'k');
        in_step(&b);
        assert!(b.seen_lines.is_some());
    }
}
