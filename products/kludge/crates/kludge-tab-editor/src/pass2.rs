//! Editor pass 2, tab half: git signs / hunks / blame (`<leader> g`, with
//! `gutter_git.rs`), the read-only viewer popup (hunk preview, the
//! diagnostics float, the auto-comment diff), the buffer picker and the
//! project's recent files, the file tree's edits (`a` `r` `d` `y`), the
//! auto-comment agent (`<leader> t c` / `t f`) and sending a selection to
//! the chat or the inline terminal (`<leader> t a` / `t t`).
//!
//! Workers report in `Tab::poll` (`poll_pass2`); nothing here runs in
//! `render` but drawing.

use super::*;
use crate::gutter_git::{self, GitJob, GitResult, GitWorker, Hunk, Sign};
use kludge_tab_api::{OneShotAgent, OneShotMsg};
use std::sync::mpsc::Receiver;
use std::collections::HashSet;
use std::time::{Duration, Instant, SystemTime};

/// Debounce between the last edit and the git diff.
const GIT_SETTLE: Duration = Duration::from_millis(300);
/// How often the index files are checked for a change (a stage elsewhere).
const INDEX_CHECK: Duration = Duration::from_secs(1);
/// Most entries in the project's recent-files list.
pub(crate) const RECENT_MAX: usize = 50;

/// What the popup is for.
pub(crate) enum PopupKind {
    /// A read-only text (hunk preview, diagnostics float).
    View,
    /// The auto-comment diff: `y` applies `new_text` over `rows` (the
    /// whole text when `None`) if the buffer is still at `rev`.
    CommentPreview {
        path: PathBuf,
        rows: Option<(usize, usize)>,
        new_text: String,
        rev: u64,
    },
}

/// A read-only viewer over the panes (the viewer rule: motions, `v` /
/// `V`, `y`, `/`). `q` / `Esc` close it.
pub(crate) struct Popup {
    pub buf: Buffer,
    pub kind: PopupKind,
}

/// One file's git state.
#[derive(Default)]
pub(crate) struct GitFile {
    pub hunks: Vec<Hunk>,
    pub signs: BTreeMap<usize, Sign>,
    /// The text revision the last diff was asked for.
    pub asked_rev: Option<u64>,
    /// When to ask again (an edit settling).
    pub due: Option<Instant>,
}

/// The tab's git half.
#[derive(Default)]
pub(crate) struct GitState {
    pub worker: GitWorker,
    pub files: HashMap<PathBuf, GitFile>,
    /// `.git/index` mtimes seen, per repo.
    pub index_seen: HashMap<PathBuf, Option<SystemTime>>,
    pub last_index_check: Option<Instant>,
    /// The thread the last diff ran on (the test's proof it isn't the
    /// session's).
    pub last_diff_thread: Option<String>,
    /// `<leader> g l`: blame of the cursor line as end-of-line text.
    pub blame_eol: bool,
    /// The `(path, row)` the end-of-line blame shows / was asked for.
    pub blame_at: Option<(PathBuf, usize)>,
    pub blame_due: Option<Instant>,
}

/// The file tree's prompt (`a` new, `r` rename) or confirm (`d`).
#[derive(Clone, Debug)]
pub(crate) enum TreePrompt {
    /// A new file (a trailing `/`: a directory) under the directory.
    New(PathBuf),
    Rename(PathBuf),
    Delete(PathBuf),
}

/// An auto-comment request in flight.
pub(crate) struct CommentJob {
    pub path: PathBuf,
    pub rows: Option<(usize, usize)>,
    pub original: String,
    pub rev: u64,
    pub rx: Receiver<OneShotMsg>,
    pub reply: String,
    pub agent: String,
}

/// A yes / no the status line asks.
#[derive(Clone, Debug)]
pub(crate) enum Confirm {
    ResetHunk { path: PathBuf, hunk: Hunk },
}

/// Strip a Markdown code fence an agent wrapped its answer in.
pub(crate) fn strip_fences(reply: &str) -> String {
    let t = reply.trim_matches('\n');
    if let Some(start) = t.find("```") {
        let after = &t[start + 3..];
        let body_start = after.find('\n').map_or(after.len(), |i| i + 1);
        let body = &after[body_start..];
        if let Some(end) = body.find("```") {
            return body[..end].trim_end_matches('\n').to_string();
        }
        return body.trim_end_matches('\n').to_string();
    }
    t.to_string()
}

/// Unified diff lines of `old` -> `new` (three lines of context), the
/// `!apply` step preview's shape.
pub(crate) fn unified_diff(old: &str, new: &str) -> String {
    use similar::{ChangeTag, TextDiff};
    let diff = TextDiff::from_lines(old, new);
    let mut out = String::new();
    for group in diff.grouped_ops(3) {
        if let (Some(first), Some(last)) = (group.first(), group.last()) {
            let o = first.old_range().start..last.old_range().end;
            let n = first.new_range().start..last.new_range().end;
            out.push_str(&format!(
                "@@ -{},{} +{},{} @@\n",
                o.start + 1,
                o.len(),
                n.start + 1,
                n.len()
            ));
        }
        for op in &group {
            for change in diff.iter_changes(op) {
                let prefix = match change.tag() {
                    ChangeTag::Delete => '-',
                    ChangeTag::Insert => '+',
                    ChangeTag::Equal => ' ',
                };
                out.push(prefix);
                out.push_str(change.value().trim_end_matches('\n'));
                out.push('\n');
            }
        }
    }
    if out.is_empty() {
        out.push_str("(no changes)\n");
    }
    out
}

/// The language name a prompt mentions, from the extension.
pub(crate) fn language_of(ext: Option<&str>) -> &'static str {
    match ext.unwrap_or("") {
        "rs" => "Rust",
        "py" => "Python",
        "js" | "jsx" | "mjs" | "cjs" => "JavaScript",
        "ts" | "tsx" => "TypeScript",
        "go" => "Go",
        "java" => "Java",
        "kt" => "Kotlin",
        "c" | "h" => "C",
        "cpp" | "cc" | "hpp" => "C++",
        "rb" => "Ruby",
        "lua" => "Lua",
        "sh" | "bash" | "zsh" => "shell",
        "swift" => "Swift",
        _ => "the file's language",
    }
}

/// The comment convention a prompt asks for.
pub(crate) fn doc_convention(ext: Option<&str>) -> &'static str {
    match ext.unwrap_or("") {
        "rs" => "`///` doc comments (`//!` only for a module)",
        "py" => "docstrings (PEP 257) on the first line of each body",
        "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" => "JSDoc `/** ... */` blocks",
        "go" => "Go doc comments: `//` lines starting with the name",
        "java" | "kt" => "Javadoc / KDoc `/** ... */` blocks",
        _ => "the language's usual doc-comment convention",
    }
}

/// Lines that open a definition (the function / type `<leader> t c`
/// documents when nothing is selected).
fn is_definition(line: &str) -> bool {
    let t = line.trim_start();
    let t = t
        .strip_prefix("pub(crate) ")
        .or_else(|| t.strip_prefix("pub(super) "))
        .or_else(|| t.strip_prefix("pub "))
        .or_else(|| t.strip_prefix("export default "))
        .or_else(|| t.strip_prefix("export "))
        .unwrap_or(t);
    let t = t
        .strip_prefix("async ")
        .or_else(|| t.strip_prefix("unsafe "))
        .or_else(|| t.strip_prefix("const "))
        .unwrap_or(t);
    [
        "fn ",
        "struct ",
        "enum ",
        "trait ",
        "impl",
        "type ",
        "mod ",
        "def ",
        "class ",
        "func ",
        "function ",
        "interface ",
    ]
    .iter()
    .any(|k| t.starts_with(k))
}

/// The rows of the definition around `row`: the innermost fold whose
/// header is a definition, else the innermost fold, else the paragraph.
pub(crate) fn definition_rows(buf: &Buffer, row: usize) -> (usize, usize) {
    let lines: Vec<String> = buf.text().split('\n').map(String::from).collect();
    let folds = buf.folds();
    let mut best: Option<(usize, usize)> = None;
    let mut any: Option<(usize, usize)> = None;
    for f in &folds.ranges {
        if f.start <= row && row <= f.end {
            let span = f.end - f.start;
            if any.is_none_or(|(a, b)| b - a > span) {
                any = Some((f.start, f.end));
            }
            if lines.get(f.start).is_some_and(|l| is_definition(l))
                && best.is_none_or(|(a, b)| b - a > span)
            {
                best = Some((f.start, f.end));
            }
        }
    }
    if let Some((a, mut b)) = best.or(any) {
        // Indent / LSP folds stop before the closing `}` / `)` / `]` /
        // `end` at the header's indent; the definition includes it.
        let indent = |l: &str| l.len() - l.trim_start().len();
        if let (Some(head), Some(next)) = (lines.get(a), lines.get(b + 1)) {
            let t = next.trim();
            if indent(next) == indent(head)
                && (t.starts_with(['}', ')', ']']) || t == "end" || t.starts_with("end "))
            {
                b += 1;
            }
        }
        return (a, b);
    }
    let blank = |r: usize| lines.get(r).is_none_or(|l| l.trim().is_empty());
    let mut a = row;
    while a > 0 && !blank(a - 1) {
        a -= 1;
    }
    let mut b = row;
    while b + 1 < lines.len() && !blank(b + 1) {
        b += 1;
    }
    (a, b)
}

/// Whether a program is on `path_var` (a `PATH` value).
fn on_path(prog: &str, path_var: &str) -> bool {
    std::env::split_paths(path_var).any(|d| d.join(prog).is_file())
}

impl EditorTab {
    /// Hand the tab its one-shot agent (kludge-core builds it from the
    /// shared registry; tests use a fake).
    pub fn set_agent(&mut self, agent: Arc<dyn OneShotAgent>) {
        self.agent = Some(agent);
    }

    /// `:set lsp`: the active buffer leaves the large-file plain mode -
    /// LSP, syntax, inlay hints, git signs and folds come back.
    pub(crate) fn leave_plain_active(&mut self) {
        let lsp = self.lsp.clone();
        let inlay = self.render_opts.inlay_hints;
        let Some(idx) = self.active_buf_idx() else {
            return;
        };
        let Some(b) = self.buffers.get_mut(idx) else {
            return;
        };
        let was_plain = b.plain_mode().is_some();
        b.leave_plain(&lsp);
        b.set_folding(true);
        b.set_inlay_hints(inlay);
        self.git_refresh(idx);
        let msg = if was_plain {
            "plain mode off: LSP, syntax, hints, git signs and folds are back"
        } else {
            "LSP attached"
        };
        self.set_status(msg.into(), StatusKind::Info);
    }

    /// Glyph-guard hook: the viewer popup over a sample hunk, and a
    /// sample inlay hint and blame note after the active buffer's first
    /// line.
    pub fn show_sample_popup(&mut self) {
        if let Some(b) = self.active_buffer_mut() {
            b.set_inlay_hints(true);
            b.set_inlay_rows(vec![(0, 0, ": Sample".into())]);
            b.set_eol_note(Some((0, "Ada  2026-01-01  sample commit  0123abcd".into())));
        }
        self.open_popup(
            "[hunk]",
            "@@ -1,1 +1,2 @@\n-old line\n+new line\n+another\n",
            "diff",
            PopupKind::View,
        );
    }

    /// Glyph-guard hook: the file tree's new-file prompt.
    pub fn show_sample_tree_prompt(&mut self) {
        let dir = self.ctx.cwd_buf();
        self.tree_prompt = Some((TreePrompt::New(dir), "src/new.rs".into()));
    }

    /// The thread the last git diff ran on. Test hook.
    #[must_use]
    pub fn last_git_thread(&self) -> Option<&str> {
        self.git.last_diff_thread.as_deref()
    }

    // -----------------------------------------------------------------
    // Poll
    // -----------------------------------------------------------------

    /// Drain the workers and fire what is due. From `Tab::poll`.
    pub(crate) fn poll_pass2(&mut self) -> bool {
        let mut changed = false;
        changed |= self.poll_git();
        for b in self.buffers.iter_mut() {
            changed |= b.poll_inlay();
        }
        changed |= self.poll_comment();
        self.track_mru();
        changed
    }

    fn track_mru(&mut self) {
        let Some(path) = self.active_buffer().map(|b| b.path.clone()) else {
            return;
        };
        if self.mru.first() != Some(&path) {
            self.mru.retain(|p| *p != path);
            self.mru.insert(0, path);
            self.mru.truncate(200);
        }
    }

    /// Record `path` in the project's recent files (front = newest).
    pub(crate) fn note_recent(&mut self, path: &Path) {
        let s = path.to_string_lossy();
        if s.starts_with('[') && s.ends_with(']') {
            return;
        }
        let p = path.to_path_buf();
        if self.recent.first() == Some(&p) {
            return;
        }
        self.recent.retain(|x| *x != p);
        self.recent.insert(0, p);
        self.recent.truncate(RECENT_MAX);
        self.workspace_dirty = true;
    }

    // -----------------------------------------------------------------
    // Git
    // -----------------------------------------------------------------

    fn git_wanted(&self, b: &Buffer) -> bool {
        self.git_signs && b.plain_mode().is_none() && !b.is_scratch() && !b.readonly
    }

    /// Ask for a diff of buffer `idx` now.
    pub(crate) fn git_refresh(&mut self, idx: usize) {
        let Some(b) = self.buffers.get(idx) else {
            return;
        };
        if !self.git_wanted(b) {
            return;
        }
        let path = b.path.clone();
        let rev = b.text_rev();
        let text = b.text();
        let env = self.ctx.child_env();
        self.git.files.entry(path.clone()).or_default().asked_rev = Some(rev);
        self.git.worker.send(GitJob::Diff {
            path,
            text,
            rev,
            env,
        });
    }

    fn poll_git(&mut self) -> bool {
        let mut changed = false;
        for r in self.git.worker.drain() {
            match r {
                GitResult::Diff {
                    path,
                    rev,
                    hunks,
                    thread,
                } => {
                    self.git.last_diff_thread = Some(thread);
                    // The buffer closed meanwhile: its entry went with it.
                    let Some(f) = self.git.files.get_mut(&path) else {
                        continue;
                    };
                    // A newer diff is on its way: skip the stale one.
                    if f.asked_rev.is_some_and(|r| r != rev) {
                        continue;
                    }
                    match hunks {
                        Some(h) => {
                            f.signs = gutter_git::signs(&h);
                            f.hunks = h;
                        }
                        None => {
                            f.signs.clear();
                            f.hunks.clear();
                        }
                    }
                    let rows: Vec<usize> = f.hunks.iter().map(Hunk::first_row).collect();
                    if let Some(b) = self.buffers.iter_mut().find(|b| b.path == path) {
                        b.set_hunk_rows(rows);
                    }
                    changed = true;
                }
                GitResult::Staged { path, result } => {
                    match result {
                        Ok(()) => self.set_status("hunk staged".into(), StatusKind::Info),
                        Err(e) => self.set_status(format!("stage failed: {e}"), StatusKind::Error),
                    }
                    if let Some(i) = self.buffers.iter().position(|b| b.path == path) {
                        self.git_refresh(i);
                    }
                    changed = true;
                }
                GitResult::Blame {
                    path,
                    row,
                    eol,
                    result,
                } => {
                    match (eol, result) {
                        (false, Ok(b)) => self.set_status(b.line(), StatusKind::Info),
                        (false, Err(e)) => {
                            self.set_status(format!("blame: {e}"), StatusKind::Error)
                        }
                        (true, res) => {
                            let note = res.ok().map(|b| (row, b.line()));
                            if let Some(buf) = self.buffers.iter_mut().find(|b| b.path == path) {
                                buf.set_eol_note(note);
                            }
                        }
                    }
                    changed = true;
                }
            }
        }
        if !self.git_signs {
            return changed;
        }
        let now = Instant::now();
        // An edit: ask again once typing settles.
        let mut due: Vec<usize> = Vec::new();
        for (i, b) in self.buffers.iter().enumerate() {
            if !self.git_wanted(b) {
                continue;
            }
            let f = self.git.files.entry(b.path.clone()).or_default();
            if f.asked_rev != Some(b.text_rev()) {
                match f.due {
                    None => f.due = Some(now + GIT_SETTLE),
                    Some(t) if now >= t => {
                        f.due = None;
                        due.push(i);
                    }
                    Some(_) => {}
                }
            }
        }
        for i in due {
            self.git_refresh(i);
        }
        // The index changed (a stage here or in another tool): refresh.
        if self
            .git
            .last_index_check
            .is_none_or(|t| now.duration_since(t) >= INDEX_CHECK)
        {
            self.git.last_index_check = Some(now);
            self.prune_git_state();
            let mut stale: Vec<usize> = Vec::new();
            let mut indexes: HashSet<PathBuf> = HashSet::new();
            for (i, b) in self.buffers.iter().enumerate() {
                if !self.git_wanted(b) {
                    continue;
                }
                let Some(index) = find_git_index(&b.path) else {
                    continue;
                };
                let m = std::fs::metadata(&index).and_then(|m| m.modified()).ok();
                let seen = self.git.index_seen.insert(index.clone(), m);
                indexes.insert(index);
                if seen.is_some_and(|s| s != m) {
                    stale.push(i);
                }
            }
            // A repo no open buffer is in: its mtime goes too.
            self.git.index_seen.retain(|k, _| indexes.contains(k));
            for i in stale {
                self.git_refresh(i);
            }
        }
        // `<leader> g l`: the cursor line's blame, after the cursor rests.
        if self.git.blame_eol
            && let Some(at) = self
                .active_buffer()
                .map(|b| (b.path.clone(), b.editor.cursor.row))
            && self.git.blame_at.as_ref() != Some(&at)
        {
            match self.git.blame_due {
                None => self.git.blame_due = Some(now + GIT_SETTLE),
                Some(t) if now >= t => {
                    self.git.blame_due = None;
                    self.git.blame_at = Some(at.clone());
                    let text = self.active_buffer().map(Buffer::text).unwrap_or_default();
                    let env = self.ctx.child_env();
                    self.git.worker.send(GitJob::Blame {
                        path: at.0,
                        row: at.1,
                        text,
                        eol: true,
                        env,
                    });
                }
                Some(_) => {}
            }
        }
        changed
    }

    /// The memory rule: a file's git state lives while a buffer shows
    /// it. Closed buffers' entries go (once a second, with the index
    /// check, and from [`Tab::shed_idle`]); a reopen asks for a new diff.
    /// How many went.
    pub(crate) fn prune_git_state(&mut self) -> usize {
        let open: HashSet<&Path> = self.buffers.iter().map(|b| b.path.as_path()).collect();
        let before = self.git.files.len();
        self.git.files.retain(|p, _| open.contains(p.as_path()));
        if self
            .git
            .blame_at
            .as_ref()
            .is_some_and(|(p, _)| !open.contains(p.as_path()))
        {
            self.git.blame_at = None;
        }
        before - self.git.files.len()
    }

    /// The signs to draw for `path`.
    pub(crate) fn git_signs_for(&self, path: &Path) -> Option<&BTreeMap<usize, Sign>> {
        self.git.files.get(path).map(|f| &f.signs)
    }

    fn hunk_under_cursor(&self) -> Option<(PathBuf, Hunk)> {
        let b = self.active_buffer()?;
        let f = self.git.files.get(&b.path)?;
        gutter_git::hunk_at(&f.hunks, b.editor.cursor.row).map(|h| (b.path.clone(), h.clone()))
    }

    /// The second key of `<leader> g`.
    pub(crate) fn handle_leader_g_key(&mut self, code: KeyCode) {
        if !self.git_signs && !matches!(code, KeyCode::Esc) {
            self.set_status(
                "git signs are off ([editor] git_signs)".into(),
                StatusKind::Info,
            );
            return;
        }
        match code {
            KeyCode::Char('s') => match self.hunk_under_cursor() {
                Some((path, hunk)) => {
                    let env = self.ctx.child_env();
                    self.git.worker.send(GitJob::Stage { path, hunk, env });
                    self.set_status("staging hunk...".into(), StatusKind::Info);
                }
                None => self.set_status("no hunk under the cursor".into(), StatusKind::Info),
            },
            KeyCode::Char('r') => match self.hunk_under_cursor() {
                Some((path, hunk)) => {
                    self.confirm = Some(Confirm::ResetHunk { path, hunk });
                    self.set_status(
                        "reset this hunk to the index? y / n".into(),
                        StatusKind::Info,
                    );
                }
                None => self.set_status("no hunk under the cursor".into(), StatusKind::Info),
            },
            KeyCode::Char('p') => match self.hunk_under_cursor() {
                Some((_, hunk)) => {
                    let text = hunk.preview();
                    self.open_popup("[hunk]", &text, "diff", PopupKind::View);
                }
                None => self.set_status("no hunk under the cursor".into(), StatusKind::Info),
            },
            KeyCode::Char('b') => {
                let Some(b) = self.active_buffer() else {
                    return;
                };
                let (path, row, text) = (b.path.clone(), b.editor.cursor.row, b.text());
                let env = self.ctx.child_env();
                self.git.worker.send(GitJob::Blame {
                    path,
                    row,
                    text,
                    eol: false,
                    env,
                });
                self.set_status("blame...".into(), StatusKind::Info);
            }
            // `l` line blame as end-of-line text (was `B`; no capital
            // bindings).
            KeyCode::Char('l') => {
                self.git.blame_eol = !self.git.blame_eol;
                self.git.blame_at = None;
                self.git.blame_due = Some(Instant::now());
                if !self.git.blame_eol {
                    for b in self.buffers.iter_mut() {
                        b.set_eol_note(None);
                    }
                }
                let s = if self.git.blame_eol { "on" } else { "off" };
                self.set_status(format!("line blame: {s}"), StatusKind::Info);
            }
            KeyCode::Esc => self.set_status("git chord cancelled".into(), StatusKind::Info),
            other => self.set_status(
                format!("git chord: unknown key {other:?} - try s/r/p/b/l"),
                StatusKind::Error,
            ),
        }
    }

    /// A key while a yes / no is asked. `y` does it, anything else not.
    pub(crate) fn confirm_key(&mut self, key: &KeyEvent) {
        let Some(c) = self.confirm.take() else { return };
        if key.code != KeyCode::Char('y') {
            self.set_status("cancelled".into(), StatusKind::Info);
            return;
        }
        match c {
            Confirm::ResetHunk { path, hunk } => {
                let r = self.edit_path(&path, |t| gutter_git::reset_text(t, &hunk));
                match r {
                    Ok(true) => self.set_status("hunk reset".into(), StatusKind::Info),
                    Ok(false) => self.set_status("hunk already matches".into(), StatusKind::Info),
                    Err(e) => self.set_status(format!("reset failed: {e}"), StatusKind::Error),
                }
                if let Some(i) = self.buffers.iter().position(|b| b.path == path) {
                    self.git_refresh(i);
                }
            }
        }
    }

    // -----------------------------------------------------------------
    // The popup
    // -----------------------------------------------------------------

    /// Show `text` in the read-only viewer popup labelled `label`.
    pub(crate) fn open_popup(&mut self, label: &str, text: &str, ext: &str, kind: PopupKind) {
        let ext = (!ext.is_empty()).then(|| ext.to_string());
        let mut buf = Buffer::readonly(label.to_string(), text, ext);
        buf.set_registers(self.registers.clone());
        buf.set_theme(self.theme);
        self.popup = Some(Popup { buf, kind });
    }

    /// A key for the popup. `q` / `Esc` (nothing selected) close it; in
    /// the comment preview `y` (nothing selected) applies and `n`
    /// discards; everything else is the viewer's.
    pub(crate) fn popup_key(&mut self, key: &KeyEvent, event: &Event) {
        let Some(p) = self.popup.as_mut() else { return };
        let settled = p.buf.editor.mode == edtui::EditorMode::Normal && !p.buf.awaiting_key();
        let preview = matches!(p.kind, PopupKind::CommentPreview { .. });
        match key.code {
            KeyCode::Char('q') | KeyCode::Esc if settled => {
                self.popup = None;
            }
            KeyCode::Char('n') if settled && preview => {
                self.popup = None;
                self.set_status("comments discarded".into(), StatusKind::Info);
            }
            KeyCode::Char('y') if settled && preview => self.apply_comment_preview(),
            _ => {
                let _ = p.buf.handle_event(event);
            }
        }
    }

    /// Draw the popup centred over `area`.
    pub(crate) fn render_popup(&mut self, frame: &mut Frame, area: Rect) {
        let Some(p) = self.popup.as_mut() else { return };
        let w = (area.width * 4 / 5).max(30).min(area.width);
        let h = (area.height * 3 / 5).max(8).min(area.height);
        let r = Rect::new(
            area.x + (area.width - w) / 2,
            area.y + (area.height - h) / 2,
            w,
            h,
        );
        kludge_tab_api::overlay::clear(frame, r);
        p.buf.render_with_focus(frame, r, true);
    }

    /// `<leader> r e` / `gl`: every diagnostic on the cursor's line, in
    /// full, in the popup.
    pub(crate) fn open_diag_float(&mut self) {
        let Some(b) = self.active_buffer() else {
            return;
        };
        let row = b.editor.cursor.row;
        let items = b.diagnostics_on_row(row);
        if items.is_empty() {
            self.set_status(
                format!("no diagnostics on line {}", row + 1),
                StatusKind::Info,
            );
            return;
        }
        let text = items.join("\n\n");
        self.open_popup(
            &format!("[diagnostics: line {}]", row + 1),
            &text,
            "",
            PopupKind::View,
        );
    }

    // -----------------------------------------------------------------
    // Pickers: buffers (MRU), recent files
    // -----------------------------------------------------------------

    /// `<leader> ,`: the open buffers, last used first.
    pub(crate) fn open_buffer_picker(&mut self) {
        let root = self.current_project_root.clone();
        let rank = |p: &PathBuf| self.mru.iter().position(|m| m == p).unwrap_or(usize::MAX);
        let mut idx: Vec<usize> = (0..self.buffers.len()).collect();
        idx.sort_by_key(|&i| rank(&self.buffers[i].path));
        let items: Vec<PickItem> = idx
            .into_iter()
            .map(|i| {
                let b = &self.buffers[i];
                let name = b
                    .path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| b.path.display().to_string());
                let dirty = if b.dirty { " [+]" } else { "" };
                let detail = root
                    .as_deref()
                    .and_then(|r| b.path.strip_prefix(r).ok())
                    .unwrap_or(&b.path)
                    .display()
                    .to_string();
                PickItem {
                    label: format!("{name}{dirty}"),
                    detail,
                    path: b.path.clone(),
                    line: b.editor.cursor.row,
                    col: b.editor.cursor.col,
                }
            })
            .collect();
        if items.is_empty() {
            self.set_status("no buffers open".into(), StatusKind::Info);
            return;
        }
        let n = items.len();
        self.picker = Some(Picker::new(format!("buffers ({n})"), items));
    }

    /// `<leader> r m`: this project's recent files (newest first).
    pub(crate) fn open_recent_picker(&mut self) {
        let root = self.current_project_root.clone();
        let items: Vec<PickItem> = self
            .recent
            .iter()
            .map(|p| PickItem {
                label: p
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                detail: root
                    .as_deref()
                    .and_then(|r| p.strip_prefix(r).ok())
                    .unwrap_or(p)
                    .display()
                    .to_string(),
                path: p.clone(),
                line: 0,
                col: 0,
            })
            .collect();
        if items.is_empty() {
            self.set_status("no recent files in this project".into(), StatusKind::Info);
            return;
        }
        let n = items.len();
        self.picker = Some(Picker::new(format!("recent files ({n})"), items));
    }

    /// The project's recent files, newest first (tests).
    #[must_use]
    pub fn recent_files(&self) -> &[PathBuf] {
        &self.recent
    }

    // -----------------------------------------------------------------
    // The file tree's edits
    // -----------------------------------------------------------------

    /// `a` / `r` / `d` / `y` in the file tree. True when handled.
    pub(crate) fn explorer_edit_key(&mut self, key: &KeyEvent) -> bool {
        let Some(ex) = self.explorer.as_ref() else {
            return false;
        };
        let entry = ex.entries.get(ex.cursor).cloned();
        match key.code {
            KeyCode::Char('a') => {
                let dir = match entry {
                    Some(e) if e.is_dir => e.path,
                    Some(e) => e
                        .path
                        .parent()
                        .map(Path::to_path_buf)
                        .unwrap_or(ex.root.clone()),
                    None => ex.root.clone(),
                };
                self.tree_prompt = Some((TreePrompt::New(dir), String::new()));
                true
            }
            KeyCode::Char('r') => {
                if let Some(e) = entry {
                    self.tree_prompt = Some((TreePrompt::Rename(e.path), e.name));
                }
                true
            }
            KeyCode::Char('d') => {
                if let Some(e) = entry {
                    self.tree_prompt = Some((TreePrompt::Delete(e.path), String::new()));
                }
                true
            }
            KeyCode::Char('y') => {
                if let Some(e) = entry {
                    let s = e.path.display().to_string();
                    self.registers.set(None, s.clone(), true);
                    self.set_status(format!("copied {s}"), StatusKind::Info);
                }
                true
            }
            _ => false,
        }
    }

    /// A key while the file tree's prompt / confirm is up.
    pub(crate) fn tree_prompt_key(&mut self, key: &KeyEvent) {
        let Some((kind, mut input)) = self.tree_prompt.take() else {
            return;
        };
        if let TreePrompt::Delete(path) = &kind {
            if key.code == KeyCode::Char('y') {
                self.tree_delete(path.clone());
            } else {
                self.set_status("delete cancelled".into(), StatusKind::Info);
            }
            return;
        }
        match key.code {
            KeyCode::Esc => self.set_status("cancelled".into(), StatusKind::Info),
            KeyCode::Enter => {
                let name = input.trim().to_string();
                if name.is_empty() {
                    self.set_status("no name given".into(), StatusKind::Error);
                    return;
                }
                match kind {
                    TreePrompt::New(dir) => self.tree_new(&dir, &name),
                    TreePrompt::Rename(from) => self.tree_rename(&from, &name),
                    TreePrompt::Delete(_) => {}
                }
            }
            KeyCode::Backspace => {
                input.pop();
                self.tree_prompt = Some((kind, input));
            }
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                input.push(c);
                self.tree_prompt = Some((kind, input));
            }
            _ => self.tree_prompt = Some((kind, input)),
        }
    }

    fn tree_refresh_to(&mut self, path: &Path) {
        if let Some(ex) = self.explorer.as_mut() {
            // Open the directory the new path is in, when it's a row.
            if let Some(parent) = path.parent()
                && let Some(i) = ex.entries.iter().position(|e| e.path == parent && e.is_dir)
                && !ex.entries[i].is_open
            {
                ex.cursor = i;
                ex.activate();
            }
            ex.refresh();
            if let Some(i) = ex.entries.iter().position(|e| e.path == path) {
                ex.cursor = i;
            }
        }
    }

    fn tree_new(&mut self, dir: &Path, name: &str) {
        let is_dir = name.ends_with('/');
        let target = dir.join(name.trim_end_matches('/'));
        if target.exists() {
            self.set_status(
                format!("{} already exists", target.display()),
                StatusKind::Error,
            );
            return;
        }
        let res = if is_dir {
            fs::create_dir_all(&target)
        } else {
            target
                .parent()
                .map_or(Ok(()), fs::create_dir_all)
                .and_then(|_| fs::write(&target, ""))
        };
        if let Err(e) = res {
            self.set_status(format!("create failed: {e}"), StatusKind::Error);
            return;
        }
        self.tree_refresh_to(&target);
        if is_dir {
            self.set_status(format!("created {}/", target.display()), StatusKind::Info);
        } else {
            self.open_or_focus(target.clone());
            self.set_status(format!("created {}", target.display()), StatusKind::Info);
        }
    }

    fn tree_rename(&mut self, from: &Path, name: &str) {
        let parent = from.parent().map(Path::to_path_buf).unwrap_or_default();
        let to = parent.join(name);
        if to == from {
            return;
        }
        if to.exists() {
            self.set_status(
                format!("{} already exists", to.display()),
                StatusKind::Error,
            );
            return;
        }
        if let Some(p) = to.parent()
            && let Err(e) = fs::create_dir_all(p)
        {
            self.set_status(format!("rename failed: {e}"), StatusKind::Error);
            return;
        }
        if let Err(e) = fs::rename(from, &to) {
            self.set_status(format!("rename failed: {e}"), StatusKind::Error);
            return;
        }
        // Open buffers follow: the file itself, or anything under a
        // renamed directory.
        let lsp = self.lsp.clone();
        for b in self.buffers.iter_mut() {
            if let Ok(rest) = b.path.strip_prefix(from) {
                let new = if rest.as_os_str().is_empty() {
                    to.clone()
                } else {
                    to.join(rest)
                };
                let old = b.path.clone();
                b.retarget(new.clone(), &lsp);
                if let Some(f) = self.git.files.remove(&old) {
                    self.git.files.insert(new.clone(), f);
                }
                for p in self.mru.iter_mut().chain(self.recent.iter_mut()) {
                    if *p == old {
                        *p = new.clone();
                    }
                }
            }
        }
        self.workspace_dirty = true;
        self.tree_refresh_to(&to);
        self.set_status(format!("renamed to {}", to.display()), StatusKind::Info);
    }

    fn tree_delete(&mut self, path: PathBuf) {
        let path_var = self
            .ctx
            .child_env()
            .into_iter()
            .find(|(k, _)| k == "PATH")
            .map(|(_, v)| v)
            .or_else(|| std::env::var("PATH").ok())
            .unwrap_or_default();
        let trashed = self.use_trash && on_path("trash", &path_var) && {
            let mut c = std::process::Command::new("trash");
            c.arg(&path)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            kludge_tab_api::apply_env(&mut c, &self.ctx.child_env());
            c.status().is_ok_and(|s| s.success())
        };
        if !trashed {
            let res = if path.is_dir() {
                fs::remove_dir_all(&path)
            } else {
                fs::remove_file(&path)
            };
            if let Err(e) = res {
                self.set_status(format!("delete failed: {e}"), StatusKind::Error);
                return;
            }
        }
        // Buffers of the deleted file(s) close (they would write it back).
        while let Some(i) = self.buffers.iter().position(|b| b.path.starts_with(&path)) {
            self.buffers[i].forget_shared();
            self.close_buffer_at(i);
        }
        self.mru.retain(|p| !p.starts_with(&path));
        self.recent.retain(|p| !p.starts_with(&path));
        if let Some(ex) = self.explorer.as_mut() {
            ex.refresh();
        }
        let how = if trashed { "trashed" } else { "deleted" };
        self.set_status(format!("{how} {}", path.display()), StatusKind::Info);
    }

    /// Close buffer `i` whatever it shows (a file deleted under it).
    fn close_buffer_at(&mut self, removing: usize) {
        let fallback = if self.buffers.len() <= 1 {
            None
        } else if removing < self.buffers.len() - 1 {
            Some(removing)
        } else {
            Some(removing - 1)
        };
        self.buffers.remove(removing);
        self.workspace_dirty = true;
        let Some(fallback) = fallback else {
            self.layout = None;
            self.active_leaf = 0;
            self.explorer_takes_empty();
            return;
        };
        if let Some(t) = self.layout.as_mut() {
            for_each_leaf_mut(t, &mut |l| {
                if l.buf == removing {
                    l.buf = fallback;
                } else if l.buf > removing {
                    l.buf -= 1;
                }
            });
        }
    }

    // -----------------------------------------------------------------
    // Auto comments, send selection
    // -----------------------------------------------------------------

    /// `<leader> t c` (`whole = false`: the selection, or the function /
    /// type under the cursor) and `<leader> t f` (the whole file).
    pub(crate) fn comment_request(&mut self, whole: bool) {
        let Some(agent) = self.agent.clone() else {
            self.set_status(
                "auto comments: no agent configured ([search] ask_agent / [[agents]])".into(),
                StatusKind::Error,
            );
            return;
        };
        let Some(b) = self.active_buffer_mut() else {
            return;
        };
        if b.readonly {
            self.set_status("auto comments: read-only buffer".into(), StatusKind::Error);
            return;
        }
        let text = b.text();
        let lines: Vec<&str> = text.split('\n').collect();
        let ext = b.syntax_ext.clone();
        let rows = if whole {
            None
        } else if let Some((_, rows)) = b.selection_text() {
            b.end_visual();
            Some(rows)
        } else {
            Some(definition_rows(b, b.editor.cursor.row))
        };
        let path = b.path.clone();
        let rev = b.text_rev();
        let lang = language_of(ext.as_deref());
        let conv = doc_convention(ext.as_deref());
        let (original, prompt) = match rows {
            None => (
                text.clone(),
                format!(
                    "Add doc comments to every undocumented public item in this {lang} file, \
                     using {conv}. Change nothing else - no code, no existing comments, no \
                     formatting. Reply with the whole file only, in one code block.\n\n\
                     File: {}\n```\n{text}\n```\n",
                    path.display()
                ),
            ),
            Some((a, z)) => {
                let z = z.min(lines.len().saturating_sub(1));
                let code = lines[a..=z].join("\n");
                let ca = a.saturating_sub(10);
                let cz = (z + 10).min(lines.len().saturating_sub(1));
                let around = lines[ca..=cz].join("\n");
                (
                    code.clone(),
                    format!(
                        "Add a doc comment to the {lang} code below, using {conv}. Change \
                         nothing else - no code, no existing comments, no formatting. Reply \
                         with exactly the code below, comments added, in one code block.\n\n\
                         File: {} (lines {}-{})\n\nContext around it:\n```\n{around}\n```\n\n\
                         The code to document:\n```\n{code}\n```\n",
                        path.display(),
                        a + 1,
                        z + 1
                    ),
                )
            }
        };
        match agent.ask(prompt) {
            Ok(rx) => {
                self.comment_job = Some(CommentJob {
                    path,
                    rows,
                    original,
                    rev,
                    rx,
                    reply: String::new(),
                    agent: String::new(),
                });
                self.set_status(
                    "auto comments: asking the agent...".into(),
                    StatusKind::Info,
                );
            }
            Err(e) => self.set_status(format!("auto comments: {e}"), StatusKind::Error),
        }
    }

    fn poll_comment(&mut self) -> bool {
        let Some(job) = self.comment_job.as_mut() else {
            return false;
        };
        let mut done: Option<Result<(), String>> = None;
        loop {
            match job.rx.try_recv() {
                Ok(OneShotMsg::Agent(a)) => job.agent = a,
                Ok(OneShotMsg::Token(t)) => job.reply.push_str(&t),
                Ok(OneShotMsg::Done) => {
                    done = Some(Ok(()));
                    break;
                }
                Ok(OneShotMsg::Error(e)) => {
                    done = Some(Err(e));
                    break;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    done = Some(Ok(()));
                    break;
                }
            }
        }
        let Some(res) = done else {
            return false;
        };
        let job = self.comment_job.take().expect("job");
        if let Err(e) = res {
            self.set_status(format!("auto comments: {e}"), StatusKind::Error);
            return true;
        }
        let new_text = strip_fences(&job.reply);
        if new_text.trim().is_empty() {
            self.set_status(
                "auto comments: the agent answered nothing".into(),
                StatusKind::Error,
            );
            return true;
        }
        let diff = unified_diff(&format!("{}\n", job.original), &format!("{new_text}\n"));
        let who = if job.agent.is_empty() {
            String::new()
        } else {
            format!(" from {}", job.agent)
        };
        self.open_popup(
            &format!("[comments{who}: y apply, n discard]"),
            &diff,
            "diff",
            PopupKind::CommentPreview {
                path: job.path,
                rows: job.rows,
                new_text,
                rev: job.rev,
            },
        );
        self.set_status(
            "auto comments: y applies, n discards".into(),
            StatusKind::Info,
        );
        true
    }

    fn apply_comment_preview(&mut self) {
        let Some(p) = self.popup.take() else { return };
        let PopupKind::CommentPreview {
            path,
            rows,
            new_text,
            rev,
        } = p.kind
        else {
            return;
        };
        let Some(b) = self.buffers.iter_mut().find(|b| b.path == path) else {
            self.set_status(
                "auto comments: the buffer is gone".into(),
                StatusKind::Error,
            );
            return;
        };
        if b.text_rev() != rev {
            self.set_status(
                "auto comments: the buffer changed since the request - not applied".into(),
                StatusKind::Error,
            );
            return;
        }
        let text = b.text();
        let new = match rows {
            None => {
                let mut t = new_text;
                if text.ends_with('\n') && !t.ends_with('\n') {
                    t.push('\n');
                }
                t
            }
            Some((a, z)) => {
                let mut lines: Vec<String> = text.split('\n').map(String::from).collect();
                let z = z.min(lines.len().saturating_sub(1));
                lines.splice(a..=z, new_text.split('\n').map(String::from));
                lines.join("\n")
            }
        };
        b.set_text_undoable(&new);
        self.set_status("comments applied (u undoes)".into(), StatusKind::Info);
    }

    /// Visual `<leader> t a` (`to_terminal = false`: the chat) / `t t`
    /// (the inline terminal): the selection, as a queued attachment or a
    /// paste.
    pub(crate) fn send_selection(&mut self, to_terminal: bool) {
        let Some(b) = self.active_buffer_mut() else {
            return;
        };
        let Some((text, (a, z))) = b.selection_text() else {
            self.set_status(
                "select something first (v / V), then <leader> t a / t t".into(),
                StatusKind::Info,
            );
            return;
        };
        b.end_visual();
        let path = b.path.clone();
        if to_terminal {
            self.pending_action = Some(TabAction::SendToTerminal(text));
            self.set_status("selection sent to the terminal".into(), StatusKind::Info);
        } else {
            let label = format!("selection | {}:{}-{}", path.display(), a + 1, z + 1);
            self.pending_action = Some(TabAction::AttachToChat(Attachment::Text {
                label,
                body: text,
            }));
            self.set_status(
                "selection queued for the next chat turn".into(),
                StatusKind::Info,
            );
        }
    }
}

/// The `.git/index` of the repository `path` is in (walking up), when
/// there is one.
fn find_git_index(path: &Path) -> Option<PathBuf> {
    let mut dir = path.parent();
    while let Some(d) = dir {
        let g = d.join(".git");
        if g.is_dir() {
            return Some(g.join("index"));
        }
        dir = d.parent();
    }
    None
}



#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fences_and_diffs() {
        assert_eq!(
            strip_fences("```rust\n/// doc\nfn a() {}\n```\n"),
            "/// doc\nfn a() {}"
        );
        assert_eq!(strip_fences("fn a() {}"), "fn a() {}");
        let d = unified_diff("fn a() {}\n", "/// doc\nfn a() {}\n");
        assert!(d.contains("+/// doc\n"), "{d}");
        assert!(d.contains(" fn a() {}\n"), "{d}");
        assert!(is_definition("pub fn x() {"));
        assert!(is_definition("    def run(self):"));
        assert!(!is_definition("let x = 1;"));
    }
}
