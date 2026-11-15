//! The second lazygit pass on the tab side: cherry-pick / revert /
//! reset / tags from the Log pane, the reflog in the Log pane's place,
//! bisect, the worktree / submodule / tag list popups, PR checkout and
//! merge from the PRs pane, and the `[git] commands` custom keys with
//! their output viewer. The git work is in `ops::{commit, branch,
//! reflog, worktree, bisect, custom, pr}`; every write is a `GitOp` on
//! the worker, merged in `drain`.

use std::cell::Cell;

use super::*;
use crate::ops::{
    bisect,
    commit::ResetMode,
    custom::{self, Custom, Needs},
    pr::MergeMethod,
    reflog,
    worktree::{Submodule, Worktree},
};

/// The reflog shown in the Log pane's place (`Z`).
pub(crate) struct ReflogView {
    pub rows: Vec<reflog::Entry>,
    pub cursor: usize,
    /// First row drawn (render keeps the cursor in the window).
    pub top: Cell<usize>,
    pub loading: bool,
    pub error: Option<String>,
    /// Rows the last render built (it builds only the window).
    pub built: Cell<usize>,
}

/// Which list popup is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListKind {
    /// `T` in Log.
    Tags,
    /// `w` in Branches.
    Worktrees,
    /// `M` in Branches.
    Submodules,
}

impl ListKind {
    fn title(self) -> &'static str {
        match self {
            ListKind::Tags => "Tags",
            ListKind::Worktrees => "Worktrees",
            ListKind::Submodules => "Submodules",
        }
    }
}

/// A list popup's rows.
#[derive(Clone, Debug)]
pub enum ListData {
    Tags(Vec<ops::branch::Tag>),
    Worktrees(Vec<Worktree>),
    Submodules(Vec<Submodule>),
}

impl ListData {
    fn len(&self) -> usize {
        match self {
            ListData::Tags(v) => v.len(),
            ListData::Worktrees(v) => v.len(),
            ListData::Submodules(v) => v.len(),
        }
    }
}

/// The tag / worktree / submodule popup.
pub(crate) struct ListPopup {
    pub kind: ListKind,
    /// `None` while the listing loads.
    pub data: Option<ListData>,
    pub cursor: usize,
    pub error: Option<String>,
}

/// A custom command's output: a read-only vim viewer in a popup.
pub(crate) struct CustomOut {
    pub title: String,
    pub buffer: Buffer,
}

/// The reflog's keys (Here + `?`).
pub(crate) const REFLOG_KEYS: &[(&str, &str)] = &[
    (
        "j/k Down/Up",
        "entry (HEAD@{n}  action  subject, newest first)",
    ),
    ("Enter", "review the commit HEAD was at"),
    (
        "g",
        "reset to it: soft / mixed / hard popup (hard: type `hard`) - the undo",
    ),
    ("y", "copy the entry's short SHA"),
    ("Home/G PgUp/PgDn", "top / bottom, a page"),
    ("Z / Esc", "back to the log"),
];

/// The tag popup's keys (`T` in Log).
pub(crate) const TAG_KEYS: &[(&str, &str)] = &[
    ("j/k Down/Up", "select a tag (newest first)"),
    ("d", "delete the tag locally (y/N)"),
    ("p", "push the tag to the remote (origin, else the first)"),
    ("y", "copy the tag name"),
    ("R", "reload the list"),
    ("q / Esc", "close"),
];

/// The worktree popup's keys (`w` in Branches).
pub(crate) const WORKTREE_KEYS: &[(&str, &str)] = &[
    ("j/k Down/Up", "select a worktree"),
    ("Enter", "switch the tab's repo to the worktree"),
    (
        "a",
        "add: branch + path (a new branch is created; path defaults to ../<repo>-<branch>)",
    ),
    ("d", "remove the worktree (y/N; not the main one)"),
    ("R", "reload the list"),
    ("q / Esc", "close"),
];

/// The submodule popup's keys (`M` in Branches).
pub(crate) const SUBMODULE_KEYS: &[(&str, &str)] = &[
    ("j/k Down/Up", "select a submodule"),
    ("Enter", "open the submodule as the tab's repo"),
    ("u", "git submodule update --init on it"),
    ("R", "reload the list"),
    ("q / Esc", "close"),
];

/// The custom command output viewer's keys.
pub(crate) const CUSTOM_OUT_KEYS: &[(&str, &str)] = &[
    (
        "h j k l w b e 0 $ gg G PgUp PgDn",
        "vim motions over the output (read-only)",
    ),
    (
        "v / V, y / yy / Y",
        "select, copy the selection / line / all",
    ),
    ("/ ? n N", "search the output"),
    ("q / Esc", "close"),
];

/// The PRs pane's keys.
pub(crate) const PR_PANE_KEYS: &[(&str, &str)] = &[
    ("j/k Down/Up", "select PR; past the top -> pane above"),
    ("Enter", "review the PR (base..head)"),
    ("c", "check out the PR's branch (gh pr checkout)"),
    (
        "m",
        "merge the PR: merge / squash / rebase popup, then type its number (gh pr merge)",
    ),
    ("o", "open the PR in the browser (gh pr view --web)"),
    (
        "n",
        "create a PR: the review of this branch against its base opens; p there writes it (gh pr create)",
    ),
    ("H", "PR popup (create / approve / comment)"),
    ("R", "refresh (gh pr list)"),
    ("P/p", "push / pull popup"),
    ("h/l Left/Right", "move between columns / Preview"),
    ("ge", "reopen the last git error (its whole output)"),
];

/// Keys the shell takes from any pane that types nothing.
const GLOBAL_RESERVED: &str = "qi?!~\\`0123456789";
/// The tab-wide keys (`handle_event`'s fallthrough; `g` is the `ge`
/// prefix in every list pane, reset in the Log).
const TAB_WIDE: &str = "rRhlBSLDOZjksu+UdcWPpHTMIYNg";
/// Each list pane's own keys.
const STATUS_OWN: &str = "aAyom*";
const BRANCHES_OWN: &str = "ndDRmbfuywM";
const LOG_OWN: &str = "gGrcyY/fMCVvtTZBbs";
const STASHES_OWN: &str = "napdr";
const PRS_OWN: &str = "ocmn";

/// The panes a command with `needs` is live in.
pub(crate) fn live_panes(needs: Needs) -> Vec<Pane> {
    if needs.none() {
        return vec![
            Pane::Status,
            Pane::Branches,
            Pane::Log,
            Pane::Stashes,
            Pane::Prs,
        ];
    }
    let mut v = Vec::new();
    if needs.file {
        v.push(Pane::Status);
    }
    if needs.branch {
        v.push(Pane::Branches);
    }
    if needs.sha {
        v.push(Pane::Log);
    }
    v
}

/// The built-in keys where a command with `needs` would be live.
pub(crate) fn reserved_keys(needs: Needs) -> String {
    let mut s = format!("{GLOBAL_RESERVED}{TAB_WIDE}");
    for p in live_panes(needs) {
        s.push_str(match p {
            Pane::Status => STATUS_OWN,
            Pane::Branches => BRANCHES_OWN,
            Pane::Log => LOG_OWN,
            Pane::Stashes => STASHES_OWN,
            Pane::Prs => PRS_OWN,
            Pane::Diff => "",
        });
    }
    s
}

/// A `'static` copy of `s`, one per distinct text (the help tables are
/// `'static`; custom commands come from config).
pub(crate) fn intern(s: String) -> &'static str {
    use std::sync::{Mutex, OnceLock};
    static POOL: OnceLock<Mutex<HashSet<&'static str>>> = OnceLock::new();
    let mut pool = POOL
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(&hit) = pool.get(s.as_str()) {
        return hit;
    }
    let leaked: &'static str = Box::leak(s.into_boxed_str());
    pool.insert(leaked);
    leaked
}

impl GitTab {
    // ---- Log: cherry-pick, revert, reset, tags ------------------------

    /// The commits `C` picks: the `V` range (oldest first) or the cursor.
    pub(crate) fn picked_commits(&self) -> Vec<Commit> {
        let Some(anchor) = self.log_anchor else {
            return self.log_commit().cloned().into_iter().collect();
        };
        let (a, b) = if anchor <= self.log_cursor {
            (anchor, self.log_cursor)
        } else {
            (self.log_cursor, anchor)
        };
        let mut v: Vec<Commit> = self
            .commits
            .iter()
            .skip(a)
            .take(b + 1 - a)
            .filter(|c| !c.is_connector())
            .cloned()
            .collect();
        v.reverse();
        v
    }

    /// `C`: cherry-pick the cursor commit or the `V` range onto HEAD.
    pub(crate) fn cherry_pick(&mut self) {
        let picks = self.picked_commits();
        if picks.is_empty() {
            self.last_status_msg = Some("cherry-pick: no commit here".into());
            return;
        }
        let shas: Vec<String> = picks.iter().map(Commit::sha_or_short).collect();
        let what = if picks.len() == 1 {
            format!("cherry-pick {}", picks[0].sha_short)
        } else {
            format!("cherry-pick {} commits", picks.len())
        };
        self.log_anchor = None;
        self.dispatch(GitOp::Integrate {
            args: ops::commit::cherry_pick_argv(&shas),
            what: what.clone(),
        });
        self.last_status_msg = Some(format!("{what}..."));
    }

    /// `v`: revert the cursor commit (`--no-edit`), after `y/N`.
    pub(crate) fn revert(&mut self) {
        let Some(c) = self.log_commit().cloned() else {
            return;
        };
        self.confirm(
            format!("revert {} ({}) ? ", c.sha_short, c.subject),
            GitOp::Revert {
                sha: c.sha_or_short(),
            },
        );
    }

    /// `g` in Log / the reflog: the reset popup for `target`.
    pub(crate) fn open_reset(&mut self, target: String, label: String) {
        let head = self
            .head_branch()
            .map(|b| b.name)
            .unwrap_or_else(|| "HEAD".into());
        let labels: Vec<&str> = ResetMode::ALL.iter().map(|m| m.label()).collect();
        let f = Form::new(format!("reset {head} to {label}"), "reset").choice(
            "mode",
            &labels,
            ResetMode::Mixed.label(),
        );
        self.open_form(f, FormPurpose::Reset { target, label });
    }

    /// The reset form's choice: soft / mixed at once, hard typed.
    pub(crate) fn submit_reset(&mut self, form: &Form, target: String, label: String) {
        let mode = ResetMode::from_label(form.value(0));
        if mode == ResetMode::Hard {
            let f = Form::new(
                format!("reset --hard to {label} discards uncommitted changes - type `hard`"),
                "reset",
            )
            .field("confirm", "");
            self.open_form(f, FormPurpose::ResetHard { target, label });
            return;
        }
        self.run_reset(mode, target, label);
    }

    pub(crate) fn run_reset(&mut self, mode: ResetMode, target: String, label: String) {
        self.dispatch(GitOp::BranchWrite {
            args: ops::commit::reset_argv(mode, &target),
            ok: format!("reset {} to {label}", mode.flag()),
        });
        self.last_status_msg = Some(format!("resetting ({}) to {label}...", mode.flag()));
    }

    /// `t` in Log: the tag form for the cursor commit.
    pub(crate) fn open_tag_form(&mut self) {
        let Some(c) = self.log_commit().cloned() else {
            return;
        };
        let f = Form::new(
            format!("tag {} - a message makes it annotated", c.sha_short),
            "tag",
        )
        .field("name", "")
        .field("message (optional)", "");
        self.open_form(
            f,
            FormPurpose::Tag {
                sha: c.sha_or_short(),
                short: c.sha_short,
            },
        );
    }

    // ---- the reflog ---------------------------------------------------

    /// `Z` in Log: the reflog in the Log pane's place.
    pub(crate) fn open_reflog(&mut self) {
        self.reflog = Some(ReflogView {
            rows: Vec::new(),
            cursor: 0,
            top: Cell::new(0),
            loading: true,
            error: None,
            built: Cell::new(0),
        });
        self.log_anchor = None;
        self.dispatch(GitOp::LoadReflog);
    }

    pub(crate) fn merge_reflog(&mut self, result: Result<Vec<reflog::Entry>, String>) {
        let Some(r) = self.reflog.as_mut() else {
            return;
        };
        r.loading = false;
        match result {
            Ok(rows) => {
                r.rows = rows;
                r.error = None;
                clamp_cursor(&mut r.cursor, r.rows.len());
            }
            Err(e) => r.error = Some(e),
        }
    }

    /// The reflog's keys (while it is in the Log pane's place).
    pub(crate) fn reflog_key(&mut self, code: KeyCode) -> bool {
        let page = self.reflog_page();
        let Some(r) = self.reflog.as_mut() else {
            return false;
        };
        let n = r.rows.len();
        let entry = r.rows.get(r.cursor).cloned();
        match code {
            KeyCode::Esc | KeyCode::Char('Z') => {
                self.reflog = None;
                self.last_status_msg = Some("log".into());
            }
            KeyCode::Char('j') | KeyCode::Down => {
                if r.cursor + 1 < n {
                    r.cursor += 1;
                }
            }
            KeyCode::Char('k') | KeyCode::Up => r.cursor = r.cursor.saturating_sub(1),
            KeyCode::Home => r.cursor = 0,
            KeyCode::Char('G') | KeyCode::End => r.cursor = n.saturating_sub(1),
            KeyCode::PageDown => r.cursor = (r.cursor + page).min(n.saturating_sub(1)),
            KeyCode::PageUp => r.cursor = r.cursor.saturating_sub(page),
            KeyCode::Enter => {
                if let Some(e) = entry {
                    self.open_review(ReviewTarget::Commit(e.sha_short), None);
                }
            }
            KeyCode::Char('g') => {
                if let Some(e) = entry {
                    let label = format!("{} ({})", e.selector, e.sha_short);
                    self.open_reset(e.sha, label);
                }
            }
            KeyCode::Char('y') => {
                if let Some(e) = entry {
                    self.copy(e.sha_short, "SHA");
                }
            }
            // The pane switches and the global keys still work.
            KeyCode::Char(
                'h' | 'l' | 'B' | 'S' | 'L' | 'D' | 'O' | 'r' | 'R' | 'P' | 'p' | 'H',
            )
            | KeyCode::Left
            | KeyCode::Right => return false,
            _ => {}
        }
        true
    }

    fn reflog_page(&self) -> usize {
        let rects = self.pane_rects();
        rects
            .get(2)
            .map(|r| r.height.saturating_sub(3).max(1) as usize)
            .unwrap_or(10)
    }

    /// The Log pane's area drawn as the reflog: only the visible window.
    pub(crate) fn render_reflog(&self, frame: &mut Frame, area: Rect, focused: bool) {
        let Some(r) = self.reflog.as_ref() else {
            return;
        };
        let title = if r.loading {
            " Reflog  loading... ".to_string()
        } else {
            format!(" Reflog {}  (Z / Esc: log) ", r.rows.len())
        };
        let block = pane_block(&title, focused);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let h = inner.height as usize;
        if h == 0 {
            return;
        }
        let dim = Style::default().fg(Color::DarkGray);
        if let Some(e) = &r.error {
            frame.render_widget(Paragraph::new(Span::styled(e.clone(), dim)), inner);
            r.built.set(0);
            return;
        }
        if r.rows.is_empty() {
            let msg = if r.loading { "loading..." } else { "no reflog" };
            frame.render_widget(Paragraph::new(Span::styled(msg, dim)), inner);
            r.built.set(0);
            return;
        }
        let mut top = r.top.get();
        if r.cursor < top {
            top = r.cursor;
        } else if r.cursor >= top + h {
            top = r.cursor + 1 - h;
        }
        top = top.min(r.rows.len().saturating_sub(1));
        r.top.set(top);
        let width = inner.width as usize;
        let lines: Vec<Line> = r.rows[top..(top + h).min(r.rows.len())]
            .iter()
            .enumerate()
            .map(|(i, e)| {
                let mut line = Line::from(vec![
                    Span::styled(
                        format!("{:<10} ", e.selector),
                        Style::default().fg(Color::LightBlue),
                    ),
                    Span::styled(
                        format!("{} ", e.sha_short),
                        Style::default().fg(Color::LightYellow),
                    ),
                    Span::styled(
                        format!("{} ", e.action),
                        Style::default().fg(Color::LightCyan),
                    ),
                    Span::styled(
                        e.subject.chars().take(width).collect::<String>(),
                        Style::default().fg(Color::Gray),
                    ),
                ]);
                if top + i == r.cursor {
                    line = line.style(highlight(focused));
                }
                line
            })
            .collect();
        r.built.set(lines.len());
        frame.render_widget(Paragraph::new(lines), inner);
    }

    // ---- bisect -------------------------------------------------------

    /// `B` in Log: start a bisect with the cursor commit as bad.
    pub(crate) fn start_bisect(&mut self) {
        if let Some(st) = &self.bisect {
            self.last_status_msg =
                Some(format!("{} - g good, b bad, s skip, R reset", st.header()));
            return;
        }
        let Some(c) = self.log_commit().cloned() else {
            return;
        };
        let f = Form::new(
            format!(
                "bisect: {} is bad - the last good commit (sha / tag / ref)",
                c.sha_short
            ),
            "start",
        )
        .field("good", "");
        self.open_form(
            f,
            FormPurpose::BisectStart {
                bad: c.sha_or_short(),
            },
        );
    }

    /// `g` / `b` / `s` / `R` while bisecting: mark or reset.
    pub(crate) fn bisect_mark(&mut self, verb: &'static str) {
        self.dispatch(GitOp::Bisect {
            args: bisect::mark_argv(verb),
        });
        self.last_status_msg = Some(format!("bisect {verb}..."));
    }

    pub(crate) fn merge_bisect(&mut self, result: Result<bisect::Report, String>) {
        match result {
            Ok(r) => {
                self.bisect = r.state;
                self.bisect_follow = self.bisect.is_some();
                self.last_status_msg = Some(r.msg);
                self.dispatch(GitOp::Refresh);
            }
            Err(e) => self.last_status_msg = Some(e),
        }
    }

    /// After a bisect step's refresh: the cursor on the commit under test.
    pub(crate) fn follow_bisect(&mut self) {
        if !std::mem::take(&mut self.bisect_follow) {
            return;
        }
        let Some(t) = self.bisect.as_ref().and_then(|b| b.testing.clone()) else {
            return;
        };
        if let Some(i) = self.commits.iter().position(|c| {
            !c.is_connector() && (c.sha_short.starts_with(&t) || t.starts_with(&c.sha_short))
        }) {
            self.log_cursor = i;
            if self.focus == Pane::Log {
                self.preview_follow(Pane::Log);
            }
        }
    }

    // ---- list popups (tags, worktrees, submodules) --------------------

    pub(crate) fn open_list(&mut self, kind: ListKind) {
        self.list_popup = Some(ListPopup {
            kind,
            data: None,
            cursor: 0,
            error: None,
        });
        self.dispatch(GitOp::LoadList(kind));
    }

    pub(crate) fn reload_list(&mut self) {
        if let Some(kind) = self.list_popup.as_ref().map(|l| l.kind) {
            self.dispatch(GitOp::LoadList(kind));
        }
    }

    pub(crate) fn merge_list(&mut self, kind: ListKind, result: Result<ListData, String>) {
        let Some(l) = self.list_popup.as_mut().filter(|l| l.kind == kind) else {
            return;
        };
        match result {
            Ok(d) => {
                clamp_cursor(&mut l.cursor, d.len());
                l.data = Some(d);
                l.error = None;
            }
            Err(e) => {
                l.data = Some(match kind {
                    ListKind::Tags => ListData::Tags(Vec::new()),
                    ListKind::Worktrees => ListData::Worktrees(Vec::new()),
                    ListKind::Submodules => ListData::Submodules(Vec::new()),
                });
                l.error = Some(e);
            }
        }
    }

    pub(crate) fn handle_list_key(&mut self, code: KeyCode) {
        let Some(l) = self.list_popup.as_mut() else {
            return;
        };
        let n = l.data.as_ref().map_or(0, ListData::len);
        match code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.list_popup = None;
                return;
            }
            KeyCode::Char('j') | KeyCode::Down => {
                if n > 0 {
                    l.cursor = (l.cursor + 1) % n;
                }
                return;
            }
            KeyCode::Char('k') | KeyCode::Up => {
                if n > 0 {
                    l.cursor = (l.cursor + n - 1) % n;
                }
                return;
            }
            KeyCode::Char('R') => {
                self.reload_list();
                return;
            }
            _ => {}
        }
        let (cursor, data) = (l.cursor, l.data.clone());
        match data {
            Some(ListData::Tags(tags)) => self.tag_list_key(code, tags.get(cursor).cloned()),
            Some(ListData::Worktrees(w)) => self.worktree_key(code, w.get(cursor).cloned()),
            Some(ListData::Submodules(s)) => self.submodule_key(code, s.get(cursor).cloned()),
            None => {}
        }
    }

    fn tag_list_key(&mut self, code: KeyCode, tag: Option<ops::branch::Tag>) {
        let Some(tag) = tag else { return };
        match code {
            KeyCode::Char('d') => self.confirm(
                format!("delete tag `{}` ? ", tag.name),
                GitOp::BranchWrite {
                    args: ops::branch::tag_delete_argv(&tag.name),
                    ok: format!("deleted tag {}", tag.name),
                },
            ),
            KeyCode::Char('p') => {
                self.dispatch(GitOp::PushTag {
                    name: tag.name.clone(),
                });
                self.last_status_msg = Some(format!("pushing tag {}...", tag.name));
            }
            KeyCode::Char('y') => self.copy(tag.name, "tag name"),
            _ => {}
        }
    }

    fn worktree_key(&mut self, code: KeyCode, wt: Option<Worktree>) {
        match code {
            KeyCode::Char('a') => {
                let branch = self
                    .branch_at_cursor()
                    .filter(|b| !b.remote && !b.current)
                    .map(|b| b.name)
                    .unwrap_or_default();
                let f = Form::new(
                    "add worktree - a branch that doesn't exist is created; empty path = ../<repo>-<branch>",
                    "add",
                )
                .field("branch", &branch)
                .field("path", "");
                self.open_form(f, FormPurpose::WorktreeAdd);
            }
            KeyCode::Char('d') => {
                let Some(w) = wt else { return };
                if w.main || w.bare {
                    self.last_status_msg = Some("the main worktree can't be removed".into());
                    return;
                }
                self.confirm(
                    format!("remove worktree {} ? ", w.path),
                    GitOp::BranchWrite {
                        args: ops::worktree::remove_argv(&w.path),
                        ok: format!("removed worktree {}", w.path),
                    },
                );
            }
            KeyCode::Enter => {
                let Some(w) = wt else { return };
                if w.bare {
                    self.last_status_msg = Some("a bare entry has no work tree".into());
                    return;
                }
                self.list_popup = None;
                self.follow_repo_of(std::path::Path::new(&w.path));
                self.last_status_msg = Some(format!("worktree {}", w.path));
            }
            _ => {}
        }
    }

    fn submodule_key(&mut self, code: KeyCode, sm: Option<Submodule>) {
        let Some(sm) = sm else { return };
        match code {
            KeyCode::Char('u') => {
                self.dispatch(GitOp::BranchWrite {
                    args: ops::worktree::submodule_update_argv(&sm.path),
                    ok: format!("updated submodule {}", sm.path),
                });
                self.last_status_msg = Some(format!("updating {}...", sm.path));
            }
            KeyCode::Enter => {
                let Some(repo) = self.current_repo().map(|r| r.path.clone()) else {
                    return;
                };
                if sm.state == '-' {
                    self.last_status_msg =
                        Some(format!("{} is not initialized - u updates it", sm.path));
                    return;
                }
                self.list_popup = None;
                self.follow_repo_of(&repo.join(&sm.path));
                self.last_status_msg = Some(format!("submodule {}", sm.path));
            }
            _ => {}
        }
    }

    /// The worktree form: branch + path (defaulted next to the repo).
    pub(crate) fn submit_worktree_add(&mut self, form: &Form) {
        let branch = form.value(0).trim().to_string();
        if branch.is_empty() {
            self.last_status_msg = Some("worktree: no branch given".into());
            return;
        }
        let mut path = form.value(1).trim().to_string();
        if path.is_empty() {
            let name = self
                .current_repo()
                .map(|r| r.name.clone())
                .unwrap_or_default();
            path = format!("../{name}-{}", branch.replace('/', "-"));
        }
        let exists = self.branches.iter().any(|b| !b.remote && b.name == branch);
        self.dispatch(GitOp::BranchWrite {
            args: ops::worktree::add_argv(&path, &branch, !exists),
            ok: format!("added worktree {path} ({branch})"),
        });
        self.last_status_msg = Some(format!("adding worktree {path}..."));
    }

    pub(crate) fn render_list_popup(&self, frame: &mut Frame, full: Rect) {
        let Some(l) = self.list_popup.as_ref() else {
            return;
        };
        let area = centered(full, 70, 60);
        kludge_tab_api::overlay::clear(frame, area);
        let hints = match l.kind {
            ListKind::Tags => "d delete | p push | y copy | R reload | q close",
            ListKind::Worktrees => "Enter switch | a add | d remove | R reload | q close",
            ListKind::Submodules => "Enter open | u update --init | R reload | q close",
        };
        let title = match &l.data {
            None => format!(" {} | loading... ", l.kind.title()),
            Some(d) => format!(" {} ({}) | {hints} ", l.kind.title(), d.len()),
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .title(title)
            .border_style(Style::default().fg(Color::LightCyan));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let dim = Style::default().fg(Color::DarkGray);
        let Some(data) = &l.data else { return };
        if let Some(e) = &l.error {
            frame.render_widget(Paragraph::new(Span::styled(e.clone(), dim)), inner);
            return;
        }
        let rows: Vec<Line> = match data {
            ListData::Tags(t) => t
                .iter()
                .map(|t| {
                    Line::from(vec![
                        Span::styled(
                            format!(" {} ", t.name),
                            Style::default().fg(Color::LightYellow),
                        ),
                        Span::styled(format!("{} ", t.sha_short), dim),
                        Span::styled(
                            if t.annotated { "annotated " } else { "" },
                            Style::default().fg(Color::LightCyan),
                        ),
                        Span::styled(t.subject.clone(), Style::default().fg(Color::Gray)),
                    ])
                })
                .collect(),
            ListData::Worktrees(w) => w
                .iter()
                .map(|w| {
                    let what = if w.bare {
                        "(bare)".to_string()
                    } else if let Some(b) = &w.branch {
                        b.clone()
                    } else {
                        format!("(detached {})", w.head.chars().take(8).collect::<String>())
                    };
                    Line::from(vec![
                        Span::styled(if w.main { " * " } else { "   " }, dim),
                        Span::styled(format!("{what} "), Style::default().fg(Color::LightGreen)),
                        Span::styled(w.path.clone(), Style::default().fg(Color::Gray)),
                        Span::styled(if w.locked { " locked" } else { "" }, dim),
                    ])
                })
                .collect(),
            ListData::Submodules(s) => s
                .iter()
                .map(|s| {
                    Line::from(vec![
                        Span::styled(format!(" {} ", s.path), Style::default().fg(Color::Gray)),
                        Span::styled(
                            format!("{} ", s.sha.chars().take(8).collect::<String>()),
                            dim,
                        ),
                        Span::styled(
                            s.state_label(),
                            Style::default().fg(if s.state == ' ' {
                                Color::LightGreen
                            } else {
                                Color::LightYellow
                            }),
                        ),
                        Span::styled(
                            if s.describe.is_empty() {
                                String::new()
                            } else {
                                format!(" ({})", s.describe)
                            },
                            dim,
                        ),
                    ])
                })
                .collect(),
        };
        if rows.is_empty() {
            let msg = match l.kind {
                ListKind::Tags => "no tags - t on a Log commit creates one",
                ListKind::Worktrees => "no worktrees",
                ListKind::Submodules => "no submodules (.gitmodules lists none)",
            };
            frame.render_widget(Paragraph::new(Span::styled(msg, dim)), inner);
            return;
        }
        let items: Vec<ListItem> = rows.into_iter().map(ListItem::new).collect();
        let mut state = ListState::default();
        state.select(Some(l.cursor.min(items.len() - 1)));
        let list = List::new(items).highlight_style(Style::default().bg(Color::Rgb(40, 40, 60)));
        frame.render_stateful_widget(list, inner, &mut state);
    }

    // ---- PRs pane: checkout and merge ---------------------------------

    pub(crate) fn pr_checkout(&mut self) {
        let Some(n) = self.pr_pane.list.get(self.pr_pane.cursor).map(|p| p.number) else {
            self.last_status_msg = Some("no PR selected".into());
            return;
        };
        self.dispatch(GitOp::Gh {
            program: self.gh_program,
            args: ops::pr::checkout_argv(n),
            then: GhThen::Wrote {
                msg: format!("checked out PR #{n}"),
                prs: false,
            },
        });
        self.last_status_msg = Some(format!("PR #{n}: checking out..."));
    }

    pub(crate) fn open_pr_merge(&mut self) {
        let Some(pr) = self.pr_pane.list.get(self.pr_pane.cursor).cloned() else {
            self.last_status_msg = Some("no PR selected".into());
            return;
        };
        let labels: Vec<&str> = MergeMethod::ALL.iter().map(|m| m.label()).collect();
        let f = Form::new(format!("merge PR #{} {}", pr.number, pr.title), "next").choice(
            "method",
            &labels,
            MergeMethod::Merge.label(),
        );
        self.open_form(f, FormPurpose::PrMerge { number: pr.number });
    }

    pub(crate) fn submit_pr_merge(&mut self, form: &Form, number: u64) {
        let method = MergeMethod::from_label(form.value(0));
        let f = Form::new(
            format!("merge PR #{number} ({}) - type its number", method.flag()),
            "merge",
        )
        .field("number", "");
        self.open_form(f, FormPurpose::PrMergeConfirm { number, method });
    }

    pub(crate) fn run_pr_merge(&mut self, typed: &str, number: u64, method: MergeMethod) {
        if typed != number.to_string() {
            self.last_status_msg =
                Some(format!("merge cancelled: typed {typed:?}, not {number:?}"));
            return;
        }
        self.dispatch(GitOp::Gh {
            program: self.gh_program,
            args: ops::pr::merge_argv(number, method),
            then: GhThen::Wrote {
                msg: format!("merged PR #{number} ({})", method.flag()),
                prs: true,
            },
        });
        self.last_status_msg = Some(format!("PR #{number}: merging ({})...", method.flag()));
    }

    // ---- custom commands ----------------------------------------------

    /// Validate `[git] commands` against the built-ins; collisions go to
    /// the status line.
    pub(crate) fn load_customs(&mut self) {
        let (ok, problems) = custom::validate(&self.config.git.commands, reserved_keys);
        self.customs = ok;
        if !problems.is_empty() {
            self.last_status_msg = Some(problems.join("; "));
        }
    }

    /// The live custom command on `c` in the focused pane, if any.
    fn custom_for(&self, c: char) -> Option<Custom> {
        self.customs
            .iter()
            .find(|cmd| cmd.key == c && live_panes(cmd.needs).contains(&self.focus))
            .cloned()
    }

    /// The placeholder values: the Log / Branches / Status cursors.
    pub(crate) fn custom_values(&self) -> custom::Values {
        custom::Values {
            sha: self.log_commit().map(Commit::sha_or_short),
            branch: self.branch_at_cursor().map(|b| b.name),
            file: self.status.get(self.status_cursor).map(|f| f.path.clone()),
        }
    }

    /// A key in a list pane: run its custom command. Returns whether one
    /// was bound there.
    pub(crate) fn custom_key(&mut self, c: char) -> bool {
        let Some(cmd) = self.custom_for(c) else {
            return false;
        };
        match custom::expand(&cmd.command, &self.custom_values()) {
            Ok(command) => {
                let op = GitOp::Custom {
                    name: cmd.name.clone(),
                    command: command.clone(),
                };
                if cmd.confirm {
                    self.confirm(format!("run `{command}` ? "), op);
                } else {
                    self.dispatch(op);
                    self.last_status_msg = Some(format!("{}: running...", cmd.name));
                }
            }
            Err(e) => self.last_status_msg = Some(format!("{}: {e}", cmd.name)),
        }
        true
    }

    /// A custom command finished: its output in the viewer popup.
    pub(crate) fn merge_custom(&mut self, name: String, result: Result<String, String>) {
        let (ok, text) = match result {
            Ok(t) => (true, t),
            Err(t) => (false, t),
        };
        let text = if text.is_empty() {
            "(no output)".to_string()
        } else {
            text
        };
        let title = format!("{name} - {}", if ok { "ok" } else { "failed" });
        self.last_status_msg = Some(title.clone());
        self.custom_out = Some(CustomOut {
            buffer: Buffer::readonly(format!("[{name}]"), &text, None),
            title,
        });
        self.dispatch(GitOp::Refresh);
    }

    pub(crate) fn handle_custom_out(&mut self, event: &Event) {
        let Some(out) = self.custom_out.as_mut() else {
            return;
        };
        if let Event::Key(k) = event
            && k.code == KeyCode::Char('q')
            && k.modifiers.is_empty()
            && out.buffer.is_normal_mode()
            && !out.buffer.has_pending_input()
        {
            self.custom_out = None;
            return;
        }
        if let EditOutcome::Quit { .. } = out.buffer.handle_event_closing_on_esc(event) {
            self.custom_out = None;
        }
    }

    pub(crate) fn render_custom_out(&mut self, frame: &mut Frame, full: Rect) {
        let Some(out) = self.custom_out.as_mut() else {
            return;
        };
        let area = centered(full, 80, 70);
        kludge_tab_api::overlay::clear(frame, area);
        let block = Block::default()
            .borders(Borders::ALL)
            .title(Span::styled(
                format!(" {} | q close ", out.title),
                Style::default().fg(Color::LightMagenta).bold(),
            ))
            .border_style(Style::default().fg(Color::LightMagenta));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        out.buffer.render_with_focus(frame, inner, true);
    }

    /// The live custom commands in the focused pane, for Here.
    pub(crate) fn custom_hints(&self) -> Vec<(&'static str, &'static str)> {
        self.customs
            .iter()
            .filter(|c| live_panes(c.needs).contains(&self.focus))
            .map(|c| {
                (
                    intern(c.key.to_string()),
                    intern(format!("custom: {} (`{}`)", c.name, c.command)),
                )
            })
            .collect()
    }

    /// Every custom command, for the `?` modal.
    pub(crate) fn custom_help(&self) -> Vec<(&'static str, &'static str)> {
        let mut v: Vec<(&'static str, &'static str)> = vec![(
            "[git] commands",
            "{ key, name, command, confirm } entries: a plain key runs `command` (sh -c) with {sha} / {branch} / {file} from the Log / Branches / Status cursors, live in those panes (every list pane without placeholders); output in a viewer popup. A key colliding with a built-in is reported and skipped",
        )];
        for c in &self.customs {
            let panes: Vec<&str> = live_panes(c.needs)
                .iter()
                .map(|p| match p {
                    Pane::Status => "Status",
                    Pane::Branches => "Branches",
                    Pane::Log => "Log",
                    Pane::Stashes => "Stashes",
                    Pane::Prs => "PRs",
                    Pane::Diff => "Preview",
                })
                .collect();
            v.push((
                intern(c.key.to_string()),
                intern(format!(
                    "{} (`{}`; {}{})",
                    c.name,
                    c.command,
                    panes.join(" / "),
                    if c.confirm { "; confirms" } else { "" }
                )),
            ));
        }
        v
    }
}
