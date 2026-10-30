use std::{
    path::{Path, PathBuf},
    process::Stdio,
};

use serde::Deserialize;
use tokio::process::Command;

// The session's child environment (its active profile's `env` part) for
// every `git` / `gh` this module spawns. The Git tab runs these on the
// shared runtime, so the env rides along as a task-local around each
// spawned future ([`with_child_env`]) - and as a thread-local around the
// blocking `gh` helpers ([`with_sync_child_env`]). Outside either scope
// (tests, other callers) nothing is added.
tokio::task_local! {
    static CHILD_ENV: Vec<(String, String)>;
}

thread_local! {
    static SYNC_CHILD_ENV: std::cell::RefCell<Vec<(String, String)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Run `f` with `env` as the child environment of every command this
/// module spawns inside it (see `kludge_tab_api::apply_env`).
pub async fn with_child_env<F: std::future::Future>(env: Vec<(String, String)>, f: F) -> F::Output {
    CHILD_ENV.scope(env, f).await
}

/// [`with_child_env`] for the blocking helpers: `env` applies to what
/// `f` spawns on this thread.
pub fn with_sync_child_env<R>(env: Vec<(String, String)>, f: impl FnOnce() -> R) -> R {
    let prev = SYNC_CHILD_ENV.with(|c| c.replace(env));
    let out = f();
    SYNC_CHILD_ENV.with(|c| c.replace(prev));
    out
}

/// The child env in scope here (task-local first, then thread-local):
/// capture it before handing work to `spawn_blocking`.
pub fn current_child_env() -> Vec<(String, String)> {
    CHILD_ENV
        .try_with(Clone::clone)
        .unwrap_or_else(|_| SYNC_CHILD_ENV.with(|c| c.borrow().clone()))
}

/// An async `program` with the child env in scope applied.
pub fn spawn_cmd(program: &str) -> Command {
    let mut c = Command::new(program);
    kludge_tab_api::apply_env(c.as_std_mut(), &current_child_env());
    c
}

/// A blocking `program` with the child env in scope applied.
pub fn spawn_std(program: &str) -> std::process::Command {
    let mut c = std::process::Command::new(program);
    kludge_tab_api::apply_env(&mut c, &current_child_env());
    c
}

/// A command's output made readable as plain lines: ANSI escapes (CSI,
/// OSC) and other control characters dropped, a line a `\r` redrew
/// (a progress meter) kept as it ended, trailing blanks trimmed.
pub fn clean_output(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\x1b' => match it.next() {
                Some('[') => {
                    for c in it.by_ref() {
                        if ('\x40'..='\x7e').contains(&c) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    while let Some(c) = it.next() {
                        if c == '\x07' {
                            break;
                        }
                        if c == '\x1b' {
                            if it.peek() == Some(&'\\') {
                                it.next();
                            }
                            break;
                        }
                    }
                }
                _ => {}
            },
            '\n' | '\t' | '\r' => out.push(c),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out.lines()
        .map(|l| l.rsplit('\r').next().unwrap_or(l).trim_end())
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

/// `exit N`, or `signal N` when a signal ended the process.
pub fn exit_label(status: &std::process::ExitStatus) -> String {
    if let Some(c) = status.code() {
        return format!("exit {c}");
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(s) = status.signal() {
            return format!("signal {s}");
        }
    }
    "signal".to_string()
}

/// The whole report of a failed `what` (`git commit`, `gh pr create`)
/// when its output runs to more than one line: `<what> failed (exit
/// N)`, then stdout, then stderr, each [`clean_output`]. `None` for one
/// line or none, so a caller keeps its one-line message.
pub fn full_failure(
    what: &str,
    status: &std::process::ExitStatus,
    stdout: &str,
    stderr: &str,
) -> Option<String> {
    let (out, err) = (clean_output(stdout), clean_output(stderr));
    let n = out
        .lines()
        .chain(err.lines())
        .filter(|l| !l.trim().is_empty())
        .count();
    if n < 2 {
        return None;
    }
    let mut s = format!("{what} failed ({})", exit_label(status));
    for part in [out, err] {
        if !part.is_empty() {
            s.push('\n');
            s.push_str(&part);
        }
    }
    Some(s)
}

/// A failed `what`'s message: [`full_failure`] when the output has
/// several lines, else `<what> failed: <the line>`, or `<what> failed
/// (exit N)` with no output at all.
pub fn failure_text(
    what: &str,
    status: &std::process::ExitStatus,
    stdout: &str,
    stderr: &str,
) -> String {
    if let Some(s) = full_failure(what, status, stdout, stderr) {
        return s;
    }
    let (out, err) = (clean_output(stdout), clean_output(stderr));
    let line = if err.is_empty() { out } else { err };
    if line.is_empty() {
        format!("{what} failed ({})", exit_label(status))
    } else {
        format!("{what} failed: {line}")
    }
}

/// [`failure_text`] over a finished [`std::process::Output`].
pub fn output_failure(what: &str, out: &std::process::Output) -> String {
    failure_text(
        what,
        &out.status,
        &String::from_utf8_lossy(&out.stdout),
        &String::from_utf8_lossy(&out.stderr),
    )
}

/// One file in `git status --porcelain=v2 -z` output. `kind` is the
/// "more interesting" of the X/Y pair (used for the overall row label);
/// `xy` keeps both raw glyphs so the UI can render staged vs unstaged
/// distinctly (left glyph = index, right glyph = working tree).
#[derive(Clone, Debug)]
pub struct FileStatus {
    pub path: String,
    pub kind: StatusKind,
    /// (staged, unstaged) — each char is one of ` MADRUC?!` mirroring
    /// `git status --porcelain` conventions.
    pub xy: (char, char),
}

impl FileStatus {
    pub fn is_staged(&self) -> bool {
        !matches!(self.xy.0, ' ' | '.' | '?' | '!')
    }

    pub fn is_unstaged(&self) -> bool {
        !matches!(self.xy.1, ' ' | '.')
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusKind {
    Modified,
    Added,
    Deleted,
    Renamed,
    Untracked,
    Ignored,
    Conflict,
    Other,
}

/// One local or remote branch (`ops::branch::parse_branches`).
#[derive(Clone, Debug, Default)]
pub struct Branch {
    /// Short name: `main`, or `origin/main` for a remote branch.
    pub name: String,
    pub current: bool,
    /// Under `refs/remotes/` (listed under the `remotes/` fold).
    pub remote: bool,
    /// `%(upstream:short)`, when one is set.
    pub upstream: Option<String>,
    /// Ahead / behind the upstream (`%(upstream:track)`).
    pub ahead: u32,
    pub behind: u32,
    /// The upstream is gone (deleted on the remote, pruned).
    pub gone: bool,
}

/// One Log row: a commit, or (empty `sha_short`) a graph connector line.
#[derive(Clone, Debug, Default)]
pub struct Commit {
    pub sha_short: String,
    /// The full id (empty on a connector row).
    pub sha: String,
    pub subject: String,
    pub author: String,
    pub date: String,
    /// The `--graph` prefix (`*`, `| *`, `|\`), ASCII.
    pub graph: String,
    /// `%D` decorations: `HEAD -> main, origin/main, tag: v1`.
    pub refs: String,
}

impl Commit {
    /// A graph connector row (no commit; the cursor skips it).
    pub fn is_connector(&self) -> bool {
        self.sha_short.is_empty()
    }

    /// The full id when known, else the short one.
    pub fn sha_or_short(&self) -> String {
        if self.sha.is_empty() {
            self.sha_short.clone()
        } else {
            self.sha.clone()
        }
    }
}

/// One async git task the Git tab dispatches to the runtime. The result
/// comes back via [`GitOutcome`] on the tab's channel.
#[derive(Clone, Debug)]
pub enum GitOp {
    Refresh,
    LoadDiff { path: String, staged: bool },
    LoadShow { sha: String },
    Stage(String),
    Unstage(String),
    StageAll,
    UnstageAll,
    Discard(String),
    /// The Status pane's marks: `s` stages them (`git add -- <paths>`).
    StageMany(Vec<String>),
    /// The marks' `u`: unstage them (`restore --staged`, else `reset`).
    UnstageMany(Vec<String>),
    /// The marks' `d`: restore `tracked` from the index, delete
    /// `untracked` ([`discard_paths`]).
    DiscardMany {
        tracked: Vec<String>,
        untracked: Vec<String>,
    },
    Checkout(String),
    /// `P`'s popup: push `branch` in `mode`.
    PushWith {
        mode: crate::ops::remote::PushMode,
        branch: String,
    },
    /// `p`'s popup: pull in `mode`.
    PullWith(crate::ops::remote::PullMode),
    /// `p`'s popup, a base choice: merge `base_ref` in or rebase onto it
    /// (`ops::remote::sync_base`); conflicts come back as
    /// `GitOutcome::Conflict`.
    SyncBase {
        mode: crate::ops::remote::PullMode,
        base_ref: String,
    },
    /// `f` in Branches: `git fetch --all --prune`.
    Fetch,
    /// A branch write (`n` / `d` / `D` / `R` / `u` / remote checkout /
    /// detached checkout): run `args`, report `ok`.
    BranchWrite {
        args: Vec<String>,
        ok: String,
    },
    /// `m` / `b` in Branches: a merge or rebase; conflicts come back as
    /// `GitOutcome::Conflict`.
    Integrate {
        args: Vec<String>,
        what: String,
    },
    /// `a` / `A` in Status: is HEAD pushed? -> `GitOutcome::AmendChecked`.
    AmendCheck {
        edit: bool,
    },
    /// `git commit --amend` with `msg_file`, or `--no-edit` (`None`).
    Amend {
        msg_file: Option<PathBuf>,
    },
    /// `r` in Log: fetch `sha`'s message -> `GitOutcome::RewordMessage`.
    RewordLoad {
        sha: String,
    },
    /// Give `sha` the message in `msg_file` (`ops::commit::reword`).
    Reword {
        sha: String,
        msg_file: PathBuf,
    },
    /// Reload the Log pane: the first `limit` rows of `query`.
    LoadLog {
        query: crate::ops::log::LogQuery,
        limit: usize,
    },
    /// Reverse-apply `patch` to the work tree (discard a hunk / lines).
    DiscardPatch {
        patch: String,
    },
    PrList,
    PrView(u64),
    /// `n` (PR popup / PRs pane): resolve the current branch against its
    /// base (`ops::pr::pr_range`) -> `GitOutcome::PrRange`.
    PrRange,
    /// Fetch a PR's cumulative diff via `gh pr diff <n>` and route it
    /// through `GitOutcome::Diff` so the Diff pane renders it (folding
    /// + scrolling for free). Used by `D` in the PR detail view.
    LoadPrDiff(u64),
    /// `git stash list` — refresh the stash popup's list.
    StashList,
    /// `git stash show -p stash@{idx}` — diff for the detail view.
    StashShow(usize),
    /// `git stash push` with the popup's message and flags.
    StashPush(crate::ops::stash::PushOpts),
    /// `git stash pop|apply|drop stash@{idx}` — the cursor's entry.
    StashEntry {
        verb: &'static str,
        idx: usize,
    },
    /// Rename `stash@{idx}` (drop + store with the new message).
    StashRename {
        idx: usize,
        message: String,
    },
    /// Pipe `patch` to `git apply --cached` (and `--reverse` when
    /// `reverse` is true). Used by hunk-level staging from the
    /// Diff pane: `s` stages forward, `u` unstages.
    ApplyPatch { patch: String, reverse: bool },
    /// `git blame <file>` — pre-formatted output for the popup.
    /// `gb` chord in the Diff pane dispatches this.
    Blame { file: String },
    /// `git log --reverse --pretty=%h%x00%s <base>..HEAD` — the list of
    /// commits the user is about to rebase. The popup turns each row
    /// into a planner entry (pick / squash / drop / …) before running
    /// the rebase.
    RebaseCandidates { base_sha: String },
    /// Run `git rebase --interactive <base>` using `GIT_SEQUENCE_EDITOR`
    /// to inject our pre-built todo file (so the user never sees vim).
    /// `GIT_EDITOR=true` auto-accepts squash / fixup combined messages
    /// — full reword support comes later via the inline editor modal.
    RebaseExecute { base_sha: String, todo: String },
    /// `Y`: `<what> --continue` for what is in progress (`rebase` /
    /// `merge` / `cherry-pick` / `revert`).
    Continue(&'static str),
    /// `N`: `<what> --abort`.
    Abort(&'static str),
    /// `gh api repos/{owner}/{repo}/pulls/<n>/comments` — fetch the
    /// flat list of review comments for the PR. The UI groups by
    /// path + position and threads via `in_reply_to`.
    PrReviewThreads(u64),
    /// `gh api -X POST … /comments/{id}/replies -F body=…` — post a
    /// reply on an existing review-comment thread. `body_file` is
    /// stripped (HTML `<` / `#` comments removed) the same way commit
    /// / approve flows do.
    PrReviewReply {
        number: u64,
        in_reply_to_id: u64,
        body_file: PathBuf,
    },
    /// The ship pipeline's commands (`ProjectProfile`).
    ShipCommands {
        token: u64,
    },
    /// Fetch what a writing step's stop shows.
    ShipPrepare {
        token: u64,
        step: crate::ship::Step,
        files: Vec<String>,
    },
    /// Run one pipeline step's process, its output streamed back.
    ShipRun {
        token: u64,
        step: crate::ship::Step,
        program: String,
        args: Vec<String>,
    },
    /// A PR review write through `gh` (`ops::pr`): its answer comes back
    /// as `GitOutcome::Gh` tagged with `then`.
    Gh {
        program: &'static str,
        args: Vec<String>,
        then: GhThen,
    },
    /// `v` in Log: revert `sha` (`ops::commit::revert`; conflicts come
    /// back as `GitOutcome::Conflict`).
    Revert {
        sha: String,
    },
    /// `Z` in Log: HEAD's reflog -> `GitOutcome::Reflog`.
    LoadReflog,
    /// A list popup's rows (tags / worktrees / submodules).
    LoadList(crate::views::ListKind),
    /// `p` in the tag list: push one tag to the default remote.
    PushTag {
        name: String,
    },
    /// A bisect command (`start` / `good` / `bad` / `skip` / `reset`).
    Bisect {
        args: Vec<String>,
    },
    /// A `[git] commands` entry, its placeholders already filled in.
    Custom {
        name: String,
        command: String,
    },
}

/// What a `GitOp::Gh` was for, so its answer lands in the right place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GhThen {
    /// An inline comment posted on its own: say `msg`.
    Posted(String),
    /// A review on PR `number` went out: the drafts are spent.
    ReviewSubmitted { number: u64, msg: String },
    /// A thread of PR `number` was resolved / unresolved: re-list them.
    ThreadToggled { number: u64 },
    /// `gh pr view --web` for PR `number`.
    Browser { number: u64 },
    /// A `gh` write that changed the repo (PR checkout / merge): say
    /// `msg` and refresh (the PR pane too when `prs`).
    Wrote { msg: String, prs: bool },
}

#[derive(Debug)]
pub enum GitOutcome {
    /// Branches + status from a `Refresh`; its Log page arrives on its
    /// own (`LogPage { refresh: true }`), so a slow graph never holds
    /// the Status pane back.
    Refreshed {
        branches: Vec<Branch>,
        status: Vec<FileStatus>,
    },
    Diff {
        label: String,
        body: String,
    },
    /// Generic success message from a write op (stage/commit/push/etc).
    /// The Git tab follows up with a Refresh.
    Done(String),
    Error(String),
    /// A `Refresh`'s branches / status failed: an `Error` that also ends
    /// the refresh in flight.
    RefreshFailed(String),
    PrList(Vec<Pr>),
    PrDetail(PrDetail),
    StashList(Vec<Stash>),
    /// Pre-formatted `git blame <file>` lines. Each entry is one
    /// raw output line (no trailing newline).
    Blame { file: String, lines: Vec<String> },
    /// List of (short sha, subject) the user is rebasing. Order is
    /// oldest → newest (matches what `git rebase -i` writes into the
    /// todo file).
    RebaseCandidates { base_sha: String, commits: Vec<RebaseCommit> },
    /// Flat list of review comments for a PR. Order is GitHub-default
    /// (creation time ascending). The UI groups by path + position
    /// and renders threads via `in_reply_to`.
    PrReviewThreads {
        number: u64,
        comments: Vec<PrReviewComment>,
        /// First comment id -> (GraphQL thread id, resolved); empty when
        /// the GraphQL listing failed (then `x` can't resolve).
        states: std::collections::HashMap<u64, (String, bool)>,
    },
    /// Open PRs for the default view's PR pane (`gh pr list --json`).
    PrPane(Result<Vec<Pr>, String>),
    /// `PrRange`'s answer: the review a new PR is written from opens on it.
    PrRange(Result<crate::ops::pr::PrRange, String>),
    /// `git stash list` for the always-visible Stashes pane.
    StashPane(Vec<Stash>),
    /// `(ahead, behind)` of the current branch vs its upstream.
    AheadBehind(Option<(u32, u32)>),
    /// HEAD's branch against the base branch (`base_sync`).
    BaseSync(Option<BaseSync>),
    /// What is in progress (`rebase` / `merge` / `cherry-pick`).
    InProgress(Option<&'static str>),
    /// `AmendCheck`'s answer, with HEAD's message for the editor.
    AmendChecked {
        edit: bool,
        pushed: bool,
        message: String,
    },
    /// `RewordLoad`'s answer.
    RewordMessage {
        sha: String,
        message: Result<String, String>,
    },
    /// `LoadLog`'s answer, or a `Refresh`'s Log page (`refresh`); rows
    /// for a query / limit that changed since are dropped.
    LogPage {
        query: crate::ops::log::LogQuery,
        limit: usize,
        rows: Result<Vec<Commit>, String>,
        refresh: bool,
    },
    /// A merge / rebase / pull / reword stopped on conflicts: the tab
    /// refreshes and opens the conflicts review on the first conflict.
    Conflict(String),
    /// A worktree discard landed: refresh and reload the Preview.
    Discarded(Result<String, String>),
    /// A stage / unstage / discard of the Status pane's marks landed:
    /// success clears the marks; either way the panes refresh.
    MarksDone(Result<String, String>),
    /// The review view's file list (numstat + viewed marks). `token`
    /// names the review it was fetched for; stale ones are dropped.
    ReviewListed {
        token: u64,
        result: Result<crate::review::Listing, String>,
    },
    /// Computed diffs for some of the review's files: `(file index,
    /// section generation, diff)`.
    ReviewDiffs {
        token: u64,
        diffs: Vec<(
            usize,
            u32,
            Result<std::sync::Arc<crate::review::FileDiff>, String>,
        )>,
    },
    /// A review-view stage / unstage finished; carries the file's
    /// re-listed entry (None when it no longer differs).
    ReviewApplied {
        token: u64,
        file: usize,
        result: Result<(String, Option<crate::review::FileEntry>), String>,
    },
    /// A review-view whole-file or stage-all / unstage-all write finished:
    /// the review re-lists, the Status pane refreshes.
    ReviewStaged {
        token: u64,
        result: Result<String, String>,
    },
    /// The ship pipeline's commands resolved.
    ShipCommands {
        token: u64,
        commands: crate::ship::Commands,
    },
    /// A writing step's stop content (or why it can't run).
    ShipPrepared {
        token: u64,
        step: crate::ship::Step,
        result: Result<crate::ship::Prepared, String>,
    },
    /// One line of a running step's output (not counted in `in_flight`).
    ShipOutput {
        token: u64,
        step: crate::ship::Step,
        line: String,
    },
    /// A step's process exited: its whole output, `Err` on failure.
    ShipDone {
        token: u64,
        step: crate::ship::Step,
        result: Result<String, String>,
    },
    /// A `GitOp::Gh`'s answer: stdout, or gh's error verbatim.
    Gh {
        then: GhThen,
        result: Result<String, String>,
    },
    /// `LoadReflog`'s answer.
    Reflog(Result<Vec<crate::ops::reflog::Entry>, String>),
    /// `LoadList`'s answer.
    ListLoaded {
        kind: crate::views::ListKind,
        result: Result<crate::views::ListData, String>,
    },
    /// A bisect command's report.
    Bisect(Result<crate::ops::bisect::Report, String>),
    /// Every refresh: the commit under test while a bisect is in
    /// progress (`None`: no bisect).
    BisectActive(Option<String>),
    /// A custom command finished: its output (`Err` on a failure).
    CustomDone {
        name: String,
        result: Result<String, String>,
    },
}

/// One commit in a planned interactive-rebase batch.
#[derive(Clone, Debug)]
pub struct RebaseCommit {
    /// Short (8-char) sha — same format `git rebase -i` writes.
    pub sha_short: String,
    pub subject: String,
}

/// One row in `git stash list`. The format we parse is:
///
/// ```text
/// stash@{0}: WIP on main: abc1234 some commit subject
/// stash@{1}: On feature/x: my custom message
/// ```
#[derive(Clone, Debug)]
pub struct Stash {
    /// Zero-based index — matches `stash@{idx}` and the position in
    /// `git stash list`'s output.
    pub idx: usize,
    /// Branch name from the entry's "WIP on <branch>" / "On <branch>"
    /// prefix. Empty if parsing failed (shows as `?` in the UI).
    pub branch: String,
    /// Free-form label after the second `:`. Either the commit
    /// subject (for WIP stashes) or the user's `-m <msg>`.
    pub message: String,
}

/// Run `git status --porcelain=v2 -z` and return one `FileStatus` per
/// changed entry. Returns Err on spawn / non-zero / decode failure.
pub async fn status(repo: PathBuf) -> Result<Vec<FileStatus>, String> {
    let out = spawn_cmd("git")
        .args(["status", "--porcelain=v2", "-z", "--untracked-files=all"])
        .current_dir(&repo)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("spawn git: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git status failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(parse_status_z(&out.stdout))
}

fn parse_status_z(bytes: &[u8]) -> Vec<FileStatus> {
    let mut out = Vec::new();
    // porcelain=v2 -z: records separated by NUL. Records starting with '1'
    // are tracked changes; '2' renames/copies; 'u' unmerged; '?' untracked;
    // '!' ignored. Path is the last whitespace-separated field on the record.
    let mut i = 0;
    while i < bytes.len() {
        let end = bytes[i..]
            .iter()
            .position(|b| *b == 0)
            .map(|p| i + p)
            .unwrap_or(bytes.len());
        let record = &bytes[i..end];
        i = end + 1;
        if record.is_empty() {
            continue;
        }
        let s = String::from_utf8_lossy(record);
        let lead = record[0] as char;
        let (kind, path, xy) = match lead {
            '?' => (StatusKind::Untracked, s[2..].to_string(), ('?', '?')),
            '!' => (StatusKind::Ignored, s[2..].to_string(), ('!', '!')),
            'u' => {
                let path = s.split_whitespace().last().unwrap_or("").to_string();
                let xy = parse_xy(&s[2..4]);
                (StatusKind::Conflict, path, xy)
            }
            '1' => {
                // 1 XY <sub> <mH> <mI> <mW> <hH> <hI> <path>
                let path = s.splitn(9, ' ').nth(8).unwrap_or("").to_string();
                let xy_str = &s[2..4];
                (status_from_xy(xy_str), path, parse_xy(xy_str))
            }
            '2' => {
                // 2 XY <sub> <mH> <mI> <mW> <hH> <hI> <X><score> <path>\t<orig>
                let xy_str = &s[2..4];
                let payload = s.splitn(10, ' ').nth(9).unwrap_or("");
                let path = payload.split('\t').next().unwrap_or("").to_string();
                // The renamed-from path is the next NUL-terminated record;
                // skip it so it doesn't show up as its own row.
                let next_end = bytes[i..]
                    .iter()
                    .position(|b| *b == 0)
                    .map(|p| i + p)
                    .unwrap_or(bytes.len());
                i = next_end + 1;
                (StatusKind::Renamed, path, parse_xy(xy_str))
            }
            _ => (StatusKind::Other, s.into_owned(), (' ', ' ')),
        };
        out.push(FileStatus { path, kind, xy });
    }
    out
}

fn parse_xy(s: &str) -> (char, char) {
    let bytes = s.as_bytes();
    let x = bytes.first().copied().unwrap_or(b' ') as char;
    let y = bytes.get(1).copied().unwrap_or(b' ') as char;
    // Porcelain v2 uses '.' for "unmodified"; UI treats it like a blank.
    let norm = |c: char| if c == '.' { ' ' } else { c };
    (norm(x), norm(y))
}

fn status_from_xy(xy: &str) -> StatusKind {
    let bytes = xy.as_bytes();
    let x = bytes.first().copied().unwrap_or(b' ') as char;
    let y = bytes.get(1).copied().unwrap_or(b' ') as char;
    // Prefer the "more interesting" status: any non-space wins.
    let pick = if x != '.' && x != ' ' { x } else { y };
    match pick {
        'M' => StatusKind::Modified,
        'A' => StatusKind::Added,
        'D' => StatusKind::Deleted,
        'R' => StatusKind::Renamed,
        'U' => StatusKind::Conflict,
        _ => StatusKind::Other,
    }
}

/// Local and remote branches with ahead / behind (`ops::branch`).
pub async fn branches(repo: PathBuf) -> Result<Vec<Branch>, String> {
    crate::ops::branch::list(&repo).await
}

pub async fn diff_file(repo: PathBuf, path: String, staged: bool) -> Result<String, String> {
    let mut args: Vec<&str> = vec!["diff", "--no-color"];
    if staged {
        args.push("--staged");
    }
    let pathstr = path.clone();
    args.push("--");
    args.push(&pathstr);
    let out = spawn_cmd("git")
        .args(&args)
        .current_dir(&repo)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("spawn git: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git diff failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub async fn show(repo: PathBuf, sha: String) -> Result<String, String> {
    let out = spawn_cmd("git")
        .args(["show", "--no-color", &sha])
        .current_dir(&repo)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("spawn git: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git show failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Generic helper: run `git <args...>` in `repo` and return stdout on
/// success, formatted error on failure. Used by the v1 write ops.
async fn run_git(repo: &PathBuf, args: &[&str]) -> Result<String, String> {
    let out = spawn_cmd("git")
        .args(args)
        .current_dir(repo)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("spawn git: {e}"))?;
    if !out.status.success() {
        let what = format!("git {}", args.first().copied().unwrap_or(""));
        return Err(output_failure(&what, &out));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub async fn stage(repo: PathBuf, path: String) -> Result<String, String> {
    run_git(&repo, &["add", "--", &path]).await?;
    Ok(format!("staged {path}"))
}

pub async fn unstage(repo: PathBuf, path: String) -> Result<String, String> {
    // `git restore --staged` works on >=2.23; fall back to `reset HEAD` for
    // older installs.
    if run_git(&repo, &["restore", "--staged", "--", &path]).await.is_err() {
        run_git(&repo, &["reset", "HEAD", "--", &path]).await?;
    }
    Ok(format!("unstaged {path}"))
}

/// `git add -A`; says how many files are staged afterwards.
pub async fn stage_all(repo: PathBuf) -> Result<String, String> {
    run_git(&repo, &["add", "-A"]).await?;
    let out = run_git(&repo, &["diff", "--cached", "--name-only", "-z"]).await?;
    let n = out.split('\0').filter(|p| !p.is_empty()).count();
    Ok(format!(
        "staged all ({n} file{})",
        if n == 1 { "" } else { "s" }
    ))
}

/// Unstage everything: `restore --staged .`, else `reset HEAD`, else
/// (no commit yet, so no HEAD) `rm -r --cached .`.
pub async fn unstage_all(repo: PathBuf) -> Result<String, String> {
    if run_git(&repo, &["restore", "--staged", "."]).await.is_err()
        && run_git(&repo, &["reset", "-q", "HEAD"]).await.is_err()
    {
        run_git(
            &repo,
            &["rm", "-r", "-q", "--cached", "--ignore-unmatch", "."],
        )
        .await?;
    }
    Ok("unstaged all".to_string())
}

pub async fn discard(repo: PathBuf, path: String) -> Result<String, String> {
    // For tracked files: restore from index/HEAD.
    // For untracked files: rm them.
    let abs = repo.join(&path);
    if abs.exists() {
        // Try restore first (works for tracked changes). If git says the
        // path isn't tracked, fall back to plain remove.
        if run_git(&repo, &["restore", "--", &path]).await.is_err() {
            // Untracked — remove the file outright.
            std::fs::remove_file(&abs).map_err(|e| format!("rm {}: {e}", path))?;
        }
    } else {
        // Deleted in the work tree (` D`): restore brings it back.
        run_git(&repo, &["restore", "--", &path]).await?;
    }
    Ok(format!("discarded {path}"))
}

/// Paths per `git` call when a command takes many (argv stays well
/// under the OS limit; one call for any ordinary set of marks).
const PATH_BATCH: usize = 1000;

/// `git <args> -- <paths>`, one call per [`PATH_BATCH`] paths.
async fn run_git_paths(repo: &PathBuf, args: &[&str], paths: &[String]) -> Result<(), String> {
    for chunk in paths.chunks(PATH_BATCH) {
        let mut argv: Vec<&str> = args.to_vec();
        argv.push("--");
        argv.extend(chunk.iter().map(String::as_str));
        run_git(repo, &argv).await?;
    }
    Ok(())
}

/// `1 file` / `N files`.
pub fn files_word(n: usize) -> String {
    format!("{n} file{}", if n == 1 { "" } else { "s" })
}

/// Stage `paths` in one `git add -- <paths>` (the Status pane's marks).
pub async fn stage_paths(repo: PathBuf, paths: Vec<String>) -> Result<String, String> {
    run_git_paths(&repo, &["add"], &paths).await?;
    Ok(format!("staged {}", files_word(paths.len())))
}

/// Unstage `paths`: `restore --staged`, else (an old git) `reset HEAD`.
pub async fn unstage_paths(repo: PathBuf, paths: Vec<String>) -> Result<String, String> {
    if run_git_paths(&repo, &["restore", "--staged"], &paths)
        .await
        .is_err()
    {
        run_git_paths(&repo, &["reset", "-q", "HEAD"], &paths).await?;
    }
    Ok(format!("unstaged {}", files_word(paths.len())))
}

/// Discard several files: `tracked` restored from the index in one `git
/// restore -- <paths>` (staged changes stay staged, as [`discard`]),
/// then `untracked` deleted. A failed restore deletes nothing; a delete
/// that fails is named in the error.
pub async fn discard_paths(
    repo: PathBuf,
    tracked: Vec<String>,
    untracked: Vec<String>,
) -> Result<String, String> {
    run_git_paths(&repo, &["restore"], &tracked).await?;
    let failed: Vec<String> = untracked
        .iter()
        .filter_map(|p| match std::fs::remove_file(repo.join(p)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Some(format!("rm {p}: {e}")),
            _ => None,
        })
        .collect();
    if !failed.is_empty() {
        return Err(format!(
            "discard: {} of {} untracked not deleted\n{}",
            failed.len(),
            untracked.len(),
            failed.join("\n")
        ));
    }
    Ok(format!(
        "discarded {}",
        files_word(tracked.len() + untracked.len())
    ))
}

pub async fn checkout(repo: PathBuf, branch: String) -> Result<String, String> {
    run_git(&repo, &["checkout", &branch]).await?;
    Ok(format!("checked out {branch}"))
}

// ---- PR support (via the `gh` CLI) ----------------------------------

/// One row in `gh pr list`. The `gh` JSON output uses these exact field
/// names, so the deserialize derive maps them straight in.
#[derive(Clone, Debug, Deserialize)]
pub struct Pr {
    pub number: u64,
    pub title: String,
    #[serde(rename = "headRefName", default)]
    pub head_ref: String,
    #[serde(default)]
    pub author: PrAuthor,
    #[serde(default)]
    pub state: String,
    /// Target branch (`baseRefName`); only `pr_list_json` asks for it.
    #[serde(rename = "baseRefName", default)]
    pub base_ref: String,
    /// Head commit (`headRefOid`); only `pr_list_json` asks for it.
    #[serde(rename = "headRefOid", default)]
    pub head_oid: String,
    /// Raw `statusCheckRollup` entries; see [`check_summary`].
    #[serde(rename = "statusCheckRollup", default)]
    pub checks: Vec<serde_json::Value>,
}

/// One-word check status for a PR's `statusCheckRollup`: `fail` if any
/// check failed, `pend` while any is running, `pass` when all passed,
/// `-` when there are none.
pub fn check_summary(checks: &[serde_json::Value]) -> &'static str {
    if checks.is_empty() {
        return "-";
    }
    let mut pending = false;
    for c in checks {
        let get = |k: &str| {
            c.get(k)
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_ascii_uppercase()
        };
        let (status, conclusion, state) = (get("status"), get("conclusion"), get("state"));
        let failed = |s: &str| {
            matches!(
                s,
                "FAILURE"
                    | "ERROR"
                    | "TIMED_OUT"
                    | "CANCELLED"
                    | "ACTION_REQUIRED"
                    | "STARTUP_FAILURE"
            )
        };
        if failed(&conclusion) || failed(&state) {
            return "fail";
        }
        let running = (!status.is_empty() && status != "COMPLETED")
            || matches!(state.as_str(), "PENDING" | "EXPECTED");
        pending |= running;
    }
    if pending { "pend" } else { "pass" }
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct PrAuthor {
    #[serde(default)]
    pub login: String,
}

/// Detail for a single PR (title, body, recent comments). Used by the
/// detail view in the PR popup.
#[derive(Clone, Debug, Deserialize)]
pub struct PrDetail {
    pub number: u64,
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub state: String,
    #[serde(rename = "headRefName", default)]
    pub head_ref: String,
    #[serde(default)]
    pub author: PrAuthor,
    #[serde(default)]
    pub comments: Vec<PrComment>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct PrComment {
    #[serde(default)]
    pub author: PrAuthor,
    #[serde(default)]
    pub body: String,
}

/// One review comment on a PR diff. Shape mirrors the GitHub REST
/// payload from `GET /repos/{owner}/{repo}/pulls/{n}/comments`.
/// We keep only the fields the UI actually renders / acts on; the
/// raw JSON has dozens more.
#[derive(Clone, Debug, Deserialize)]
pub struct PrReviewComment {
    pub id: u64,
    #[serde(default)]
    pub path: String,
    /// Position in the PR diff (1-indexed; lines from the top of the
    /// `diff --git` hunk). `null` once the comment becomes "outdated"
    /// against the latest commit.
    #[serde(default, alias = "original_position")]
    pub position: Option<u64>,
    /// The diff line text alongside `position` (GitHub echoes the
    /// hunk-relative `-`/`+`/` ` prefix). Optional — older threads
    /// don't surface it.
    #[serde(default, rename = "diff_hunk")]
    pub diff_hunk: String,
    #[serde(default)]
    pub body: String,
    /// Threading: set on replies. Top-level comments leave it None.
    #[serde(default, rename = "in_reply_to_id")]
    pub in_reply_to: Option<u64>,
    #[serde(default)]
    pub user: PrReviewUser,
    #[serde(default, rename = "created_at")]
    pub created_at: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct PrReviewUser {
    #[serde(default)]
    pub login: String,
}

/// `gh pr list` for the current repo. Open PRs only — closed/merged
/// PRs aren't actionable from the UI today.
pub async fn pr_list(repo: PathBuf) -> Result<Vec<Pr>, String> {
    let out = spawn_cmd("gh")
        .args([
            "pr",
            "list",
            "--state",
            "open",
            "--json",
            "number,title,headRefName,author,state",
            "--limit",
            "50",
        ])
        .current_dir(&repo)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("spawn gh: {e} (is gh installed and on $PATH?)"))?;
    if !out.status.success() {
        return Err(format!(
            "gh pr list failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    serde_json::from_slice::<Vec<Pr>>(&out.stdout).map_err(|e| format!("parse gh json: {e}"))
}

/// `gh pr list` for the default view's PR pane: open PRs with check
/// status. `program` is `gh` outside tests. A missing binary comes back
/// as a one-line message, never a hang.
pub async fn pr_list_json(program: &str, repo: PathBuf) -> Result<Vec<Pr>, String> {
    let fut = spawn_cmd(program)
        .args([
            "pr",
            "list",
            "--state",
            "open",
            "--json",
            "number,title,author,statusCheckRollup,headRefName,baseRefName,headRefOid",
            "--limit",
            "30",
        ])
        .current_dir(&repo)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .output();
    let out = match tokio::time::timeout(std::time::Duration::from_secs(20), fut).await {
        Err(_) => return Err("gh pr list timed out".into()),
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err("gh not found - install the GitHub CLI to list PRs here".into());
        }
        Ok(Err(e)) => return Err(format!("spawn gh: {e}")),
        Ok(Ok(o)) => o,
    };
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let first = err
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("failed");
        return Err(format!("gh: {}", first.trim()));
    }
    parse_pr_list(&out.stdout)
}

/// Parse `gh pr list --json` output.
pub fn parse_pr_list(bytes: &[u8]) -> Result<Vec<Pr>, String> {
    serde_json::from_slice::<Vec<Pr>>(bytes).map_err(|e| format!("parse gh json: {e}"))
}

/// `(ahead, behind)` of HEAD against its upstream, or `None` without one.
pub async fn ahead_behind(repo: PathBuf) -> Option<(u32, u32)> {
    let out = run_git(
        &repo,
        &["rev-list", "--left-right", "--count", "@{upstream}...HEAD"],
    )
    .await
    .ok()?;
    let mut it = out.split_whitespace();
    let behind = it.next()?.parse().ok()?;
    let ahead = it.next()?.parse().ok()?;
    Some((ahead, behind))
}

/// HEAD's branch against the repo's base branch: what the Branches
/// title shows (`vs origin/main: ^2 v5`) and the pull form syncs with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BaseSync {
    /// `origin/<base>` when it exists, else the local `<base>`.
    pub base_ref: String,
    pub ahead: u32,
    pub behind: u32,
}

/// The base branch's name: `origin/HEAD`'s target minus `origin/`,
/// else `main`.
pub async fn base_branch(repo: &Path) -> String {
    run_git(
        &repo.to_path_buf(),
        &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"],
    )
    .await
    .ok()
    .and_then(|s| s.trim().strip_prefix("origin/").map(str::to_string))
    .filter(|s| !s.is_empty())
    .unwrap_or_else(|| "main".into())
}

/// HEAD against the base branch ([`base_branch`]): `None` when HEAD is
/// detached, is the base branch itself, or no base ref exists.
pub async fn base_sync(repo: PathBuf) -> Option<BaseSync> {
    let head = run_git(&repo, &["symbolic-ref", "--short", "-q", "HEAD"])
        .await
        .ok()?
        .trim()
        .to_string();
    let base = base_branch(&repo).await;
    if head.is_empty() || head == base {
        return None;
    }
    let remote = format!("origin/{base}");
    let base_ref = if rev_ok(&repo, &remote).await {
        remote
    } else if rev_ok(&repo, &base).await {
        base
    } else {
        return None;
    };
    let out = run_git(
        &repo,
        &[
            "rev-list",
            "--left-right",
            "--count",
            &format!("{base_ref}...HEAD"),
        ],
    )
    .await
    .ok()?;
    let mut it = out.split_whitespace();
    let behind = it.next()?.parse().ok()?;
    let ahead = it.next()?.parse().ok()?;
    Some(BaseSync {
        base_ref,
        ahead,
        behind,
    })
}

/// `git diff --raw --numstat` with `args` (the review listing): one call
/// for every file's status, blob ids and counts.
pub async fn numstat(repo: &Path, args: &[String]) -> Result<String, String> {
    let out = spawn_cmd("git")
        .args([
            "-c",
            "core.quotePath=false",
            "diff",
            "--raw",
            "--numstat",
            "-M",
            "--no-abbrev",
            "--no-color",
        ])
        .args(args)
        .current_dir(repo)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("spawn git: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git diff failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Untracked, non-ignored files (`git ls-files --others --exclude-standard`).
pub async fn untracked(repo: &Path) -> Result<Vec<String>, String> {
    let out = run_git(
        &repo.to_path_buf(),
        &[
            "-c",
            "core.quotePath=false",
            "ls-files",
            "--others",
            "--exclude-standard",
        ],
    )
    .await?;
    Ok(out
        .lines()
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect())
}

/// Whether `rev` resolves (`git rev-parse --verify -q`).
pub async fn rev_ok(repo: &Path, rev: &str) -> bool {
    run_git(&repo.to_path_buf(), &["rev-parse", "--verify", "-q", rev])
        .await
        .is_ok()
}

/// The full id `rev` resolves to.
pub async fn rev_parse(repo: &Path, rev: &str) -> Result<String, String> {
    Ok(
        run_git(&repo.to_path_buf(), &["rev-parse", "--verify", rev])
            .await?
            .trim()
            .to_string(),
    )
}

/// Blob contents for `oids`, in order, via one `git cat-file --batch`.
/// A missing object comes back `None`.
pub async fn show_blobs(repo: &Path, oids: &[String]) -> Result<Vec<Option<Vec<u8>>>, String> {
    use tokio::io::AsyncWriteExt;
    if oids.is_empty() {
        return Ok(Vec::new());
    }
    let mut child = spawn_cmd("git")
        .args(["cat-file", "--batch"])
        .current_dir(repo)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("spawn git cat-file: {e}"))?;
    let mut input = String::new();
    for o in oids {
        input.push_str(o);
        input.push('\n');
    }
    let mut stdin = child.stdin.take().ok_or("cat-file stdin")?;
    let writer = tokio::spawn(async move {
        let _ = stdin.write_all(input.as_bytes()).await;
    });
    let out = child
        .wait_with_output()
        .await
        .map_err(|e| format!("git cat-file: {e}"))?;
    let _ = writer.await;
    parse_cat_file_batch(&out.stdout, oids.len())
}

fn parse_cat_file_batch(mut b: &[u8], n: usize) -> Result<Vec<Option<Vec<u8>>>, String> {
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        let nl = b
            .iter()
            .position(|&c| c == b'\n')
            .ok_or("cat-file: short output")?;
        let header = String::from_utf8_lossy(&b[..nl]).into_owned();
        b = &b[nl + 1..];
        if header.ends_with(" missing") || header.ends_with(" ambiguous") {
            out.push(None);
            continue;
        }
        let size: usize = header
            .rsplit(' ')
            .next()
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| format!("cat-file: bad header {header:?}"))?;
        if b.len() < size {
            return Err("cat-file: truncated blob".into());
        }
        out.push(Some(b[..size].to_vec()));
        b = b.get(size + 1..).unwrap_or(&[]);
    }
    Ok(out)
}

/// Resolve a PR to `(merge-base, head)` commit ids. Uses `head_oid` when
/// the object is already local, otherwise fetches `pull/<n>/head` from
/// `origin` (objects and `FETCH_HEAD` only; no branch changes).
pub async fn resolve_pr_range(
    repo: &Path,
    number: u64,
    base_ref: &str,
    head_oid: &str,
) -> Result<(String, String), String> {
    let rp = repo.to_path_buf();
    let head = if !head_oid.is_empty() && rev_ok(repo, &format!("{head_oid}^{{commit}}")).await {
        head_oid.to_string()
    } else {
        run_git(
            &rp,
            &["fetch", "-q", "origin", &format!("pull/{number}/head")],
        )
        .await?;
        rev_parse(repo, "FETCH_HEAD").await?
    };
    let base_name = if base_ref.is_empty() {
        detect_default_base(repo).unwrap_or_else(|| "main".into())
    } else {
        base_ref.to_string()
    };
    let mut base = None;
    for cand in [format!("origin/{base_name}"), base_name.clone()] {
        if let Ok(mb) = run_git(&rp, &["merge-base", &cand, &head]).await {
            base = Some(mb.trim().to_string());
            break;
        }
    }
    let base = base.ok_or_else(|| format!("PR #{number}: no merge base with {base_name}"))?;
    Ok((base, head))
}

/// `gh pr view <n>` for one PR.
pub async fn pr_view(repo: PathBuf, number: u64) -> Result<PrDetail, String> {
    let out = spawn_cmd("gh")
        .args([
            "pr",
            "view",
            &number.to_string(),
            "--json",
            "number,title,body,state,headRefName,author,comments",
        ])
        .current_dir(&repo)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("spawn gh: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "gh pr view failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    serde_json::from_slice::<PrDetail>(&out.stdout).map_err(|e| format!("parse gh json: {e}"))
}

/// Async wrapper around `gh pr diff <n>`. Returns the cumulative diff
/// text for the PR (same as GitHub's "Files changed" tab). Used by the
/// `D` keybind in the PR popup to route the PR's diff through the
/// existing Diff pane (which gives us folding + colored rendering for
/// free).
pub async fn pr_diff(repo: PathBuf, number: u64) -> Result<String, String> {
    let out = spawn_cmd("gh")
        .args(["pr", "diff", &number.to_string()])
        .current_dir(&repo)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("spawn gh pr diff: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "gh pr diff failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Synchronous `gh pr review <n> --approve --body-file <file>`. Called
/// from `after_resume` once the user has written the body via $EDITOR.
pub fn pr_review_approve_with_file(
    repo: &PathBuf,
    number: u64,
    body_file: &PathBuf,
) -> Result<String, String> {
    let out = spawn_std("gh")
        .args(["pr", "review", &number.to_string(), "--approve", "--body-file"])
        .arg(body_file)
        .current_dir(repo)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("spawn gh review: {e}"))?;
    if !out.status.success() {
        return Err(output_failure("gh pr review", &out));
    }
    Ok(format!("PR #{number}: approved"))
}

/// Synchronous `gh pr create --title <t> --body-file <file>`. Returns
/// the URL of the created PR (gh prints it on stdout).
///
/// `head_branch` → `--head` so gh doesn't re-prompt; defaults to the
/// current branch when omitted. `base_branch` → `--base` so the PR
/// targets the right branch; when omitted, gh picks the repo's default
/// branch (usually `main`).
pub fn pr_create_with_file(
    repo: &PathBuf,
    title: &str,
    body_file: &PathBuf,
    head_branch: Option<&str>,
    base_branch: Option<&str>,
) -> Result<String, String> {
    let mut cmd = spawn_std("gh");
    cmd.args(["pr", "create", "--title", title, "--body-file"]);
    cmd.arg(body_file);
    if let Some(head) = head_branch {
        cmd.args(["--head", head]);
    }
    if let Some(base) = base_branch {
        cmd.args(["--base", base]);
    }
    let out = cmd
        .current_dir(repo)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("spawn gh create: {e}"))?;
    if !out.status.success() {
        return Err(output_failure("gh pr create", &out));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let url = stdout
        .lines()
        .rev()
        .find(|l| l.starts_with("http"))
        .unwrap_or_else(|| stdout.trim())
        .trim();
    Ok(format!("PR created: {url}"))
}

/// Best-effort lookup of the repo's default base branch — usually the
/// thing PRs target. Reads `git symbolic-ref --short refs/remotes/origin/HEAD`
/// (cheap, no network) and strips the `origin/` prefix. Returns `None`
/// if the remote isn't set up or the symbolic ref is missing — caller
/// should fall back to a sensible default like `main`.
pub fn detect_default_base(repo: &Path) -> Option<String> {
    let out = spawn_std("git")
        .args(["symbolic-ref", "--short", "refs/remotes/origin/HEAD"])
        .current_dir(repo)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    s.strip_prefix("origin/").map(|x| x.to_string())
}

/// Synchronous `gh pr comment <n> --body-file <file>`.
pub fn pr_comment_with_file(
    repo: &PathBuf,
    number: u64,
    body_file: &PathBuf,
) -> Result<String, String> {
    let out = spawn_std("gh")
        .args(["pr", "comment", &number.to_string(), "--body-file"])
        .arg(body_file)
        .current_dir(repo)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("spawn gh comment: {e}"))?;
    if !out.status.success() {
        return Err(output_failure("gh pr comment", &out));
    }
    Ok(format!("PR #{number}: commented"))
}

// ---- stash --------------------------------------------------------

/// Parse one line of `git stash list`. Format:
///
/// ```text
/// stash@{N}: WIP on <branch>: <subject>
/// stash@{N}: On <branch>: <user-message>
/// ```
///
/// Returns None on any deviation rather than guessing — the result
/// just won't show up in the popup.
pub fn parse_stash_line(line: &str) -> Option<Stash> {
    // `stash@{N}: …`
    let (head, rest) = line.split_once(": ")?;
    let idx_part = head.strip_prefix("stash@{")?.strip_suffix('}')?;
    let idx: usize = idx_part.parse().ok()?;
    // `WIP on <branch>: <subject>` or `On <branch>: <msg>`
    // A `git stash store -m <msg>` entry has no branch part: keep it.
    let (branch_part, message_part) = rest.split_once(": ").unwrap_or(("", rest));
    let branch = branch_part
        .strip_prefix("WIP on ")
        .or_else(|| branch_part.strip_prefix("On "))
        .unwrap_or(branch_part)
        .to_string();
    Some(Stash {
        idx,
        branch,
        message: message_part.to_string(),
    })
}

pub async fn stash_list(repo: PathBuf) -> Result<Vec<Stash>, String> {
    let out = spawn_cmd("git")
        .args(["stash", "list"])
        .current_dir(&repo)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("spawn git stash list: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git stash list failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    Ok(text.lines().filter_map(parse_stash_line).collect())
}

pub async fn stash_show(repo: PathBuf, idx: usize) -> Result<String, String> {
    let r = format!("stash@{{{idx}}}");
    let out = spawn_cmd("git")
        .args(["stash", "show", "-p", "--no-color", &r])
        .current_dir(&repo)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("spawn git stash show: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git stash show {r} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Pipe `patch` to `git apply --cached` to stage just the hunks the
/// patch contains. With `reverse=true`, undoes a staged hunk
/// (`git apply --cached --reverse`). Used by hunk-level staging
/// from the Diff pane. The patch must include the `diff --git` +
/// `---` / `+++` header so git knows which file it targets.
pub async fn apply_patch_cached(
    repo: PathBuf,
    patch: String,
    reverse: bool,
) -> Result<String, String> {
    use tokio::io::AsyncWriteExt;
    let mut args: Vec<&str> = vec!["apply", "--cached", "--whitespace=nowarn"];
    if reverse {
        args.push("--reverse");
    }
    // `git apply` reads the patch from stdin when no file is given.
    let mut child = spawn_cmd("git")
        .args(&args)
        .current_dir(&repo)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("spawn git apply: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(patch.as_bytes())
            .await
            .map_err(|e| format!("write patch: {e}"))?;
        // Drop stdin to signal EOF; git apply waits for it.
        drop(stdin);
    }
    let out = child
        .wait_with_output()
        .await
        .map_err(|e| format!("git apply wait: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let so = String::from_utf8_lossy(&out.stdout);
        let detail = if err.trim().is_empty() {
            so.trim().to_string()
        } else {
            err.trim().to_string()
        };
        return Err(format!(
            "git apply{} failed: {}",
            if reverse { " --reverse" } else { "" },
            detail
        ));
    }
    Ok(if reverse {
        "hunk unstaged".into()
    } else {
        "hunk staged".into()
    })
}

/// `git blame --date=short <file>` against the working tree.
/// Returns one raw line per output line; the popup pretty-prints
/// (colorizes the SHA, dims the date / author).
pub async fn blame(repo: PathBuf, file: String) -> Result<Vec<String>, String> {
    let out = spawn_cmd("git")
        .args(["blame", "--date=short", "--", &file])
        .current_dir(&repo)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("spawn git blame: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git blame {file} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    Ok(text.lines().map(String::from).collect())
}

/// `git log --pretty=%h%x00%s --reverse <base>..HEAD` — the commits the
/// user is about to rebase, oldest first (matches what `git rebase -i`
/// writes to its todo file). `base_sha` is whatever git resolves —
/// short sha, branch name, `HEAD~5`, etc.
pub async fn rebase_candidates(
    repo: PathBuf,
    base_sha: String,
) -> Result<Vec<RebaseCommit>, String> {
    let range = format!("{base_sha}..HEAD");
    let out = spawn_cmd("git")
        .args([
            "log",
            "--reverse",
            "--no-merges",
            "--pretty=format:%h%x00%s",
            &range,
        ])
        .current_dir(&repo)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("spawn git log: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git log {range} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let commits = text
        .lines()
        .filter_map(|l| {
            let (sha, subject) = l.split_once('\0')?;
            Some(RebaseCommit {
                sha_short: sha.to_string(),
                subject: subject.to_string(),
            })
        })
        .collect();
    Ok(commits)
}

/// Run `git rebase --interactive <base>` non-interactively by injecting
/// the caller's pre-built todo file through `GIT_SEQUENCE_EDITOR`. We
/// also set `GIT_EDITOR=true` so squash / fixup combined messages
/// auto-accept the default — keeps the rebase from blocking on a
/// missing `$EDITOR`. The todo string follows git's standard format:
///
/// ```text
/// pick <sha> <subject>
/// squash <sha> <subject>
/// drop <sha> <subject>
/// ```
///
/// Returns the rebase's last status line on success — typically
/// `Successfully rebased and updated <ref>.` Errors include the stderr
/// from git when the rebase fails or pauses for conflicts (the caller
/// can then offer `Y` continue / `N` abort).
pub async fn rebase_execute(
    repo: PathBuf,
    base_sha: String,
    todo: String,
) -> Result<String, String> {
    // Write the todo to a temp file inside `.git/` so it's local to
    // the repo and survives the GIT_SEQUENCE_EDITOR replace step.
    let todo_path = repo.join(".git").join("kludge-rebase-todo");
    tokio::fs::write(&todo_path, todo.as_bytes())
        .await
        .map_err(|e| format!("write rebase todo: {e}"))?;
    // GIT_SEQUENCE_EDITOR receives the path to git's own todo file as
    // its sole argument. We `cp` ours over the top.
    let seq_editor = format!(
        "/bin/sh -c \"cp '{}' \\\"$1\\\"\" --",
        todo_path.display()
    );
    let out = spawn_cmd("git")
        .args(["rebase", "--interactive", &base_sha])
        .current_dir(&repo)
        .env("GIT_SEQUENCE_EDITOR", &seq_editor)
        .env("GIT_EDITOR", "true")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("spawn git rebase: {e}"))?;
    let _ = tokio::fs::remove_file(&todo_path).await; // best-effort cleanup
    if !out.status.success() {
        return Err(format!(
            "git rebase paused or failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let so = String::from_utf8_lossy(&out.stdout);
    let last = so.lines().last().unwrap_or("").trim().to_string();
    Ok(if last.is_empty() {
        "rebase finished".into()
    } else {
        last
    })
}

/// Resolve `owner/name` for the active repo via `gh repo view`. Used
/// to build `gh api repos/{owner}/{name}/...` URLs for the review
/// endpoints (`gh api` doesn't have a `--repo` flag that does this
/// resolution, so we shell out once and cache the result at the
/// call-site if needed).
pub async fn gh_name_with_owner(repo: PathBuf) -> Result<String, String> {
    let out = spawn_cmd("gh")
        .args(["repo", "view", "--json", "nameWithOwner", "-q", ".nameWithOwner"])
        .current_dir(&repo)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("spawn gh: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "gh repo view failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if s.is_empty() {
        return Err("gh repo view: empty nameWithOwner".into());
    }
    Ok(s)
}

/// `gh api repos/{owner}/{name}/pulls/{number}/comments` — flat list
/// of review comments (top-level + replies). The UI groups them.
pub async fn pr_review_threads(
    repo: PathBuf,
    number: u64,
) -> Result<Vec<PrReviewComment>, String> {
    let nw = gh_name_with_owner(repo.clone()).await?;
    // `--paginate` so we get every comment for big PRs. GitHub caps
    // each page at 100; --paginate emits a single concatenated array
    // (one valid JSON array per page, not legal JSON — so parse per
    // page).
    let endpoint = format!("repos/{nw}/pulls/{number}/comments?per_page=100");
    let out = spawn_cmd("gh")
        .args(["api", "--paginate", &endpoint])
        .current_dir(&repo)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("spawn gh api: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "gh api {endpoint} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    // `gh api --paginate` concatenates JSON arrays back to back like
    // `][`. Split on `][` boundaries, then parse each chunk.
    let text = String::from_utf8_lossy(&out.stdout);
    let mut acc: Vec<PrReviewComment> = Vec::new();
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(acc);
    }
    // Brace-match: walk forward, find each top-level array, parse it,
    // continue. Simple state machine — handles strings + escapes.
    let bytes = trimmed.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        // Skip whitespace / commas between arrays.
        while i < bytes.len() && (bytes[i] as char).is_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        if bytes[i] != b'[' {
            // Malformed payload — bail with what we have so far.
            break;
        }
        let start = i;
        let mut depth = 0i32;
        let mut in_str = false;
        let mut esc = false;
        while i < bytes.len() {
            let b = bytes[i];
            if esc {
                esc = false;
                i += 1;
                continue;
            }
            if in_str {
                match b {
                    b'\\' => esc = true,
                    b'"' => in_str = false,
                    _ => {}
                }
                i += 1;
                continue;
            }
            match b {
                b'"' => in_str = true,
                b'[' => depth += 1,
                b']' => {
                    depth -= 1;
                    if depth == 0 {
                        i += 1;
                        break;
                    }
                }
                _ => {}
            }
            i += 1;
        }
        let slice = &bytes[start..i];
        match serde_json::from_slice::<Vec<PrReviewComment>>(slice) {
            Ok(mut page) => acc.append(&mut page),
            Err(e) => return Err(format!("parse review comments page: {e}")),
        }
    }
    Ok(acc)
}

/// `gh api -X POST repos/{owner}/{name}/pulls/{n}/comments/{id}/replies`
/// — post a reply to an existing review-comment thread. The caller has
/// already stripped HTML / `#` comment lines and confirmed the body is
/// non-empty, same flow as `pr_review_approve_with_file`. We stream
/// the file through stdin via `-F body=@-` so multi-line markdown
/// survives without shell-escape pain. Sync (matches the rest of the
/// pr_* helpers); call from a `spawn_blocking` task.
pub fn pr_review_reply_with_file(
    repo: &Path,
    name_with_owner: &str,
    number: u64,
    in_reply_to_id: u64,
    body_file: &Path,
) -> Result<String, String> {
    use std::io::{Read, Write};
    let mut body = String::new();
    std::fs::File::open(body_file)
        .map_err(|e| format!("open body file {}: {e}", body_file.display()))?
        .read_to_string(&mut body)
        .map_err(|e| format!("read body file: {e}"))?;
    let endpoint = format!(
        "repos/{name_with_owner}/pulls/{number}/comments/{in_reply_to_id}/replies"
    );
    let mut child = spawn_std("gh")
        .args(["api", "-X", "POST", &endpoint, "-F", "body=@-"])
        .current_dir(repo)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("spawn gh api: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(body.as_bytes());
    }
    let out = child
        .wait_with_output()
        .map_err(|e| format!("gh api wait: {e}"))?;
    if !out.status.success() {
        return Err(output_failure("gh api reply", &out));
    }
    Ok(format!("PR #{number}: replied to thread"))
}

#[cfg(test)]
mod stash_tests {
    use super::*;

    #[test]
    fn parse_wip_line() {
        let s = parse_stash_line(
            "stash@{0}: WIP on main: abc1234 some commit subject",
        )
        .unwrap();
        assert_eq!(s.idx, 0);
        assert_eq!(s.branch, "main");
        assert_eq!(s.message, "abc1234 some commit subject");
    }

    #[test]
    fn parse_user_msg_line() {
        let s = parse_stash_line(
            "stash@{3}: On feature/x: my custom note",
        )
        .unwrap();
        assert_eq!(s.idx, 3);
        assert_eq!(s.branch, "feature/x");
        assert_eq!(s.message, "my custom note");
    }

    #[test]
    fn parse_garbage_returns_none() {
        assert!(parse_stash_line("not a stash line").is_none());
        assert!(parse_stash_line("stash@{X}: ...").is_none());
    }
}

/// Synchronous commit (used from `after_resume` once the user has saved
/// the COMMIT_EDITMSG file via $EDITOR). Returns the formatted result.
pub fn commit_with_message(repo: &PathBuf, msg_path: &PathBuf) -> Result<String, String> {
    let out = spawn_std("git")
        .args(["commit", "-F"])
        .arg(msg_path)
        .current_dir(repo)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("spawn git commit: {e}"))?;
    if !out.status.success() {
        // Both streams: a pre-commit hook's report is what the user
        // needs, and git hands hooks' stdout to its stderr.
        return Err(output_failure("git commit", &out));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let line = stdout
        .lines()
        .find(|l| l.contains("master") || l.contains("main") || l.contains("] "))
        .unwrap_or_else(|| stdout.lines().next().unwrap_or("committed"));
    Ok(format!("commit: {}", line.trim()))
}

#[cfg(test)]
mod failure_tests {
    use super::*;
    use crate::ops::testutil::{failing_pre_commit, git, repo};
    use std::os::unix::process::ExitStatusExt;
    use std::process::ExitStatus;

    fn exit(code: i32) -> ExitStatus {
        ExitStatus::from_raw(code << 8)
    }

    #[test]
    fn failure_text_is_the_line_or_the_whole_report() {
        // Several lines: the head, stdout, then stderr, trimmed.
        assert_eq!(
            failure_text("git commit", &exit(1), "  o1\no2\n", "e1\n\n"),
            "git commit failed (exit 1)\no1\no2\ne1"
        );
        // One line, from either stream: the old shape.
        assert_eq!(
            failure_text("git push", &exit(128), "", "fatal: nope\n"),
            "git push failed: fatal: nope"
        );
        assert_eq!(
            failure_text("gh pr create", &exit(1), "only out\n", ""),
            "gh pr create failed: only out"
        );
        // Nothing at all: the exit status, or the signal.
        assert_eq!(
            failure_text("git commit", &exit(2), "", " \n"),
            "git commit failed (exit 2)"
        );
        assert_eq!(
            failure_text("git commit", &ExitStatus::from_raw(9), "", ""),
            "git commit failed (signal 9)"
        );
        assert_eq!(full_failure("git x", &exit(1), "a", ""), None);
    }

    #[test]
    fn clean_output_drops_escapes_and_keeps_a_redrawn_line_as_it_ended() {
        let raw = "\x1b[31mblack\x1b[0m....\x1b[41mFailed\x1b[m\r\n\
                   \x1b]0;title\x07- hook id: black\n\
                   Counting 10%\rCounting 100%, done.\n\x07bell\n";
        assert_eq!(
            clean_output(raw),
            "black....Failed\n- hook id: black\nCounting 100%, done.\nbell"
        );
    }

    /// `commit_with_message` used to drop stdout and show only stderr;
    /// a pre-commit hook's two stdout lines and one stderr line now all
    /// come back, in order, under `git commit failed (exit 1)`.
    #[test]
    fn a_failing_hook_reaches_the_commit_error_whole() {
        let Some(d) = repo("cmd-hook", 1) else {
            return;
        };
        failing_pre_commit(
            &d,
            &["black....Failed", "- files were modified by this hook"],
            &["reformatted src/a.py"],
        );
        std::fs::write(d.join("a.py"), "x\n").unwrap();
        git(&d, &["add", "a.py"]).unwrap();
        let msg = d.join("msg.txt");
        std::fs::write(&msg, "hooked\n").unwrap();
        let e = commit_with_message(&d, &msg).unwrap_err();
        assert_eq!(
            e,
            "git commit failed (exit 1)\nblack....Failed\n- files were modified by this hook\nreformatted src/a.py"
        );
        let _ = std::fs::remove_dir_all(d);
    }

    /// `run_git` (stage / checkout ...) keeps stdout before stderr.
    #[test]
    fn run_git_keeps_stdout_then_stderr() {
        let Some(d) = repo("cmd-alias", 1) else {
            return;
        };
        git(
            &d,
            &[
                "config",
                "alias.boom",
                "!f() { echo o1; echo e1 >&2; echo o2; exit 1; }; f",
            ],
        )
        .expect("alias");
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let e = rt.block_on(run_git(&d, &["boom"])).unwrap_err();
        assert_eq!(e, "git boom failed (exit 1)\no1\no2\ne1");
        let _ = std::fs::remove_dir_all(d);
    }

    /// `d` on a file deleted in the work tree (` D`) brings it back; it
    /// used to do nothing, since only an existing path was restored.
    #[test]
    fn discard_restores_a_file_deleted_in_the_work_tree() {
        let Some(d) = repo("discard-deleted", 1) else {
            return;
        };
        std::fs::remove_file(d.join("f.txt")).unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(discard(d.clone(), "f.txt".into())).unwrap();
        assert_eq!(std::fs::read_to_string(d.join("f.txt")).unwrap(), "line 1\n");
        let _ = std::fs::remove_dir_all(d);
    }
}

#[cfg(test)]
mod child_env_tests {
    use super::*;

    /// Inside `with_child_env` (the Git tab's spawned tasks) and
    /// `with_sync_child_env` (its blocking `gh` helpers) every command
    /// this module builds gets the session's env; outside, nothing.
    #[test]
    fn git_and_gh_commands_get_the_session_child_env() {
        let env = vec![
            ("KLUDGE_GIT_T".to_string(), "from-profile".to_string()),
            ("KLUDGE_GIT_UNSET".to_string(), String::new()),
        ];
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let out = rt.block_on(with_child_env(env.clone(), async {
            spawn_cmd("sh")
                .arg("-c")
                .arg("echo ${KLUDGE_GIT_T-none} ${KLUDGE_GIT_UNSET-unset}")
                .env("KLUDGE_GIT_UNSET", "x")
                .output()
                .await
                .unwrap()
        }));
        // `.env` after the constructor overrides, as a caller's own env should.
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).trim(),
            "from-profile x"
        );
        let c = with_sync_child_env(env, || spawn_std("gh"));
        let envs: std::collections::HashMap<_, _> = c.get_envs().collect();
        assert_eq!(
            envs[std::ffi::OsStr::new("KLUDGE_GIT_T")],
            Some(std::ffi::OsStr::new("from-profile"))
        );
        assert_eq!(envs[std::ffi::OsStr::new("KLUDGE_GIT_UNSET")], None);
        assert!(
            spawn_std("gh").get_envs().next().is_none(),
            "no scope, no env"
        );
    }
}
