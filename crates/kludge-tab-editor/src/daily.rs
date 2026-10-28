//! The Editor's daily-driver plumbing: the cross-file jump list, global
//! marks, the LSP group (`<leader> r ...`: rename, references, format,
//! symbols, diagnostics) and the edits that land in several files at once
//! (a rename's `WorkspaceEdit`, the search modal's project replace).
//!
//! Edits go through the same places any edit does: an open buffer takes
//! them as one undo step (and publishes to the shared store), a file
//! another session has dirty is updated in the store, and a file nobody
//! has open is written to disk.

use super::*;
use kludge_lsp::SymbolEntry;
use lsp_types::{
    DocumentChangeOperation, DocumentChanges, Location, OneOf, TextEdit, Url, WorkspaceEdit,
};

/// Two locations on the same line of the same file (the jump list keeps
/// each line once).
pub(crate) fn same_line(a: &JumpLoc, b: &JumpLoc) -> bool {
    a.0 == b.0 && a.1 == b.1
}

/// Apply the tab's `[editor]` editing aids and registers to `buf`.
pub(crate) fn prep(
    buf: &mut Buffer,
    registers: &Registers,
    auto_indent: bool,
    auto_pairs: bool,
    fos: &kludge_config::FormatOnSave,
) {
    buf.set_registers(registers.clone());
    buf.set_auto_edit(auto_indent, auto_pairs);
    buf.set_format_on_save(fos.applies_to(buf.syntax_ext.as_deref()));
}

pub(crate) fn utf16_to_char(line: &str, u: u32) -> usize {
    let mut units = 0u32;
    for (i, c) in line.chars().enumerate() {
        if units >= u {
            return i;
        }
        units += c.len_utf16() as u32;
    }
    line.chars().count()
}

/// A path shortened for a picker row: relative to `root` when under it.
pub(crate) fn short(path: &Path, root: Option<&Path>) -> String {
    root.and_then(|r| path.strip_prefix(r).ok())
        .unwrap_or(path)
        .display()
        .to_string()
}

/// The per-file text edits in a `WorkspaceEdit` (`changes` or
/// `documentChanges`; create / rename / delete operations are skipped).
pub(crate) fn workspace_edit_files(edit: &WorkspaceEdit) -> Vec<(PathBuf, Vec<TextEdit>)> {
    let mut out: Vec<(PathBuf, Vec<TextEdit>)> = Vec::new();
    let mut add = |uri: &Url, edits: Vec<TextEdit>| {
        if let Ok(p) = uri.to_file_path() {
            match out.iter_mut().find(|(q, _)| *q == p) {
                Some((_, v)) => v.extend(edits),
                None => out.push((p, edits)),
            }
        }
    };
    if let Some(dc) = &edit.document_changes {
        let docs: Vec<&lsp_types::TextDocumentEdit> = match dc {
            DocumentChanges::Edits(v) => v.iter().collect(),
            DocumentChanges::Operations(ops) => ops
                .iter()
                .filter_map(|o| match o {
                    DocumentChangeOperation::Edit(e) => Some(e),
                    DocumentChangeOperation::Op(_) => None,
                })
                .collect(),
        };
        for d in docs {
            let edits = d
                .edits
                .iter()
                .map(|e| match e {
                    OneOf::Left(t) => t.clone(),
                    OneOf::Right(a) => a.text_edit.clone(),
                })
                .collect();
            add(&d.text_document.uri, edits);
        }
    } else if let Some(ch) = &edit.changes {
        let mut uris: Vec<&Url> = ch.keys().collect();
        uris.sort();
        for u in uris {
            add(u, ch[u].clone());
        }
    }
    out
}

impl EditorTab {
    /// Where the cursor is now, as a jump-list location.
    pub(crate) fn here_loc(&self) -> Option<JumpLoc> {
        let b = self.active_buffer()?;
        Some((b.path.clone(), b.editor.cursor.row, b.editor.cursor.col))
    }

    /// Open (or focus) the location's file and put the cursor there.
    pub(crate) fn goto_loc(&mut self, loc: &JumpLoc) {
        let open_here = self.active_buffer().is_some_and(|b| b.path == loc.0);
        if !open_here {
            self.open_or_focus(loc.0.clone());
        }
        if let Some(buf) = self.active_buffer_mut()
            && buf.path == loc.0
        {
            buf.jump_to(loc.1, loc.2);
        }
    }

    /// `<leader> [`: back through the jump list.
    pub(crate) fn jump_back(&mut self) {
        let Some(here) = self.here_loc() else { return };
        match self.jumps.back(here, same_line) {
            Some(loc) => self.goto_loc(&loc),
            None => self.set_status("jump list: at the oldest entry".into(), StatusKind::Info),
        }
    }

    /// `<leader> ]`: forward again.
    pub(crate) fn jump_forward(&mut self) {
        match self.jumps.forward() {
            Some(loc) => self.goto_loc(&loc),
            None => self.set_status("jump list: at the newest entry".into(), StatusKind::Info),
        }
    }

    /// The jump list's entries, oldest first (tests).
    #[cfg(test)]
    pub(crate) fn jump_entries(&self) -> Vec<JumpLoc> {
        self.jumps.entries().to_vec()
    }

    /// A buffer's `mA` / `'A` request.
    pub(crate) fn global_mark(&mut self, path: &Path, m: MarkRequest) {
        match m {
            MarkRequest::Set { mark, row, col } => {
                self.global_marks
                    .insert(mark, (path.to_path_buf(), row, col));
                // Persisted in the auto-workspace blob.
                self.workspace_dirty = true;
            }
            MarkRequest::Jump { mark, exact } => {
                let Some(loc) = self.global_marks.get(&mark).cloned() else {
                    self.set_status(format!("mark `{mark}` not set"), StatusKind::Error);
                    return;
                };
                if let Some(here) = self.here_loc() {
                    self.jumps.push(here, same_line);
                }
                self.goto_loc(&loc);
                if !exact && let Some(buf) = self.active_buffer_mut() {
                    let row = buf.editor.cursor.row;
                    let first = buf
                        .editor
                        .lines
                        .get(edtui::RowIndex::new(row))
                        .map_or(0, |r| {
                            r.iter().position(|c| !c.is_whitespace()).unwrap_or(0)
                        });
                    buf.jump_to(row, first);
                }
            }
        }
    }

    /// The second key of `<leader> r`.
    pub(crate) fn handle_leader_r_key(&mut self, code: KeyCode) {
        match code {
            KeyCode::Char('n') => {
                let word = self.active_buffer().map(Buffer::word_under_cursor);
                match word {
                    Some(w) if !w.is_empty() => self.rename_prompt = Some(w),
                    Some(_) => self.set_status(
                        "rename: no symbol under the cursor".into(),
                        StatusKind::Info,
                    ),
                    None => {}
                }
            }
            KeyCode::Char('r') => {
                if let Some(b) = self.active_buffer_mut() {
                    b.request_references();
                }
            }
            KeyCode::Char('f') => {
                if let Some(b) = self.active_buffer_mut() {
                    b.request_format();
                }
            }
            KeyCode::Char('s') => {
                if let Some(b) = self.active_buffer_mut() {
                    b.request_document_symbols();
                }
            }
            // `w` workspace symbols (was `S`; no capital bindings).
            KeyCode::Char('w') => {
                if let Some(b) = self.active_buffer_mut() {
                    let q = b.word_under_cursor();
                    b.request_workspace_symbols(&q);
                }
            }
            // `d` go to definition (was `<leader> d`, now the debug
            // group; also `gd`); the diagnostics list moved to `l`.
            KeyCode::Char('d') => {
                if let Some(b) = self.active_buffer_mut() {
                    b.request_definition();
                }
            }
            // `t` type definition (also `gy`), `i` implementation.
            KeyCode::Char('t') => {
                if let Some(b) = self.active_buffer_mut() {
                    b.request_goto(kludge_lsp::Goto::TypeDefinition);
                }
            }
            KeyCode::Char('i') => {
                if let Some(b) = self.active_buffer_mut() {
                    b.request_goto(kludge_lsp::Goto::Implementation);
                }
            }
            KeyCode::Char('l') => self.open_diagnostics_picker(),
            // Pass 2: inlay hints / diagnostic text toggles, the float,
            // the project's recent files.
            KeyCode::Char('h') => {
                let on = !self.render_opts.inlay_hints;
                self.render_opts.inlay_hints = on;
                for b in self.buffers.iter_mut() {
                    b.set_inlay_hints(on);
                }
                let s = if on { "on" } else { "off" };
                self.set_status(format!("inlay hints: {s}"), StatusKind::Info);
            }
            KeyCode::Char('v') => {
                let on = !self.render_opts.diagnostic_eol;
                self.render_opts.diagnostic_eol = on;
                let s = if on { "eol" } else { "off" };
                self.set_status(format!("diagnostic text: {s}"), StatusKind::Info);
            }
            KeyCode::Char('e') => self.open_diag_float(),
            KeyCode::Char('m') => self.open_recent_picker(),
            KeyCode::Esc => self.set_status("lsp chord cancelled".into(), StatusKind::Info),
            other => self.set_status(
                format!("lsp chord: unknown key {other:?} - try n/r/d/t/i/f/s/w/l/h/v/e/m"),
                StatusKind::Error,
            ),
        }
    }

    /// Drain every buffer's LSP answers (from `Tab::poll`). True when
    /// something arrived.
    pub(crate) fn poll_lsp_answers(&mut self) -> bool {
        let mut got: Vec<(usize, LspAnswer)> = Vec::new();
        for (i, b) in self.buffers.iter_mut().enumerate() {
            for a in b.poll_lsp_requests() {
                got.push((i, a));
            }
        }
        let any = !got.is_empty();
        for (i, a) in got {
            self.handle_answer(i, a);
        }
        any
    }

    fn handle_answer(&mut self, from: usize, a: LspAnswer) {
        match a {
            LspAnswer::Goto { kind, word, result } => self.goto_answer(from, kind, &word, result),
            LspAnswer::Rename(edit) => {
                let msg = self.apply_workspace_edit(&edit);
                self.set_status(format!("rename: {msg}"), StatusKind::Info);
            }
            LspAnswer::References(locs) => {
                let items = self.location_items(&locs);
                let n = items.len();
                self.picker = Some(Picker::new(format!("references ({n})"), items));
            }
            LspAnswer::Symbols { workspace, items } => {
                let root = self.current_project_root.clone();
                let rows: Vec<PickItem> = items
                    .into_iter()
                    .filter_map(|s| self.symbol_item(s, root.as_deref(), workspace))
                    .collect();
                let title = if workspace {
                    "workspace symbols"
                } else {
                    "document symbols"
                };
                if rows.is_empty() {
                    self.set_status(format!("{title}: none"), StatusKind::Info);
                } else {
                    self.picker = Some(Picker::new(title, rows));
                }
            }
        }
    }

    /// The text of `path` as this session sees it: an open buffer's,
    /// else the shared store's, else the disk's.
    pub(crate) fn text_of(&self, path: &Path) -> Option<String> {
        if let Some(b) = self.buffers.iter().find(|b| b.path == path) {
            return Some(b.text());
        }
        if let Some(e) = self
            .docs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .snapshot(path)
        {
            return Some(e.text);
        }
        fs::read_to_string(path).ok()
    }

    pub(crate) fn location_items(&self, locs: &[Location]) -> Vec<PickItem> {
        let root = self.current_project_root.clone();
        let mut cache: HashMap<PathBuf, Vec<String>> = HashMap::new();
        locs.iter()
            .take(500)
            .filter_map(|l| {
                let path = l.uri.to_file_path().ok()?;
                let rows = cache.entry(path.clone()).or_insert_with(|| {
                    self.text_of(&path)
                        .map(|t| t.split('\n').map(String::from).collect())
                        .unwrap_or_default()
                });
                let line = l.range.start.line as usize;
                let text = rows.get(line).cloned().unwrap_or_default();
                let col = utf16_to_char(&text, l.range.start.character);
                Some(PickItem {
                    label: text.trim().to_string(),
                    detail: format!("{}:{}", short(&path, root.as_deref()), line + 1),
                    path,
                    line,
                    col,
                })
            })
            .collect()
    }

    fn symbol_item(
        &self,
        s: SymbolEntry,
        root: Option<&Path>,
        workspace: bool,
    ) -> Option<PickItem> {
        let path = s.uri.to_file_path().ok()?;
        let line = s.line as usize;
        // UTF-16 columns are char columns for the BMP; good enough for a
        // jump target.
        let col = s.character as usize;
        let label = format!("{}{}", "  ".repeat(s.depth), s.name);
        let detail = if workspace {
            format!("{}  {}:{}", s.kind, short(&path, root), line + 1)
        } else {
            format!("{}  :{}", s.kind, line + 1)
        };
        Some(PickItem {
            label,
            detail,
            path,
            line,
            col,
        })
    }

    /// Glyph-guard hook: open the location picker on sample rows, the
    /// way a references answer would.
    pub fn show_sample_picker(&mut self) {
        let path = self
            .active_buffer()
            .map(|b| b.path.clone())
            .unwrap_or_else(|| PathBuf::from("/tmp/a.rs"));
        // User content may hold any glyph; the picker draws it as ASCII.
        let e_acute = char::from_u32(0xe9).unwrap_or('e');
        let items = (0..12)
            .map(|i| PickItem {
                label: format!("let value_{i} = compute(\"caf{e_acute}\", {i});"),
                detail: format!("src/main.rs:{}", i + 1),
                path: path.clone(),
                line: i,
                col: 0,
            })
            .collect();
        self.picker = Some(Picker::new("references (12)", items));
    }

    /// `<leader> r l`: every open buffer's diagnostics in one picker.
    pub(crate) fn open_diagnostics_picker(&mut self) {
        let root = self.current_project_root.clone();
        let mut items = Vec::new();
        for b in &self.buffers {
            let Some(doc) = b.lsp.as_ref() else { continue };
            for d in doc.diagnostics() {
                let line = d.range.start.line as usize;
                let text: String = b
                    .editor
                    .lines
                    .get(edtui::RowIndex::new(line))
                    .map(|r| r.iter().collect())
                    .unwrap_or_default();
                let sev = match d.severity {
                    Some(lsp_types::DiagnosticSeverity::ERROR) => "E",
                    Some(lsp_types::DiagnosticSeverity::WARNING) => "W",
                    Some(lsp_types::DiagnosticSeverity::INFORMATION) => "I",
                    Some(lsp_types::DiagnosticSeverity::HINT) => "H",
                    _ => "-",
                };
                items.push(PickItem {
                    label: format!("{sev} {}", d.message.lines().next().unwrap_or("")),
                    detail: format!("{}:{}", short(&b.path, root.as_deref()), line + 1),
                    path: b.path.clone(),
                    line,
                    col: utf16_to_char(&text, d.range.start.character),
                });
            }
        }
        if items.is_empty() {
            self.set_status("no diagnostics in open buffers".into(), StatusKind::Info);
            return;
        }
        let n = items.len();
        self.picker = Some(Picker::new(format!("diagnostics ({n})"), items));
    }

    /// Change `path`'s text with `f` wherever that text lives: an open
    /// buffer (one undo step), another session's dirty copy in the shared
    /// store, or the file on disk. `Ok(true)` when it changed.
    pub(crate) fn edit_path(
        &mut self,
        path: &Path,
        f: impl FnOnce(&str) -> String,
    ) -> Result<bool, String> {
        if let Some(b) = self.buffers.iter_mut().find(|b| b.path == path) {
            let old = b.text();
            let new = f(&old);
            if new == old {
                return Ok(false);
            }
            if b.readonly {
                return Err(format!("{} is read-only", path.display()));
            }
            b.set_text_undoable(&new);
            return Ok(true);
        }
        let entry = self
            .docs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .snapshot(path);
        if let Some(e) = entry.as_ref().filter(|e| e.dirty) {
            let new = f(&e.text);
            if new == e.text {
                return Ok(false);
            }
            self.docs
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .publish(path, &new, true);
            return Ok(true);
        }
        let old = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let new = f(&old);
        if new == old {
            return Ok(false);
        }
        fs::write(path, &new).map_err(|e| format!("{}: {e}", path.display()))?;
        if entry.is_some() {
            // A clean shared copy is only a cache: keep it in step.
            self.docs
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .publish(path, &new, false);
        }
        Ok(true)
    }

    /// Apply a rename's `WorkspaceEdit`; returns a summary.
    pub(crate) fn apply_workspace_edit(&mut self, edit: &WorkspaceEdit) -> String {
        let files = workspace_edit_files(edit);
        let mut changed = 0;
        let mut n = 0;
        let mut errs = Vec::new();
        for (path, e) in &files {
            n += e.len();
            match self.edit_path(path, |t| edits::apply(t, &edits::from_lsp(t, e))) {
                Ok(true) => changed += 1,
                Ok(false) => {}
                Err(m) => errs.push(m),
            }
        }
        let mut msg = format!("{n} edit(s) in {changed} file(s)");
        if let Some(e) = errs.first() {
            msg.push_str(&format!(" | failed: {e}"));
        }
        msg
    }

    /// The search modal's project replace (`TabAction`-free: the shell
    /// calls `Tab::apply_replace`).
    pub(crate) fn apply_project_replace(&mut self, spec: &kludge_tab_api::ReplaceSpec) -> String {
        let re = match edits::search_regex(&spec.pattern, spec.literal) {
            Ok(r) => r,
            Err(e) => return format!("replace: bad pattern: {e}"),
        };
        let mut files = 0;
        let mut total = 0;
        let mut errs = Vec::new();
        for f in &spec.files {
            let mut count = 0;
            let res = self.edit_path(&f.path, |t| {
                let (new, n) = edits::replace_rows(t, &f.rows, &re, &spec.replacement);
                count = n;
                new
            });
            match res {
                Ok(true) => {
                    files += 1;
                    total += count;
                }
                Ok(false) => {}
                Err(e) => errs.push(e),
            }
        }
        let mut msg = format!("{files} files, {total} replacements");
        if let Some(e) = errs.first() {
            msg.push_str(&format!(" | failed: {e}"));
        }
        self.set_status(msg.clone(), StatusKind::Info);
        msg
    }
}

pub(crate) const EDITOR_LSP_PICKER_HERE: &[kludge_tab_api::HereKey] = &[
    (
        "type",
        "filter",
        "Narrow the list (matches the label and the location)",
    ),
    (
        "Up / Down",
        "move",
        "Move the selection (PgUp / PgDn by ten)",
    ),
    (
        "Enter",
        "jump",
        "Go there (the jump is recorded: <leader> [ comes back)",
    ),
    ("Esc", "close", "Close the picker"),
];

pub(crate) const EDITOR_RENAME_HERE: &[kludge_tab_api::HereKey] = &[
    (
        "type",
        "name",
        "The new name (prefilled with the symbol under the cursor)",
    ),
    (
        "Enter",
        "rename",
        "Rename through the language server, in every file",
    ),
    ("Esc", "cancel", "Back without renaming"),
];

pub(crate) const EDITOR_BLOCK_HERE: &[kludge_tab_api::HereKey] = &[
    (
        "h j k l w b",
        "extend",
        "Grow the rectangle with any motion",
    ),
    ("$", "to ends", "Extend every row to its end"),
    (
        "I / A",
        "insert",
        "Insert before / append after the block on every row (Esc applies)",
    ),
    ("d / x", "delete", "Delete the rectangle"),
    (
        "c",
        "change",
        "Delete the rectangle and insert on every row",
    ),
    ("y", "yank", "Yank the rectangle (one line per row)"),
    ("o", "other corner", "Swap the cursor and the anchor"),
    ("Esc", "normal", "Back to normal mode"),
];
