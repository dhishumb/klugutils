//! Git tab — lazygit-flavored read-only browser. v0 ships with repo
//! discovery, branches/status/log panes, and a custom colored `DiffView`
//! pane with vim-style hunk folding. v1 adds stage/unstage/commit/push/
//! pull (commit message edited inline in a kludge `Buffer` modal) and a
//! `gh` integration for PRs (list/view/approve/comment/create — bodies
//! also edited in the inline modal).

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    path::PathBuf,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    Frame,
    layout::{Constraint, Flex, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{
        Block, Borders, Cell, List, ListItem, ListState, Paragraph, Row, Table, TableState, Wrap,
    },
};

use kludge_buffer::viewer::{SelKind, ViewLines, ViewerAct, ViewerKeys};
use kludge_buffer::{Buffer, EditOutcome};
use kludge_config::Config;
use kludge_storage::KvStore;
use kludge_tab_api::{
    Attachment, ChatContext, Form, FormOutcome, HelpSection, SessionCtx, Tab, TabAction, TabRole,
    WhichKeySheet, which_key_rows,
};

mod error_view;
#[cfg(test)]
mod error_view_tests;
mod git;
pub mod layout;
mod ops;
#[cfg(test)]
mod parity_tests;
mod review;
mod ship;
#[cfg(test)]
mod ship_tests;
mod views;
#[cfg(test)]
mod views_tests;

use ops::pr::{Anchor, DraftComment, ReviewEvent};
use ops::{
    log::LogQuery,
    remote::{PullMode, PushMode},
};

use review::{Cmd as ReviewCmd, FileDiff, FileEntry, Listing, PrRef, ReviewTarget, ReviewUi};

use git::{
    Branch, Commit, FileStatus, GitOp, GitOutcome, Pr, PrDetail, Repo, StatusKind, cmd as gitcmd,
    cmd::GhThen, discover_repos, repo::display_label,
};

/// The PR pane re-runs `gh pr list` at most this often (or on `R`).
const PR_REFRESH_EVERY: Duration = Duration::from_secs(60);
/// The Preview's body when no Status file or Log commit exists.
const NOTHING_TO_PREVIEW: &str = "nothing to preview";

/// State of the default view's PR pane.
#[derive(Default)]
struct PrPane {
    list: Vec<Pr>,
    cursor: usize,
    error: Option<String>,
    last: Option<Instant>,
    fetching: bool,
}

/// Whether the PR pane should run `gh pr list` now: never while one is
/// running, always when forced (`R`), else once per [`PR_REFRESH_EVERY`].
fn pr_refresh_due(last: Option<Instant>, now: Instant, forced: bool, fetching: bool) -> bool {
    !fetching && (forced || last.is_none_or(|t| now.duration_since(t) >= PR_REFRESH_EVERY))
}

pub struct GitTab {
    rt: tokio::runtime::Handle,
    config: Arc<Config>,

    repos: Vec<Repo>,
    repo_idx: Option<usize>,
    error: Option<String>,
    /// The work tree the session's cwd is in (`(cwd)` in the dropdown):
    /// the repo the tab opens on.
    cwd_repo: Option<std::path::PathBuf>,
    /// A repo was picked from the dropdown: it sticks for the session (a
    /// rescan doesn't move back to the cwd's repo).
    repo_chosen: bool,

    branches: Vec<Branch>,
    status: Vec<FileStatus>,
    commits: Vec<Commit>,

    branch_cursor: usize,
    status_cursor: usize,
    log_cursor: usize,

    focus: Pane,
    /// The left-column pane focused most recently, so `h` from the
    /// Preview returns to it.
    last_left: Pane,
    diff: DiffView,
    /// What the Preview shows: the Status file or Log commit selected
    /// last. Focusing Branches / Stashes / PRs leaves it alone.
    preview_source: Option<PreviewSource>,
    /// Identity of what the Preview holds or is loading (`preview_key`),
    /// so a refresh reloads only when the source now names something else.
    preview_key: Option<String>,
    /// A repo was just opened and its first refresh hasn't landed.
    preview_awaits_refresh: bool,
    /// The panes' area at the last render, so keys can find which pane
    /// sits beside which (`layout_git` is pure).
    body_area: Rect,

    dropdown_open: bool,
    dropdown_cursor: usize,

    tx: mpsc::Sender<GitOutcome>,
    rx: mpsc::Receiver<GitOutcome>,
    in_flight: usize,
    last_status_msg: Option<String>,
    /// The last failure's whole text (`ge` reopens it) and the popup
    /// showing it (`error_view.rs`); a `g` waiting for its `e`.
    last_error: Option<String>,
    error_ui: Option<error_view::ErrorUi>,
    pending_g: bool,

    /// Pending y/N confirmation (e.g. discard, checkout-with-dirty-tree).
    pending_confirm: Option<PendingConfirm>,
    /// Inline kludge-editor modal for editing a commit message or PR body.
    /// While `Some`, the tab captures input and routes keys to `buffer`.
    /// On `EditOutcome::Quit`, the tab calls `finalize_*` (or aborts).
    body_modal: Option<BodyModal>,
    /// Pending LLM commit-message draft. Some while a background ollama
    /// task is running. Messages on the channel stream incrementally
    /// (one [`DraftMsg::Delta`] per ollama chunk, then a terminal
    /// `Done` / `Error`). Drained in `drain()`; deltas replace the body
    /// modal's buffer while it remains pristine.
    body_draft_rx: Option<mpsc::Receiver<DraftMsg>>,
    /// Accumulated draft text seen so far on the current
    /// `body_draft_rx`. Cleared on every new draft spawn.
    body_draft_accum: String,
    /// Text to prepend ahead of the LLM draft when replacing the
    /// modal buffer. Used by `gh pr create` so its `# Base:` / `# Head:`
    /// meta lines survive the LLM rewrite. Empty for commit / approve /
    /// comment flows where the LLM owns the whole buffer.
    body_draft_preamble: String,
    /// Debounced auto-load trigger: when the cursor moves in Status or
    /// Log (or one of those panes gains focus, or Refresh completes
    /// with new entries), this is set to `Instant::now() + ~120ms`.
    /// `drain` fires `load_preview` once we reach that instant,
    /// so holding `j`/`k` coalesces into a single load for the final
    /// position instead of N flashing-through dispatches.
    pending_auto_diff: Option<std::time::Instant>,
    /// PR popup state. None when closed; otherwise drives the modal.
    prs: Option<PrUi>,
    /// Stash popup state. None when closed; otherwise drives the
    /// modal. Same shape as `prs` — list mode shows the entries,
    /// detail mode shows the diff for the selected stash.
    stashes: Option<StashUi>,
    /// Blame popup state. None when closed. Opened by `gb` in the
    /// Diff pane (after the file is identified from the cursor's
    /// hunk header).
    blame: Option<BlameUi>,
    /// Conflict-resolve popup state. None when closed. Opened by `M`
    /// (mnemonic: merge-resolve) on a `U`-marked entry in Status.
    resolve: Option<ResolveUi>,
    /// Interactive-rebase planner popup. None when closed. Opened by
    /// `I` in the Log pane (rebase = commits AFTER the selected one,
    /// i.e. `<selected>..HEAD`).
    rebase: Option<RebaseUi>,
    /// Directory / shell this session was launched from. Handed to the
    /// agent layer when drafting commit / PR bodies so the agent runs
    /// where the user is.
    ctx: SessionCtx,
    /// Full-tab review view. `Enter` on a Status file, Log commit, PR
    /// or stash opens it; `q` closes.
    review: Option<ReviewUi>,
    /// Bumped per review opened; results for older ones are dropped.
    review_token: u64,
    /// The review view's unified / split choice (`t`), carried into
    /// every review this session opens.
    review_split: bool,
    /// Diff + highlight caches shared with the worker (64-entry LRUs).
    review_caches: Arc<review::Caches>,
    /// Viewed marks already loaded this session, by (repo, target id),
    /// so a reopen doesn't race the KV write it just queued.
    viewed_mem: HashMap<(PathBuf, String), HashSet<String>>,
    /// Viewed-mark persistence (`git/review/viewed`).
    kv: Arc<dyn KvStore>,
    /// Action for the shell (`o` in the review -> `OpenAt`).
    pending_action: Option<TabAction>,
    /// Default view: open PRs, stashes and ahead/behind.
    pr_pane: PrPane,
    stash_pane: Vec<crate::git::cmd::Stash>,
    stash_cursor: usize,
    ahead_behind: Option<(u32, u32)>,
    /// The `gh` binary (tests point it at one that doesn't exist).
    gh_program: &'static str,
    /// What the Log pane lists (`/` search, `f` path, `M` merges).
    log_query: LogQuery,
    /// Rows the Log asks for: one `ops::log::PAGE`, plus one per `G` /
    /// scroll past the end.
    log_limit: usize,
    /// The last load filled `log_limit`: there may be more.
    log_more: bool,
    /// The Branches pane's `remotes/` fold is open.
    remotes_open: bool,
    /// A one-line prompt / choice popup (push, pull, new branch, ...).
    form: Option<(Form, FormPurpose)>,
    /// `rebase` / `merge` / `cherry-pick` in progress (every refresh).
    in_progress: Option<&'static str>,
    /// A merge / rebase / pull stopped on conflicts: open the resolve
    /// popup on the first conflicted file once the refresh lands.
    open_conflict_after_refresh: bool,
    /// A `Refresh`'s two halves (branches + status, the Log page) have
    /// landed; `finish_refresh` runs once both have.
    refresh_got_panes: bool,
    refresh_got_log: bool,
    /// Where `y` copies to (the system clipboard; tests swap it).
    clipboard: fn(&str) -> Result<(), String>,
    /// The text `y` copied last (for the status line and tests).
    last_copied: Option<String>,
    /// The ship pipeline (per session; kept when its view is left).
    ship: Option<ship::Pipeline>,
    /// The pipeline view is in front.
    ship_open: bool,
    /// Bumped per pipeline; results for older ones are dropped.
    ship_token: u64,
    /// Text kept after the LLM draft (the ship PR's `## Testing`).
    body_draft_suffix: String,
    /// Draft inline comments per PR number, for the session (the
    /// review view shows and edits them; `A` / `R` / `C` sends them).
    pr_drafts: HashMap<u64, Vec<DraftComment>>,
    /// The `V` anchor in the Log pane: `C` cherry-picks anchor..cursor.
    log_anchor: Option<usize>,
    /// The reflog shown in the Log pane's place (`Z`).
    reflog: Option<views::ReflogView>,
    /// The tag / worktree / submodule popup.
    list_popup: Option<views::ListPopup>,
    /// A bisect in progress (the Log title says where it stands).
    bisect: Option<ops::bisect::State>,
    /// A bisect step landed: put the Log cursor on the commit under test
    /// once the refresh brings the rows.
    bisect_follow: bool,
    /// `[git] commands` that passed validation.
    customs: Vec<ops::custom::Custom>,
    /// A custom command's output viewer.
    custom_out: Option<views::CustomOut>,
}

/// What a template file looked like when its editor opened, so a
/// finalize can tell `:wq` (written) from `:q` (left untouched): both
/// close the editor the same way.
#[derive(Clone)]
struct Opened {
    template: String,
    mtime: Option<std::time::SystemTime>,
}

impl Opened {
    /// Write `template` to `path` and remember it.
    fn write(path: &std::path::Path, template: String) -> Result<Opened, String> {
        std::fs::write(path, &template).map_err(|e| format!("write {}: {e}", path.display()))?;
        let mtime = std::fs::metadata(path).and_then(|m| m.modified()).ok();
        Ok(Opened { template, mtime })
    }

    /// Whether `path` was saved since (its text or its mtime moved).
    fn written(&self, path: &std::path::Path) -> bool {
        let now = std::fs::metadata(path).and_then(|m| m.modified()).ok();
        let text = std::fs::read_to_string(path).unwrap_or_default();
        text != self.template || now != self.mtime
    }
}

/// The system clipboard (`arboard`).
fn system_clipboard(text: &str) -> Result<(), String> {
    arboard::Clipboard::new()
        .and_then(|mut c| c.set_text(text.to_string()))
        .map_err(|e| format!("clipboard: {e}"))
}

/// What a submitted [`Form`] does.
#[derive(Clone, Debug)]
enum FormPurpose {
    /// `n` in Branches: create (and check out) a branch at `from`.
    NewBranch { from: String },
    /// `R` in Branches.
    RenameBranch { old: String },
    /// `D` in Branches: the branch name typed to confirm `-D`.
    ForceDelete { name: String },
    /// `m` in Branches: merge `branch` (the `--no-ff` toggle).
    Merge { branch: String },
    /// `P`: the push mode choice.
    Push { branch: String, remote: String },
    /// `--force-with-lease` chosen: the branch name typed to confirm.
    ForcePush { branch: String },
    /// `p`: the pull mode choice.
    Pull,
    /// `n` in Stashes: message + flags.
    StashPush,
    /// `r` in Stashes.
    StashRename { idx: usize },
    /// `/` in Log.
    LogSearch,
    /// `f` in Log.
    LogPath,
    /// `x` in the rebase planner: an `exec` line after the cursor row.
    RebaseExec,
    /// `g` in Log / the reflog: the reset mode for `target`.
    Reset { target: String, label: String },
    /// `hard` chosen: the word typed to confirm.
    ResetHard { target: String, label: String },
    /// `t` in Log: tag name + optional message for `sha`.
    Tag { sha: String, short: String },
    /// `B` in Log: the good commit, `bad` the cursor's.
    BisectStart { bad: String },
    /// `a` in the worktree list: branch + path.
    WorktreeAdd,
    /// `m` in the PRs pane: the merge method.
    PrMerge { number: u64 },
    /// The PR number typed to confirm the merge.
    PrMergeConfirm {
        number: u64,
        method: ops::pr::MergeMethod,
    },
}

/// State for the conflict-resolve popup (`M` in the Status pane on a
/// `U`-marked file). Reads the file from disk, parses standard
/// `<<<<<<<` / `=======` / `>>>>>>>` conflict blocks, and walks the
/// user through accepting `ours` / `theirs` / `both` per hunk. On
/// commit (`w`) we rebuild the file from the per-hunk choices, write
/// it, and `git add`.
struct ResolveUi {
    /// Repo-relative path (echoed from `FileStatus.path`).
    file: String,
    /// Linear parse of the file: alternating `Text` runs (unchanged)
    /// and `Hunk` runs (conflict blocks). Order matters — rebuild
    /// walks this top-to-bottom.
    parts: Vec<ConflictPart>,
    /// Cursor into `parts`, scoped to hunks only. We translate this
    /// index into "the Nth hunk" lazily so j/k feel natural.
    hunk_cursor: usize,
    /// Scroll offset for the rendered list.
    scroll: usize,
    /// `Some(message)` while we're awaiting confirmation that all
    /// hunks have a non-`Pending` choice. Cleared when the user picks
    /// or presses `q`.
    pending_msg: Option<String>,
}

#[derive(Clone)]
enum ConflictPart {
    /// One or more "calm" lines (no conflict markers) that get copied
    /// through verbatim on resolve.
    Text(Vec<String>),
    /// One <<<<<<<…>>>>>>> block.
    Hunk {
        ours_label: String,
        theirs_label: String,
        ours: Vec<String>,
        theirs: Vec<String>,
        choice: ResolveChoice,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ResolveChoice {
    Pending,
    Ours,
    Theirs,
    Both,
}

/// State for the interactive-rebase planner popup (`I` chord in the
/// Log pane, after the user selected the base commit). Holds the
/// loaded commit list and the per-row planner action; on commit (`x`)
/// we serialize it to git's todo format and dispatch
/// `GitOp::RebaseExecute`.
struct RebaseUi {
    /// Short sha of the base — what the user selected in the Log
    /// pane. The rebase walks `base_sha..HEAD`.
    base_sha: String,
    /// Commit subject for the base, used in the popup title for
    /// orientation. Falls back to "(loading…)" while
    /// `RebaseCandidates` is in flight.
    base_subject: String,
    /// The commits being rebased, oldest first. Populated by
    /// `GitOutcome::RebaseCandidates`. Each entry carries its own
    /// `action` — the planner.
    rows: Vec<RebaseRow>,
    cursor: usize,
    /// True while waiting for `git log <base>..HEAD` to land.
    loading: bool,
    /// Last error from execute / continue / abort. Shown inline in the
    /// popup so the user doesn't lose the message when the global
    /// status line scrolls away.
    last_error: Option<String>,
}

#[derive(Clone)]
struct RebaseRow {
    sha_short: String,
    subject: String,
    action: RebaseAction,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RebaseAction {
    Pick,
    Squash,
    Fixup,
    Drop,
    /// Stop after this commit to amend it (`Y` continues).
    Edit,
    /// An `exec <command>` line (the row's `subject` is the command).
    Exec,
}

impl RebaseAction {
    fn keyword(self) -> &'static str {
        match self {
            RebaseAction::Pick => "pick",
            RebaseAction::Squash => "squash",
            RebaseAction::Fixup => "fixup",
            RebaseAction::Drop => "drop",
            RebaseAction::Edit => "edit",
            RebaseAction::Exec => "exec",
        }
    }

    fn label(self) -> &'static str {
        match self {
            RebaseAction::Pick => "pick   ",
            RebaseAction::Squash => "squash ",
            RebaseAction::Fixup => "fixup  ",
            RebaseAction::Drop => "drop   ",
            RebaseAction::Edit => "edit   ",
            RebaseAction::Exec => "exec   ",
        }
    }

    fn color(self) -> Color {
        match self {
            RebaseAction::Pick => Color::LightGreen,
            RebaseAction::Squash => Color::LightCyan,
            RebaseAction::Fixup => Color::LightMagenta,
            RebaseAction::Drop => Color::LightRed,
            RebaseAction::Edit => Color::LightYellow,
            RebaseAction::Exec => Color::LightBlue,
        }
    }
}

/// git's todo file for the planner's rows: one `<action> <sha> <subject>`
/// line per commit (`drop` kept so the intent survives a resume), one
/// `exec <command>` line per exec row.
fn rebase_todo(rows: &[RebaseRow]) -> String {
    let mut todo = String::new();
    for row in rows {
        if row.action == RebaseAction::Exec {
            todo.push_str(&format!("exec {}\n", row.subject));
        } else {
            todo.push_str(&format!(
                "{} {} {}\n",
                row.action.keyword(),
                row.sha_short,
                row.subject
            ));
        }
    }
    todo
}

/// State for the blame popup (`gb` chord in the Diff pane).
struct BlameUi {
    /// Path being blamed (repo-relative, as `git blame` echoes it).
    file: String,
    /// Raw `git blame --date=short <file>` output lines.
    lines: Vec<String>,
    /// Cursor into `lines`.
    cursor: usize,
    /// Scroll offset for the rendered list.
    scroll: usize,
    /// Set while waiting for the async git-blame to land.
    loading: bool,
}

/// Inline editor modal for commit messages and PR bodies. Owns its own
/// `Buffer` (no LSP — these are plain markdown) and remembers what it was
/// opened for so finalize knows whether to run `git commit` or a `gh`
/// subcommand on save.
struct BodyModal {
    buffer: Buffer,
    title: String,
    kind: BodyKind,
}

#[derive(Clone)]
enum BodyKind {
    /// Commit message at `.git/COMMIT_EDITMSG`. Saved file is fed straight
    /// to `git commit -F`.
    Commit { msg_path: PathBuf },
    /// `a` in Status: HEAD's message, fed to `git commit --amend -F`.
    Amend { msg_path: PathBuf },
    /// `r` in Log: `sha`'s message, fed to `ops::commit::reword`.
    Reword { sha: String, msg_path: PathBuf },
    /// PR approve / comment / create. Saved file is processed the same way
    /// as the previous suspend-to-$EDITOR flow (strip comments, etc.).
    Pr(PendingPrAction),
    /// The ship pipeline's commit stop: `:wq` commits, `:q` aborts.
    ShipCommit { msg_path: PathBuf, opened: Opened },
    /// The ship pipeline's PR stop: `:wq` runs `gh pr create`.
    ShipPr {
        body_file: PathBuf,
        opened: Opened,
        base: String,
        head: String,
    },
    /// `c` / `s` in a PR review: a new inline comment on `anchor`.
    Inline {
        number: u64,
        anchor: Anchor,
        body_file: PathBuf,
        commit_id: String,
        opened: Opened,
    },
    /// `A` / `R` / `C` in a PR review: the review's body.
    ReviewSubmit {
        number: u64,
        event: ReviewEvent,
        body_file: PathBuf,
        commit_id: String,
        opened: Opened,
    },
}

/// State for the PR popup (toggled by `H`).
struct PrUi {
    mode: PrMode,
    list: Vec<Pr>,
    cursor: usize,
    detail: Option<PrDetail>,
    last_error: Option<String>,
}

/// State for the stash popup (toggled by `T`). Mirrors `PrUi` but
/// trimmed — stashes have no per-row "detail object", just a diff
/// blob that lives in the Diff pane via `GitOutcome::Diff`. The
/// detail-mode here is just "we're focused on a single stash; its
/// diff loaded into the main Diff pane."
struct StashUi {
    mode: StashMode,
    list: Vec<crate::git::cmd::Stash>,
    cursor: usize,
    last_error: Option<String>,
}

enum StashMode {
    /// Initial fetch in flight.
    Loading,
    /// Stash list visible.
    List,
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
    /// `gh api ... /comments` in flight for the threads sub-view.
    ThreadsLoading(u64),
    /// Review threads loaded — list of per-line threads, scrollable.
    Threads(PrThreadsState),
}

/// One review thread (top-level review comment + replies). Top-level
/// is determined by `in_reply_to == None`; the rest chain off it via
/// the `id` → `in_reply_to` field. We collapse the chain into the
/// `chain` Vec ordered by `created_at`.
struct PrThread {
    path: String,
    /// 1-indexed position in the PR diff. `None` when GitHub has
    /// marked the thread "outdated" against the current commits.
    position: Option<u64>,
    /// The hunk-relative line text echoed alongside the position. Used
    /// to give the thread a visible anchor when the diff isn't open.
    diff_hunk_excerpt: String,
    /// `chain[0]` is the top-level comment; the rest are replies in
    /// creation order.
    chain: Vec<crate::git::cmd::PrReviewComment>,
    /// The GraphQL thread id (`x` resolves it), when known.
    thread_id: Option<String>,
    /// Resolved on GitHub (drawn dimmed).
    resolved: bool,
}

struct PrThreadsState {
    number: u64,
    threads: Vec<PrThread>,
    /// Selected thread index.
    cursor: usize,
}

#[derive(Clone)]
struct PendingPrAction {
    kind: PrActionKind,
    /// PR number for Approve / Comment. Unset (0) for Create.
    number: u64,
    body_file: PathBuf,
    /// For `PrActionKind::Reply`: the comment id we're replying to.
    /// `None` for every other kind.
    in_reply_to_id: Option<u64>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PrActionKind {
    Approve,
    Comment,
    Create,
    /// Reply to an existing review-comment thread. The `in_reply_to_id`
    /// is stored on `PendingPrAction` via the parent-comment id so the
    /// gh-api call knows which thread to post to.
    Reply,
}

#[derive(Clone)]
enum PendingConfirm {
    /// `y` dispatches `op`; the footer shows `prompt`.
    Op { prompt: String, op: GitOp },
    /// Amending a commit that is already on its upstream.
    AmendPushed { edit: bool, message: String },
    /// `d` in the review: discard `patch` from file `file`.
    ReviewDiscard {
        file: usize,
        patch: String,
        what: String,
    },
}

impl PendingConfirm {
    fn prompt(&self) -> String {
        match self {
            PendingConfirm::Op { prompt, .. } => prompt.clone(),
            PendingConfirm::AmendPushed { .. } => {
                "HEAD is already pushed - amend anyway (needs a force push) ? ".into()
            }
            PendingConfirm::ReviewDiscard { what, .. } => {
                format!("discard the {what} from the work tree ? ")
            }
        }
    }
}

/// A row of the Branches pane: a branch (index into `branches`) or the
/// `remotes/` fold header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BranchRow {
    Branch(usize),
    Remotes,
}

/// The Status row or Log row the Preview shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PreviewSource {
    Status(usize),
    Log(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pane {
    Branches,
    Status,
    Log,
    /// The Preview pane (the old Diff pane; `D` still focuses it).
    Diff,
    /// Open PRs (`O`).
    Prs,
    /// Stashes (`Z`).
    Stashes,
}

impl Pane {
    /// The left-column pane this is; `None` for the main (Preview) pane.
    fn left_pane(self) -> Option<layout::LeftPane> {
        use layout::LeftPane as L;
        match self {
            Pane::Status => Some(L::Files),
            Pane::Branches => Some(L::Branches),
            Pane::Log => Some(L::Commits),
            Pane::Stashes => Some(L::Stashes),
            Pane::Prs => Some(L::Prs),
            Pane::Diff => None,
        }
    }

    fn from_left(p: layout::LeftPane) -> Pane {
        use layout::LeftPane as L;
        match p {
            L::Files => Pane::Status,
            L::Branches => Pane::Branches,
            L::Commits => Pane::Log,
            L::Stashes => Pane::Stashes,
            L::Prs => Pane::Prs,
        }
    }
}

impl GitTab {
    /// `self.rt.spawn(fut)` with this session's child env (the active
    /// profile's `env` part) scoped around it: every `git` / `gh` the
    /// future runs through `gitcmd` gets it.
    fn spawn_git<F>(&self, fut: F)
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        self.rt
            .spawn(gitcmd::with_child_env(self.ctx.child_env(), fut));
    }

    /// Nothing in flight and no Preview load pending: an op that writes
    /// the index cannot meet a refresh's `index.lock` (tests settle on it).
    pub fn settled(&self) -> bool {
        self.in_flight == 0 && self.pending_auto_diff.is_none()
    }

    pub fn new(
        rt: tokio::runtime::Handle,
        config: Arc<Config>,
        ctx: SessionCtx,
        kv: Arc<dyn KvStore>,
    ) -> Self {
        let repos = discover_repos(&config.git.repos);
        let (tx, rx) = mpsc::channel();
        let mut tab = Self {
            rt,
            ctx,
            config: config.clone(),
            repo_idx: (!repos.is_empty()).then_some(0),
            error: build_repo_error(&config, &repos),
            repos,
            cwd_repo: None,
            repo_chosen: false,
            branches: Vec::new(),
            status: Vec::new(),
            commits: Vec::new(),
            branch_cursor: 0,
            status_cursor: 0,
            log_cursor: 0,
            focus: Pane::Status,
            last_left: Pane::Status,
            diff: DiffView::new(
                "(preview)",
                "Move to a file in Status or a commit in Log to preview it; Enter opens the review.",
            ),
            preview_source: None,
            preview_key: None,
            preview_awaits_refresh: false,
            body_area: Rect::default(),
            dropdown_open: false,
            dropdown_cursor: 0,
            tx,
            rx,
            in_flight: 0,
            last_status_msg: None,
            last_error: None,
            error_ui: None,
            pending_g: false,
            pending_confirm: None,
            body_modal: None,
            body_draft_rx: None,
            body_draft_accum: String::new(),
            body_draft_preamble: String::new(),
            pending_auto_diff: None,
            prs: None,
            stashes: None,
            blame: None,
            resolve: None,
            rebase: None,
            review: None,
            review_token: 0,
            review_split: false,
            review_caches: Arc::new(review::Caches::new()),
            viewed_mem: HashMap::new(),
            kv,
            pending_action: None,
            pr_pane: PrPane::default(),
            stash_pane: Vec::new(),
            stash_cursor: 0,
            ahead_behind: None,
            gh_program: "gh",
            log_query: LogQuery::default(),
            log_limit: ops::log::PAGE,
            log_more: false,
            remotes_open: false,
            form: None,
            in_progress: None,
            open_conflict_after_refresh: false,
            refresh_got_panes: false,
            refresh_got_log: false,
            clipboard: system_clipboard,
            last_copied: None,
            ship: None,
            ship_open: false,
            ship_token: 0,
            body_draft_suffix: String::new(),
            pr_drafts: HashMap::new(),
            log_anchor: None,
            reflog: None,
            list_popup: None,
            bisect: None,
            bisect_follow: false,
            customs: Vec::new(),
            custom_out: None,
        };
        // Open on the repo the session was launched in, not the first
        // configured one. Stats only (no child process).
        tab.apply_cwd_repo();
        if let Some(name) = tab.current_repo().map(|r| r.name.clone()) {
            tab.diff.set("(preview)", &format!("loading {name}..."));
            tab.preview_awaits_refresh = true;
            tab.dispatch(GitOp::Refresh);
        }
        tab.load_customs();
        tab
    }

    /// Drain async results from the channel into local state. Called from
    /// `Tab::poll` every loop iteration — never from `render` — so a result
    /// landing after the shell's settle window still merges and asks for a
    /// redraw. Returns whether anything changed.
    fn drain(&mut self) -> bool {
        let mut changed = self.drain_body_draft();
        changed |= self.fire_auto_diff_if_ready();
        loop {
            match self.rx.try_recv() {
                Ok(outcome) => {
                    changed = true;
                    // The PR pane's `gh` call isn't counted: a slow
                    // network shouldn't pin the header's `loading...`.
                    if !matches!(
                        outcome,
                        GitOutcome::PrPane(_) | GitOutcome::ShipOutput { .. }
                    ) {
                        self.in_flight = self.in_flight.saturating_sub(1);
                    }
                    match outcome {
                        GitOutcome::ShipCommands { token, commands } => {
                            self.merge_ship_commands(token, commands)
                        }
                        GitOutcome::ShipPrepared {
                            token,
                            step,
                            result,
                        } => self.merge_ship_prepared(token, step, result),
                        GitOutcome::ShipOutput { token, step, line } => {
                            if let Some(p) = self.ship.as_mut().filter(|p| p.token == token) {
                                p.push_output(step, line);
                            }
                        }
                        GitOutcome::ShipDone {
                            token,
                            step,
                            result,
                        } => self.merge_ship_done(token, step, result),
                        GitOutcome::Gh { then, result } => self.merge_gh(then, result),
                        GitOutcome::Reflog(r) => self.merge_reflog(r),
                        GitOutcome::ListLoaded { kind, result } => self.merge_list(kind, result),
                        GitOutcome::Bisect(r) => self.merge_bisect(r),
                        GitOutcome::BisectActive(testing) => match testing {
                            Some(t) => {
                                if self.bisect.is_none() {
                                    self.bisect = Some(ops::bisect::State {
                                        testing: Some(t),
                                        ..Default::default()
                                    });
                                }
                            }
                            None => self.bisect = None,
                        },
                        GitOutcome::CustomDone { name, result } => self.merge_custom(name, result),
                        GitOutcome::PrPane(r) => {
                            self.pr_pane.fetching = false;
                            match r {
                                Ok(list) => {
                                    self.pr_pane.list = list;
                                    self.pr_pane.error = None;
                                    clamp_cursor(&mut self.pr_pane.cursor, self.pr_pane.list.len());
                                }
                                Err(e) => {
                                    self.pr_pane.list.clear();
                                    self.pr_pane.error = Some(e);
                                }
                            }
                        }
                        GitOutcome::PrRange(r) => self.merge_pr_range(r),
                        GitOutcome::StashPane(list) => {
                            self.stash_pane = list;
                            clamp_cursor(&mut self.stash_cursor, self.stash_pane.len());
                        }
                        GitOutcome::AheadBehind(ab) => self.ahead_behind = ab,
                        GitOutcome::InProgress(p) => self.in_progress = p,
                        GitOutcome::AmendChecked {
                            edit,
                            pushed,
                            message,
                        } => {
                            if pushed {
                                self.pending_confirm =
                                    Some(PendingConfirm::AmendPushed { edit, message });
                            } else {
                                self.proceed_amend(edit, message);
                            }
                        }
                        GitOutcome::RewordMessage { sha, message } => match message {
                            Ok(m) => self.open_reword_editor(sha, m),
                            Err(e) => self.last_status_msg = Some(e),
                        },
                        GitOutcome::LogPage {
                            query,
                            limit,
                            rows,
                            refresh,
                        } => {
                            if query == self.log_query && limit == self.log_limit {
                                match rows {
                                    Ok(rows) => {
                                        self.set_log_rows(rows);
                                        self.follow_bisect();
                                    }
                                    Err(e) => self.last_status_msg = Some(e),
                                }
                            }
                            if refresh {
                                self.refresh_got_log = true;
                                self.finish_refresh();
                            } else if self.focus == Pane::Log {
                                // A new query / page: the Preview follows
                                // the cursor commit.
                                self.preview_follow(Pane::Log);
                            }
                        }
                        GitOutcome::Conflict(msg) => {
                            self.last_status_msg = Some(msg);
                            self.open_conflict_after_refresh = true;
                            self.dispatch(GitOp::Refresh);
                        }
                        GitOutcome::Discarded(r) => {
                            match r {
                                Ok(m) => {
                                    self.last_status_msg = Some(m);
                                    self.dispatch(GitOp::Refresh);
                                }
                                Err(e) => self.note_error(e),
                            }
                            self.load_preview();
                        }
                        GitOutcome::ReviewListed { token, result } => {
                            self.merge_review_listing(token, result)
                        }
                        GitOutcome::ReviewDiffs { token, diffs } => {
                            self.merge_review_diffs(token, diffs)
                        }
                        GitOutcome::ReviewApplied {
                            token,
                            file,
                            result,
                        } => self.merge_review_applied(token, file, result),
                        GitOutcome::ReviewStaged { token, result } => {
                            self.merge_review_staged(token, result)
                        }
                        GitOutcome::Refreshed {
                            mut branches,
                            status,
                        } => {
                            // Pin the current branch to the top of the
                            // list. Rest stays in the order git emits
                            // (which is mostly alphabetical).
                            if let Some(i) = branches.iter().position(|b| b.current)
                                && i != 0
                            {
                                let cur = branches.remove(i);
                                branches.insert(0, cur);
                            }
                            self.branches = branches;
                            self.status = status;
                            let n_rows = self.branch_rows().len();
                            clamp_cursor(&mut self.branch_cursor, n_rows);
                            clamp_cursor(&mut self.status_cursor, self.status.len());
                            self.refresh_got_panes = true;
                            self.finish_refresh();
                        }
                        GitOutcome::Diff { label, body } => {
                            self.diff.set(label, &body);
                        }
                        GitOutcome::Error(msg) => {
                            self.note_error(msg);
                            if std::mem::take(&mut self.preview_awaits_refresh) {
                                self.diff.set("(preview)", NOTHING_TO_PREVIEW);
                            }
                        }
                        GitOutcome::Done(msg) => {
                            self.last_status_msg = Some(msg);
                            // Any successful write op should refresh the
                            // panes so the user sees the new state.
                            self.dispatch(GitOp::Refresh);
                            // ... and the reflog / list popup showing it.
                            if self.reflog.is_some() {
                                self.dispatch(GitOp::LoadReflog);
                            }
                            self.reload_list();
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
                        GitOutcome::StashList(list) => {
                            if let Some(ui) = self.stashes.as_mut() {
                                ui.cursor = 0;
                                ui.list = list;
                                ui.mode = StashMode::List;
                                ui.last_error = None;
                            }
                        }
                        GitOutcome::Blame { file, lines } => {
                            if let Some(ui) = self.blame.as_mut() {
                                // Late responses for a different
                                // file (user rapidly retriggered)
                                // get dropped.
                                if ui.file == file {
                                    ui.lines = lines;
                                    ui.cursor = 0;
                                    ui.scroll = 0;
                                    ui.loading = false;
                                }
                            }
                        }
                        GitOutcome::PrReviewThreads {
                            number,
                            comments,
                            states,
                        } => {
                            // Drop responses if the user already closed
                            // the popup or navigated to a different PR.
                            let still_pending = matches!(
                                self.prs.as_ref().map(|u| &u.mode),
                                Some(PrMode::ThreadsLoading(n)) if *n == number
                            );
                            if still_pending {
                                let mut threads = group_review_threads(comments);
                                for t in &mut threads {
                                    if let Some((id, resolved)) =
                                        t.chain.first().and_then(|c| states.get(&c.id))
                                    {
                                        t.thread_id = Some(id.clone());
                                        t.resolved = *resolved;
                                    }
                                }
                                if let Some(ui) = self.prs.as_mut() {
                                    ui.mode = PrMode::Threads(PrThreadsState {
                                        number,
                                        threads,
                                        cursor: 0,
                                    });
                                }
                            }
                        }
                        GitOutcome::RebaseCandidates { base_sha, commits } => {
                            if let Some(ui) = self.rebase.as_mut() {
                                // Discard late responses for a stale
                                // open — user already closed + reopened
                                // against a different base.
                                if ui.base_sha == base_sha {
                                    let n = commits.len();
                                    ui.base_subject = if n == 0 {
                                        format!(
                                            "no commits ahead of {} - nothing to rebase",
                                            ui.base_sha
                                        )
                                    } else {
                                        format!(
                                            "{} commit{} since {}",
                                            n,
                                            if n == 1 { "" } else { "s" },
                                            ui.base_sha
                                        )
                                    };
                                    ui.rows = commits
                                        .into_iter()
                                        .map(|c| RebaseRow {
                                            sha_short: c.sha_short,
                                            subject: c.subject,
                                            action: RebaseAction::Pick,
                                        })
                                        .collect();
                                    ui.cursor = 0;
                                    ui.loading = false;
                                }
                            }
                        }
                    }
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => break,
            }
        }
        if let Some(ui) = self.review.as_mut() {
            changed |= ui.tick();
            ui.refresh_visible();
        }
        self.pump_review();
        changed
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
                self.refresh_side_panes(&repo, false);
                let (query, limit) = (self.log_query.clone(), self.log_limit);
                // The Log page runs beside branches + status and lands on
                // its own, so the Status pane never waits for the graph.
                self.in_flight = self.in_flight.saturating_add(1);
                let (log_tx, log_path) = (tx.clone(), repo.path.clone());
                self.spawn_git(async move {
                    let rows = ops::log::load(&log_path, &query, limit).await;
                    let _ = log_tx.send(GitOutcome::LogPage {
                        query,
                        limit,
                        rows,
                        refresh: true,
                    });
                });
                self.spawn_git(async move {
                    let path = repo.path.clone();
                    let (b, s) = tokio::join!(
                        gitcmd::branches(path.clone()),
                        gitcmd::status(path.clone()),
                    );
                    let outcome = match (b, s) {
                        (Ok(branches), Ok(status)) => GitOutcome::Refreshed { branches, status },
                        (Err(e), _) | (_, Err(e)) => GitOutcome::Error(e),
                    };
                    let _ = tx.send(outcome);
                });
            }
            GitOp::LoadDiff { path, staged } => {
                self.spawn_git(async move {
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
                                Err(_) => String::from("(no diff - file is empty or removed)"),
                            }
                        }
                        Ok(s) => s,
                        // Into the preview, so it doesn't sit on
                        // `loading ...` after a failed load.
                        Err(e) => e,
                    };
                    let _ = tx.send(GitOutcome::Diff { label, body });
                });
            }
            GitOp::LoadShow { sha } => {
                self.spawn_git(async move {
                    let label = format!("show: {sha}");
                    let body = gitcmd::show(repo.path.clone(), sha)
                        .await
                        .unwrap_or_else(|e| e);
                    let _ = tx.send(GitOutcome::Diff { label, body });
                });
            }
            GitOp::Stage(path) => {
                let path_clone = path.clone();
                self.spawn_git(async move {
                    let _ = tx.send(match gitcmd::stage(repo.path.clone(), path_clone).await {
                        Ok(msg) => GitOutcome::Done(msg),
                        Err(e) => GitOutcome::Error(e),
                    });
                });
            }
            GitOp::Unstage(path) => {
                self.spawn_git(async move {
                    let _ = tx.send(match gitcmd::unstage(repo.path.clone(), path).await {
                        Ok(msg) => GitOutcome::Done(msg),
                        Err(e) => GitOutcome::Error(e),
                    });
                });
            }
            GitOp::StageAll => {
                self.spawn_git(async move {
                    let _ = tx.send(match gitcmd::stage_all(repo.path.clone()).await {
                        Ok(msg) => GitOutcome::Done(msg),
                        Err(e) => GitOutcome::Error(e),
                    });
                });
            }
            GitOp::UnstageAll => {
                self.spawn_git(async move {
                    let _ = tx.send(match gitcmd::unstage_all(repo.path.clone()).await {
                        Ok(msg) => GitOutcome::Done(msg),
                        Err(e) => GitOutcome::Error(e),
                    });
                });
            }
            GitOp::Discard(path) => {
                self.spawn_git(async move {
                    let _ = tx.send(match gitcmd::discard(repo.path.clone(), path).await {
                        Ok(msg) => GitOutcome::Done(msg),
                        Err(e) => GitOutcome::Error(e),
                    });
                });
            }
            GitOp::Checkout(branch) => {
                self.spawn_git(async move {
                    let _ = tx.send(match gitcmd::checkout(repo.path.clone(), branch).await {
                        Ok(msg) => GitOutcome::Done(msg),
                        Err(e) => GitOutcome::Error(e),
                    });
                });
            }
            GitOp::PushWith { mode, branch } => {
                self.spawn_git(async move {
                    let remote = ops::remote::default_remote(&repo.path).await;
                    let r = ops::remote::push(&repo.path, mode, &remote, &branch).await;
                    let _ = tx.send(done_or_conflict(r));
                });
            }
            GitOp::PullWith(mode) => {
                self.spawn_git(async move {
                    let r = ops::remote::pull(&repo.path, mode).await;
                    let _ = tx.send(done_or_conflict(r));
                });
            }
            GitOp::Fetch => {
                self.spawn_git(async move {
                    let r = ops::remote::fetch(&repo.path).await;
                    let _ = tx.send(done_or_conflict(r));
                });
            }
            GitOp::BranchWrite { args, ok } => {
                self.spawn_git(async move {
                    let r = ops::branch::write(&repo.path, args, ok).await;
                    let _ = tx.send(done_or_conflict(r));
                });
            }
            GitOp::Integrate { args, what } => {
                self.spawn_git(async move {
                    let r = ops::branch::integrate(&repo.path, args, what).await;
                    let _ = tx.send(done_or_conflict(r));
                });
            }
            GitOp::AmendCheck { edit } => {
                self.spawn_git(async move {
                    let (pushed, message) = tokio::join!(
                        ops::commit::head_is_pushed(&repo.path),
                        ops::commit::message(&repo.path, "HEAD"),
                    );
                    let _ = tx.send(match message {
                        Ok(message) => GitOutcome::AmendChecked {
                            edit,
                            pushed,
                            message,
                        },
                        Err(e) => GitOutcome::Error(format!("amend: {e}")),
                    });
                });
            }
            GitOp::Amend { msg_file } => {
                self.spawn_git(async move {
                    let r = ops::commit::amend(&repo.path, msg_file.as_deref()).await;
                    if let Some(f) = &msg_file {
                        let _ = std::fs::remove_file(f);
                    }
                    let _ = tx.send(done_or_conflict(r));
                });
            }
            GitOp::RewordLoad { sha } => {
                self.spawn_git(async move {
                    let message = ops::commit::message(&repo.path, &sha).await;
                    let _ = tx.send(GitOutcome::RewordMessage { sha, message });
                });
            }
            GitOp::Reword { sha, msg_file } => {
                self.spawn_git(async move {
                    let r = ops::commit::reword(&repo.path, &sha, &msg_file).await;
                    let _ = std::fs::remove_file(&msg_file);
                    let _ = tx.send(done_or_conflict(r));
                });
            }
            GitOp::LoadLog { query, limit } => {
                self.spawn_git(async move {
                    let rows = ops::log::load(&repo.path, &query, limit).await;
                    let _ = tx.send(GitOutcome::LogPage {
                        query,
                        limit,
                        rows,
                        refresh: false,
                    });
                });
            }
            GitOp::DiscardPatch { patch } => {
                self.spawn_git(async move {
                    let r = ops::commit::discard_patch(&repo.path, &patch).await;
                    let _ = tx.send(GitOutcome::Discarded(r));
                });
            }
            GitOp::PrList => {
                self.spawn_git(async move {
                    let _ = tx.send(match gitcmd::pr_list(repo.path.clone()).await {
                        Ok(list) => GitOutcome::PrList(list),
                        Err(e) => GitOutcome::Error(e),
                    });
                });
            }
            GitOp::PrView(number) => {
                self.spawn_git(async move {
                    let _ = tx.send(match gitcmd::pr_view(repo.path.clone(), number).await {
                        Ok(d) => GitOutcome::PrDetail(d),
                        Err(e) => GitOutcome::Error(e),
                    });
                });
            }
            GitOp::PrRange => {
                self.spawn_git(async move {
                    let r = ops::pr::pr_range(&repo.path).await;
                    let _ = tx.send(GitOutcome::PrRange(r));
                });
            }
            GitOp::LoadPrDiff(number) => {
                self.spawn_git(async move {
                    let label = format!("PR #{number}");
                    let body = match gitcmd::pr_diff(repo.path.clone(), number).await {
                        Ok(s) if s.trim().is_empty() => {
                            format!("(PR #{number} has no diff)")
                        }
                        Ok(s) => s,
                        Err(e) => {
                            // A load, not a write: one footer line.
                            let _ = tx.send(GitOutcome::Error(error_view::one_line(&e)));
                            return;
                        }
                    };
                    let _ = tx.send(GitOutcome::Diff { label, body });
                });
            }
            GitOp::StashList => {
                self.spawn_git(async move {
                    let _ = tx.send(match gitcmd::stash_list(repo.path.clone()).await {
                        Ok(list) => GitOutcome::StashList(list),
                        Err(e) => GitOutcome::Error(e),
                    });
                });
            }
            GitOp::StashShow(idx) => {
                self.spawn_git(async move {
                    let label = format!("stash@{{{idx}}}");
                    let body = match gitcmd::stash_show(repo.path.clone(), idx).await {
                        Ok(s) if s.trim().is_empty() => {
                            format!("(stash@{{{idx}}} is empty)")
                        }
                        Ok(s) => s,
                        Err(e) => {
                            let _ = tx.send(GitOutcome::Error(error_view::one_line(&e)));
                            return;
                        }
                    };
                    let _ = tx.send(GitOutcome::Diff { label, body });
                });
            }
            GitOp::StashPush(opts) => {
                self.spawn_git(async move {
                    let r = ops::stash::push(&repo.path, &opts).await;
                    let _ = tx.send(done_or_conflict(r));
                });
            }
            GitOp::StashEntry { verb, idx } => {
                self.spawn_git(async move {
                    let r = ops::stash::entry(&repo.path, verb, idx).await;
                    let _ = tx.send(done_or_conflict(r));
                });
            }
            GitOp::StashRename { idx, message } => {
                self.spawn_git(async move {
                    let r = ops::stash::rename(&repo.path, idx, &message).await;
                    let _ = tx.send(done_or_conflict(r));
                });
            }
            GitOp::ApplyPatch { patch, reverse } => {
                self.spawn_git(async move {
                    let _ = tx.send(
                        match gitcmd::apply_patch_cached(repo.path.clone(), patch, reverse).await {
                            Ok(m) => GitOutcome::Done(m),
                            Err(e) => GitOutcome::Error(e),
                        },
                    );
                });
            }
            GitOp::Blame { file } => {
                let file_clone = file.clone();
                self.spawn_git(async move {
                    let _ = tx.send(match gitcmd::blame(repo.path.clone(), file).await {
                        Ok(lines) => GitOutcome::Blame { file: file_clone, lines },
                        Err(e) => GitOutcome::Error(e),
                    });
                });
            }
            GitOp::WriteResolved { file, content } => {
                self.spawn_git(async move {
                    let _ = tx.send(
                        match gitcmd::write_resolved(repo.path.clone(), file, content).await {
                            Ok(m) => GitOutcome::Done(m),
                            Err(e) => GitOutcome::Error(e),
                        },
                    );
                });
            }
            GitOp::RebaseCandidates { base_sha } => {
                let base_clone = base_sha.clone();
                self.spawn_git(async move {
                    let _ = tx.send(
                        match gitcmd::rebase_candidates(repo.path.clone(), base_sha).await {
                            Ok(commits) => GitOutcome::RebaseCandidates {
                                base_sha: base_clone,
                                commits,
                            },
                            Err(e) => GitOutcome::Error(e),
                        },
                    );
                });
            }
            GitOp::RebaseExecute { base_sha, todo } => {
                self.spawn_git(async move {
                    let r = gitcmd::rebase_execute(repo.path.clone(), base_sha, todo).await;
                    let r = r.map_err(|e| {
                        if ops::says_conflict(&e) {
                            format!("rebase: conflicts - resolve with M, Y continue, N abort ({e})")
                        } else {
                            e
                        }
                    });
                    let _ = tx.send(done_or_conflict(r));
                });
            }
            GitOp::RebaseContinue => {
                self.spawn_git(async move {
                    let r = ops::commit::continue_op(&repo.path).await.map_err(|e| {
                        if ops::says_conflict(&e) {
                            format!("{e} - conflicts: resolve with M, Y continue, N abort")
                        } else {
                            e
                        }
                    });
                    let _ = tx.send(done_or_conflict(r));
                });
            }
            GitOp::RebaseAbort => {
                self.spawn_git(async move {
                    let r = ops::commit::abort_op(&repo.path).await;
                    let _ = tx.send(done_or_conflict(r));
                });
            }
            GitOp::PrReviewThreads(number) => {
                let gh = self.gh_program;
                self.spawn_git(async move {
                    let _ = tx.send(
                        match gitcmd::pr_review_threads(repo.path.clone(), number).await {
                            Ok(comments) => {
                                // Resolve state lives in GraphQL only; without
                                // it the threads still list (`x` can't act).
                                let states =
                                    ops::pr::run_gh(gh, &repo.path, &ops::pr::threads_argv(number))
                                        .await
                                        .and_then(|s| ops::pr::parse_thread_states(&s))
                                        .unwrap_or_default();
                                GitOutcome::PrReviewThreads {
                                    number,
                                    comments,
                                    states,
                                }
                            }
                            Err(e) => GitOutcome::Error(e),
                        },
                    );
                });
            }
            GitOp::ShipCommands { token } => {
                let (config, kv) = (self.config.clone(), self.kv.clone());
                self.spawn_git(async move {
                    let commands = ship::load_commands(repo.path, config, kv).await;
                    let _ = tx.send(GitOutcome::ShipCommands { token, commands });
                });
            }
            GitOp::ShipPrepare { token, step, files } => {
                self.spawn_git(async move {
                    let result = ship::prepare(step, repo.path, files).await;
                    let _ = tx.send(GitOutcome::ShipPrepared {
                        token,
                        step,
                        result,
                    });
                });
            }
            GitOp::ShipRun {
                token,
                step,
                program,
                args,
            } => {
                self.spawn_git(async move {
                    let out = tx.clone();
                    let emit = move |line: String| {
                        let _ = out.send(GitOutcome::ShipOutput { token, step, line });
                    };
                    let result = ship::run_streamed(&repo.path, &program, &args, emit).await;
                    let _ = tx.send(GitOutcome::ShipDone {
                        token,
                        step,
                        result,
                    });
                });
            }
            GitOp::Gh {
                program,
                args,
                then,
            } => {
                self.spawn_git(async move {
                    let result = ops::pr::run_gh(program, &repo.path, &args).await;
                    let _ = tx.send(GitOutcome::Gh { then, result });
                });
            }
            GitOp::Revert { sha } => {
                self.spawn_git(async move {
                    let r = ops::commit::revert(&repo.path, &sha).await;
                    let _ = tx.send(done_or_conflict(r));
                });
            }
            GitOp::LoadReflog => {
                self.spawn_git(async move {
                    let r = ops::reflog::load(&repo.path).await;
                    let _ = tx.send(GitOutcome::Reflog(r));
                });
            }
            GitOp::LoadList(kind) => {
                self.spawn_git(async move {
                    use views::{ListData, ListKind};
                    let p = &repo.path;
                    let result = match kind {
                        ListKind::Tags => ops::branch::tags(p).await.map(ListData::Tags),
                        ListKind::Worktrees => {
                            ops::worktree::list(p).await.map(ListData::Worktrees)
                        }
                        ListKind::Submodules => {
                            ops::worktree::submodules(p).await.map(ListData::Submodules)
                        }
                    };
                    let _ = tx.send(GitOutcome::ListLoaded { kind, result });
                });
            }
            GitOp::PushTag { name } => {
                self.spawn_git(async move {
                    let remote = ops::remote::default_remote(&repo.path).await;
                    let r = ops::branch::write(
                        &repo.path,
                        ops::branch::tag_push_argv(&remote, &name),
                        format!("pushed tag {name} to {remote}"),
                    )
                    .await;
                    let _ = tx.send(done_or_conflict(r));
                });
            }
            GitOp::Bisect { args } => {
                self.spawn_git(async move {
                    let r = ops::bisect::run(&repo.path, &args).await;
                    let _ = tx.send(GitOutcome::Bisect(r));
                });
            }
            GitOp::Custom { name, command } => {
                self.spawn_git(async move {
                    let result = ops::custom::run(&repo.path, &command).await;
                    let _ = tx.send(GitOutcome::CustomDone { name, result });
                });
            }
            GitOp::PrReviewReply { number, in_reply_to_id, body_file } => {
                self.spawn_git(async move {
                    // Resolve nameWithOwner once, then post on a blocking
                    // task (the `gh api` helper is sync — keeps the
                    // existing pr_* surface uniform).
                    let nw = match gitcmd::gh_name_with_owner(repo.path.clone()).await {
                        Ok(s) => s,
                        Err(e) => {
                            let _ = tx.send(GitOutcome::Error(e));
                            return;
                        }
                    };
                    let repo_path = repo.path.clone();
                    let bf = body_file.clone();
                    // The task-local env doesn't cross into the blocking
                    // pool: carry it.
                    let env = gitcmd::current_child_env();
                    let result = tokio::task::spawn_blocking(move || {
                        gitcmd::with_sync_child_env(env, || {
                            gitcmd::pr_review_reply_with_file(
                                &repo_path,
                                &nw,
                                number,
                                in_reply_to_id,
                                &bf,
                            )
                        })
                    })
                    .await
                    .unwrap_or_else(|e| Err(format!("reply task: {e}")));
                    let _ = std::fs::remove_file(&body_file);
                    let _ = tx.send(match result {
                        Ok(m) => GitOutcome::Done(m),
                        Err(e) => GitOutcome::Error(e),
                    });
                });
            }
        }
    }

    /// Open the blame popup for the file under the Diff-pane
    /// cursor. No-op when the cursor isn't sitting in a hunk
    /// (e.g. on a `commit <sha>` header line) or there's no
    /// active repo.
    fn open_blame_for_cursor(&mut self) {
        let Some(file) = self.diff.current_file_path() else {
            self.last_status_msg =
                Some("blame: cursor must be inside a hunk".into());
            return;
        };
        if self.current_repo().is_none() {
            self.last_status_msg = Some("no repo selected".into());
            return;
        }
        self.blame = Some(BlameUi {
            file: file.clone(),
            lines: Vec::new(),
            cursor: 0,
            scroll: 0,
            loading: true,
        });
        self.dispatch(GitOp::Blame { file });
    }

    fn close_blame(&mut self) {
        self.blame = None;
    }

    /// `M` in Status pane: parse the file's conflict markers and pop
    /// the resolve UI. Only acts on entries with `Conflict` kind —
    /// other rows surface a status-line message instead.
    fn open_resolve_for_cursor(&mut self) {
        let Some(entry) = self.status.get(self.status_cursor).cloned() else {
            return;
        };
        if entry.kind != StatusKind::Conflict {
            self.last_status_msg =
                Some("resolve: file isn't conflicted (U/U)".into());
            return;
        }
        let Some(repo) = self.current_repo() else {
            self.last_status_msg = Some("no repo selected".into());
            return;
        };
        let abs = repo.path.join(&entry.path);
        let text = match std::fs::read_to_string(&abs) {
            Ok(t) => t,
            Err(e) => {
                self.last_status_msg =
                    Some(format!("resolve: read {}: {e}", abs.display()));
                return;
            }
        };
        let parts = parse_conflict_parts(&text);
        let hunk_count = parts
            .iter()
            .filter(|p| matches!(p, ConflictPart::Hunk { .. }))
            .count();
        if hunk_count == 0 {
            self.last_status_msg = Some(format!(
                "resolve: no conflict markers in {} - was it already resolved? Run `git add` or refresh.",
                entry.path
            ));
            return;
        }
        self.resolve = Some(ResolveUi {
            file: entry.path,
            parts,
            hunk_cursor: 0,
            scroll: 0,
            pending_msg: None,
        });
    }

    fn close_resolve(&mut self) {
        self.resolve = None;
    }

    /// `I` in Log: open the rebase planner using the *cursor commit*
    /// as the base. The rebase walks the commits *after* it
    /// (`<sha>..HEAD`) — same semantics as
    /// `git rebase -i <sha>`. If no commit is selected, nothing
    /// happens.
    fn open_rebase_for_log_cursor(&mut self) {
        let Some(commit) = self.log_commit().cloned() else {
            return;
        };
        if self.current_repo().is_none() {
            self.last_status_msg = Some("no repo selected".into());
            return;
        }
        let base = commit.sha_short;
        self.rebase = Some(RebaseUi {
            base_sha: base.clone(),
            base_subject: format!("loading commits after {base}..."),
            rows: Vec::new(),
            cursor: 0,
            loading: true,
            last_error: None,
        });
        self.dispatch(GitOp::RebaseCandidates { base_sha: base });
    }

    fn close_rebase(&mut self) {
        self.rebase = None;
    }

    /// Serialize the planner to git's todo format and dispatch
    /// `RebaseExecute`. The popup closes; the rebase outcome lands in
    /// the global status line (and any conflict surfaces via the
    /// normal Refresh + Status pane "U/U" markers, which the user
    /// then drives through `M`).
    fn commit_rebase(&mut self) {
        let Some(ui) = self.rebase.as_ref() else { return };
        if ui.loading {
            return;
        }
        if ui.rows.is_empty() {
            self.last_status_msg = Some("rebase: nothing to do".into());
            self.close_rebase();
            return;
        }
        let first_commit = ui
            .rows
            .iter()
            .find(|r| !matches!(r.action, RebaseAction::Exec | RebaseAction::Drop))
            .map(|r| r.action);
        if matches!(
            first_commit,
            Some(RebaseAction::Squash | RebaseAction::Fixup)
        ) {
            self.last_status_msg = Some(
                "rebase: the first commit cannot be squash/fixup - pick something else"
                    .into(),
            );
            return;
        }
        let todo = rebase_todo(&ui.rows);
        let kept = ui
            .rows
            .iter()
            .filter(|r| !matches!(r.action, RebaseAction::Drop | RebaseAction::Exec))
            .count();
        if kept == 0 {
            self.last_status_msg =
                Some("rebase: every row is `drop` - pick or undo at least one".into());
            return;
        }
        let base = ui.base_sha.clone();
        self.close_rebase();
        self.dispatch(GitOp::RebaseExecute {
            base_sha: base,
            todo,
        });
        self.last_status_msg = Some("rebasing...".into());
    }

    /// `Y` (continue) / `N` (abort) work globally — useful when the
    /// rebase pauses mid-conflict and the popup has closed. They're
    /// no-ops when no rebase is in progress (git surfaces a clear
    /// error if so, routed to the status line).
    fn rebase_continue(&mut self) {
        self.dispatch(GitOp::RebaseContinue);
        self.last_status_msg = Some("rebase --continue...".into());
    }

    fn rebase_abort(&mut self) {
        self.dispatch(GitOp::RebaseAbort);
        self.last_status_msg = Some("rebase --abort...".into());
    }

    /// Rebuild the file from the resolve UI's per-hunk choices and
    /// dispatch a `WriteResolved` op. Returns false (and sets a
    /// status message) if any hunk is still `Pending`.
    fn commit_resolve(&mut self) {
        let Some(ui) = self.resolve.as_mut() else { return };
        if ui.parts.iter().any(|p| {
            matches!(
                p,
                ConflictPart::Hunk {
                    choice: ResolveChoice::Pending,
                    ..
                }
            )
        }) {
            ui.pending_msg = Some(
                "some hunks still pending - pick o/t/b for each (or q to cancel)".into(),
            );
            return;
        }
        let mut out = String::new();
        for part in &ui.parts {
            match part {
                ConflictPart::Text(lines) => {
                    for l in lines {
                        out.push_str(l);
                        out.push('\n');
                    }
                }
                ConflictPart::Hunk {
                    ours,
                    theirs,
                    choice,
                    ..
                } => {
                    let chosen: &[String] = match choice {
                        ResolveChoice::Ours => ours,
                        ResolveChoice::Theirs => theirs,
                        ResolveChoice::Both => {
                            // Concatenate ours then theirs. Same shape
                            // `git checkout --conflict=diff3 + merge -X
                            // theirs` would produce.
                            for l in ours {
                                out.push_str(l);
                                out.push('\n');
                            }
                            theirs
                        }
                        ResolveChoice::Pending => unreachable!(),
                    };
                    for l in chosen {
                        out.push_str(l);
                        out.push('\n');
                    }
                }
            }
        }
        // Preserve trailing-newline behaviour roughly. `String::push_str`
        // with `\n` per line always ends with `\n`; that matches what
        // most text-file conventions want. If the original file didn't
        // end in a newline, we accept the divergence — git diff will
        // flag it on the next commit if so.
        let file = ui.file.clone();
        self.close_resolve();
        self.dispatch(GitOp::WriteResolved {
            file,
            content: out,
        });
        self.last_status_msg = Some("resolving...".into());
    }

    fn open_stashes(&mut self) {
        if self.current_repo().is_none() {
            self.last_status_msg = Some("no repo selected".into());
            return;
        }
        self.stashes = Some(StashUi {
            mode: StashMode::Loading,
            list: Vec::new(),
            cursor: 0,
            last_error: None,
        });
        self.dispatch(GitOp::StashList);
    }

    fn close_stashes(&mut self) {
        self.stashes = None;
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

    /// Open the inline body modal for `gh pr review --approve` or
    /// `gh pr comment`. On `:wq` / `ZZ`, the body file the buffer wrote
    /// is fed straight to `pr_*_with_file`.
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
            PrActionKind::Create => "KLUDGE_PR_CREATE.md".to_string(),
            PrActionKind::Reply => unreachable!("Reply uses pr_start_reply"),
        };
        let body_file = dotgit.join(fname);
        if let Err(e) = std::fs::write(&body_file, template) {
            self.last_status_msg = Some(format!("write {}: {e}", body_file.display()));
            return;
        }
        let action = PendingPrAction {
            kind,
            number,
            body_file: body_file.clone(),
            in_reply_to_id: None,
        };
        let title = match kind {
            PrActionKind::Approve => format!("PR #{number} | approve"),
            PrActionKind::Comment => format!("PR #{number} | comment"),
            PrActionKind::Create => unreachable!(),
            PrActionKind::Reply => unreachable!(),
        };
        self.open_body_modal(body_file, title, BodyKind::Pr(action));
        // Kick off an LLM draft in the background. Same pristine-buffer
        // semantics as commits: the draft replaces the buffer while the
        // user hasn't typed; once they edit, the stream gets ignored.
        self.spawn_pr_body_draft(kind, repo.path.clone(), number);
    }

    /// Open the inline body modal for replying to the currently
    /// selected review thread. The template quotes the parent comment
    /// so the user has context; the strip step in `finalize_pr_action`
    /// drops those `<!-- … -->` lines before posting.
    fn pr_start_reply(&mut self) {
        let Some(repo) = self.current_repo().cloned() else { return };
        let (number, parent_id, parent_path, parent_body) = {
            let Some(ui) = self.prs.as_ref() else { return };
            let PrMode::Threads(st) = &ui.mode else { return };
            let Some(thread) = st.threads.get(st.cursor) else { return };
            let parent = match thread.chain.first() {
                Some(c) => c,
                None => return,
            };
            (
                st.number,
                parent.id,
                thread.path.clone(),
                parent.body.clone(),
            )
        };
        let dotgit = repo.path.join(".git");
        if !dotgit.exists() {
            self.last_status_msg = Some(format!(".git not found under {}", repo.path.display()));
            return;
        }
        let body_file = dotgit.join(format!("KLUDGE_PR_{number}_REPLY_{parent_id}.md"));
        let mut template = String::new();
        template.push_str(&format!(
            "<!-- reply on {path} (PR #{number} thread {parent_id}) -->\n",
            path = parent_path,
            number = number,
            parent_id = parent_id,
        ));
        template.push_str("<!-- Lines starting with `<` or `#` are stripped. Empty body aborts. -->\n");
        // Quote the parent body so the author has it visible while
        // typing. Stripped on finalize.
        for line in parent_body.lines().take(20) {
            template.push_str(&format!("<!-- > {line} -->\n"));
        }
        template.push('\n');
        if let Err(e) = std::fs::write(&body_file, &template) {
            self.last_status_msg = Some(format!("write {}: {e}", body_file.display()));
            return;
        }
        let action = PendingPrAction {
            kind: PrActionKind::Reply,
            number,
            body_file: body_file.clone(),
            in_reply_to_id: Some(parent_id),
        };
        self.open_body_modal(
            body_file,
            format!("PR #{number} | reply | {parent_path}"),
            BodyKind::Pr(action),
        );
    }

    /// `n` in the PR popup / PRs pane: resolve the branch against its
    /// base on the worker; the review of that range opens on the answer
    /// (`merge_pr_range`) and `p` there writes the PR.
    fn pr_start_range(&mut self) {
        let head = self
            .head_branch()
            .map(|b| b.name)
            .unwrap_or_else(|| "HEAD".into());
        self.last_status_msg = Some(format!("PR: preparing {head}..."));
        self.dispatch(GitOp::PrRange);
    }

    /// `GitOutcome::PrRange`: open the review of the PR-to-be (closing
    /// the PR popup), or say why there is none.
    fn merge_pr_range(&mut self, r: Result<ops::pr::PrRange, String>) {
        let r = match r {
            Ok(r) => r,
            Err(e) => {
                self.last_status_msg = Some(e);
                return;
            }
        };
        self.close_prs();
        self.open_review(
            ReviewTarget::Range {
                base: r.merge_base,
                head: r.head_sha,
                pr: None,
            },
            None,
        );
        if let Some(ui) = self.review.as_mut() {
            ui.pr_create = Some(review::PrCreate {
                base_branch: r.base_branch,
                base_ref: r.base_ref,
                head_branch: r.head_branch,
                commits: r.commits,
            });
            if !r.stat.is_empty() {
                ui.message = Some(format!("{} - p writes the PR", r.stat));
            }
            self.last_status_msg = None;
        }
    }

    /// `p` in the review of a PR-to-be: the title / body editor for
    /// `gh pr create`, its template naming the base, the head and the
    /// commits. Convention: first non-blank line is the title, the rest
    /// is the body.
    fn pr_start_create_from(&mut self, base: String, head: String, commits: &[String]) {
        let Some(repo) = self.current_repo().cloned() else {
            return;
        };
        let dotgit = repo.path.join(".git");
        if !dotgit.exists() {
            self.review_note(format!(".git not found under {}", repo.path.display()));
            return;
        }
        let template = pr_create_review_template(&head, &base, commits);
        let preamble = template.clone();
        let body_file = dotgit.join("KLUDGE_PR_CREATE.md");
        if let Err(e) = std::fs::write(&body_file, template) {
            self.review_note(format!("write {}: {e}", body_file.display()));
            return;
        }
        let action = PendingPrAction {
            kind: PrActionKind::Create,
            number: 0,
            body_file: body_file.clone(),
            in_reply_to_id: None,
        };
        self.open_body_modal(
            body_file,
            format!("PR | create | {head} into {base}"),
            BodyKind::Pr(action),
        );
        // LLM draft: title + body, with the Base/Head preamble preserved.
        self.spawn_pr_create_draft(repo.path.clone(), base, head, preamble);
    }

    /// Open `path` in an inline kludge-editor popup. The path must already
    /// exist (callers write the template to disk first). On save+close
    /// (`:wq` / `ZZ`), the modal calls the right finalize_*; on discard
    /// (`:q!` / `ZQ`) it reports an abort and removes the file.
    fn open_body_modal(&mut self, path: PathBuf, title: String, kind: BodyKind) {
        match Buffer::open_plain(path) {
            Ok(buffer) => {
                self.body_modal = Some(BodyModal { buffer, title, kind });
            }
            Err(e) => {
                self.last_status_msg = Some(format!("open editor: {e}"));
            }
        }
    }

    fn finalize_pr_action(&mut self, action: PendingPrAction) {
        let Some(repo) = self.current_repo().cloned() else { return };
        let raw = std::fs::read_to_string(&action.body_file).unwrap_or_default();
        // Strip both `<…>` HTML-comment lines (used by approve/comment
        // templates) and `#`-prefixed comment lines (used by create).
        let kept: Vec<&str> = raw
            .lines()
            .filter(|l| !l.trim_start().starts_with('<'))
            .filter(|l| !l.trim_start().starts_with('#'))
            .collect();

        let result = match action.kind {
            PrActionKind::Approve | PrActionKind::Comment => {
                let body = kept.join("\n");
                if body.trim().is_empty() {
                    self.last_status_msg = Some(format!(
                        "PR #{}: aborted (empty body)",
                        action.number
                    ));
                    let _ = std::fs::remove_file(&action.body_file);
                    return;
                }
                gitcmd::with_sync_child_env(self.ctx.child_env(), || match action.kind {
                    PrActionKind::Approve => gitcmd::pr_review_approve_with_file(
                        &repo.path,
                        action.number,
                        &action.body_file,
                    ),
                    PrActionKind::Comment => gitcmd::pr_comment_with_file(
                        &repo.path,
                        action.number,
                        &action.body_file,
                    ),
                    PrActionKind::Create | PrActionKind::Reply => unreachable!(),
                })
            }
            PrActionKind::Reply => {
                // Rewrite the body file with the stripped content so the
                // async reply task can stream it straight to `gh api`.
                let body = kept.join("\n");
                if body.trim().is_empty() {
                    self.last_status_msg = Some(format!(
                        "PR #{}: reply aborted (empty body)",
                        action.number
                    ));
                    let _ = std::fs::remove_file(&action.body_file);
                    return;
                }
                if let Err(e) = std::fs::write(&action.body_file, &body) {
                    self.last_status_msg =
                        Some(format!("rewrite {}: {e}", action.body_file.display()));
                    return;
                }
                let Some(in_reply_to_id) = action.in_reply_to_id else {
                    self.last_status_msg =
                        Some("reply: missing parent comment id (internal bug)".into());
                    return;
                };
                self.dispatch(GitOp::PrReviewReply {
                    number: action.number,
                    in_reply_to_id,
                    body_file: action.body_file.clone(),
                });
                self.last_status_msg =
                    Some(format!("PR #{}: posting reply...", action.number));
                // Re-fetch threads after the reply lands so the user
                // sees their post immediately.
                if let Some(ui) = self.prs.as_mut() {
                    ui.mode = PrMode::ThreadsLoading(action.number);
                }
                self.dispatch(GitOp::PrReviewThreads(action.number));
                return;
            }
            PrActionKind::Create => {
                // First non-blank kept line is the title; everything after
                // it (skipping the immediate blank separator) is the body.
                let title_idx = kept.iter().position(|l| !l.trim().is_empty());
                let Some(title_idx) = title_idx else {
                    self.review_note("PR create aborted (empty)".into());
                    let _ = std::fs::remove_file(&action.body_file);
                    return;
                };
                let title = kept[title_idx].trim().to_string();
                let body = kept
                    .iter()
                    .skip(title_idx + 1)
                    .copied()
                    .collect::<Vec<_>>()
                    .join("\n")
                    .trim()
                    .to_string();
                // Rewrite the file to contain only the body so gh's
                // --body-file picks up exactly what the user wrote.
                if let Err(e) = std::fs::write(&action.body_file, &body) {
                    self.last_status_msg =
                        Some(format!("rewrite {}: {e}", action.body_file.display()));
                    return;
                }
                // Base / Head come from the `# Base:` / `# Head:` lines at
                // the top of the template — the user can retarget the PR
                // by editing them inline. Falls back to current branch
                // for head and "main" for base when the user blanked
                // one of the fields.
                let (base, head) = parse_pr_create_meta(&raw);
                let head = head.or_else(|| {
                    self.branches
                        .iter()
                        .find(|b| b.current)
                        .map(|b| b.name.clone())
                });
                gitcmd::with_sync_child_env(self.ctx.child_env(), || {
                    gitcmd::pr_create_with_file(
                        &repo.path,
                        &title,
                        &action.body_file,
                        head.as_deref(),
                        base.as_deref(),
                    )
                })
            }
        };

        match result {
            Ok(msg) => {
                self.last_status_msg = Some(msg);
                match action.kind {
                    PrActionKind::Approve | PrActionKind::Comment => {
                        // Refresh detail so the new comment shows up.
                        if self.prs.is_some() {
                            self.dispatch(GitOp::PrView(action.number));
                            if let Some(ui) = self.prs.as_mut() {
                                ui.mode = PrMode::DetailLoading(action.number);
                            }
                        }
                    }
                    PrActionKind::Create => {
                        // The review it was written from is done; the
                        // PR pane (and the popup, when open) shows it.
                        if self.review.as_ref().is_some_and(|u| u.pr_create.is_some()) {
                            self.review = None;
                        }
                        self.refresh_pr_pane(&repo, true);
                        if let Some(ui) = self.prs.as_mut() {
                            ui.mode = PrMode::Loading;
                            self.dispatch(GitOp::PrList);
                        }
                    }
                    PrActionKind::Reply => unreachable!("Reply returns early"),
                }
            }
            // Recorded (and, with more than one line, the error view);
            // the first line also over the review a PR is created from.
            Err(e) => {
                self.review_note(error_view::one_line(&e));
                self.note_error(e);
            }
        }
        let _ = std::fs::remove_file(&action.body_file);
    }

    /// `Tab::follow_root`: select the work tree containing `root`,
    /// adding it for this session if it isn't in `repos`. A path
    /// outside any repo changes nothing. Only stats `.git` on the way
    /// up; the refresh goes through `dispatch` like any other.
    fn follow_repo_of(&mut self, root: &std::path::Path) {
        let Some(top) = git::repo_root_for(root) else {
            return;
        };
        let idx = match self.repos.iter().position(|r| git::same_dir(&r.path, &top)) {
            Some(i) => i,
            None => {
                self.repos.push(git::repo_at(top));
                self.repos.len() - 1
            }
        };
        self.error = None;
        if self.repo_idx != Some(idx) {
            self.select_repo(idx);
        }
    }

    /// Make the session cwd's work tree the default repo: listed first
    /// (marked `(cwd)`) when `[git] repos` lacks it, and selected unless
    /// the user picked one from the dropdown. Outside any repo the first
    /// configured entry stays, and the status line says so. Doesn't
    /// refresh: the caller does when the selection moved.
    fn apply_cwd_repo(&mut self) {
        let cwd = self.ctx.cwd_buf();
        match git::place_cwd_repo(&mut self.repos, &cwd) {
            Some((idx, inserted)) => {
                if inserted && let Some(i) = self.repo_idx.as_mut() {
                    *i += 1;
                }
                self.cwd_repo = Some(self.repos[idx].path.clone());
                self.error = None;
                if !self.repo_chosen || self.repo_idx.is_none() {
                    self.repo_idx = Some(idx);
                }
            }
            None => {
                self.cwd_repo = None;
                if !self.repo_chosen
                    && let Some(first) = self.repos.first()
                {
                    self.last_status_msg = Some(format!(
                        "not a git repo: {}; showing {}",
                        cwd.display(),
                        first.name
                    ));
                }
            }
        }
    }

    /// The dropdown's label for repo `i` (`(cwd)` on the session's).
    fn repo_label(&self, i: usize) -> String {
        let r = &self.repos[i];
        let label = display_label(r);
        if self.cwd_repo.as_ref().is_some_and(|c| *c == r.path) {
            format!("{label}  (cwd)")
        } else {
            label
        }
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
        let name = self.repos[idx].name.clone();
        self.diff.set("(preview)", &format!("loading {name}..."));
        self.preview_source = None;
        self.preview_key = None;
        self.preview_awaits_refresh = true;
        self.pending_auto_diff = None;
        self.last_status_msg = None;
        self.review = None;
        self.pr_pane = PrPane::default();
        self.stash_pane.clear();
        self.stash_cursor = 0;
        self.ahead_behind = None;
        // Another repo: the Log starts unfiltered on one page.
        self.log_query = LogQuery::default();
        self.log_limit = ops::log::PAGE;
        self.log_more = false;
        self.remotes_open = false;
        self.in_progress = None;
        self.form = None;
        self.log_anchor = None;
        self.reflog = None;
        self.list_popup = None;
        self.bisect = None;
        self.bisect_follow = false;
        self.dispatch(GitOp::Refresh);
    }

    /// `preview_key` for `src`: what a load of it would show, `None`
    /// when the row no longer exists.
    fn preview_key_of(&self, src: PreviewSource) -> Option<String> {
        match src {
            PreviewSource::Status(i) => self.status.get(i).map(|f| {
                let staged = !f.is_unstaged() && f.is_staged();
                format!("file:{staged}:{}", f.path)
            }),
            PreviewSource::Log(i) => self
                .commits
                .get(i)
                .filter(|c| !c.is_connector())
                .map(|c| format!("commit:{}", c.sha_short)),
        }
    }

    /// Load `preview_source` into the Preview, or say there is nothing.
    fn load_preview(&mut self) {
        let Some(src) = self.preview_source else {
            self.preview_key = None;
            self.diff.set("(preview)", NOTHING_TO_PREVIEW);
            return;
        };
        self.preview_key = self.preview_key_of(src);
        match src {
            PreviewSource::Status(i) => {
                if let Some(f) = self.status.get(i).cloned() {
                    // Pick which diff to show. If the file has unstaged
                    // changes, that's what the user wants to see (the
                    // working-tree state). If it's *only* staged
                    // (modified in the index but clean in the working
                    // tree), show the cached diff — otherwise `git diff
                    // <path>` returns empty and we used to fall through
                    // to dumping the whole file content.
                    let staged = !f.is_unstaged() && f.is_staged();
                    let label = if staged {
                        format!("diff: staged {}", f.path)
                    } else {
                        format!("diff: {}", f.path)
                    };
                    // Say what is loading while the async git command runs.
                    self.diff.set(label, &format!("loading {}...", f.path));
                    self.dispatch(GitOp::LoadDiff {
                        path: f.path,
                        staged,
                    });
                }
            }
            PreviewSource::Log(i) => {
                if let Some(c) = self.commits.get(i).filter(|c| !c.is_connector()).cloned() {
                    let label = format!("show: {}", c.sha_short);
                    self.diff.set(label, &format!("loading {}...", c.sha_short));
                    self.dispatch(GitOp::LoadShow {
                        sha: c.sha_short,
                    });
                }
            }
        }
    }

    /// After a refresh: keep the preview on the row it showed (clamped
    /// with the cursors); when that row is gone or nothing was selected
    /// yet, fall back to the focused Status cursor, else the Log cursor
    /// (the head commit on open), else the first Status file;
    /// and reload only when what it names changed — or, as before, when
    /// Status / Log is focused.
    fn preview_after_refresh(&mut self) {
        let first = std::mem::take(&mut self.preview_awaits_refresh);
        let fallback = if self.focus == Pane::Status && !self.status.is_empty() {
            // The focused pane's cursor counts as a selection.
            Some(PreviewSource::Status(self.status_cursor))
        } else if !self.commits.is_empty() {
            Some(PreviewSource::Log(self.log_cursor))
        } else if !self.status.is_empty() {
            Some(PreviewSource::Status(self.status_cursor))
        } else {
            None
        };
        self.preview_source = match self.preview_source {
            Some(PreviewSource::Status(_)) if !self.status.is_empty() => {
                Some(PreviewSource::Status(self.status_cursor))
            }
            Some(PreviewSource::Log(_)) if !self.commits.is_empty() => {
                Some(PreviewSource::Log(self.log_cursor))
            }
            _ => fallback,
        };
        let key = self.preview_source.and_then(|s| self.preview_key_of(s));
        let focused_list = matches!(self.focus, Pane::Status | Pane::Log);
        if key.is_none() {
            self.pending_auto_diff = None;
            if first || self.preview_key.is_some() {
                self.load_preview();
            }
        } else if first || key != self.preview_key || focused_list {
            self.schedule_auto_diff();
        }
    }

    /// The Preview follows a cursor move (or focus) in Status / Log.
    fn preview_follow(&mut self, pane: Pane) {
        let src = match pane {
            Pane::Status if !self.status.is_empty() => PreviewSource::Status(self.status_cursor),
            Pane::Log if !self.commits.is_empty() => PreviewSource::Log(self.log_cursor),
            _ => return,
        };
        self.preview_source = Some(src);
        self.schedule_auto_diff();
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
            let prompt = if f.kind == StatusKind::Untracked {
                format!("delete untracked `{}` ? ", f.path)
            } else {
                format!("discard `{}` ? ", f.path)
            };
            self.confirm(prompt, GitOp::Discard(f.path));
        }
    }

    /// `Enter` in Branches: check out the local branch, or a remote one
    /// as a tracking branch (its local namesake when that exists).
    fn checkout_at_cursor(&mut self) {
        let Some(b) = self.branch_at_cursor() else {
            return;
        };
        if b.current {
            self.last_status_msg = Some(format!("already on {}", b.name));
            return;
        }
        let op = if b.remote {
            let local = ops::branch::local_name_of(&b.name).to_string();
            let exists = self.branches.iter().any(|x| !x.remote && x.name == local);
            GitOp::BranchWrite {
                args: ops::branch::checkout_remote_argv(&b.name, exists),
                ok: if exists {
                    format!("checked out {local}")
                } else {
                    format!("checked out {local} tracking {}", b.name)
                },
            }
        } else {
            GitOp::Checkout(b.name.clone())
        };
        if !self.status.is_empty() {
            self.confirm(format!("checkout `{}` (working tree dirty) ? ", b.name), op);
        } else {
            self.dispatch(op);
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
        // Start with an empty file — the LLM draft (or the user's own
        // typing) fills it. The previous `#`-comment template just
        // added visual noise.
        if let Err(e) = std::fs::write(&msg_path, "") {
            self.last_status_msg = Some(format!("write COMMIT_EDITMSG: {e}"));
            return;
        }
        let branch = self
            .branches
            .iter()
            .find(|b| b.current)
            .map(|b| b.name.as_str())
            .unwrap_or("(detached)");
        let title = format!("commit | {branch}");
        self.open_body_modal(
            msg_path.clone(),
            title,
            BodyKind::Commit { msg_path },
        );
        // Kick off an LLM draft in the background. The modal stays open
        // with the template visible; if a draft comes back before the
        // user starts typing, we replace the buffer contents.
        self.spawn_commit_draft(repo.path.clone());
    }

    /// Spawn an async task that asks the configured "commit"-role agent
    /// (defaults to ollama) for a commit-message draft based on the
    /// staged diff. The result lands on `body_draft_rx` and gets
    /// merged in by `drain_body_draft` on the next render tick.
    ///
    /// Only `kind = "ollama"` agents are supported as drafters today.
    /// If the role agent is a different kind, we fall back to the first
    /// ollama-kind agent in config (or hardcoded localhost+llama3.1:8b
    /// if none exists). Skipping ACP support keeps this off the
    /// streaming chat path — the draft is one-shot, not a session.
    fn spawn_commit_draft(&mut self, repo: PathBuf) {
        // Resolve who drafts: the agent with the `commit` role (any
        // kind) wins; if none, fall back to the first ollama agent we
        // find; if none of that, hardcoded localhost+llama3.1:8b. The
        // fallback ollama details are also used as the *last-resort
        // backup* when the primary agent fails mid-flight — that's the
        // "custom logic as last resort" path.
        let primary = self.config.agent_with_role("commit").cloned();
        let (fallback_endpoint, fallback_model) = self.fallback_ollama_endpoint();

        // Initial status — names the agent we're trying first.
        if let Some(modal) = self.body_modal.as_mut() {
            let label = match &primary {
                Some(c) => {
                    if c.name == c.kind {
                        format!("drafting via {}...", c.name)
                    } else {
                        format!("drafting via {} ({})...", c.name, c.kind)
                    }
                }
                None => format!("drafting via ollama ({fallback_model})..."),
            };
            modal.buffer.set_status_info(&label);
        }

        let (tx, rx) = mpsc::channel();
        self.body_draft_rx = Some(rx);
        self.body_draft_accum.clear();
        self.body_draft_preamble.clear();
        self.body_draft_suffix.clear();

        let ctx = self.ctx.clone();
        self.spawn_git(async move {
            let user_prompt = match build_commit_prompt(&repo).await {
                Ok(p) => p,
                Err(e) => {
                    let _ = tx.send(DraftMsg::Error(e));
                    return;
                }
            };
            run_body_draft(
                user_prompt,
                COMMIT_SYSTEM_PROMPT,
                primary,
                fallback_endpoint,
                fallback_model,
                tx,
                ctx,
            )
            .await;
        });
    }

    /// Kick off an LLM draft for a PR review (Approve / Comment). Uses
    /// the `pr_comment` role to find the primary agent (defaults to
    /// ollama via the config); diff source is `gh pr diff <n>`.
    fn spawn_pr_body_draft(&mut self, kind: PrActionKind, repo: PathBuf, number: u64) {
        let primary = self.config.agent_with_role("pr_comment").cloned();
        let (fallback_endpoint, fallback_model) = self.fallback_ollama_endpoint();

        let system = match kind {
            PrActionKind::Approve => PR_APPROVE_SYSTEM_PROMPT,
            PrActionKind::Comment => PR_COMMENT_SYSTEM_PROMPT,
            // pr_start_create has its own path — should never reach here.
            PrActionKind::Create => return,
            // Reply has no auto-draft (reads as a quoted thread; the
            // user types their own response).
            PrActionKind::Reply => return,
        };

        if let Some(modal) = self.body_modal.as_mut() {
            let label = match &primary {
                Some(c) => {
                    if c.name == c.kind {
                        format!("drafting via {}...", c.name)
                    } else {
                        format!("drafting via {} ({})...", c.name, c.kind)
                    }
                }
                None => format!("drafting via ollama ({fallback_model})..."),
            };
            modal.buffer.set_status_info(&label);
        }

        let (tx, rx) = mpsc::channel();
        self.body_draft_rx = Some(rx);
        self.body_draft_accum.clear();
        self.body_draft_preamble.clear();
        self.body_draft_suffix.clear();

        let ctx = self.ctx.clone();
        self.spawn_git(async move {
            // Approve doesn't read the diff; comment reads a small slice.
            // Keeps the prompt fast for the typical "I just want to ship
            // it" UX.
            let user_prompt = match kind {
                PrActionKind::Approve => build_pr_approve_prompt(&repo, number).await,
                PrActionKind::Comment => build_pr_comment_prompt(&repo, number).await,
                PrActionKind::Create | PrActionKind::Reply => unreachable!(),
            };
            let user_prompt = match user_prompt {
                Ok(p) => p,
                Err(e) => {
                    let _ = tx.send(DraftMsg::Error(e));
                    return;
                }
            };
            run_body_draft(
                user_prompt,
                system,
                primary,
                fallback_endpoint,
                fallback_model,
                tx,
                ctx,
            )
            .await;
        });
    }

    /// Kick off an LLM draft for `gh pr create`. The template (Base /
    /// Head + blank) is preserved as a preamble so the user can still
    /// retarget the PR after the model writes the title and body.
    fn spawn_pr_create_draft(
        &mut self,
        repo: PathBuf,
        base: String,
        head: String,
        preamble: String,
    ) {
        dlog(
            "pr.create.spawn",
            format!("repo={} base={base} head={head}", repo.display()),
        );
        let primary = self.config.agent_with_role("pr_comment").cloned();
        let (fallback_endpoint, fallback_model) = self.fallback_ollama_endpoint();
        dlog(
            "pr.create.spawn",
            format!(
                "primary={:?} kind={:?} fallback={fallback_endpoint}/{fallback_model}",
                primary.as_ref().map(|c| &c.name),
                primary.as_ref().map(|c| &c.kind),
            ),
        );

        if let Some(modal) = self.body_modal.as_mut() {
            let label = match &primary {
                Some(c) => {
                    if c.name == c.kind {
                        format!("drafting via {}...", c.name)
                    } else {
                        format!("drafting via {} ({})...", c.name, c.kind)
                    }
                }
                None => format!("drafting via ollama ({fallback_model})..."),
            };
            modal.buffer.set_status_info(&label);
        }

        let (tx, rx) = mpsc::channel();
        self.body_draft_rx = Some(rx);
        self.body_draft_accum.clear();
        self.body_draft_preamble = preamble;
        self.body_draft_suffix.clear();

        let ctx = self.ctx.clone();
        self.spawn_git(async move {
            dlog("pr.create.task", "task started");
            let _ = tx.send(DraftMsg::Notice("reading branch state...".into()));
            let user_prompt = match build_pr_create_prompt(&repo, &base, &head).await {
                Ok(p) => {
                    dlog("pr.create.task", format!("prompt built: {} bytes", p.len()));
                    p
                }
                Err(e) => {
                    dlog("pr.create.task", format!("prompt build failed: {e}"));
                    let _ = tx.send(DraftMsg::Error(e));
                    return;
                }
            };
            dlog("pr.create.task", "sending to run_body_draft");
            let _ = tx.send(DraftMsg::Notice("sending prompt to llm...".into()));
            run_body_draft(
                user_prompt,
                PR_CREATE_SYSTEM_PROMPT,
                primary,
                fallback_endpoint,
                fallback_model,
                tx,
                ctx,
            )
            .await;
            dlog("pr.create.task", "run_body_draft returned");
        });
    }

    /// Resolve `(endpoint, model)` for the *last-resort fallback* path.
    /// Used both as the default when no commit-role agent is configured
    /// and as the rescue path when the configured agent errors out.
    fn fallback_ollama_endpoint(&self) -> (String, String) {
        let default_endpoint = "http://localhost:11434".to_string();
        let default_model = "llama3.1:8b".to_string();
        if let Some(a) = self.config.agents.iter().find(|a| a.kind == "ollama") {
            return (
                a.endpoint.clone().unwrap_or(default_endpoint),
                a.model.clone().unwrap_or(default_model),
            );
        }
        (default_endpoint, default_model)
    }

    /// Drain streamed commit-draft chunks into the modal buffer. Called
    /// from `drain()` so it runs once per loop tick (via `Tab::poll`).
    /// While the buffer is pristine each delta re-renders the buffer with
    /// the accumulated draft + the template footer. If the user has
    /// started typing we stop pushing — their edits win. Returns whether
    /// a chunk landed in the modal.
    fn drain_body_draft(&mut self) -> bool {
        let Some(rx) = self.body_draft_rx.as_ref() else {
            return false;
        };
        let mut msgs: Vec<DraftMsg> = Vec::new();
        loop {
            match rx.try_recv() {
                Ok(m) => msgs.push(m),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.body_draft_rx = None;
                    break;
                }
            }
        }
        if msgs.is_empty() {
            return false;
        }

        let Some(modal) = self.body_modal.as_mut() else {
            // Modal closed under us (user pressed :q! before the draft
            // landed). Drop the receiver so the spawned task exits on
            // its next send.
            self.body_draft_rx = None;
            return false;
        };
        // No kind-guard here: every BodyKind (Commit + Pr(Approve|
        // Comment|Create)) is a legitimate target for a streaming
        // draft. The kind-specific logic (which system prompt, which
        // diff to send, whether to keep a Base/Head preamble) lives in
        // the spawn paths; by the time we're draining, the work has
        // already been kind-aware.
        let mut had_text = false;
        let mut done = false;
        let mut error: Option<String> = None;
        let mut notice: Option<String> = None;
        for m in msgs {
            match m {
                DraftMsg::Delta(s) => {
                    self.body_draft_accum.push_str(&s);
                    had_text = true;
                }
                DraftMsg::Notice(s) => {
                    notice = Some(s);
                }
                DraftMsg::Done => {
                    done = true;
                }
                DraftMsg::Error(e) => {
                    error = Some(e);
                    done = true;
                }
            }
        }
        if let Some(e) = error {
            modal.buffer.set_status_info(&format!("LLM draft failed: {e}"));
            if done {
                self.body_draft_rx = None;
            }
            return true;
        }
        if let Some(n) = notice {
            modal.buffer.set_status_info(&n);
        }
        if had_text && !modal.buffer.dirty {
            let cleaned = clean_draft(&self.body_draft_accum)
                .trim_end()
                .to_string();
            let final_content = format!(
                "{}{}{}",
                self.body_draft_preamble, cleaned, self.body_draft_suffix
            );
            let path = modal.buffer.path.clone();
            modal.buffer.replace(path, final_content, None);
        } else if had_text && modal.buffer.dirty {
            modal
                .buffer
                .set_status_info("LLM draft streaming (your edits kept; :q! to start over)");
        }
        if done {
            self.body_draft_rx = None;
            if !modal.buffer.dirty {
                modal.buffer.set_status_info("LLM draft complete");
            }
        }
        true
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
        let committed = gitcmd::with_sync_child_env(self.ctx.child_env(), || {
            gitcmd::commit_with_message(&repo.path, &msg_path)
        });
        match committed {
            Ok(msg) => {
                self.last_status_msg = Some(msg);
                self.dispatch(GitOp::Refresh);
            }
            Err(e) => self.note_error(e),
        }
    }

    /// The focused left pane's `(cursor, len)`.
    fn cursor_len(&self, pane: Pane) -> (usize, usize) {
        match pane {
            Pane::Branches => (self.branch_cursor, self.branch_rows().len()),
            Pane::Status => (self.status_cursor, self.status.len()),
            Pane::Log => (self.log_cursor, self.commits.len()),
            Pane::Prs => (self.pr_pane.cursor, self.pr_pane.list.len()),
            Pane::Stashes => (self.stash_cursor, self.stash_pane.len()),
            Pane::Diff => (0, 0),
        }
    }

    fn cursor_mut(&mut self, pane: Pane) -> Option<&mut usize> {
        match pane {
            Pane::Branches => Some(&mut self.branch_cursor),
            Pane::Status => Some(&mut self.status_cursor),
            Pane::Log => Some(&mut self.log_cursor),
            Pane::Prs => Some(&mut self.pr_pane.cursor),
            Pane::Stashes => Some(&mut self.stash_cursor),
            Pane::Diff => None,
        }
    }

    fn move_cursor(&mut self, delta: i32) {
        let pane = self.focus;
        let (old, len) = self.cursor_len(pane);
        let Some(cursor) = self.cursor_mut(pane) else {
            return;
        };
        if len == 0 {
            *cursor = 0;
            return;
        }
        let new = (old as i32 + delta).rem_euclid(len as i32) as usize;
        *cursor = new;
        if pane == Pane::Log {
            self.fix_log_cursor(delta > 0);
        }
        let new = self.cursor_len(pane).0;
        if old != new {
            self.preview_follow(pane);
        }
    }

    /// `j` / `k` in the left column: past a pane's last (first) row,
    /// focus the pane below (above) on its first (last) row — empty
    /// panes included; else move within the pane.
    fn step_vertical(&mut self, dir: layout::Dir) {
        let Some(lp) = self.focus.left_pane() else {
            return;
        };
        let (cursor, len) = self.cursor_len(self.focus);
        let three = layout::layout_git_is_three_column(self.body_area);
        match layout::next_pane(lp, cursor, len, dir, three) {
            Some(next) => {
                let pane = Pane::from_left(next);
                let (_, n) = self.cursor_len(pane);
                let land = match dir {
                    layout::Dir::Down => 0,
                    layout::Dir::Up => n.saturating_sub(1),
                };
                if let Some(c) = self.cursor_mut(pane) {
                    *c = land;
                }
                if pane == Pane::Log {
                    self.fix_log_cursor(dir == layout::Dir::Down);
                }
                self.set_focus(pane);
            }
            None => self.move_cursor(if dir == layout::Dir::Down { 1 } else { -1 }),
        }
    }

    /// Mark that a debounced diff auto-load should fire ~120 ms from
    /// now. The constant is small enough to feel responsive on a single
    /// keystroke and big enough to coalesce `j`/`k` repeats into one
    /// dispatch.
    fn schedule_auto_diff(&mut self) {
        self.pending_auto_diff =
            Some(std::time::Instant::now() + std::time::Duration::from_millis(120));
    }

    /// Called from `drain` once per loop tick (via `Tab::poll`). If a
    /// pending auto-diff dispatch has reached its scheduled instant, load
    /// `preview_source` — whatever pane is focused by then, since the
    /// source only changes on a Status / Log move. Latency budget is
    /// "next loop tick". Returns whether the debounce expired.
    fn fire_auto_diff_if_ready(&mut self) -> bool {
        let Some(when) = self.pending_auto_diff else {
            return false;
        };
        if std::time::Instant::now() < when {
            return false;
        }
        self.pending_auto_diff = None;
        self.load_preview();
        true
    }

    /// The panes as the last render laid them out.
    fn pane_rects(&self) -> Vec<Rect> {
        layout::layout_git(self.body_area, self.pane_counts(), self.focus.left_pane())
    }

    /// Screen row of the focused pane's cursor (the Preview's included).
    fn focus_cursor_row(&self, rects: &[Rect]) -> u16 {
        match self.focus.left_pane() {
            Some(lp) => {
                let (cursor, _) = self.cursor_len(self.focus);
                layout::cursor_screen_row(rects[lp as usize], cursor)
            }
            None => {
                let r = rects[5];
                r.y + 1 + (self.diff.cursor_row() as u16).min(r.height.saturating_sub(3))
            }
        }
    }

    /// Move focus one column to the right (geometric). Two columns: any
    /// left pane -> Preview. Three: Branches / Log -> the Status /
    /// Stashes / PRs pane level with the cursor row -> Preview.
    fn focus_right(&mut self) {
        let Some(lp) = self.focus.left_pane() else {
            return;
        };
        let three = layout::layout_git_is_three_column(self.body_area);
        if three && layout::column_of(lp, true) == 0 {
            let rects = self.pane_rects();
            let row = self.focus_cursor_row(&rects);
            self.set_focus(Pane::from_left(layout::pane_at_row(&rects, 1, row)));
        } else {
            self.set_focus(Pane::Diff);
        }
    }

    /// Move focus one column to the left (geometric). Two columns:
    /// Preview -> the left pane focused last. Three: Preview -> the
    /// Status / Stashes / PRs pane level with the cursor row -> the
    /// Branches / Log pane level with it.
    fn focus_left(&mut self) {
        let three = layout::layout_git_is_three_column(self.body_area);
        let col = self
            .focus
            .left_pane()
            .map(|lp| layout::column_of(lp, three));
        match (three, col) {
            (false, None) => self.set_focus(self.last_left),
            (true, None | Some(1)) => {
                let rects = self.pane_rects();
                let row = self.focus_cursor_row(&rects);
                let to = if col.is_none() { 1 } else { 0 };
                self.set_focus(Pane::from_left(layout::pane_at_row(&rects, to, row)));
            }
            _ => {}
        }
    }

    fn set_focus(&mut self, pane: Pane) {
        if pane != Pane::Diff {
            self.last_left = pane;
        }
        let changed = self.focus != pane;
        self.focus = pane;
        if changed {
            self.preview_follow(pane);
        }
    }
}

/// Default-view side panes and the review view.
impl GitTab {
    /// Stash list + ahead/behind (every refresh) and the PR list
    /// (throttled; `force` for `R`). All on the worker.
    fn refresh_side_panes(&mut self, repo: &Repo, force_prs: bool) {
        let tx = self.tx.clone();
        let path = repo.path.clone();
        self.in_flight = self.in_flight.saturating_add(4);
        self.spawn_git(async move {
            let ip = ops::commit::in_progress(&path);
            // A stat; HEAD is asked for only while a bisect runs.
            let bisecting = ops::bisect::active(&path);
            let (st, ab) = tokio::join!(
                gitcmd::stash_list(path.clone()),
                gitcmd::ahead_behind(path.clone()),
            );
            let testing = if bisecting {
                Some(
                    ops::bisect::head_short(&path)
                        .await
                        .unwrap_or_else(|| "?".into()),
                )
            } else {
                None
            };
            let _ = tx.send(GitOutcome::StashPane(st.unwrap_or_default()));
            let _ = tx.send(GitOutcome::AheadBehind(ab));
            let _ = tx.send(GitOutcome::InProgress(ip));
            let _ = tx.send(GitOutcome::BisectActive(testing));
        });
        self.refresh_pr_pane(repo, force_prs);
    }

    fn refresh_pr_pane(&mut self, repo: &Repo, force: bool) {
        let now = Instant::now();
        if !pr_refresh_due(self.pr_pane.last, now, force, self.pr_pane.fetching) {
            return;
        }
        self.pr_pane.last = Some(now);
        self.pr_pane.fetching = true;
        let tx = self.tx.clone();
        let path = repo.path.clone();
        let program = self.gh_program;
        self.spawn_git(async move {
            let _ = tx.send(GitOutcome::PrPane(
                gitcmd::pr_list_json(program, path).await,
            ));
        });
    }

    /// `R`: refresh everything, the PR pane included (unthrottled).
    fn refresh_all(&mut self) {
        if let Some(repo) = self.current_repo().cloned() {
            self.refresh_pr_pane(&repo, true);
        }
        self.dispatch(GitOp::Refresh);
        self.last_status_msg = Some("refreshing...".into());
    }

    /// Open the review view on `target`, with the cursor on `select`.
    fn open_review(&mut self, target: ReviewTarget, select: Option<String>) {
        let Some(repo) = self.current_repo().cloned() else {
            self.last_status_msg = Some("no repo selected".into());
            return;
        };
        self.review_token += 1;
        let token = self.review_token;
        let mut ui = ReviewUi::new(target.clone(), token, select);
        ui.split = self.review_split;
        if let Some(old) = &self.review {
            // A reload keeps the column width, so split applies at once,
            // and the fold state of the files still listed.
            ui.diff_width = old.diff_width;
            if old.target.id() == target.id() {
                ui.keep_folds = Some(old.fold_state());
                // `R` on the review of a PR-to-be keeps it one.
                ui.pr_create = old.pr_create.clone();
            }
        }
        let cached = self
            .viewed_mem
            .get(&(repo.path.clone(), target.id()))
            .cloned();
        if let Some(v) = &cached {
            ui.viewed = v.clone();
        }
        if let Some(n) = ui.pr().map(|p| p.number) {
            ui.set_drafts(self.pr_drafts.get(&n).cloned().unwrap_or_default());
        }
        self.review = Some(ui);
        self.pending_auto_diff = None;
        let tx = self.tx.clone();
        let kv = self.kv.clone();
        let load_viewed = cached.is_none();
        self.in_flight = self.in_flight.saturating_add(1);
        self.spawn_git(async move {
            let path = repo.path;
            let result: Result<Listing, String> = async {
                let mut target = target;
                let mut range = None;
                if let ReviewTarget::Range {
                    base,
                    head,
                    pr: Some(p),
                } = &mut target
                    && base.is_empty()
                {
                    let (b, h) =
                        gitcmd::resolve_pr_range(&path, p.number, &p.base_ref, &p.head_oid).await?;
                    *base = b.clone();
                    *head = h.clone();
                    range = Some((b, h));
                }
                let files = review::diff::list(&path, &target).await?;
                let viewed = if load_viewed {
                    let (p2, id) = (path.clone(), target.id());
                    Some(
                        tokio::task::spawn_blocking(move || review::viewed::load(&*kv, &p2, &id))
                            .await
                            .unwrap_or_default(),
                    )
                } else {
                    None
                };
                Ok(Listing {
                    files,
                    viewed,
                    range,
                })
            }
            .await;
            let _ = tx.send(GitOutcome::ReviewListed { token, result });
        });
    }

    fn merge_review_listing(&mut self, token: u64, result: Result<Listing, String>) {
        let Some(repo) = self.current_repo().map(|r| r.path.clone()) else {
            return;
        };
        let Some(ui) = self.review.as_mut().filter(|u| u.token == token) else {
            return;
        };
        match result {
            Ok(l) => {
                if let Some(v) = &l.viewed {
                    self.viewed_mem.insert((repo, ui.target.id()), v.clone());
                }
                ui.apply_listing(l);
            }
            Err(e) => ui.fail(e),
        }
    }

    fn merge_review_diffs(
        &mut self,
        token: u64,
        diffs: Vec<(usize, u32, Result<Arc<FileDiff>, String>)>,
    ) {
        let Some(ui) = self.review.as_mut().filter(|u| u.token == token) else {
            return;
        };
        let need = ui.merge_diffs(diffs);
        let jobs = ui.highlight_jobs(&need);
        if jobs.is_empty() {
            return;
        }
        let Some(repo) = self.current_repo().map(|r| r.path.clone()) else {
            return;
        };
        let (tx, caches) = (self.tx.clone(), self.review_caches.clone());
        self.in_flight = self.in_flight.saturating_add(1);
        self.spawn_git(async move {
            let gens: HashMap<usize, u32> = jobs.iter().map(|(i, g, _, _)| (*i, *g)).collect();
            let work = jobs.into_iter().map(|(i, _, e, d)| (i, e, d)).collect();
            let done = review::diff::highlight(repo, work, caches).await;
            let diffs = done.into_iter().map(|(i, r)| (i, gens[&i], r)).collect();
            let _ = tx.send(GitOutcome::ReviewDiffs { token, diffs });
        });
    }

    fn merge_review_applied(
        &mut self,
        token: u64,
        file: usize,
        result: Result<(String, Option<FileEntry>), String>,
    ) {
        match result {
            Ok((msg, entry)) => {
                if let Some(ui) = self.review.as_mut().filter(|u| u.token == token) {
                    ui.message = Some(msg);
                    ui.refresh_entry(file, entry);
                }
                self.dispatch(GitOp::Refresh);
            }
            Err(e) => {
                if let Some(ui) = self.review.as_mut().filter(|u| u.token == token) {
                    ui.message = Some(e);
                }
            }
        }
    }

    /// Send the review's pending fetches to the worker.
    fn pump_review(&mut self) {
        let Some(ui) = self.review.as_mut() else {
            return;
        };
        let jobs = ui.take_wanted();
        if jobs.is_empty() {
            return;
        }
        let token = ui.token;
        let Some(repo) = self.current_repo().map(|r| r.path.clone()) else {
            return;
        };
        let (tx, caches) = (self.tx.clone(), self.review_caches.clone());
        self.in_flight = self.in_flight.saturating_add(1);
        self.spawn_git(async move {
            let gens: HashMap<usize, u32> = jobs.iter().map(|(i, g, _)| (*i, *g)).collect();
            let work = jobs.into_iter().map(|(i, _, e)| (i, e)).collect();
            let done = review::diff::load_diffs(repo, work, caches).await;
            let diffs = done.into_iter().map(|(i, r)| (i, gens[&i], r)).collect();
            let _ = tx.send(GitOutcome::ReviewDiffs { token, diffs });
        });
    }

    fn handle_review_key(&mut self, key: &KeyEvent) {
        let Some(ui) = self.review.as_mut() else {
            return;
        };
        let cmds = ui.handle_key(key);
        self.review_split = ui.split;
        self.sync_review_drafts();
        for c in cmds {
            self.run_review_cmd(c);
        }
        self.pump_review();
    }

    fn run_review_cmd(&mut self, cmd: ReviewCmd) {
        let Some(repo) = self.current_repo().map(|r| r.path.clone()) else {
            return;
        };
        match cmd {
            ReviewCmd::Close => self.review = None,
            ReviewCmd::Open { path, line } => {
                self.pending_action = Some(TabAction::OpenAt {
                    path: repo.join(path),
                    line: Some(line),
                    col: None,
                });
            }
            ReviewCmd::Yank(text) => {
                let n = text.lines().count().max(1);
                let msg = match (self.clipboard)(&text) {
                    Ok(()) => format!("yanked {n} line(s)"),
                    Err(e) => e,
                };
                self.last_copied = Some(text);
                if let Some(ui) = self.review.as_mut() {
                    ui.message = Some(msg);
                }
            }
            ReviewCmd::SaveViewed => {
                let Some(ui) = self.review.as_ref() else {
                    return;
                };
                let (id, set) = (ui.target.id(), ui.viewed.clone());
                self.viewed_mem
                    .insert((repo.clone(), id.clone()), set.clone());
                let kv = self.kv.clone();
                self.rt
                    .spawn_blocking(move || review::viewed::save(&*kv, &repo, &id, &set));
            }
            ReviewCmd::Reload => {
                let Some(ui) = self.review.as_ref() else {
                    return;
                };
                let target = ui.target.clone();
                let select = ui
                    .doc
                    .sections
                    .get(ui.current_section())
                    .map(|s| s.entry.path.clone());
                self.open_review(target, select);
            }
            ReviewCmd::StageFile { paths, unstage } => self.run_review_stage(async move {
                let mut msg = String::new();
                for p in paths {
                    msg = if unstage {
                        gitcmd::unstage(repo.clone(), p).await?
                    } else {
                        gitcmd::stage(repo.clone(), p).await?
                    };
                }
                Ok(msg)
            }),
            ReviewCmd::StageAll { unstage } => self.run_review_stage(async move {
                if unstage {
                    gitcmd::unstage_all(repo).await
                } else {
                    gitcmd::stage_all(repo).await
                }
            }),
            ReviewCmd::Comment { anchor, suggestion } => {
                self.start_inline_comment(&repo, anchor, suggestion)
            }
            ReviewCmd::Submit(event) => self.start_review_submit(&repo, event),
            ReviewCmd::CreatePr => {
                if let Some(p) = self.review.as_ref().and_then(|u| u.pr_create.clone()) {
                    self.pr_start_create_from(p.base_branch, p.head_branch, &p.commits);
                }
            }
            ReviewCmd::Discard { file, patch, what } => {
                let prompt = PendingConfirm::ReviewDiscard { file, patch, what };
                if let Some(ui) = self.review.as_mut() {
                    ui.message = Some(format!("{} y/N", prompt.prompt()));
                }
                self.pending_confirm = Some(prompt);
            }
            ReviewCmd::Stage {
                file,
                patch,
                reverse,
            } => {
                let Some(ui) = self.review.as_ref() else {
                    return;
                };
                let Some(entry) = ui.doc.sections.get(file).map(|s| s.entry.clone()) else {
                    return;
                };
                let (target, token, tx) = (ui.target.clone(), ui.token, self.tx.clone());
                self.in_flight = self.in_flight.saturating_add(1);
                self.spawn_git(async move {
                    let result = async {
                        let msg = gitcmd::apply_patch_cached(repo.clone(), patch, reverse).await?;
                        let fresh = review::diff::relist(&repo, &target, &entry).await?;
                        Ok((msg, fresh))
                    }
                    .await;
                    let _ = tx.send(GitOutcome::ReviewApplied {
                        token,
                        file,
                        result,
                    });
                });
            }
        }
    }

    /// A whole-file / everything stage write from the review, on the
    /// worker; `ReviewStaged` re-lists the review and refreshes Status.
    fn run_review_stage(
        &mut self,
        op: impl std::future::Future<Output = Result<String, String>> + Send + 'static,
    ) {
        let Some(token) = self.review.as_ref().map(|u| u.token) else {
            return;
        };
        let tx = self.tx.clone();
        self.in_flight = self.in_flight.saturating_add(1);
        self.spawn_git(async move {
            let result = op.await;
            let _ = tx.send(GitOutcome::ReviewStaged { token, result });
        });
    }

    /// A review stage write landed: re-list the review on the same file
    /// (or the same row, when the file left the list) and column, with
    /// git's message, and refresh the Status pane.
    fn merge_review_staged(&mut self, token: u64, result: Result<String, String>) {
        let msg = match result {
            Ok(msg) => msg,
            Err(e) => {
                match self.review.as_mut().filter(|u| u.token == token) {
                    Some(ui) => ui.message = Some(e),
                    None => self.last_status_msg = Some(e),
                }
                return;
            }
        };
        self.last_status_msg = Some(msg.clone());
        if let Some(ui) = self.review.as_ref().filter(|u| u.token == token) {
            let (target, focus, row) = (ui.target.clone(), ui.focus, ui.list_cursor);
            let select = match focus {
                review::Focus::List => ui.doc.sections.get(row),
                review::Focus::Diff => ui.doc.sections.get(ui.current_section()),
            }
            .map(|s| s.entry.path.clone());
            self.open_review(target, select);
            if let Some(ui) = self.review.as_mut() {
                ui.select_fallback = Some(row);
                ui.focus = focus;
                ui.message = Some(msg);
            }
        }
        self.dispatch(GitOp::Refresh);
    }

    /// A confirmed `d` in the review: reverse-apply `patch` to the work
    /// tree, then re-list and re-diff that one file.
    fn run_review_discard(&mut self, file: usize, patch: String) {
        let Some(repo) = self.current_repo().map(|r| r.path.clone()) else {
            return;
        };
        let Some(ui) = self.review.as_mut() else {
            return;
        };
        let Some(entry) = ui.doc.sections.get(file).map(|s| s.entry.clone()) else {
            return;
        };
        ui.message = Some("discarding...".into());
        let (target, token, tx) = (ui.target.clone(), ui.token, self.tx.clone());
        self.in_flight = self.in_flight.saturating_add(1);
        self.spawn_git(async move {
            let result = async {
                let msg = ops::commit::discard_patch(&repo, &patch).await?;
                let fresh = review::diff::relist(&repo, &target, &entry).await?;
                Ok((msg, fresh))
            }
            .await;
            let _ = tx.send(GitOutcome::ReviewApplied {
                token,
                file,
                result,
            });
        });
    }

    /// `Enter` in the default view: open the review on what's under
    /// the cursor of the focused pane.
    fn open_review_for_focus(&mut self) {
        match self.focus {
            Pane::Status => {
                if let Some(f) = self.status.get(self.status_cursor).cloned() {
                    let staged = !f.is_unstaged() && f.is_staged();
                    self.open_review(ReviewTarget::Worktree { staged }, Some(f.path));
                }
            }
            Pane::Log => {
                if let Some(c) = self.log_commit().cloned() {
                    self.open_review(ReviewTarget::Commit(c.sha_short), None);
                }
            }
            Pane::Prs => {
                if let Some(p) = self.pr_pane.list.get(self.pr_pane.cursor).cloned() {
                    let pr = PrRef {
                        number: p.number,
                        base_ref: p.base_ref,
                        head_oid: p.head_oid,
                    };
                    self.open_review(
                        ReviewTarget::Range {
                            base: String::new(),
                            head: String::new(),
                            pr: Some(pr),
                        },
                        None,
                    );
                }
            }
            Pane::Stashes => {
                if let Some(st) = self.stash_pane.get(self.stash_cursor) {
                    self.open_review(ReviewTarget::Stash(st.idx), None);
                }
            }
            Pane::Branches | Pane::Diff => {}
        }
    }
}

/// The lazygit-parity keys: branches, remotes, log, amend / reword,
/// stash, discard, copy. Every write goes through `dispatch` (a
/// `GitOp` on the worker); destructive ones confirm first.
impl GitTab {
    /// The Branches pane's rows: local branches, then (when any exist)
    /// the `remotes/` fold header and, while it is open, the remotes.
    fn branch_rows(&self) -> Vec<BranchRow> {
        let mut rows: Vec<BranchRow> = Vec::with_capacity(self.branches.len() + 1);
        let mut remotes = Vec::new();
        for (i, b) in self.branches.iter().enumerate() {
            if b.remote {
                remotes.push(BranchRow::Branch(i));
            } else {
                rows.push(BranchRow::Branch(i));
            }
        }
        if !remotes.is_empty() {
            rows.push(BranchRow::Remotes);
            if self.remotes_open {
                rows.extend(remotes);
            }
        }
        rows
    }

    /// The branch under the Branches cursor (`None` on the fold header).
    fn branch_at_cursor(&self) -> Option<Branch> {
        match self.branch_rows().get(self.branch_cursor)? {
            BranchRow::Branch(i) => self.branches.get(*i).cloned(),
            BranchRow::Remotes => None,
        }
    }

    /// The checked-out branch's name, when HEAD is on one.
    fn head_branch(&self) -> Option<Branch> {
        self.branches.iter().find(|b| b.current).cloned()
    }

    /// The remote a `-u` push names: `origin` when a remote branch lives
    /// there (or none is known), else the first remote seen.
    fn push_remote(&self) -> String {
        let remotes: Vec<&str> = self
            .branches
            .iter()
            .filter(|b| b.remote)
            .filter_map(|b| b.name.split_once('/').map(|(r, _)| r))
            .collect();
        if remotes.is_empty() || remotes.contains(&"origin") {
            "origin".into()
        } else {
            remotes[0].to_string()
        }
    }

    /// Both halves of a refresh are in: settle the Preview (it may fall
    /// back to the Log's head commit) and open the resolve popup when a
    /// merge / rebase just stopped on conflicts.
    fn finish_refresh(&mut self) {
        if !(self.refresh_got_panes && self.refresh_got_log) {
            return;
        }
        self.refresh_got_panes = false;
        self.refresh_got_log = false;
        self.preview_after_refresh();
        if std::mem::take(&mut self.open_conflict_after_refresh)
            && let Some(i) = self
                .status
                .iter()
                .position(|f| f.kind == StatusKind::Conflict)
        {
            self.status_cursor = i;
            self.set_focus(Pane::Status);
            self.open_resolve_for_cursor();
        }
    }

    /// Replace the Log rows (a refresh or a page), keeping the cursor on
    /// a commit row.
    fn set_log_rows(&mut self, rows: Vec<Commit>) {
        self.log_more = ops::log::commit_count(&rows) >= self.log_limit;
        self.commits = rows;
        clamp_cursor(&mut self.log_cursor, self.commits.len());
        if self.log_anchor.is_some_and(|a| a >= self.commits.len()) {
            self.log_anchor = None;
        }
        self.fix_log_cursor(true);
    }

    /// Move the Log cursor off a graph connector row: down first when
    /// `down` (else up), then the other way.
    fn fix_log_cursor(&mut self, down: bool) {
        let n = self.commits.len();
        let on_connector =
            |c: usize, rows: &[Commit]| rows.get(c).is_some_and(Commit::is_connector);
        if !on_connector(self.log_cursor, &self.commits) {
            return;
        }
        let fwd = (self.log_cursor + 1..n).find(|&i| !self.commits[i].is_connector());
        let back = (0..self.log_cursor)
            .rev()
            .find(|&i| !self.commits[i].is_connector());
        let pick = if down { fwd.or(back) } else { back.or(fwd) };
        if let Some(i) = pick {
            self.log_cursor = i;
        }
    }

    /// The commit under the Log cursor (never a connector row).
    fn log_commit(&self) -> Option<&Commit> {
        self.commits
            .get(self.log_cursor)
            .filter(|c| !c.is_connector())
    }

    /// `G` / `j` past the last row: ask for the next page.
    fn log_load_more(&mut self) -> bool {
        if !self.log_more {
            return false;
        }
        self.log_limit += ops::log::PAGE;
        self.log_more = false;
        self.dispatch(GitOp::LoadLog {
            query: self.log_query.clone(),
            limit: self.log_limit,
        });
        self.last_status_msg = Some(format!("loading {} log rows...", self.log_limit));
        true
    }

    /// The Log query changed: back to one page, cursor on top.
    fn reload_log(&mut self) {
        self.log_limit = ops::log::PAGE;
        self.log_cursor = 0;
        self.dispatch(GitOp::LoadLog {
            query: self.log_query.clone(),
            limit: self.log_limit,
        });
        let what = self.log_query.describe();
        self.last_status_msg = Some(if what.is_empty() {
            "log: all commits".into()
        } else {
            format!("log:{what}")
        });
    }

    /// `y`: copy `text`, and say what was copied.
    fn copy(&mut self, text: String, what: &str) {
        self.last_status_msg = Some(match (self.clipboard)(&text) {
            Ok(()) => format!("copied {what}: {text}"),
            Err(e) => e,
        });
        self.last_copied = Some(text);
    }

    /// Open `form` for `purpose`.
    fn open_form(&mut self, form: Form, purpose: FormPurpose) {
        self.form = Some((form, purpose));
    }

    fn handle_form_key(&mut self, key: &KeyEvent) {
        let Some((form, _)) = self.form.as_mut() else {
            return;
        };
        match form.handle_key(key) {
            FormOutcome::Continue => {}
            FormOutcome::Cancel => {
                self.form = None;
                self.last_status_msg = Some("cancelled".into());
            }
            FormOutcome::Submit => {
                if let Some((form, purpose)) = self.form.take() {
                    self.submit_form(form, purpose);
                }
            }
        }
    }

    fn submit_form(&mut self, form: Form, purpose: FormPurpose) {
        let v0 = form.value(0).trim().to_string();
        match purpose {
            FormPurpose::NewBranch { from } => {
                if v0.is_empty() {
                    self.last_status_msg = Some("new branch: no name given".into());
                    return;
                }
                self.dispatch(GitOp::BranchWrite {
                    args: ops::branch::new_argv(&v0, &from),
                    ok: format!("created {v0} at {from} and checked it out"),
                });
            }
            FormPurpose::RenameBranch { old } => {
                if v0.is_empty() || v0 == old {
                    self.last_status_msg = Some("rename: unchanged".into());
                    return;
                }
                self.dispatch(GitOp::BranchWrite {
                    args: ops::branch::rename_argv(&old, &v0),
                    ok: format!("renamed {old} -> {v0}"),
                });
            }
            FormPurpose::ForceDelete { name } => {
                if v0 != name {
                    self.last_status_msg =
                        Some(format!("-D cancelled: typed {v0:?}, not {name:?}"));
                    return;
                }
                self.dispatch(GitOp::BranchWrite {
                    args: ops::branch::delete_argv(&name, true),
                    ok: format!("deleted {name} (-D)"),
                });
            }
            FormPurpose::Merge { branch } => {
                let no_ff = form.is_on(0);
                self.dispatch(GitOp::Integrate {
                    args: ops::branch::merge_argv(&branch, no_ff),
                    what: format!("merge {branch}"),
                });
                self.last_status_msg = Some(format!("merging {branch}..."));
            }
            FormPurpose::Push { branch, remote } => {
                let mode = PushMode::ALL
                    .into_iter()
                    .find(|m| m.label(&remote, &branch) == form.value(0))
                    .unwrap_or(PushMode::Plain);
                if mode == PushMode::ForceWithLease {
                    let f = Form::new(format!("force push {branch} - type its name"), "push")
                        .field("branch", "");
                    self.open_form(f, FormPurpose::ForcePush { branch });
                    return;
                }
                self.dispatch(GitOp::PushWith { mode, branch });
                self.last_status_msg = Some(format!("pushing ({})...", mode.label(&remote, "")));
            }
            FormPurpose::ForcePush { branch } => {
                if v0 != branch {
                    self.last_status_msg = Some(format!(
                        "force push cancelled: typed {v0:?}, not {branch:?}"
                    ));
                    return;
                }
                self.dispatch(GitOp::PushWith {
                    mode: PushMode::ForceWithLease,
                    branch,
                });
                self.last_status_msg = Some("pushing (--force-with-lease)...".into());
            }
            FormPurpose::Pull => {
                let mode = PullMode::from_label(form.value(0));
                self.dispatch(GitOp::PullWith(mode));
                self.last_status_msg = Some(format!("pulling ({})...", mode.label()));
            }
            FormPurpose::StashPush => {
                let opts = ops::stash::PushOpts {
                    message: v0,
                    keep_index: form.is_on(1),
                    include_untracked: form.is_on(2),
                    staged: form.is_on(3),
                };
                self.dispatch(GitOp::StashPush(opts));
                self.close_stashes();
            }
            FormPurpose::StashRename { idx } => {
                if v0.is_empty() {
                    self.last_status_msg = Some("rename: empty message".into());
                    return;
                }
                self.dispatch(GitOp::StashRename { idx, message: v0 });
                self.close_stashes();
            }
            FormPurpose::LogSearch => {
                self.log_query.search = (!v0.is_empty()).then_some(v0);
                self.reload_log();
            }
            FormPurpose::LogPath => {
                self.log_query.path = (!v0.is_empty()).then_some(v0);
                self.reload_log();
            }
            FormPurpose::RebaseExec => {
                if v0.is_empty() {
                    return;
                }
                if let Some(ui) = self.rebase.as_mut() {
                    let at = if ui.rows.is_empty() {
                        0
                    } else {
                        ui.cursor.min(ui.rows.len() - 1) + 1
                    };
                    ui.rows.insert(
                        at,
                        RebaseRow {
                            sha_short: String::new(),
                            subject: v0,
                            action: RebaseAction::Exec,
                        },
                    );
                    ui.cursor = at;
                }
            }
            FormPurpose::Reset { target, label } => self.submit_reset(&form, target, label),
            FormPurpose::ResetHard { target, label } => {
                if v0 != "hard" {
                    self.last_status_msg = Some(format!(
                        "reset --hard cancelled: typed {v0:?}, not \"hard\""
                    ));
                    return;
                }
                self.run_reset(ops::commit::ResetMode::Hard, target, label);
            }
            FormPurpose::Tag { sha, short } => {
                if v0.is_empty() {
                    self.last_status_msg = Some("tag: no name given".into());
                    return;
                }
                let message = form.value(1).trim().to_string();
                let kind = if message.is_empty() {
                    "tag"
                } else {
                    "annotated tag"
                };
                self.dispatch(GitOp::BranchWrite {
                    args: ops::branch::tag_create_argv(&v0, &sha, &message),
                    ok: format!("{kind} {v0} at {short}"),
                });
            }
            FormPurpose::BisectStart { bad } => {
                if v0.is_empty() {
                    self.last_status_msg = Some("bisect: no good commit given".into());
                    return;
                }
                self.dispatch(GitOp::Bisect {
                    args: ops::bisect::start_argv(&bad, &v0),
                });
                self.last_status_msg = Some("bisect: starting...".into());
            }
            FormPurpose::WorktreeAdd => self.submit_worktree_add(&form),
            FormPurpose::PrMerge { number } => self.submit_pr_merge(&form, number),
            FormPurpose::PrMergeConfirm { number, method } => {
                self.run_pr_merge(&v0, number, method)
            }
        }
    }

    /// Ask `y/N` before dispatching `op`.
    fn confirm(&mut self, prompt: String, op: GitOp) {
        self.pending_confirm = Some(PendingConfirm::Op { prompt, op });
    }

    /// `a` / `A` in Status: check whether HEAD is pushed first.
    fn start_amend(&mut self, edit: bool) {
        if self.commits.is_empty() {
            self.last_status_msg = Some("amend: no commits yet".into());
            return;
        }
        self.dispatch(GitOp::AmendCheck { edit });
        self.last_status_msg = Some("amend: checking HEAD...".into());
    }

    /// The amend, once HEAD is known unpushed or the user said `y`:
    /// `--no-edit` at once, or the message editor on HEAD's message.
    fn proceed_amend(&mut self, edit: bool, message: String) {
        if !edit {
            self.dispatch(GitOp::Amend { msg_file: None });
            self.last_status_msg = Some("amending (--no-edit)...".into());
            return;
        }
        let path = ops::scratch_path("amend-msg");
        if let Err(e) = std::fs::write(&path, message.trim_end().to_string() + "\n") {
            self.last_status_msg = Some(format!("amend: {e}"));
            return;
        }
        let branch = self
            .head_branch()
            .map(|b| b.name)
            .unwrap_or_else(|| "(detached)".into());
        self.open_body_modal(
            path.clone(),
            format!("amend | {branch}"),
            BodyKind::Amend { msg_path: path },
        );
    }

    /// `r` in Log, once the message is loaded.
    fn open_reword_editor(&mut self, sha: String, message: String) {
        let path = ops::scratch_path("reword-msg");
        if let Err(e) = std::fs::write(&path, message.trim_end().to_string() + "\n") {
            self.last_status_msg = Some(format!("reword: {e}"));
            return;
        }
        let short: String = sha.chars().take(8).collect();
        self.open_body_modal(
            path.clone(),
            format!("reword | {short}"),
            BodyKind::Reword {
                sha,
                msg_path: path,
            },
        );
    }

    /// The edited message, `#` lines stripped, written back for `-F`;
    /// `None` (and the file removed) when it is empty.
    fn take_message(&mut self, path: &std::path::Path, what: &str) -> Option<()> {
        let raw = std::fs::read_to_string(path).unwrap_or_default();
        let body: String = raw
            .lines()
            .filter(|l| !l.trim_start().starts_with('#'))
            .collect::<Vec<_>>()
            .join("\n");
        if body.trim().is_empty() {
            self.last_status_msg = Some(format!("{what} aborted (empty message)"));
            let _ = std::fs::remove_file(path);
            return None;
        }
        if let Err(e) = std::fs::write(path, body.trim_end().to_string() + "\n") {
            self.last_status_msg = Some(format!("{what}: {e}"));
            return None;
        }
        Some(())
    }

    /// Keys that mean something only in the focused pane. Returns whether
    /// the key was taken; the rest fall through to the tab-wide keys.
    fn handle_pane_key(&mut self, code: KeyCode) -> bool {
        match self.focus {
            Pane::Status => self.status_key(code),
            Pane::Branches => self.branches_key(code),
            Pane::Log => self.log_key(code),
            Pane::Stashes => self.stash_pane_key(code),
            Pane::Prs => match code {
                KeyCode::Char('o') => {
                    match self.pr_pane.list.get(self.pr_pane.cursor).map(|p| p.number) {
                        Some(n) => self.open_pr_in_browser(n),
                        None => self.last_status_msg = Some("no PR selected".into()),
                    }
                    true
                }
                KeyCode::Char('c') => {
                    self.pr_checkout();
                    true
                }
                KeyCode::Char('m') => {
                    self.open_pr_merge();
                    true
                }
                KeyCode::Char('n') => {
                    self.pr_start_range();
                    true
                }
                _ => false,
            },
            Pane::Diff => false,
        }
    }

    fn status_key(&mut self, code: KeyCode) -> bool {
        match code {
            KeyCode::Char('a') => self.start_amend(true),
            KeyCode::Char('A') => self.start_amend(false),
            KeyCode::Char('y') => {
                if let Some(f) = self.status.get(self.status_cursor).cloned() {
                    self.copy(f.path, "path");
                }
            }
            KeyCode::Char('o') => {
                if let (Some(f), Some(repo)) = (
                    self.status.get(self.status_cursor).cloned(),
                    self.current_repo().map(|r| r.path.clone()),
                ) {
                    self.pending_action = Some(TabAction::OpenAt {
                        path: repo.join(f.path),
                        line: None,
                        col: None,
                    });
                }
            }
            _ => return false,
        }
        true
    }

    fn branches_key(&mut self, code: KeyCode) -> bool {
        let row = self.branch_rows().get(self.branch_cursor).copied();
        let b = self.branch_at_cursor();
        match code {
            KeyCode::Enter if row == Some(BranchRow::Remotes) => {
                self.remotes_open = !self.remotes_open;
            }
            KeyCode::Enter => self.checkout_at_cursor(),
            KeyCode::Char('n') => {
                let from = b
                    .map(|b| b.name)
                    .or_else(|| self.head_branch().map(|b| b.name))
                    .unwrap_or_else(|| "HEAD".into());
                let f = Form::new(format!("new branch from {from}"), "create").field("name", "");
                self.open_form(f, FormPurpose::NewBranch { from });
            }
            KeyCode::Char(c @ ('d' | 'D')) => {
                let Some(b) = b else { return true };
                if b.current {
                    self.last_status_msg =
                        Some(format!("{} is checked out - switch branches first", b.name));
                } else if b.remote {
                    self.last_status_msg =
                        Some("remote branch - delete it with `git push --delete`".into());
                } else if c == 'd' {
                    self.confirm(
                        format!("delete branch `{}` (-d) ? ", b.name),
                        GitOp::BranchWrite {
                            args: ops::branch::delete_argv(&b.name, false),
                            ok: format!("deleted {}", b.name),
                        },
                    );
                } else {
                    let f = Form::new(format!("force delete {} - type its name", b.name), "delete")
                        .field("branch", "");
                    self.open_form(f, FormPurpose::ForceDelete { name: b.name });
                }
            }
            KeyCode::Char('R') => {
                let Some(b) = b.filter(|b| !b.remote) else {
                    self.last_status_msg = Some("rename: pick a local branch".into());
                    return true;
                };
                let f =
                    Form::new(format!("rename {}", b.name), "rename").field("new name", &b.name);
                self.open_form(f, FormPurpose::RenameBranch { old: b.name });
            }
            KeyCode::Char('m') => {
                let Some(b) = b.filter(|b| !b.current) else {
                    self.last_status_msg = Some("merge: pick another branch".into());
                    return true;
                };
                let head = self
                    .head_branch()
                    .map(|h| h.name)
                    .unwrap_or_else(|| "HEAD".into());
                let f = Form::new(format!("merge {} into {head}", b.name), "merge")
                    .toggle("--no-ff", false);
                self.open_form(f, FormPurpose::Merge { branch: b.name });
            }
            KeyCode::Char('b') => {
                let Some(b) = b.filter(|b| !b.current) else {
                    self.last_status_msg = Some("rebase: pick another branch".into());
                    return true;
                };
                let head = self
                    .head_branch()
                    .map(|h| h.name)
                    .unwrap_or_else(|| "HEAD".into());
                self.confirm(
                    format!("rebase {head} onto `{}` ? ", b.name),
                    GitOp::Integrate {
                        args: ops::branch::rebase_argv(&b.name),
                        what: format!("rebase onto {}", b.name),
                    },
                );
            }
            KeyCode::Char('f') => {
                self.dispatch(GitOp::Fetch);
                self.last_status_msg = Some("fetching (--all --prune)...".into());
            }
            KeyCode::Char('u') => {
                let Some(head) = self.head_branch() else {
                    self.last_status_msg = Some("upstream: HEAD is detached".into());
                    return true;
                };
                let Some(b) = b.filter(|b| !b.current) else {
                    self.last_status_msg = Some("upstream: pick the branch to track".into());
                    return true;
                };
                self.dispatch(GitOp::BranchWrite {
                    args: ops::branch::set_upstream_argv(&b.name),
                    ok: format!("{} now tracks {}", head.name, b.name),
                });
            }
            KeyCode::Char('y') => {
                if let Some(b) = b {
                    self.copy(b.name, "branch name");
                }
            }
            KeyCode::Char('w') => self.open_list(views::ListKind::Worktrees),
            KeyCode::Char('M') => self.open_list(views::ListKind::Submodules),
            _ => return false,
        }
        true
    }

    fn log_key(&mut self, code: KeyCode) -> bool {
        // The reflog sits in the Log pane's place with its own keys.
        if self.reflog.is_some() {
            return self.reflog_key(code);
        }
        let c = self.log_commit().cloned();
        let bisecting = self.bisect.is_some();
        match code {
            KeyCode::Char('j') | KeyCode::Down
                if self.log_more && self.log_cursor + 1 >= self.commits.len() =>
            {
                self.log_load_more();
            }
            KeyCode::Char('G') | KeyCode::End => {
                self.log_cursor = self.commits.len().saturating_sub(1);
                self.fix_log_cursor(false);
                self.preview_follow(Pane::Log);
                self.log_load_more();
            }
            // `g` is reset (lazygit's key), so top is `Home` only.
            KeyCode::Home => {
                self.log_cursor = 0;
                self.fix_log_cursor(true);
                self.preview_follow(Pane::Log);
            }
            // While bisecting: good / bad / skip / reset.
            KeyCode::Char('g') if bisecting => self.bisect_mark("good"),
            KeyCode::Char('b') if bisecting => self.bisect_mark("bad"),
            KeyCode::Char('s') if bisecting => self.bisect_mark("skip"),
            KeyCode::Char('R') if bisecting => self.bisect_mark("reset"),
            KeyCode::Char('g') => {
                let Some(c) = c else { return true };
                let label = format!("{} ({})", c.sha_short, c.subject);
                self.open_reset(c.sha_or_short(), label);
            }
            KeyCode::Char('B') => self.start_bisect(),
            KeyCode::Char('C') => self.cherry_pick(),
            KeyCode::Char('V') => {
                self.log_anchor = match self.log_anchor {
                    Some(_) => None,
                    None => Some(self.log_cursor),
                };
                self.last_status_msg = Some(if self.log_anchor.is_some() {
                    "range: move the cursor, C cherry-picks it (V / Esc clears)".into()
                } else {
                    "range cleared".into()
                });
            }
            KeyCode::Esc if self.log_anchor.is_some() => {
                self.log_anchor = None;
                self.last_status_msg = Some("range cleared".into());
            }
            KeyCode::Char('v') => self.revert(),
            KeyCode::Char('t') => self.open_tag_form(),
            KeyCode::Char('T') => self.open_list(views::ListKind::Tags),
            KeyCode::Char('Z') => self.open_reflog(),
            KeyCode::Char('r') => {
                let Some(c) = c else { return true };
                self.dispatch(GitOp::RewordLoad {
                    sha: c.sha_or_short(),
                });
                self.last_status_msg = Some(format!("reword {}...", c.sha_short));
            }
            KeyCode::Char('c') => {
                let Some(c) = c else { return true };
                self.confirm(
                    format!("check out {} (detached HEAD) ? ", c.sha_short),
                    GitOp::BranchWrite {
                        args: ops::commit::checkout_detached_argv(&c.sha_or_short()),
                        ok: format!("HEAD detached at {}", c.sha_short),
                    },
                );
            }
            KeyCode::Char('y') => {
                if let Some(c) = c {
                    self.copy(c.sha_short, "SHA");
                }
            }
            KeyCode::Char('Y') if self.in_progress.is_some() => return false,
            KeyCode::Char('Y') => {
                if let Some(c) = c {
                    self.copy(c.sha_or_short(), "full SHA");
                }
            }
            KeyCode::Char('/') => {
                let cur = self.log_query.search.clone().unwrap_or_default();
                let f = Form::new(
                    "search log: text = message, s/text = -S, a/name = author (empty clears)",
                    "search",
                )
                .field("search", &cur);
                self.open_form(f, FormPurpose::LogSearch);
            }
            KeyCode::Char('f') => {
                let cur = self
                    .log_query
                    .path
                    .clone()
                    .or_else(|| self.status.get(self.status_cursor).map(|f| f.path.clone()))
                    .unwrap_or_default();
                let f = Form::new(
                    "file history: path, follows renames (empty clears)",
                    "filter",
                )
                .field("path", &cur);
                self.open_form(f, FormPurpose::LogPath);
            }
            KeyCode::Char('M') => {
                self.log_query.no_merges = !self.log_query.no_merges;
                self.reload_log();
            }
            _ => return false,
        }
        true
    }

    /// The stash a pane / popup key acts on.
    fn stash_key(&mut self, code: KeyCode, idx: Option<usize>, message: Option<String>) -> bool {
        match code {
            KeyCode::Char('n') => {
                let f = Form::new("stash push", "stash")
                    .field("message", "")
                    .toggle("--keep-index", false)
                    .toggle("--include-untracked", false)
                    .toggle("--staged (only what is staged)", false);
                self.open_form(f, FormPurpose::StashPush);
            }
            KeyCode::Char(c @ ('a' | 'p')) => {
                let Some(idx) = idx else { return true };
                let verb = if c == 'a' { "apply" } else { "pop" };
                self.dispatch(GitOp::StashEntry { verb, idx });
                self.close_stashes();
            }
            KeyCode::Char('d') => {
                let Some(idx) = idx else { return true };
                self.confirm(
                    format!("drop stash@{{{idx}}} ? "),
                    GitOp::StashEntry { verb: "drop", idx },
                );
            }
            KeyCode::Char('r') => {
                let Some(idx) = idx else { return true };
                let f = Form::new(
                    format!("rename stash@{{{idx}}} (git: drop + store; it becomes stash@{{0}})"),
                    "rename",
                )
                .field("message", &message.unwrap_or_default());
                self.open_form(f, FormPurpose::StashRename { idx });
            }
            _ => return false,
        }
        true
    }

    fn stash_pane_key(&mut self, code: KeyCode) -> bool {
        let st = self.stash_pane.get(self.stash_cursor).cloned();
        self.stash_key(code, st.as_ref().map(|s| s.idx), st.map(|s| s.message))
    }

    /// `P`: the push popup (`-u` preselected without an upstream).
    fn open_push(&mut self) {
        let Some(head) = self.head_branch() else {
            self.last_status_msg = Some("push: HEAD is detached".into());
            return;
        };
        let remote = self.push_remote();
        let labels: Vec<String> = PushMode::ALL
            .iter()
            .map(|m| m.label(&remote, &head.name))
            .collect();
        let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
        let pre = if head.upstream.is_none() {
            &labels[2]
        } else {
            &labels[0]
        };
        let title = match &head.upstream {
            Some(u) => format!("push {} -> {u}", head.name),
            None => format!("push {} (no upstream yet)", head.name),
        };
        let f = Form::new(title, "push").choice("mode", &refs, pre);
        self.open_form(
            f,
            FormPurpose::Push {
                branch: head.name,
                remote,
            },
        );
    }

    /// `p`: the pull popup.
    fn open_pull(&mut self) {
        let labels: Vec<&str> = PullMode::ALL.iter().map(|m| m.label()).collect();
        let f = Form::new("pull", "pull").choice("mode", &labels, PullMode::FfOnly.label());
        self.open_form(f, FormPurpose::Pull);
    }

    /// `d` in the Preview: discard the hunk under the cursor (or the `V`
    /// lines) from the work tree, after `y/N`.
    fn discard_in_preview(&mut self) {
        let label = self.diff.label().to_string();
        let unstaged_diff = label.starts_with("diff: ") && !label.starts_with("diff: staged ");
        if !unstaged_diff {
            self.last_status_msg =
                Some("discard: preview an unstaged file from Status first".into());
            return;
        }
        match self.diff.discard_patch() {
            Ok((patch, what)) => {
                self.diff.clear_selection();
                self.confirm(
                    format!("discard the {what} from the work tree ? "),
                    GitOp::DiscardPatch { patch },
                );
            }
            Err(e) => self.last_status_msg = Some(e),
        }
    }

    /// `o` in the Preview: the file under the cursor at its new-side line.
    fn open_from_preview(&mut self) {
        let (Some(file), Some(repo)) = (
            self.diff.current_file_path(),
            self.current_repo().map(|r| r.path.clone()),
        ) else {
            self.last_status_msg = Some("open: cursor must be inside a hunk".into());
            return;
        };
        self.pending_action = Some(TabAction::OpenAt {
            path: repo.join(file),
            line: self.diff.current_new_line(),
            col: None,
        });
    }
}

/// The Status pane's keys (Here + `?`).
const STATUS_KEYS: &[(&str, &str)] = &[
    ("h/l Left/Right", "move between columns / Preview"),
    ("j/k Down/Up", "cursor; past the edge -> pane below / above"),
    ("Enter", "review the file's changes"),
    ("s/u", "stage / unstage the file"),
    (
        "d",
        "discard the file's changes (untracked: delete it); y/N",
    ),
    ("+/U", "stage all / unstage all"),
    ("c", "commit (inline editor, LLM draft)"),
    (
        "W",
        "ship pipeline (wrap up): tests, format, pre-commit, stage, commit, push, PR - stops before each write",
    ),
    (
        "a",
        "amend HEAD, editing its message (warns when HEAD is pushed)",
    ),
    (
        "A",
        "amend HEAD with what is staged, message kept (--no-edit)",
    ),
    ("y", "copy the file's path"),
    ("o", "open the file in the Editor"),
    ("M", "resolve the conflicted (U/U) file"),
    ("P/p", "push / pull popup"),
    ("H/T", "PRs / stash popup"),
    ("Y/N", "continue / abort a rebase or merge"),
    ("r/R", "repo / refresh"),
    ("ge", GE_HELP),
];

/// `ge`'s line in the panes' tables (every pane but the Log, where `g`
/// is reset).
const GE_HELP: &str = "reopen the last git error (its whole output)";

/// The Branches pane's keys.
const BRANCH_KEYS: &[(&str, &str)] = &[
    ("h/l Left/Right", "move between columns / Preview"),
    ("j/k Down/Up", "cursor; past the edge -> pane below / above"),
    (
        "Enter",
        "check out (a remote branch as a tracking branch); on `remotes/` open / close the fold",
    ),
    (
        "n",
        "new branch from the cursor branch (prompt; checked out)",
    ),
    ("d", "delete the branch (-d; y/N; not the checked-out one)"),
    ("D", "force delete (-D; type the branch name to confirm)"),
    ("R", "rename the branch (prompt)"),
    ("m", "merge it into HEAD (prompt with a --no-ff toggle)"),
    ("b", "rebase HEAD onto it (y/N)"),
    ("f", "fetch --all --prune"),
    ("u", "set HEAD's upstream to it"),
    ("y", "copy the branch name"),
    (
        "w",
        "worktrees: list, a add (branch + path), d remove, Enter switches the tab's repo to it",
    ),
    (
        "M",
        "submodules: list, u update --init, Enter opens it as the tab's repo",
    ),
    ("P/p", "push / pull popup"),
    ("H", "PRs (list / create)"),
    ("ge", GE_HELP),
];

/// The Log pane's keys.
const LOG_KEYS: &[(&str, &str)] = &[
    ("h/l Left/Right", "move between columns / Preview"),
    (
        "j/k Down/Up",
        "cursor (past the last row: the next 200 commits)",
    ),
    ("Enter", "review the commit"),
    ("Home/G", "top / bottom (G loads 200 more)"),
    (
        "C",
        "cherry-pick the commit onto HEAD (the V range, oldest first); conflicts open the resolve popup",
    ),
    (
        "V",
        "mark a range from here (move, then C picks it; V / Esc clears)",
    ),
    ("v", "revert the commit (--no-edit; y/N)"),
    (
        "g",
        "reset HEAD to the commit: soft / mixed / hard popup (hard: type `hard`)",
    ),
    (
        "t",
        "tag the commit: name, optional message (a message makes it annotated)",
    ),
    ("T", "tags: list, d delete, p push to the remote"),
    (
        "Z",
        "reflog in this pane's place (Enter review, g reset to it - the undo; Esc back)",
    ),
    (
        "B",
        "bisect: the commit is bad, prompt for a good one; then g / b / s / R",
    ),
    (
        "r",
        "reword the commit (HEAD: amend --only; older: rebase -i)",
    ),
    ("I", "interactive rebase from the cursor commit"),
    ("/", "search: text = message, s/text = -S, a/name = author"),
    ("f", "file history: filter by a path (--follow)"),
    ("M", "show / hide merge commits"),
    ("y", "copy the short SHA"),
    (
        "Y",
        "copy the full SHA (continues a rebase / merge in progress)",
    ),
    ("c", "check out the commit (detached HEAD; y/N)"),
    ("N", "abort a rebase / merge in progress"),
    ("P/p", "push / pull popup"),
    ("R", "refresh"),
];

/// The Log pane's keys while a bisect runs (ahead of `LOG_KEYS`; the
/// title says `bisect: testing <sha> (N steps left)`).
const LOG_BISECT_KEYS: &[(&str, &str)] = &[
    ("g (bisect)", "mark the commit under test good"),
    ("b (bisect)", "mark the commit under test bad"),
    ("s (bisect)", "skip the commit under test"),
    ("R (bisect)", "bisect reset (back where you started)"),
    (
        "Enter (bisect)",
        "review a commit (the cursor jumps to the one under test after each step)",
    ),
];

/// The Stashes pane's keys.
const STASH_PANE_KEYS: &[(&str, &str)] = &[
    (
        "j/k Down/Up",
        "select stash; past the edge -> pane below / above",
    ),
    ("Enter", "review the stash"),
    ("a", "apply this stash"),
    ("p", "pop this stash"),
    ("d", "drop this stash (y/N)"),
    (
        "n",
        "stash push: message, --keep-index, --include-untracked, --staged",
    ),
    ("r", "rename (git: drop + store; it becomes stash@{0})"),
    ("T", "stash popup"),
    ("h/l Left/Right", "move between columns / Preview"),
    ("ge", GE_HELP),
];

/// The stash popup's keys (`T`).
const STASH_POPUP_KEYS: &[(&str, &str)] = &[
    ("j/k", "select"),
    ("Enter / l / D", "show the stash's diff in the Preview"),
    ("a / p", "apply / pop the selected stash"),
    ("d", "drop the selected stash (y/N)"),
    (
        "n",
        "stash push: message, --keep-index, --include-untracked, --staged",
    ),
    ("r", "rename (git: drop + store; it becomes stash@{0})"),
    ("R", "refresh the list"),
    ("q / Esc", "close"),
];

/// The Preview pane's keys.
const PREVIEW_KEYS: &[(&str, &str)] = &[
    (
        "h j k l w b e 0 $ gg G { } % PgUp PgDn",
        "vim motions over the diff (read-only; W B E ^ zz, counts: 3j)",
    ),
    (
        "v / V, y / yy / Y",
        "select, copy the selection / the line / the diff",
    ),
    ("/ ? n N", "search the diff"),
    ("]/[", "next / previous hunk"),
    ("s/u", "stage / unstage the hunk"),
    (
        "d",
        "discard the hunk from the work tree (y/N; index untouched)",
    ),
    (
        "V then d",
        "discard just the selected lines (Esc drops the selection)",
    ),
    ("o", "open the file in the Editor at this line"),
    ("za zM zR", "fold one / all / none"),
    ("gb", "blame"),
    ("ge", GE_HELP),
    ("h Left (column 0)", "-> left column"),
    ("r/R", "repo / refresh"),
];

/// The interactive-rebase planner's keys.
const REBASE_KEYS: &[(&str, &str)] = &[
    (
        "I (Log)",
        "open the planner with the cursor commit as the base",
    ),
    ("j/k", "row"),
    ("J/K", "move the row down / up"),
    (
        "p/s/f/d",
        "pick / squash / fixup / drop (d on an exec line removes it)",
    ),
    ("e", "edit: stop after the commit to amend it (Y continues)"),
    ("x", "add an `exec <command>` line after the row (prompt)"),
    ("Enter", "execute: `git rebase -i` with this todo"),
    ("Y / N", "rebase --continue / --abort"),
    ("q/Esc", "cancel (no rebase started)"),
];

/// Keys inside a prompt / choice popup (push, pull, new branch, ...).
const FORM_KEYS: &[(&str, &str)] = &[
    ("Enter", "submit"),
    ("Tab / Down, S-Tab / Up", "next / previous field"),
    ("t / Left / Right", "flip a toggle, cycle a choice"),
    ("Esc", "cancel"),
];

/// Chords the review view answers, for the which-key sheet.
const REVIEW_CHORDS: &[(&str, &str)] = &[
    ("z c", "collapse file"),
    ("z o", "expand file"),
    ("z a", "toggle file"),
    ("z M", "collapse all files"),
    ("z R", "expand all files"),
    ("] f", "next file"),
    ("[ f", "previous file"),
];

/// A write's result as an outcome: an error that says it stopped on
/// conflicts becomes `Conflict` (the resolve popup opens). Only the
/// first line decides: a hook report below it (pre-commit's `check for
/// merge conflicts....Passed`) is not a conflict.
fn done_or_conflict(r: Result<String, String>) -> GitOutcome {
    match r {
        Ok(m) => GitOutcome::Done(m),
        Err(e) if e.lines().next().is_some_and(|l| l.contains("conflicts")) => {
            GitOutcome::Conflict(e)
        }
        Err(e) => GitOutcome::Error(e),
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
        PrActionKind::Create => "create",
        PrActionKind::Reply => "reply",
    };
    let mut out = String::new();
    out.push('\n');
    out.push_str(&format!(
        "<!-- {header} for PR #{} - {} -->\n",
        detail.number, detail.title
    ));
    out.push_str(
        "<!-- Lines starting with `<` or `#` are stripped. Empty body aborts. -->\n",
    );
    out
}

/// Template for `gh pr create`. Two editable comment lines that survive
/// `#`-stripping at finalize time:
///
/// ```text
/// # Merging into: main         ← gh's `--base`; target of the PR
/// # From branch:  feature/x    ← gh's `--head`;   source of the PR
///
/// <PR title / body goes here>
/// ```
///
/// Edit either line to retarget the PR. The LLM-draft pipeline stores
/// this template as a *preamble* and appends the streamed draft below
/// it, so the meta stays visible while the user reviews.
///
/// (The legacy `# Base:` / `# Head:` labels still parse — same field;
/// kept for back-compat with anyone who memorised the old form.)
fn pr_create_template(head: &str, base: &str) -> String {
    format!("# Merging into: {base}\n# From branch:  {head}\n\n")
}

/// [`pr_create_template`] for `p` in the review of a PR-to-be: the
/// commits it carries follow as `#` lines (stripped from the body).
fn pr_create_review_template(head: &str, base: &str, commits: &[String]) -> String {
    let mut t = format!("# Merging into: {base}\n# From branch:  {head}\n# Commits:\n");
    for c in commits {
        t.push_str(&format!("#   {c}\n"));
    }
    t.push('\n');
    t
}

/// Read the original PR-create file *before* `#`-stripping and pull
/// out the user's Base / Head overrides. Returns `(base, head)`
/// — either may be `None` if absent.
///
/// Accepts both the new friendly labels (`# Merging into: …`,
/// `# From branch: …`) and the legacy `# Base:` / `# Head:` form, so
/// muscle memory keeps working.
fn parse_pr_create_meta(raw: &str) -> (Option<String>, Option<String>) {
    let base_prefixes = ["# Merging into:", "#Merging into:", "# Base:", "#Base:"];
    let head_prefixes = ["# From branch:", "#From branch:", "# Head:", "#Head:"];

    let strip_first = |line: &str, prefixes: &[&str]| -> Option<String> {
        for p in prefixes {
            if let Some(rest) = line.strip_prefix(p) {
                let v = rest.trim();
                if !v.is_empty() {
                    return Some(v.to_string());
                }
                return Some(String::new()); // matched but blank — caller filters
            }
        }
        None
    };

    let mut base: Option<String> = None;
    let mut head: Option<String> = None;
    for line in raw.lines() {
        let l = line.trim();
        if let Some(v) = strip_first(l, &base_prefixes) {
            if !v.is_empty() {
                base = Some(v);
            }
        } else if let Some(v) = strip_first(l, &head_prefixes) {
            if !v.is_empty() {
                head = Some(v);
            }
        }
    }
    (base, head)
}

fn build_repo_error(config: &Config, repos: &[Repo]) -> Option<String> {
    if !config.git.repos.is_empty() && !repos.is_empty() {
        return None;
    }
    if config.git.repos.is_empty() {
        return Some(
            "No repos configured. Set [git] repos = [\"~/source\", ...] with `kludge config edit`."
                .into(),
        );
    }
    Some(format!(
        "No valid repos found under: {}",
        config.git.repos.join(", ")
    ))
}

impl Tab for GitTab {
    fn claims_digit_key(&self, _c: char) -> bool {
        // The Preview is a vim viewer: digits are counts there.
        self.focus == Pane::Diff && !self.captures_input()
    }

    fn claims_help_key(&self) -> bool {
        // ... and `?` searches the diff backward (F1 still helps).
        self.focus == Pane::Diff && !self.captures_input()
    }

    fn name(&self) -> &str {
        "Git"
    }

    /// Live: `[git] repos` is re-scanned, keeping the selected repo when
    /// it is still listed. Agent roles apply to the next draft.
    fn config_changed(&mut self, config: &Arc<Config>) {
        self.config = config.clone();
        let selected = self
            .repo_idx
            .and_then(|i| self.repos.get(i))
            .map(|r| r.path.clone());
        self.repos = discover_repos(&self.config.git.repos);
        self.error = build_repo_error(&self.config, &self.repos);
        // The session's cwd repo stays listed first; a dropdown choice
        // sticks, else the cwd repo is the default again.
        self.repo_idx = None;
        self.apply_cwd_repo();
        let chosen = selected
            .as_ref()
            .and_then(|p| self.repos.iter().position(|r| r.path == *p));
        let keep = if self.repo_chosen || self.repo_idx.is_none() {
            chosen.or(self.repo_idx)
        } else {
            self.repo_idx
        };
        // The selected repo moved or is gone (or there was none): the
        // new one needs its first refresh.
        let refresh = !self.repos.is_empty()
            && keep.and_then(|i| self.repos.get(i)).map(|r| &r.path) != selected.as_ref();
        self.repo_idx = keep.or((!self.repos.is_empty()).then_some(0));
        if refresh {
            self.dispatch(GitOp::Refresh);
        }
        self.last_status_msg = Some(format!(
            "config reloaded: {} repo(s) from [git] repos",
            self.repos.len()
        ));
        // Collisions in `[git] commands` replace that line.
        self.load_customs();
    }

    fn role(&self) -> TabRole {
        TabRole::Git
    }

    /// The selected repo is the workspace to search.
    fn search_root(&self) -> Option<std::path::PathBuf> {
        self.current_repo().map(|r| r.path.clone())
    }

    /// Show the repo the user came from: select it, adding it to this
    /// session's list (not the config) when it isn't configured.
    fn follow_root(&mut self, root: &std::path::Path) {
        self.follow_repo_of(root);
    }

    /// Merge async git results, streamed commit drafts and the debounced
    /// auto-diff here, every loop — never in `render`, so a result that
    /// lands while the window is idle still arrives and asks for a draw.
    fn poll(&mut self) -> bool {
        self.drain()
    }

    fn render(&mut self, frame: &mut Frame, area: Rect) {
        if let Some(err) = self.error.clone() {
            render_error(frame, area, &err);
            return;
        }
        if self.ship_open
            && let Some(p) = self.ship.as_mut()
        {
            let name = self
                .repo_idx
                .and_then(|i| self.repos.get(i))
                .map(|r| r.name.clone())
                .unwrap_or_default();
            ship::render(p, &name, frame, area);
            self.render_error_view(frame, area);
            if self.body_modal.is_some() {
                self.render_body_modal(frame, area);
            }
            return;
        }
        if let Some(ui) = self.review.as_mut() {
            review::render::render(ui, frame, area);
            if let Some((form, _)) = &self.form {
                form.render(frame, area);
            }
            self.render_error_view(frame, area);
            if self.body_modal.is_some() {
                self.render_body_modal(frame, area);
            }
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

        // Every popup centres in the tab's `area`, never the whole frame:
        // the shell draws the chat / inline terminal and the status row
        // after the tab, so a popup reaching under them lost its bottom
        // rows - the commit editor's footer (`:q! abort`) among them.
        if self.dropdown_open {
            self.render_dropdown(frame, area);
        }
        if self.prs.is_some() {
            self.render_prs(frame, area);
        }
        if self.stashes.is_some() {
            self.render_stashes(frame, area);
        }
        if self.blame.is_some() {
            self.render_blame(frame, area);
        }
        if self.resolve.is_some() {
            self.render_resolve(frame, area);
        }
        if self.rebase.is_some() {
            self.render_rebase(frame, area);
        }
        if self.list_popup.is_some() {
            self.render_list_popup(frame, area);
        }
        if self.custom_out.is_some() {
            self.render_custom_out(frame, area);
        }
        if let Some((form, _)) = &self.form {
            form.render(frame, area);
        }
        self.render_error_view(frame, area);
        if self.body_modal.is_some() {
            self.render_body_modal(frame, area);
        }
    }

    fn captures_input(&self) -> bool {
        self.error_ui.is_some()
            || self.form.is_some()
            || self.ship_open
            || self.review.is_some()
            || self.dropdown_open
            || self.pending_confirm.is_some()
            || self.prs.is_some()
            || self.stashes.is_some()
            || self.blame.is_some()
            || self.resolve.is_some()
            || self.rebase.is_some()
            || self.body_modal.is_some()
            || self.list_popup.is_some()
            || self.custom_out.is_some()
            || (self.focus == Pane::Diff && self.diff.typing())
    }

    /// The review view captures every key but types none: the global
    /// leader chords apply there (`<leader> p` is the picker, bare `p`
    /// stays the tab's). Not while its `/` search, a chord prefix or any
    /// popup over it has the keys.
    fn allows_leader(&self) -> bool {
        if self.error_ui.is_some() {
            return false;
        }
        if self.ship_open {
            // The pipeline types nothing; not while a stop, a count / chord
            // in its output viewer or an editor over it has the keys.
            return self.body_modal.is_none()
                && self.form.is_none()
                && self.pending_confirm.is_none()
                && self
                    .ship
                    .as_ref()
                    .is_some_and(|p| {
                        p.stop.is_none() && p.search.is_none() && !p.keys.is_pending()
                    });
        }
        let Some(r) = self.review.as_ref() else {
            return false;
        };
        r.search.is_none()
            && r.pending().is_none()
            && self.form.is_none()
            && !self.dropdown_open
            && self.pending_confirm.is_none()
            && self.prs.is_none()
            && self.stashes.is_none()
            && self.blame.is_none()
            && self.resolve.is_none()
            && self.rebase.is_none()
            && self.body_modal.is_none()
    }

    fn handle_event(&mut self, event: &Event) {
        if let Event::Paste(text) = event {
            self.paste(event, text);
            return;
        }
        let Event::Key(key) = event else { return };
        if !key.is_press() {
            return;
        }
        // Some terminals report Shift+= as `=` with SHIFT, not `+`: it is
        // a `+` (stage all) everywhere in the tab, typed text included.
        let plus;
        let event = if key.code == KeyCode::Char('=') && key.modifiers.contains(KeyModifiers::SHIFT)
        {
            plus = Event::Key(KeyEvent::new(KeyCode::Char('+'), key.modifiers));
            &plus
        } else {
            event
        };
        let Event::Key(key) = event else { return };

        // Body modal (commit / PR body) intercepts everything — keys go
        // to its inner kludge editor. Quit outcomes drive finalize.
        if self.body_modal.is_some() {
            self.handle_body_modal(event);
            return;
        }

        // A failure's whole output (`error_view.rs`): above everything
        // but the body modal.
        if self.error_ui.is_some() {
            self.handle_error_key(key);
            return;
        }

        // A prompt / choice popup (push, pull, new branch, ...).
        if self.form.is_some() {
            self.handle_form_key(key);
            return;
        }

        // y/N: before the review and the popups, which can ask too.
        if let Some(confirm) = self.pending_confirm.take() {
            let yes = matches!(key.code, KeyCode::Char('y') | KeyCode::Char('Y'));
            if let Some(ui) = self.review.as_mut() {
                ui.message = None;
            }
            if !yes {
                let msg = "cancelled".to_string();
                match self.review.as_mut() {
                    Some(ui) => ui.message = Some(msg),
                    None => self.last_status_msg = Some(msg),
                }
                return;
            }
            match confirm {
                PendingConfirm::Op { op, .. } => self.dispatch(op),
                PendingConfirm::AmendPushed { edit, message } => self.proceed_amend(edit, message),
                PendingConfirm::ReviewDiscard { file, patch, .. } => {
                    self.run_review_discard(file, patch)
                }
            }
            return;
        }

        // The ship pipeline's view takes every key while in front.
        if self.ship_open {
            self.handle_ship_key(key);
            return;
        }

        // The review view takes every key while open.
        if self.review.is_some() {
            self.handle_review_key(key);
            return;
        }

        // PR popup intercepts before the normal Git tab keymap.
        if self.prs.is_some() {
            self.handle_pr_key(key.code);
            return;
        }

        // Stash popup — same precedence as PRs.
        if self.stashes.is_some() {
            self.handle_stash_key(key.code);
            return;
        }

        // Blame popup — same precedence as PRs / stashes.
        if self.blame.is_some() {
            self.handle_blame_key(key.code);
            return;
        }

        // Conflict-resolve popup.
        if self.resolve.is_some() {
            self.handle_resolve_key(key.code);
            return;
        }

        // Interactive-rebase planner popup.
        if self.rebase.is_some() {
            self.handle_rebase_key(key.code);
            return;
        }

        // A custom command's output viewer (a read-only vim buffer).
        if self.custom_out.is_some() {
            self.handle_custom_out(event);
            return;
        }

        // The tag / worktree / submodule popup.
        if self.list_popup.is_some() {
            self.handle_list_key(key.code);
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
                    // An explicit choice sticks for the session.
                    self.repo_chosen = true;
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
                self.repo_idx = None;
                self.apply_cwd_repo();
                if !self.repos.is_empty() {
                    self.repo_idx = self.repo_idx.or(Some(0));
                    self.dispatch(GitOp::Refresh);
                }
            }
            return;
        }

        // The Preview is a read-only vim viewer over the diff
        // (`DiffView::handle_key`). Its git keys and the pane switches go
        // first - unless a count, a chord or a `/` query is half typed.
        if matches!(self.focus, Pane::Diff) {
            if !self.diff.busy() {
                match key.code {
                    // `h` at column 0 leaves the pane (else it's a motion).
                    KeyCode::Char('h') | KeyCode::Left if self.diff.at_left_edge() => {
                        self.focus_left();
                        return;
                    }
                    KeyCode::Char('S') => {
                        self.set_focus(Pane::Status);
                        return;
                    }
                    KeyCode::Char('L') => {
                        self.set_focus(Pane::Log);
                        return;
                    }
                    KeyCode::Char('O') => {
                        self.set_focus(Pane::Prs);
                        return;
                    }
                    KeyCode::Char('Z') => {
                        self.set_focus(Pane::Stashes);
                        return;
                    }
                    KeyCode::Char('R') => {
                        self.refresh_all();
                        return;
                    }
                    KeyCode::Char('r') => {
                        if !self.repos.is_empty() {
                            self.dropdown_cursor = self.repo_idx.unwrap_or(0);
                            self.dropdown_open = true;
                        }
                        return;
                    }
                    // Hunk navigation. `]` next, `[` prev - wraps. Auto-
                    // unfolds the destination so the user sees what
                    // they're about to act on.
                    KeyCode::Char(']') => {
                        self.diff.jump_hunk(1);
                        return;
                    }
                    KeyCode::Char('[') => {
                        self.diff.jump_hunk(-1);
                        return;
                    }
                    // Hunk staging. `s` pipes the current hunk through
                    // `git apply --cached`; `u` does the same with
                    // `--reverse`.
                    KeyCode::Char(c @ ('s' | 'u')) => {
                        let reverse = c == 'u';
                        match self.diff.current_hunk_patch() {
                            Some(patch) => {
                                self.dispatch(GitOp::ApplyPatch { patch, reverse });
                                self.last_status_msg = Some(
                                    if reverse {
                                        "unstaging hunk..."
                                    } else {
                                        "staging hunk..."
                                    }
                                    .into(),
                                );
                            }
                            None => {
                                self.last_status_msg =
                                    Some("cursor is not in a hunk (move with ]/[)".into());
                            }
                        }
                        return;
                    }
                    // Discard the hunk / the selected lines from the work
                    // tree (a git action - the diff itself is read-only).
                    KeyCode::Char('d') if key.modifiers.is_empty() => {
                        self.discard_in_preview();
                        return;
                    }
                    KeyCode::Char('o') => {
                        self.open_from_preview();
                        return;
                    }
                    _ => {}
                }
            }
            match self.diff.handle_key(key) {
                DiffKey::Copy(text, n) => {
                    self.last_status_msg = Some(match (self.clipboard)(&text) {
                        Ok(()) => format!("yanked {n} line(s)"),
                        Err(e) => e,
                    });
                    self.last_copied = Some(text);
                }
                DiffKey::Chord('g', 'b') => self.open_blame_for_cursor(),
                DiffKey::Chord('g', 'e') => self.reopen_error(),
                DiffKey::Note(n) => self.last_status_msg = Some(n),
                DiffKey::Pass | DiffKey::Done | DiffKey::Chord(..) => {}
            }
            return;
        }
        // `ge` (the last error) in every list pane but the Log, whose
        // `g` is reset; the Preview's is the viewer's chord above.
        if self.error_chord_key(key) {
            return;
        }
        // Pane-specific keys first (Branches' `n d D R m b f u`, Log's
        // `r c / f M`, ...); the rest are the tab-wide keys below.
        if self.handle_pane_key(key.code) {
            return;
        }
        // `[git] commands`: validated against the built-ins at load.
        if let KeyCode::Char(c) = key.code
            && key.modifiers.difference(KeyModifiers::SHIFT).is_empty()
            && self.custom_key(c)
        {
            return;
        }

        match key.code {
            KeyCode::Char('r') => {
                if !self.repos.is_empty() {
                    self.dropdown_cursor = self.repo_idx.unwrap_or(0);
                    self.dropdown_open = true;
                }
            }
            KeyCode::Char('R') => self.refresh_all(),
            KeyCode::Char('h') | KeyCode::Left => self.focus_left(),
            KeyCode::Char('l') | KeyCode::Right => self.focus_right(),
            KeyCode::Char('B') => self.set_focus(Pane::Branches),
            KeyCode::Char('S') => self.set_focus(Pane::Status),
            KeyCode::Char('L') => self.set_focus(Pane::Log),
            KeyCode::Char('D') => self.set_focus(Pane::Diff),
            KeyCode::Char('O') => self.set_focus(Pane::Prs),
            KeyCode::Char('Z') => self.set_focus(Pane::Stashes),
            KeyCode::Char('j') | KeyCode::Down => self.step_vertical(layout::Dir::Down),
            KeyCode::Char('k') | KeyCode::Up => self.step_vertical(layout::Dir::Up),
            KeyCode::Char('s') => self.stage_at_cursor(),
            KeyCode::Char('u') => self.unstage_at_cursor(),
            KeyCode::Char('+') => {
                self.dispatch(GitOp::StageAll);
                self.last_status_msg = Some("staging all...".into());
            }
            KeyCode::Char('U') => {
                self.dispatch(GitOp::UnstageAll);
                self.last_status_msg = Some("unstaging all...".into());
            }
            KeyCode::Char('d') => self.discard_at_cursor(),
            KeyCode::Char('c') => self.start_commit(),
            // The ship pipeline over the modified files (`S` is Status).
            KeyCode::Char('W') => {
                self.open_ship(Vec::new(), kludge_tab_api::ShipThrough::Pr, false)
            }
            KeyCode::Char('P') => self.open_push(),
            KeyCode::Char('p') => self.open_pull(),
            KeyCode::Char('H') => self.open_prs(),
            KeyCode::Char('T') => self.open_stashes(),
            KeyCode::Char('M') => self.open_resolve_for_cursor(),
            // Rebase planner: `I` from the Log pane. From other panes
            // it's a no-op (no commit selected). `Y`/`N` drive
            // continue/abort of any in-progress rebase (`.git/rebase-*`
            // directory present) — useful after `M` resolves a paused
            // step.
            KeyCode::Char('I') => {
                if matches!(self.focus, Pane::Log) {
                    self.open_rebase_for_log_cursor();
                } else {
                    self.last_status_msg =
                        Some("rebase: focus the Log pane (L) and select the base commit".into());
                }
            }
            KeyCode::Char('Y') => self.rebase_continue(),
            KeyCode::Char('N') => self.rebase_abort(),
            KeyCode::Enter => match self.focus {
                Pane::Branches => self.checkout_at_cursor(),
                Pane::Status | Pane::Log | Pane::Prs | Pane::Stashes => {
                    self.open_review_for_focus()
                }
                Pane::Diff => {}
            },
            _ => {}
        }
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        if self.body_modal.is_some() {
            return vec![
                ("i/a/o", "insert"),
                ("Esc", "normal"),
                (":wq / ZZ", "save & finish"),
                (":q! / ZQ", "abort"),
            ];
        }
        if self.error_ui.is_some() {
            return error_view::KEYS.to_vec();
        }
        if self.form.is_some() {
            return FORM_KEYS.to_vec();
        }
        if self.pending_confirm.is_some() {
            return vec![("y", "confirm"), ("n/Esc", "cancel")];
        }
        if self.ship_open {
            return ship::KEYS.to_vec();
        }
        if self.review.is_some() {
            return review::KEYS
                .iter()
                .take(12)
                .chain(review::KEYS.iter().filter(|(k, _)| *k == "t"))
                .copied()
                .collect();
        }
        if self.dropdown_open {
            return vec![
                ("j/k", "select"),
                ("Enter", "open"),
                ("Esc", "cancel"),
            ];
        }
        if self.error.is_some() {
            return vec![("r", "rescan after editing config")];
        }
        if self.blame.is_some() {
            return vec![
                ("j/k", "select line"),
                ("g/G", "top / bottom"),
                ("PgUp/PgDn", "page"),
                ("q/Esc", "close"),
            ];
        }
        if self.resolve.is_some() {
            return vec![
                ("j/k ]/[", "hunk"),
                ("o/t/b", "ours / theirs / both"),
                ("u", "undo choice"),
                ("w / Enter", "write & stage"),
                ("q/Esc", "cancel"),
            ];
        }
        if self.rebase.is_some() {
            return REBASE_KEYS.to_vec();
        }
        if self.custom_out.is_some() {
            return views::CUSTOM_OUT_KEYS.to_vec();
        }
        if let Some(l) = &self.list_popup {
            return match l.kind {
                views::ListKind::Tags => views::TAG_KEYS.to_vec(),
                views::ListKind::Worktrees => views::WORKTREE_KEYS.to_vec(),
                views::ListKind::Submodules => views::SUBMODULE_KEYS.to_vec(),
            };
        }
        if self.stashes.is_some() {
            return STASH_POPUP_KEYS.to_vec();
        }
        if let Some(ui) = self.prs.as_ref() {
            return match &ui.mode {
                PrMode::Loading | PrMode::DetailLoading(_) | PrMode::ThreadsLoading(_) => {
                    vec![("Esc", "close")]
                }
                PrMode::List => vec![
                    ("j/k", "select"),
                    ("Enter", "view"),
                    ("n", "new PR: review the branch, p writes it"),
                    ("o", "open in browser"),
                    ("R", "refresh"),
                    ("q/Esc", "close"),
                ],
                PrMode::Detail => vec![
                    ("a", "approve"),
                    ("c", "comment"),
                    ("t", "threads"),
                    ("D", "view diff"),
                    ("o", "open in browser"),
                    ("h/Esc", "back"),
                ],
                PrMode::Threads(_) => vec![
                    ("j/k", "thread"),
                    ("r", "reply"),
                    ("x", "resolve / unresolve"),
                    ("o", "open in browser"),
                    ("h/Esc", "back"),
                ],
            };
        }
        let mut keys = match self.focus {
            Pane::Status => STATUS_KEYS.to_vec(),
            Pane::Branches => BRANCH_KEYS.to_vec(),
            Pane::Log if self.reflog.is_some() => views::REFLOG_KEYS.to_vec(),
            Pane::Log if self.bisect.is_some() => LOG_BISECT_KEYS
                .iter()
                .chain(LOG_KEYS.iter())
                .copied()
                .collect(),
            Pane::Log => LOG_KEYS.to_vec(),
            Pane::Prs => views::PR_PANE_KEYS.to_vec(),
            Pane::Stashes => STASH_PANE_KEYS.to_vec(),
            Pane::Diff => PREVIEW_KEYS.to_vec(),
        };
        // The `[git] commands` live in this pane.
        if !(self.focus == Pane::Log && self.reflog.is_some()) {
            keys.extend(self.custom_hints());
        }
        keys
    }

    /// The focused pane / popup's keys: `hints` is already per state.
    fn hint_row(&self) -> Vec<(&'static str, &'static str)> {
        self.hints()
    }

    /// The `?` modal's Here section: the same keys under the state's
    /// name; the review view lists all of its keys.
    fn help_here(&self) -> HelpSection {
        let title = if self.body_modal.is_some() {
            "Here: message editor"
        } else if self.error_ui.is_some() {
            "Here: git error"
        } else if self.form.is_some() {
            "Here: prompt"
        } else if self.pending_confirm.is_some() {
            "Here: confirm"
        } else if self.ship_open {
            "Here: ship pipeline"
        } else if self.review.is_some() {
            return HelpSection {
                title: "Here: review view",
                bindings: review::KEYS.to_vec(),
            };
        } else if self.dropdown_open {
            "Here: repo dropdown"
        } else if self.error.is_some() {
            "Here: no repo"
        } else if self.blame.is_some() {
            "Here: blame"
        } else if self.resolve.is_some() {
            "Here: conflict resolution"
        } else if self.rebase.is_some() {
            "Here: interactive rebase"
        } else if self.custom_out.is_some() {
            "Here: custom command output"
        } else if let Some(l) = &self.list_popup {
            match l.kind {
                views::ListKind::Tags => "Here: tags",
                views::ListKind::Worktrees => "Here: worktrees",
                views::ListKind::Submodules => "Here: submodules",
            }
        } else if self.stashes.is_some() {
            "Here: stash popup"
        } else if let Some(ui) = self.prs.as_ref() {
            match ui.mode {
                PrMode::List => "Here: PR list",
                PrMode::Detail => "Here: PR detail",
                PrMode::Threads(_) => "Here: PR threads",
                _ => "Here: PRs loading",
            }
        } else {
            match self.focus {
                Pane::Status => "Here: Status pane",
                Pane::Branches => "Here: Branches pane",
                Pane::Log if self.reflog.is_some() => "Here: reflog",
                Pane::Log if self.bisect.is_some() => "Here: Log pane (bisecting)",
                Pane::Log => "Here: Log pane",
                Pane::Prs => "Here: PRs pane",
                Pane::Stashes => "Here: Stashes pane",
                Pane::Diff => "Here: Preview pane",
            }
        };
        HelpSection {
            title,
            bindings: self.hint_row(),
        }
    }

    fn help_sections(&self) -> Vec<HelpSection> {
        vec![
            HelpSection {
                title: "Git tab - navigation",
                bindings: vec![
                    ("r", "Open the repo dropdown (j/k/Enter/Esc inside)"),
                    (
                        "R",
                        "Refresh status / branches / log for the active repo (in Branches: rename)",
                    ),
                    (
                        "h / l (Left / Right)",
                        "Move pane focus geometrically. Under 180 cols: any left-column pane -> Preview; `h` from the Preview returns to the left pane last active. From 180 cols (three columns): Branches / Log <-> Status / Stashes / PRs <-> Preview, landing on the pane level with the cursor row.",
                    ),
                    (
                        "B / S / L / D",
                        "Direct shortcut: focus Branches, Status, Log, Preview (in Branches `D` is force delete; in Log `B` is bisect)",
                    ),
                    (
                        "O / Z",
                        "Focus the PRs / Stashes pane (in Log `Z` is the reflog, `B` bisect)",
                    ),
                    (
                        "j / k (Down / Up)",
                        "Move the cursor; past a pane's last / first row, focus the pane below / above (Status > Branches > Log > Stashes > PRs; with three columns, within a column: Branches > Log, Status > Stashes > PRs). The Preview shows the Status file / Log commit selected last.",
                    ),
                    (
                        "Enter (Status)",
                        "Review the working-tree (or staged) changes, cursor on that file",
                    ),
                    ("Enter (Log)", "Review the selected commit"),
                    (
                        "Enter (PRs)",
                        "Review the PR (merge base..head); fetches pull/<n>/head if needed",
                    ),
                    ("Enter (Stashes)", "Review the selected stash"),
                ],
            },
            HelpSection {
                title: "Git tab - review view",
                bindings: review::KEYS.to_vec(),
            },
            HelpSection {
                title: "Git tab - ship pipeline (W, !ship --commit / --pr)",
                bindings: ship::KEYS.to_vec(),
            },
            HelpSection {
                title: "Git tab - Status pane",
                bindings: STATUS_KEYS.to_vec(),
            },
            HelpSection {
                title: "Git tab - Branches pane",
                bindings: BRANCH_KEYS.to_vec(),
            },
            HelpSection {
                title: "Git tab - Log pane",
                bindings: LOG_KEYS.to_vec(),
            },
            HelpSection {
                title: "Git tab - bisect (B in Log)",
                bindings: LOG_BISECT_KEYS.to_vec(),
            },
            HelpSection {
                title: "Git tab - reflog (Z in Log)",
                bindings: views::REFLOG_KEYS.to_vec(),
            },
            HelpSection {
                title: "Git tab - tags (T in Log)",
                bindings: views::TAG_KEYS.to_vec(),
            },
            HelpSection {
                title: "Git tab - worktrees (w in Branches)",
                bindings: views::WORKTREE_KEYS.to_vec(),
            },
            HelpSection {
                title: "Git tab - submodules (M in Branches)",
                bindings: views::SUBMODULE_KEYS.to_vec(),
            },
            HelpSection {
                title: "Git tab - PRs pane",
                bindings: views::PR_PANE_KEYS.to_vec(),
            },
            HelpSection {
                title: "Git tab - custom commands ([git] commands)",
                bindings: self.custom_help(),
            },
            HelpSection {
                title: "Git tab - custom command output",
                bindings: views::CUSTOM_OUT_KEYS.to_vec(),
            },
            HelpSection {
                title: "Git tab - Stashes pane",
                bindings: STASH_PANE_KEYS.to_vec(),
            },
            HelpSection {
                title: "Git tab - Preview pane",
                bindings: PREVIEW_KEYS.to_vec(),
            },
            HelpSection {
                title: "Git tab - push / pull",
                bindings: vec![
                    (
                        "P",
                        "Push popup: push / --force-with-lease (type the branch name to confirm) / -u <remote> <branch> (preselected without an upstream)",
                    ),
                    (
                        "p",
                        "Pull popup: ff-only / rebase / merge (`--no-rebase`); conflicts open the resolve popup",
                    ),
                    (
                        "f (Branches)",
                        "Fetch every remote, pruning deleted branches (`git fetch --all --prune`)",
                    ),
                    (
                        "Y / N",
                        "Continue / abort a rebase, merge or cherry-pick in progress (the header says which)",
                    ),
                ],
            },
            HelpSection {
                title: "Git tab - prompts",
                bindings: FORM_KEYS.to_vec(),
            },
            HelpSection {
                title: "Git tab - error view (opens on a failure with more than one line; ge)",
                bindings: error_view::KEYS.to_vec(),
            },
            HelpSection {
                title: "Git tab - pull requests (requires `gh`)",
                bindings: vec![
                    ("H", "Open the PR popup (`gh pr list`)"),
                    ("n (in list)", "Create a PR - the review of the branch against its base opens first; `p` there opens the title / body editor (base, head and the commits as `#` lines), then `gh pr create`. Edit `# Merging into:` / `# From branch:` to retarget."),
                    ("Enter (in list)", "View detail (`gh pr view`)"),
                    ("a (in detail)", "Approve - inline kludge editor for the body"),
                    ("c (in detail)", "Comment - inline kludge editor for the body"),
                    ("t (in detail)", "Review threads sub-view (`gh api ... /comments`)"),
                    ("j / k (in threads)", "Select thread"),
                    (
                        "r / Enter (in threads)",
                        "Reply to the selected thread - inline editor; posts via `gh api`",
                    ),
                    (
                        "x (in threads)",
                        "Resolve / unresolve the selected thread (GraphQL; resolved threads are dimmed)",
                    ),
                    (
                        "o (list / threads, PRs pane)",
                        "Open the PR in the browser (`gh pr view --web`)",
                    ),
                    (
                        "D (in detail)",
                        "Show PR's full diff in the Diff pane (folds + scrolls)",
                    ),
                    ("o (in detail)", "Open in browser (`gh pr view --web`)"),
                    ("h / Backspace", "Back from detail to list"),
                    ("q / Esc", "Close the PR popup"),
                ],
            },
            HelpSection {
                title: "Git tab - stash popup",
                bindings: STASH_POPUP_KEYS.to_vec(),
            },
            HelpSection {
                title: "Git tab - interactive rebase",
                bindings: REBASE_KEYS.to_vec(),
            },
            HelpSection {
                title: "Git tab - conflict resolution",
                bindings: vec![
                    (
                        "M (Status, on a U/U file)",
                        "Open the resolve popup (opens by itself when a merge / rebase / pull stops on conflicts)",
                    ),
                    ("j/k or ]/[ (in popup)", "Next / previous hunk"),
                    ("o / t / b", "Pick ours / theirs / both for the current hunk"),
                    ("u", "Undo the choice for the current hunk"),
                    ("w / Enter", "Write the resolved file + `git add`"),
                    ("q / Esc", "Cancel without writing"),
                    ("Y / N", "Continue / abort the rebase or merge"),
                ],
            },
        ]
    }

    fn take_pending_action(&mut self) -> Option<TabAction> {
        self.pending_action.take()
    }

    fn ship_pipeline(
        &mut self,
        files: &[PathBuf],
        through: kludge_tab_api::ShipThrough,
        run: bool,
    ) {
        if let Some(first) = files.first() {
            let dir = if first.is_dir() {
                first.clone()
            } else {
                first.parent().map(|p| p.to_path_buf()).unwrap_or_default()
            };
            self.follow_repo_of(&dir);
        }
        let root = self.current_repo().map(|r| r.path.clone());
        let rel: Vec<String> = files
            .iter()
            .map(
                |f| match root.as_ref().and_then(|r| f.strip_prefix(r).ok()) {
                    Some(p) => p.display().to_string(),
                    None => f.display().to_string(),
                },
            )
            .collect();
        self.open_ship(rel, through, run);
    }

    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        Some(self)
    }

    /// The review view's pending chord (`z`, `]`, `[`) for the shell's
    /// which-key sheet; the tab captures input while it's open.
    fn which_key(&self) -> Option<WhichKeySheet> {
        let p = self.review.as_ref()?.pending()?;
        let key = p.to_string();
        Some(WhichKeySheet {
            level: format!("git-review/{p}"),
            title: format!("{p}  review"),
            footer: "Esc  cancel".into(),
            entries: which_key_rows(REVIEW_CHORDS, &[], &[key.as_str()]),
            pin: false,
        })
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
            "git: {} | branch {} | {} changed",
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
                if let Some(c) = self.log_commit() {
                    attachments.push(Attachment::Text {
                        label: format!("commit {}: {}", c.sha_short, c.subject),
                        body: format!(
                            "{} | {} | {}\n{}",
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
            .map(|r| format!(" repo: {} v ", r.name))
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
                format!("* {}", self.status.len()),
                Style::default().fg(Color::LightYellow),
            ));
        }
        if let Some(op) = self.in_progress {
            spans.push(Span::raw("  "));
            spans.push(Span::styled(
                format!("{} in progress - Y continue / N abort", op.to_uppercase()),
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::LightYellow)
                    .bold(),
            ));
        }
        if self.in_flight > 0 {
            spans.push(Span::raw("  "));
            spans.push(Span::styled(
                "loading...",
                Style::default()
                    .fg(Color::DarkGray)
                    .add_modifier(Modifier::ITALIC),
            ));
        }
        frame.render_widget(Paragraph::new(Line::from(spans)), area);
    }

    fn render_panes(&mut self, frame: &mut Frame, area: Rect) {
        self.body_area = area;
        let r = self.pane_rects();
        self.render_status(frame, r[0]);
        self.render_branches(frame, r[1]);
        self.render_log(frame, r[2]);
        self.render_stash_pane(frame, r[3]);
        self.render_pr_pane(frame, r[4]);
        self.render_diff(frame, r[5]);
    }

    /// Rows each left-column pane wants to show (see `layout_git`).
    fn pane_counts(&self) -> layout::PaneCounts {
        let prs = if self.pr_pane.error.is_some() {
            1
        } else {
            self.pr_pane.list.len()
        };
        layout::PaneCounts {
            files: self.status.len(),
            branches: self.branch_rows().len(),
            commits: self.commits.len(),
            stashes: self.stash_pane.len(),
            prs,
        }
    }

    fn render_pr_pane(&self, frame: &mut Frame, area: Rect) {
        let focused = self.focus == Pane::Prs;
        let p = &self.pr_pane;
        let title = if p.list.is_empty() {
            " PRs ".to_string()
        } else {
            format!(" PRs {} ", p.list.len())
        };
        let dim = Style::default().fg(Color::DarkGray);
        let items: Vec<ListItem> = if let Some(e) = &p.error {
            vec![ListItem::new(Span::styled(e.clone(), dim))]
        } else if p.list.is_empty() {
            let msg = if p.fetching {
                "fetching open PRs..."
            } else {
                "no open PRs"
            };
            vec![ListItem::new(Span::styled(msg, dim))]
        } else {
            p.list
                .iter()
                .map(|pr| {
                    let check = gitcmd::check_summary(&pr.checks);
                    let cc = match check {
                        "pass" => Color::LightGreen,
                        "fail" => Color::LightRed,
                        "pend" => Color::LightYellow,
                        _ => Color::DarkGray,
                    };
                    ListItem::new(Line::from(vec![
                        Span::styled(
                            format!("#{} ", pr.number),
                            Style::default().fg(Color::LightYellow),
                        ),
                        Span::styled(format!("{check:<4} "), Style::default().fg(cc)),
                        Span::styled(pr.title.clone(), Style::default().fg(Color::Gray)),
                        Span::styled(format!("  @{}", pr.author.login), dim),
                    ]))
                })
                .collect()
        };
        let list = List::new(items)
            .block(pane_block(&title, focused))
            .highlight_style(highlight(focused));
        let mut state = ListState::default();
        if p.error.is_none() && !p.list.is_empty() {
            state.select(Some(p.cursor.min(p.list.len() - 1)));
        }
        frame.render_stateful_widget(list, area, &mut state);
    }

    fn render_stash_pane(&self, frame: &mut Frame, area: Rect) {
        let focused = self.focus == Pane::Stashes;
        let dim = Style::default().fg(Color::DarkGray);
        let title = if self.stash_pane.is_empty() {
            " Stashes ".to_string()
        } else {
            format!(" Stashes {} ", self.stash_pane.len())
        };
        let items: Vec<ListItem> = if self.stash_pane.is_empty() {
            vec![ListItem::new(Span::styled("no stashes", dim))]
        } else {
            self.stash_pane
                .iter()
                .map(|st| {
                    ListItem::new(Line::from(vec![
                        Span::styled(
                            format!("stash@{{{}}} ", st.idx),
                            Style::default().fg(Color::LightYellow),
                        ),
                        Span::styled(
                            format!("on {}: ", st.branch),
                            Style::default().fg(Color::LightGreen),
                        ),
                        Span::styled(st.message.clone(), Style::default().fg(Color::Gray)),
                    ]))
                })
                .collect()
        };
        let list = List::new(items)
            .block(pane_block(&title, focused))
            .highlight_style(highlight(focused));
        let mut state = ListState::default();
        if !self.stash_pane.is_empty() {
            state.select(Some(self.stash_cursor.min(self.stash_pane.len() - 1)));
        }
        frame.render_stateful_widget(list, area, &mut state);
    }

    fn render_branches(&self, frame: &mut Frame, area: Rect) {
        let focused = self.focus == Pane::Branches;
        let rows = self.branch_rows();
        let n_remote = self.branches.iter().filter(|b| b.remote).count();
        let dim = Style::default().fg(Color::DarkGray);
        let items: Vec<ListItem> = rows
            .iter()
            .map(|row| match row {
                BranchRow::Remotes => {
                    let mark = if self.remotes_open { "- " } else { "+ " };
                    ListItem::new(Line::from(vec![
                        Span::styled(mark, dim),
                        Span::styled(
                            format!("remotes/ ({n_remote})"),
                            Style::default().fg(Color::LightBlue),
                        ),
                    ]))
                }
                BranchRow::Branch(i) => {
                    let b = &self.branches[*i];
                    let mark = if b.current {
                        "* "
                    } else if b.remote {
                        "    "
                    } else {
                        "  "
                    };
                    let style = if b.current {
                        Style::default().fg(Color::LightGreen).bold()
                    } else if b.remote {
                        Style::default().fg(Color::LightBlue)
                    } else {
                        Style::default().fg(Color::Gray)
                    };
                    let mut spans = vec![
                        Span::styled(mark, style),
                        Span::styled(b.name.clone(), style),
                    ];
                    let track = ops::branch::track_label(b);
                    if !track.is_empty() {
                        let c = if b.gone {
                            Color::LightRed
                        } else {
                            Color::LightYellow
                        };
                        spans.push(Span::styled(format!(" {track}"), Style::default().fg(c)));
                    }
                    if let Some(u) = &b.upstream {
                        spans.push(Span::styled(format!(" -> {u}"), dim));
                    }
                    ListItem::new(Line::from(spans))
                }
            })
            .collect();
        let block = pane_block(" Branches ", focused);
        let list = List::new(items).block(block).highlight_style(highlight(focused));
        let mut state = ListState::default();
        if !rows.is_empty() {
            state.select(Some(self.branch_cursor.min(rows.len() - 1)));
        }
        frame.render_stateful_widget(list, area, &mut state);
    }

    fn render_status(&self, frame: &mut Frame, area: Rect) {
        let focused = self.focus == Pane::Status;
        let title = self.status_title(area.width.saturating_sub(2) as usize);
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

    /// ` Status  staged N | unstaged M | untracked K | ahead A behind B `
    /// (the last part only with an upstream).
    fn status_title(&self, width: usize) -> String {
        let staged = self.status.iter().filter(|f| f.is_staged()).count();
        let untracked = self
            .status
            .iter()
            .filter(|f| f.kind == StatusKind::Untracked)
            .count();
        let unstaged = self
            .status
            .iter()
            .filter(|f| f.is_unstaged() && f.kind != StatusKind::Untracked)
            .count();
        let ab = match self.ahead_behind {
            Some((a, b)) => format!(" | ahead {a} behind {b}"),
            None => String::new(),
        };
        let full =
            format!(" Status  staged {staged} | unstaged {unstaged} | untracked {untracked}{ab} ");
        if full.len() <= width {
            return full;
        }
        // Narrow pane: the same numbers, compact (`^` ahead, `v` behind).
        let ab = self
            .ahead_behind
            .map(|(a, b)| format!(" ^{a} v{b}"))
            .unwrap_or_default();
        format!(" Status  S{staged} U{unstaged} ?{untracked}{ab} ")
    }

    fn render_log(&self, frame: &mut Frame, area: Rect) {
        let focused = self.focus == Pane::Log;
        if self.reflog.is_some() {
            return self.render_reflog(frame, area, focused);
        }
        let graph_style = Style::default().fg(Color::LightMagenta);
        let range = self.log_anchor.map(|a| {
            if a <= self.log_cursor {
                (a, self.log_cursor)
            } else {
                (self.log_cursor, a)
            }
        });
        let items: Vec<ListItem> = self
            .commits
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let in_range = range.is_some_and(|(a, b)| i >= a && i <= b);
                let mut spans = Vec::with_capacity(6);
                if !c.graph.is_empty() {
                    spans.push(Span::styled(format!("{} ", c.graph), graph_style));
                }
                if !c.is_connector() {
                    spans.push(Span::styled(
                        c.sha_short.clone(),
                        Style::default().fg(Color::LightYellow),
                    ));
                    spans.push(Span::raw(" "));
                    if !c.refs.is_empty() {
                        spans.push(Span::styled(
                            format!("({}) ", c.refs),
                            Style::default().fg(Color::LightCyan),
                        ));
                    }
                    spans.push(Span::styled(
                        c.subject.clone(),
                        Style::default().fg(Color::Gray),
                    ));
                }
                let mut line = Line::from(spans);
                if in_range {
                    line = line.style(Style::default().bg(Color::Rgb(40, 40, 60)));
                }
                ListItem::new(line)
            })
            .collect();
        let n = ops::log::commit_count(&self.commits);
        let picked = if self.log_anchor.is_some() {
            format!("  V:{} picked", self.picked_commits().len())
        } else {
            String::new()
        };
        let bisect = self
            .bisect
            .as_ref()
            .map(|b| format!("  {}", b.header()))
            .unwrap_or_default();
        let title = format!(
            " Log {n}{}{}{picked}{bisect} ",
            if self.log_more { "+" } else { "" },
            self.log_query.describe()
        );
        let block = pane_block(&title, focused);
        let list = List::new(items).block(block).highlight_style(highlight(focused));
        let mut state = ListState::default();
        if !self.commits.is_empty() {
            state.select(Some(self.log_cursor.min(self.commits.len() - 1)));
        }
        frame.render_stateful_widget(list, area, &mut state);
    }

    fn render_diff(&mut self, frame: &mut Frame, area: Rect) {
        let focused = self.focus == Pane::Diff;
        let block = pane_block(&format!(" {} ", self.diff.label()), focused);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        self.diff.render(frame, inner, focused);
    }

    fn render_footer(&self, frame: &mut Frame, area: Rect) {
        let line = if let Some(confirm) = &self.pending_confirm {
            let prompt = confirm.prompt();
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

    /// Forward an event into the body-modal's inner buffer and act on
    /// any `EditOutcome::Quit` it emits.
    ///
    /// `Quit { force: false }` means "saved or never dirty" — finalize
    /// (run `git commit -F` or the corresponding `gh` subcommand). On a
    /// pristine template the finalize sees an empty body and aborts
    /// gracefully, so opening the modal and immediately `:q`-ing is safe.
    /// `Quit { force: true }` means `:q!` / `ZQ` — discard and clean up.
    /// A terminal paste: the commit / PR body editor takes it whole; the
    /// stash message and the review search take its first line.
    fn paste(&mut self, event: &Event, text: &str) {
        if self.body_modal.is_some() {
            return self.handle_body_modal(event);
        }
        if let Some(ui) = self.error_ui.as_mut() {
            return ui.paste(text);
        }
        if let Some(ui) = self.review.as_mut() {
            return ui.paste(text);
        }
        if let Some((form, _)) = self.form.as_mut() {
            form.paste(text);
        }
    }

    fn handle_body_modal(&mut self, event: &Event) {
        let Some(modal) = self.body_modal.as_mut() else { return };
        let outcome = modal.buffer.handle_event(event);
        match outcome {
            EditOutcome::Continue => {}
            EditOutcome::Command(cmd) => {
                // Buffer didn't recognize this ex command; we don't have
                // splits or buffer-list semantics in the modal, so just
                // surface a tip instead of silently dropping.
                modal.buffer.set_status_info(&format!(
                    "{cmd}: not available here (use :wq to finish, :q! to abort)"
                ));
            }
            EditOutcome::QuitAndRun(_) => {
                // `:open` would punt to $EDITOR — but the whole
                // point of this modal is to keep editing in-app, so
                // reject it.
                modal.buffer.set_status_info(
                    ":open isn't supported in the inline modal - use :wq to finish",
                );
            }
            EditOutcome::Quit { force } => {
                let modal = self.body_modal.take().expect("modal must still be set");
                if force {
                    self.cancel_body_modal(modal);
                } else {
                    self.finalize_body_modal(modal);
                }
            }
        }
    }

    fn finalize_body_modal(&mut self, modal: BodyModal) {
        match modal.kind {
            BodyKind::Commit { msg_path } => self.finalize_commit(msg_path),
            BodyKind::Amend { msg_path } => {
                if self.take_message(&msg_path, "amend").is_some() {
                    self.dispatch(GitOp::Amend {
                        msg_file: Some(msg_path),
                    });
                    self.last_status_msg = Some("amending...".into());
                }
            }
            BodyKind::Reword { sha, msg_path } => {
                if self.take_message(&msg_path, "reword").is_some() {
                    self.dispatch(GitOp::Reword {
                        sha,
                        msg_file: msg_path,
                    });
                    self.last_status_msg = Some("rewording...".into());
                }
            }
            BodyKind::Pr(action) => self.finalize_pr_action(action),
            BodyKind::ShipCommit { msg_path, opened } => {
                self.finalize_ship_commit(msg_path, opened)
            }
            BodyKind::ShipPr {
                body_file,
                opened,
                base,
                head,
            } => self.finalize_ship_pr(body_file, opened, base, head),
            BodyKind::Inline {
                number,
                anchor,
                body_file,
                commit_id,
                opened,
            } => self.finalize_inline(number, anchor, body_file, commit_id, opened),
            BodyKind::ReviewSubmit {
                number,
                event,
                body_file,
                commit_id,
                opened,
            } => self.finalize_review_submit(number, event, body_file, commit_id, opened),
        }
    }

    fn cancel_body_modal(&mut self, modal: BodyModal) {
        match modal.kind {
            BodyKind::Commit { msg_path } => {
                let _ = std::fs::remove_file(&msg_path);
                self.last_status_msg = Some("commit aborted".into());
            }
            BodyKind::Amend { msg_path } | BodyKind::Reword { msg_path, .. } => {
                let _ = std::fs::remove_file(&msg_path);
                self.last_status_msg = Some("aborted".into());
            }
            BodyKind::Pr(action) => {
                let _ = std::fs::remove_file(&action.body_file);
                let label = match action.kind {
                    PrActionKind::Approve => format!("PR #{} approve", action.number),
                    PrActionKind::Comment => format!("PR #{} comment", action.number),
                    PrActionKind::Create => "PR create".to_string(),
                    PrActionKind::Reply => format!("PR #{} reply", action.number),
                };
                // A create returns to its review, which says so.
                self.review_note(format!("{label} aborted"));
            }
            BodyKind::ShipCommit { msg_path, .. } => {
                let _ = std::fs::remove_file(&msg_path);
                self.ship_aborted(ship::Step::Commit, "commit aborted - nothing committed");
            }
            BodyKind::ShipPr { body_file, .. } => {
                let _ = std::fs::remove_file(&body_file);
                self.ship_aborted(ship::Step::Pr, "PR aborted - nothing created");
            }
            BodyKind::Inline { body_file, .. } | BodyKind::ReviewSubmit { body_file, .. } => {
                let _ = std::fs::remove_file(&body_file);
                self.review_note("aborted".into());
            }
        }
    }

    fn render_body_modal(&mut self, frame: &mut Frame, full: Rect) {
        let Some(modal) = self.body_modal.as_mut() else { return };
        let area = centered(full, 80, 70);
        // An editor, not a picker: the terminal's own background, like
        // the Editor tab.
        kludge_tab_api::overlay::clear_plain(frame, area);
        let block = Block::default()
            .borders(Borders::ALL)
            .title(Span::styled(
                format!(" {} ", modal.title),
                Style::default().fg(Color::LightMagenta).bold(),
            ))
            .border_style(Style::default().fg(Color::LightMagenta));
        let inner = block.inner(area);
        frame.render_widget(block, area);

        let v = Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).split(inner);
        modal.buffer.render_with_focus(frame, v[0], true);
        let footer = Paragraph::new(Line::from(vec![
            Span::styled(":wq", Style::default().fg(Color::LightMagenta)),
            Span::styled(" save+finish | ", Style::default().fg(Color::DarkGray)),
            Span::styled("ZZ", Style::default().fg(Color::LightMagenta)),
            Span::styled(" same | ", Style::default().fg(Color::DarkGray)),
            Span::styled(":q!", Style::default().fg(Color::LightMagenta)),
            Span::styled(" abort | ", Style::default().fg(Color::DarkGray)),
            Span::styled("i", Style::default().fg(Color::LightMagenta)),
            Span::styled(" insert (vim modes)", Style::default().fg(Color::DarkGray)),
        ]));
        frame.render_widget(footer, v[1]);
    }

    fn render_dropdown(&self, frame: &mut Frame, full: Rect) {
        let area = centered(full, 60, 60);
        kludge_tab_api::overlay::clear(frame, area);
        let block = Block::default()
            .borders(Borders::ALL)
            .title(Span::styled(
                " select repo  (Esc cancels) ",
                Style::default().fg(Color::LightMagenta).bold(),
            ))
            .border_style(Style::default().fg(Color::LightMagenta));
        let inner = block.inner(area);
        frame.render_widget(block, area);

        let items: Vec<ListItem> = (0..self.repos.len())
            .map(|i| ListItem::new(self.repo_label(i)))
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
                } else if matches!(ui.mode, PrMode::Threads(_) | PrMode::ThreadsLoading(_)) {
                    // Threads is a sub-view of Detail; pop back instead
                    // of closing the whole popup so the user can still
                    // see the PR they were reviewing.
                    if let Some(detail) = ui.detail.as_ref() {
                        let n = detail.number;
                        ui.mode = PrMode::DetailLoading(n);
                        let _ = ui;
                        self.dispatch(GitOp::PrView(n));
                    } else {
                        ui.mode = PrMode::List;
                    }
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
        // Re-borrow because the Esc-Threads branch above may have
        // dropped the original.
        let Some(ui) = self.prs.as_mut() else { return };
        match ui.mode {
            PrMode::Loading | PrMode::DetailLoading(_) | PrMode::ThreadsLoading(_) => {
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
                KeyCode::Char('n') => self.pr_start_range(),
                KeyCode::Enter | KeyCode::Char('l') => self.pr_open_selected(),
                KeyCode::Char('o') => {
                    if let Some(n) = ui.list.get(ui.cursor).map(|p| p.number) {
                        self.open_pr_in_browser(n);
                    }
                }
                _ => {}
            },
            PrMode::Detail => match code {
                KeyCode::Char('h') | KeyCode::Backspace => self.pr_back_to_list(),
                KeyCode::Char('a') => self.pr_start_action(PrActionKind::Approve),
                KeyCode::Char('c') => self.pr_start_action(PrActionKind::Comment),
                KeyCode::Char('t') => {
                    // Open the review-threads sub-view.
                    let n = ui.detail.as_ref().map(|d| d.number);
                    if let Some(n) = n {
                        ui.mode = PrMode::ThreadsLoading(n);
                        let _ = ui;
                        self.dispatch(GitOp::PrReviewThreads(n));
                    }
                }
                KeyCode::Char('D') | KeyCode::Char('d') => {
                    // Show the PR's full diff in the main Diff pane.
                    // Close the popup so the user can scroll / fold it
                    // like any other diff (`za`, `zM`, `zR`, ⌃d, etc.).
                    if let Some(detail) = ui.detail.as_ref() {
                        let n = detail.number;
                        // Replace the diff pane content with a fresh
                        // "loading…" placeholder *before* dispatching
                        // — otherwise the old diff (if any) lingers
                        // while `gh pr diff` runs, which looks like the
                        // border / content is half-stale.
                        self.diff
                            .set(format!("PR #{n}"), "loading PR diff...");
                        self.dispatch(GitOp::LoadPrDiff(n));
                        self.last_status_msg =
                            Some(format!("PR #{n}: loading diff into Diff pane..."));
                        self.close_prs();
                        self.set_focus(Pane::Diff);
                    }
                }
                KeyCode::Char('o') => {
                    if let Some(n) = ui.detail.as_ref().map(|d| d.number) {
                        self.open_pr_in_browser(n);
                    }
                }
                _ => {}
            },
            PrMode::Threads(_) => match code {
                KeyCode::Char('h') | KeyCode::Backspace => {
                    let n = ui.detail.as_ref().map(|d| d.number);
                    if let Some(n) = n {
                        ui.mode = PrMode::DetailLoading(n);
                        let _ = ui;
                        self.dispatch(GitOp::PrView(n));
                    } else {
                        ui.mode = PrMode::List;
                    }
                }
                KeyCode::Char('j') | KeyCode::Down => {
                    if let PrMode::Threads(st) = &mut ui.mode {
                        if !st.threads.is_empty() {
                            st.cursor = (st.cursor + 1) % st.threads.len();
                        }
                    }
                }
                KeyCode::Char('k') | KeyCode::Up => {
                    if let PrMode::Threads(st) = &mut ui.mode {
                        if !st.threads.is_empty() {
                            st.cursor =
                                (st.cursor + st.threads.len() - 1) % st.threads.len();
                        }
                    }
                }
                KeyCode::Char('r') | KeyCode::Enter => self.pr_start_reply(),
                KeyCode::Char('x') => self.toggle_thread_resolved(),
                KeyCode::Char('o') => {
                    if let PrMode::Threads(st) = &ui.mode {
                        let n = st.number;
                        self.open_pr_in_browser(n);
                    }
                }
                _ => {}
            },
        }
    }

    fn handle_stash_key(&mut self, code: KeyCode) {
        let Some(ui) = self.stashes.as_mut() else { return };
        // Common navigation across all modes.
        match code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.close_stashes();
                return;
            }
            _ => {}
        }
        // Bail early on Loading; reborrow per arm so the `&mut ui`
        // doesn't conflict with the `&self` calls (dispatch /
        // stash_selected_idx / set_focus / close_stashes).
        if matches!(ui.mode, StashMode::Loading) {
            return;
        }
        // Lightweight in-place mutations stay scoped to this borrow.
        let list_len = ui.list.len();
        let selected_idx = ui.list.get(ui.cursor).map(|s| s.idx);
        let selected_msg = ui.list.get(ui.cursor).map(|s| s.message.clone());
        if self.stash_key(code, selected_idx, selected_msg) {
            return;
        }
        let Some(ui) = self.stashes.as_mut() else {
            return;
        };
        match code {
            KeyCode::Char('j') | KeyCode::Down => {
                if list_len > 0 {
                    ui.cursor = (ui.cursor + 1) % list_len;
                }
            }
            KeyCode::Char('k') | KeyCode::Up => {
                if list_len > 0 {
                    ui.cursor = (ui.cursor + list_len - 1) % list_len;
                }
            }
            KeyCode::Char('R') => {
                ui.mode = StashMode::Loading;
                self.dispatch(GitOp::StashList);
            }
            KeyCode::Enter | KeyCode::Char('l') | KeyCode::Char('D') => {
                if let Some(idx) = selected_idx {
                    self.diff
                        .set(format!("stash@{{{idx}}}"), "loading stash diff...");
                    self.dispatch(GitOp::StashShow(idx));
                    self.last_status_msg =
                        Some(format!("stash@{{{idx}}}: loading diff into Diff pane..."));
                    self.close_stashes();
                    self.set_focus(Pane::Diff);
                }
            }
            _ => {}
        }
    }

    fn handle_blame_key(&mut self, code: KeyCode) {
        let Some(ui) = self.blame.as_mut() else { return };
        match code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.close_blame();
            }
            _ if ui.loading => {} // ignore navigation while git blame is in flight
            KeyCode::Char('j') | KeyCode::Down => {
                if !ui.lines.is_empty() {
                    ui.cursor = (ui.cursor + 1).min(ui.lines.len() - 1);
                }
            }
            KeyCode::Char('k') | KeyCode::Up => {
                ui.cursor = ui.cursor.saturating_sub(1);
            }
            KeyCode::Char('g') | KeyCode::Home => {
                ui.cursor = 0;
                ui.scroll = 0;
            }
            KeyCode::Char('G') | KeyCode::End => {
                if !ui.lines.is_empty() {
                    ui.cursor = ui.lines.len() - 1;
                }
            }
            KeyCode::PageDown => {
                if !ui.lines.is_empty() {
                    ui.cursor = (ui.cursor + 10).min(ui.lines.len() - 1);
                }
            }
            KeyCode::PageUp => {
                ui.cursor = ui.cursor.saturating_sub(10);
            }
            _ => {}
        }
    }

    fn render_blame(&self, frame: &mut Frame, full: Rect) {
        let Some(ui) = self.blame.as_ref() else { return };
        let area = centered(full, 90, 80);
        kludge_tab_api::overlay::clear(frame, area);
        let title = if ui.loading {
            format!(" Blame | {} | loading... ", ui.file)
        } else {
            format!(
                " Blame | {} ({} lines) | j/k | gG | q close ",
                ui.file,
                ui.lines.len()
            )
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .title(title)
            .border_style(Style::default().fg(Color::LightCyan));
        let inner = block.inner(area);
        frame.render_widget(block, area);

        if ui.loading {
            let p = Paragraph::new(Span::styled(
                "running `git blame`...",
                Style::default().fg(Color::DarkGray),
            ));
            frame.render_widget(p, inner);
            return;
        }
        if ui.lines.is_empty() {
            let p = Paragraph::new(Span::styled(
                "(no blame output - file may be untracked or empty)",
                Style::default().fg(Color::DarkGray),
            ));
            frame.render_widget(p, inner);
            return;
        }

        // Each blame line is shaped like
        //   ^abcdef12 (Author Name 2026-05-14  42) source line text
        // Color the sha (yellow), the author / date metadata (green),
        // and leave the source text in default fg. Lines that don't
        // match the standard shape (e.g. uncommitted "Not Committed Yet")
        // render dim.
        let items: Vec<ListItem> = ui
            .lines
            .iter()
            .map(|raw| ListItem::new(blame_line_spans(raw)))
            .collect();

        let mut state = ListState::default();
        state.select(Some(ui.cursor.min(ui.lines.len().saturating_sub(1))));
        let list = List::new(items)
            .highlight_style(Style::default().bg(Color::Rgb(40, 40, 60)));
        frame.render_stateful_widget(list, inner, &mut state);
    }

    fn handle_resolve_key(&mut self, code: KeyCode) {
        // Snapshot what we need without holding a borrow across the
        // commit / close calls below.
        let (hunk_count, hunk_cursor) = {
            let Some(ui) = self.resolve.as_mut() else { return };
            ui.pending_msg = None;
            let hunk_count = ui
                .parts
                .iter()
                .filter(|p| matches!(p, ConflictPart::Hunk { .. }))
                .count();
            if hunk_count == 0 {
                return;
            }
            (hunk_count, ui.hunk_cursor.min(hunk_count - 1))
        };
        match code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.close_resolve();
            }
            KeyCode::Char('j') | KeyCode::Down | KeyCode::Char(']') => {
                if let Some(ui) = self.resolve.as_mut() {
                    ui.hunk_cursor = (hunk_cursor + 1) % hunk_count;
                }
            }
            KeyCode::Char('k') | KeyCode::Up | KeyCode::Char('[') => {
                if let Some(ui) = self.resolve.as_mut() {
                    ui.hunk_cursor = (hunk_cursor + hunk_count - 1) % hunk_count;
                }
            }
            KeyCode::Char('g') | KeyCode::Home => {
                if let Some(ui) = self.resolve.as_mut() {
                    ui.hunk_cursor = 0;
                    ui.scroll = 0;
                }
            }
            KeyCode::Char('G') | KeyCode::End => {
                if let Some(ui) = self.resolve.as_mut() {
                    ui.hunk_cursor = hunk_count - 1;
                }
            }
            KeyCode::Char('o') => {
                if let Some(ui) = self.resolve.as_mut() {
                    Self::set_hunk_choice(ui, hunk_cursor, ResolveChoice::Ours);
                    Self::advance_hunk(ui, hunk_count);
                }
            }
            KeyCode::Char('t') => {
                if let Some(ui) = self.resolve.as_mut() {
                    Self::set_hunk_choice(ui, hunk_cursor, ResolveChoice::Theirs);
                    Self::advance_hunk(ui, hunk_count);
                }
            }
            KeyCode::Char('b') => {
                if let Some(ui) = self.resolve.as_mut() {
                    Self::set_hunk_choice(ui, hunk_cursor, ResolveChoice::Both);
                    Self::advance_hunk(ui, hunk_count);
                }
            }
            KeyCode::Char('u') => {
                if let Some(ui) = self.resolve.as_mut() {
                    Self::set_hunk_choice(ui, hunk_cursor, ResolveChoice::Pending);
                }
            }
            KeyCode::Char('w') | KeyCode::Enter => {
                self.commit_resolve();
            }
            _ => {}
        }
    }

    fn set_hunk_choice(ui: &mut ResolveUi, idx: usize, choice: ResolveChoice) {
        let mut i = 0;
        for part in ui.parts.iter_mut() {
            if let ConflictPart::Hunk { choice: c, .. } = part {
                if i == idx {
                    *c = choice;
                    return;
                }
                i += 1;
            }
        }
    }

    fn advance_hunk(ui: &mut ResolveUi, total: usize) {
        if total == 0 {
            return;
        }
        // Move to the next pending hunk, wrapping. If everything is
        // decided, leave the cursor where it is so the user can press
        // `w` to commit.
        for step in 1..=total {
            let cand = (ui.hunk_cursor + step) % total;
            let mut i = 0;
            for part in &ui.parts {
                if let ConflictPart::Hunk { choice, .. } = part {
                    if i == cand && matches!(choice, ResolveChoice::Pending) {
                        ui.hunk_cursor = cand;
                        return;
                    }
                    i += 1;
                }
            }
        }
    }

    fn render_resolve(&self, frame: &mut Frame, full: Rect) {
        let Some(ui) = self.resolve.as_ref() else { return };
        let area = centered(full, 92, 86);
        kludge_tab_api::overlay::clear(frame, area);
        let hunk_count = ui
            .parts
            .iter()
            .filter(|p| matches!(p, ConflictPart::Hunk { .. }))
            .count();
        let decided = ui
            .parts
            .iter()
            .filter(|p| {
                matches!(
                    p,
                    ConflictPart::Hunk {
                        choice: ResolveChoice::Pending,
                        ..
                    }
                )
            })
            .count();
        let title = format!(
            " Resolve | {} | hunk {}/{} | {} pending | o/t/b | u undo | w write & stage | q close ",
            ui.file,
            (ui.hunk_cursor + 1).min(hunk_count.max(1)),
            hunk_count,
            decided,
        );
        let block = Block::default()
            .borders(Borders::ALL)
            .title(title)
            .border_style(Style::default().fg(Color::LightCyan));
        let inner = block.inner(area);
        frame.render_widget(block, area);

        // Vertical: header strip (toast / status) + the active hunk side-by-side.
        let v = Layout::vertical([Constraint::Length(2), Constraint::Fill(1)]).split(inner);
        let toast = match &ui.pending_msg {
            Some(m) => Span::styled(m.clone(), Style::default().fg(Color::LightYellow).bold()),
            None => Span::styled(
                "j/k or ]/[ next/prev hunk | o = ours, t = theirs, b = both | u undo | w write & stage",
                Style::default().fg(Color::DarkGray),
            ),
        };
        frame.render_widget(Paragraph::new(Line::from(toast)), v[0]);

        // Find the active hunk and render side-by-side ours / theirs.
        let mut i = 0;
        let active = ui.parts.iter().find_map(|p| match p {
            ConflictPart::Hunk { .. } => {
                if i == ui.hunk_cursor {
                    Some(p)
                } else {
                    i += 1;
                    None
                }
            }
            _ => None,
        });
        let h = Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(v[1]);
        if let Some(ConflictPart::Hunk {
            ours_label,
            theirs_label,
            ours,
            theirs,
            choice,
        }) = active
        {
            let ours_title = match choice {
                ResolveChoice::Ours => format!(" [x] ours ({ours_label}) "),
                ResolveChoice::Both => format!(" [x] ours (kept first) ({ours_label}) "),
                _ => format!(" ours ({ours_label}) "),
            };
            let theirs_title = match choice {
                ResolveChoice::Theirs => format!(" [x] theirs ({theirs_label}) "),
                ResolveChoice::Both => format!(" [x] theirs (kept second) ({theirs_label}) "),
                _ => format!(" theirs ({theirs_label}) "),
            };
            let ours_color = match choice {
                ResolveChoice::Ours | ResolveChoice::Both => Color::LightGreen,
                _ => Color::DarkGray,
            };
            let theirs_color = match choice {
                ResolveChoice::Theirs | ResolveChoice::Both => Color::LightGreen,
                _ => Color::DarkGray,
            };
            let ours_block = Block::default()
                .borders(Borders::ALL)
                .title(ours_title)
                .border_style(Style::default().fg(ours_color));
            let theirs_block = Block::default()
                .borders(Borders::ALL)
                .title(theirs_title)
                .border_style(Style::default().fg(theirs_color));
            let ours_inner = ours_block.inner(h[0]);
            let theirs_inner = theirs_block.inner(h[1]);
            frame.render_widget(ours_block, h[0]);
            frame.render_widget(theirs_block, h[1]);
            let ours_para = Paragraph::new(
                ours.iter()
                    .map(|l| Line::from(Span::styled(l.clone(), Style::default().fg(Color::Gray))))
                    .collect::<Vec<_>>(),
            )
            .wrap(Wrap { trim: false });
            let theirs_para = Paragraph::new(
                theirs
                    .iter()
                    .map(|l| Line::from(Span::styled(l.clone(), Style::default().fg(Color::Gray))))
                    .collect::<Vec<_>>(),
            )
            .wrap(Wrap { trim: false });
            frame.render_widget(ours_para, ours_inner);
            frame.render_widget(theirs_para, theirs_inner);
        } else {
            let p = Paragraph::new(Span::styled(
                "(no hunk selected)",
                Style::default().fg(Color::DarkGray),
            ));
            frame.render_widget(p, v[1]);
        }
    }

    fn handle_rebase_key(&mut self, code: KeyCode) {
        let (count, cursor, loading) = {
            let Some(ui) = self.rebase.as_mut() else { return };
            ui.last_error = None;
            (ui.rows.len(), ui.cursor.min(ui.rows.len().saturating_sub(1)), ui.loading)
        };
        match code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.close_rebase();
                return;
            }
            _ => {}
        }
        if loading {
            return;
        }
        if count == 0 {
            if code == KeyCode::Char('x') {
                let f = Form::new("exec (runs in the repo)", "add").field("command", "");
                self.open_form(f, FormPurpose::RebaseExec);
            }
            return;
        }
        match code {
            KeyCode::Char('j') | KeyCode::Down => {
                if let Some(ui) = self.rebase.as_mut() {
                    ui.cursor = (cursor + 1) % count;
                }
            }
            KeyCode::Char('k') | KeyCode::Up => {
                if let Some(ui) = self.rebase.as_mut() {
                    ui.cursor = (cursor + count - 1) % count;
                }
            }
            KeyCode::Char('g') | KeyCode::Home => {
                if let Some(ui) = self.rebase.as_mut() {
                    ui.cursor = 0;
                }
            }
            KeyCode::Char('G') | KeyCode::End => {
                if let Some(ui) = self.rebase.as_mut() {
                    ui.cursor = count - 1;
                }
            }
            // J/K: move the current row down/up. Swaps with the
            // neighbor. Same chord as Reddit / lazygit's reorder
            // shortcut.
            KeyCode::Char('J') => {
                if let Some(ui) = self.rebase.as_mut() {
                    if cursor + 1 < count {
                        ui.rows.swap(cursor, cursor + 1);
                        ui.cursor = cursor + 1;
                    }
                }
            }
            KeyCode::Char('K') => {
                if let Some(ui) = self.rebase.as_mut() {
                    if cursor > 0 {
                        ui.rows.swap(cursor, cursor - 1);
                        ui.cursor = cursor - 1;
                    }
                }
            }
            KeyCode::Char('p') => self.set_rebase_action(cursor, RebaseAction::Pick),
            KeyCode::Char('s') => self.set_rebase_action(cursor, RebaseAction::Squash),
            KeyCode::Char('f') => self.set_rebase_action(cursor, RebaseAction::Fixup),
            KeyCode::Char('d') => self.set_rebase_action(cursor, RebaseAction::Drop),
            KeyCode::Char('e') => self.set_rebase_action(cursor, RebaseAction::Edit),
            KeyCode::Char('x') => {
                let f = Form::new(
                    "exec after this row (runs in the repo; a failure stops the rebase)",
                    "add",
                )
                .field("command", "");
                self.open_form(f, FormPurpose::RebaseExec);
            }
            KeyCode::Enter => self.commit_rebase(),
            _ => {}
        }
    }

    fn set_rebase_action(&mut self, idx: usize, action: RebaseAction) {
        if let Some(ui) = self.rebase.as_mut() {
            // An exec row has no commit: `d` removes it, the rest ignore it.
            if ui
                .rows
                .get(idx)
                .is_some_and(|r| r.action == RebaseAction::Exec)
            {
                if action == RebaseAction::Drop {
                    ui.rows.remove(idx);
                    ui.cursor = idx.min(ui.rows.len().saturating_sub(1));
                }
                return;
            }
            if let Some(row) = ui.rows.get_mut(idx) {
                row.action = action;
            }
            // Auto-advance so a string of `s` / `p` keys flows down
            // the list.
            if idx + 1 < ui.rows.len() {
                ui.cursor = idx + 1;
            }
        }
    }

    fn render_rebase(&self, frame: &mut Frame, full: Rect) {
        let Some(ui) = self.rebase.as_ref() else { return };
        let area = centered(full, 88, 80);
        kludge_tab_api::overlay::clear(frame, area);
        let title = format!(
            " Rebase | base {} | {} | p/s/f/d/e | x exec | J/K reorder | Enter execute | q close ",
            ui.base_sha, ui.base_subject,
        );
        let block = Block::default()
            .borders(Borders::ALL)
            .title(title)
            .border_style(Style::default().fg(Color::LightCyan));
        let inner = block.inner(area);
        frame.render_widget(block, area);

        let v = Layout::vertical([Constraint::Length(2), Constraint::Fill(1)]).split(inner);
        let toast = match &ui.last_error {
            Some(e) => Span::styled(e.clone(), Style::default().fg(Color::LightRed).bold()),
            None if ui.loading => Span::styled(
                "loading commits...",
                Style::default().fg(Color::DarkGray),
            ),
            None => Span::styled(
                "p pick | s squash | f fixup | d drop | e edit | x exec line | J/K reorder | Enter execute | reword: r in Log",
                Style::default().fg(Color::DarkGray),
            ),
        };
        frame.render_widget(Paragraph::new(Line::from(toast)), v[0]);

        if ui.loading {
            return;
        }
        if ui.rows.is_empty() {
            let p = Paragraph::new(Span::styled(
                "no commits ahead of the selected base - q to close",
                Style::default().fg(Color::DarkGray),
            ));
            frame.render_widget(p, v[1]);
            return;
        }

        let items: Vec<ListItem> = ui
            .rows
            .iter()
            .map(|row| {
                let action_style = Style::default().fg(row.action.color()).bold();
                let strike = matches!(row.action, RebaseAction::Drop);
                let subject_style = if strike {
                    Style::default()
                        .fg(Color::DarkGray)
                        .add_modifier(Modifier::CROSSED_OUT)
                } else {
                    Style::default().fg(Color::Gray)
                };
                let sha = if row.action == RebaseAction::Exec {
                    String::new()
                } else {
                    format!("{} ", row.sha_short)
                };
                ListItem::new(Line::from(vec![
                    Span::styled(row.action.label(), action_style),
                    Span::styled(sha, Style::default().fg(Color::LightYellow)),
                    Span::styled(row.subject.clone(), subject_style),
                ]))
            })
            .collect();
        let mut state = ListState::default();
        state.select(Some(ui.cursor.min(ui.rows.len().saturating_sub(1))));
        let list = List::new(items)
            .highlight_style(Style::default().bg(Color::Rgb(40, 40, 60)));
        frame.render_stateful_widget(list, v[1], &mut state);
    }

    fn render_stashes(&self, frame: &mut Frame, full: Rect) {
        let Some(ui) = self.stashes.as_ref() else { return };
        let area = centered(full, 70, 70);
        kludge_tab_api::overlay::clear(frame, area);
        let title = match &ui.mode {
            StashMode::Loading => " Stashes | loading... ".to_string(),
            StashMode::List => format!(
                " Stashes ({}) | j/k | Enter diff | n new | a apply | p pop | d drop | r rename | R refresh | q close ",
                ui.list.len()
            ),
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .title(title)
            .border_style(Style::default().fg(Color::LightCyan));
        let inner = block.inner(area);
        frame.render_widget(block, area);

        match &ui.mode {
            StashMode::Loading => {
                let p = Paragraph::new(Span::styled(
                    "fetching stash list...",
                    Style::default().fg(Color::DarkGray),
                ));
                frame.render_widget(p, inner);
            }
            StashMode::List => {
                if ui.list.is_empty() {
                    let p = Paragraph::new(Span::styled(
                        "no stashes - press `n` to create one from current changes",
                        Style::default().fg(Color::DarkGray),
                    ));
                    frame.render_widget(p, inner);
                    return;
                }
                let items: Vec<ListItem> = ui
                    .list
                    .iter()
                    .enumerate()
                    .map(|(i, s)| {
                        let active = i == ui.cursor;
                        let style = if active {
                            Style::default().fg(Color::Black).bg(Color::LightCyan).bold()
                        } else {
                            Style::default().fg(Color::Gray)
                        };
                        let line = Line::from(vec![
                            Span::styled(
                                format!(" stash@{{{}}} ", s.idx),
                                Style::default().fg(Color::LightYellow),
                            ),
                            Span::styled(format!("on {} ", s.branch), Style::default().fg(Color::LightGreen)),
                            Span::styled(s.message.clone(), style),
                        ]);
                        ListItem::new(line)
                    })
                    .collect();
                let mut state = ListState::default();
                state.select(Some(ui.cursor.min(ui.list.len().saturating_sub(1))));
                let list = List::new(items)
                    .highlight_style(Style::default().bg(Color::Rgb(40, 40, 60)));
                frame.render_stateful_widget(list, inner, &mut state);
            }
        }
    }

    fn render_prs(&self, frame: &mut Frame, full: Rect) {
        let Some(ui) = self.prs.as_ref() else { return };
        let area = centered(full, 80, 80);
        kludge_tab_api::overlay::clear(frame, area);
        let title = match &ui.mode {
            PrMode::Loading => " PRs | loading... ".to_string(),
            PrMode::List => format!(" PRs | {} open ", ui.list.len()),
            PrMode::DetailLoading(n) => format!(" PR #{n} | loading... "),
            PrMode::Detail => match ui.detail.as_ref() {
                Some(d) => format!(" PR #{} | {} ", d.number, d.title),
                None => " PR ".to_string(),
            },
            PrMode::ThreadsLoading(n) => format!(" PR #{n} | threads | loading... "),
            PrMode::Threads(st) => format!(
                " PR #{} | {} review thread{} ",
                st.number,
                st.threads.len(),
                if st.threads.len() == 1 { "" } else { "s" }
            ),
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

        let footer_text = match &ui.mode {
            PrMode::Loading | PrMode::DetailLoading(_) | PrMode::ThreadsLoading(_) => {
                "Esc closes"
            }
            PrMode::List => {
                "j/k select | Enter open | n new (gh pr create) | o browser | R refresh | q/Esc close"
            }
            PrMode::Detail => {
                "a approve | c comment | t threads | D view diff | o browser | h/Esc back"
            }
            PrMode::Threads(_) => {
                "j/k thread | r reply | x resolve | o browser | h/Esc back | q close"
            }
        };
        let v = Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).split(inner);
        match &ui.mode {
            PrMode::Loading => {
                let p = Paragraph::new("running `gh pr list`...")
                    .style(Style::default().fg(Color::DarkGray));
                frame.render_widget(p, v[0]);
            }
            PrMode::DetailLoading(n) => {
                let p = Paragraph::new(format!("running `gh pr view {n}`..."))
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
                        "#{} | {} | @{} | {}\n",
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
            PrMode::ThreadsLoading(n) => {
                let p = Paragraph::new(format!(
                    "fetching review comments for #{n}..."
                ))
                .style(Style::default().fg(Color::DarkGray));
                frame.render_widget(p, v[0]);
            }
            PrMode::Threads(st) => {
                if st.threads.is_empty() {
                    let p = Paragraph::new(
                        "no review comments yet - `c` to leave a top-level comment instead",
                    )
                    .style(Style::default().fg(Color::DarkGray));
                    frame.render_widget(p, v[0]);
                } else {
                    // Two-column layout: thread index (left) + selected
                    // thread chain (right).
                    let h = Layout::horizontal([
                        Constraint::Percentage(36),
                        Constraint::Percentage(64),
                    ])
                    .split(v[0]);
                    let items: Vec<ListItem> = st
                        .threads
                        .iter()
                        .map(|t| {
                            let pos = t
                                .position
                                .map(|p| format!(":{p}"))
                                .unwrap_or_else(|| " (outdated)".into());
                            let author = t
                                .chain
                                .first()
                                .map(|c| c.user.login.clone())
                                .unwrap_or_default();
                            let replies = t.chain.len().saturating_sub(1);
                            let suffix = if replies > 0 {
                                format!("  +{replies}")
                            } else {
                                String::new()
                            };
                            let (path_st, tail) = if t.resolved {
                                (
                                    Style::default()
                                        .fg(Color::DarkGray)
                                        .add_modifier(Modifier::DIM),
                                    " [resolved]",
                                )
                            } else {
                                (Style::default().fg(Color::LightCyan), "")
                            };
                            ListItem::new(Line::from(vec![
                                Span::styled(format!("{}{pos}", t.path), path_st),
                                Span::styled(
                                    format!(" @{author}{suffix}{tail}"),
                                    Style::default().fg(Color::DarkGray),
                                ),
                            ]))
                        })
                        .collect();
                    let mut state = ListState::default();
                    state.select(Some(st.cursor.min(st.threads.len() - 1)));
                    let list = List::new(items)
                        .highlight_style(Style::default().bg(Color::Rgb(40, 40, 60)));
                    frame.render_stateful_widget(list, h[0], &mut state);

                    // Right pane: the chain for the selected thread.
                    if let Some(thread) = st.threads.get(st.cursor) {
                        let mut lines: Vec<Line<'static>> = Vec::new();
                        if !thread.diff_hunk_excerpt.is_empty() {
                            for hl in thread.diff_hunk_excerpt.lines() {
                                lines.push(Line::from(Span::styled(
                                    hl.to_string(),
                                    Style::default().fg(Color::DarkGray),
                                )));
                            }
                            lines.push(Line::raw(""));
                        }
                        for (i, c) in thread.chain.iter().enumerate() {
                            let header = if i == 0 {
                                format!("@{} | {}", c.user.login, c.created_at)
                            } else {
                                format!("  -> @{} | {}", c.user.login, c.created_at)
                            };
                            lines.push(Line::from(Span::styled(
                                header,
                                Style::default().fg(Color::LightYellow).bold(),
                            )));
                            for bl in c.body.lines() {
                                lines.push(Line::from(Span::styled(
                                    bl.to_string(),
                                    Style::default().fg(Color::Gray),
                                )));
                            }
                            lines.push(Line::raw(""));
                        }
                        let p = Paragraph::new(lines).wrap(Wrap { trim: false });
                        frame.render_widget(p, h[1]);
                    }
                }
            }
        }
        let footer = Paragraph::new(footer_text).style(Style::default().fg(Color::DarkGray));
        frame.render_widget(footer, v[1]);
    }
}

/// The ship pipeline and the PR review writes.
impl GitTab {
    /// Open the pipeline over `files` (repo-relative; empty = modified),
    /// reopening the current one unless it finished. `run` starts it
    /// (`a`) at once.
    fn open_ship(&mut self, files: Vec<String>, through: kludge_tab_api::ShipThrough, run: bool) {
        let Some(repo) = self.current_repo().map(|r| r.path.clone()) else {
            self.last_status_msg = Some("ship: no repo selected".into());
            return;
        };
        let reuse = self.ship.as_ref().is_some_and(|p| {
            !p.finished() && p.repo == repo && p.files == files && p.through == through
        });
        if !reuse {
            self.ship_token += 1;
            let token = self.ship_token;
            self.ship = Some(ship::Pipeline::new(token, repo, files, through));
            self.dispatch(GitOp::ShipCommands { token });
        }
        self.ship_open = true;
        if run && let Some(p) = self.ship.as_mut() {
            p.auto = true;
            self.ship_next();
        }
    }

    /// The pipeline view's keys.
    fn handle_ship_key(&mut self, key: &KeyEvent) {
        let Some(p) = self.ship.as_mut() else {
            self.ship_open = false;
            return;
        };
        for cmd in p.handle_key(key) {
            match cmd {
                ship::Cmd::Close => {
                    self.ship_open = false;
                    if !self.ship.as_ref().is_some_and(|p| p.busy()) {
                        self.dispatch(GitOp::Refresh);
                    }
                }
                ship::Cmd::Next => self.ship_next(),
                ship::Cmd::Answer(yes) => self.ship_answer(yes),
                ship::Cmd::Fix(step) => {
                    if let Some(p) = self.ship.as_ref() {
                        self.pending_action =
                            Some(TabAction::RunChatCommand(ship::fix_prompt(p, step)));
                        self.ship_note(format!("{} output handed to the agent", step.label()));
                    }
                }
                ship::Cmd::Copy(text) => {
                    let msg = match (self.clipboard)(&text) {
                        Ok(()) => format!("copied: {}", text.lines().next().unwrap_or("")),
                        Err(e) => e,
                    };
                    self.last_copied = Some(text);
                    self.ship_note(msg);
                }
            }
        }
    }

    fn ship_note(&mut self, msg: String) {
        match self.ship.as_mut() {
            Some(p) => p.message = Some(msg),
            None => self.last_status_msg = Some(msg),
        }
    }

    /// Run the next step, unless one runs, a stop waits or the commands
    /// are still resolving (then it starts when they land).
    fn ship_next(&mut self) {
        let Some(p) = self.ship.as_mut() else { return };
        if p.busy() || p.stop.is_some() || self.body_modal.is_some() {
            return;
        }
        if p.commands.is_none() {
            p.start_when_ready = true;
            p.message = Some("resolving the project's commands...".into());
            return;
        }
        match p.next_step() {
            Some(step) => self.ship_run(step),
            None => {
                p.auto = false;
                p.message = Some(match p.failed() {
                    Some(s) => format!(
                        "{} failed - r re-runs it, f hands it to the agent",
                        s.label()
                    ),
                    None if p.finished() => "pipeline done".into(),
                    None => "a step is running".into(),
                });
            }
        }
    }

    fn ship_run(&mut self, step: ship::Step) {
        use ship::Step;
        let Some(p) = self.ship.as_mut() else { return };
        let token = p.token;
        match step {
            Step::Tests | Step::Format | Step::PreCommit => {
                let argv = p
                    .commands
                    .as_ref()
                    .map(|c| c.argv(step).to_vec())
                    .unwrap_or_default();
                let Some((program, args)) = argv.split_first() else {
                    p.skip(step, "no command for this repo");
                    return self.ship_continue();
                };
                let (program, args) = (program.clone(), args.to_vec());
                p.start(step);
                self.dispatch(GitOp::ShipRun {
                    token,
                    step,
                    program,
                    args,
                });
            }
            Step::Stage | Step::Commit | Step::Push | Step::Pr => {
                p.preparing = Some(step);
                let files = p.files.clone();
                self.dispatch(GitOp::ShipPrepare { token, step, files });
            }
        }
    }

    /// After a step went well: keep going under `a`.
    fn ship_continue(&mut self) {
        if self.ship.as_ref().is_some_and(|p| p.auto) {
            self.ship_next();
        }
    }

    fn merge_ship_commands(&mut self, token: u64, commands: ship::Commands) {
        let Some(p) = self.ship.as_mut().filter(|p| p.token == token) else {
            return;
        };
        p.commands = Some(commands);
        if std::mem::take(&mut p.start_when_ready) {
            p.message = None;
            self.ship_next();
        }
    }

    fn merge_ship_prepared(
        &mut self,
        token: u64,
        step: ship::Step,
        result: Result<ship::Prepared, String>,
    ) {
        let Some(p) = self.ship.as_mut().filter(|p| p.token == token) else {
            return;
        };
        p.preparing = None;
        match result {
            Err(e) => {
                p.fail_with(step, &e);
                p.message = Some(e);
            }
            Ok(ship::Prepared::Stage { listing }) => {
                p.set_output(step, &listing);
                p.stop = Some(ship::Stop::Stage { listing });
            }
            Ok(ship::Prepared::Push {
                remote,
                branch,
                set_upstream,
            }) => {
                let argv = ship::push_argv(&remote, &branch, set_upstream);
                p.set_output(step, &format!("y runs: git {}", argv.join(" ")));
                p.stop = Some(ship::Stop::Push {
                    remote,
                    branch,
                    set_upstream,
                });
            }
            Ok(ship::Prepared::Commit { branch, prompt }) => self.open_ship_commit(&branch, prompt),
            Ok(ship::Prepared::Pr { base, head, prompt }) => self.open_ship_pr(base, head, prompt),
        }
    }

    fn merge_ship_done(&mut self, token: u64, step: ship::Step, result: Result<String, String>) {
        let Some(p) = self.ship.as_mut().filter(|p| p.token == token) else {
            return;
        };
        let ok = result.is_ok();
        p.finish(step, ok);
        match (&result, step) {
            (Ok(out), ship::Step::Pr) => {
                let url = ops::pr::created_url(out);
                p.message = Some(format!("PR created: {url} (y copies it)"));
                p.pr_url = Some(url);
            }
            (Err(e), _) => {
                p.push_output(step, e.clone());
                p.message = Some(format!("{} failed: {e}", step.label()));
            }
            _ => {}
        }
        // Refresh the panes after the steps nothing writes the index right
        // behind (a refresh's `git status` takes `index.lock`
        // opportunistically; leaving the view refreshes too).
        if ok && matches!(step, ship::Step::Commit | ship::Step::Push) {
            self.dispatch(GitOp::Refresh);
        }
        if ok {
            self.ship_continue();
        }
    }

    /// A y/N stop answered.
    fn ship_answer(&mut self, yes: bool) {
        let Some(p) = self.ship.as_mut() else { return };
        let Some(stop) = p.stop.take() else { return };
        let token = p.token;
        if !yes {
            p.auto = false;
            let step = match stop {
                ship::Stop::Stage { .. } => "stage",
                ship::Stop::Push { .. } => "push",
            };
            p.message = Some(format!("stopped at {step} - Enter asks again, s skips it"));
            return;
        }
        let (step, args) = match stop {
            ship::Stop::Stage { .. } => (ship::Step::Stage, ship::stage_argv(&p.files)),
            ship::Stop::Push {
                remote,
                branch,
                set_upstream,
            } => (
                ship::Step::Push,
                ship::push_argv(&remote, &branch, set_upstream),
            ),
        };
        p.start(step);
        self.dispatch(GitOp::ShipRun {
            token,
            step,
            program: "git".into(),
            args,
        });
    }

    /// A commit / PR stop was abandoned (`:q`, `:q!`, an empty text).
    fn ship_aborted(&mut self, step: ship::Step, msg: &str) {
        if let Some(p) = self.ship.as_mut() {
            p.auto = false;
            p.push_output(step, msg.to_string());
            p.message = Some(format!("{msg} - Enter opens the editor again"));
        } else {
            self.last_status_msg = Some(msg.to_string());
        }
    }

    /// The agent that drafts ship text: `[coder.ship] draft_agent`, else
    /// the default agent; none configured, none.
    fn ship_draft_agent(&self) -> Option<kludge_config::AgentConfig> {
        let cfg = &self.config;
        cfg.coder
            .ship
            .draft_agent
            .as_deref()
            .and_then(|n| cfg.agent(n))
            .or_else(|| cfg.default_agent().and_then(|n| cfg.agent(&n)))
            .cloned()
    }

    /// Stream the agent's draft into the open editor between `preamble`
    /// and `suffix`. No agent: the editor stays as it is.
    fn spawn_ship_draft(
        &mut self,
        system: &'static str,
        prompt: String,
        preamble: String,
        suffix: String,
    ) {
        let Some(cfg) = self.ship_draft_agent() else {
            if let Some(m) = self.body_modal.as_mut() {
                m.buffer
                    .set_status_info("no agent configured - write it yourself");
            }
            return;
        };
        if let Some(m) = self.body_modal.as_mut() {
            m.buffer
                .set_status_info(&format!("drafting via {}...", cfg.name));
        }
        let (tx, rx) = mpsc::channel();
        self.body_draft_rx = Some(rx);
        self.body_draft_accum.clear();
        self.body_draft_preamble = preamble;
        self.body_draft_suffix = suffix;
        let ctx = self.ctx.clone();
        self.spawn_git(async move {
            if let Err(e) = try_primary_agent(&cfg, system, &prompt, &tx, &ctx).await {
                let _ = tx.send(DraftMsg::Error(e));
            }
        });
    }

    fn open_ship_commit(&mut self, branch: &str, prompt: String) {
        let Some(repo) = self.current_repo().map(|r| r.path.clone()) else {
            return;
        };
        let msg_path = repo.join(".git").join("KLUDGE_SHIP_COMMIT_MSG");
        match Opened::write(&msg_path, String::new()) {
            Ok(opened) => {
                self.open_body_modal(
                    msg_path.clone(),
                    format!("ship | commit | {branch}"),
                    BodyKind::ShipCommit { msg_path, opened },
                );
                self.spawn_ship_draft(COMMIT_SYSTEM_PROMPT, prompt, String::new(), String::new());
            }
            Err(e) => {
                if let Some(p) = self.ship.as_mut() {
                    p.fail_with(ship::Step::Commit, &e);
                }
            }
        }
    }

    fn open_ship_pr(&mut self, base: String, head: String, prompt: String) {
        let Some(repo) = self.current_repo().map(|r| r.path.clone()) else {
            return;
        };
        let testing = self
            .ship
            .as_ref()
            .map(|p| p.testing_section())
            .unwrap_or_default();
        let preamble = pr_create_template(&head, &base);
        let suffix = format!(
            "

{testing}"
        );
        let body_file = repo.join(".git").join("KLUDGE_SHIP_PR.md");
        match Opened::write(&body_file, format!("{preamble}{suffix}")) {
            Ok(opened) => {
                self.open_body_modal(
                    body_file.clone(),
                    format!("ship | PR | {head} -> {base}"),
                    BodyKind::ShipPr {
                        body_file,
                        opened,
                        base,
                        head,
                    },
                );
                self.spawn_ship_draft(PR_CREATE_SYSTEM_PROMPT, prompt, preamble, suffix);
            }
            Err(e) => {
                if let Some(p) = self.ship.as_mut() {
                    p.fail_with(ship::Step::Pr, &e);
                }
            }
        }
    }

    fn finalize_ship_commit(&mut self, msg_path: PathBuf, opened: Opened) {
        if !opened.written(&msg_path) {
            let _ = std::fs::remove_file(&msg_path);
            return self.ship_aborted(ship::Step::Commit, "commit aborted - nothing committed");
        }
        let raw = std::fs::read_to_string(&msg_path).unwrap_or_default();
        let body: String = raw
            .lines()
            .filter(|l| !l.trim_start().starts_with('#'))
            .collect::<Vec<_>>()
            .join(
                "
",
            );
        if body.trim().is_empty() {
            let _ = std::fs::remove_file(&msg_path);
            return self.ship_aborted(ship::Step::Commit, "commit aborted (empty message)");
        }
        if let Err(e) = std::fs::write(
            &msg_path,
            body.trim().to_string()
                + "
",
        ) {
            return self.ship_aborted(ship::Step::Commit, &format!("rewrite message: {e}"));
        }
        let Some(p) = self.ship.as_mut() else { return };
        let token = p.token;
        p.start(ship::Step::Commit);
        self.dispatch(GitOp::ShipRun {
            token,
            step: ship::Step::Commit,
            program: "git".into(),
            args: vec!["commit".into(), "-F".into(), msg_path.display().to_string()],
        });
    }

    fn finalize_ship_pr(&mut self, body_file: PathBuf, opened: Opened, base: String, head: String) {
        if !opened.written(&body_file) {
            let _ = std::fs::remove_file(&body_file);
            return self.ship_aborted(ship::Step::Pr, "PR aborted - nothing created");
        }
        let raw = std::fs::read_to_string(&body_file).unwrap_or_default();
        // The meta lines retarget it, as in the PR popup's create.
        let (b, h) = parse_pr_create_meta(&raw);
        let (base, head) = (b.unwrap_or(base), h.unwrap_or(head));
        let (title, body) = match ship::parse_pr_text(&raw) {
            Ok(t) => t,
            Err(e) => {
                let _ = std::fs::remove_file(&body_file);
                return self.ship_aborted(ship::Step::Pr, &e);
            }
        };
        if let Err(e) = std::fs::write(&body_file, &body) {
            return self.ship_aborted(ship::Step::Pr, &format!("rewrite body: {e}"));
        }
        let gh = self.gh_program;
        let Some(p) = self.ship.as_mut() else { return };
        let token = p.token;
        p.start(ship::Step::Pr);
        self.dispatch(GitOp::ShipRun {
            token,
            step: ship::Step::Pr,
            program: gh.into(),
            args: ops::pr::create_argv(&title, &body_file, &head, &base),
        });
    }

    /// A message for the review view's status line, else the tab's.
    fn review_note(&mut self, msg: String) {
        match self.review.as_mut() {
            Some(ui) => ui.message = Some(msg),
            None => self.last_status_msg = Some(msg),
        }
    }

    /// Mirror the open PR review's drafts into the per-PR store.
    fn sync_review_drafts(&mut self) {
        if let Some(ui) = self.review.as_ref()
            && let Some(n) = ui.pr().map(|p| p.number)
        {
            if ui.drafts.is_empty() {
                self.pr_drafts.remove(&n);
            } else {
                self.pr_drafts.insert(n, ui.drafts.clone());
            }
        }
    }

    /// `c` / `s` in a PR review: the comment editor on `anchor`.
    fn start_inline_comment(
        &mut self,
        repo: &std::path::Path,
        anchor: Anchor,
        suggestion: Option<Vec<String>>,
    ) {
        let Some(ui) = self.review.as_ref() else {
            return;
        };
        let (Some(number), Some(commit_id)) = (ui.pr().map(|p| p.number), ui.head_sha()) else {
            return;
        };
        let template = review::comments::comment_template(number, &anchor, suggestion.as_deref());
        let body_file = repo
            .join(".git")
            .join(format!("KLUDGE_PR_{number}_INLINE.md"));
        match Opened::write(&body_file, template) {
            Ok(opened) => {
                let what = if suggestion.is_some() {
                    "suggestion"
                } else {
                    "comment"
                };
                self.open_body_modal(
                    body_file.clone(),
                    format!("PR #{number} | {what} | {}", anchor.label()),
                    BodyKind::Inline {
                        number,
                        anchor,
                        body_file,
                        commit_id,
                        opened,
                    },
                );
            }
            Err(e) => self.review_note(e),
        }
    }

    fn finalize_inline(
        &mut self,
        number: u64,
        anchor: Anchor,
        body_file: PathBuf,
        commit_id: String,
        opened: Opened,
    ) {
        let written = opened.written(&body_file);
        let raw = std::fs::read_to_string(&body_file).unwrap_or_default();
        let _ = std::fs::remove_file(&body_file);
        let parsed = written
            .then(|| review::comments::parse_comment(&raw))
            .flatten();
        let Some((body, now)) = parsed else {
            return self.review_note("comment aborted (empty)".into());
        };
        if now {
            let args = ops::pr::comment_argv(number, &anchor, &body, &commit_id);
            self.dispatch(GitOp::Gh {
                program: self.gh_program,
                args,
                then: GhThen::Posted(format!("PR #{number}: commented on {}", anchor.label())),
            });
            return self.review_note(format!("posting the comment on {}...", anchor.label()));
        }
        let label = anchor.label();
        if let Some(ui) = self.review.as_mut() {
            ui.add_draft(DraftComment { anchor, body });
            let n = ui.drafts.len();
            ui.message = Some(format!(
                "draft on {label} ({n} pending) - A / R / C submits them as one review"
            ));
        }
        self.sync_review_drafts();
    }

    /// `A` / `R` / `C` in a PR review: the review body editor.
    fn start_review_submit(&mut self, repo: &std::path::Path, event: ReviewEvent) {
        let Some(ui) = self.review.as_ref() else {
            return;
        };
        let (Some(number), Some(commit_id)) = (ui.pr().map(|p| p.number), ui.head_sha()) else {
            return;
        };
        let drafts = ui.drafts.len();
        let template = review::comments::review_template(number, event, drafts);
        let body_file = repo
            .join(".git")
            .join(format!("KLUDGE_PR_{number}_REVIEW.md"));
        match Opened::write(&body_file, template) {
            Ok(opened) => self.open_body_modal(
                body_file.clone(),
                format!("PR #{number} | {}", event.label()),
                BodyKind::ReviewSubmit {
                    number,
                    event,
                    body_file,
                    commit_id,
                    opened,
                },
            ),
            Err(e) => self.review_note(e),
        }
    }

    fn finalize_review_submit(
        &mut self,
        number: u64,
        event: ReviewEvent,
        body_file: PathBuf,
        commit_id: String,
        opened: Opened,
    ) {
        if !opened.written(&body_file) {
            let _ = std::fs::remove_file(&body_file);
            return self.review_note(format!("{} aborted - nothing sent", event.label()));
        }
        let raw = std::fs::read_to_string(&body_file).unwrap_or_default();
        let body = review::comments::strip_html_comments(&raw);
        let drafts = self.pr_drafts.get(&number).cloned().unwrap_or_default();
        let msg = format!("PR #{number}: {} sent", event.label());
        let args = if drafts.is_empty() {
            if let Err(e) = std::fs::write(&body_file, &body) {
                return self.review_note(format!("rewrite body: {e}"));
            }
            ops::pr::review_argv(number, event, &body_file)
        } else {
            let payload = ops::pr::review_payload(&commit_id, event, &body, &drafts);
            let input = body_file.with_extension("json");
            let _ = std::fs::remove_file(&body_file);
            if let Err(e) = std::fs::write(&input, payload.to_string()) {
                return self.review_note(format!("write {}: {e}", input.display()));
            }
            ops::pr::submit_argv(number, &input)
        };
        let n = drafts.len();
        self.dispatch(GitOp::Gh {
            program: self.gh_program,
            args,
            then: GhThen::ReviewSubmitted { number, msg },
        });
        self.review_note(format!(
            "sending the review ({}{n} comment(s))...",
            event.label().to_string() + ", "
        ));
    }

    /// `o`: `gh pr view <n> --web` on the worker.
    fn open_pr_in_browser(&mut self, number: u64) {
        self.dispatch(GitOp::Gh {
            program: self.gh_program,
            args: ops::pr::browse_argv(number),
            then: GhThen::Browser { number },
        });
        self.last_status_msg = Some(format!("PR #{number}: opening in the browser..."));
    }

    /// `x` in the PR popup's threads: resolve / unresolve the selection.
    fn toggle_thread_resolved(&mut self) {
        let Some(PrMode::Threads(st)) = self.prs.as_ref().map(|u| &u.mode) else {
            return;
        };
        let number = st.number;
        let Some(t) = st.threads.get(st.cursor) else {
            return;
        };
        let Some(id) = t.thread_id.clone() else {
            self.last_status_msg =
                Some("thread id unknown (the GraphQL listing failed) - can't resolve".into());
            return;
        };
        let resolve = !t.resolved;
        self.dispatch(GitOp::Gh {
            program: self.gh_program,
            args: ops::pr::resolve_argv(&id, resolve),
            then: GhThen::ThreadToggled { number },
        });
        self.last_status_msg = Some(if resolve {
            "resolving the thread...".into()
        } else {
            "unresolving the thread...".into()
        });
    }

    /// A `GitOp::Gh` answered.
    fn merge_gh(&mut self, then: GhThen, result: Result<String, String>) {
        match (then, result) {
            (_, Err(e)) => self.review_note(e),
            (GhThen::Posted(msg), Ok(_)) => self.review_note(msg),
            (GhThen::ReviewSubmitted { number, msg }, Ok(_)) => {
                self.pr_drafts.remove(&number);
                if let Some(ui) = self.review.as_mut()
                    && ui.pr().is_some_and(|p| p.number == number)
                {
                    ui.set_drafts(Vec::new());
                }
                self.review_note(msg);
            }
            (GhThen::ThreadToggled { number }, Ok(_)) => {
                self.last_status_msg = Some("thread updated".into());
                if let Some(ui) = self.prs.as_mut() {
                    ui.mode = PrMode::ThreadsLoading(number);
                }
                self.dispatch(GitOp::PrReviewThreads(number));
            }
            (GhThen::Browser { number }, Ok(_)) => {
                self.last_status_msg = Some(format!("PR #{number}: opened in the browser"));
            }
            (GhThen::Wrote { msg, prs }, Ok(_)) => {
                self.last_status_msg = Some(msg);
                if prs && let Some(repo) = self.current_repo().cloned() {
                    self.refresh_pr_pane(&repo, true);
                }
                self.dispatch(GitOp::Refresh);
            }
        }
    }
}

/// Group a flat list of `PrReviewComment`s (as returned by
/// `gh api .../pulls/<n>/comments`) into per-thread chains. A thread
/// is the top-level comment + every reply transitively chained via
/// `in_reply_to`. Order:
/// - threads are sorted by the `created_at` of the parent comment,
///   oldest first (matches GitHub's UI default)
/// - within a thread, replies are appended in creation order
fn group_review_threads(comments: Vec<crate::git::cmd::PrReviewComment>) -> Vec<PrThread> {
    use std::collections::HashMap;
    let mut by_id: HashMap<u64, crate::git::cmd::PrReviewComment> = HashMap::new();
    let mut top_ids: Vec<u64> = Vec::new();
    let mut replies_for: HashMap<u64, Vec<u64>> = HashMap::new();
    for c in comments {
        let id = c.id;
        match c.in_reply_to {
            Some(parent) => {
                replies_for.entry(parent).or_default().push(id);
            }
            None => top_ids.push(id),
        }
        by_id.insert(id, c);
    }
    let mut threads: Vec<PrThread> = top_ids
        .into_iter()
        .filter_map(|id| {
            let parent = by_id.get(&id)?.clone();
            let mut chain = vec![parent.clone()];
            // BFS through replies — GitHub's data is flat, not nested,
            // but we want a deterministic linear chain ordered by
            // creation time.
            let mut stack = vec![id];
            let mut seen: Vec<u64> = Vec::new();
            while let Some(current) = stack.pop() {
                if let Some(children) = replies_for.get(&current) {
                    for child_id in children {
                        if seen.contains(child_id) {
                            continue;
                        }
                        seen.push(*child_id);
                        if let Some(child) = by_id.get(child_id) {
                            chain.push(child.clone());
                            stack.push(*child_id);
                        }
                    }
                }
            }
            chain.sort_by(|a, b| a.created_at.cmp(&b.created_at));
            // Trim the diff hunk to its last 3 lines so the popup
            // doesn't render a giant pre-block per thread.
            let excerpt = parent
                .diff_hunk
                .lines()
                .rev()
                .take(3)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<Vec<_>>()
                .join("\n");
            Some(PrThread {
                path: parent.path,
                position: parent.position,
                diff_hunk_excerpt: excerpt,
                chain,
                thread_id: None,
                resolved: false,
            })
        })
        .collect();
    threads.sort_by(|a, b| {
        let aa = a.chain.first().map(|c| c.created_at.as_str()).unwrap_or("");
        let bb = b.chain.first().map(|c| c.created_at.as_str()).unwrap_or("");
        aa.cmp(bb)
    });
    threads
}

/// Parse a file's contents into alternating `Text` runs and `Hunk`
/// runs. Markers follow the standard `merge` conflict style:
///
/// ```text
/// <<<<<<< HEAD
/// ours
/// =======
/// theirs
/// >>>>>>> feature/x
/// ```
///
/// Malformed blocks (missing `=======` or `>>>>>>>`) are accepted by
/// closing the open section at the next "<<<<<<<" or EOF; we err
/// toward "show the user something rather than panic." `diff3` style
/// (the `|||||||` base section) is not yet supported — its base block
/// would just appear inside `theirs` as raw lines.
fn parse_conflict_parts(text: &str) -> Vec<ConflictPart> {
    let mut out: Vec<ConflictPart> = Vec::new();
    let mut text_buf: Vec<String> = Vec::new();
    let lines: Vec<&str> = text.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        let l = lines[i];
        if let Some(label) = l.strip_prefix("<<<<<<< ") {
            // flush the text buffer
            if !text_buf.is_empty() {
                out.push(ConflictPart::Text(std::mem::take(&mut text_buf)));
            }
            let ours_label = label.to_string();
            let mut ours: Vec<String> = Vec::new();
            let mut theirs: Vec<String> = Vec::new();
            let mut theirs_label = String::new();
            i += 1;
            // Collect ours until =======
            while i < lines.len() && !lines[i].starts_with("=======") {
                ours.push(lines[i].to_string());
                i += 1;
            }
            // Skip ======= if present
            if i < lines.len() && lines[i].starts_with("=======") {
                i += 1;
            }
            // Collect theirs until >>>>>>>
            while i < lines.len() && !lines[i].starts_with(">>>>>>>") {
                theirs.push(lines[i].to_string());
                i += 1;
            }
            if i < lines.len() {
                if let Some(rest) = lines[i].strip_prefix(">>>>>>> ") {
                    theirs_label = rest.to_string();
                }
                i += 1;
            }
            out.push(ConflictPart::Hunk {
                ours_label,
                theirs_label,
                ours,
                theirs,
                choice: ResolveChoice::Pending,
            });
        } else {
            text_buf.push(l.to_string());
            i += 1;
        }
    }
    if !text_buf.is_empty() {
        out.push(ConflictPart::Text(text_buf));
    }
    out
}

/// Colorize a single line of `git blame --date=short` output:
///   `^abcdef12 (Author Name 2026-05-14  42) source line text`
/// The leading `^` marks the boundary commit (root); we drop it from the
/// rendered span but keep the rest. Uncommitted lines start with all-zero
/// SHA and the literal "Not Committed Yet" author — those render dim.
fn blame_line_spans(raw: &str) -> Line<'static> {
    let trimmed = raw.trim_end_matches(['\n', '\r']);
    // Walk the line: sha (optionally `^`-prefixed) up to first space,
    // then `(author … LN)`, then the source text.
    let bytes = trimmed.as_bytes();
    let mut i = 0;
    // sha
    while i < bytes.len() && bytes[i] != b' ' {
        i += 1;
    }
    let sha_raw = &trimmed[..i];
    let sha_display = sha_raw.trim_start_matches('^');
    // Skip space
    let mut j = i;
    while j < bytes.len() && bytes[j] == b' ' {
        j += 1;
    }
    // Find the closing `)` of the metadata block.
    let rest = &trimmed[j..];
    let (meta, source) = match rest.find(')') {
        Some(end) => {
            let (m, s) = rest.split_at(end + 1);
            (m, s.trim_start())
        }
        None => (rest, ""),
    };
    let is_uncommitted = sha_display.bytes().all(|b| b == b'0')
        || meta.contains("Not Committed Yet");
    if is_uncommitted {
        return Line::from(Span::styled(
            trimmed.to_string(),
            Style::default().fg(Color::DarkGray),
        ));
    }
    Line::from(vec![
        Span::styled(
            format!("{sha_display:>8.8} "),
            Style::default().fg(Color::LightYellow),
        ),
        Span::styled(
            format!("{meta} "),
            Style::default().fg(Color::LightGreen),
        ),
        Span::styled(source.to_string(), Style::default().fg(Color::Gray)),
    ])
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
            "! Git tab unavailable",
            Style::default().fg(Color::LightRed).bold(),
        )),
        Line::raw(""),
        Line::from(Span::styled(
            msg.to_string(),
            Style::default().fg(Color::Gray),
        )),
        Line::raw(""),
        Line::from(Span::styled(
            "Add roots under [git] with `kludge config edit`, then press `r` to rescan.",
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
        ' ' | '.' => ('.', Color::DarkGray),
        '?' => ('.', Color::DarkGray),
        '!' => ('.', Color::DarkGray),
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
        ' ' | '.' => ('.', Color::DarkGray),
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
        (false, false, _) => (".".to_string(), Color::DarkGray),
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

// ============================================================================
// DiffView — lazygit-style colored diff viewer with hunk folding.
// ============================================================================

/// Per-line classification from a quick prefix scan. Drives both color
/// and folding (only `HunkHeader` lines anchor a hunk).
#[derive(Clone, Copy, PartialEq, Eq)]
enum DiffKind {
    /// `commit <sha>` line at the top of `git show`.
    CommitHeader,
    /// `Author:` / `Date:` / `Merge:` etc.
    CommitMeta,
    /// 4-space-indented commit message lines (only above the first
    /// `diff --git`).
    CommitBody,
    /// Anything that frames a file: `diff --git`, `index`, `+++`, `---`,
    /// `new file`, `deleted file`, `rename`, `Binary files`, mode lines.
    FileHeader,
    /// `@@ -a,b +c,d @@ …` — the start of a hunk; foldable.
    HunkHeader,
    /// `+` line (excluding `+++` which is FileHeader).
    Add,
    /// `-` line (excluding `---` which is FileHeader).
    Delete,
    /// Plain context (` ` prefix).
    Context,
    /// Anything we couldn't classify — shown dim.
    Other,
}

#[derive(Clone)]
struct DiffLine {
    kind: DiffKind,
    text: String,
}

/// Custom diff renderer. Stores the diff as parsed lines + a per-line
/// "which hunk does this belong to" map, which is enough to support
/// `vim`-style `za`/`zM`/`zR` folding and to give each line kind its own
/// color when rendering.
pub(crate) struct DiffView {
    label: String,
    lines: Vec<DiffLine>,
    /// Hunk header positions (indices into `lines`), in source order.
    hunks: Vec<usize>,
    /// `(added, deleted)` line counts per hunk, parallel to `hunks`.
    hunk_counts: Vec<(usize, usize)>,
    /// `hunk_of[i] = Some(j)` when line `i` is in the *body* of `hunks[j]`
    /// (i.e. would disappear when that hunk is folded). The hunk header
    /// itself is `None` so it always renders.
    hunk_of: Vec<Option<usize>>,
    /// Indices into `hunks` of currently-folded hunks.
    folded: BTreeSet<usize>,
    /// Cursor (index into `lines`). Always points to a visible line.
    cursor: usize,
    /// First visible line of the viewport. Always points to a visible
    /// line (recomputed on render to keep cursor in view).
    scroll: usize,
    /// Last viewport height seen by render — used by `Ctrl-d/u/f/b` so
    /// scroll math doesn't need a layout pass.
    viewport_h: u16,
    /// The read-only vim vocabulary (`kludge_buffer::viewer`): the
    /// column, counts / chords, the `v` / `V` selection (`d` discards
    /// its rows).
    pub(crate) keys: ViewerKeys,
    /// Horizontal scroll (follows the cursor's column).
    hscroll: usize,
    /// The cursor the last frame followed sideways.
    followed: Option<(usize, usize)>,
    /// The last `/` / `?` search: the query and whether it went back.
    search: Option<(String, bool)>,
    /// A `/` / `?` query being typed (`.1`: backward).
    input: Option<(String, bool)>,
}

/// What a key in the Preview's diff asks the tab for.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum DiffKey {
    /// Not a viewer key: the tab's (`s` / `u` / `d` / `o` ...), or inert.
    Pass,
    Done,
    /// Copy `.0` (`.1` lines) to the clipboard.
    Copy(String, usize),
    /// A chord the view does not own (`gb`).
    Chord(char, char),
    /// A status line (a search count, `no match`).
    Note(String),
}

/// A `DiffView` as the viewer walks it: folded hunk bodies skipped, a
/// folded hunk's header yanks the whole hunk.
impl ViewLines for DiffView {
    fn line_count(&self) -> usize {
        self.lines.len().max(1)
    }
    fn line_text(&self, row: usize) -> std::borrow::Cow<'_, str> {
        std::borrow::Cow::Borrowed(self.lines.get(row).map(|l| l.text.as_str()).unwrap_or(""))
    }
    fn step_row(&self, row: usize, n: usize, up: bool) -> usize {
        let mut r = row;
        for _ in 0..n {
            let next = if up {
                self.prev_visible(r)
            } else {
                self.next_visible(r)
            };
            match next {
                Some(i) => r = i,
                None => break,
            }
        }
        r
    }
    fn snap_row(&self, row: usize) -> usize {
        let row = row.min(self.lines.len().saturating_sub(1));
        if self.is_visible(row) {
            return row;
        }
        match self.hunk_of.get(row).copied().flatten() {
            Some(h) => self.hunks[h],
            None => row,
        }
    }
    fn block_end(&self, row: usize) -> usize {
        match self.hunks.iter().position(|&h| h == row) {
            Some(h) if self.folded.contains(&h) => self
                .hunk_of
                .iter()
                .rposition(|o| *o == Some(h))
                .unwrap_or(row),
            _ => row,
        }
    }
}

impl DiffView {
    pub fn new(label: impl Into<String>, body: &str) -> Self {
        let mut v = Self {
            label: String::new(),
            lines: Vec::new(),
            hunks: Vec::new(),
            hunk_counts: Vec::new(),
            hunk_of: Vec::new(),
            folded: BTreeSet::new(),
            cursor: 0,
            scroll: 0,
            viewport_h: 1,
            keys: ViewerKeys::default(),
            hscroll: 0,
            followed: None,
            search: None,
            input: None,
        };
        v.set(label, body);
        v
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    /// Replace the diff in-place. Resets cursor + scroll; hunks start
    /// unfolded (the Preview pane reads top-down), `zM` folds them all.
    pub fn set(&mut self, label: impl Into<String>, body: &str) {
        self.label = label.into();
        self.lines.clear();
        self.hunks.clear();
        self.hunk_counts.clear();
        self.folded.clear();
        self.keys.reset();
        self.hscroll = 0;
        self.followed = None;
        self.input = None;

        // Pass 1: classify each line. `seen_diff` distinguishes the
        // commit-message preamble (4-space-indented body) from in-diff
        // context lines that happen to start with spaces.
        let mut seen_diff = false;
        for raw in body.lines() {
            if raw.starts_with("diff --git") {
                seen_diff = true;
            }
            let kind = classify(raw, seen_diff);
            self.lines.push(DiffLine {
                kind,
                text: raw.to_string(),
            });
        }

        // Pass 2: walk lines and attribute each to the active hunk so
        // folding can hide bodies in O(1).
        self.hunk_of.resize(self.lines.len(), None);
        let mut current: Option<usize> = None;
        for (i, l) in self.lines.iter().enumerate() {
            match l.kind {
                DiffKind::HunkHeader => {
                    self.hunks.push(i);
                    self.hunk_counts.push((0, 0));
                    current = Some(self.hunks.len() - 1);
                }
                DiffKind::FileHeader => {
                    current = None;
                }
                _ => {
                    if let Some(h) = current {
                        self.hunk_of[i] = Some(h);
                        match l.kind {
                            DiffKind::Add => self.hunk_counts[h].0 += 1,
                            DiffKind::Delete => self.hunk_counts[h].1 += 1,
                            _ => {}
                        }
                    }
                }
            }
        }

        // Default: nothing folded - the Preview pane shows the first
        // screenful of the diff as-is. `zM` still folds every hunk.
        self.cursor = self.first_visible().unwrap_or(0);
        self.scroll = 0;
    }

    /// The cursor's row within the viewport (visible lines from `scroll`).
    pub fn cursor_row(&self) -> usize {
        (self.scroll.min(self.cursor)..self.cursor)
            .filter(|&i| self.is_visible(i))
            .count()
    }

    fn is_visible(&self, idx: usize) -> bool {
        match self.hunk_of.get(idx).copied().flatten() {
            Some(h) => !self.folded.contains(&h),
            None => true,
        }
    }

    fn first_visible(&self) -> Option<usize> {
        (0..self.lines.len()).find(|&i| self.is_visible(i))
    }

    fn next_visible(&self, from: usize) -> Option<usize> {
        ((from + 1)..self.lines.len()).find(|&i| self.is_visible(i))
    }

    fn prev_visible(&self, from: usize) -> Option<usize> {
        (0..from).rev().find(|&i| self.is_visible(i))
    }

    /// Hunk index for the line under the cursor, whether the cursor is
    /// on the header itself or somewhere in its body.
    fn cursor_hunk(&self) -> Option<usize> {
        if let Some(line) = self.lines.get(self.cursor) {
            if line.kind == DiffKind::HunkHeader {
                return self.hunks.iter().position(|&h| h == self.cursor);
            }
        }
        self.hunk_of.get(self.cursor).copied().flatten()
    }

    fn toggle_fold(&mut self) {
        if let Some(h) = self.cursor_hunk() {
            if !self.folded.insert(h) {
                self.folded.remove(&h);
            } else if !self.is_visible(self.cursor) {
                // Cursor was inside the hunk we just folded — bounce to
                // its header so the user doesn't visually "lose" their
                // place.
                self.cursor = self.hunks[h];
            }
        }
    }

    fn close_fold(&mut self) {
        if let Some(h) = self.cursor_hunk() {
            self.folded.insert(h);
            if !self.is_visible(self.cursor) {
                self.cursor = self.hunks[h];
            }
        }
    }

    fn open_fold(&mut self) {
        if let Some(h) = self.cursor_hunk() {
            self.folded.remove(&h);
        }
    }

    fn fold_all(&mut self) {
        self.folded = (0..self.hunks.len()).collect();
        if !self.is_visible(self.cursor) {
            if let Some(h) = self.hunk_of[self.cursor] {
                self.cursor = self.hunks[h];
            }
        }
    }

    fn unfold_all(&mut self) {
        self.folded.clear();
    }

    /// Jump the cursor to the next/previous hunk header. `delta` is
    /// `1` for next, `-1` for prev. Wraps. No-op when there are no
    /// hunks (e.g., `git show` of a commit with no diff body). Also
    /// unfolds the destination so the user can see what they're
    /// about to act on.
    fn jump_hunk(&mut self, delta: i32) {
        if self.hunks.is_empty() {
            return;
        }
        let cur = self.cursor_hunk();
        let n = self.hunks.len() as i32;
        let next = match cur {
            Some(h) => ((h as i32 + delta).rem_euclid(n)) as usize,
            None => {
                // Cursor is in a header / commit region — jump to
                // the first hunk on `]`, last on `[`.
                if delta >= 0 { 0 } else { (n - 1) as usize }
            }
        };
        self.folded.remove(&next);
        self.cursor = self.hunks[next];
    }

    /// Path of the file the cursor's hunk belongs to. Pulled from
    /// the file's `diff --git a/<path> b/<path>` header line that
    /// `current_hunk_patch` walks back to. Returns the repo-relative
    /// path (the `b/<path>` form, which is the post-image / current
    /// file location).
    pub fn current_file_path(&self) -> Option<String> {
        let h = self.cursor_hunk()?;
        let hunk_start = self.hunks[h];
        for i in (0..hunk_start).rev() {
            let t = &self.lines[i].text;
            if let Some(rest) = t.strip_prefix("diff --git ") {
                // `a/<path> b/<path>` — take the second.
                let parts: Vec<&str> = rest.split_whitespace().collect();
                if parts.len() == 2 {
                    return Some(parts[1].trim_start_matches("b/").to_string());
                }
            }
        }
        None
    }

    /// Build a one-hunk patch around the cursor, prepending the
    /// owning file's `diff --git` / `index` / `---` / `+++` header
    /// block. Returns None when the cursor isn't inside a hunk
    /// (e.g., it's sitting on a file header, the `commit <sha>`
    /// line of a `git show`, or any other non-hunk region).
    ///
    /// Used by hunk-level staging (`s` / `u` in the Diff pane).
    pub fn current_hunk_patch(&self) -> Option<String> {
        let h = self.cursor_hunk()?;
        let hunk_start = self.hunks[h];

        // Walk back to find this file's `diff --git` line.
        let mut header_start = None;
        for i in (0..hunk_start).rev() {
            if self.lines[i].text.starts_with("diff --git") {
                header_start = Some(i);
                break;
            }
        }
        let header_start = header_start?;

        // Find where this hunk ends: at the next hunk header or
        // the next file's `diff --git`, whichever comes first.
        let mut hunk_end = self.lines.len();
        for i in (hunk_start + 1)..self.lines.len() {
            let l = &self.lines[i];
            if l.text.starts_with("diff --git")
                || matches!(l.kind, DiffKind::HunkHeader)
            {
                hunk_end = i;
                break;
            }
        }

        // Compose: file header block (diff --git … +++ <path>) up
        // to the first HunkHeader of the file, then THIS hunk's
        // lines. This deliberately skips any other hunks of the
        // same file that appeared between the file header and our
        // target hunk.
        let mut out = String::new();
        for i in header_start..self.lines.len() {
            if matches!(self.lines[i].kind, DiffKind::HunkHeader) {
                break;
            }
            out.push_str(&self.lines[i].text);
            out.push('\n');
        }
        for i in hunk_start..hunk_end {
            out.push_str(&self.lines[i].text);
            out.push('\n');
        }
        Some(out)
    }

    /// Drop the `v` / `V` selection.
    pub fn clear_selection(&mut self) {
        self.keys.sel = None;
    }

    /// The new-side line number (1-based) under the cursor, from its
    /// hunk header and the lines above it in the hunk.
    pub fn current_new_line(&self) -> Option<u32> {
        let h = self.cursor_hunk()?;
        let start = self.hunks[h];
        let (_, new_start) = parse_hunk_header(&self.lines[start].text)?;
        let mut line = new_start.0;
        for l in &self.lines[start + 1..self.cursor.max(start + 1)] {
            if matches!(l.kind, DiffKind::Context | DiffKind::Add) {
                line += 1;
            }
        }
        Some(line.max(1))
    }

    /// The patch `d` discards: the hunk under the cursor, or just the
    /// `V`-selected lines inside one hunk, as a reverse-mode patch for
    /// `git apply --reverse` on the work tree (its new side is the work
    /// tree: unselected additions stay as context, unselected removals
    /// are dropped). Returns `(patch, "hunk" | "N line(s)")`.
    pub fn discard_patch(&self) -> Result<(String, String), String> {
        let h = self
            .cursor_hunk()
            .ok_or("cursor is not in a hunk (move with ]/[)")?;
        let start = self.hunks[h];
        let end = (start + 1..self.lines.len())
            .find(|&i| {
                matches!(self.lines[i].kind, DiffKind::HunkHeader)
                    || self.lines[i].text.starts_with("diff --git")
            })
            .unwrap_or(self.lines.len());
        let header_start = (0..start)
            .rev()
            .find(|&i| self.lines[i].text.starts_with("diff --git"))
            .ok_or("no file header above the hunk")?;
        let sel = match self.keys.row_range(self.cursor) {
            Some((lo, hi)) => {
                if lo < start || hi >= end {
                    return Err("selection spans hunks - one hunk at a time".into());
                }
                Some((lo, hi))
            }
            None => None,
        };
        let picked = |i: usize| sel.is_none_or(|(lo, hi)| lo <= i && i <= hi);
        let mut body: Vec<String> = Vec::new();
        let (mut old_n, mut new_n, mut changed) = (0u32, 0u32, 0usize);
        let mut last_kept = true;
        for i in start + 1..end {
            let l = &self.lines[i];
            match l.kind {
                DiffKind::Add if picked(i) => {
                    body.push(l.text.clone());
                    new_n += 1;
                    changed += 1;
                    last_kept = true;
                }
                DiffKind::Add => {
                    body.push(format!(" {}", &l.text[1..]));
                    old_n += 1;
                    new_n += 1;
                    last_kept = true;
                }
                DiffKind::Delete if picked(i) => {
                    body.push(l.text.clone());
                    old_n += 1;
                    changed += 1;
                    last_kept = true;
                }
                DiffKind::Delete => last_kept = false,
                _ if l.text.starts_with('\\') => {
                    if last_kept {
                        body.push(l.text.clone());
                    }
                }
                _ => {
                    body.push(l.text.clone());
                    old_n += 1;
                    new_n += 1;
                    last_kept = true;
                }
            }
        }
        if changed == 0 {
            return Err("no changed lines selected".into());
        }
        let ((old_start, _), (new_start, _)) = {
            let (o, n) =
                parse_hunk_header(&self.lines[start].text).ok_or("unreadable hunk header")?;
            (o, n)
        };
        let mut out = String::new();
        for l in &self.lines[header_start..start] {
            if matches!(l.kind, DiffKind::HunkHeader) {
                break;
            }
            out.push_str(&l.text);
            out.push('\n');
        }
        out.push_str(&format!(
            "@@ -{old_start},{old_n} +{new_start},{new_n} @@\n"
        ));
        for l in body {
            out.push_str(&l);
            out.push('\n');
        }
        let what = match sel {
            Some(_) => format!("{changed} line(s)"),
            None => "hunk".into(),
        };
        Ok((out, what))
    }

    /// A `/` / `?` query is being typed (the view takes every key).
    pub fn typing(&self) -> bool {
        self.input.is_some()
    }

    /// A count, chord or query is half typed: the next key is the view's.
    pub fn busy(&self) -> bool {
        self.typing() || self.keys.is_pending()
    }

    /// Column 0, nothing selected or pending (where `h` leaves the pane).
    pub fn at_left_edge(&self) -> bool {
        self.keys.col == 0 && self.keys.sel.is_none() && !self.busy()
    }

    /// The `/` / `?` search from the cursor: the next line holding
    /// `query` (smart case), wrapping; a hit in a folded hunk opens it.
    fn find(&mut self, query: &str, back: bool) -> Option<(usize, usize)> {
        if query.is_empty() || self.lines.is_empty() {
            return None;
        }
        let exact = query.chars().any(char::is_uppercase);
        let q = if exact {
            query.to_string()
        } else {
            query.to_lowercase()
        };
        let hay = |i: usize| -> String {
            let t = &self.lines[i].text;
            if exact { t.clone() } else { t.to_lowercase() }
        };
        let col_of = |t: &str, byte: usize| t[..byte].chars().count();
        let n = self.lines.len();
        let (row, col) = (self.cursor, self.keys.col);
        let mut total = 0usize;
        let mut first: Option<(usize, usize)> = None;
        let mut best: Option<(usize, usize)> = None;
        let mut last_before: Option<(usize, usize)> = None;
        let mut last: Option<(usize, usize)> = None;
        for i in 0..n {
            let h = hay(i);
            for (b, _) in h.match_indices(&q) {
                let c = col_of(&h, b);
                total += 1;
                let at = (i, c);
                first.get_or_insert(at);
                last = Some(at);
                if at > (row, col) && best.is_none() {
                    best = Some(at);
                }
                if at < (row, col) {
                    last_before = Some(at);
                }
            }
        }
        let hit = if back {
            last_before.or(last)
        } else {
            best.or(first)
        }?;
        if let Some(h) = self.hunk_of.get(hit.0).copied().flatten() {
            self.folded.remove(&h);
        }
        self.cursor = hit.0;
        self.keys.col = hit.1;
        Some(hit).map(|_| (0, total))
    }

    fn search_note(&mut self, query: &str, back: bool) -> DiffKey {
        match self.find(query, back) {
            Some((_, total)) => DiffKey::Note(format!("/{query}: {total} hit(s)")),
            None => DiffKey::Note(format!("/{query}: no match")),
        }
    }

    /// One key: a `/` query being typed, then the read-only vim
    /// vocabulary (`kludge_buffer::viewer`) over the diff, its `z` folds
    /// (`za zo zc zM zR`, `zz`) and `/ ? n N`. The tab's own keys (`s` /
    /// `u` / `d` / `o` / `]` / `[` ...) go first in the tab.
    pub(crate) fn handle_key(&mut self, key: &KeyEvent) -> DiffKey {
        if let Some((q, back)) = self.input.as_mut() {
            match key.code {
                KeyCode::Esc => self.input = None,
                KeyCode::Enter => {
                    let (q, back) = (q.clone(), *back);
                    self.input = None;
                    self.search = Some((q.clone(), back));
                    return self.search_note(&q, back);
                }
                KeyCode::Backspace => {
                    q.pop();
                }
                KeyCode::Char(c)
                    if !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                {
                    q.push(c)
                }
                _ => {}
            }
            return DiffKey::Done;
        }
        let page = self.viewport_h.max(2) as usize - 1;
        let mut keys = std::mem::take(&mut self.keys);
        let mut row = self.cursor;
        let act = keys.key(key, &mut row, self, page);
        self.keys = keys;
        self.cursor = row;
        match act {
            ViewerAct::Pass => DiffKey::Pass,
            ViewerAct::Moved => DiffKey::Done,
            ViewerAct::Yank { text, lines } => DiffKey::Copy(text, lines),
            ViewerAct::YankAll => {
                let text: Vec<&str> = self.lines.iter().map(|l| l.text.as_str()).collect();
                DiffKey::Copy(text.join("\n"), self.lines.len())
            }
            ViewerAct::Search { back } => {
                self.input = Some((String::new(), back));
                DiffKey::Done
            }
            ViewerAct::Next { back } => match self.search.clone() {
                Some((q, was_back)) => self.search_note(&q, was_back != back),
                None => DiffKey::Note("no search: / first".into()),
            },
            ViewerAct::Chord('z', c) => {
                match c {
                    'a' => self.toggle_fold(),
                    'o' => self.open_fold(),
                    'c' => self.close_fold(),
                    'M' => self.fold_all(),
                    'R' => self.unfold_all(),
                    'z' => {
                        let half = (self.viewport_h as usize / 2).max(1);
                        self.scroll = self.step_row(self.cursor, half, true);
                    }
                    _ => {}
                }
                let mut keys = std::mem::take(&mut self.keys);
                keys.clamp(self, self.cursor);
                self.keys = keys;
                DiffKey::Done
            }
            ViewerAct::Chord(p, c) => DiffKey::Chord(p, c),
        }
    }

    /// Walk forward from `scroll` counting visible lines until either the
    /// cursor is in view or we've filled `viewport_h`. If the cursor is
    /// past the bottom, anchor scroll at the position that puts the
    /// cursor on the last visible row.
    fn ensure_cursor_visible(&mut self) {
        if self.lines.is_empty() {
            self.scroll = 0;
            return;
        }
        if !self.is_visible(self.scroll) {
            self.scroll = self.first_visible().unwrap_or(0);
        }
        if self.cursor < self.scroll {
            self.scroll = self.cursor;
            return;
        }
        let h = self.viewport_h.max(1) as usize;
        // Walk back from cursor counting visible lines; if we count `h`
        // before reaching `scroll`, the cursor is past the bottom and
        // `scroll` needs to advance.
        let mut count = 0usize;
        let mut anchor = self.cursor;
        for i in (0..=self.cursor).rev() {
            if self.is_visible(i) {
                count += 1;
                anchor = i;
                if count == h {
                    break;
                }
            }
        }
        if anchor > self.scroll {
            self.scroll = anchor;
        }
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect, focused: bool) {
        let prompt = self.input.is_some() as u16;
        let body = Rect {
            height: area.height.saturating_sub(prompt),
            ..area
        };
        self.viewport_h = body.height;
        self.ensure_cursor_visible();
        // Sideways: follow the cursor's column when it moved.
        let width = (body.width as usize).saturating_sub(2);
        let at = (self.cursor, self.keys.col);
        if self.followed != Some(at) && width > 0 {
            let col = self.keys.col;
            if col < self.hscroll {
                self.hscroll = col;
            } else if col >= self.hscroll + width {
                self.hscroll = col + 1 - width;
            }
            self.followed = Some(at);
        }

        let mut rows: Vec<Line<'static>> = Vec::with_capacity(body.height as usize);
        let mut shown = 0usize;
        for i in self.scroll..self.lines.len() {
            if !self.is_visible(i) {
                continue;
            }
            if shown >= body.height as usize {
                break;
            }
            rows.push(self.render_line(i, focused, width));
            shown += 1;
        }
        frame.render_widget(Paragraph::new(rows), body);
        if let Some((q, back)) = &self.input {
            let row = Rect {
                y: area.y + body.height,
                height: 1,
                ..area
            };
            let lead = if *back { "?" } else { "/" };
            let q: String = q
                .chars()
                .map(|c| if c.is_ascii() { c } else { '?' })
                .collect();
            let col = 1 + q.chars().count();
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled(lead, Style::default().fg(Color::LightMagenta)),
                    Span::raw(q),
                    Span::raw(" "),
                    Span::styled(
                        "Enter search  Esc cancel",
                        Style::default().fg(Color::DarkGray),
                    ),
                ])),
                row,
            );
            kludge_tab_api::place_cursor_at_col(frame, row, col);
        }
    }

    fn render_line(&self, idx: usize, focused: bool, width: usize) -> Line<'static> {
        use kludge_buffer::json_view::{byte_at, cut, overlay};
        let line = &self.lines[idx];
        let on_cursor = focused && idx == self.cursor;
        let gutter = if on_cursor {
            Span::styled(
                "▌ ",
                Style::default().fg(Color::LightMagenta).bold(),
            )
        } else {
            Span::raw("  ")
        };

        let style = match line.kind {
            DiffKind::CommitHeader => Style::default().fg(Color::LightYellow).bold(),
            DiffKind::CommitMeta => Style::default().fg(Color::DarkGray),
            DiffKind::CommitBody => Style::default().fg(Color::Gray),
            DiffKind::FileHeader => {
                if line.text.starts_with("diff --git") {
                    Style::default().fg(Color::LightMagenta).bold()
                } else {
                    Style::default().fg(Color::DarkGray)
                }
            }
            DiffKind::HunkHeader => Style::default().fg(Color::LightCyan),
            DiffKind::Add => Style::default().fg(Color::LightGreen),
            DiffKind::Delete => Style::default().fg(Color::LightRed),
            DiffKind::Context => Style::default().fg(Color::Gray),
            DiffKind::Other => Style::default().fg(Color::DarkGray),
        };
        let text = line.text.as_str();
        let mut segs = vec![(0, text.len(), style)];
        let sel_style = Style::default().bg(Color::Rgb(40, 40, 60));
        let mut whole = false;
        if let Some((lo, hi, kind)) = self.keys.range(self.cursor)
            && lo.row <= idx
            && idx <= hi.row
        {
            match kind {
                SelKind::Line => whole = true,
                SelKind::Char => {
                    let from = if idx == lo.row {
                        byte_at(text, lo.col)
                    } else {
                        0
                    };
                    let to = if idx == hi.row {
                        byte_at(text, hi.col.saturating_add(1))
                    } else {
                        text.len()
                    };
                    segs = overlay(segs, from, to, sel_style);
                }
            }
        }
        if whole {
            segs = overlay(segs, 0, text.len(), sel_style);
        }
        if on_cursor {
            let c = self.keys.col;
            segs = overlay(
                segs,
                byte_at(text, c),
                byte_at(text, c + 1),
                Style::default().add_modifier(Modifier::REVERSED),
            );
        }
        let mut spans = vec![gutter];
        spans.extend(cut(text, &segs, self.hscroll, width, false));
        if on_cursor && byte_at(text, self.keys.col) >= text.len() {
            spans.push(Span::styled(
                " ",
                Style::default().add_modifier(Modifier::REVERSED),
            ));
        }

        // For hunk headers, append a `+N -M` summary (`+` folded, `-`
        // open) so `zM`-folded diffs read like a table of contents.
        if line.kind == DiffKind::HunkHeader {
            if let Some(h) = self.hunks.iter().position(|&p| p == idx) {
                let (added, deleted) = self.hunk_counts[h];
                let marker = if self.folded.contains(&h) { "+" } else { "-" };
                spans.push(Span::styled(
                    format!(
                        "  {marker} +{added} -{deleted}"
                    ),
                    Style::default().fg(Color::DarkGray),
                ));
            }
        }
        Line::from(spans)
    }
}

/// `@@ -a,b +c,d @@` -> `((a, b), (c, d))` (a missing count is 1).
fn parse_hunk_header(text: &str) -> Option<((u32, u32), (u32, u32))> {
    let rest = text.strip_prefix("@@ -")?;
    let (old, rest) = rest.split_once(" +")?;
    let (new, _) = rest.split_once(" @@")?;
    let range = |s: &str| -> Option<(u32, u32)> {
        match s.split_once(',') {
            Some((a, b)) => Some((a.parse().ok()?, b.parse().ok()?)),
            None => Some((s.parse().ok()?, 1)),
        }
    };
    Some((range(old)?, range(new)?))
}

/// Classify one diff line by its prefix. `seen_diff` is true once we've
/// hit a `diff --git` line — before that, 4-space-indented lines are
/// commit-message body; after that, leading-space lines are diff context.
/// One message from the streaming commit drafter, sent on the
/// `body_draft_rx` channel. The drain loop accumulates `Delta`s into
/// the modal's buffer (while pristine) and stops on `Done` / `Error`.
/// `Notice` is for *non-fatal* status updates — e.g. "primary agent
/// failed, falling back to ollama" — that should flash in the modal's
/// status line without ending the stream.
enum DraftMsg {
    Delta(String),
    Notice(String),
    Done,
    Error(String),
}

/// System prompt used for *every* commit-message draft, regardless of
/// which agent the router picked. Ollama agents see this as a proper
/// `system` role message; ACP agents see it prefixed with `[system]`
/// in front of the user prompt (see `acp::run_acp_loop`).
const COMMIT_SYSTEM_PROMPT: &str =
    "You write git commit messages. Output ONLY the commit \
     message itself - nothing else. Never write \"Here is\", \
     \"Below is\", \"The body could be\", \"Subject:\", \
     \"Body:\", or any explanation about what you're \
     writing. Never wrap the message in backticks or code \
     fences. Never use markdown. Never quote the diff back.\n\n\
     Format exactly:\n\
     - Line 1: subject <=72 chars, imperative mood, \
     lowercase first word unless a proper noun, no trailing period.\n\
     - Line 2: blank.\n\
     - Line 3+: body wrapping at 72 columns, explaining *what* \
     changed and *why*.\n\n\
     WHEN TO INCLUDE A BODY:\n\
     - If more than ONE file changed, you MUST include a body.\n\
     - If a new feature or non-trivial behaviour change \
     landed, you MUST include a body.\n\
     - The body should summarise the change as a short \
     paragraph or 3-6 bullet lines starting with `- `, \
     each naming the area that changed (e.g. `- git tab: ...`, \
     `- chat: ...`). Use the file list at the top of the \
     user message to make sure you cover every significant \
     area - don't fixate on whichever file appears first \
     in the diff slice.\n\
     - Skip the body ONLY for genuinely trivial single-file \
     changes (typo fixes, dependency bumps).";

/// PR description for `n` in the PR popup. Slightly longer-form than a
/// commit message — first line is the PR title, then a description that
/// reads like a GitHub PR body.
const PR_CREATE_SYSTEM_PROMPT: &str =
    "You write GitHub pull-request descriptions. Output ONLY the PR \
     description itself - nothing else. Never write \"Here is\", \"Below \
     is\", \"The body could be\", \"Title:\", or any meta-explanation. \
     Never wrap the message in backticks or code fences. Never use \
     markdown headings (no `#` titles).\n\n\
     Format exactly:\n\
     - Line 1: PR title <=72 chars, imperative mood, no trailing period.\n\
     - Line 2: blank.\n\
     - Line 3+: PR body - a brief summary paragraph followed by 3-6 \
     bullet lines starting with `- ` describing the key changes by \
     area (e.g. `- git tab: ...`, `- chat: ...`).\n\n\
     The body should answer: what does this change? why? what should \
     reviewers focus on? Use the file list and commit log at the top of \
     the user message to cover every significant area.";

/// Open-ended PR review comment. Constructive, observational, doesn't
/// claim to be approving anything.
const PR_COMMENT_SYSTEM_PROMPT: &str =
    "You write a brief PR review comment based on the staged diff. \
     Output ONLY the comment text - no preamble, no \"Here is\", no \
     markdown headings, no backticks around the whole comment. Keep it \
     SHORT (1 short paragraph or 3-5 bullets max). Tone: constructive, \
     specific, observational. Highlight one or two notable areas; don't \
     summarise every file. If you spot something genuinely concerning, \
     say so - otherwise note what looks good.";

/// PR approval comment. Should be terse — usually 1–3 sentences with
/// what's being approved. Never invents concerns.
const PR_APPROVE_SYSTEM_PROMPT: &str =
    "You write a brief PR approval comment. Output ONLY the approval \
     text - no preamble, no \"Here is\", no markdown headings, no \
     backticks around the whole comment. Tone: positive but specific. \
     Keep it TERSE: 1-3 sentences. Start by acknowledging what the PR \
     does (one line), then optionally add one sentence about \
     what was done well. Don't invent concerns; this is an approval.";

/// Top-level orchestrator for any LLM-drafted body modal (commit
/// message, PR description, PR review comment, PR approval comment).
/// Caller hands in the user prompt + system prompt; the function
/// attempts the configured primary agent and falls back to direct
/// ollama HTTP only if the primary produced no tokens. Same Notice /
/// Done / Error contract on `tx` regardless of which flow.
/// Diagnostic logger. Appends a timestamped line to
/// `~/.kludge/draft.log` for every interesting step of the draft
/// pipeline. Cheap (open/append/close per call) and self-contained —
/// no global state, no logger crate. Tail it while reproducing a hang
/// to see exactly where the pipeline stops emitting.
fn dlog(stage: &str, msg: impl AsRef<str>) {
    use std::fs::OpenOptions;
    use std::io::Write;
    let Ok(home) = std::env::var("HOME") else { return };
    let path = format!("{home}/.kludge/draft.log");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let line = format!("{now}  [{stage:<22}] {}\n", msg.as_ref());
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
        let _ = f.write_all(line.as_bytes());
    }
}

async fn run_body_draft(
    user_prompt: String,
    system: &'static str,
    primary: Option<kludge_config::AgentConfig>,
    fallback_endpoint: String,
    fallback_model: String,
    tx: mpsc::Sender<DraftMsg>,
    ctx: SessionCtx,
) {
    dlog(
        "run_body_draft",
        format!(
            "primary={:?} fallback={fallback_endpoint}/{fallback_model} prompt={}b",
            primary.as_ref().map(|c| &c.name),
            user_prompt.len()
        ),
    );
    if let Some(cfg) = primary {
        let name = cfg.name.clone();
        dlog("run_body_draft", format!("trying primary {name}"));
        match try_primary_agent(&cfg, system, &user_prompt, &tx, &ctx).await {
            Ok(()) => {
                dlog("run_body_draft", format!("primary {name} ok"));
                return;
            }
            Err(reason) => {
                dlog(
                    "run_body_draft",
                    format!("primary {name} failed: {reason}"),
                );
                let _ = tx.send(DraftMsg::Notice(format!(
                    "{name} failed ({reason}) - falling back to ollama"
                )));
                // Fall through to the rescue path.
            }
        }
    }

    dlog(
        "run_body_draft",
        format!("falling back to {fallback_endpoint}/{fallback_model}"),
    );
    stream_via_ollama_http(&fallback_endpoint, &fallback_model, system, &user_prompt, &tx).await;
    dlog("run_body_draft", "fallback returned");
}

/// Run the configured primary agent. Returns `Ok(())` if the agent
/// emitted at least one token (we treat that as "succeeded — the user
/// got something usable"). Returns `Err(reason)` only when the agent
/// produced no output, so the caller can fall back without overwriting
/// or duplicating useful work.
///
/// **Important:** `Ok(()`) implies a `DraftMsg::Done` was sent on the
/// channel. `Err(_)` implies no `Done` was sent (caller is responsible
/// for emitting one from the fallback path).
async fn try_primary_agent(
    cfg: &kludge_config::AgentConfig,
    system: &'static str,
    user_prompt: &str,
    tx: &mpsc::Sender<DraftMsg>,
    ctx: &SessionCtx,
) -> Result<(), String> {
    dlog(
        "try_primary",
        format!("name={} kind={}", cfg.name, cfg.kind),
    );
    if cfg.kind == "ollama" {
        // Direct HTTP — keeps the lightweight ollama hot path.
        let endpoint = cfg
            .endpoint
            .clone()
            .unwrap_or_else(|| "http://localhost:11434".to_string());
        let model = cfg
            .model
            .clone()
            .ok_or_else(|| format!("{}: missing model", cfg.name))?;
        dlog("try_primary", format!("ollama path → {endpoint} model={model}"));
        return stream_via_ollama_http_with_outcome(&endpoint, &model, system, user_prompt, tx).await;
    }

    // Other kinds (acp, echo, …) — spawn a one-shot session through
    // the agent layer. Off the chat transcript: this session lives
    // only inside this task and is destroyed once we drain it.
    let rt = tokio::runtime::Handle::current();
    let session = kludge_agents::spawn_session(cfg, &rt, &ctx)
        .map_err(|e| format!("spawn: {e}"))?;
    session
        .user_tx
        .send(kludge_agents::UserMsg::Prompt {
            text: user_prompt.to_string(),
            ctx: None,
            attachments: vec![],
            system_prompt: Some(system.to_string()),
        })
        .map_err(|e| format!("send: {e}"))?;

    // Drain in a blocking task — std::sync::mpsc::Receiver doesn't
    // play with .await. 120 s outer timeout on the whole attempt; an
    // ACP child that wedges otherwise hangs the modal forever.
    let tx_clone = tx.clone();
    let drain = tokio::task::spawn_blocking(move || drain_session_to_draft(session, tx_clone));
    match tokio::time::timeout(std::time::Duration::from_secs(120), drain).await {
        Ok(Ok(result)) => result,
        Ok(Err(join_err)) => Err(format!("task join: {join_err}")),
        Err(_) => Err("timeout after 120s".into()),
    }
}

/// Drain agent events from a one-shot session, translating to
/// `DraftMsg`. Same Ok/Err contract as `try_primary_agent`: Ok iff at
/// least one token was sent AND a `Done` was emitted.
fn drain_session_to_draft(
    session: kludge_agents::Session,
    tx: mpsc::Sender<DraftMsg>,
) -> Result<(), String> {
    let mut got_any_token = false;
    loop {
        match session.event_rx.recv() {
            Ok(kludge_agents::AgentEvent::Token(t)) => {
                got_any_token = true;
                if tx.send(DraftMsg::Delta(t)).is_err() {
                    return Ok(()); // drain consumer gave up; treat as success
                }
            }
            Ok(kludge_agents::AgentEvent::Done { .. }) => {
                if got_any_token {
                    let _ = tx.send(DraftMsg::Done);
                    return Ok(());
                }
                return Err("agent emitted Done with no tokens".into());
            }
            Ok(kludge_agents::AgentEvent::Error(e)) => {
                if got_any_token {
                    // Partial response is better than fallback that
                    // overwrites it — emit Done and accept.
                    let _ = tx.send(DraftMsg::Done);
                    return Ok(());
                }
                return Err(e);
            }
            Ok(kludge_agents::AgentEvent::System(_)) => continue,
            Err(_) => {
                // Session disconnected without Done.
                if got_any_token {
                    let _ = tx.send(DraftMsg::Done);
                    return Ok(());
                }
                return Err("session ended without response".into());
            }
        }
    }
}

/// Direct ollama HTTP streamer with the strict
/// "Ok iff at least one token + Done emitted" contract. Used as the
/// primary path for `kind = "ollama"` agents — the caller can fall
/// back cleanly if this returns `Err`.
async fn stream_via_ollama_http_with_outcome(
    endpoint: &str,
    model: &str,
    system: &str,
    user_prompt: &str,
    tx: &mpsc::Sender<DraftMsg>,
) -> Result<(), String> {
    let url = format!("{}/api/chat", endpoint.trim_end_matches('/'));
    dlog("ollama.http", format!("POST {url} model={model} prompt={}b", user_prompt.len()));
    let body = ollama_chat_body(model, system, user_prompt);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(180))
        .build()
        .map_err(|e| {
            dlog("ollama.http", format!("client build failed: {e}"));
            format!("reqwest build: {e}")
        })?;
    dlog("ollama.http", "sending request…");
    let resp = client
        .post(&url)
        .json(&body)
        .send()
        .await
        .map_err(|e| {
            dlog("ollama.http", format!("send failed: {e}"));
            format!("POST {url}: {e}")
        })?;
    dlog("ollama.http", format!("response status {}", resp.status()));
    if !resp.status().is_success() {
        return Err(format!(
            "HTTP {}: {}",
            resp.status(),
            resp.text().await.unwrap_or_default().trim()
        ));
    }
    let mut got_any_token = false;
    let mut tail = String::new();
    let mut stream = resp;
    loop {
        let chunk = match stream.chunk().await {
            Ok(Some(b)) => b,
            Ok(None) => break,
            Err(e) => {
                if got_any_token {
                    let _ = tx.send(DraftMsg::Done);
                    return Ok(());
                }
                return Err(format!("read: {e}"));
            }
        };
        let Ok(s) = std::str::from_utf8(&chunk) else { continue };
        tail.push_str(s);
        while let Some(nl) = tail.find('\n') {
            let line: String = tail.drain(..=nl).collect();
            let line = line.trim_end_matches(['\r', '\n']);
            if line.is_empty() {
                continue;
            }
            let json: serde_json::Value = match serde_json::from_str(line) {
                Ok(v) => v,
                Err(_) => continue,
            };
            if let Some(err) = json.get("error").and_then(|v| v.as_str()) {
                if got_any_token {
                    let _ = tx.send(DraftMsg::Done);
                    return Ok(());
                }
                return Err(err.to_string());
            }
            if let Some(content) = json
                .get("message")
                .and_then(|m| m.get("content"))
                .and_then(|c| c.as_str())
                && !content.is_empty()
            {
                if !got_any_token {
                    dlog("ollama.http", "first token");
                }
                got_any_token = true;
                if tx.send(DraftMsg::Delta(content.to_string())).is_err() {
                    dlog("ollama.http", "drain consumer disconnected");
                    return Ok(());
                }
            }
            if json.get("done").and_then(|v| v.as_bool()).unwrap_or(false) {
                dlog("ollama.http", format!("done=true (any_token={got_any_token})"));
                if got_any_token {
                    let _ = tx.send(DraftMsg::Done);
                    return Ok(());
                }
                return Err("model returned empty content".into());
            }
        }
    }
    dlog("ollama.http", format!("stream ended (any_token={got_any_token})"));
    if got_any_token {
        let _ = tx.send(DraftMsg::Done);
        Ok(())
    } else {
        Err("stream ended without a response".into())
    }
}

/// JSON body for `/api/chat`. Shared between the primary-ollama path
/// and the rescue-fallback path so they emit identical prompts.
fn ollama_chat_body(model: &str, system: &str, user_prompt: &str) -> serde_json::Value {
    serde_json::json!({
        "model": model,
        "messages": [
            { "role": "system", "content": system },
            { "role": "user",   "content": user_prompt },
        ],
        "stream": true,
        "options": {
            "num_predict": 400,
            "temperature": 0.2
        },
    })
}

/// Rescue fallback: direct ollama HTTP that reports its own
/// `DraftMsg::Error` + `DraftMsg::Done`. Different contract from
/// `_with_outcome` — this one is terminal; nobody falls back from it.
async fn stream_via_ollama_http(
    endpoint: &str,
    model: &str,
    system: &str,
    user_prompt: &str,
    tx: &mpsc::Sender<DraftMsg>,
) {
    let url = format!("{}/api/chat", endpoint.trim_end_matches('/'));
    let body = ollama_chat_body(model, system, user_prompt);
    let client = match reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(180))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            let _ = tx.send(DraftMsg::Error(format!("reqwest build: {e}")));
            return;
        }
    };
    let resp = match client.post(&url).json(&body).send().await {
        Ok(r) => r,
        Err(e) => {
            let _ = tx.send(DraftMsg::Error(format!("ollama POST {url}: {e}")));
            return;
        }
    };
    if !resp.status().is_success() {
        let status = resp.status();
        let txt = resp.text().await.unwrap_or_default();
        let _ = tx.send(DraftMsg::Error(format!(
            "ollama HTTP {status}: {}",
            txt.trim()
        )));
        return;
    }

    // NDJSON streaming — buffer chunks across `\n` boundaries since
    // `chunk()` can split a JSON object in two.
    let mut tail = String::new();
    let mut stream = resp;
    loop {
        let chunk = match stream.chunk().await {
            Ok(Some(b)) => b,
            Ok(None) => break,
            Err(e) => {
                let _ = tx.send(DraftMsg::Error(format!("ollama read: {e}")));
                return;
            }
        };
        let Ok(s) = std::str::from_utf8(&chunk) else {
            continue;
        };
        tail.push_str(s);
        while let Some(nl) = tail.find('\n') {
            let line: String = tail.drain(..=nl).collect();
            let line = line.trim_end_matches(['\r', '\n']);
            if line.is_empty() {
                continue;
            }
            let json: serde_json::Value = match serde_json::from_str(line) {
                Ok(v) => v,
                Err(_) => continue, // skip malformed; keep streaming
            };
            if let Some(err) = json.get("error").and_then(|v| v.as_str()) {
                let _ = tx.send(DraftMsg::Error(format!("ollama: {err}")));
                return;
            }
            if let Some(content) = json
                .get("message")
                .and_then(|m| m.get("content"))
                .and_then(|c| c.as_str())
                && !content.is_empty()
            {
                if tx.send(DraftMsg::Delta(content.to_string())).is_err() {
                    return;
                }
            }
            if json.get("done").and_then(|v| v.as_bool()).unwrap_or(false) {
                let _ = tx.send(DraftMsg::Done);
                return;
            }
        }
    }
    let _ = tx.send(DraftMsg::Done);
}

/// Scrub common LLM artifacts from a commit-message draft. Models —
/// especially smaller chat-tuned ones — like to:
///
/// 1. Open with a preamble: `Here is a possible commit message:`, `Below
///    is the commit message…`, `Sure — try this:`. Drop those leading
///    lines until we hit the actual message.
/// 2. Wrap the subject and / or body in `\`backticks\`` or `\`\`\``
///    code fences. Strip pair-wrapping backticks at line level.
/// 3. Add helpful "section labels" between the parts:
///    `Subject:`, `The body of the commit message could be:`, `Body:`.
///    Drop label-only lines; strip the `Subject:` prefix from a line
///    that has actual content after it.
/// 4. Pile on extra blank lines or stray-whitespace lines. Collapse 2+
///    consecutive blanks to a single one — vim/git both treat one
///    blank as the subject/body separator.
fn clean_draft(raw: &str) -> String {
    let preambles: &[&str] = &[
        "here is",
        "here's",
        "here are",
        "below is",
        "below are",
        "the following",
        "this is the",
        "this is a",
        "a possible",
        "sure",
        "okay",
        "of course",
        "certainly",
    ];
    let label_drop: &[&str] = &[
        "the body",
        "body:",
        "the subject",
        "the commit",
        "commit message:",
    ];

    let mut lines: Vec<String> = Vec::new();
    let mut started = false;
    for raw_line in raw.lines() {
        let trimmed = raw_line.trim().to_string();
        let lower = trimmed.to_ascii_lowercase();

        // Skip leading blanks + leading preamble lines until we hit
        // something that looks like the actual message.
        if !started {
            if trimmed.is_empty() {
                continue;
            }
            if preambles.iter().any(|p| lower.starts_with(p)) {
                continue;
            }
            started = true;
        }

        // Drop section-label lines anywhere in the output.
        if label_drop.iter().any(|p| lower.starts_with(p)) {
            continue;
        }

        // Drop empty bullet markers — `-`, `- `, `*`, `* `, `1.`,
        // `1. `. Chat-tuned models sometimes start a bullet, run out
        // of content, and emit just the marker before pivoting to a
        // paragraph. Better to drop than to ship a blank bullet.
        if matches!(
            trimmed.as_str(),
            "-" | "*" | "•"
        ) {
            continue;
        }
        let after_marker = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .or_else(|| trimmed.strip_prefix("• "))
            .map(str::trim)
            .unwrap_or(trimmed.as_str());
        if (trimmed.starts_with("- ") || trimmed.starts_with("* ") || trimmed.starts_with("• "))
            && after_marker.is_empty()
        {
            continue;
        }

        // Strip a leading `Subject:` / `subject -` style label, keeping
        // whatever follows it on the same line.
        let stripped_label =
            if let Some(rest) = trimmed.strip_prefix("Subject:").or_else(|| trimmed.strip_prefix("subject:")) {
                rest.trim().to_string()
            } else {
                trimmed
            };

        // Strip wrapping backticks. Triple-backticks first (code fence
        // markers usually live on their own line — drop them entirely),
        // then a single matched pair around the whole line.
        let mut text = stripped_label;
        if text == "```" || text.starts_with("```") && text.ends_with("```") && text.len() <= 6 {
            continue;
        }
        if text.starts_with('`') && text.ends_with('`') && text.len() >= 2 {
            text = text[1..text.len() - 1].trim().to_string();
        }

        lines.push(text);
    }

    // Collapse runs of blank lines down to a single blank — preserves
    // the subject/body separator without piling on noise.
    let mut out: Vec<String> = Vec::new();
    let mut prev_blank = false;
    for l in lines {
        let blank = l.is_empty();
        if blank && prev_blank {
            continue;
        }
        prev_blank = blank;
        out.push(l);
    }
    out.join("\n").trim_end().to_string()
}

/// Build the user-message prompt: a short `--stat` summary + a
/// **truncated** diff. Big diffs would otherwise slow llama3.1:8b's
/// prompt-processing step by an order of magnitude.
async fn build_commit_prompt(repo: &PathBuf) -> Result<String, String> {
    let stat = gitcmd::spawn_cmd("git")
        .args(["diff", "--cached", "--stat", "--no-color"])
        .current_dir(repo)
        .output()
        .await
        .map_err(|e| format!("spawn git diff --stat: {e}"))?;
    if !stat.status.success() {
        return Err(format!(
            "git diff --cached --stat failed: {}",
            String::from_utf8_lossy(&stat.stderr).trim()
        ));
    }
    let stat_text = String::from_utf8_lossy(&stat.stdout).trim().to_string();
    if stat_text.is_empty() {
        return Err("nothing staged".into());
    }

    let diff = gitcmd::spawn_cmd("git")
        .args(["diff", "--cached", "--no-color", "--no-ext-diff"])
        .current_dir(repo)
        .output()
        .await
        .map_err(|e| format!("spawn git diff: {e}"))?;
    if !diff.status.success() {
        return Err(format!(
            "git diff --cached failed: {}",
            String::from_utf8_lossy(&diff.stderr).trim()
        ));
    }
    let diff_text = String::from_utf8_lossy(&diff.stdout);
    let total_lines = diff_text.lines().count();
    // Per-file slice rather than naïve total truncation. A 12-file
    // commit with 2500 diff lines would otherwise spend the entire
    // budget on the alphabetically-first 2–3 files and the model
    // would never see the others. 50 lines/file × 12 files keeps
    // every file represented while holding the total prompt around
    // 5–8K tokens — fast enough for prompt-eval on llama3.1:8b.
    let (truncated, kept_lines, file_count) = truncate_diff_per_file(&diff_text, 50, 800);
    let trunc_note = if kept_lines < total_lines {
        format!(
            "\n\n(diff truncated: {kept_lines} of {total_lines} lines shown, \
             ~first 50 lines from each of {file_count} files - the file list \
             above covers every changed file, rely on it to make sure your \
             body mentions every area)"
        )
    } else {
        String::new()
    };

    Ok(format!(
        "Write a commit message for the staged change.\n\n\
         === FILES CHANGED ({}) ===\n\
         {stat_text}\n\n\
         === DIFF ===\n\
         ```diff\n{truncated}\n```{trunc_note}",
        stat_text.lines().count().saturating_sub(1) // last line of --stat is "N files changed, …"
    ))
}

/// Build the user-message prompt for `gh pr create`. Sources:
///   - `git log <remote_base>..<head>` for commit subjects.
///   - `git diff <remote_base>...<head> --stat` for the file list.
///
/// `remote_base` is `origin/<base>` (or whatever remote the base lives
/// on) — never the bare local ref. Without that, a local `main` that's
/// behind `origin/main` produces a wildly oversized "fake" diff that
/// includes commits already merged upstream. We fetch the base first
/// to make sure tracking is fresh; failures are non-fatal (offline use,
/// permission issues, etc.) — we proceed with whatever tracking we have.
/// Run a git subprocess and capture its stdout. Always pins stdin to
/// `/dev/null` so git can never block waiting on the parent's TTY.
/// kludge runs the terminal in raw mode while drafting; if git tried
/// to prompt for credentials or read input, it would freeze the
/// spawned task with zero visible feedback. Routing stdin to null
/// makes any such case fail fast with a clear stderr message instead.
async fn git_capture(repo: &PathBuf, args: &[&str]) -> Result<String, String> {
    let argline = args.join(" ");
    dlog("git_capture", format!("→ {argline}"));
    let out = gitcmd::spawn_cmd("git")
        .args(args)
        .current_dir(repo)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .await
        .map_err(|e| {
            dlog("git_capture", format!("spawn failed: {argline}: {e}"));
            format!("spawn git {argline}: {e}")
        })?;
    if !out.status.success() {
        dlog(
            "git_capture",
            format!("✗ {argline}: {}", String::from_utf8_lossy(&out.stderr).trim()),
        );
        return Err(format!(
            "git {argline} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    dlog("git_capture", format!("✓ {argline}: {} bytes", out.stdout.len()));
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

async fn build_pr_create_prompt(
    repo: &PathBuf,
    base: &str,
    head: &str,
) -> Result<String, String> {
    // Use whatever origin tracking already exists locally — don't
    // fetch here. Reasons:
    //   - `git fetch` over HTTPS can prompt for credentials. With
    //     kludge in raw-TTY mode and stdin inherited, that hangs the
    //     subprocess silently.
    //   - On a slow network it can take >10s, blocking the modal with
    //     no progress feedback.
    //   - Stale `origin/<base>` is still a much better baseline than
    //     the local-`<base>` we used to compare against (which could
    //     be way behind upstream and produce a 16K-line "fake diff").
    // If the user wants a current view they can `git fetch` from a
    // real terminal — same advice as for any other repo intelligence
    // tool.
    let remote_base = if base.contains('/') {
        base.to_string() // already qualified (`origin/main`, `upstream/develop`)
    } else {
        format!("origin/{base}")
    };
    let range = format!("{remote_base}...{head}");

    let log = git_capture(
        repo,
        &[
            "log",
            "--no-color",
            "--pretty=format:%h  %s",
            &format!("{remote_base}..{head}"),
        ],
    )
    .await?;
    if log.trim().is_empty() {
        return Err(format!(
            "no commits between {remote_base} and {head} - nothing to PR"
        ));
    }
    let log_text = log.trim().to_string();

    let stat_text = git_capture(
        repo,
        &["diff", "--stat", "--no-color", &range],
    )
    .await?
    .trim()
    .to_string();

    // NB: PR-create does *not* include the diff. For multi-commit
    // branches the cumulative diff can be 10K+ lines (we measured
    // 16,560 on a real workload) and llama3.1:8b's prompt-eval blows
    // past any reasonable timeout. The model writes a good description
    // from the commit log + per-file stat alone — diff would be noise
    // at that scale. Approve/Comment paths *do* sample the diff because
    // they're per-PR (single-commit-ish granularity in practice).
    Ok(format!(
        "Write a GitHub PR description for merging `{head}` -> `{base}`.\n\n\
         === COMMITS ON `{head}` (not yet on `{base}`) ===\n\
         {log_text}\n\n\
         === FILES CHANGED ===\n\
         {stat_text}\n\n\
         Use the commit subjects to narrate *what* was done and the file \
         list to show *where*. Group related changes in the body bullets."
    ))
}

/// Build the user-message prompt for **PR approval** drafts. Approvals
/// are short ("LGTM, here's why") and don't need to read every line —
/// the model just needs to know *what* is being approved. We pull
/// title + body + file list via `gh pr view --json` (one round-trip
/// instead of streaming the whole diff). Total prompt ~1–2 KB; primary
/// path on llama3.1:8b completes in a few seconds.
async fn build_pr_approve_prompt(
    repo: &PathBuf,
    number: u64,
) -> Result<String, String> {
    let out = gitcmd::spawn_cmd("gh")
        .args([
            "pr",
            "view",
            &number.to_string(),
            "--json",
            "title,body,files",
        ])
        .current_dir(repo)
        .output()
        .await
        .map_err(|e| format!("spawn gh pr view: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "gh pr view {number} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let json: serde_json::Value = serde_json::from_slice(&out.stdout)
        .map_err(|e| format!("gh pr view decode: {e}"))?;
    let title = json
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("(no title)");
    let body = json
        .get("body")
        .and_then(|v| v.as_str())
        .unwrap_or("(no description)")
        .trim();
    let files: Vec<String> = json
        .get("files")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|f| f.get("path").and_then(|p| p.as_str()))
                .map(|s| s.to_string())
                .collect()
        })
        .unwrap_or_default();
    let file_list = if files.is_empty() {
        "(no files)".to_string()
    } else {
        files.iter().map(|p| format!("- {p}")).collect::<Vec<_>>().join("\n")
    };
    Ok(format!(
        "Write a brief PR approval for PR #{number}.\n\n\
         === TITLE ===\n{title}\n\n\
         === DESCRIPTION ===\n{body}\n\n\
         === FILES CHANGED ({}) ===\n{file_list}",
        files.len()
    ))
}

/// Build the user-message prompt for **PR review comments**. Comments
/// are also short but benefit from some diff visibility so the model
/// can be specific. Sample tightly: 20 lines from each of up to ~10
/// files, capped at 300 total. Prompt ~3–5 KB; ~5–10 s on llama3.1:8b.
async fn build_pr_comment_prompt(
    repo: &PathBuf,
    number: u64,
) -> Result<String, String> {
    let diff = gitcmd::spawn_cmd("gh")
        .args(["pr", "diff", &number.to_string()])
        .current_dir(repo)
        .output()
        .await
        .map_err(|e| format!("spawn gh pr diff: {e}"))?;
    if !diff.status.success() {
        return Err(format!(
            "gh pr diff {number} failed: {}",
            String::from_utf8_lossy(&diff.stderr).trim()
        ));
    }
    let diff_text = String::from_utf8_lossy(&diff.stdout);
    let total_lines = diff_text.lines().count();
    if total_lines == 0 {
        return Err(format!("PR #{number}: empty diff"));
    }
    let (truncated, kept_lines, file_count) = truncate_diff_per_file(&diff_text, 20, 300);
    let trunc_note = if kept_lines < total_lines {
        format!(
            "\n\n(diff truncated: {kept_lines} of {total_lines} lines, \
             ~first 20 lines from each of {file_count} files - enough \
             to spot patterns, not enough to review every line)"
        )
    } else {
        String::new()
    };
    Ok(format!(
        "Write a brief review comment for PR #{number} based on the diff sample.\n\n\
         === PR #{number} DIFF SAMPLE ===\n\
         ```diff\n{truncated}\n```{trunc_note}"
    ))
}

/// Slice a unified diff so each `diff --git …` section contributes at
/// most `per_file` lines, with the whole thing capped at `total_cap`.
/// Returns `(truncated_diff, kept_line_count, file_count_seen)`.
///
/// This biases toward **coverage**: a 12-file commit always shows
/// every file's header + first hunk, instead of dumping all the budget
/// into the first 2–3 alphabetical files. Means the model can write a
/// body bullet per area without us blowing prompt-eval time on lines
/// it doesn't need to see.
fn truncate_diff_per_file(
    diff: &str,
    per_file: usize,
    total_cap: usize,
) -> (String, usize, usize) {
    let mut kept: Vec<&str> = Vec::new();
    let mut file_lines_taken = 0usize;
    let mut files = 0usize;
    let mut in_any_section = false;
    for line in diff.lines() {
        if line.starts_with("diff --git ") {
            files += 1;
            file_lines_taken = 0;
            in_any_section = true;
        }
        if !in_any_section {
            // Pre-first-section preamble (rare with `git diff`); fold
            // it in until we hit the first header.
        }
        if file_lines_taken < per_file {
            kept.push(line);
            file_lines_taken += 1;
        }
        if kept.len() >= total_cap {
            break;
        }
    }
    let kept_count = kept.len();
    (kept.join("\n"), kept_count, files)
}

fn classify(text: &str, seen_diff: bool) -> DiffKind {
    if !seen_diff {
        if text.starts_with("commit ")
            && text.len() > 7
            && text[7..].chars().next().map_or(false, |c| c.is_ascii_hexdigit())
        {
            return DiffKind::CommitHeader;
        }
        if text.starts_with("Author:")
            || text.starts_with("AuthorDate:")
            || text.starts_with("Commit:")
            || text.starts_with("CommitDate:")
            || text.starts_with("Date:")
            || text.starts_with("Merge:")
        {
            return DiffKind::CommitMeta;
        }
        if text.starts_with("    ") {
            return DiffKind::CommitBody;
        }
        if text.is_empty() {
            return DiffKind::Other;
        }
    }
    if text.starts_with("diff --git")
        || text.starts_with("index ")
        || text.starts_with("+++ ")
        || text.starts_with("--- ")
        || text.starts_with("new file")
        || text.starts_with("deleted file")
        || text.starts_with("rename ")
        || text.starts_with("similarity ")
        || text.starts_with("dissimilarity ")
        || text.starts_with("Binary files")
        || text.starts_with("old mode ")
        || text.starts_with("new mode ")
        || text.starts_with("copy ")
    {
        return DiffKind::FileHeader;
    }
    if text.starts_with("@@") {
        return DiffKind::HunkHeader;
    }
    if text.starts_with('+') {
        return DiffKind::Add;
    }
    if text.starts_with('-') {
        return DiffKind::Delete;
    }
    if text.starts_with(' ') || text.is_empty() {
        return DiffKind::Context;
    }
    DiffKind::Other
}

#[cfg(test)]
mod pr_meta_tests {
    use super::parse_pr_create_meta;

    #[test]
    fn extracts_base_and_head_from_template() {
        let raw = "# Base: develop\n# Head: feature/x\n#\n\nshort title\n\nbody.";
        assert_eq!(
            parse_pr_create_meta(raw),
            (Some("develop".into()), Some("feature/x".into()))
        );
    }

    #[test]
    fn missing_lines_return_none() {
        let raw = "short title\n\nbody.";
        assert_eq!(parse_pr_create_meta(raw), (None, None));
    }

    #[test]
    fn blank_value_treated_as_unset() {
        let raw = "# Base:   \n# Head: feature/x\n";
        assert_eq!(
            parse_pr_create_meta(raw),
            (None, Some("feature/x".into()))
        );
    }

    #[test]
    fn last_wins_when_duplicated() {
        // User accidentally duplicates the line — take whichever they
        // typed last (looks more "edited" intent-wise).
        let raw = "# Base: main\n# Base: release/v2\n# Head: x\n";
        assert_eq!(
            parse_pr_create_meta(raw),
            (Some("release/v2".into()), Some("x".into()))
        );
    }

    #[test]
    fn accepts_friendly_labels() {
        // New default form the template ships with.
        let raw = "# Merging into: main\n# From branch:  phase4\n\ntitle\n\nbody.";
        assert_eq!(
            parse_pr_create_meta(raw),
            (Some("main".into()), Some("phase4".into()))
        );
    }

    #[test]
    fn mixes_friendly_and_legacy() {
        // User started with the new template, then manually edited
        // using the old `# Head:` syntax. Should still work.
        let raw = "# Merging into: develop\n# Head: feature/x\n";
        assert_eq!(
            parse_pr_create_meta(raw),
            (Some("develop".into()), Some("feature/x".into()))
        );
    }

    #[test]
    fn the_commit_lines_are_not_meta() {
        let raw = super::pr_create_review_template(
            "feature/x",
            "main",
            &[
                "abc1234 Base: nope".into(),
                "def5678 From branch: nope".into(),
            ],
        );
        assert_eq!(
            raw,
            "# Merging into: main\n# From branch:  feature/x\n# Commits:\n\
             #   abc1234 Base: nope\n#   def5678 From branch: nope\n\n"
        );
        assert_eq!(
            parse_pr_create_meta(&format!("{raw}title\n")),
            (Some("main".into()), Some("feature/x".into()))
        );
    }
}

#[cfg(test)]
mod truncate_diff_tests {
    use super::truncate_diff_per_file;

    fn sample_diff() -> String {
        // Three files, each with a `diff --git` header and 8 body
        // lines (header + 7 contents) — enough to test per-file
        // slicing without contrived padding.
        let mut s = String::new();
        for name in ["a.rs", "b.rs", "c.rs"] {
            s.push_str(&format!("diff --git a/{name} b/{name}\n"));
            for i in 0..7 {
                s.push_str(&format!("+ {name} line {i}\n"));
            }
        }
        s
    }

    #[test]
    fn covers_every_file_within_per_file_cap() {
        let (out, kept, files) = truncate_diff_per_file(&sample_diff(), 4, 100);
        assert_eq!(files, 3);
        // 4 lines per file × 3 files = 12 lines kept.
        assert_eq!(kept, 12);
        // Every file's header survives — the whole point of per-file
        // truncation is "no file disappears entirely".
        assert!(out.contains("diff --git a/a.rs"));
        assert!(out.contains("diff --git a/b.rs"));
        assert!(out.contains("diff --git a/c.rs"));
    }

    #[test]
    fn total_cap_stops_early_but_keeps_started_files() {
        let (out, kept, files) = truncate_diff_per_file(&sample_diff(), 10, 9);
        // 9-line cap means we get 8 lines of file a (per-file cap = 10
        // but the per-file counter ticked the header into the budget
        // too) and the first line of file b before hitting the cap.
        assert!(kept <= 9);
        assert_eq!(files, 2);
        assert!(out.contains("diff --git a/a.rs"));
        assert!(out.contains("diff --git a/b.rs"));
    }
}

#[cfg(test)]
mod commit_clean_tests {
    use super::clean_draft;

    #[test]
    fn strips_real_world_preamble_and_backticks() {
        // Verbatim output the user pasted from a real llama3.1:8b run —
        // exactly the failure mode we want this to stop being painful.
        let raw = r#"Here is a possible commit message for the staged change:

`add ollama agent and chat pane features`



The body of the commit message could be:

`Add native ollama agent, which posts to a local ollama server's /api/chat endpoint and streams the response back as Token events. Also add features to the chat pane.`"#;
        let cleaned = clean_draft(raw);
        let expected = "add ollama agent and chat pane features\n\nAdd native ollama agent, which posts to a local ollama server's /api/chat endpoint and streams the response back as Token events. Also add features to the chat pane.";
        assert_eq!(cleaned, expected);
    }

    #[test]
    fn keeps_already_clean_message() {
        let raw = "fix: handle empty diff in commit drafter\n\nThe streamer used to hang when nothing was staged.";
        assert_eq!(clean_draft(raw), raw);
    }

    #[test]
    fn strips_code_fence_markers() {
        let raw = "```\nupdate readme\n```";
        assert_eq!(clean_draft(raw), "update readme");
    }

    #[test]
    fn collapses_runs_of_blank_lines() {
        let raw = "subject\n\n\n\nbody line 1\n\n\nbody line 2";
        assert_eq!(clean_draft(raw), "subject\n\nbody line 1\n\nbody line 2");
    }

    #[test]
    fn strips_subject_label() {
        let raw = "Subject: refactor commit drafter\n\nfaster streaming.";
        assert_eq!(
            clean_draft(raw),
            "refactor commit drafter\n\nfaster streaming."
        );
    }

    #[test]
    fn drops_empty_bullets() {
        // Real failure mode from llama3.1:8b on a 12-file commit: it
        // tries to start a bullet list, runs out of steam, and emits
        // just `- ` before pivoting to paragraphs.
        let raw = "add user keymap support and ollama integration\n\n- \n\n\nuser keymaps: optional file.\n\nollama agent: native.";
        assert_eq!(
            clean_draft(raw),
            "add user keymap support and ollama integration\n\nuser keymaps: optional file.\n\nollama agent: native."
        );
    }

    #[test]
    fn keeps_real_bullets() {
        // The opposite — make sure we don't nuke actual bullets with
        // content after them.
        let raw = "refactor commit drafter\n\n- speeds up by 5x\n- caps output at 400 tokens";
        assert_eq!(
            clean_draft(raw),
            "refactor commit drafter\n\n- speeds up by 5x\n- caps output at 400 tokens"
        );
    }
}

#[cfg(test)]
mod hunk_patch_tests {
    use super::DiffView;

    const TWO_FILES: &str = "\
diff --git a/foo.rs b/foo.rs
index aaa..bbb 100644
--- a/foo.rs
+++ b/foo.rs
@@ -1,3 +1,4 @@
 keep1
-rm1
+add1
 keep2
@@ -10,2 +11,3 @@
 keep3
+add2
 keep4
diff --git a/bar.rs b/bar.rs
index ccc..ddd 100644
--- a/bar.rs
+++ b/bar.rs
@@ -1,2 +1,3 @@
 keepA
+addA
 keepB
";

    fn build() -> DiffView {
        DiffView::new("test", TWO_FILES)
    }

    /// Move the cursor to the line whose text matches `needle`.
    /// Auto-unfolds any hunk it lands in so `current_hunk_patch`
    /// has stable semantics regardless of fold state.
    fn put_cursor_on(v: &mut DiffView, needle: &str) {
        let idx = v.lines.iter().position(|l| l.text.contains(needle)).unwrap();
        v.cursor = idx;
        v.folded.clear();
    }

    #[test]
    fn patch_for_first_hunk_of_first_file() {
        let mut v = build();
        put_cursor_on(&mut v, "@@ -1,3 +1,4 @@");
        let p = v.current_hunk_patch().unwrap();
        // Must include the foo.rs file header AND the first hunk.
        assert!(p.contains("diff --git a/foo.rs b/foo.rs"));
        assert!(p.contains("@@ -1,3 +1,4 @@"));
        assert!(p.contains("-rm1"));
        assert!(p.contains("+add1"));
        // Must NOT include the second hunk of foo.rs or bar.rs.
        assert!(!p.contains("@@ -10,2 +11,3 @@"));
        assert!(!p.contains("bar.rs"));
        assert!(!p.contains("addA"));
    }

    #[test]
    fn patch_for_second_hunk_skips_first_hunk_of_same_file() {
        let mut v = build();
        put_cursor_on(&mut v, "@@ -10,2 +11,3 @@");
        let p = v.current_hunk_patch().unwrap();
        // File header for foo.rs is present (so git apply knows which file).
        assert!(p.contains("diff --git a/foo.rs b/foo.rs"));
        assert!(p.contains("--- a/foo.rs"));
        assert!(p.contains("+++ b/foo.rs"));
        // Target hunk is present.
        assert!(p.contains("@@ -10,2 +11,3 @@"));
        assert!(p.contains("+add2"));
        // First hunk of the same file is NOT included.
        assert!(!p.contains("@@ -1,3 +1,4 @@"));
        assert!(!p.contains("-rm1"));
        // bar.rs is NOT included.
        assert!(!p.contains("bar.rs"));
    }

    #[test]
    fn patch_for_second_file_uses_its_own_header() {
        let mut v = build();
        put_cursor_on(&mut v, "@@ -1,2 +1,3 @@");
        let p = v.current_hunk_patch().unwrap();
        assert!(p.contains("diff --git a/bar.rs b/bar.rs"));
        assert!(p.contains("@@ -1,2 +1,3 @@"));
        assert!(p.contains("+addA"));
        // foo.rs file is NOT included.
        assert!(!p.contains("foo.rs"));
    }

    #[test]
    fn cursor_on_body_line_picks_owning_hunk() {
        let mut v = build();
        put_cursor_on(&mut v, "-rm1");
        let p = v.current_hunk_patch().unwrap();
        assert!(p.contains("@@ -1,3 +1,4 @@"));
        assert!(p.contains("-rm1"));
        assert!(!p.contains("@@ -10,2 +11,3 @@"));
    }

    #[test]
    fn cursor_outside_any_hunk_returns_none() {
        let mut v = build();
        // Put cursor on a `diff --git` line (a file header) — no
        // hunk under cursor, should refuse.
        put_cursor_on(&mut v, "diff --git a/bar.rs");
        assert!(v.current_hunk_patch().is_none());
    }
}

#[cfg(test)]
mod follow_root_tests {
    use super::*;
    use std::path::{Path, PathBuf};
    use std::sync::OnceLock;

    fn rt() -> tokio::runtime::Handle {
        static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
        RT.get_or_init(|| tokio::runtime::Runtime::new().unwrap())
            .handle()
            .clone()
    }

    fn scratch(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let d = std::env::temp_dir().join(format!("kludge-git-follow-{tag}-{nanos}"));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A repo `discover_repos` accepts: `.git/HEAD` plus one ref.
    fn fake_repo(at: &Path) {
        let refs = at.join(".git").join("refs").join("heads");
        std::fs::create_dir_all(&refs).unwrap();
        std::fs::write(at.join(".git").join("HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(refs.join("main"), "abc1234\n").unwrap();
    }

    fn tab(repos: &[&Path]) -> GitTab {
        let mut config = Config::default();
        config.git.repos = repos.iter().map(|p| p.display().to_string()).collect();
        GitTab::new(
            rt(),
            Arc::new(config),
            SessionCtx::new(std::env::temp_dir(), "sh".into()),
            Arc::new(review::viewed::mem::MemKv::default()),
        )
    }

    fn selected(t: &GitTab) -> Option<PathBuf> {
        t.current_repo().map(|r| r.path.clone())
    }

    #[test]
    fn follow_selects_a_configured_repo() {
        let d = scratch("existing");
        let (a, b) = (d.join("a"), d.join("b"));
        fake_repo(&a);
        fake_repo(&b);
        let mut t = tab(&[&a, &b]);
        assert_eq!(selected(&t), Some(a.clone()));
        t.follow_root(&b.join("src"));
        assert_eq!(selected(&t), Some(b.clone()));
        assert_eq!(t.repos.len(), 2, "no duplicate added");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn follow_adds_and_selects_an_unknown_repo_and_clears_the_error() {
        let d = scratch("unknown");
        let c = d.join("c");
        fake_repo(&c);
        let mut t = tab(&[]);
        assert!(t.error.is_some(), "no repos configured");
        t.follow_root(&c);
        assert_eq!(selected(&t), Some(c.clone()));
        assert!(t.error.is_none());
        assert_eq!(t.repos.len(), 1);
        // Following it again changes nothing.
        t.follow_root(&c);
        assert_eq!(t.repos.len(), 1);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn follow_outside_a_repo_leaves_the_selection_alone() {
        let d = scratch("outside");
        let a = d.join("a");
        fake_repo(&a);
        let plain = d.join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        let mut t = tab(&[&a]);
        t.follow_root(&plain);
        assert_eq!(selected(&t), Some(a.clone()));
        assert_eq!(t.repos.len(), 1);
        let _ = std::fs::remove_dir_all(d);
    }

    /// A session launched in `cwd` with `[git] repos = repos`.
    fn tab_in(cwd: &Path, repos: &[&Path]) -> GitTab {
        let mut config = Config::default();
        config.git.repos = repos.iter().map(|p| p.display().to_string()).collect();
        GitTab::new(
            rt(),
            Arc::new(config),
            SessionCtx::new(cwd.to_path_buf(), "sh".into()),
            Arc::new(review::viewed::mem::MemKv::default()),
        )
    }

    fn press(t: &mut GitTab, c: KeyCode) {
        t.handle_event(&Event::Key(crossterm::event::KeyEvent::new(
            c,
            crossterm::event::KeyModifiers::NONE,
        )));
    }

    /// Plan test 1: a cwd inside repo B with `[git] repos = [A]` opens on
    /// B, listed first and marked `(cwd)`.
    #[test]
    fn opens_on_the_cwd_repo_listed_first() {
        let d = scratch("cwd-b");
        let (a, b) = (d.join("a"), d.join("b"));
        fake_repo(&a);
        fake_repo(&b);
        std::fs::create_dir_all(b.join("src/deep")).unwrap();
        let t = tab_in(&b.join("src/deep"), &[&a]);
        assert_eq!(selected(&t), Some(b.clone()));
        assert_eq!(t.repos.len(), 2);
        assert_eq!(t.repos[0].path, b);
        assert!(t.repo_label(0).ends_with("(cwd)"), "{}", t.repo_label(0));
        assert!(!t.repo_label(1).contains("(cwd)"));
        assert!(t.error.is_none());
        // Configured already: selected where it is, nothing added.
        let t = tab_in(&b, &[&a, &b]);
        assert_eq!(selected(&t), Some(b.clone()));
        assert_eq!(t.repos.len(), 2);
        // No repos configured at all: the cwd repo, no error.
        let t = tab_in(&b, &[]);
        assert_eq!(selected(&t), Some(b.clone()));
        assert!(t.error.is_none());
        let _ = std::fs::remove_dir_all(d);
    }

    /// A cwd outside any repo opens on the first configured one, and the
    /// status line says why.
    #[test]
    fn outside_a_repo_opens_on_the_first_configured_one() {
        let d = scratch("cwd-out");
        let a = d.join("a");
        fake_repo(&a);
        let plain = d.join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        let t = tab_in(&plain, &[&a]);
        assert_eq!(selected(&t), Some(a.clone()));
        assert_eq!(t.repos.len(), 1);
        assert_eq!(
            t.last_status_msg.as_deref(),
            Some(format!("not a git repo: {}; showing a", plain.display()).as_str())
        );
        let _ = std::fs::remove_dir_all(d);
    }

    /// A repo picked from the dropdown sticks across a config reload;
    /// without a pick the reload goes back to the cwd's repo.
    #[test]
    fn an_explicit_dropdown_choice_is_kept() {
        let d = scratch("cwd-pick");
        let (a, b) = (d.join("a"), d.join("b"));
        fake_repo(&a);
        fake_repo(&b);
        let mut config = Config::default();
        config.git.repos = vec![a.display().to_string()];
        let config = Arc::new(config);
        let mut t = tab_in(&b, &[&a]);
        assert_eq!(selected(&t), Some(b.clone()));
        // `r` opens the dropdown on the current repo; `j` `Enter` picks A.
        press(&mut t, KeyCode::Char('r'));
        assert!(t.dropdown_open);
        press(&mut t, KeyCode::Char('j'));
        press(&mut t, KeyCode::Enter);
        assert_eq!(selected(&t), Some(a.clone()));
        t.config_changed(&config);
        assert_eq!(selected(&t), Some(a.clone()), "the choice sticks");
        assert_eq!(t.repos[0].path, b, "the cwd repo is still listed first");
        // No choice: a reload keeps (or returns to) the cwd repo.
        let mut t = tab_in(&b, &[&a]);
        t.config_changed(&config);
        assert_eq!(selected(&t), Some(b.clone()));
        let _ = std::fs::remove_dir_all(d);
    }

    /// A cwd in a linked worktree or a submodule (a `.git` gitlink file)
    /// resolves to that checkout, not the superproject / main tree.
    #[test]
    fn a_worktree_or_submodule_cwd_resolves_to_that_checkout() {
        let d = scratch("cwd-wt");
        let main = d.join("main");
        fake_repo(&main);
        // Linked worktree: `<wt>/.git` -> `main/.git/worktrees/wt`.
        let wt = d.join("wt");
        let wt_gitdir = main.join(".git/worktrees/wt");
        std::fs::create_dir_all(&wt_gitdir).unwrap();
        std::fs::write(wt_gitdir.join("HEAD"), "ref: refs/heads/feature\n").unwrap();
        std::fs::create_dir_all(wt.join("src")).unwrap();
        std::fs::write(wt.join(".git"), format!("gitdir: {}\n", wt_gitdir.display())).unwrap();
        let t = tab_in(&wt.join("src"), &[&main]);
        assert_eq!(selected(&t), Some(wt.clone()));
        assert_eq!(t.repos[0].path, wt);
        // Submodule: `main/sub/.git` -> `../.git/modules/sub` (relative).
        let sub = main.join("sub");
        let sub_gitdir = main.join(".git/modules/sub");
        std::fs::create_dir_all(&sub_gitdir).unwrap();
        std::fs::write(sub_gitdir.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::create_dir_all(sub.join("lib")).unwrap();
        std::fs::write(sub.join(".git"), "gitdir: ../.git/modules/sub\n").unwrap();
        let t = tab_in(&sub.join("lib"), &[&main]);
        assert_eq!(selected(&t), Some(sub.clone()));
        let _ = std::fs::remove_dir_all(d);
    }
}

#[cfg(test)]
mod poll_tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};
    use std::sync::OnceLock;

    fn rt() -> tokio::runtime::Handle {
        static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
        RT.get_or_init(|| tokio::runtime::Runtime::new().unwrap())
            .handle()
            .clone()
    }

    /// No repos, so nothing is dispatched behind the test's back; the
    /// error is cleared so `render` draws the full pane layout.
    fn idle_tab() -> GitTab {
        let mut t = GitTab::new(
            rt(),
            Arc::new(Config::default()),
            SessionCtx::new(std::env::temp_dir(), "sh".into()),
            Arc::new(review::viewed::mem::MemKv::default()),
        );
        t.error = None;
        t.diff.set("(diff)", "Loading...");
        t.in_flight = 1;
        t
    }

    fn diff_text(t: &GitTab) -> String {
        t.diff
            .lines
            .iter()
            .map(|l| l.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn queue_diff(t: &GitTab) {
        t.tx.send(GitOutcome::Diff {
            label: "abc1234".into(),
            body: "commit abc1234\n+added line".into(),
        })
        .unwrap();
    }

    #[test]
    fn poll_merges_a_queued_diff_without_a_render() {
        let mut t = idle_tab();
        queue_diff(&t);
        assert!(t.poll(), "a merged outcome asks for a redraw");
        assert_eq!(t.in_flight, 0);
        assert_ne!(diff_text(&t), "Loading...");
        assert!(diff_text(&t).contains("+added line"));
        assert!(!t.poll(), "nothing queued -> nothing to draw");
    }

    #[test]
    fn render_does_not_consume_a_queued_outcome() {
        let mut t = idle_tab();
        queue_diff(&t);
        let mut term = Terminal::new(TestBackend::new(120, 40)).unwrap();
        term.draw(|f| t.render(f, f.area())).unwrap();
        assert_eq!(t.in_flight, 1, "render left the outcome queued");
        assert_eq!(diff_text(&t), "Loading...");
        assert!(t.poll());
        assert!(diff_text(&t).contains("+added line"));
    }
}

#[cfg(test)]
mod layout_render_tests {
    use super::*;
    use crate::git::cmd::{Branch, Commit, FileStatus, Pr};
    use layout::{PaneCounts, layout_git};
    use ratatui::{Terminal, backend::TestBackend};
    use std::sync::OnceLock;

    fn rt() -> tokio::runtime::Handle {
        static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
        RT.get_or_init(|| tokio::runtime::Runtime::new().unwrap())
            .handle()
            .clone()
    }

    /// 6 files / 3 branches / 40 commits / 0 stashes / 2 PRs.
    fn populated() -> GitTab {
        let mut t = GitTab::new(
            rt(),
            Arc::new(Config::default()),
            SessionCtx::new(std::env::temp_dir(), "sh".into()),
            Arc::new(review::viewed::mem::MemKv::default()),
        );
        t.error = None;
        t.status = (0..6)
            .map(|i| FileStatus {
                path: format!("src/f{i}.rs"),
                kind: StatusKind::Modified,
                xy: (' ', 'M'),
            })
            .collect();
        t.branches = ["main", "dev", "topic"]
            .iter()
            .map(|n| Branch {
                name: (*n).into(),
                current: *n == "main",
                ..Branch::default()
            })
            .collect();
        t.commits = (0..40)
            .map(|i| Commit {
                sha_short: format!("{i:07x}"),
                subject: format!("commit {i}"),
                author: "a".into(),
                date: "2026-01-01".into(),
                ..Commit::default()
            })
            .collect();
        t.pr_pane.list = serde_json::from_str::<Vec<Pr>>(
            r#"[{"number":1,"title":"one"},{"number":2,"title":"two"}]"#,
        )
        .unwrap();
        t
    }

    /// Each pane's top-left / bottom-left border corners sit where
    /// `layout_git` put them, at both proportions.
    #[test]
    fn rendered_borders_match_layout_git() {
        let counts = PaneCounts {
            files: 6,
            branches: 3,
            commits: 40,
            stashes: 0,
            prs: 2,
        };
        for (w, h) in [(100u16, 30u16), (160, 50), (250, 65)] {
            let mut t = populated();
            let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
            term.draw(|f| t.render(f, f.area())).unwrap();
            let buf = term.backend().buffer().clone();
            // Header row, panes, footer row.
            let panes = Rect::new(0, 1, w, h - 2);
            let rects = layout_git(panes, counts, Some(layout::LeftPane::Files));
            for (i, r) in rects.iter().enumerate() {
                let top = buf[(r.x, r.y)].symbol().to_string();
                let bottom = buf[(r.x, r.y + r.height - 1)].symbol().to_string();
                assert_eq!(top, "\u{250c}", "{w}x{h} pane {i} top at {r:?}");
                assert_eq!(bottom, "\u{2514}", "{w}x{h} pane {i} bottom at {r:?}");
            }
            let text: String = (0..h)
                .map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>() + "\n")
                .collect();
            for needle in [
                " Status ",
                " Branches ",
                " Log ",
                " Stashes ",
                " PRs 2 ",
                "no stashes",
            ] {
                assert!(text.contains(needle), "{w}x{h} missing {needle:?}:\n{text}");
            }
            if (w, h) == (160, 50) {
                let hs: Vec<u16> = rects[..5].iter().map(|r| r.height).collect();
                // 48 rows of panes in fifths, the remainder to the
                // bottom panes.
                assert_eq!(hs, vec![9, 9, 10, 10, 10]);
                assert_eq!(rects[0].width, 60);
            }
        }
    }

    #[test]
    fn h_and_l_move_between_the_left_column_and_the_preview() {
        let mut t = populated();
        t.set_focus(Pane::Stashes);
        t.focus_right();
        assert!(t.focus == Pane::Diff);
        t.focus_left();
        assert!(t.focus == Pane::Stashes, "h returns to the last left pane");
        t.focus_left();
        assert!(t.focus == Pane::Stashes, "h in the left column stays put");
    }

    fn key(t: &mut GitTab, code: KeyCode) {
        t.handle_event(&Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
    }

    fn stashes(n: usize) -> Vec<crate::git::cmd::Stash> {
        (0..n)
            .map(|idx| crate::git::cmd::Stash {
                idx,
                branch: "main".into(),
                message: format!("wip {idx}"),
            })
            .collect()
    }

    #[test]
    fn j_past_the_last_log_row_enters_empty_stashes_then_prs() {
        let mut t = populated();
        t.set_focus(Pane::Log);
        t.log_cursor = 39;
        key(&mut t, KeyCode::Char('j'));
        assert_eq!(t.focus, Pane::Stashes, "empty Stashes are entered");
        assert_eq!(t.stash_cursor, 0);
        key(&mut t, KeyCode::Down);
        assert_eq!((t.focus, t.pr_pane.cursor), (Pane::Prs, 0));
        key(&mut t, KeyCode::Char('k'));
        assert_eq!((t.focus, t.stash_cursor), (Pane::Stashes, 0));
        key(&mut t, KeyCode::Up);
        assert_eq!((t.focus, t.log_cursor), (Pane::Log, 39), "last row of Log");
    }

    #[test]
    fn k_from_the_first_pr_lands_on_the_last_stash() {
        let mut t = populated();
        t.stash_pane = stashes(3);
        t.set_focus(Pane::Prs);
        t.pr_pane.cursor = 0;
        key(&mut t, KeyCode::Char('k'));
        assert_eq!((t.focus, t.stash_cursor), (Pane::Stashes, 2));
        // Inside a pane j/k just move.
        key(&mut t, KeyCode::Char('k'));
        assert_eq!((t.focus, t.stash_cursor), (Pane::Stashes, 1));
        // Status -> Branches at Status' last row, landing on row 0.
        t.set_focus(Pane::Status);
        t.status_cursor = 5;
        t.branch_cursor = 2;
        key(&mut t, KeyCode::Char('j'));
        assert_eq!((t.focus, t.branch_cursor), (Pane::Branches, 0));
        key(&mut t, KeyCode::Char('k'));
        assert_eq!((t.focus, t.status_cursor), (Pane::Status, 5));
    }

    fn draw(t: &mut GitTab, w: u16, h: u16) {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| t.render(f, f.area())).unwrap();
    }

    #[test]
    fn three_columns_move_left_right_by_cursor_row() {
        let mut t = populated();
        t.set_focus(Pane::Log);
        draw(&mut t, 250, 65);
        let rects = t.pane_rects();
        // Column 1: Branches / Log. Column 2: Status / Stashes / PRs.
        assert_eq!(rects[1].x, 0);
        assert_eq!(rects[2].x, 0);
        assert!(rects[0].x > 0, "Status is in column 2");
        assert_eq!(rects[3].x, rects[0].x);
        assert_eq!(rects[4].x, rects[0].x);
        assert!(rects[5].x > rects[4].x);
        // 40 commits want 42 of 63 rows: Branches (3) give 10 of their
        // 31, so Log starts at y 22 and its row 30 draws at screen row
        // 53, inside PRs' rect (the bottom third of column 2, from 43).
        t.log_cursor = 30;
        assert_eq!(t.focus_cursor_row(&rects), 53);
        let mut term = Terminal::new(TestBackend::new(250, 65)).unwrap();
        term.draw(|f| t.render(f, f.area())).unwrap();
        let buf = term.backend().buffer().clone();
        let row53: String = (0..rects[2].width).map(|x| buf[(x, 53)].symbol()).collect();
        assert!(row53.contains("commit 30"), "{row53:?}");
        assert!(rects[4].y <= 53 && 53 < rects[4].y + rects[4].height);
        key(&mut t, KeyCode::Right);
        assert_eq!(t.focus, Pane::Prs, "Right lands level with the cursor");
        key(&mut t, KeyCode::Char('l'));
        assert_eq!(t.focus, Pane::Diff);
        key(&mut t, KeyCode::Left);
        assert_eq!(t.focus, Pane::Status, "Preview cursor on its top row");
        key(&mut t, KeyCode::Char('h'));
        assert_eq!(t.focus, Pane::Branches, "Status' row is Branches' row");
        key(&mut t, KeyCode::Left);
        assert_eq!(t.focus, Pane::Branches, "column 1 is the left edge");
        // j/k stay in their column: Branches > Log; Status > Stashes > PRs.
        t.branch_cursor = 2;
        key(&mut t, KeyCode::Char('j'));
        assert_eq!((t.focus, t.log_cursor), (Pane::Log, 0));
        t.log_cursor = 39;
        key(&mut t, KeyCode::Char('j'));
        assert_eq!((t.focus, t.log_cursor), (Pane::Log, 0), "wraps within Log");
        t.set_focus(Pane::Status);
        t.status_cursor = 5;
        key(&mut t, KeyCode::Char('j'));
        assert_eq!(t.focus, Pane::Stashes);
        key(&mut t, KeyCode::Char('j'));
        assert_eq!(t.focus, Pane::Prs);
        key(&mut t, KeyCode::Char('k'));
        key(&mut t, KeyCode::Char('k'));
        assert_eq!((t.focus, t.status_cursor), (Pane::Status, 5));
    }

    #[test]
    fn under_180_cols_right_goes_to_the_preview() {
        let mut t = populated();
        t.set_focus(Pane::Log);
        draw(&mut t, 179, 50);
        key(&mut t, KeyCode::Right);
        assert_eq!(t.focus, Pane::Diff);
        key(&mut t, KeyCode::Left);
        assert_eq!(t.focus, Pane::Log);
    }

    #[test]
    fn focusing_side_panes_keeps_the_preview_source() {
        let mut t = populated();
        t.set_focus(Pane::Log);
        t.log_cursor = 3;
        key(&mut t, KeyCode::Char('j'));
        assert_eq!(t.preview_source, Some(PreviewSource::Log(4)));
        // (`B` / `Z` in the Log pane are bisect / the reflog: leave first.)
        key(&mut t, KeyCode::Char('O'));
        key(&mut t, KeyCode::Char('B'));
        key(&mut t, KeyCode::Char('j'));
        key(&mut t, KeyCode::Char('Z'));
        assert_eq!(t.preview_source, Some(PreviewSource::Log(4)));
        key(&mut t, KeyCode::Char('S'));
        assert_eq!(t.preview_source, Some(PreviewSource::Status(0)));
    }
}

#[cfg(test)]
mod review_tab_tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};
    use review::model::{Load, Side};
    use review::viewed::mem::MemKv;
    use std::path::Path;
    use std::sync::OnceLock;

    fn rt() -> tokio::runtime::Handle {
        static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
        RT.get_or_init(|| tokio::runtime::Runtime::new().unwrap())
            .handle()
            .clone()
    }

    fn git(dir: &Path, args: &[&str]) -> Option<String> {
        let out = std::process::Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// A repo with `a.txt` / `b.txt` committed; `None` without git.
    fn repo(tag: &str) -> Option<PathBuf> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let d = std::env::temp_dir().join(format!("kludge-git-review-{tag}-{nanos}"));
        std::fs::create_dir_all(&d).unwrap();
        git(&d, &["init", "-q", "-b", "main"])?;
        let body = |c: char| {
            (1..=40)
                .map(|i| format!("{c} line {i}\n"))
                .collect::<String>()
        };
        std::fs::write(d.join("a.txt"), body('a')).unwrap();
        std::fs::write(d.join("b.txt"), body('b')).unwrap();
        git(&d, &["add", "."])?;
        git(&d, &["commit", "-q", "-m", "init"])?;
        Some(d)
    }

    fn tab_on(dir: &Path, kv: Arc<dyn KvStore>) -> GitTab {
        let mut t = GitTab::new(
            rt(),
            Arc::new(Config::default()),
            SessionCtx::new(std::env::temp_dir(), "sh".into()),
            kv,
        );
        t.gh_program = "kludge-test-no-such-gh";
        t.follow_root(dir);
        t
    }

    fn wait(t: &mut GitTab, secs: u64, done: impl Fn(&GitTab) -> bool) -> bool {
        let end = Instant::now() + Duration::from_secs(secs);
        loop {
            t.poll();
            if done(t) {
                return true;
            }
            if Instant::now() > end {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn press(t: &mut GitTab, c: char) {
        t.handle_event(&Event::Key(KeyEvent::new(
            KeyCode::Char(c),
            KeyModifiers::NONE,
        )));
    }

    fn enter(t: &mut GitTab) {
        t.handle_event(&Event::Key(KeyEvent::new(
            KeyCode::Enter,
            KeyModifiers::NONE,
        )));
    }

    fn screen(t: &mut GitTab) -> String {
        let mut term = Terminal::new(TestBackend::new(120, 40)).unwrap();
        term.draw(|f| t.render(f, f.area())).unwrap();
        let buf = term.backend().buffer().clone();
        (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
                    + "\n"
            })
            .collect()
    }

    fn preview_text(t: &GitTab) -> String {
        t.diff
            .lines
            .iter()
            .map(|l| l.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The review view captures every key but types none: the shell's
    /// global leader chords run there (`allows_leader`), not while its
    /// `/` search or a popup has the keys.
    #[test]
    fn the_review_lets_the_global_leader_through() {
        let Some(d) = repo("review-leader") else {
            return;
        };
        let mut t = tab_on(&d, Arc::new(MemKv::default()));
        assert!(!t.captures_input() && !t.allows_leader());
        t.review = Some(review::ReviewUi::new(
            review::ReviewTarget::Commit("HEAD".into()),
            1,
            None,
        ));
        assert!(t.captures_input() && t.allows_leader());
        t.review.as_mut().unwrap().search = Some(String::new());
        assert!(!t.allows_leader(), "typing a search");
        t.review.as_mut().unwrap().search = None;
        t.dropdown_open = true;
        assert!(!t.allows_leader(), "a popup over it");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn preview_loads_the_head_commit_with_branches_focused() {
        let Some(d) = repo("preview-head") else {
            return;
        };
        let mut t = tab_on(&d, Arc::new(MemKv::default()));
        assert!(
            preview_text(&t).starts_with("loading "),
            "{}",
            preview_text(&t)
        );
        t.set_focus(Pane::Branches);
        let head = git(&d, &["rev-parse", "--short", "HEAD"]).unwrap();
        let ok = wait(&mut t, 10, |t| {
            t.diff.label().starts_with("show: ") && preview_text(t).contains("+a line 1")
        });
        assert!(ok, "{} | {}", t.diff.label(), preview_text(&t));
        assert!(t.diff.label().contains(head.trim()), "{}", t.diff.label());
        assert_eq!(t.focus, Pane::Branches);
        assert_eq!(t.preview_source, Some(PreviewSource::Log(0)));
        // Moving through Branches / Stashes / PRs leaves it.
        press(&mut t, 'j');
        press(&mut t, 'O');
        for _ in 0..30 {
            t.poll();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(t.pending_auto_diff.is_none());
        assert!(t.diff.label().contains(head.trim()), "{}", t.diff.label());
        assert!(preview_text(&t).contains("+a line 1"));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn empty_repo_previews_nothing() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let d = std::env::temp_dir().join(format!("kludge-git-empty-{nanos}"));
        std::fs::create_dir_all(&d).unwrap();
        if git(&d, &["init", "-q", "-b", "main"]).is_none() {
            return;
        }
        let mut t = tab_on(&d, Arc::new(MemKv::default()));
        t.set_focus(Pane::Branches);
        let ok = wait(&mut t, 10, |t| preview_text(t) == NOTHING_TO_PREVIEW);
        assert!(ok, "{:?} | {:?}", preview_text(&t), t.last_status_msg);
        assert!(t.commits.is_empty() && t.preview_source.is_none());
        let _ = std::fs::remove_dir_all(d);
    }

    fn review_ready(t: &GitTab) -> bool {
        t.review
            .as_ref()
            .is_some_and(|r| r.phase == review::Phase::Ready)
    }

    fn all_loaded(t: &GitTab) -> bool {
        review_ready(t)
            && t.review.as_ref().is_some_and(|r| {
                r.doc
                    .sections
                    .iter()
                    .all(|s| s.diff.as_ref().is_some_and(|d| d.hl_done))
            })
    }

    // 8. Preview pane follows the Status cursor, no review opened.
    #[test]
    fn preview_shows_the_cursor_file_and_follows_it() {
        let Some(d) = repo("preview") else { return };
        let edit = |c: char| {
            let mut v: Vec<String> = (1..=40).map(|i| format!("{c} line {i}\n")).collect();
            v[0] = format!("{c} changed\n");
            v.concat()
        };
        std::fs::write(d.join("a.txt"), edit('a')).unwrap();
        std::fs::write(d.join("b.txt"), edit('b')).unwrap();
        let mut t = tab_on(&d, Arc::new(MemKv::default()));
        assert!(wait(&mut t, 5, |t| t.status.len() == 2
            && t.diff.label() == "diff: a.txt"
            && t.diff.lines.iter().any(|l| l.text == "+a changed")));
        let s = screen(&mut t);
        assert!(s.contains("diff --git a/a.txt b/a.txt"), "{s}");
        assert!(s.contains("+a changed"), "{s}");
        // Unfolded: the hunk body is on screen, not just its header.
        assert!(s.contains("-a line 1") && s.contains(" a line 2"), "{s}");
        press(&mut t, 'j');
        assert!(wait(&mut t, 5, |t| t.diff.label() == "diff: b.txt"
            && t.diff.lines.iter().any(|l| l.text == "+b changed")));
        assert!(screen(&mut t).contains("+b changed"));
        assert!(
            t.review.is_none(),
            "moving the cursor never opens the review"
        );
        let _ = std::fs::remove_dir_all(d);
    }

    // 9. PR pane.
    #[test]
    fn pr_list_json_parses_with_check_status() {
        let json = br#"[{"number":7,"title":"Add x","author":{"login":"ann"},"headRefName":"x","baseRefName":"main","headRefOid":"abc",
            "statusCheckRollup":[{"__typename":"CheckRun","status":"COMPLETED","conclusion":"SUCCESS"}]},
            {"number":8,"title":"Fix y","author":{"login":"bob"},"headRefName":"y","statusCheckRollup":[
            {"__typename":"CheckRun","status":"IN_PROGRESS","conclusion":""}]},
            {"number":9,"title":"Z","author":{"login":"c"},"headRefName":"z","statusCheckRollup":[
            {"__typename":"StatusContext","state":"FAILURE"}]},
            {"number":10,"title":"W","author":{"login":"d"},"headRefName":"w","statusCheckRollup":[]}]"#;
        let prs = gitcmd::parse_pr_list(json).unwrap();
        assert_eq!(prs.len(), 4);
        assert_eq!(
            (
                prs[0].number,
                prs[0].base_ref.as_str(),
                prs[0].head_oid.as_str()
            ),
            (7, "main", "abc")
        );
        let checks: Vec<&str> = prs
            .iter()
            .map(|p| gitcmd::check_summary(&p.checks))
            .collect();
        assert_eq!(checks, ["pass", "pend", "fail", "-"]);
    }

    #[test]
    fn missing_gh_is_one_line_and_does_not_hang() {
        let Some(d) = repo("nogh") else { return };
        let mut t = tab_on(&d, Arc::new(MemKv::default()));
        let start = Instant::now();
        assert!(wait(&mut t, 5, |t| t.pr_pane.error.is_some()));
        assert!(start.elapsed() < Duration::from_secs(2));
        let e = t.pr_pane.error.clone().unwrap();
        assert!(e.starts_with("gh not found"), "{e}");
        assert!(!e.contains('\n'));
        assert!(screen(&mut t).contains("gh not found"));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn pr_refresh_is_throttled() {
        let now = Instant::now();
        assert!(pr_refresh_due(None, now, false, false));
        assert!(!pr_refresh_due(Some(now), now, false, false));
        assert!(pr_refresh_due(Some(now), now, true, false));
        assert!(
            !pr_refresh_due(None, now, true, true),
            "never while one is running"
        );
        assert!(pr_refresh_due(
            Some(now),
            now + Duration::from_secs(61),
            false,
            false
        ));

        let Some(d) = repo("throttle") else { return };
        let mut t = tab_on(&d, Arc::new(MemKv::default()));
        assert!(wait(&mut t, 5, |t| t.pr_pane.error.is_some() && t.in_flight == 0));
        let last = t.pr_pane.last;
        t.dispatch(GitOp::Refresh);
        assert_eq!(
            t.pr_pane.last, last,
            "a refresh inside the minute doesn't re-run gh"
        );
        assert!(!t.pr_pane.fetching);
        press(&mut t, 'R');
        assert!(t.pr_pane.fetching, "R forces it");
        let _ = std::fs::remove_dir_all(d);
    }

    // 10. Render / poll split for review results.
    #[test]
    fn review_diff_merges_in_poll_not_render() {
        let mut t = GitTab::new(
            rt(),
            Arc::new(Config::default()),
            SessionCtx::new(std::env::temp_dir(), "sh".into()),
            Arc::new(MemKv::default()),
        );
        t.error = None;
        let mut ui = ReviewUi::new(ReviewTarget::Commit("abc".into()), 5, None);
        ui.apply_listing(Listing {
            files: vec![FileEntry {
                status: 'M',
                path: "x.rs".into(),
                old_path: None,
                added: Some(1),
                deleted: Some(1),
                binary: false,
                old: Side::Blob("1".into()),
                new: Side::Blob("2".into()),
                old_mode: "100644".into(),
                new_mode: "100644".into(),
            }],
            viewed: None,
            range: None,
        });
        let _ = ui.take_wanted();
        t.review = Some(ui);
        let d = Arc::new(FileDiff::compute(Arc::from("a\n"), Arc::from("b\n")));
        t.tx.send(GitOutcome::ReviewDiffs {
            token: 5,
            diffs: vec![(0, 0, Ok(d))],
        })
        .unwrap();
        t.in_flight = 1;
        let _ = screen(&mut t);
        assert!(
            t.review.as_ref().unwrap().doc.sections[0].diff.is_none(),
            "render left it queued"
        );
        assert_eq!(t.in_flight, 1);
        assert!(t.poll());
        assert!(t.review.as_ref().unwrap().doc.sections[0].diff.is_some());
        assert!(screen(&mut t).contains("+ b"));
    }

    // 6. Viewed marks persist across a reopen and reset per target.
    #[test]
    fn viewed_marks_persist_and_are_per_target() {
        let Some(d) = repo("viewed") else { return };
        std::fs::write(d.join("a.txt"), "a2\n").unwrap();
        std::fs::write(d.join("b.txt"), "b2\n").unwrap();
        git(&d, &["commit", "-qam", "change both"]).unwrap();
        let kv: Arc<MemKv> = Arc::new(MemKv::default());
        let mut t = tab_on(&d, kv.clone());
        assert!(wait(&mut t, 5, |t| t.commits.len() == 2));
        press(&mut t, 'L');
        enter(&mut t);
        assert!(wait(&mut t, 5, review_ready));
        press(&mut t, 'm');
        assert!(t.review.as_ref().unwrap().viewed.contains("a.txt"));
        assert_eq!(
            t.review.as_ref().unwrap().current_section(),
            1,
            "v advanced to b.txt"
        );
        press(&mut t, 'q');
        assert!(t.review.is_none());
        enter(&mut t);
        assert!(wait(&mut t, 5, review_ready));
        assert!(
            t.review.as_ref().unwrap().viewed.contains("a.txt"),
            "same target keeps its marks"
        );
        press(&mut t, 'q');
        // A fresh session reads them back from KV.
        let key = review::viewed::key(
            &t.current_repo().unwrap().path,
            &t.commits[0].sha_short.clone().pipe_id(),
        );
        let end = Instant::now() + Duration::from_secs(5);
        while kv.get(review::viewed::TABLE, &key).unwrap().is_none() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
        let mut t2 = tab_on(&d, kv.clone());
        assert!(wait(&mut t2, 5, |t| t.commits.len() == 2));
        press(&mut t2, 'L');
        enter(&mut t2);
        assert!(wait(&mut t2, 5, review_ready));
        assert!(
            t2.review.as_ref().unwrap().viewed.contains("a.txt"),
            "loaded from KV"
        );
        press(&mut t2, 'q');
        // A different target starts clean.
        press(&mut t2, 'j');
        enter(&mut t2);
        assert!(wait(&mut t2, 5, review_ready));
        assert!(t2.review.as_ref().unwrap().viewed.is_empty());
        let _ = std::fs::remove_dir_all(d);
    }

    trait PipeId {
        fn pipe_id(self) -> String;
    }
    impl PipeId for String {
        fn pipe_id(self) -> String {
            ReviewTarget::Commit(self).id()
        }
    }

    /// `a.txt` / `b.txt` modified, `c.txt` untracked, the tab settled on
    /// the three Status rows.
    fn three_changes(tag: &str) -> Option<(PathBuf, GitTab)> {
        let d = repo(tag)?;
        std::fs::write(d.join("a.txt"), "a changed\n").unwrap();
        std::fs::write(d.join("b.txt"), "b changed\n").unwrap();
        std::fs::write(d.join("c.txt"), "c\n").unwrap();
        let mut t = tab_on(&d, Arc::new(MemKv::default()));
        assert!(wait(&mut t, 60, |t| t.status.len() == 3 && t.settled()));
        Some((d, t))
    }

    fn staged_names(d: &Path) -> Vec<String> {
        let mut v: Vec<String> = git(d, &["diff", "--cached", "--name-only"])
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect();
        v.sort();
        v
    }

    fn press_mod(t: &mut GitTab, c: char, m: KeyModifiers) {
        t.handle_event(&Event::Key(KeyEvent::new(KeyCode::Char(c), m)));
    }

    fn review_msg(t: &GitTab) -> String {
        t.review
            .as_ref()
            .and_then(|r| r.message.clone())
            .unwrap_or_default()
    }

    fn review_paths(t: &GitTab) -> Vec<String> {
        t.review.as_ref().map_or(Vec::new(), |r| {
            r.doc
                .sections
                .iter()
                .map(|s| s.entry.path.clone())
                .collect()
        })
    }

    /// Settled, and the review (if any) listed.
    fn idle(t: &GitTab) -> bool {
        t.settled()
            && t.review
                .as_ref()
                .is_none_or(|r| r.phase == review::Phase::Ready)
    }

    const ALL: [&str; 3] = ["a.txt", "b.txt", "c.txt"];

    /// `+` stages everything and says how much, `U` unstages it, the
    /// Status title counts follow; SHIFT-tagged and `=`-with-SHIFT
    /// spellings of `+` work too.
    #[test]
    fn plus_and_u_stage_and_unstage_all_in_the_status_pane() {
        let Some((d, mut t)) = three_changes("plus") else {
            return;
        };
        press(&mut t, '+');
        assert!(wait(&mut t, 60, idle));
        assert_eq!(staged_names(&d), ALL);
        assert_eq!(t.last_status_msg.as_deref(), Some("staged all (3 files)"));
        assert!(
            t.status_title(80)
                .contains("staged 3 | unstaged 0 | untracked 0")
        );

        press_mod(&mut t, 'U', KeyModifiers::SHIFT);
        assert!(wait(&mut t, 60, idle));
        assert!(staged_names(&d).is_empty());
        assert_eq!(t.last_status_msg.as_deref(), Some("unstaged all"));
        assert!(t.status_title(80).contains("staged 0 | unstaged 2 | untracked 1"));

        press_mod(&mut t, '+', KeyModifiers::SHIFT);
        assert!(wait(&mut t, 60, idle));
        assert_eq!(staged_names(&d), ALL, "+ with SHIFT");
        press(&mut t, 'U');
        assert!(wait(&mut t, 60, idle));
        press_mod(&mut t, '=', KeyModifiers::SHIFT);
        assert!(wait(&mut t, 60, idle));
        assert_eq!(staged_names(&d), ALL, "= with SHIFT is +");
        let _ = std::fs::remove_dir_all(d);
    }

    /// `U` in a repo with no commit yet (no HEAD to restore from).
    #[test]
    fn u_unstages_all_before_the_first_commit() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let d = std::env::temp_dir().join(format!("kludge-git-unborn-{nanos}"));
        std::fs::create_dir_all(&d).unwrap();
        if git(&d, &["init", "-q", "-b", "main"]).is_none() {
            return;
        }
        std::fs::write(d.join("x.txt"), "x\n").unwrap();
        git(&d, &["add", "x.txt"]).unwrap();
        let mut t = tab_on(&d, Arc::new(MemKv::default()));
        assert!(wait(&mut t, 60, |t| t.status.len() == 1 && t.settled()));
        press(&mut t, 'U');
        assert!(wait(&mut t, 60, idle));
        assert!(staged_names(&d).is_empty(), "{:?}", t.last_status_msg);
        assert_eq!(t.last_status_msg.as_deref(), Some("unstaged all"));
        let _ = std::fs::remove_dir_all(d);
    }

    /// The review over the work tree stages whole files from the list
    /// (`s` / `u`) and everything from either column (`+` / `U`), then
    /// re-lists itself and refreshes Status; a commit review refuses.
    #[test]
    fn the_review_stages_whole_files_and_everything() {
        let Some((d, mut t)) = three_changes("review-files") else {
            return;
        };
        enter(&mut t);
        assert!(wait(&mut t, 60, |t| review_ready(t) && idle(t)));
        assert_eq!(
            t.review.as_ref().unwrap().target,
            ReviewTarget::Worktree { staged: false }
        );
        assert_eq!(review_paths(&t), ALL);
        press(&mut t, 'h');
        assert_eq!(t.review.as_ref().unwrap().focus, review::Focus::List);
        assert!(screen(&mut t).contains("s/u stage file"));

        // `s` on the list's first file: that file, whole.
        press(&mut t, 's');
        assert!(wait(&mut t, 60, |t| idle(t) && review_paths(t).len() == 2));
        assert_eq!(staged_names(&d), ["a.txt"]);
        let ui = t.review.as_ref().unwrap();
        assert_eq!(ui.focus, review::Focus::List, "the list keeps the keys");
        assert_eq!(ui.list_cursor, 0, "the same row: the next file");
        assert_eq!(review_paths(&t), ["b.txt", "c.txt"]);
        assert_eq!(review_msg(&t), "staged a.txt");
        assert!(
            t.status_title(80)
                .contains("staged 1 | unstaged 1 | untracked 1")
        );

        // `+` stages the rest; the unstaged review is empty.
        press(&mut t, '+');
        assert!(wait(&mut t, 60, |t| idle(t) && review_paths(t).is_empty()));
        assert_eq!(staged_names(&d), ALL);
        assert_eq!(review_msg(&t), "staged all (3 files)");
        assert!(t.status_title(80).contains("staged 3 | unstaged 0 | untracked 0"));

        // An emptied review still answers `U` / `+`.
        press_mod(&mut t, 'U', KeyModifiers::SHIFT);
        assert!(wait(&mut t, 60, |t| idle(t) && review_paths(t).len() == 3));
        assert!(staged_names(&d).is_empty());
        press(&mut t, '+');
        assert!(wait(&mut t, 60, |t| idle(t) && review_paths(t).is_empty()));
        assert_eq!(staged_names(&d), ALL);

        // The staged review: `u` in the list unstages that file, `U` in
        // the diff everything.
        press(&mut t, 'q');
        enter(&mut t);
        assert!(wait(&mut t, 60, |t| review_ready(t) && idle(t)));
        assert_eq!(
            t.review.as_ref().unwrap().target,
            ReviewTarget::Worktree { staged: true }
        );
        press(&mut t, 'h');
        press(&mut t, 'u');
        assert!(wait(&mut t, 60, |t| idle(t) && review_paths(t).len() == 2));
        assert_eq!(staged_names(&d), ["b.txt", "c.txt"]);
        assert_eq!(review_msg(&t), "unstaged a.txt");
        press(&mut t, 'l');
        assert_eq!(t.review.as_ref().unwrap().focus, review::Focus::Diff);
        press_mod(&mut t, 'U', KeyModifiers::SHIFT);
        assert!(wait(&mut t, 60, |t| idle(t) && review_paths(t).is_empty()));
        assert!(staged_names(&d).is_empty());
        assert_eq!(review_msg(&t), "unstaged all");
        assert!(
            t.status_title(80)
                .contains("staged 0 | unstaged 2 | untracked 1")
        );

        // A commit review: the keys say why they do nothing.
        press(&mut t, 'q');
        press(&mut t, 'L');
        enter(&mut t);
        assert!(wait(&mut t, 60, |t| review_ready(t) && idle(t)));
        for c in ['+', 'U'] {
            press(&mut t, c);
            assert!(review_msg(&t).contains("work-tree reviews only"), "{c}");
        }
        press(&mut t, 'h');
        press(&mut t, 's');
        assert!(review_msg(&t).contains("work-tree reviews only"));
        assert!(wait(&mut t, 60, idle));
        assert!(staged_names(&d).is_empty());
        let _ = std::fs::remove_dir_all(d);
    }

    // End to end: Enter on a Status file, J, s stages that hunk.
    #[test]
    fn staging_a_hunk_from_the_review_updates_the_index() {
        let Some(d) = repo("stage") else { return };
        let mut body: Vec<String> = (1..=40).map(|i| format!("a line {i}\n")).collect();
        body[4] = "a CHANGED 5\n".into();
        body[34] = "a CHANGED 35\n".into();
        std::fs::write(d.join("a.txt"), body.concat()).unwrap();
        let mut t = tab_on(&d, Arc::new(MemKv::default()));
        assert!(wait(&mut t, 5, |t| t.status.len() == 1));
        enter(&mut t);
        assert!(wait(&mut t, 5, all_loaded));
        assert_eq!(
            t.review.as_ref().unwrap().target,
            ReviewTarget::Worktree { staged: false }
        );
        press(&mut t, 'J');
        press(&mut t, 's');
        assert!(wait(&mut t, 5, |t| {
            t.review
                .as_ref()
                .is_some_and(|r| r.message.as_deref() == Some("hunk staged"))
        }));
        let cached = git(&d, &["diff", "--cached"]).unwrap();
        assert!(
            cached.contains("+a CHANGED 5") && !cached.contains("CHANGED 35"),
            "{cached}"
        );
        // The file was re-listed and re-diffed: one hunk left unstaged.
        assert!(wait(&mut t, 5, |t| {
            t.review.as_ref().is_some_and(|r| {
                r.doc.sections[0]
                    .shape
                    .as_ref()
                    .is_some_and(|s| s.hunks.len() == 1)
            })
        }));
        let _ = std::fs::remove_dir_all(d);
    }

    // Phase 3: `t` is remembered across reviews in the same session.
    #[test]
    fn split_choice_persists_across_reviews_in_a_session() {
        let Some(d) = repo("split") else { return };
        std::fs::write(d.join("a.txt"), "changed\n").unwrap();
        let mut t = tab_on(&d, Arc::new(MemKv::default()));
        assert!(wait(&mut t, 5, |t| t.status.len() == 1));
        enter(&mut t);
        assert!(wait(&mut t, 5, review_ready));
        assert!(!t.review.as_ref().unwrap().split);
        press(&mut t, 't');
        assert!(t.review.as_ref().unwrap().split);
        // 120 wide: the diff column is 84, so split falls back.
        assert!(screen(&mut t).contains("split (needs 120 cols)"));
        press(&mut t, 'q');
        assert!(t.review.is_none());
        press(&mut t, 'L');
        enter(&mut t);
        assert!(wait(&mut t, 5, review_ready));
        assert!(t.review.as_ref().unwrap().split, "a new review keeps split");
        press(&mut t, 't');
        press(&mut t, 'q');
        press(&mut t, 'S');
        enter(&mut t);
        assert!(wait(&mut t, 5, review_ready));
        assert!(!t.review.as_ref().unwrap().split, "and unified again");
        // A different session (tab) starts unified.
        let t2 = tab_on(&d, Arc::new(MemKv::default()));
        assert!(!t2.review_split);
        let _ = std::fs::remove_dir_all(d);
    }

    // 11. A 200-file target lists fast and only the visible files diff.
    fn big_repo() -> Option<(PathBuf, String)> {
        let d = repo("big")?;
        for i in 0..200 {
            std::fs::write(
                d.join(format!("f{i:03}.txt")),
                format!("one\ntwo {i}\nthree\n"),
            )
            .unwrap();
        }
        git(&d, &["add", "."])?;
        git(&d, &["commit", "-q", "-m", "files"])?;
        for i in 0..200 {
            std::fs::write(
                d.join(format!("f{i:03}.txt")),
                format!("one\nTWO {i}\nthree\n"),
            )
            .unwrap();
        }
        git(&d, &["commit", "-qam", "touch all"])?;
        let sha = git(&d, &["rev-parse", "HEAD"])?.trim().to_string();
        Some((d, sha))
    }

    #[test]
    fn two_hundred_files_list_under_50ms_and_diff_lazily() {
        let Some((d, sha)) = big_repo() else { return };
        let target = ReviewTarget::Commit(sha);
        let mut best = Duration::MAX;
        let mut files = Vec::new();
        for _ in 0..3 {
            let t0 = Instant::now();
            files = rt().block_on(review::diff::list(&d, &target)).unwrap();
            best = best.min(t0.elapsed());
        }
        eprintln!("200-file listing: {best:?}");
        assert_eq!(files.len(), 200);
        assert!(
            files
                .iter()
                .all(|f| f.added == Some(1) && f.deleted == Some(1))
        );
        assert!(best < Duration::from_millis(250), "listing took {best:?} (budget is 50 ms on an idle machine; 250 keeps a loaded one from flaking)");

        let mut t = tab_on(&d, Arc::new(MemKv::default()));
        assert!(wait(&mut t, 5, |t| !t.commits.is_empty()));
        press(&mut t, 'L');
        enter(&mut t);
        assert!(wait(&mut t, 5, review_ready));
        let requested = |t: &GitTab| {
            t.review
                .as_ref()
                .unwrap()
                .doc
                .sections
                .iter()
                .filter(|s| s.diff.is_some() || matches!(s.load, Load::Requested(_)))
                .count()
        };
        assert_eq!(requested(&t), 3, "the selection and its neighbours only");
        let _ = screen(&mut t);
        // Only the first file is open: the collapsed headers on screen
        // ask for nothing.
        assert!(wait(&mut t, 5, |t| t.in_flight == 0));
        let _ = screen(&mut t);
        assert_eq!(requested(&t), 3, "collapsed files are not diffed");
        // Every file open (`zR`): what is on screen is diffed.
        press(&mut t, 'z');
        press(&mut t, 'R');
        assert!(wait(&mut t, 5, |t| t.in_flight == 0 && requested(t) > 3));
        let _ = screen(&mut t);
        let n = requested(&t);
        assert!(n < 20, "only what's on screen diffed eagerly: {n}");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_20k_row_review_renders_only_its_window() {
        let mut t = GitTab::new(
            rt(),
            Arc::new(Config::default()),
            SessionCtx::new(std::env::temp_dir(), "sh".into()),
            Arc::new(MemKv::default()),
        );
        t.error = None;
        let mut ui = ReviewUi::new(ReviewTarget::Commit("abc".into()), 1, None);
        ui.apply_listing(Listing {
            files: vec![FileEntry {
                status: 'A',
                path: "big.txt".into(),
                old_path: None,
                added: None,
                deleted: None,
                binary: false,
                old: Side::Empty,
                new: Side::Blob("2".into()),
                old_mode: "000000".into(),
                new_mode: "100644".into(),
            }],
            viewed: None,
            range: None,
        });
        let _ = ui.take_wanted();
        let big: String = (0..20_000).map(|i| format!("row {i}\n")).collect();
        let d = Arc::new(FileDiff::compute(Arc::from(""), Arc::from(big)));
        ui.merge_diffs(vec![(0, 0, Ok(d))]);
        t.review = Some(ui);
        for _ in 0..500 {
            press(&mut t, 'j');
        }
        let before = t.review.as_ref().unwrap().doc.built.get();
        let s = screen(&mut t);
        let built = t.review.as_ref().unwrap().doc.built.get() - before;
        assert!(built <= 40, "rendered {built} rows");
        assert!(s.contains("row 499"), "{s}");
    }
}

/// Release-mode measurement probes for the review view. Not gates:
/// `CARGO_TARGET_DIR=target/probe cargo test --release -p kludge-tab-git
/// probe_ -- --ignored --nocapture --test-threads=1`.
#[cfg(test)]
mod review_probes {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};
    use review::viewed::mem::MemKv;
    use std::path::Path;
    use std::sync::OnceLock;

    fn rt() -> tokio::runtime::Handle {
        static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
        RT.get_or_init(|| tokio::runtime::Runtime::new().unwrap())
            .handle()
            .clone()
    }

    fn git(dir: &Path, args: &[&str]) -> Option<String> {
        let out = std::process::Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    }

    fn tab_on(dir: &Path) -> GitTab {
        let mut t = GitTab::new(
            rt(),
            Arc::new(Config::default()),
            SessionCtx::new(std::env::temp_dir(), "sh".into()),
            Arc::new(MemKv::default()),
        );
        t.gh_program = "kludge-test-no-such-gh";
        t.follow_root(dir);
        let end = Instant::now() + Duration::from_secs(10);
        while (t.in_flight > 0 || t.status.is_empty() && t.commits.is_empty())
            && Instant::now() < end
        {
            t.poll();
            std::thread::sleep(Duration::from_millis(2));
        }
        t
    }

    fn draw(term: &mut Terminal<TestBackend>, t: &mut GitTab) {
        term.draw(|f| t.render(f, f.area())).unwrap();
    }

    fn loaded(t: &GitTab, n: usize) -> bool {
        t.review.as_ref().is_some_and(|r| {
            r.phase == review::Phase::Ready
                && r.doc.sections.iter().take(n).all(|s| s.diff.is_some())
        })
    }

    fn colored(t: &GitTab, n: usize) -> bool {
        t.review.as_ref().is_some_and(|r| {
            r.phase == review::Phase::Ready
                && r.doc
                    .sections
                    .iter()
                    .take(n)
                    .all(|s| s.diff.as_ref().is_some_and(|d| d.hl_done))
        })
    }

    fn rss_kb() -> u64 {
        let out = std::process::Command::new("ps")
            .args(["-o", "rss=", "-p", &std::process::id().to_string()])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout)
            .trim()
            .parse()
            .unwrap_or(0)
    }

    /// Status refresh on this repo: `select_repo` (which clears the
    /// panes and dispatches `GitOp::Refresh`) until branches and the log
    /// are back. Median of 15.
    #[test]
    #[ignore]
    fn probe_refresh_time_kludge_repo() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .unwrap();
        let mut t = tab_on(&root);
        let idx = t.repo_idx.unwrap();
        let mut times = Vec::new();
        let mut panes = Vec::new();
        for _ in 0..15 {
            let t0 = Instant::now();
            t.select_repo(idx);
            let mut panes_at = None;
            while t.commits.is_empty() || t.branches.is_empty() {
                t.poll();
                if panes_at.is_none() && !t.branches.is_empty() {
                    panes_at = Some(t0.elapsed().as_secs_f64() * 1000.0);
                }
                std::thread::sleep(Duration::from_micros(200));
            }
            let all = t0.elapsed().as_secs_f64() * 1000.0;
            times.push(all);
            panes.push(panes_at.unwrap_or(all));
        }
        times.sort_by(|a, b| a.partial_cmp(b).unwrap());
        panes.sort_by(|a, b| a.partial_cmp(b).unwrap());
        eprintln!(
            "PROBE refresh: branches + status median {:.1} ms; with the log median {:.1} ms, min {:.1}, max {:.1} ({} log rows)",
            panes[panes.len() / 2],
            times[times.len() / 2],
            times[0],
            times[times.len() - 1],
            t.commits.len()
        );
    }

    /// Open time: Enter on a 50-file commit of this repo to first frame.
    #[test]
    #[ignore]
    fn probe_open_time_50_file_commit() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .unwrap();
        let log = git(
            &root,
            &[
                "log",
                "--no-merges",
                "--format=@%h",
                "--shortstat",
                "-n",
                "2000",
            ],
        )
        .unwrap();
        let mut best: Option<(String, u32)> = None;
        let mut sha = String::new();
        for line in log.lines() {
            if let Some(h) = line.strip_prefix('@') {
                sha = h.to_string();
            } else if let Some(n) = line
                .split_whitespace()
                .next()
                .and_then(|n| n.parse::<u32>().ok())
                && n >= 50
                && best.as_ref().is_none_or(|b| n < b.1)
            {
                best = Some((sha.clone(), n));
            }
        }
        let (sha, n) = best.expect("a commit with >= 50 files");
        println!("commit {sha}: {n} files");
        let mut term = Terminal::new(TestBackend::new(160, 48)).unwrap();
        for run in 0..5 {
            let mut t = tab_on(&root);
            let t0 = Instant::now();
            t.open_review(ReviewTarget::Commit(sha.clone()), None);
            draw(&mut term, &mut t);
            while !loaded(&t, 3) {
                t.poll();
                std::thread::sleep(Duration::from_micros(200));
            }
            draw(&mut term, &mut t);
            let first = t0.elapsed();
            while !colored(&t, 3) {
                t.poll();
                std::thread::sleep(Duration::from_micros(200));
            }
            draw(&mut term, &mut t);
            let col = t0.elapsed();
            let files = t.review.as_ref().unwrap().doc.sections.len();
            println!(
                "run {run}: {files} files listed; first frame with 3 diffs {first:?}; coloured {col:?}"
            );
        }
    }

    /// Scroll: `j` held through a 5k-row diff, one frame per key, in
    /// unified and then split layout (160 wide: a 124-column diff pane).
    #[test]
    #[ignore]
    fn probe_scroll_5k_rows() {
        for split in [false, true] {
            scroll_5k_rows(split);
        }
    }

    fn scroll_5k_rows(split: bool) {
        let src =
            std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/lib.rs")).unwrap();
        let old: String = src.lines().take(4900).map(|l| format!("{l}\n")).collect();
        let new: String = src
            .lines()
            .take(4900)
            .enumerate()
            .map(|(i, l)| {
                if i % 40 == 7 {
                    format!("{l} // changed\n")
                } else {
                    format!("{l}\n")
                }
            })
            .collect();
        let mut d = FileDiff::compute(Arc::from(old.as_str()), Arc::from(new.as_str()));
        let oh = Arc::new(review::model::Highlight::build(&d.old, "lib.rs"));
        let nh = Arc::new(review::model::Highlight::build(&d.new, "lib.rs"));
        d = d.with_highlight(Some(oh), Some(nh));
        let mut t = GitTab::new(
            rt(),
            Arc::new(Config::default()),
            SessionCtx::new(std::env::temp_dir(), "sh".into()),
            Arc::new(MemKv::default()),
        );
        t.error = None;
        let mut ui = ReviewUi::new(ReviewTarget::Commit("x".into()), 1, None);
        ui.apply_listing(Listing {
            files: vec![FileEntry {
                status: 'M',
                path: "lib.rs".into(),
                old_path: None,
                added: None,
                deleted: None,
                binary: false,
                old: review::model::Side::Blob("1".into()),
                new: review::model::Side::Blob("2".into()),
                old_mode: "100644".into(),
                new_mode: "100644".into(),
            }],
            viewed: None,
            range: None,
        });
        let _ = ui.take_wanted();
        ui.merge_diffs(vec![(0, 0, Ok(Arc::new(d)))]);
        ui.doc.sections[0].expand_all();
        ui.doc.reindex();
        ui.split = split;
        t.review = Some(ui);
        let mut term = Terminal::new(TestBackend::new(160, 48)).unwrap();
        draw(&mut term, &mut t);
        let r = t.review.as_ref().unwrap();
        assert_eq!(r.doc.split(), split);
        let rows = r.doc.total();
        let mut times = Vec::with_capacity(rows as usize);
        for _ in 0..rows.min(5000) {
            let t0 = Instant::now();
            t.handle_event(&Event::Key(KeyEvent::new(
                KeyCode::Char('j'),
                KeyModifiers::NONE,
            )));
            draw(&mut term, &mut t);
            times.push(t0.elapsed());
        }
        times.sort();
        let p = |q: f64| times[((times.len() - 1) as f64 * q) as usize];
        println!(
            "{}: {rows}-row diff, {} frames: median {:?} p99 {:?} max {:?}",
            if split { "split" } else { "unified" },
            times.len(),
            p(0.5),
            p(0.99),
            times.last().unwrap()
        );
    }

    /// Memory: a 200-file review after scrolling every file.
    #[test]
    #[ignore]
    fn probe_memory_200_file_review() {
        let d = std::env::temp_dir().join(format!("kludge-review-mem-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        git(&d, &["init", "-q", "-b", "main"]).unwrap();
        let src =
            std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/lib.rs")).unwrap();
        let lines: Vec<&str> = src.lines().collect();
        let chunk = |i: usize| -> String {
            let start = (i * 31) % (lines.len() - 400);
            lines[start..start + 400]
                .iter()
                .map(|l| format!("{l}\n"))
                .collect()
        };
        for i in 0..200 {
            std::fs::write(d.join(format!("f{i:03}.rs")), chunk(i)).unwrap();
        }
        git(&d, &["add", "."]).unwrap();
        git(&d, &["commit", "-q", "-m", "base"]).unwrap();
        for i in 0..200 {
            let edited: String = chunk(i)
                .lines()
                .enumerate()
                .map(|(j, l)| {
                    if j % 60 == 5 {
                        format!("{l} // pr edit\n")
                    } else {
                        format!("{l}\n")
                    }
                })
                .collect();
            std::fs::write(d.join(format!("f{i:03}.rs")), edited).unwrap();
        }
        git(&d, &["commit", "-qam", "pr"]).unwrap();
        let sha = git(&d, &["rev-parse", "HEAD"]).unwrap().trim().to_string();
        let mut t = tab_on(&d);
        let mut term = Terminal::new(TestBackend::new(160, 48)).unwrap();
        draw(&mut term, &mut t);
        let before = rss_kb();
        t.open_review(ReviewTarget::Commit(sha), None);
        let settle = |t: &mut GitTab, term: &mut Terminal<TestBackend>| {
            let end = Instant::now() + Duration::from_secs(10);
            loop {
                t.poll();
                draw(term, t);
                let r = t.review.as_ref().unwrap();
                let cur = r.current_section();
                let ok = r.phase == review::Phase::Ready
                    && r.doc
                        .sections
                        .get(cur)
                        .is_some_and(|s| s.diff.as_ref().is_some_and(|d| d.hl_done))
                    && t.in_flight == 0;
                if ok || Instant::now() > end {
                    break;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        settle(&mut t, &mut term);
        let n = t.review.as_ref().unwrap().doc.sections.len();
        for _ in 0..n {
            for c in [']', 'f'] {
                t.handle_event(&Event::Key(KeyEvent::new(
                    KeyCode::Char(c),
                    KeyModifiers::NONE,
                )));
            }
            settle(&mut t, &mut term);
        }
        let after = rss_kb();
        let r = t.review.as_ref().unwrap();
        println!(
            "200-file review: {n} files, resident {} sections, diff cache {} / hl cache {} entries; rss before {} MB, after {} MB, extra {:.1} MB",
            r.resident(),
            t.review_caches.diffs.lock().unwrap().len(),
            t.review_caches.hl.lock().unwrap().len(),
            before / 1024,
            after / 1024,
            (after as f64 - before as f64) / 1024.0
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Idle: review open, nothing changing, count redraw requests for 10 s.
    #[test]
    #[ignore]
    fn probe_idle_10s() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .unwrap();
        let mut t = tab_on(&root);
        let sha = t
            .commits
            .first()
            .map(|c| c.sha_short.clone())
            .expect("a commit");
        t.open_review(ReviewTarget::Commit(sha), None);
        let mut term = Terminal::new(TestBackend::new(160, 48)).unwrap();
        let end = Instant::now() + Duration::from_secs(10);
        while Instant::now() < end && !(t.in_flight == 0 && colored(&t, 1)) {
            if t.poll() {
                draw(&mut term, &mut t);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(300));
        let _ = t.poll();
        draw(&mut term, &mut t);
        let mut redraws = 0;
        let end = Instant::now() + Duration::from_secs(10);
        let mut polls = 0;
        while Instant::now() < end {
            polls += 1;
            if t.poll() {
                redraws += 1;
                draw(&mut term, &mut t);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        println!("idle 10 s with the review open: {polls} polls, {redraws} redraw requests");
    }
}
