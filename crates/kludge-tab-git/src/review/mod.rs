//! Full-tab review view: a file list with change counts and viewed
//! marks on the left, the files' diffs as collapsible sections on the
//! right. `ReviewUi` owns the state and key handling and never does
//! I/O: keys return [`Cmd`]s the tab executes, fetch requests are
//! pulled with [`ReviewUi::take_wanted`], and results are merged by the
//! tab in `poll`.

pub mod comments;
pub mod diff;
pub mod model;
pub mod render;
pub mod viewed;

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Instant,
};

use crate::ops::pr::{Anchor, DraftComment, ReviewEvent, Side as CSide};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use kludge_buffer::viewer::{Pos, SelKind, ViewLines, ViewerAct, ViewerKeys};

pub use diff::{Caches, Listing};
use model::{Document, Load, RowKind, Run, Side, Tag};
pub use model::{FileDiff, FileEntry};

/// Sections kept with their texts loaded; farther ones drop the texts
/// (keeping their layout) and reload when they scroll back into view.
pub const RESIDENT_CAP: usize = 64;
/// Narrowest diff column (in cells, borders included) split layout
/// renders in; below it the view falls back to unified.
pub const SPLIT_MIN_COLS: u16 = 120;
/// Columns one `h` / `l` scrolls the split halves.
pub const HSCROLL_STEP: u16 = 8;

/// A PR a `Range` target was opened from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrRef {
    pub number: u64,
    pub base_ref: String,
    pub head_oid: String,
}

/// The PR a `Range` review is the preview of (`n` in the PR popup /
/// PRs pane): `p` writes it from these.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrCreate {
    pub base_branch: String,
    pub base_ref: String,
    pub head_branch: String,
    /// The range the review shows (`merge_base..head_sha`); the PR
    /// description's prompt is built over the same one (`pr_draft`).
    pub merge_base: String,
    pub head_sha: String,
    /// `abc1234 subject`, oldest first, no merge commits.
    pub commits: Vec<String>,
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
    /// The unmerged files of a merge / rebase / cherry-pick / revert:
    /// each one's ours text (every conflict block -> its ours lines)
    /// against its theirs text, resolved with `r o` / `r t` / `r b`.
    Conflicts,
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
            ReviewTarget::Conflicts => "conflicts".into(),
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
            ReviewTarget::Conflicts => "conflicts".into(),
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
    /// `d`: reverse-apply this patch to the work tree (discard the hunk
    /// or the selected lines of file `file`); the tab confirms first.
    Discard {
        file: usize,
        patch: String,
        what: String,
    },
    /// `s` / `u` in the file list: stage / unstage the whole file
    /// (`git add` / `git restore --staged`; a rename names both paths).
    StageFile {
        paths: Vec<String>,
        unstage: bool,
    },
    /// `+` / `U`: stage / unstage everything (`git add -A` /
    /// `git restore --staged .`).
    StageAll {
        unstage: bool,
    },
    /// `r o` / `r t` / `r b` in the conflicts review: rewrite file
    /// `file` (`path`) with these blocks (`None`: every one) resolved as
    /// `pick`; `expect` is the block count the review shows (a file
    /// edited since is refused).
    Resolve {
        file: usize,
        path: String,
        blocks: Option<Vec<usize>>,
        pick: crate::conflict::Pick,
        expect: Option<usize>,
    },
    /// `r u`: put file `file`'s conflict markers back (`git checkout -m`).
    Unresolve {
        file: usize,
        path: String,
    },
    /// `s` in the conflicts review: `git add` the file once no block is
    /// left in it.
    MarkResolved {
        path: String,
    },
    /// Persist `viewed`.
    SaveViewed,
    /// Re-list and re-diff everything.
    Reload,
    /// `p` in a review with `pr_create`: write the PR (title / body
    /// editor, then `gh pr create`).
    CreatePr,
    /// `c` / `s` in a PR review: write a new inline comment on `anchor`
    /// (`suggestion`: the new-side lines to prefill a suggestion fence).
    Comment {
        anchor: Anchor,
        suggestion: Option<Vec<String>>,
    },
    /// `A` / `R` / `C` in a PR review: submit a review with this verdict
    /// (carrying the draft comments, if any).
    Submit(ReviewEvent),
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
    /// Per section: the dim parent-directory hint the file list shows
    /// after a file name another entry shares (`render::name_hints`).
    pub list_hints: Vec<Option<String>>,
    /// Cursor and top row, anchored to `(section, local row)` so a file
    /// above that finishes loading doesn't move them.
    cursor: (usize, u32),
    scroll: (usize, u32),
    /// Diff rows drawn last frame (for paging and eager fetches).
    pub viewport: u16,
    pub list_view: u16,
    pending: Option<char>,
    visual: Option<(usize, u32)>,
    /// `v` (characters, from this column of the anchor row) rather than
    /// `V` (whole rows).
    visual_col: Option<usize>,
    /// The read-only vim vocabulary over the diff rows
    /// (`kludge_buffer::viewer`): the column, counts, `g` / `y` / `z`.
    pub keys: ViewerKeys,
    /// `Some` while the `/` (or `?`, `search_back`) prompt is open.
    pub search: Option<String>,
    pub search_back: bool,
    /// The last search and whether it went back (`?`).
    last_search: Option<(String, bool)>,
    pub message: Option<String>,
    select_path: Option<String>,
    /// Where the list cursor lands when `select_path` is no longer listed
    /// (a file staged out of an unstaged review): the same row, clamped.
    pub select_fallback: Option<usize>,
    /// A reload's fold state by path (`collapsed`), applied to the files
    /// still listed; `None` on a first open (every file but the selected
    /// one starts collapsed).
    pub keep_folds: Option<HashMap<String, bool>>,
    /// Section indices to fetch next, drained by the tab.
    wanted: Vec<usize>,
    /// The user's choice (`t`): side by side. The tab carries it into
    /// the next review of the session.
    pub split: bool,
    /// Width of the diff column drawn last frame; split needs
    /// [`SPLIT_MIN_COLS`].
    pub diff_width: u16,
    /// Horizontal scroll of both split halves, in columns.
    pub hscroll: u16,
    /// Text columns of one split half drawn last frame.
    pub split_room: u16,
    /// PR reviews: comments waiting for `A` / `R` / `C` to go out as one
    /// review (`[draft]` on their rows). The tab keeps them per PR for
    /// the session.
    pub drafts: Vec<DraftComment>,
    /// `(section, side, 1-based line)` of every draft's last line, so a
    /// row looks its marker up without walking the drafts.
    draft_rows: HashSet<(usize, CSide, u32)>,
    /// Set when this review previews a PR to create: the title names it
    /// and `p` writes it.
    pub pr_create: Option<PrCreate>,
    /// The cursor's row in a section being re-diffed (a conflict
    /// resolve): put back when its diff lands.
    restore_cursor: Option<(usize, u32)>,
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
            list_hints: Vec::new(),
            cursor: (0, 0),
            scroll: (0, 0),
            viewport: 30,
            list_view: 30,
            pending: None,
            visual: None,
            visual_col: None,
            keys: ViewerKeys::default(),
            search: None,
            search_back: false,
            last_search: None,
            message: None,
            select_path,
            select_fallback: None,
            keep_folds: None,
            wanted: Vec::new(),
            split: false,
            diff_width: 0,
            hscroll: 0,
            split_room: 0,
            drafts: Vec::new(),
            draft_rows: HashSet::new(),
            pr_create: None,
            restore_cursor: None,
        }
    }

    /// The title's label: a conflicts review with its file count
    /// (`conflicts (2 files)`), else `label` (a PR to create, the target).
    pub fn title_label(&self) -> String {
        match self.target {
            ReviewTarget::Conflicts => {
                let n = self.doc.sections.len();
                format!("conflicts ({n} file{})", if n == 1 { "" } else { "s" })
            }
            _ => self.label(),
        }
    }

    /// The title label: `PR from <head> into <base> (N commits)` for a
    /// PR to create, else the target's.
    pub fn label(&self) -> String {
        match &self.pr_create {
            Some(p) => {
                let n = p.commits.len();
                format!(
                    "PR from {} into {} ({n} commit{})",
                    p.head_branch,
                    p.base_branch,
                    if n == 1 { "" } else { "s" }
                )
            }
            None => self.target.label(),
        }
    }

    /// `p` in a review that previews a PR to create.
    fn create_pr_key(&self, code: KeyCode) -> Option<Cmd> {
        (self.pr_create.is_some() && code == KeyCode::Char('p')).then_some(Cmd::CreatePr)
    }

    /// The PR a review of one was opened on.
    pub fn pr(&self) -> Option<&PrRef> {
        match &self.target {
            ReviewTarget::Range { pr: Some(p), .. } => Some(p),
            _ => None,
        }
    }

    /// The PR head commit comments are made against: the resolved head,
    /// else the PR's `headRefOid`.
    pub fn head_sha(&self) -> Option<String> {
        match &self.target {
            ReviewTarget::Range {
                head, pr: Some(p), ..
            } => Some(if head.is_empty() {
                p.head_oid.clone()
            } else {
                head.clone()
            }),
            _ => None,
        }
    }

    /// Replace the draft comments (and their row index).
    pub fn set_drafts(&mut self, drafts: Vec<DraftComment>) {
        self.drafts = drafts;
        self.index_drafts();
    }

    /// Add one draft comment.
    pub fn add_draft(&mut self, d: DraftComment) {
        self.drafts.push(d);
        self.index_drafts();
    }

    fn index_drafts(&mut self) {
        self.draft_rows.clear();
        for d in &self.drafts {
            if let Some(i) = self
                .doc
                .sections
                .iter()
                .position(|s| s.entry.path == d.anchor.path)
            {
                self.draft_rows.insert((i, d.anchor.side, d.anchor.line));
            }
        }
    }

    /// Whether row `kind` of section `sec` ends a draft comment.
    pub fn has_draft(&self, sec: usize, kind: RowKind) -> bool {
        if self.draft_rows.is_empty() {
            return false;
        }
        let hit =
            |side, n: Option<u32>| n.is_some_and(|n| self.draft_rows.contains(&(sec, side, n + 1)));
        match kind {
            RowKind::Line {
                tag: Tag::Del, old, ..
            } => hit(CSide::Left, old),
            RowKind::Line { new, .. } => hit(CSide::Right, new),
            RowKind::Pair { old, new, .. } => hit(CSide::Right, new) || hit(CSide::Left, old),
            _ => false,
        }
    }

    /// `c` / `s`: the comment for the cursor row or the `V` selection.
    fn comment(&mut self, suggestion: bool) -> Option<Cmd> {
        let (sec, local) = self.cursor;
        let (a, b) = match self.visual {
            Some((vs, vl)) if vs == sec => (vl.min(local), vl.max(local)),
            Some(_) => {
                self.message = Some("selection spans files - one file at a time".into());
                return None;
            }
            None => (local, local),
        };
        let s = &self.doc.sections[sec];
        let mut first: Option<(CSide, u32)> = None;
        let mut last: Option<(CSide, u32)> = None;
        let mut lines: Vec<String> = Vec::new();
        for l in a..=b {
            let kind = s.row(l);
            if let Some(at) = row_anchor(kind) {
                first.get_or_insert(at);
                last = Some(at);
            }
            if suggestion {
                let new = match kind {
                    RowKind::Line { tag: Tag::Del, .. } => None,
                    RowKind::Line { new, .. } | RowKind::Pair { new, .. } => new,
                    _ => None,
                };
                if let (Some(n), Some(d)) = (new, s.diff.as_ref()) {
                    lines.push(d.new.line(n).to_string());
                }
            }
        }
        let Some(last) = last else {
            self.message = Some("move to a diff line to comment on it".into());
            return None;
        };
        if suggestion && (last.0 == CSide::Left || lines.is_empty()) {
            self.message =
                Some("a suggestion replaces new-side lines - pick added or context lines".into());
            return None;
        }
        let start = first.filter(|f| *f != last);
        let anchor = Anchor {
            path: s.entry.path.clone(),
            side: last.0,
            line: last.1,
            start,
        };
        self.visual = None;
        self.visual_col = None;
        Some(Cmd::Comment {
            anchor,
            suggestion: suggestion.then_some(lines),
        })
    }

    /// `d` in a PR review: drop the draft comment(s) ending on this row.
    fn drop_draft(&mut self) {
        let (sec, local) = self.cursor;
        let Some(path) = self.doc.sections.get(sec).map(|s| s.entry.path.clone()) else {
            return;
        };
        let kind = self.doc.sections[sec].row(local);
        let at: Vec<(CSide, u32)> = match kind {
            RowKind::Pair { old, new, .. } => new
                .map(|n| (CSide::Right, n + 1))
                .into_iter()
                .chain(old.map(|o| (CSide::Left, o + 1)))
                .collect(),
            k => row_anchor(k).into_iter().collect(),
        };
        let before = self.drafts.len();
        self.drafts
            .retain(|d| !(d.anchor.path == path && at.contains(&(d.anchor.side, d.anchor.line))));
        let gone = before - self.drafts.len();
        self.index_drafts();
        self.message = Some(if gone == 0 {
            "no draft comment on this line".into()
        } else {
            format!("draft removed ({} pending)", self.drafts.len())
        });
    }

    /// `A` / `R` / `C` in a PR review.
    fn submit_key(&self, code: KeyCode) -> Option<Cmd> {
        self.pr()?;
        let ev = match code {
            KeyCode::Char('A') => ReviewEvent::Approve,
            KeyCode::Char('R') => ReviewEvent::RequestChanges,
            KeyCode::Char('C') => ReviewEvent::Comment,
            _ => return None,
        };
        Some(Cmd::Submit(ev))
    }

    /// Whether split layout is in effect: chosen, and the diff column is
    /// wide enough for it.
    pub fn split_active(&self) -> bool {
        self.split && self.diff_width >= SPLIT_MIN_COLS
    }

    /// Footer label for the layout: `unified`, `split`, or `split (needs
    /// 120 cols)` while the column is too narrow.
    pub fn layout_label(&self) -> String {
        match (self.split, self.split_active()) {
            (false, _) => "unified".into(),
            (true, true) => "split".into(),
            (true, false) => format!("split (needs {SPLIT_MIN_COLS} cols)"),
        }
    }

    /// Bring the document's layout in line with [`Self::split_active`],
    /// keeping the cursor, the top row and a `V` anchor on the same
    /// logical rows. Cheap when nothing changes; `render` calls it after
    /// recording the column width.
    pub fn sync_layout(&mut self) {
        let want = self.split_active();
        if self.doc.split() == want {
            return;
        }
        let kind = |d: &Document, (s, l): (usize, u32)| d.sections.get(s).map(|x| x.row(l));
        let (c, t, v) = (
            kind(&self.doc, self.cursor),
            kind(&self.doc, self.scroll),
            self.visual.and_then(|a| kind(&self.doc, a).map(|k| (a, k))),
        );
        self.doc.set_split(want);
        let remap = |d: &Document, (s, l): (usize, u32), k: Option<RowKind>| {
            let l = k.and_then(|k| d.sections[s].local_of(k)).unwrap_or(l);
            (s, l)
        };
        if !self.doc.sections.is_empty() {
            self.cursor = remap(&self.doc, self.cursor, c);
            self.scroll = remap(&self.doc, self.scroll, t);
            if let Some((a, k)) = v {
                self.visual = Some(remap(&self.doc, a, Some(k)));
            }
        }
        self.clamp_anchors();
        self.ensure_visible();
    }

    /// `t`: toggle unified / split.
    fn toggle_split(&mut self) {
        self.split = !self.split;
        self.hscroll = 0;
        self.sync_layout();
        if self.split && self.diff_width > 0 && !self.split_active() {
            self.message = Some(format!(
                "split needs a {SPLIT_MIN_COLS}-column diff pane - showing unified"
            ));
        }
    }

    /// `l` in split layout: scroll both halves right, up to the longest
    /// line on screen.
    fn scroll_right(&mut self) {
        let top = self.scroll_g();
        let mut longest = 0usize;
        for r in self.doc.rows(top, self.viewport as usize) {
            let Some(d) = self.doc.sections[r.sec].diff.as_ref() else {
                continue;
            };
            let (old, new) = match r.kind {
                RowKind::Line { old, new, .. } | RowKind::Pair { old, new, .. } => (old, new),
                _ => continue,
            };
            for w in [
                old.map(|o| render::display_width(d.old.line(o))),
                new.map(|n| render::display_width(d.new.line(n))),
            ]
            .into_iter()
            .flatten()
            {
                longest = longest.max(w);
            }
        }
        let max = longest.saturating_sub(self.split_room as usize) as u16;
        self.hscroll = (self.hscroll + HSCROLL_STEP).min(max);
    }

    /// Every file's fold state by path (`true` = collapsed): what a
    /// reload keeps ([`ReviewUi::keep_folds`]).
    pub fn fold_state(&self) -> HashMap<String, bool> {
        self.doc
            .sections
            .iter()
            .map(|s| (s.entry.path.clone(), s.collapsed))
            .collect()
    }

    /// Install the file list. Every file starts collapsed but the
    /// selected one (a reload keeps the fold state of the files still
    /// listed). Queues the selected file and its neighbours (one before,
    /// two after) for diffing.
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
        let paths: Vec<&str> = self
            .doc
            .sections
            .iter()
            .map(|s| s.entry.path.as_str())
            .collect();
        self.list_hints = render::name_hints(&paths);
        let last = self.doc.sections.len().saturating_sub(1);
        let fallback = self.select_fallback.take().map_or(0, |i| i.min(last));
        let sel = self
            .select_path
            .take()
            .and_then(|p| self.doc.sections.iter().position(|s| s.entry.path == p))
            .unwrap_or(fallback);
        // Only the file the list starts on is open; the others are their
        // headers until a jump opens them. A reload keeps what it can.
        let keep = self.keep_folds.take();
        for (i, s) in self.doc.sections.iter_mut().enumerate() {
            s.collapsed = match keep.as_ref().and_then(|k| k.get(&s.entry.path)) {
                Some(&c) => c,
                None => i != sel,
            };
            s.relayout();
        }
        self.doc.set_split(self.split_active());
        self.index_drafts();
        self.phase = Phase::Ready;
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
        if let Some((sec, local)) = self.restore_cursor
            && self.doc.sections.get(sec).is_some_and(|s| s.diff.is_some())
        {
            self.restore_cursor = None;
            if self.cursor.0 == sec {
                self.cursor.1 = local;
            }
        }
        self.clamp_anchors();
        self.evict();
        self.queue_visible();
        need_hl
    }

    /// Replace one file's entry after a stage / unstage and refetch it.
    pub fn refresh_entry(&mut self, file: usize, entry: Option<FileEntry>) {
        if self.target == ReviewTarget::Conflicts && self.cursor.0 == file {
            self.restore_cursor = Some(self.cursor);
        }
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
            // A collapsed file is its header (numstat counts, no diff):
            // it is fetched when it opens.
            let s = &self.doc.sections[sec];
            if !s.collapsed && s.wants_diff() && !self.wanted.contains(&sec) {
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
        self.pending.or(self.keys.pending())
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
            // Split pair: the new side when it has one.
            RowKind::Pair { old, new, .. } => {
                let d = s.diff.as_ref()?;
                Some(match (new, old) {
                    (Some(n), _) => d.new.line(n).to_string(),
                    (None, Some(o)) => d.old.line(o).to_string(),
                    (None, None) => return None,
                })
            }
            _ => None,
        }
    }

    /// Whether row `g` matches the search: a split pair matches on
    /// either side.
    fn row_matches(&self, g: u32, hit: &dyn Fn(&str) -> bool) -> bool {
        if let Some(r) = self.doc.row(g)
            && let RowKind::Pair { old, new, .. } = r.kind
        {
            let Some(d) = self.doc.sections[r.sec].diff.as_ref() else {
                return false;
            };
            return old.is_some_and(|o| hit(d.old.line(o)))
                || new.is_some_and(|n| hit(d.new.line(n)));
        }
        self.row_text(g).is_some_and(|t| hit(&t))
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
            if self.row_matches(g, &hit) {
                self.set_cursor_g(g);
                self.message = None;
                return;
            }
        }
        self.message = Some(format!("not found: {q}"));
    }

    /// Open file `i` when it is collapsed (a jump lands on it); the file
    /// left behind stays as it is.
    fn expand(&mut self, i: usize) {
        if self.doc.sections.get(i).is_some_and(|s| s.collapsed) {
            self.set_collapsed(Some(i), Some(false));
        }
    }

    fn jump_file(&mut self, delta: i32) {
        let n = self.doc.sections.len();
        if n == 0 {
            return;
        }
        let cur = self.cursor.0 as i32;
        let target = (cur + delta).clamp(0, n as i32 - 1) as usize;
        self.expand(target);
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
        // A row without a new-side line (a removal, in either layout)
        // opens where its run sits in the new file: the Editor shows the
        // new side, so an old-side number would point at the wrong line.
        let line0 = match r.kind {
            RowKind::Line { new: Some(n), .. } | RowKind::Pair { new: Some(n), .. } => n,
            RowKind::Line { run, .. } | RowKind::Pair { run, .. } | RowKind::Fold { run, .. } => {
                run_new(run)
            }
            _ => s
                .shape
                .as_ref()
                .and_then(|sh| sh.hunks.first())
                .map_or(0, |h| h.new_start),
        };
        // A conflicted file: the theirs line where it sits in the
        // work-tree file, markers and all.
        let line0 = match s.shape.as_ref().and_then(|sh| sh.conflict.as_ref()) {
            Some(c) => c.worktree_line(line0),
            None => line0,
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
        let (sec, patch, what) = self.selected_patch(reverse)?;
        self.message = Some(format!(
            "{} {what}...",
            if reverse { "unstaging" } else { "staging" }
        ));
        Some(Cmd::Stage {
            file: sec,
            patch,
            reverse,
        })
    }

    /// `d`: discard the hunk under the cursor, or the `V` lines, from
    /// the work tree. Only in the unstaged work-tree review; the patch
    /// is built against the work-tree side (reverse mode) so it applies
    /// with `git apply --reverse`, leaving the index alone.
    fn discard(&mut self) -> Option<Cmd> {
        if self.target.worktree_staged() != Some(false) {
            self.message = Some("discard works in the unstaged work-tree review".into());
            return None;
        }
        let untracked = self
            .doc
            .sections
            .get(self.cursor.0)
            .is_some_and(|s| s.entry.status == '?');
        if untracked {
            self.message = Some("untracked file - delete it with `d` in Status".into());
            return None;
        }
        let (sec, patch, what) = self.selected_patch(true)?;
        Some(Cmd::Discard {
            file: sec,
            patch,
            what,
        })
    }

    /// The patch for the hunk under the cursor, or the `V` selection
    /// inside one hunk: `(section, patch, "hunk" | "N line(s)")`.
    /// Clears the selection; sets `message` and returns `None` when
    /// there is nothing to act on.
    fn selected_patch(&mut self, reverse: bool) -> Option<(usize, String, String)> {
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
                    let picks: Vec<(usize, Tag, u32)> = match row {
                        RowKind::Line { tag, run, k, .. } if tag != Tag::Ctx => {
                            vec![(run, tag, k)]
                        }
                        // A split pair selects both of its sides.
                        RowKind::Pair { run, k, old, new } => old
                            .map(|_| (run, Tag::Del, k))
                            .into_iter()
                            .chain(new.map(|_| (run, Tag::Add, k)))
                            .collect(),
                        _ => Vec::new(),
                    };
                    if !picks.is_empty() {
                        let h = s.hunk_of(&row);
                        if hunk.is_some() && hunk != h {
                            self.message =
                                Some("selection spans hunks - one hunk at a time".into());
                            return None;
                        }
                        hunk = h;
                        sel.extend(picks);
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
                Some((sec, p, what))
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
                self.expand(i);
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

    /// A terminal paste: its first line extends the `/` search prompt.
    pub fn paste(&mut self, text: &str) {
        if let Some(q) = self.search.as_mut() {
            q.push_str(&kludge_tab_api::paste_line(text));
        }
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
                        self.search_from(&q, !self.search_back);
                        self.last_search = Some((q, self.search_back));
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
        // The conflicts review: the `r` chord and `s` from either column;
        // the staging keys don't apply.
        if self.target == ReviewTarget::Conflicts {
            if self.pending == Some('r') {
                self.pending = None;
                return self.resolve_chord(key.code).into_iter().collect();
            }
            if self.pending.is_none() && !self.keys.is_pending() {
                match key.code {
                    KeyCode::Char('r') => {
                        self.pending = Some('r');
                        return Vec::new();
                    }
                    KeyCode::Char('s') => return self.mark_resolved().into_iter().collect(),
                    KeyCode::Char('u' | '+' | 'U' | 'd') => {
                        self.message = Some(CONFLICT_KEYS_ONLY.into());
                        return Vec::new();
                    }
                    _ => {}
                }
            }
        }
        // `+` / `U` from either column, an emptied review included; not
        // as the second key of a chord or a count.
        if self.pending.is_none() && !self.keys.is_pending() {
            match key.code {
                KeyCode::Char('+') => return self.stage_all(false).into_iter().collect(),
                KeyCode::Char('U') => return self.stage_all(true).into_iter().collect(),
                _ => {}
            }
        }
        match self.focus {
            Focus::List => self.list_key(key.code),
            Focus::Diff => self.diff_key(key),
        }
    }

    /// The section the resolve keys act on: the list's file, or the
    /// cursor's.
    fn resolve_section(&self) -> usize {
        match self.focus {
            Focus::List => self.list_cursor,
            Focus::Diff => self.cursor.0,
        }
    }

    /// The second key of `r` in the conflicts review.
    fn resolve_chord(&mut self, code: KeyCode) -> Option<Cmd> {
        use crate::conflict::Pick;
        let pick = match code {
            KeyCode::Char('o') => Pick::Ours,
            KeyCode::Char('t') => Pick::Theirs,
            KeyCode::Char('b') => Pick::Both,
            KeyCode::Char('u') => {
                let file = self.resolve_section();
                let path = self.doc.sections.get(file)?.entry.path.clone();
                self.message = Some(format!("{path}: restoring the conflict markers..."));
                return Some(Cmd::Unresolve { file, path });
            }
            _ => return None,
        };
        let (file, blocks) = match self.focus {
            Focus::List => (self.list_cursor, None),
            Focus::Diff => self.blocks_at_cursor()?,
        };
        let s = self.doc.sections.get(file)?;
        let path = s.entry.path.clone();
        let info = s.shape.as_ref().and_then(|sh| sh.conflict.clone());
        if info.as_ref().is_some_and(|c| c.spans.is_empty()) {
            self.message = Some(format!("no conflicts left in {path} - s marks it resolved"));
            return None;
        }
        self.visual = None;
        self.visual_col = None;
        self.message = Some(format!("{path}: resolving ({})...", pick.label()));
        Some(Cmd::Resolve {
            file,
            path,
            blocks,
            pick,
            expect: info.map(|c| c.spans.len()),
        })
    }

    /// The conflict blocks the cursor row's hunk covers: a changed row's
    /// run, a context row's whole hunk. A header, fold or note row (or a
    /// diff not loaded yet) means the whole file (`None`).
    fn blocks_at_cursor(&mut self) -> Option<(usize, Option<Vec<usize>>)> {
        let (sec, local) = self.cursor;
        let s = self.doc.sections.get(sec)?;
        let row = s.row(local);
        let (Some(sh), Some(info)) = (
            s.shape.as_ref(),
            s.shape.as_ref().and_then(|sh| sh.conflict.as_ref()),
        ) else {
            return Some((sec, None));
        };
        let runs: Vec<usize> = match row {
            RowKind::Line { tag: Tag::Ctx, .. } => s
                .hunk_of(&row)
                .map(|h| (sh.hunks[h].first_run..=sh.hunks[h].last_run).collect())
                .unwrap_or_default(),
            RowKind::Line { run, .. } | RowKind::Pair { run, .. } => vec![run],
            _ => return Some((sec, None)),
        };
        let mut blocks: Vec<usize> = Vec::new();
        for r in runs {
            if let Run::Change {
                old,
                old_len,
                new,
                new_len,
            } = sh.runs[r]
            {
                for b in info.blocks_in((old, old_len), (new, new_len)) {
                    if !blocks.contains(&b) {
                        blocks.push(b);
                    }
                }
            }
        }
        if blocks.is_empty() {
            self.message = Some(
                "no conflict here - J / K to a hunk, or r on the header for the whole file".into(),
            );
            return None;
        }
        blocks.sort_unstable();
        Some((sec, Some(blocks)))
    }

    /// `s` in the conflicts review: mark the file resolved, once no
    /// block is left in it.
    fn mark_resolved(&mut self) -> Option<Cmd> {
        let s = self.doc.sections.get(self.resolve_section())?;
        let path = s.entry.path.clone();
        let left = s
            .shape
            .as_ref()
            .and_then(|sh| sh.conflict.as_ref())
            .map_or(0, |c| c.spans.len());
        if left > 0 {
            self.message = Some(format!(
                "{left} conflict{} left in {path}",
                if left == 1 { "" } else { "s" }
            ));
            return None;
        }
        self.message = Some(format!("marking {path} resolved..."));
        Some(Cmd::MarkResolved { path })
    }

    fn list_key(&mut self, code: KeyCode) -> Vec<Cmd> {
        let n = self.doc.sections.len();
        if let Some(cmd) = self.submit_key(code).or_else(|| self.create_pr_key(code)) {
            return vec![cmd];
        }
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
                self.expand(self.list_cursor);
                let g = self.doc.start_of(self.list_cursor);
                self.set_cursor_g(g);
                self.set_scroll_g(g);
                self.queue_visible();
            }
            KeyCode::Char('v' | 'm') if n > 0 => {
                let p = self.doc.sections[self.list_cursor].entry.path.clone();
                if !self.viewed.remove(&p) {
                    self.viewed.insert(p);
                }
                return vec![Cmd::SaveViewed];
            }
            KeyCode::Char('c') if n > 0 => self.set_collapsed(Some(self.list_cursor), None),
            KeyCode::Char('t') => self.toggle_split(),
            KeyCode::Char(c @ ('s' | 'u')) => {
                return self.stage_file(c == 'u').into_iter().collect();
            }
            _ => {}
        }
        Vec::new()
    }

    /// Whether whole-file / everything staging applies: a work-tree
    /// review. Otherwise says so and answers false.
    fn can_stage_files(&mut self) -> bool {
        if self.target.worktree_staged().is_some() {
            return true;
        }
        self.message =
            Some("staging works on work-tree reviews only (Enter on a Status file)".into());
        false
    }

    /// `s` / `u` in the file list: the whole file under the list cursor.
    fn stage_file(&mut self, unstage: bool) -> Option<Cmd> {
        if !self.can_stage_files() {
            return None;
        }
        let entry = &self.doc.sections.get(self.list_cursor)?.entry;
        let mut paths = vec![entry.path.clone()];
        paths.extend(entry.old_path.clone());
        self.message = Some(format!(
            "{} {}...",
            if unstage { "unstaging" } else { "staging" },
            entry.path
        ));
        Some(Cmd::StageFile { paths, unstage })
    }

    /// `+` / `U`, from either column: stage / unstage everything.
    fn stage_all(&mut self, unstage: bool) -> Option<Cmd> {
        if !self.can_stage_files() {
            return None;
        }
        self.message = Some(
            if unstage {
                "unstaging all..."
            } else {
                "staging all..."
            }
            .into(),
        );
        Some(Cmd::StageAll { unstage })
    }

    /// The selection as viewer positions (rows are global), with its kind.
    fn selection(&self) -> Option<(Pos, Pos, SelKind)> {
        let (s, l) = self.visual?;
        let a = Pos::new(
            (self.doc.start_of(s) + l) as usize,
            self.visual_col.unwrap_or(0),
        );
        let c = Pos::new(self.cursor_g() as usize, self.keys.col);
        let (lo, hi) = if a <= c { (a, c) } else { (c, a) };
        let kind = if self.visual_col.is_some() {
            SelKind::Char
        } else {
            SelKind::Line
        };
        Some((lo, hi, kind))
    }

    /// The `v` selection's character range on global row `g`, if any
    /// (the renderer highlights it).
    pub fn char_selection_on(&self, g: u32) -> Option<(usize, usize)> {
        let (lo, hi, kind) = self.selection()?;
        let g = g as usize;
        if kind != SelKind::Char || g < lo.row || g > hi.row {
            return None;
        }
        let from = if g == lo.row { lo.col } else { 0 };
        let to = if g == hi.row {
            hi.col.saturating_add(1)
        } else {
            usize::MAX
        };
        Some((from, to))
    }

    /// The diff pane's keys: the review's own first (`q`, `R`, `J` /
    /// `K`, `]f` / `[f`, `t`, `m`, `o`, `s` / `u` / `d`, `x` / `X`, `v` /
    /// `V`, `h` / `l`), then the read-only vim vocabulary over the rows
    /// (`kludge_buffer::viewer`: motions, counts, `gg` / `G`, `yy`, `Y`,
    /// `/` `?` `n` `N`, `z` folds).
    fn diff_key(&mut self, key: &KeyEvent) -> Vec<Cmd> {
        let code = key.code;
        if self.doc.sections.is_empty() {
            return match code {
                KeyCode::Char('q') | KeyCode::Esc => vec![Cmd::Close],
                KeyCode::Char('R') => vec![Cmd::Reload],
                _ => self.create_pr_key(code).into_iter().collect(),
            };
        }
        if let Some(p) = self.pending.take() {
            match (p, code) {
                (']', KeyCode::Char('f')) => self.jump_file(1),
                ('[', KeyCode::Char('f')) => self.jump_file(-1),
                _ => {}
            }
            return Vec::new();
        }
        if !self.keys.is_pending() {
            if let Some(cmd) = self.submit_key(code).or_else(|| self.create_pr_key(code)) {
                return vec![cmd];
            }
            if self.pr().is_some() {
                match code {
                    KeyCode::Char(c @ ('c' | 's')) => {
                        return self.comment(c == 's').into_iter().collect();
                    }
                    KeyCode::Char('d') => {
                        self.drop_draft();
                        return Vec::new();
                    }
                    _ => {}
                }
            }
            match code {
                KeyCode::Char('q') => return vec![Cmd::Close],
                KeyCode::Esc => {
                    if self.visual.take().is_none() {
                        return vec![Cmd::Close];
                    }
                    self.visual_col = None;
                    return Vec::new();
                }
                KeyCode::Char('R') => return vec![Cmd::Reload],
                KeyCode::Home => {
                    self.set_cursor_g(0);
                    return Vec::new();
                }
                KeyCode::End => {
                    let total = self.doc.total();
                    self.set_cursor_g(total.saturating_sub(1));
                    return Vec::new();
                }
                KeyCode::Char('J') => {
                    self.jump_hunk(true);
                    return Vec::new();
                }
                KeyCode::Char('K') => {
                    self.jump_hunk(false);
                    return Vec::new();
                }
                KeyCode::Char(c @ (']' | '[')) => {
                    self.pending = Some(c);
                    return Vec::new();
                }
                // Split layout: `h` / `l` scroll both halves; `h` at the
                // left edge still goes to the file list.
                KeyCode::Char('h') | KeyCode::Left if self.doc.split() && self.hscroll > 0 => {
                    self.hscroll = self.hscroll.saturating_sub(HSCROLL_STEP);
                    return Vec::new();
                }
                KeyCode::Char('l') | KeyCode::Right if self.doc.split() => {
                    self.scroll_right();
                    return Vec::new();
                }
                // Unified: `h` is a motion; at column 0 it goes to the list.
                KeyCode::Char('h') | KeyCode::Left
                    if self.doc.split() || (self.keys.col == 0 && self.visual.is_none()) =>
                {
                    self.focus = Focus::List;
                    self.list_cursor = self.cursor.0;
                    return Vec::new();
                }
                KeyCode::Char('t') => {
                    self.toggle_split();
                    return Vec::new();
                }
                KeyCode::Char('m') => return self.mark_viewed_and_advance(),
                KeyCode::Char(k @ ('v' | 'V')) => {
                    let char_kind = k == 'v';
                    let same = self.visual.is_some() && self.visual_col.is_some() == char_kind;
                    if same {
                        self.visual = None;
                        self.visual_col = None;
                    } else {
                        if self.visual.is_none() {
                            self.visual = Some(self.cursor);
                        }
                        self.visual_col = char_kind.then_some(self.keys.col);
                    }
                    return Vec::new();
                }
                KeyCode::Char('y') if self.visual.is_some() => {
                    let Some((a, b, kind)) = self.selection() else {
                        return Vec::new();
                    };
                    self.visual = None;
                    self.visual_col = None;
                    let (text, _) = kludge_buffer::viewer::span_text(self, a, b, kind);
                    // The cursor goes to the start, as in vim.
                    self.set_cursor_g(a.row as u32);
                    if kind == SelKind::Char {
                        self.keys.col = a.col;
                    }
                    return vec![Cmd::Yank(text)];
                }
                KeyCode::Char('o') => {
                    match self.open_line() {
                        Some(Ok((path, line))) => return vec![Cmd::Open { path, line }],
                        Some(Err(e)) => self.message = Some(e),
                        None => {}
                    }
                    return Vec::new();
                }
                KeyCode::Char('s') => return self.stage(false).into_iter().collect(),
                KeyCode::Char('u') => return self.stage(true).into_iter().collect(),
                KeyCode::Char('d') => return self.discard().into_iter().collect(),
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
                    return Vec::new();
                }
                KeyCode::Char('X') => {
                    let sec = self.cursor.0;
                    self.doc.sections[sec].expand_all();
                    self.doc.reindex();
                    self.clamp_anchors();
                    self.ensure_visible();
                    return Vec::new();
                }
                _ => {}
            }
        }
        let page = self.viewport.saturating_sub(1).max(1) as usize;
        let mut keys = std::mem::take(&mut self.keys);
        let mut row = self.cursor_g() as usize;
        let act = keys.key(key, &mut row, self, page);
        self.keys = keys;
        if row != self.cursor_g() as usize {
            self.set_cursor_g(row as u32);
        }
        match act {
            ViewerAct::Pass | ViewerAct::Moved => {}
            ViewerAct::Yank { text, .. } => return vec![Cmd::Yank(text)],
            ViewerAct::YankAll => {
                let total = self.doc.total() as usize;
                let (text, _) = kludge_buffer::viewer::span_text(
                    self,
                    Pos::new(0, 0),
                    Pos::new(total.saturating_sub(1), 0),
                    SelKind::Line,
                );
                return vec![Cmd::Yank(text)];
            }
            ViewerAct::Search { back } => {
                self.search = Some(String::new());
                self.search_back = back;
            }
            ViewerAct::Next { back } => {
                if let Some((q, was_back)) = self.last_search.clone() {
                    self.search_from(&q, was_back == back);
                }
            }
            ViewerAct::Chord('z', c) => match c {
                'c' => self.set_collapsed(Some(self.cursor.0), Some(true)),
                'o' => self.set_collapsed(Some(self.cursor.0), Some(false)),
                'a' => self.set_collapsed(Some(self.cursor.0), None),
                'M' => self.set_collapsed(None, Some(true)),
                'R' => self.set_collapsed(None, Some(false)),
                'z' => {
                    let g = self.cursor_g();
                    let half = (self.viewport as u32 / 2).max(1);
                    self.set_scroll_g(g.saturating_sub(half));
                }
                _ => {}
            },
            ViewerAct::Chord(..) => {}
        }
        Vec::new()
    }
}

/// The comment position of a diff row: removals on the old side, the
/// rest (a split pair: its new line when it has one) on the new side;
/// 1-based. Headers, folds and notes have none.
pub fn row_anchor(kind: RowKind) -> Option<(CSide, u32)> {
    match kind {
        RowKind::Line {
            tag: Tag::Del,
            old: Some(o),
            ..
        } => Some((CSide::Left, o + 1)),
        RowKind::Line { new: Some(n), .. } | RowKind::Pair { new: Some(n), .. } => {
            Some((CSide::Right, n + 1))
        }
        RowKind::Pair { old: Some(o), .. } => Some((CSide::Left, o + 1)),
        _ => None,
    }
}

/// The review's rows as the viewer walks them: one row per drawn row
/// (headers, folds and notes are empty text), a row's text the code
/// line it shows (a split pair: its new side).
impl ViewLines for ReviewUi {
    fn line_count(&self) -> usize {
        (self.doc.total() as usize).max(1)
    }
    fn line_text(&self, row: usize) -> std::borrow::Cow<'_, str> {
        std::borrow::Cow::Owned(self.row_text(row as u32).unwrap_or_default())
    }
}

/// What the conflicts review says to the staging / discard keys.
const CONFLICT_KEYS_ONLY: &str = "conflicts: r o / r t / r b resolve as ours / theirs / both, r u undoes, s marks the file resolved";

/// Key reference for the review view (help modal + hints). No Ctrl / Alt.
pub const KEYS: &[(&str, &str)] = &[
    ("j / k", "Move one row (file list or diff)"),
    (
        "h j k l w b e W B E 0 ^ $ { } %",
        "vim motions over the diff (read-only, a column cursor; counts: 3j)",
    ),
    (
        "J / K",
        "Next / previous hunk (collapsed files are skipped)",
    ),
    (
        "] f / [ f",
        "Next / previous file, expanded (the file list follows)",
    ),
    (
        "gg / G, PgUp / PgDn, zz",
        "Top / bottom, page up / down, centre",
    ),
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
    (
        "/ or ? then n / N",
        "Search the diff forward / back; next / previous match",
    ),
    (
        "m",
        "Mark the file viewed and jump to the next unviewed one, expanded (v / m toggle it in the list)",
    ),
    ("o", "Open the file in the Editor at this line"),
    (
        "v / V, y, yy, Y",
        "Select characters / rows and yank them; yank the line; yank the whole review",
    ),
    (
        "s / u",
        "Stage / unstage the hunk (work-tree reviews; `u` in the staged review)",
    ),
    (
        "s / u (list)",
        "Stage / unstage the whole file under the cursor (work-tree reviews; git add / git restore --staged)",
    ),
    (
        "+ / U",
        "Stage all / unstage all (git add -A / git restore --staged .; work-tree reviews, list or diff)",
    ),
    (
        "V (or v) then s / u",
        "Stage / unstage just the selected lines",
    ),
    (
        "d, V then d",
        "Discard the hunk / the selected lines from the work tree (unstaged review; y/N confirm; the index is untouched)",
    ),
    (
        "h (column 0) / l, Enter",
        "File list / diff; Enter or l on a file jumps to it and expands it",
    ),
    ("c (list)", "Collapse / expand that file"),
    (
        "t",
        "Toggle unified / side-by-side (split needs a 120-column diff pane; remembered this session)",
    ),
    (
        "h / l (split)",
        "Scroll both halves left / right; `h` at the left edge goes to the file list",
    ),
    (
        "R",
        "Re-list and re-diff, each file keeping its fold state (a PR review: request changes)",
    ),
    (
        "c / s (PR)",
        "New inline comment / suggestion on this line or the V selection (a draft until A / R / C; `send: now` posts it alone)",
    ),
    ("d (PR)", "Drop the draft comment on this line"),
    (
        "A / R / C (PR)",
        "Submit the review: approve / request changes / comment (the drafts go with it)",
    ),
    (
        "p (new PR)",
        "Write the PR this review previews (n in the PR popup / PRs pane): title / body editor, then gh pr create (its URL copied)",
    ),
    (
        "r o / r t / r b (conflicts)",
        "Resolve the conflict block(s) of the hunk under the cursor as ours / theirs / both (from the list, a header or a fold: the whole file); rewrites the work-tree file, stages nothing",
    ),
    (
        "r u (conflicts)",
        "Undo: put the file's conflict markers back (git checkout -m)",
    ),
    (
        "s (conflicts)",
        "Mark the file resolved (git add) once no block is left - it leaves the list; the last one closes the review",
    ),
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

    /// Plan test 7: the review diff is a read-only vim viewer - `V j y`
    /// yanks two rows, `v e y` a word, `Y` everything, `i` does nothing,
    /// `/` and `?` search, motions move a column cursor, counts work.
    #[test]
    fn the_review_diff_is_a_vim_viewer() {
        let mut ui = ready();
        // Every file open (`zR`): the search crosses them.
        ui.handle_key(&key('z'));
        ui.handle_key(&key('R'));
        let row = |ui: &ReviewUi| ui.row_text(ui.cursor_g()).unwrap_or_default();
        // `/changed`: the first change, `?` back from the second.
        for c in "/changed".chars() {
            ui.handle_key(&key(c));
        }
        ui.handle_key(&KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(row(&ui), "changed 20", "the added side of the change");
        ui.handle_key(&key('k'));
        assert_eq!(row(&ui), "line 20", "the removed side above it");
        let g = ui.cursor_g();
        // `V j y`: the removal and its addition.
        let cmds: Vec<Cmd> = "Vjy".chars().flat_map(|c| ui.handle_key(&key(c))).collect();
        assert_eq!(cmds, vec![Cmd::Yank("line 20\nchanged 20".into())]);
        // `i` does nothing.
        assert!(ui.handle_key(&key('i')).is_empty());
        assert_eq!(ui.cursor_g(), g);
        // `j` onto `changed 20`, `w` to `20`, `v e y` copies it.
        ui.handle_key(&key('j'));
        ui.handle_key(&key('w'));
        assert_eq!(ui.keys.col, 8);
        let cmds: Vec<Cmd> = "vey".chars().flat_map(|c| ui.handle_key(&key(c))).collect();
        assert_eq!(cmds, vec![Cmd::Yank("20".into())]);
        // `yy` the line; `3j` moves three rows; `gg` the top.
        let cmds: Vec<Cmd> = "0yy".chars().flat_map(|c| ui.handle_key(&key(c))).collect();
        assert_eq!(cmds, vec![Cmd::Yank("changed 20".into())]);
        let before = ui.cursor_g();
        "3j".chars().for_each(|c| {
            ui.handle_key(&key(c));
        });
        assert_eq!(ui.cursor_g(), before + 3);
        "gg".chars().for_each(|c| {
            ui.handle_key(&key(c));
        });
        assert_eq!(ui.cursor_g(), 0);
        for c in "?changed 80".chars() {
            ui.handle_key(&key(c));
        }
        ui.handle_key(&KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(row(&ui), "changed 80", "? wraps back from the top");
        assert_eq!(ui.current_section(), 2, "to the last file");
        match ui.handle_key(&key('Y')).as_slice() {
            [Cmd::Yank(t)] => assert!(t.contains("changed 80") && t.contains("a.rs")),
            other => panic!("{other:?}"),
        }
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
        ui.handle_key(&key('z'));
        ui.handle_key(&key('R'));
        ui.viewport = 10;
        let b = ui.doc.start_of(1);
        ui.set_cursor_g(b + 15);
        assert_eq!(ui.sticky_section(), Some(1));
        ui.set_cursor_g(0);
        assert_eq!(ui.sticky_section(), Some(0));
    }

    fn collapsed(ui: &ReviewUi) -> Vec<bool> {
        ui.doc.sections.iter().map(|s| s.collapsed).collect()
    }

    /// The review opens on one file: the selected one expanded, the
    /// others their `[+]` headers - in the doc and on screen (no row of
    /// file 2 between its header and file 3's). Opened on a file (a
    /// Status `Enter`), that file is the open one.
    #[test]
    fn the_review_opens_with_only_the_selected_file_expanded() {
        let mut ui = ready();
        assert_eq!(collapsed(&ui), [false, true, true]);
        let a = ui.doc.sections[0].rows();
        assert!(a > 1, "file 1's header and rows");
        assert_eq!(ui.doc.sections[1].rows(), 1);
        assert_eq!(ui.doc.sections[2].rows(), 1);
        assert_eq!(ui.doc.total(), a + 2);
        assert!(matches!(
            ui.doc.row(ui.doc.start_of(1)).map(|r| r.kind),
            Some(RowKind::Header)
        ));

        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
        term.draw(|f| render::render(&mut ui, f, f.area())).unwrap();
        let buf = term.backend().buffer().clone();
        let rows: Vec<String> = (0..buf.area.height)
            .map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect())
            .collect();
        let at = |needle: &str| {
            rows.iter()
                .position(|r| r.contains(needle))
                .unwrap_or_else(|| panic!("no {needle}:\n{}", rows.join("\n")))
        };
        let (ya, yb, yc) = (at("[-] a.rs"), at("[+] b.rs"), at("[+] c.rs"));
        assert!(yb > ya + 1, "file 1's rows under its header");
        assert_eq!(yc, yb + 1, "no row of file 2:\n{}", rows.join("\n"));
        assert!(rows[ya + 1..yb].iter().any(|r| r.contains("changed 20")));

        let mut ui = ReviewUi::new(
            ReviewTarget::Worktree { staged: false },
            1,
            Some("b.rs".into()),
        );
        ui.apply_listing(Listing {
            files: vec![entry("a.rs"), entry("b.rs"), entry("c.rs")],
            viewed: None,
            range: None,
        });
        assert_eq!(collapsed(&ui), [true, false, true]);
        assert_eq!((ui.current_section(), ui.list_cursor), (1, 1));
    }

    /// `Enter` on the list, `]f` and `m` open the file they land on; the
    /// one left behind stays open; `J` still skips collapsed files.
    #[test]
    fn jumping_to_a_file_expands_it() {
        let mut ui = ready();
        ui.handle_key(&key('h'));
        assert_eq!(ui.focus, Focus::List);
        ui.handle_key(&key('j'));
        ui.handle_key(&KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(ui.current_section(), 1);
        assert_eq!(collapsed(&ui), [false, false, true], "file 1 stays open");
        ui.handle_key(&key(']'));
        ui.handle_key(&key('f'));
        assert_eq!((ui.current_section(), ui.list_cursor), (2, 2));
        assert_eq!(collapsed(&ui), [false, false, false]);
        // All collapsed, then `m`: the next unviewed file (wrapping to
        // the first) opens.
        ui.handle_key(&key('z'));
        ui.handle_key(&key('M'));
        assert_eq!(collapsed(&ui), [true, true, true]);
        assert_eq!(ui.handle_key(&key('m')), vec![Cmd::SaveViewed]);
        assert_eq!(ui.current_section(), 0);
        assert_eq!(collapsed(&ui), [false, true, true]);
        // `J` walks file 1's hunks and stops: the rest are collapsed.
        for _ in 0..6 {
            ui.handle_key(&key('J'));
        }
        assert_eq!(ui.current_section(), 0, "collapsed files are skipped");
    }

    /// `zR` still opens every file; `zM` closes them.
    #[test]
    fn zr_still_expands_all() {
        let mut ui = ready();
        ui.handle_key(&key('z'));
        ui.handle_key(&key('R'));
        assert_eq!(collapsed(&ui), [false, false, false]);
        assert!(ui.doc.sections.iter().all(|s| s.rows() > 1));
        ui.handle_key(&key('z'));
        ui.handle_key(&key('M'));
        assert!(ui.doc.sections.iter().all(|s| s.rows() == 1));
    }

    /// A reload (`R`) keeps each listed file's fold state by path; a new
    /// file starts collapsed.
    #[test]
    fn a_reload_keeps_the_fold_state_by_path() {
        let mut ui = ready();
        ui.handle_key(&key(']'));
        ui.handle_key(&key('f'));
        ui.handle_key(&key('['));
        ui.handle_key(&key('f'));
        assert_eq!(collapsed(&ui), [false, false, true]);
        let mut again = ReviewUi::new(
            ReviewTarget::Worktree { staged: false },
            2,
            Some("a.rs".into()),
        );
        again.keep_folds = Some(ui.fold_state());
        again.apply_listing(Listing {
            files: vec![entry("a.rs"), entry("b.rs"), entry("c.rs"), entry("d.rs")],
            viewed: None,
            range: None,
        });
        assert_eq!(collapsed(&again), [false, false, true, true]);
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

    // 6. `m` advances to the next unviewed file (`v` is the viewer's select).
    #[test]
    fn m_marks_and_advances_to_the_next_unviewed() {
        let mut ui = ready();
        ui.viewed.insert("b.rs".into());
        assert_eq!(ui.handle_key(&key('m')), vec![Cmd::SaveViewed]);
        assert!(ui.viewed.contains("a.rs"));
        assert_eq!(ui.current_section(), 2, "b.rs was already viewed");
        ui.handle_key(&key('m'));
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

    fn split(mut ui: ReviewUi) -> ReviewUi {
        ui.diff_width = 160;
        ui.handle_key(&key('t'));
        assert!(ui.split && ui.doc.split());
        ui
    }

    // Phase 3: toggling keeps the cursor on the same logical row.
    #[test]
    fn toggling_split_keeps_the_cursor_row() {
        let mut ui = ready();
        ui.diff_width = 160;
        ui.handle_key(&key('J'));
        ui.handle_key(&key('j')); // `+changed 20`
        assert!(matches!(
            ui.doc.row(ui.cursor_g()).unwrap().kind,
            RowKind::Line {
                tag: Tag::Add,
                new: Some(19),
                ..
            }
        ));
        ui.handle_key(&key('t'));
        assert_eq!(
            ui.doc.row(ui.cursor_g()).unwrap().kind,
            RowKind::Pair {
                run: 1,
                k: 0,
                old: Some(19),
                new: Some(19)
            },
            "the addition's pair"
        );
        ui.handle_key(&key('j')); // context line 21
        let ctx = ui.doc.row(ui.cursor_g()).unwrap().kind;
        assert!(matches!(
            ctx,
            RowKind::Line {
                tag: Tag::Ctx,
                old: Some(20),
                ..
            }
        ));
        ui.handle_key(&key('t'));
        assert!(!ui.doc.split());
        assert_eq!(ui.doc.row(ui.cursor_g()).unwrap().kind, ctx);
        ui.handle_key(&key('k'));
        ui.handle_key(&key('t'));
        ui.handle_key(&key('t'));
        assert!(
            matches!(
                ui.doc.row(ui.cursor_g()).unwrap().kind,
                RowKind::Line {
                    tag: Tag::Del,
                    old: Some(19),
                    ..
                }
            ),
            "a pair maps back to its removal"
        );
    }

    #[test]
    fn split_falls_back_to_unified_under_120_columns() {
        let mut ui = ready();
        ui.diff_width = 100;
        ui.handle_key(&key('t'));
        assert!(ui.split && !ui.split_active() && !ui.doc.split());
        assert_eq!(ui.layout_label(), "split (needs 120 cols)");
        ui.diff_width = 120;
        ui.sync_layout();
        assert!(ui.doc.split());
        assert_eq!(ui.layout_label(), "split");
        ui.handle_key(&key('t'));
        assert_eq!(ui.layout_label(), "unified");
    }

    // Staging acts on the model: the same patch from either layout.
    #[test]
    fn staging_from_split_makes_the_unified_patch() {
        let patch = |cmds: Vec<Cmd>| match &cmds[..] {
            [Cmd::Stage { patch, .. }] => patch.clone(),
            other => panic!("{other:?}"),
        };
        let mut uni = ready();
        uni.handle_key(&key('J'));
        let hunk_u = patch(uni.handle_key(&key('s')));
        let mut sp = split(ready());
        sp.handle_key(&key('J'));
        let hunk_s = patch(sp.handle_key(&key('s')));
        assert_eq!(hunk_u, hunk_s, "hunk patch");

        // A line selection: the `-`/`+` rows in unified, their pair in split.
        let mut uni = ready();
        uni.handle_key(&key('J'));
        uni.handle_key(&key('J'));
        uni.handle_key(&key('V'));
        uni.handle_key(&key('j'));
        let lines_u = patch(uni.handle_key(&key('s')));
        let mut sp = split(ready());
        sp.handle_key(&key('J'));
        sp.handle_key(&key('J'));
        sp.handle_key(&key('V'));
        let lines_s = patch(sp.handle_key(&key('s')));
        assert_eq!(lines_u, lines_s, "line-selection patch");
        assert!(lines_s.contains("-line 80") && lines_s.contains("+changed 80"));
    }

    #[test]
    fn h_and_l_scroll_split_and_h_at_the_edge_goes_to_the_list() {
        let mut ui = split(ready());
        ui.split_room = 4;
        ui.handle_key(&key('l'));
        assert_eq!(
            ui.hscroll, 6,
            "clamped: `changed 20` on screen, 10 cols, minus the room"
        );
        ui.handle_key(&key('h'));
        assert_eq!((ui.hscroll, ui.focus), (0, Focus::Diff));
        ui.handle_key(&key('h'));
        assert_eq!(ui.focus, Focus::List);
        let mut uni = ready();
        uni.handle_key(&key('l'));
        assert_eq!(uni.hscroll, 0, "unified doesn't scroll");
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

    /// `ready()`, but a review of PR #7 (head `h`).
    /// `p` writes the PR only in the review of a PR-to-be, from either
    /// column; the title names the branches and the commit count.
    #[test]
    fn p_writes_the_pr_from_the_review_of_one() {
        let mut ui = ready();
        assert!(keys(&mut ui, "p").is_empty(), "inert in another review");
        assert_eq!(ui.label(), "unstaged changes");
        ui.pr_create = Some(PrCreate {
            base_branch: "main".into(),
            base_ref: "origin/main".into(),
            head_branch: "feature".into(),
            merge_base: "abc".into(),
            head_sha: "def".into(),
            commits: vec!["abc1234 one".into(), "def5678 two".into()],
        });
        assert_eq!(ui.label(), "PR from feature into main (2 commits)");
        assert_eq!(keys(&mut ui, "p"), vec![Cmd::CreatePr]);
        ui.focus = Focus::List;
        assert_eq!(keys(&mut ui, "p"), vec![Cmd::CreatePr]);
        ui.pr_create.as_mut().unwrap().commits.truncate(1);
        assert_eq!(ui.label(), "PR from feature into main (1 commit)");
    }

    fn ready_pr() -> ReviewUi {
        let mut ui = ready();
        ui.target = ReviewTarget::Range {
            base: "b".into(),
            head: "h".into(),
            pr: Some(PrRef {
                number: 7,
                base_ref: "main".into(),
                head_oid: "h".into(),
            }),
        };
        ui
    }

    fn to_changed_20(ui: &mut ReviewUi) {
        for c in "/changed".chars() {
            ui.handle_key(&key(c));
        }
        ui.handle_key(&KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(ui.row_text(ui.cursor_g()).unwrap_or_default(), "changed 20");
    }

    fn keys(ui: &mut ReviewUi, s: &str) -> Vec<Cmd> {
        s.chars().flat_map(|c| ui.handle_key(&key(c))).collect()
    }

    /// Plan test 3: `c` on a line and on a `V` selection names the path,
    /// the side, the line and (a selection) the start line; on a removal
    /// the old side.
    #[test]
    fn c_comments_on_the_cursor_line_or_the_selection() {
        let mut ui = ready_pr();
        to_changed_20(&mut ui);
        let anchor = |path: &str, side, line, start| Anchor {
            path: path.into(),
            side,
            line,
            start,
        };
        assert_eq!(
            keys(&mut ui, "c"),
            vec![Cmd::Comment {
                anchor: anchor("a.rs", CSide::Right, 20, None),
                suggestion: None,
            }]
        );
        assert_eq!(
            keys(&mut ui, "kc"),
            vec![Cmd::Comment {
                anchor: anchor("a.rs", CSide::Left, 20, None),
                suggestion: None,
            }]
        );
        // From `changed 20`, `V j j` then `c`: lines 20..22 on the new side.
        assert_eq!(
            keys(&mut ui, "jVjjc"),
            vec![Cmd::Comment {
                anchor: anchor("a.rs", CSide::Right, 22, Some((CSide::Right, 20))),
                suggestion: None,
            }]
        );
        assert_eq!(ui.visual_range(), None, "the selection is spent");
        assert_eq!(ui.head_sha().as_deref(), Some("h"));
    }

    /// `s` prefills the selected new-side lines; on a removal it refuses.
    #[test]
    fn s_suggests_with_the_new_side_lines() {
        let mut ui = ready_pr();
        to_changed_20(&mut ui);
        assert_eq!(
            keys(&mut ui, "Vjs"),
            vec![Cmd::Comment {
                anchor: Anchor {
                    path: "a.rs".into(),
                    side: CSide::Right,
                    line: 21,
                    start: Some((CSide::Right, 20)),
                },
                suggestion: Some(vec!["changed 20".into(), "line 21".into()]),
            }]
        );
        assert!(keys(&mut ui, "kks").is_empty(), "a removal has no new side");
        assert!(ui.message.as_deref().unwrap_or("").contains("new-side"));
    }

    /// `A` / `R` / `C` submit in a PR review (list or diff); `R` stays a
    /// reload elsewhere; `d` drops the draft on the cursor row.
    #[test]
    fn submit_keys_and_dropping_a_draft() {
        let mut ui = ready_pr();
        assert_eq!(
            keys(&mut ui, "R"),
            vec![Cmd::Submit(ReviewEvent::RequestChanges)]
        );
        assert_eq!(keys(&mut ui, "C"), vec![Cmd::Submit(ReviewEvent::Comment)]);
        assert_eq!(keys(&mut ui, "A"), vec![Cmd::Submit(ReviewEvent::Approve)]);
        ui.focus = Focus::List;
        assert_eq!(
            keys(&mut ui, "R"),
            vec![Cmd::Submit(ReviewEvent::RequestChanges)]
        );
        ui.focus = Focus::Diff;
        assert_eq!(keys(&mut ready(), "R"), vec![Cmd::Reload]);

        to_changed_20(&mut ui);
        let d = DraftComment {
            anchor: Anchor {
                path: "a.rs".into(),
                side: CSide::Right,
                line: 20,
                start: None,
            },
            body: "x".into(),
        };
        ui.add_draft(d);
        let (sec, local) = ui.cursor;
        let kind = ui.doc.sections[sec].row(local);
        assert!(ui.has_draft(sec, kind));
        keys(&mut ui, "k");
        let (sec, local) = ui.cursor;
        assert!(!ui.has_draft(sec, ui.doc.sections[sec].row(local)));
        keys(&mut ui, "d");
        assert_eq!(ui.drafts.len(), 1, "no draft on the removal row");
        keys(&mut ui, "jd");
        assert!(ui.drafts.is_empty());
        assert!(
            ui.message
                .as_deref()
                .unwrap_or("")
                .contains("draft removed")
        );
    }
}
