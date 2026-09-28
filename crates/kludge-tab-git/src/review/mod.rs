//! Full-tab review view: a file list with change counts and viewed
//! marks on the left, the files' diffs as collapsible sections on the
//! right. `ReviewUi` owns the state and key handling and never does
//! I/O: keys return [`Cmd`]s the tab executes, fetch requests are
//! pulled with [`ReviewUi::take_wanted`], and results are merged by the
//! tab in `poll`.

pub mod diff;
pub mod model;
pub mod render;
pub mod viewed;

use std::{collections::HashSet, sync::Arc, time::Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

pub use diff::{Caches, Listing};
use model::{Document, Load, RowKind, Run, Side, Tag};
pub use model::{FileDiff, FileEntry};

/// Sections kept with their texts loaded; farther ones drop the texts
/// (keeping their layout) and reload when they scroll back into view.
pub const RESIDENT_CAP: usize = 64;

/// A PR a `Range` target was opened from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrRef {
    pub number: u64,
    pub base_ref: String,
    pub head_oid: String,
}

/// What a review shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReviewTarget {
    /// Index vs work tree (`staged: false`) or HEAD vs index (`true`).
    Worktree { staged: bool },
    /// A commit against its first parent.
    Commit(String),
    /// `base..head`. From a PR, `base` / `head` are empty until the
    /// worker resolves them (merge base, head commit).
    Range {
        base: String,
        head: String,
        pr: Option<PrRef>,
    },
    /// `stash@{n}` against its base commit.
    Stash(usize),
}

impl ReviewTarget {
    /// Stable id the viewed marks are keyed by.
    pub fn id(&self) -> String {
        match self {
            ReviewTarget::Worktree { staged } => {
                format!("worktree:{}", if *staged { "staged" } else { "unstaged" })
            }
            ReviewTarget::Commit(sha) => format!("commit:{sha}"),
            ReviewTarget::Range { pr: Some(p), .. } => format!("pr#{}", p.number),
            ReviewTarget::Range { base, head, .. } => format!("range:{base}..{head}"),
            ReviewTarget::Stash(i) => format!("stash@{{{i}}}"),
        }
    }

    /// Short human label for the title bar.
    pub fn label(&self) -> String {
        let short = |s: &str| s.chars().take(8).collect::<String>();
        match self {
            ReviewTarget::Worktree { staged: false } => "unstaged changes".into(),
            ReviewTarget::Worktree { staged: true } => "staged changes".into(),
            ReviewTarget::Commit(sha) => format!("commit {}", short(sha)),
            ReviewTarget::Range { pr: Some(p), .. } => format!("PR #{}", p.number),
            ReviewTarget::Range { base, head, .. } => format!("{}..{}", short(base), short(head)),
            ReviewTarget::Stash(i) => format!("stash@{{{i}}}"),
        }
    }

    /// Whether hunks can be staged (`Some(false)`) or unstaged (`Some(true)`).
    pub fn worktree_staged(&self) -> Option<bool> {
        match self {
            ReviewTarget::Worktree { staged } => Some(*staged),
            _ => None,
        }
    }
}

/// Which column has the keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    List,
    Diff,
}

/// Listing state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    Loading,
    Ready,
    Failed(String),
}

/// Something a key asks the tab to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cmd {
    Close,
    /// Open `path` (repo-relative) in the Editor at 1-based `line`.
    Open {
        path: String,
        line: u32,
    },
    Yank(String),
    /// `git apply --cached [--reverse]` this patch for file `file`.
    Stage {
        file: usize,
        patch: String,
        reverse: bool,
    },
    /// Persist `viewed`.
    SaveViewed,
    /// Re-list and re-diff everything.
    Reload,
}

/// The review view's state.
pub struct ReviewUi {
    pub target: ReviewTarget,
    pub token: u64,
    pub doc: Document,
    pub phase: Phase,
    pub viewed: HashSet<String>,
    pub focus: Focus,
    pub list_cursor: usize,
    pub list_scroll: usize,
    /// Cursor and top row, anchored to `(section, local row)` so a file
    /// above that finishes loading doesn't move them.
    cursor: (usize, u32),
    scroll: (usize, u32),
    /// Diff rows drawn last frame (for paging and eager fetches).
    pub viewport: u16,
    pub list_view: u16,
    pending: Option<char>,
    visual: Option<(usize, u32)>,
    /// `Some` while the `/` prompt is open.
    pub search: Option<String>,
    last_search: Option<String>,
    pub message: Option<String>,
    select_path: Option<String>,
    /// Section indices to fetch next, drained by the tab.
    wanted: Vec<usize>,
}

impl ReviewUi {
    /// A review of `target`, waiting for its listing. `select_path`
    /// puts the cursor on that file once the list lands.
    pub fn new(target: ReviewTarget, token: u64, select_path: Option<String>) -> Self {
        Self {
            target,
            token,
            doc: Document::default(),
            phase: Phase::Loading,
            viewed: HashSet::new(),
            focus: Focus::Diff,
            list_cursor: 0,
            list_scroll: 0,
            cursor: (0, 0),
            scroll: (0, 0),
            viewport: 30,
            list_view: 30,
            pending: None,
            visual: None,
            search: None,
            last_search: None,
            message: None,
            select_path,
            wanted: Vec::new(),
        }
    }

    /// Install the file list. Queues the selected file and its
    /// neighbours (one before, two after) for diffing.
    pub fn apply_listing(&mut self, listing: Listing) {
        if let Some((base, head)) = listing.range
            && let ReviewTarget::Range {
                base: b, head: h, ..
            } = &mut self.target
        {
            *b = base;
            *h = head;
        }
        if let Some(v) = listing.viewed {
            self.viewed = v;
        }
        self.doc = Document::new(listing.files);
        self.phase = Phase::Ready;
        let sel = self
            .select_path
            .take()
            .and_then(|p| self.doc.sections.iter().position(|s| s.entry.path == p))
            .unwrap_or(0);
        self.list_cursor = sel;
        self.cursor = (sel, 0);
        self.scroll = (sel, 0);
        let n = self.doc.sections.len();
        self.wanted = (sel.saturating_sub(1)..(sel + 3).min(n)).collect();
    }

    /// The listing failed.
    pub fn fail(&mut self, msg: String) {
        self.phase = Phase::Failed(msg);
    }

    /// Merge computed diffs. Returns the sections whose diff still
    /// needs its colouring pass. `gen` must match the section's.
    pub fn merge_diffs(
        &mut self,
        diffs: Vec<(usize, u32, Result<Arc<FileDiff>, String>)>,
    ) -> Vec<usize> {
        let mut need_hl = Vec::new();
        for (i, generation, r) in diffs {
            let Some(s) = self.doc.sections.get_mut(i) else {
                continue;
            };
            if s.generation != generation {
                continue;
            }
            match r {
                Ok(d) => {
                    if !d.hl_done {
                        need_hl.push(i);
                    }
                    s.set_diff(d);
                }
                Err(e) => {
                    s.load = Load::Failed(format!("error: {e}"));
                    s.relayout();
                }
            }
        }
        self.doc.reindex();
        self.clamp_anchors();
        self.evict();
        self.queue_visible();
        need_hl
    }

    /// Replace one file's entry after a stage / unstage and refetch it.
    pub fn refresh_entry(&mut self, file: usize, entry: Option<FileEntry>) {
        let Some(s) = self.doc.sections.get_mut(file) else {
            return;
        };
        s.generation = s.generation.wrapping_add(1);
        match entry {
            Some(e) => s.reset(e),
            None => {
                let e = s.entry.clone();
                s.reset(e);
                s.load = Load::Failed("no changes left here".into());
                s.relayout();
            }
        }
        self.doc.reindex();
        self.clamp_anchors();
        self.queue_visible();
    }

    /// Drain the sections to fetch, marking them requested.
    pub fn take_wanted(&mut self) -> Vec<(usize, u32, FileEntry)> {
        let now = Instant::now();
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for i in std::mem::take(&mut self.wanted) {
            if !seen.insert(i) {
                continue;
            }
            if let Some(s) = self.doc.sections.get_mut(i)
                && s.wants_diff()
            {
                s.load = Load::Requested(now);
                out.push((i, s.generation, s.entry.clone()));
            }
        }
        out
    }

    /// Diffs that need a colouring pass, with what the worker needs.
    pub fn highlight_jobs(&self, idx: &[usize]) -> Vec<(usize, u32, FileEntry, Arc<FileDiff>)> {
        idx.iter()
            .filter_map(|&i| {
                let s = self.doc.sections.get(i)?;
                Some((i, s.generation, s.entry.clone(), s.diff.clone()?))
            })
            .collect()
    }

    /// Per-loop housekeeping: flags sections whose diff has taken longer
    /// than 200 ms so the `... diffing` note gets drawn. True when a
    /// redraw is needed.
    pub fn tick(&mut self) -> bool {
        let mut changed = false;
        for s in &mut self.doc.sections {
            if let Load::Requested(t) = s.load
                && !s.slow_shown
                && t.elapsed().as_millis() >= model::SLOW_DIFF_MS
            {
                s.slow_shown = true;
                changed = true;
            }
        }
        changed
    }

    /// Queue the unloaded sections the window shows. Waits while a
    /// fetch is in flight, so opening a review diffs the selection and
    /// its neighbours first and only then whatever is still on screen.
    pub fn refresh_visible(&mut self) {
        self.queue_visible();
    }

    fn queue_visible(&mut self) {
        if self.phase != Phase::Ready || self.doc.sections.is_empty() {
            return;
        }
        if !self.wanted.is_empty()
            || self
                .doc
                .sections
                .iter()
                .any(|s| matches!(s.load, Load::Requested(_)))
        {
            return;
        }
        let top = self.scroll_g();
        let end = top + self.viewport as u32 + 1;
        let mut g = top;
        while g < end.min(self.doc.total()) {
            let Some((sec, _)) = self.doc.locate(g) else {
                break;
            };
            if self.doc.sections[sec].wants_diff() && !self.wanted.contains(&sec) {
                self.wanted.push(sec);
            }
            g = self.doc.start_of(sec + 1);
        }
    }

    fn evict(&mut self) {
        let cur = self.cursor.0;
        let mut loaded: Vec<usize> = (0..self.doc.sections.len())
            .filter(|&i| self.doc.sections[i].diff.is_some())
            .collect();
        if loaded.len() <= RESIDENT_CAP {
            return;
        }
        loaded.sort_by_key(|&i| std::cmp::Reverse(i.abs_diff(cur)));
        let drop = loaded.len() - RESIDENT_CAP;
        for &i in loaded.iter().take(drop) {
            self.doc.sections[i].diff = None;
        }
    }

    /// Sections with their texts resident.
    #[cfg(test)]
    pub fn resident(&self) -> usize {
        self.doc
            .sections
            .iter()
            .filter(|s| s.diff.is_some())
            .count()
    }

    fn clamp_anchors(&mut self) {
        let n = self.doc.sections.len();
        for a in [&mut self.cursor, &mut self.scroll] {
            if n == 0 {
                *a = (0, 0);
                continue;
            }
            a.0 = a.0.min(n - 1);
            a.1 = a.1.min(self.doc.sections[a.0].rows().saturating_sub(1));
        }
        if let Some(v) = &mut self.visual
            && n > 0
        {
            v.0 = v.0.min(n - 1);
            v.1 = v.1.min(self.doc.sections[v.0].rows().saturating_sub(1));
        }
    }

    /// Global cursor row.
    pub fn cursor_g(&self) -> u32 {
        self.doc.start_of(self.cursor.0) + self.cursor.1
    }

    /// Global top row.
    pub fn scroll_g(&self) -> u32 {
        self.doc.start_of(self.scroll.0) + self.scroll.1
    }

    /// The section the cursor is in.
    pub fn current_section(&self) -> usize {
        self.cursor.0
    }

    /// Global rows of the visual selection, if any.
    pub fn visual_range(&self) -> Option<(u32, u32)> {
        let (s, l) = self.visual?;
        let a = self.doc.start_of(s) + l;
        let b = self.cursor_g();
        Some((a.min(b), a.max(b)))
    }

    /// The pending chord prefix (`z`, `]`, `[`), for which-key.
    pub fn pending(&self) -> Option<char> {
        self.pending
    }

    fn set_cursor_g(&mut self, g: u32) {
        if let Some((s, l)) = self.doc.locate(g) {
            self.cursor = (s, l);
            if self.focus == Focus::Diff {
                self.list_cursor = s;
            }
        }
        self.ensure_visible();
        self.queue_visible();
    }

    fn set_scroll_g(&mut self, g: u32) {
        if let Some((s, l)) = self.doc.locate(g) {
            self.scroll = (s, l);
        }
    }

    /// Keep the cursor inside the viewport. Row `scroll` is covered by
    /// the sticky header unless it is a header itself, so the cursor
    /// stays at least one row below it.
    pub fn ensure_visible(&mut self) {
        let h = self.viewport.max(2) as u32;
        let c = self.cursor_g();
        let mut s = self.scroll_g();
        let is_header = |g: u32| matches!(self.doc.row(g).map(|r| r.kind), Some(RowKind::Header));
        if c <= s && !(c == s && is_header(c)) {
            s = if is_header(c) || c == 0 { c } else { c - 1 };
        } else if c >= s + h {
            s = c + 1 - h;
        }
        self.set_scroll_g(s);
    }

    /// Which file the sticky header names: the one whose rows are at
    /// the top of the pane.
    pub fn sticky_section(&self) -> Option<usize> {
        self.doc.section_at(self.scroll_g())
    }

    fn row_text(&self, g: u32) -> Option<String> {
        let r = self.doc.row(g)?;
        let s = &self.doc.sections[r.sec];
        match r.kind {
            RowKind::Header => Some(s.entry.path.clone()),
            RowKind::Line { old, new, tag, .. } => {
                let d = s.diff.as_ref()?;
                Some(match tag {
                    Tag::Add => d.new.line(new?).to_string(),
                    _ => d.old.line(old?).to_string(),
                })
            }
            _ => None,
        }
    }

    fn search_from(&mut self, q: &str, forward: bool) {
        let total = self.doc.total();
        if total == 0 || q.is_empty() {
            return;
        }
        let smart = q.chars().any(|c| c.is_uppercase());
        let ql = q.to_lowercase();
        let hit = |t: &str| {
            if smart {
                t.contains(q)
            } else {
                t.to_lowercase().contains(&ql)
            }
        };
        let c = self.cursor_g();
        for step in 1..=total {
            let g = if forward {
                (c + step) % total
            } else {
                (c + total - step % total) % total
            };
            if self.row_text(g).is_some_and(|t| hit(&t)) {
                self.set_cursor_g(g);
                self.message = None;
                return;
            }
        }
        self.message = Some(format!("not found: {q}"));
    }

    fn jump_file(&mut self, delta: i32) {
        let n = self.doc.sections.len();
        if n == 0 {
            return;
        }
        let cur = self.cursor.0 as i32;
        let target = (cur + delta).clamp(0, n as i32 - 1) as usize;
        let g = self.doc.start_of(target);
        self.list_cursor = target;
        self.set_cursor_g(g);
        self.set_scroll_g(g);
        self.queue_visible();
    }

    fn jump_hunk(&mut self, forward: bool) {
        let (sec, local) = self.cursor;
        let n = self.doc.sections.len();
        let rows = self.doc.sections[sec].hunk_rows();
        let here = if forward {
            rows.into_iter().find(|&r| r > local)
        } else {
            rows.into_iter().rev().find(|&r| r < local)
        };
        if let Some(r) = here {
            let g = self.doc.start_of(sec) + r;
            return self.set_cursor_g(g);
        }
        let order: Vec<usize> = if forward {
            (sec + 1..n).collect()
        } else {
            (0..sec).rev().collect()
        };
        for i in order {
            let s = &self.doc.sections[i];
            if s.collapsed {
                continue;
            }
            if s.shape.is_none() {
                let g = self.doc.start_of(i);
                return self.set_cursor_g(g);
            }
            let rows = s.hunk_rows();
            let pick = if forward { rows.first() } else { rows.last() };
            if let Some(&r) = pick {
                let g = self.doc.start_of(i) + r;
                return self.set_cursor_g(g);
            }
        }
    }

    fn set_collapsed(&mut self, which: Option<usize>, how: Option<bool>) {
        let idx: Vec<usize> = match which {
            Some(i) => vec![i],
            None => (0..self.doc.sections.len()).collect(),
        };
        for i in idx {
            let s = &mut self.doc.sections[i];
            s.collapsed = how.unwrap_or(!s.collapsed);
            s.relayout();
        }
        self.doc.reindex();
        let (sec, _) = self.cursor;
        if self.doc.sections.get(sec).is_some_and(|s| s.collapsed) {
            self.cursor = (sec, 0);
        }
        self.clamp_anchors();
        self.ensure_visible();
        self.queue_visible();
    }

    fn open_line(&self) -> Option<Result<(String, u32), String>> {
        let r = self.doc.row(self.cursor_g())?;
        let s = &self.doc.sections[r.sec];
        if matches!(s.entry.new, Side::Empty) {
            return Some(Err("file is deleted on this side".into()));
        }
        let run_new = |run: usize| match s.shape.as_ref().map(|sh| sh.runs[run]) {
            Some(Run::Equal { new, .. }) | Some(Run::Change { new, .. }) => new,
            None => 0,
        };
        let line0 = match r.kind {
            RowKind::Line { new: Some(n), .. } => n,
            RowKind::Line { run, .. } | RowKind::Fold { run, .. } => run_new(run),
            _ => s
                .shape
                .as_ref()
                .and_then(|sh| sh.hunks.first())
                .map_or(0, |h| h.new_start),
        };
        Some(Ok((s.entry.path.clone(), line0 + 1)))
    }

    fn stage(&mut self, reverse: bool) -> Option<Cmd> {
        match (self.target.worktree_staged(), reverse) {
            (Some(false), false) | (Some(true), true) => {}
            (Some(false), true) => {
                self.message = Some("nothing staged here - `u` works in a staged review".into());
                return None;
            }
            (Some(true), false) => {
                self.message = Some("already staged - `s` works in an unstaged review".into());
                return None;
            }
            (None, _) => {
                self.message = Some("staging works on work-tree reviews only".into());
                return None;
            }
        }
        let (sec, local) = self.cursor;
        let s = &self.doc.sections[sec];
        let Some(d) = s.diff.clone() else {
            self.message = Some("diff not loaded yet".into());
            return None;
        };
        let (patch, sel_len) = match self.visual {
            Some((vs, vl)) if vs == sec => {
                let (a, b) = (vl.min(local), vl.max(local));
                let mut sel = diff::RowSel::new();
                let mut hunk = None;
                for l in a..=b {
                    let row = s.row(l);
                    if let RowKind::Line { tag, run, k, .. } = row
                        && tag != Tag::Ctx
                    {
                        let h = s.hunk_of(&row);
                        if hunk.is_some() && hunk != h {
                            self.message =
                                Some("selection spans hunks - stage one hunk at a time".into());
                            return None;
                        }
                        hunk = h;
                        sel.insert((run, tag, k));
                    }
                }
                let Some(h) = hunk else {
                    self.message = Some("no changed lines selected".into());
                    return None;
                };
                (
                    diff::hunk_patch(&s.entry, &d, h, Some(&sel), reverse),
                    sel.len(),
                )
            }
            Some(_) => {
                self.message = Some("selection spans files".into());
                return None;
            }
            None => {
                let row = s.row(local);
                let Some(h) = s.hunk_of(&row) else {
                    self.message = Some("cursor is not in a hunk (J/K to move)".into());
                    return None;
                };
                (diff::hunk_patch(&s.entry, &d, h, None, reverse), 0)
            }
        };
        self.visual = None;
        match patch {
            Ok(p) => {
                let what = if sel_len > 0 {
                    format!("{sel_len} line(s)")
                } else {
                    "hunk".into()
                };
                self.message = Some(format!(
                    "{} {what}...",
                    if reverse { "unstaging" } else { "staging" }
                ));
                Some(Cmd::Stage {
                    file: sec,
                    patch: p,
                    reverse,
                })
            }
            Err(e) => {
                self.message = Some(e);
                None
            }
        }
    }

    fn mark_viewed_and_advance(&mut self) -> Vec<Cmd> {
        let sec = self.cursor.0;
        let Some(path) = self.doc.sections.get(sec).map(|s| s.entry.path.clone()) else {
            return Vec::new();
        };
        self.viewed.insert(path);
        let n = self.doc.sections.len();
        let next = (1..n)
            .map(|d| (sec + d) % n)
            .find(|&i| !self.viewed.contains(&self.doc.sections[i].entry.path));
        match next {
            Some(i) => {
                let g = self.doc.start_of(i);
                self.list_cursor = i;
                self.set_cursor_g(g);
                self.set_scroll_g(g);
                self.queue_visible();
            }
            None => self.message = Some("all files viewed".into()),
        }
        vec![Cmd::SaveViewed]
    }

    /// Handle one key press. Ctrl / Alt chords are ignored: the review
    /// view has none (they collide with the multiplexer).
    pub fn handle_key(&mut self, key: &KeyEvent) -> Vec<Cmd> {
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return Vec::new();
        }
        if let Some(q) = self.search.as_mut() {
            match key.code {
                KeyCode::Esc => self.search = None,
                KeyCode::Enter => {
                    let q = std::mem::take(q);
                    self.search = None;
                    if !q.is_empty() {
                        self.search_from(&q, true);
                        self.last_search = Some(q);
                    }
                }
                KeyCode::Backspace => {
                    q.pop();
                }
                KeyCode::Char(c) => q.push(c),
                _ => {}
            }
            return Vec::new();
        }
        if self.phase != Phase::Ready {
            return match key.code {
                KeyCode::Char('q') | KeyCode::Esc => vec![Cmd::Close],
                KeyCode::Char('R') => vec![Cmd::Reload],
                _ => Vec::new(),
            };
        }
        self.message = None;
        match self.focus {
            Focus::List => self.list_key(key.code),
            Focus::Diff => self.diff_key(key.code),
        }
    }

    fn list_key(&mut self, code: KeyCode) -> Vec<Cmd> {
        let n = self.doc.sections.len();
        match code {
            KeyCode::Char('q') | KeyCode::Esc => return vec![Cmd::Close],
            KeyCode::Char('R') => return vec![Cmd::Reload],
            KeyCode::Char('j') | KeyCode::Down if n > 0 => {
                self.list_cursor = (self.list_cursor + 1).min(n - 1)
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.list_cursor = self.list_cursor.saturating_sub(1)
            }
            KeyCode::Char('g') | KeyCode::Home => self.list_cursor = 0,
            KeyCode::Char('G') | KeyCode::End => self.list_cursor = n.saturating_sub(1),
            KeyCode::Enter | KeyCode::Char('l') | KeyCode::Right if n > 0 => {
                self.focus = Focus::Diff;
                let g = self.doc.start_of(self.list_cursor);
                self.set_cursor_g(g);
                self.set_scroll_g(g);
                self.queue_visible();
            }
            KeyCode::Char('v') if n > 0 => {
                let p = self.doc.sections[self.list_cursor].entry.path.clone();
                if !self.viewed.remove(&p) {
                    self.viewed.insert(p);
                }
                return vec![Cmd::SaveViewed];
            }
            KeyCode::Char('c') if n > 0 => self.set_collapsed(Some(self.list_cursor), None),
            _ => {}
        }
        Vec::new()
    }

    fn diff_key(&mut self, code: KeyCode) -> Vec<Cmd> {
        if self.doc.sections.is_empty() {
            return match code {
                KeyCode::Char('q') | KeyCode::Esc => vec![Cmd::Close],
                KeyCode::Char('R') => vec![Cmd::Reload],
                _ => Vec::new(),
            };
        }
        if let Some(p) = self.pending.take() {
            match (p, code) {
                ('z', KeyCode::Char('c')) => self.set_collapsed(Some(self.cursor.0), Some(true)),
                ('z', KeyCode::Char('o')) => self.set_collapsed(Some(self.cursor.0), Some(false)),
                ('z', KeyCode::Char('a')) => self.set_collapsed(Some(self.cursor.0), None),
                ('z', KeyCode::Char('M')) => self.set_collapsed(None, Some(true)),
                ('z', KeyCode::Char('R')) => self.set_collapsed(None, Some(false)),
                (']', KeyCode::Char('f')) => self.jump_file(1),
                ('[', KeyCode::Char('f')) => self.jump_file(-1),
                _ => {}
            }
            return Vec::new();
        }
        let page = self.viewport.saturating_sub(1).max(1) as i64;
        let total = self.doc.total() as i64;
        let mv = |ui: &mut Self, d: i64| {
            let g = (ui.cursor_g() as i64 + d).clamp(0, (total - 1).max(0));
            ui.set_cursor_g(g as u32);
        };
        match code {
            KeyCode::Char('q') => return vec![Cmd::Close],
            KeyCode::Esc => {
                if self.visual.take().is_none() {
                    return vec![Cmd::Close];
                }
            }
            KeyCode::Char('R') => return vec![Cmd::Reload],
            KeyCode::Char('j') | KeyCode::Down => mv(self, 1),
            KeyCode::Char('k') | KeyCode::Up => mv(self, -1),
            KeyCode::PageDown => mv(self, page),
            KeyCode::PageUp => mv(self, -page),
            KeyCode::Char('g') | KeyCode::Home => self.set_cursor_g(0),
            KeyCode::Char('G') | KeyCode::End => self.set_cursor_g((total - 1).max(0) as u32),
            KeyCode::Char('J') => self.jump_hunk(true),
            KeyCode::Char('K') => self.jump_hunk(false),
            KeyCode::Char(c @ ('z' | ']' | '[')) => self.pending = Some(c),
            KeyCode::Char('h') | KeyCode::Left => {
                self.focus = Focus::List;
                self.list_cursor = self.cursor.0;
            }
            KeyCode::Char('/') => self.search = Some(String::new()),
            KeyCode::Char('n') | KeyCode::Char('N') => {
                if let Some(q) = self.last_search.clone() {
                    self.search_from(&q, code == KeyCode::Char('n'));
                }
            }
            KeyCode::Char('v') => return self.mark_viewed_and_advance(),
            KeyCode::Char('V') => {
                self.visual = match self.visual {
                    Some(_) => None,
                    None => Some(self.cursor),
                }
            }
            KeyCode::Char('o') => match self.open_line() {
                Some(Ok((path, line))) => return vec![Cmd::Open { path, line }],
                Some(Err(e)) => self.message = Some(e),
                None => {}
            },
            KeyCode::Char('y') => {
                if let Some(t) = self.row_text(self.cursor_g()) {
                    return vec![Cmd::Yank(t)];
                }
            }
            KeyCode::Char('s') => return self.stage(false).into_iter().collect(),
            KeyCode::Char('u') => return self.stage(true).into_iter().collect(),
            KeyCode::Char('x') => {
                let (sec, local) = self.cursor;
                if let RowKind::Fold { run, .. } = self.doc.sections[sec].row(local) {
                    self.doc.sections[sec].expand_fold(run);
                    self.doc.reindex();
                    self.clamp_anchors();
                    self.ensure_visible();
                } else {
                    self.message = Some("`x` expands a `... unchanged lines` row".into());
                }
            }
            KeyCode::Char('X') => {
                let sec = self.cursor.0;
                self.doc.sections[sec].expand_all();
                self.doc.reindex();
                self.clamp_anchors();
                self.ensure_visible();
            }
            _ => {}
        }
        Vec::new()
    }
}

/// Key reference for the review view (help modal + hints). No Ctrl / Alt.
pub const KEYS: &[(&str, &str)] = &[
    ("j / k", "Move one row (file list or diff)"),
    ("J / K", "Next / previous hunk"),
    ("] f / [ f", "Next / previous file (the file list follows)"),
    ("g / G, PgUp / PgDn", "Top / bottom, page up / down"),
    (
        "zc / zo / za",
        "Collapse / expand / toggle the current file",
    ),
    ("zM / zR", "Collapse / expand every file"),
    (
        "x",
        "On a `... unchanged lines` row: show 20 more lines above and below",
    ),
    ("X", "Expand every fold in the current file"),
    ("/ then n / N", "Search the diff; next / previous match"),
    (
        "v",
        "Mark the file viewed and jump to the next unviewed one (toggles in the list)",
    ),
    ("o", "Open the file in the Editor at this line"),
    ("y", "Yank the line"),
    (
        "s / u",
        "Stage / unstage the hunk (work-tree reviews; `u` in the staged review)",
    ),
    ("V then s / u", "Stage / unstage just the selected lines"),
    (
        "h / l, Enter",
        "File list / diff; Enter or l on a file jumps to it",
    ),
    ("c (list)", "Collapse / expand that file"),
    ("R", "Re-list and re-diff"),
    ("q / Esc", "Close the review"),
];

#[cfg(test)]
mod tests {
    use super::*;
    use model::FileEntry;

    fn entry(path: &str) -> FileEntry {
        FileEntry {
            status: 'M',
            path: path.into(),
            old_path: None,
            added: Some(1),
            deleted: Some(1),
            binary: false,
            old: Side::Blob("o".into()),
            new: Side::Worktree(path.into()),
            old_mode: "100644".into(),
            new_mode: "100644".into(),
        }
    }

    fn key(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    fn numbered(n: u32, change: &[u32]) -> String {
        (1..=n)
            .map(|i| {
                if change.contains(&i) {
                    format!("changed {i}\n")
                } else {
                    format!("line {i}\n")
                }
            })
            .collect()
    }

    /// A ready review over three files, each with two hunks.
    fn ready() -> ReviewUi {
        let mut ui = ReviewUi::new(ReviewTarget::Worktree { staged: false }, 1, None);
        ui.apply_listing(Listing {
            files: vec![entry("a.rs"), entry("b.rs"), entry("c.rs")],
            viewed: None,
            range: None,
        });
        let wanted = ui.take_wanted();
        let diffs = wanted
            .into_iter()
            .map(|(i, g, _)| {
                let d = FileDiff::compute(
                    Arc::from(numbered(100, &[]).as_str()),
                    Arc::from(numbered(100, &[20, 80]).as_str()),
                );
                (i, g, Ok(Arc::new(d)))
            })
            .collect();
        ui.merge_diffs(diffs);
        ui
    }

    // 3. Sections: zc / zM / zR and the sticky header.
    #[test]
    fn zc_collapses_the_current_file_and_zm_zr_do_all() {
        let mut ui = ready();
        let full = ui.doc.sections[0].rows();
        ui.handle_key(&key('z'));
        ui.handle_key(&key('c'));
        assert_eq!(ui.doc.sections[0].rows(), 1);
        ui.handle_key(&key('z'));
        ui.handle_key(&key('o'));
        assert_eq!(ui.doc.sections[0].rows(), full);
        ui.handle_key(&key('z'));
        ui.handle_key(&key('M'));
        assert!(ui.doc.sections.iter().all(|s| s.rows() == 1));
        ui.handle_key(&key('z'));
        ui.handle_key(&key('R'));
        assert!(ui.doc.sections.iter().all(|s| s.rows() > 1));
    }

    #[test]
    fn sticky_header_names_the_file_at_the_top() {
        let mut ui = ready();
        ui.viewport = 10;
        let b = ui.doc.start_of(1);
        ui.set_cursor_g(b + 15);
        assert_eq!(ui.sticky_section(), Some(1));
        ui.set_cursor_g(0);
        assert_eq!(ui.sticky_section(), Some(0));
    }

    // 7. Keys.
    #[test]
    fn file_and_hunk_jumps() {
        let mut ui = ready();
        ui.handle_key(&key(']'));
        ui.handle_key(&key('f'));
        assert_eq!((ui.current_section(), ui.list_cursor), (1, 1));
        ui.handle_key(&key('['));
        ui.handle_key(&key('f'));
        assert_eq!(ui.current_section(), 0);
        ui.handle_key(&key('J'));
        let first = ui.cursor_g();
        assert!(matches!(
            ui.doc.row(first).unwrap().kind,
            RowKind::Line {
                tag: Tag::Del,
                old: Some(19),
                ..
            }
        ));
        ui.handle_key(&key('J'));
        assert!(matches!(
            ui.doc.row(ui.cursor_g()).unwrap().kind,
            RowKind::Line { old: Some(79), .. }
        ));
        ui.handle_key(&key('J'));
        assert_eq!(ui.current_section(), 1, "J crosses into the next file");
        ui.handle_key(&key('K'));
        ui.handle_key(&key('K'));
        assert_eq!(ui.cursor_g(), first);
    }

    #[test]
    fn o_opens_at_the_new_side_line_and_q_closes() {
        let mut ui = ready();
        ui.handle_key(&key('J'));
        ui.handle_key(&key('j')); // the `+changed 20` row
        let cmds = ui.handle_key(&key('o'));
        assert_eq!(
            cmds,
            vec![Cmd::Open {
                path: "a.rs".into(),
                line: 20
            }]
        );
        assert_eq!(ui.handle_key(&key('q')), vec![Cmd::Close]);
    }

    #[test]
    fn ctrl_and_alt_keys_do_nothing() {
        let mut ui = ready();
        let before = ui.cursor_g();
        for m in [KeyModifiers::CONTROL, KeyModifiers::ALT] {
            assert!(
                ui.handle_key(&KeyEvent::new(KeyCode::Char('j'), m))
                    .is_empty()
            );
            assert!(
                ui.handle_key(&KeyEvent::new(KeyCode::Char('q'), m))
                    .is_empty()
            );
        }
        assert_eq!(ui.cursor_g(), before);
        for (k, d) in KEYS {
            for bad in ["Ctrl", "Alt", "C-", "M-"] {
                assert!(!k.contains(bad) && !d.contains(bad), "{k}: {d}");
            }
        }
    }

    // 6. `v` advances to the next unviewed file.
    #[test]
    fn v_marks_and_advances_to_the_next_unviewed() {
        let mut ui = ready();
        ui.viewed.insert("b.rs".into());
        assert_eq!(ui.handle_key(&key('v')), vec![Cmd::SaveViewed]);
        assert!(ui.viewed.contains("a.rs"));
        assert_eq!(ui.current_section(), 2, "b.rs was already viewed");
        ui.handle_key(&key('v'));
        assert_eq!(ui.message.as_deref(), Some("all files viewed"));
    }

    #[test]
    fn stage_needs_a_worktree_target() {
        let mut ui = ready();
        ui.target = ReviewTarget::Commit("abc".into());
        ui.handle_key(&key('J'));
        assert!(ui.handle_key(&key('s')).is_empty());
        ui.target = ReviewTarget::Worktree { staged: false };
        let cmds = ui.handle_key(&key('s'));
        assert!(matches!(
            &cmds[..],
            [Cmd::Stage {
                file: 0,
                reverse: false,
                ..
            }]
        ));
    }

    #[test]
    fn opening_queues_only_the_selection_and_neighbours() {
        let mut ui = ReviewUi::new(ReviewTarget::Commit("x".into()), 1, Some("f10".into()));
        ui.apply_listing(Listing {
            files: (0..200).map(|i| entry(&format!("f{i}"))).collect(),
            viewed: None,
            range: None,
        });
        let w: Vec<usize> = ui.wanted.clone();
        assert_eq!(w, vec![9, 10, 11, 12]);
    }
}
