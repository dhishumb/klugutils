//! Git tab — lazygit-flavored read-only browser. v0 ships with repo
//! discovery, branches/status/log panes, and a diff pane backed by a
//! read-only `editor::Buffer`. v1 will add stage/unstage/commit/push/pull
//! and a `gh` integration for PRs.

use std::{
    path::PathBuf,
    sync::{Arc, mpsc},
};

use crossterm::event::{Event, KeyCode};
use ratatui::{
    Frame,
    layout::{Constraint, Flex, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Cell, Clear, List, ListItem, ListState, Paragraph, Row, Table, TableState, Wrap},
};

use crate::{
    config::Config,
    editor::Buffer,
    git::{
        Branch, Commit, FileStatus, GitOp, GitOutcome, Pr, PrDetail, Repo, StatusKind,
        cmd as gitcmd, discover_repos,
        repo::display_label,
    },
};

use super::{Attachment, ChatContext, HelpSection, Tab};

const LOG_COUNT: usize = 50;

pub struct GitTab {
    rt: tokio::runtime::Handle,
    config: Arc<Config>,

    repos: Vec<Repo>,
    repo_idx: Option<usize>,
    error: Option<String>,

    branches: Vec<Branch>,
    status: Vec<FileStatus>,
    commits: Vec<Commit>,

    branch_cursor: usize,
    status_cursor: usize,
    log_cursor: usize,

    focus: Pane,
    diff: Buffer,
    diff_label: String,

    dropdown_open: bool,
    dropdown_cursor: usize,

    tx: mpsc::Sender<GitOutcome>,
    rx: mpsc::Receiver<GitOutcome>,
    in_flight: usize,
    last_status_msg: Option<String>,

    /// Pending y/N confirmation (e.g. discard, checkout-with-dirty-tree).
    pending_confirm: Option<PendingConfirm>,
    /// Path to a written COMMIT_EDITMSG that we'll consume in `after_resume`
    /// once $EDITOR exits. Set by the `c` keybind; cleared after the commit
    /// is run (or aborted).
    pending_commit: Option<PathBuf>,
    /// PR-side equivalent of `pending_commit`. Once $EDITOR exits, the app
    /// reads the body file and runs the right `gh` subcommand.
    pending_pr: Option<PendingPrAction>,
    /// One-shot pending TabAction (used by the commit flow's $EDITOR
    /// suspend) so the app shell can pick it up.
    pending_action: Option<super::TabAction>,
    /// PR popup state. None when closed; otherwise drives the modal.
    prs: Option<PrUi>,
}

/// State for the PR popup (toggled by `H`).
struct PrUi {
    mode: PrMode,
    list: Vec<Pr>,
    cursor: usize,
    detail: Option<PrDetail>,
    last_error: Option<String>,
}

enum PrMode {
    /// Initial fetch in flight (the `gh pr list` call hasn't returned).
    Loading,
    /// PR list visible.
    List,
    /// `gh pr view` in flight for `number`.
    DetailLoading(u64),
    /// PR detail visible.
    Detail,
}

#[derive(Clone)]
struct PendingPrAction {
    kind: PrActionKind,
    number: u64,
    body_file: PathBuf,
}

#[derive(Clone, Copy)]
enum PrActionKind {
    Approve,
    Comment,
}

#[derive(Clone)]
enum PendingConfirm {
    Discard(String),
    Checkout(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pane {
    Branches,
    Status,
    Log,
    Diff,
}

impl GitTab {
    pub fn new(rt: tokio::runtime::Handle, config: Arc<Config>) -> Self {
        let repos = discover_repos(&config.git.repos);
        let (tx, rx) = mpsc::channel();
        let mut tab = Self {
            rt,
            config: config.clone(),
            repo_idx: (!repos.is_empty()).then_some(0),
            error: build_repo_error(&config, &repos),
            repos,
            branches: Vec::new(),
            status: Vec::new(),
            commits: Vec::new(),
            branch_cursor: 0,
            status_cursor: 0,
            log_cursor: 0,
            focus: Pane::Status,
            diff: Buffer::view_text(
                PathBuf::from("(diff)"),
                "Select a file in Status (Enter) or a commit in Log (Enter) to view its diff.".into(),
                None,
            ),
            diff_label: "(diff)".into(),
            dropdown_open: false,
            dropdown_cursor: 0,
            tx,
            rx,
            in_flight: 0,
            last_status_msg: None,
            pending_confirm: None,
            pending_commit: None,
            pending_pr: None,
            pending_action: None,
            prs: None,
        };
        if tab.repo_idx.is_some() {
            tab.dispatch(GitOp::Refresh);
        }
        tab
    }

    /// Drain async results from the channel into local state. Called once
    /// per render so the UI stays current without requiring a keystroke.
    fn drain(&mut self) {
        loop {
            match self.rx.try_recv() {
                Ok(outcome) => {
                    self.in_flight = self.in_flight.saturating_sub(1);
                    match outcome {
                        GitOutcome::Refreshed { branches, status, commits } => {
                            self.branches = branches;
                            self.status = status;
                            self.commits = commits;
                            clamp_cursor(&mut self.branch_cursor, self.branches.len());
                            clamp_cursor(&mut self.status_cursor, self.status.len());
                            clamp_cursor(&mut self.log_cursor, self.commits.len());
                        }
                        GitOutcome::Diff { label, body } => {
                            let syntax = Some("diff".to_string());
                            self.diff.replace(PathBuf::from(label.clone()), body, syntax);
                            self.diff_label = label;
                        }
                        GitOutcome::Error(msg) => {
                            self.last_status_msg = Some(msg);
                        }
                        GitOutcome::Done(msg) => {
                            self.last_status_msg = Some(msg);
                            // Any successful write op should refresh the
                            // panes so the user sees the new state.
                            self.dispatch(GitOp::Refresh);
                        }
                        GitOutcome::PrList(list) => {
                            if let Some(ui) = self.prs.as_mut() {
                                ui.cursor = 0;
                                ui.list = list;
                                ui.mode = PrMode::List;
                                ui.last_error = None;
                            }
                        }
                        GitOutcome::PrDetail(d) => {
                            if let Some(ui) = self.prs.as_mut() {
                                ui.detail = Some(d);
                                ui.mode = PrMode::Detail;
                                ui.last_error = None;
                            }
                        }
                    }
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => break,
            }
        }
    }

    fn current_repo(&self) -> Option<&Repo> {
        self.repo_idx.and_then(|i| self.repos.get(i))
    }

    fn dispatch(&mut self, op: GitOp) {
        let Some(repo) = self.current_repo().cloned() else {
            return;
        };
        let tx = self.tx.clone();
        self.in_flight = self.in_flight.saturating_add(1);
        match op {
            GitOp::Refresh => {
                self.rt.spawn(async move {
                    let path = repo.path.clone();
                    let (b, s, c) = tokio::join!(
                        gitcmd::branches(path.clone()),
                        gitcmd::status(path.clone()),
                        gitcmd::log(path, LOG_COUNT),
                    );
                    let outcome = match (b, s, c) {
                        (Ok(branches), Ok(status), Ok(commits)) => {
                            GitOutcome::Refreshed { branches, status, commits }
                        }
                        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => GitOutcome::Error(e),
                    };
                    let _ = tx.send(outcome);
                });
            }
            GitOp::LoadDiff { path, staged } => {
                self.rt.spawn(async move {
                    let label = format!(
                        "diff: {}{}",
                        if staged { "staged " } else { "" },
                        path
                    );
                    let body = match gitcmd::diff_file(repo.path.clone(), path.clone(), staged).await {
                        Ok(s) if s.trim().is_empty() => {
                            // Untracked files won't show under `git diff`; fall
                            // back to a plain read so users still see content.
                            match tokio::fs::read_to_string(repo.path.join(&path)).await {
                                Ok(t) => format!("// untracked\n{t}"),
                                Err(_) => String::from("(no diff — file is empty or removed)"),
                            }
                        }
                        Ok(s) => s,
                        Err(e) => {
                            let _ = tx.send(GitOutcome::Error(e));
                            return;
                        }
                    };
                    let _ = tx.send(GitOutcome::Diff { label, body });
                });
            }
            GitOp::LoadShow { sha } => {
                self.rt.spawn(async move {
                    let label = format!("show: {sha}");
                    let body = match gitcmd::show(repo.path.clone(), sha).await {
                        Ok(s) => s,
                        Err(e) => {
                            let _ = tx.send(GitOutcome::Error(e));
                            return;
                        }
                    };
                    let _ = tx.send(GitOutcome::Diff { label, body });
                });
            }
            GitOp::Stage(path) => {
                let path_clone = path.clone();
                self.rt.spawn(async move {
                    let _ = tx.send(match gitcmd::stage(repo.path.clone(), path_clone).await {
                        Ok(msg) => GitOutcome::Done(msg),
                        Err(e) => GitOutcome::Error(e),
                    });
                });
            }
            GitOp::Unstage(path) => {
                self.rt.spawn(async move {
                    let _ = tx.send(match gitcmd::unstage(repo.path.clone(), path).await {
                        Ok(msg) => GitOutcome::Done(msg),
                        Err(e) => GitOutcome::Error(e),
                    });
                });
            }
            GitOp::StageAll => {
                self.rt.spawn(async move {
                    let _ = tx.send(match gitcmd::stage_all(repo.path.clone()).await {
                        Ok(msg) => GitOutcome::Done(msg),
                        Err(e) => GitOutcome::Error(e),
                    });
                });
            }
            GitOp::UnstageAll => {
                self.rt.spawn(async move {
                    let _ = tx.send(match gitcmd::unstage_all(repo.path.clone()).await {
                        Ok(msg) => GitOutcome::Done(msg),
                        Err(e) => GitOutcome::Error(e),
                    });
                });
            }
            GitOp::Discard(path) => {
                self.rt.spawn(async move {
                    let _ = tx.send(match gitcmd::discard(repo.path.clone(), path).await {
                        Ok(msg) => GitOutcome::Done(msg),
                        Err(e) => GitOutcome::Error(e),
                    });
                });
            }
            GitOp::Checkout(branch) => {
                self.rt.spawn(async move {
                    let _ = tx.send(match gitcmd::checkout(repo.path.clone(), branch).await {
                        Ok(msg) => GitOutcome::Done(msg),
                        Err(e) => GitOutcome::Error(e),
                    });
                });
            }
            GitOp::Push => {
                self.rt.spawn(async move {
                    let _ = tx.send(match gitcmd::push(repo.path.clone()).await {
                        Ok(msg) => GitOutcome::Done(msg),
                        Err(e) => GitOutcome::Error(e),
                    });
                });
            }
            GitOp::Pull => {
                self.rt.spawn(async move {
                    let _ = tx.send(match gitcmd::pull(repo.path.clone()).await {
                        Ok(msg) => GitOutcome::Done(msg),
                        Err(e) => GitOutcome::Error(e),
                    });
                });
            }
            GitOp::PrList => {
                self.rt.spawn(async move {
                    let _ = tx.send(match gitcmd::pr_list(repo.path.clone()).await {
                        Ok(list) => GitOutcome::PrList(list),
                        Err(e) => GitOutcome::Error(e),
                    });
                });
            }
            GitOp::PrView(number) => {
                self.rt.spawn(async move {
                    let _ = tx.send(match gitcmd::pr_view(repo.path.clone(), number).await {
                        Ok(d) => GitOutcome::PrDetail(d),
                        Err(e) => GitOutcome::Error(e),
                    });
                });
            }
        }
    }

    fn open_prs(&mut self) {
        if self.current_repo().is_none() {
            self.last_status_msg = Some("no repo selected".into());
            return;
        }
        self.prs = Some(PrUi {
            mode: PrMode::Loading,
            list: Vec::new(),
            cursor: 0,
            detail: None,
            last_error: None,
        });
        self.dispatch(GitOp::PrList);
    }

    fn close_prs(&mut self) {
        self.prs = None;
    }

    fn pr_back_to_list(&mut self) {
        if let Some(ui) = self.prs.as_mut() {
            ui.mode = PrMode::List;
            ui.detail = None;
        }
    }

    fn pr_open_selected(&mut self) {
        let number = match &self.prs {
            Some(ui) => ui.list.get(ui.cursor).map(|p| p.number),
            None => None,
        };
        let Some(number) = number else { return };
        if let Some(ui) = self.prs.as_mut() {
            ui.mode = PrMode::DetailLoading(number);
        }
        self.dispatch(GitOp::PrView(number));
    }

    /// Suspend → $EDITOR → on resume, run `gh pr review --approve` or
    /// `gh pr comment` against the body the user just wrote.
    fn pr_start_action(&mut self, kind: PrActionKind) {
        let Some(repo) = self.current_repo().cloned() else { return };
        let Some(ui) = self.prs.as_ref() else { return };
        let Some(detail) = ui.detail.as_ref() else { return };
        let number = detail.number;
        let template = pr_body_template(kind, detail);

        // Stash the body file under .git/ so it stays scoped to the repo
        // and gets cleaned up by the next `git gc`.
        let dotgit = repo.path.join(".git");
        if !dotgit.exists() {
            self.last_status_msg = Some(format!(".git not found under {}", repo.path.display()));
            return;
        }
        let fname = match kind {
            PrActionKind::Approve => format!("KLUDGE_PR_{number}_APPROVE.md"),
            PrActionKind::Comment => format!("KLUDGE_PR_{number}_COMMENT.md"),
        };
        let body_file = dotgit.join(fname);
        if let Err(e) = std::fs::write(&body_file, template) {
            self.last_status_msg = Some(format!("write {}: {e}", body_file.display()));
            return;
        }
        let (program, mut args) = crate::editor::editor_command();
        args.push(body_file.display().to_string());
        self.pending_pr = Some(PendingPrAction {
            kind,
            number,
            body_file: body_file.clone(),
        });
        self.pending_action = Some(super::TabAction::SuspendAndRun {
            program,
            args,
            cwd: repo.path.clone(),
        });
    }

    fn finalize_pr_action(&mut self, action: PendingPrAction) {
        let Some(repo) = self.current_repo().cloned() else { return };
        let raw = std::fs::read_to_string(&action.body_file).unwrap_or_default();
        let body: String = raw
            .lines()
            .filter(|l| !l.trim_start().starts_with('<'))
            .filter(|l| !l.trim_start().starts_with('#'))
            .collect::<Vec<_>>()
            .join("\n");
        if body.trim().is_empty() {
            self.last_status_msg = Some(format!(
                "PR #{}: aborted (empty body)",
                action.number
            ));
            return;
        }
        let result = match action.kind {
            PrActionKind::Approve => crate::git::cmd::pr_review_approve_with_file(
                &repo.path,
                action.number,
                &action.body_file,
            ),
            PrActionKind::Comment => crate::git::cmd::pr_comment_with_file(
                &repo.path,
                action.number,
                &action.body_file,
            ),
        };
        match result {
            Ok(msg) => {
                self.last_status_msg = Some(msg);
                // Refresh the detail so the new comment shows up.
                if self.prs.is_some() {
                    self.dispatch(GitOp::PrView(action.number));
                    if let Some(ui) = self.prs.as_mut() {
                        ui.mode = PrMode::DetailLoading(action.number);
                    }
                }
            }
            Err(e) => self.last_status_msg = Some(e),
        }
        let _ = std::fs::remove_file(&action.body_file);
    }

    fn select_repo(&mut self, idx: usize) {
        if idx >= self.repos.len() {
            return;
        }
        self.repo_idx = Some(idx);
        self.branches.clear();
        self.status.clear();
        self.commits.clear();
        self.branch_cursor = 0;
        self.status_cursor = 0;
        self.log_cursor = 0;
        self.diff.replace(
            PathBuf::from("(diff)"),
            "Loading…".into(),
            None,
        );
        self.diff_label = "(diff)".into();
        self.last_status_msg = None;
        self.dispatch(GitOp::Refresh);
    }

    fn focused_diff_request(&mut self) {
        match self.focus {
            Pane::Status => {
                if let Some(f) = self.status.get(self.status_cursor) {
                    let staged = f.kind == StatusKind::Added && false; // v0 always unstaged view
                    self.dispatch(GitOp::LoadDiff {
                        path: f.path.clone(),
                        staged,
                    });
                }
            }
            Pane::Log => {
                if let Some(c) = self.commits.get(self.log_cursor) {
                    self.dispatch(GitOp::LoadShow {
                        sha: c.sha_short.clone(),
                    });
                }
            }
            _ => {}
        }
    }

    fn stage_at_cursor(&mut self) {
        if !matches!(self.focus, Pane::Status) {
            self.last_status_msg = Some("`s` only works in Status pane (press S)".into());
            return;
        }
        if let Some(f) = self.status.get(self.status_cursor).cloned() {
            self.dispatch(GitOp::Stage(f.path));
        }
    }

    fn unstage_at_cursor(&mut self) {
        if !matches!(self.focus, Pane::Status) {
            self.last_status_msg = Some("`u` only works in Status pane (press S)".into());
            return;
        }
        if let Some(f) = self.status.get(self.status_cursor).cloned() {
            self.dispatch(GitOp::Unstage(f.path));
        }
    }

    fn discard_at_cursor(&mut self) {
        if !matches!(self.focus, Pane::Status) {
            self.last_status_msg = Some("`d` only works in Status pane (press S)".into());
            return;
        }
        if let Some(f) = self.status.get(self.status_cursor).cloned() {
            self.pending_confirm = Some(PendingConfirm::Discard(f.path));
        }
    }

    fn checkout_at_cursor(&mut self) {
        let Some(b) = self.branches.get(self.branch_cursor).cloned() else { return };
        if b.current {
            self.last_status_msg = Some(format!("already on {}", b.name));
            return;
        }
        if !self.status.is_empty() {
            self.pending_confirm = Some(PendingConfirm::Checkout(b.name));
        } else {
            self.dispatch(GitOp::Checkout(b.name));
        }
    }

    fn start_commit(&mut self) {
        let Some(repo) = self.current_repo().cloned() else { return };
        let dotgit = repo.path.join(".git");
        if !dotgit.exists() {
            self.last_status_msg = Some(format!(".git not found under {}", repo.path.display()));
            return;
        }
        let msg_path = dotgit.join("COMMIT_EDITMSG");
        let template = self.commit_template();
        if let Err(e) = std::fs::write(&msg_path, template) {
            self.last_status_msg = Some(format!("write COMMIT_EDITMSG: {e}"));
            return;
        }
        let (program, mut args) = crate::editor::editor_command();
        args.push(msg_path.display().to_string());
        self.pending_commit = Some(msg_path);
        self.pending_action = Some(super::TabAction::SuspendAndRun {
            program,
            args,
            cwd: repo.path.clone(),
        });
    }

    fn commit_template(&self) -> String {
        let branch = self
            .branches
            .iter()
            .find(|b| b.current)
            .map(|b| b.name.as_str())
            .unwrap_or("(detached)");
        let mut out = String::new();
        out.push_str("\n");
        out.push_str("# Please enter the commit message for your changes.\n");
        out.push_str("# Lines starting with '#' are ignored, and an empty\n");
        out.push_str("# message aborts the commit.\n");
        out.push_str("#\n");
        out.push_str(&format!("# On branch {branch}\n"));
        if !self.status.is_empty() {
            out.push_str("# Status:\n");
            for f in &self.status {
                let glyph = match f.kind {
                    crate::git::StatusKind::Modified => "modified ",
                    crate::git::StatusKind::Added => "added    ",
                    crate::git::StatusKind::Deleted => "deleted  ",
                    crate::git::StatusKind::Renamed => "renamed  ",
                    crate::git::StatusKind::Untracked => "untracked",
                    crate::git::StatusKind::Ignored => "ignored  ",
                    crate::git::StatusKind::Conflict => "conflict ",
                    crate::git::StatusKind::Other => "         ",
                };
                out.push_str(&format!("#   {} {}\n", glyph, f.path));
            }
        }
        out
    }

    fn finalize_commit(&mut self, msg_path: PathBuf) {
        let Some(repo) = self.current_repo().cloned() else { return };
        let raw = std::fs::read_to_string(&msg_path).unwrap_or_default();
        let body: String = raw
            .lines()
            .filter(|l| !l.trim_start().starts_with('#'))
            .collect::<Vec<_>>()
            .join("\n");
        if body.trim().is_empty() {
            self.last_status_msg = Some("commit aborted (empty message)".into());
            return;
        }
        match crate::git::cmd::commit_with_message(&repo.path, &msg_path) {
            Ok(msg) => {
                self.last_status_msg = Some(msg);
                self.dispatch(GitOp::Refresh);
            }
            Err(e) => self.last_status_msg = Some(e),
        }
    }

    fn move_cursor(&mut self, delta: i32) {
        let (cursor, len) = match self.focus {
            Pane::Branches => (&mut self.branch_cursor, self.branches.len()),
            Pane::Status => (&mut self.status_cursor, self.status.len()),
            Pane::Log => (&mut self.log_cursor, self.commits.len()),
            Pane::Diff => return,
        };
        if len == 0 {
            *cursor = 0;
            return;
        }
        let new = (*cursor as i32 + delta).rem_euclid(len as i32) as usize;
        *cursor = new;
    }
}

fn clamp_cursor(cursor: &mut usize, len: usize) {
    if len == 0 {
        *cursor = 0;
    } else if *cursor >= len {
        *cursor = len - 1;
    }
}

fn pr_body_template(kind: PrActionKind, detail: &PrDetail) -> String {
    let header = match kind {
        PrActionKind::Approve => "approve",
        PrActionKind::Comment => "comment",
    };
    let mut out = String::new();
    out.push('\n');
    out.push_str(&format!(
        "<!-- {header} for PR #{} — {} -->\n",
        detail.number, detail.title
    ));
    out.push_str(
        "<!-- Lines starting with `<` or `#` are stripped. Empty body aborts. -->\n",
    );
    out
}

fn build_repo_error(config: &Config, repos: &[Repo]) -> Option<String> {
    if !config.git.repos.is_empty() && !repos.is_empty() {
        return None;
    }
    if config.git.repos.is_empty() {
        return Some(
            "No repos configured. Set [git] repos = [\"~/source\", …] in ~/.kludge/config.toml."
                .into(),
        );
    }
    Some(format!(
        "No valid repos found under: {}",
        config.git.repos.join(", ")
    ))
}

impl Tab for GitTab {
    fn name(&self) -> &str {
        "Git"
    }

    fn render(&mut self, frame: &mut Frame, area: Rect) {
        self.drain();

        if let Some(err) = self.error.clone() {
            render_error(frame, area, &err);
            return;
        }

        let v = Layout::vertical([
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(1),
        ])
        .split(area);

        self.render_header(frame, v[0]);
        self.render_panes(frame, v[1]);
        self.render_footer(frame, v[2]);

        if self.dropdown_open {
            self.render_dropdown(frame, frame.area());
        }
        if self.prs.is_some() {
            self.render_prs(frame, frame.area());
        }
    }

    fn captures_input(&self) -> bool {
        self.dropdown_open || self.pending_confirm.is_some() || self.prs.is_some()
    }

    fn take_pending_action(&mut self) -> Option<super::TabAction> {
        self.pending_action.take()
    }

    fn after_resume(&mut self) {
        // The commit flow suspends to $EDITOR; on return, finalize.
        if let Some(msg_path) = self.pending_commit.take() {
            self.finalize_commit(msg_path);
        }
        if let Some(action) = self.pending_pr.take() {
            self.finalize_pr_action(action);
        }
    }

    fn handle_event(&mut self, event: &Event) {
        let Event::Key(key) = event else { return };
        if !key.is_press() {
            return;
        }

        // PR popup intercepts before the normal Git tab keymap.
        if self.prs.is_some() {
            self.handle_pr_key(key.code);
            return;
        }

        if let Some(confirm) = self.pending_confirm.clone() {
            match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') => {
                    self.pending_confirm = None;
                    match confirm {
                        PendingConfirm::Discard(p) => self.dispatch(GitOp::Discard(p)),
                        PendingConfirm::Checkout(b) => self.dispatch(GitOp::Checkout(b)),
                    }
                }
                _ => {
                    self.pending_confirm = None;
                    self.last_status_msg = Some("cancelled".into());
                }
            }
            return;
        }

        if self.dropdown_open {
            match key.code {
                KeyCode::Esc => self.dropdown_open = false,
                KeyCode::Char('j') | KeyCode::Down => {
                    if !self.repos.is_empty() {
                        self.dropdown_cursor =
                            (self.dropdown_cursor + 1) % self.repos.len();
                    }
                }
                KeyCode::Char('k') | KeyCode::Up => {
                    if !self.repos.is_empty() {
                        self.dropdown_cursor = (self.dropdown_cursor + self.repos.len() - 1)
                            % self.repos.len();
                    }
                }
                KeyCode::Enter => {
                    let idx = self.dropdown_cursor;
                    self.dropdown_open = false;
                    self.select_repo(idx);
                }
                _ => {}
            }
            return;
        }

        if self.error.is_some() {
            // Only `r` is meaningful (would re-open scan), but with empty
            // dropdown it just no-ops. Ignore everything else.
            if matches!(key.code, KeyCode::Char('r')) {
                self.repos = discover_repos(&self.config.git.repos);
                self.error = build_repo_error(&self.config, &self.repos);
                if !self.repos.is_empty() {
                    self.repo_idx = Some(0);
                    self.dispatch(GitOp::Refresh);
                }
            }
            return;
        }

        match key.code {
            KeyCode::Char('r') => {
                if !self.repos.is_empty() {
                    self.dropdown_cursor = self.repo_idx.unwrap_or(0);
                    self.dropdown_open = true;
                }
            }
            KeyCode::Char('R') => {
                self.dispatch(GitOp::Refresh);
                self.last_status_msg = Some("refreshing…".into());
            }
            KeyCode::Char('B') => self.focus = Pane::Branches,
            KeyCode::Char('S') => self.focus = Pane::Status,
            KeyCode::Char('L') => self.focus = Pane::Log,
            KeyCode::Char('D') => self.focus = Pane::Diff,
            KeyCode::Char('j') | KeyCode::Down => self.move_cursor(1),
            KeyCode::Char('k') | KeyCode::Up => self.move_cursor(-1),
            KeyCode::Char('s') => self.stage_at_cursor(),
            KeyCode::Char('u') => self.unstage_at_cursor(),
            KeyCode::Char('A') => {
                self.dispatch(GitOp::StageAll);
                self.last_status_msg = Some("staging all…".into());
            }
            KeyCode::Char('U') => {
                self.dispatch(GitOp::UnstageAll);
                self.last_status_msg = Some("unstaging all…".into());
            }
            KeyCode::Char('d') => self.discard_at_cursor(),
            KeyCode::Char('c') => self.start_commit(),
            KeyCode::Char('P') => {
                self.dispatch(GitOp::Push);
                self.last_status_msg = Some("pushing…".into());
            }
            KeyCode::Char('p') => {
                self.dispatch(GitOp::Pull);
                self.last_status_msg = Some("pulling…".into());
            }
            KeyCode::Char('H') => self.open_prs(),
            KeyCode::Enter => match self.focus {
                Pane::Branches => self.checkout_at_cursor(),
                _ => self.focused_diff_request(),
            },
            _ => {}
        }
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        if self.dropdown_open {
            return vec![
                ("j/k", "select"),
                ("Enter", "open"),
                ("Esc", "cancel"),
            ];
        }
        if self.pending_confirm.is_some() {
            return vec![("y", "confirm"), ("n/Esc", "cancel")];
        }
        if self.error.is_some() {
            return vec![("r", "rescan after editing config")];
        }
        match self.focus {
            Pane::Status => vec![
                ("s/u/d", "stage/unstage/discard"),
                ("A/U", "stage all / unstage all"),
                ("c", "commit"),
                ("Enter", "diff"),
                ("P/p", "push/pull"),
                ("H", "PRs"),
                ("r/R", "repo/refresh"),
                ("B/S/L/D", "focus"),
            ],
            Pane::Branches => vec![
                ("Enter", "checkout"),
                ("c", "commit"),
                ("P/p", "push/pull"),
                ("r/R", "repo/refresh"),
                ("B/S/L/D", "focus"),
            ],
            Pane::Log => vec![
                ("Enter", "git show"),
                ("c", "commit"),
                ("P/p", "push/pull"),
                ("r/R", "repo/refresh"),
                ("B/S/L/D", "focus"),
            ],
            Pane::Diff => vec![
                ("vim motions", "scroll"),
                ("S", "back to status"),
                ("r/R", "repo/refresh"),
            ],
        }
    }

    fn help_sections(&self) -> Vec<HelpSection> {
        vec![
            HelpSection {
                title: "Git tab — navigation",
                bindings: vec![
                    ("r", "Open the repo dropdown (j/k/Enter/Esc inside)"),
                    ("R", "Refresh status / branches / log for the active repo"),
                    ("B / S / L / D", "Focus Branches, Status, Log, Diff"),
                    ("j / k", "Move cursor in the focused pane"),
                    ("Enter (Status)", "Show diff in the Diff pane"),
                    ("Enter (Log)", "Run `git show` for the selected commit"),
                ],
            },
            HelpSection {
                title: "Git tab — staging & commit",
                bindings: vec![
                    ("s", "Stage the file at the cursor (Status pane)"),
                    ("u", "Unstage"),
                    ("A", "Stage everything (`git add -A`)"),
                    ("U", "Unstage everything (`git restore --staged .`)"),
                    ("d", "Discard (y/N confirm)"),
                    ("c", "Commit — opens $EDITOR on .git/COMMIT_EDITMSG; on save, runs `git commit -F`"),
                ],
            },
            HelpSection {
                title: "Git tab — branches & remote",
                bindings: vec![
                    ("Enter (Branches)", "Check out the selected branch (y/N confirm if working tree is dirty)"),
                    ("P", "Push (`git push`)"),
                    ("p", "Pull (`git pull --ff-only`)"),
                ],
            },
            HelpSection {
                title: "Git tab — pull requests (requires `gh`)",
                bindings: vec![
                    ("H", "Open the PR popup (`gh pr list`)"),
                    ("Enter (in list)", "View detail (`gh pr view`)"),
                    ("a (in detail)", "Approve — opens $EDITOR for the body"),
                    ("c (in detail)", "Comment — opens $EDITOR for the body"),
                    ("o (in detail)", "Open in browser (`gh pr view --web`)"),
                    ("h / Backspace", "Back from detail to list"),
                    ("q / Esc", "Close the PR popup"),
                ],
            },
            HelpSection {
                title: "Git tab — out of v1 scope",
                bindings: vec![
                    ("stage hunks", "v2"),
                    ("interactive rebase / conflict resolve", "v2"),
                ],
            },
        ]
    }

    fn chat_context(&self) -> Option<ChatContext> {
        let repo = self.current_repo()?;
        let branch = self
            .branches
            .iter()
            .find(|b| b.current)
            .map(|b| b.name.as_str())
            .unwrap_or("(detached)");
        let summary = format!(
            "git: {} · branch {} · {} changed",
            repo.name,
            branch,
            self.status.len()
        );
        let mut attachments = Vec::new();
        match self.focus {
            Pane::Status => {
                if let Some(f) = self.status.get(self.status_cursor) {
                    attachments.push(Attachment::File {
                        path: repo.path.join(&f.path),
                        range: None,
                    });
                }
            }
            Pane::Log => {
                if let Some(c) = self.commits.get(self.log_cursor) {
                    attachments.push(Attachment::Text {
                        label: format!("commit {}: {}", c.sha_short, c.subject),
                        body: format!(
                            "{} · {} · {}\n{}",
                            c.sha_short, c.author, c.date, c.subject
                        ),
                    });
                }
            }
            _ => {}
        }
        Some(ChatContext {
            kind: "git",
            summary,
            attachments,
        })
    }
}

impl GitTab {
    fn render_header(&self, frame: &mut Frame, area: Rect) {
        let mut spans: Vec<Span<'static>> = Vec::new();
        let label = self
            .current_repo()
            .map(|r| format!(" repo: {} ▾ ", r.name))
            .unwrap_or_else(|| " (no repo) ".to_string());
        spans.push(Span::styled(
            label,
            Style::default()
                .fg(Color::Black)
                .bg(Color::LightMagenta)
                .bold(),
        ));
        spans.push(Span::raw("  "));
        let branch = self.branches.iter().find(|b| b.current);
        if let Some(b) = branch {
            spans.push(Span::styled(
                format!("branch: {}", b.name),
                Style::default().fg(Color::LightCyan),
            ));
        } else if !self.branches.is_empty() {
            spans.push(Span::styled(
                "branch: (detached)",
                Style::default().fg(Color::DarkGray),
            ));
        }
        spans.push(Span::raw("  "));
        if !self.status.is_empty() {
            spans.push(Span::styled(
                format!("● {}", self.status.len()),
                Style::default().fg(Color::LightYellow),
            ));
        }
        if self.in_flight > 0 {
            spans.push(Span::raw("  "));
            spans.push(Span::styled(
                "loading…",
                Style::default()
                    .fg(Color::DarkGray)
                    .add_modifier(Modifier::ITALIC),
            ));
        }
        frame.render_widget(Paragraph::new(Line::from(spans)), area);
    }

    fn render_panes(&mut self, frame: &mut Frame, area: Rect) {
        let cols = Layout::horizontal([
            Constraint::Percentage(22),
            Constraint::Percentage(28),
            Constraint::Fill(1),
        ])
        .split(area);

        let left = Layout::vertical([Constraint::Percentage(50), Constraint::Fill(1)])
            .split(cols[0]);

        self.render_branches(frame, left[0]);
        self.render_log(frame, left[1]);
        self.render_status(frame, cols[1]);
        self.render_diff(frame, cols[2]);
    }

    fn render_branches(&self, frame: &mut Frame, area: Rect) {
        let focused = self.focus == Pane::Branches;
        let items: Vec<ListItem> = self
            .branches
            .iter()
            .map(|b| {
                let mark = if b.current { "* " } else { "  " };
                let style = if b.current {
                    Style::default().fg(Color::LightGreen).bold()
                } else {
                    Style::default().fg(Color::Gray)
                };
                ListItem::new(Line::from(vec![
                    Span::styled(mark, style),
                    Span::styled(b.name.clone(), style),
                ]))
            })
            .collect();
        let block = pane_block(" Branches ", focused);
        let list = List::new(items).block(block).highlight_style(highlight(focused));
        let mut state = ListState::default();
        if !self.branches.is_empty() {
            state.select(Some(self.branch_cursor.min(self.branches.len() - 1)));
        }
        frame.render_stateful_widget(list, area, &mut state);
    }

    fn render_status(&self, frame: &mut Frame, area: Rect) {
        let focused = self.focus == Pane::Status;
        let staged = self.status.iter().filter(|f| f.is_staged()).count();
        let unstaged = self.status.iter().filter(|f| f.is_unstaged()).count();
        let title = format!(" Status  staged {staged} · unstaged {unstaged} ");
        let items: Vec<Row> = self
            .status
            .iter()
            .map(|f| {
                let (x_glyph, x_color) = staged_glyph(f.xy.0);
                let (y_glyph, y_color) = unstaged_glyph(f.xy.1);
                let (label, label_color) = state_label(f);
                let path_color = if f.is_unstaged() && !f.is_staged() {
                    Color::Gray
                } else if f.is_staged() && f.is_unstaged() {
                    Color::LightYellow
                } else if f.is_staged() {
                    Color::LightGreen
                } else {
                    Color::Gray
                };
                Row::new(vec![
                    // [X][Y] — left = index (staged), right = working tree.
                    Cell::from(Line::from(vec![
                        Span::styled(
                            x_glyph.to_string(),
                            Style::default().fg(x_color).bold(),
                        ),
                        Span::styled(
                            y_glyph.to_string(),
                            Style::default().fg(y_color).bold(),
                        ),
                    ])),
                    Cell::from(Span::styled(
                        label,
                        Style::default().fg(label_color),
                    )),
                    Cell::from(Span::styled(
                        f.path.clone(),
                        Style::default().fg(path_color),
                    )),
                ])
            })
            .collect();
        let widths = [
            Constraint::Length(2),
            Constraint::Length(11),
            Constraint::Fill(1),
        ];
        let table = Table::new(items, widths)
            .block(pane_block(&title, focused))
            .row_highlight_style(highlight(focused))
            .highlight_symbol("▌ ");
        let mut state = TableState::default();
        if !self.status.is_empty() {
            state.select(Some(self.status_cursor.min(self.status.len() - 1)));
        }
        frame.render_stateful_widget(table, area, &mut state);
    }

    fn render_log(&self, frame: &mut Frame, area: Rect) {
        let focused = self.focus == Pane::Log;
        let items: Vec<ListItem> = self
            .commits
            .iter()
            .map(|c| {
                let line = Line::from(vec![
                    Span::styled(
                        c.sha_short.clone(),
                        Style::default().fg(Color::LightYellow),
                    ),
                    Span::raw(" "),
                    Span::styled(c.subject.clone(), Style::default().fg(Color::Gray)),
                ]);
                ListItem::new(line)
            })
            .collect();
        let block = pane_block(" Log ", focused);
        let list = List::new(items).block(block).highlight_style(highlight(focused));
        let mut state = ListState::default();
        if !self.commits.is_empty() {
            state.select(Some(self.log_cursor.min(self.commits.len() - 1)));
        }
        frame.render_stateful_widget(list, area, &mut state);
    }

    fn render_diff(&mut self, frame: &mut Frame, area: Rect) {
        let focused = self.focus == Pane::Diff;
        // Use a thin block for focus styling, then render the buffer inside.
        let block = pane_block(&format!(" {} ", self.diff_label), focused);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        self.diff.render(frame, inner);
    }

    fn render_footer(&self, frame: &mut Frame, area: Rect) {
        let line = if let Some(confirm) = &self.pending_confirm {
            let prompt = match confirm {
                PendingConfirm::Discard(p) => format!("discard `{p}` ? "),
                PendingConfirm::Checkout(b) => {
                    format!("checkout `{b}` (working tree dirty) ? ")
                }
            };
            Line::from(vec![
                Span::styled(
                    format!(" {prompt}"),
                    Style::default().fg(Color::Black).bg(Color::LightRed).bold(),
                ),
                Span::raw("  "),
                Span::styled("y/N", Style::default().fg(Color::LightRed).bold()),
            ])
        } else {
            match (&self.last_status_msg, self.in_flight) {
                (Some(msg), _) => Line::from(Span::styled(
                    format!(" {msg}"),
                    Style::default().fg(Color::LightYellow),
                )),
                (None, n) if n > 0 => Line::from(Span::styled(
                    format!(" {n} task(s) running"),
                    Style::default().fg(Color::DarkGray),
                )),
                _ => Line::raw(""),
            }
        };
        frame.render_widget(Paragraph::new(line), area);
    }

    fn render_dropdown(&self, frame: &mut Frame, full: Rect) {
        let area = centered(full, 60, 60);
        frame.render_widget(Clear, area);
        let block = Block::default()
            .borders(Borders::ALL)
            .title(Span::styled(
                " select repo  (Esc cancels) ",
                Style::default().fg(Color::LightMagenta).bold(),
            ))
            .border_style(Style::default().fg(Color::LightMagenta));
        let inner = block.inner(area);
        frame.render_widget(block, area);

        let items: Vec<ListItem> = self
            .repos
            .iter()
            .map(|r| ListItem::new(display_label(r)))
            .collect();
        let list = List::new(items).highlight_style(
            Style::default()
                .fg(Color::Black)
                .bg(Color::LightMagenta)
                .add_modifier(Modifier::BOLD),
        );
        let mut state = ListState::default();
        if !self.repos.is_empty() {
            state.select(Some(self.dropdown_cursor.min(self.repos.len() - 1)));
        }
        frame.render_stateful_widget(list, inner, &mut state);
    }

    fn handle_pr_key(&mut self, code: KeyCode) {
        let Some(ui) = self.prs.as_mut() else { return };
        // Navigation common to both modes.
        match code {
            KeyCode::Esc => {
                if matches!(ui.mode, PrMode::Detail | PrMode::DetailLoading(_)) {
                    self.pr_back_to_list();
                } else {
                    self.close_prs();
                }
                return;
            }
            KeyCode::Char('q') => {
                self.close_prs();
                return;
            }
            _ => {}
        }
        match ui.mode {
            PrMode::Loading | PrMode::DetailLoading(_) => {
                // No interactions while waiting on gh.
            }
            PrMode::List => match code {
                KeyCode::Char('j') | KeyCode::Down => {
                    if !ui.list.is_empty() {
                        ui.cursor = (ui.cursor + 1) % ui.list.len();
                    }
                }
                KeyCode::Char('k') | KeyCode::Up => {
                    if !ui.list.is_empty() {
                        ui.cursor = (ui.cursor + ui.list.len() - 1) % ui.list.len();
                    }
                }
                KeyCode::Char('R') => {
                    ui.mode = PrMode::Loading;
                    self.dispatch(GitOp::PrList);
                }
                KeyCode::Enter | KeyCode::Char('l') => self.pr_open_selected(),
                _ => {}
            },
            PrMode::Detail => match code {
                KeyCode::Char('h') | KeyCode::Backspace => self.pr_back_to_list(),
                KeyCode::Char('a') => self.pr_start_action(PrActionKind::Approve),
                KeyCode::Char('c') => self.pr_start_action(PrActionKind::Comment),
                KeyCode::Char('o') => {
                    if let Some(detail) = ui.detail.as_ref() {
                        let number = detail.number;
                        let Some(repo) = self.current_repo().cloned() else { return };
                        let res = std::process::Command::new("gh")
                            .args(["pr", "view", &number.to_string(), "--web"])
                            .current_dir(&repo.path)
                            .status();
                        match res {
                            Ok(s) if s.success() => {
                                self.last_status_msg =
                                    Some(format!("PR #{number}: opened in browser"));
                            }
                            Ok(_) => {
                                self.last_status_msg =
                                    Some(format!("PR #{number}: gh pr view --web failed"));
                            }
                            Err(e) => {
                                self.last_status_msg = Some(format!("spawn gh: {e}"));
                            }
                        }
                    }
                }
                _ => {}
            },
        }
    }

    fn render_prs(&self, frame: &mut Frame, full: Rect) {
        let Some(ui) = self.prs.as_ref() else { return };
        let area = centered(full, 80, 80);
        frame.render_widget(Clear, area);
        let title = match &ui.mode {
            PrMode::Loading => " PRs · loading… ".to_string(),
            PrMode::List => format!(" PRs · {} open ", ui.list.len()),
            PrMode::DetailLoading(n) => format!(" PR #{n} · loading… "),
            PrMode::Detail => match ui.detail.as_ref() {
                Some(d) => format!(" PR #{} · {} ", d.number, d.title),
                None => " PR ".to_string(),
            },
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .title(Span::styled(
                title,
                Style::default().fg(Color::LightMagenta).bold(),
            ))
            .border_style(Style::default().fg(Color::LightMagenta));
        let inner = block.inner(area);
        frame.render_widget(block, area);

        let footer_text = match ui.mode {
            PrMode::Loading | PrMode::DetailLoading(_) => "Esc closes",
            PrMode::List => "j/k select · Enter open · R refresh · q/Esc close",
            PrMode::Detail => "a approve · c comment · o open in browser · h/Esc back",
        };
        let v = Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).split(inner);
        match &ui.mode {
            PrMode::Loading => {
                let p = Paragraph::new("running `gh pr list`…")
                    .style(Style::default().fg(Color::DarkGray));
                frame.render_widget(p, v[0]);
            }
            PrMode::DetailLoading(n) => {
                let p = Paragraph::new(format!("running `gh pr view {n}`…"))
                    .style(Style::default().fg(Color::DarkGray));
                frame.render_widget(p, v[0]);
            }
            PrMode::List => {
                if ui.list.is_empty() {
                    let msg = if let Some(err) = &ui.last_error {
                        format!("error: {err}")
                    } else {
                        "no open PRs".to_string()
                    };
                    let p =
                        Paragraph::new(msg).style(Style::default().fg(Color::DarkGray));
                    frame.render_widget(p, v[0]);
                } else {
                    let rows: Vec<Row> = ui
                        .list
                        .iter()
                        .map(|p| {
                            Row::new(vec![
                                Cell::from(Span::styled(
                                    format!("#{}", p.number),
                                    Style::default().fg(Color::LightYellow).bold(),
                                )),
                                Cell::from(Span::styled(
                                    p.state.clone(),
                                    Style::default().fg(Color::DarkGray),
                                )),
                                Cell::from(Span::styled(
                                    p.title.clone(),
                                    Style::default().fg(Color::Gray),
                                )),
                                Cell::from(Span::styled(
                                    p.author.login.clone(),
                                    Style::default().fg(Color::DarkGray),
                                )),
                                Cell::from(Span::styled(
                                    p.head_ref.clone(),
                                    Style::default().fg(Color::LightCyan),
                                )),
                            ])
                        })
                        .collect();
                    let widths = [
                        Constraint::Length(7),
                        Constraint::Length(8),
                        Constraint::Fill(1),
                        Constraint::Length(20),
                        Constraint::Length(28),
                    ];
                    let table = Table::new(rows, widths)
                        .row_highlight_style(highlight(true))
                        .highlight_symbol("▌ ");
                    let mut state = TableState::default();
                    state.select(Some(ui.cursor.min(ui.list.len() - 1)));
                    frame.render_stateful_widget(table, v[0], &mut state);
                }
            }
            PrMode::Detail => {
                if let Some(d) = ui.detail.as_ref() {
                    let mut text = String::new();
                    text.push_str(&format!(
                        "#{} · {} · @{} · {}\n",
                        d.number, d.state, d.author.login, d.head_ref
                    ));
                    text.push('\n');
                    if !d.body.trim().is_empty() {
                        text.push_str(&d.body);
                        text.push_str("\n\n");
                    }
                    if !d.comments.is_empty() {
                        text.push_str("--- comments ---\n\n");
                        for c in &d.comments {
                            text.push_str(&format!("@{}:\n{}\n\n", c.author.login, c.body));
                        }
                    }
                    let p = Paragraph::new(text).wrap(Wrap { trim: false });
                    frame.render_widget(p, v[0]);
                }
            }
        }
        let footer = Paragraph::new(footer_text).style(Style::default().fg(Color::DarkGray));
        frame.render_widget(footer, v[1]);
    }
}

fn render_error(frame: &mut Frame, area: Rect, msg: &str) {
    let block = Block::default()
        .borders(Borders::ALL)
        .title(Span::styled(
            " Git ",
            Style::default().fg(Color::LightRed).bold(),
        ))
        .border_style(Style::default().fg(Color::LightRed));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let lines = vec![
        Line::raw(""),
        Line::from(Span::styled(
            "▲ Git tab unavailable",
            Style::default().fg(Color::LightRed).bold(),
        )),
        Line::raw(""),
        Line::from(Span::styled(
            msg.to_string(),
            Style::default().fg(Color::Gray),
        )),
        Line::raw(""),
        Line::from(Span::styled(
            "Add roots under [git] in ~/.kludge/config.toml, then press `r` to rescan.",
            Style::default().fg(Color::DarkGray),
        )),
    ];
    frame.render_widget(
        Paragraph::new(lines).wrap(Wrap { trim: false }),
        centered(inner, 80, 60),
    );
}

fn pane_block(title: &str, focused: bool) -> Block<'static> {
    let color = if focused {
        Color::LightMagenta
    } else {
        Color::DarkGray
    };
    let title_style = if focused {
        Style::default().fg(color).bold()
    } else {
        Style::default().fg(color)
    };
    Block::default()
        .borders(Borders::ALL)
        .title(Span::styled(title.to_string(), title_style))
        .border_style(Style::default().fg(color))
}

fn highlight(focused: bool) -> Style {
    if focused {
        Style::default()
            .fg(Color::Black)
            .bg(Color::LightMagenta)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().bg(Color::DarkGray).fg(Color::Gray)
    }
}

/// Glyph + color for the index (staged) column. Green when something is
/// staged, dim grey when blank — so a quick scan of the left column tells
/// you what `git commit` would actually pick up.
fn staged_glyph(c: char) -> (char, Color) {
    match c {
        ' ' | '.' => ('·', Color::DarkGray),
        '?' => ('·', Color::DarkGray),
        '!' => ('·', Color::DarkGray),
        'M' => ('M', Color::LightGreen),
        'A' => ('A', Color::LightGreen),
        'D' => ('D', Color::LightGreen),
        'R' => ('R', Color::LightGreen),
        'C' => ('C', Color::LightGreen),
        'U' => ('U', Color::LightRed),
        other => (other, Color::LightGreen),
    }
}

/// Glyph + color for the working-tree (unstaged) column. Yellow / red so
/// uncommitted noise is visible. Untracked uses `?` magenta.
fn unstaged_glyph(c: char) -> (char, Color) {
    match c {
        ' ' | '.' => ('·', Color::DarkGray),
        'M' => ('M', Color::LightYellow),
        'D' => ('D', Color::LightRed),
        'A' => ('A', Color::LightCyan),
        'R' => ('R', Color::LightCyan),
        '?' => ('?', Color::LightMagenta),
        '!' => ('!', Color::DarkGray),
        'U' => ('U', Color::LightRed),
        other => (other, Color::LightYellow),
    }
}

/// Short human label for the row's overall state.
fn state_label(f: &FileStatus) -> (String, Color) {
    let staged = f.is_staged();
    let unstaged = f.is_unstaged();
    match (staged, unstaged, f.kind) {
        (_, _, StatusKind::Untracked) => ("untracked".to_string(), Color::LightMagenta),
        (_, _, StatusKind::Conflict) => ("conflict".to_string(), Color::LightRed),
        (_, _, StatusKind::Ignored) => ("ignored".to_string(), Color::DarkGray),
        (true, true, _) => ("staged+mod".to_string(), Color::LightYellow),
        (true, false, _) => ("staged".to_string(), Color::LightGreen),
        (false, true, _) => ("unstaged".to_string(), Color::Gray),
        (false, false, _) => ("·".to_string(), Color::DarkGray),
    }
}

fn centered(area: Rect, percent_x: u16, percent_y: u16) -> Rect {
    let v = Layout::vertical([Constraint::Percentage(percent_y)])
        .flex(Flex::Center)
        .split(area)[0];
    Layout::horizontal([Constraint::Percentage(percent_x)])
        .flex(Flex::Center)
        .split(v)[0]
}

#[allow(dead_code)]
fn _silence(_: FileStatus, _: Branch, _: Commit) {}
