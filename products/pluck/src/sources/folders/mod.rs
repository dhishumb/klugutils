//! Folders (Unreleased, the user's "i usually have a list of terminal tabs
//! open. some of them are git repos some are just there as panes for
//! extra work. this change would have a list of those folders and allow
//! me to git commit and create pr and some git operations from pluck on
//! those directories where it applies … for some stashes and branch stuff
//! i keep opening kl to do it and sometimes it is cumbersome").
//!
//! ```text
//! Folders                                   (Code › Folders, or Space l)
//!   klugutils   main · 2 staged · 1 changed · ↑1 · ~/source/rust     work 1, issei 2
//!   pluck-wt    feat/x · clean · ~/source/rust                        work 3
//!   notes       not a git folder · ~                                   scratch 1
//!
//! klugutils · main                          (Enter on a repository)
//!   Commit 2 staged…              the message, then Enter
//!   Push                          ↑1 to origin/main
//!   Pull                          fast-forward only, from origin/main
//!   Fetch                         from origin
//!   Branches ›                    main                              4
//!   Stashes ›                                                        1
//!   Create pull request…          into main · pushes the branch first
//!   Stage all                     1 changed, 0 untracked
//!   src/app.rs                    modified                        staged
//!   src/ply.rs                    modified                       changed
//! ```
//!
//! The list (`list.rs`): the distinct `cwd`s of your Ply panes, grouped by
//! repository, read on a worker (`ply ls --json`, then `git rev-parse
//! --show-toplevel` for each, in parallel, each with `git::QUICK`), then
//! each repository's state (`git status --porcelain=v2`, one thread each,
//! `git::READ_LIMIT`): a slow or broken repository shows `…` or its error
//! on its own row and never holds the list. Enter on a repository opens
//! its view (a level of this tree); a folder outside git goes to its tab.
//!
//! The repo view's rows run git (`git.rs` for the safety rules, `run.rs`
//! for the run view); staging and unstaging a file (Enter on it) or
//! everything (Ctrl+a, Ctrl+u) is quick and said in the footer; every
//! other operation streams into the run view, and when it ends the
//! repository is read again. The file under the cursor shows its diff in
//! the preview pane (`Hits`, read once per file after the cursor rests on
//! it). Branches and Stashes are levels below it; Pull request through
//! `gh` (`pr.rs`). A message, a branch name, a stash message and a pull
//! request's title are typed in the search field (`Typing`, the panel's
//! `Mode::GitText`), one step at a time.

pub mod git;
pub mod list;
pub mod pr;
pub mod run;

#[cfg(test)]
pub mod tests;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};

use self::git::{Branch, Entry, Git, Group, Stash, StashVerb, Status};
use self::list::Folder;
use self::pr::{GhRepo, OpenPr};
use self::run::{Job, Run, Step};
use super::browser::{self, Where};
use super::cli::{Armed, Runner};
use super::kludge::code::Preview;
use super::sweep::{self, InUse};
use super::{Action, Detail, Hits, Source, SourceId, Span, Tone, Waker};
use crate::app::Row;

pub const LOG: &str = "folders";
/// The Branches and Stashes levels' child indices below a repository.
pub const BRANCHES: usize = 0;
pub const STASHES: usize = 1;

// Row ids: a kind, the folder, a number.
const K_FOLDER: u64 = 1;
const K_ACT: u64 = 2;
const K_FILE: u64 = 3;
const K_BRANCH: u64 = 4;
const K_STASH: u64 = 5;
const K_RUN: u64 = 6;
const K_NOTE: u64 = 7;

fn rid(kind: u64, f: usize, n: usize) -> u64 {
    (kind << 48) | ((f as u64 & 0xff_ffff) << 24) | (n as u64 & 0xff_ffff)
}

fn split(id: u64) -> (u64, usize, usize) {
    (
        id >> 48,
        ((id >> 24) & 0xff_ffff) as usize,
        (id & 0xff_ffff) as usize,
    )
}

/// The repo view's action rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
enum Act {
    Commit = 1,
    StageCommit,
    Push,
    Pull,
    Fetch,
    PrOpen,
    PrCreate,
    StageAll,
    UnstageAll,
    NewBranch,
    StashPush,
    GoTo,
    Kludge,
    LastRun,
}

impl Act {
    const ALL: [Act; 14] = [
        Act::Commit,
        Act::StageCommit,
        Act::Push,
        Act::Pull,
        Act::Fetch,
        Act::PrOpen,
        Act::PrCreate,
        Act::StageAll,
        Act::UnstageAll,
        Act::NewBranch,
        Act::StashPush,
        Act::GoTo,
        Act::Kludge,
        Act::LastRun,
    ];
    fn of(n: usize) -> Option<Act> {
        Act::ALL.into_iter().find(|a| *a as usize == n)
    }
}

/// What the panel asks the source to do (`Action::Folders`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    /// Enter on a file: stage it, or unstage a staged one.
    Toggle {
        f: usize,
        n: usize,
    },
    StageAll(usize),
    UnstageAll(usize),
    /// Start typing a commit message (`stage_all`: everything first).
    Commit {
        f: usize,
        stage_all: bool,
    },
    Push(usize),
    Pull(usize),
    Fetch(usize),
    NewBranch(usize),
    Switch {
        f: usize,
        name: String,
    },
    StashPush(usize),
    Stash {
        f: usize,
        verb: StashVerb,
        n: usize,
    },
    PrOpen(String),
    PrCreate(usize),
    GoTo(usize),
    Kludge(usize),
    Copy(PathBuf),
    ShowRun(usize),
}

/// What the panel does next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// A footer line.
    Say(String),
    /// The run view of this id.
    ShowRun(u64),
    /// The field takes a text (`Mode::GitText`), starting from this.
    Typing(String),
    /// A page in the browser.
    Browser(browser::Op),
    Nothing,
}

/// What Enter in the field does next (`text_enter`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextNext {
    /// The next step's field, starting from this.
    Next(String),
    /// The run view of this id (the run started).
    Run(u64),
    /// Refused: said, the field kept.
    Refused(String),
    /// Nothing is being typed.
    Gone,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Typing {
    Commit {
        f: usize,
        stage_all: bool,
        summary: Option<String>,
    },
    Branch {
        f: usize,
    },
    Stash {
        f: usize,
    },
    Pr {
        f: usize,
        title: Option<String>,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum Load<T> {
    #[default]
    Idle,
    Loading,
    Ready(T),
    Failed(String),
}

impl<T> Load<T> {
    fn ready(&self) -> Option<&T> {
        match self {
            Load::Ready(t) => Some(t),
            _ => None,
        }
    }
}

/// A repository's pull request, as far as is known.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum PrState {
    #[default]
    Unknown,
    Checking,
    /// Not offered: why, in one line.
    Absent(String),
    Open(OpenPr),
    Create(PrPlan),
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PrPlan {
    repo: GhRepo,
    remote: String,
    base: String,
    branch: String,
    title: String,
    /// The body gh would make: a single commit's body, or the list.
    body: String,
    commits: Vec<String>,
}

/// A repository's view.
#[derive(Default)]
struct RepoData {
    status: Load<Status>,
    branches: Load<Vec<Branch>>,
    stashes: Load<Vec<Stash>>,
    /// The remote a push without an upstream goes to.
    remote: Option<String>,
    pr: PrState,
    /// A quick stage/unstage is under way.
    quick: bool,
}

/// Work finished on a worker thread.
enum Done {
    Listed(u64, Result<Vec<Folder>, String>),
    State(u64, usize, Result<Status, String>),
    Repo {
        epoch: u64,
        f: usize,
        status: Result<Status, String>,
        branches: Result<Vec<Branch>, String>,
        stashes: Result<Vec<Stash>, String>,
        remote: Option<String>,
    },
    Pr(u64, usize, PrState),
    Diff(u64, usize, String, Result<String, String>),
    Quick(u64, usize, String),
    RunEnded(u64, usize, String),
    Said(String, bool),
}

/// Copies a path (the clipboard, or a record in tests).
pub type Copier = Arc<dyn Fn(&str) -> Result<(), String> + Send + Sync>;

/// `git`, looked up once per run.
pub fn detect() -> Option<PathBuf> {
    static FOUND: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    FOUND
        .get_or_init(|| {
            let found = git::find_git(&launch_path(), crate::command::is_executable);
            match &found {
                Some(p) => say!("{LOG}: git at {}", p.display()),
                None => say!("{LOG}: no git found (Homebrew's, the developer tools'); no Folders"),
            }
            found
        })
        .clone()
}

/// The PATH runs get (`issei::launch::launch_path`: Homebrew, `~/.local/bin`,
/// nvm, then Pluck's own).
pub fn launch_path() -> String {
    let home = directories::BaseDirs::new().map(|d| d.home_dir().to_path_buf());
    crate::sources::issei::launch::launch_path(
        "",
        home.as_deref(),
        &std::env::var("PATH").unwrap_or_default(),
    )
}

pub struct FoldersSource {
    git: Git,
    ply: Option<Arc<dyn Runner>>,
    gh: Option<PathBuf>,
    kludge: Option<PathBuf>,
    host: String,
    host_cfg: String,
    extras: Option<super::github::Extras>,
    home: Option<PathBuf>,
    list: Load<Vec<Folder>>,
    states: Vec<Load<Status>>,
    repos: HashMap<usize, RepoData>,
    /// The last run of each repository, by its top (the list's order
    /// changes when it is read again).
    runs: HashMap<PathBuf, Run>,
    /// Unreleased (`sweep`): when Folders was last opened or shown.
    used: std::time::Instant,
    diffs: HashMap<(usize, String), Load<String>>,
    stamp: u64,
    typing: Option<Typing>,
    /// What the field held before a text was typed in it.
    typed_back: Option<String>,
    armed: Armed,
    status: Vec<String>,
    handoff: bool,
    epoch: u64,
    copier: Copier,
    tx: Sender<Done>,
    rx: Receiver<Done>,
}

impl FoldersSource {
    /// Folders with this Mac's git (`detect`), `ply`, `gh` and `kludge`.
    pub fn new(git_bin: PathBuf) -> FoldersSource {
        let gh = super::github::detect_gh();
        let home = directories::BaseDirs::new().map(|d| d.home_dir().to_path_buf());
        let extras = super::browser::ermine_dir()
            .and_then(|d| super::github::read_extras(&super::github::extras_path(&d)));
        let mut f = FoldersSource::with(
            git_bin,
            crate::terminal::Installed::detect()
                .ply
                .map(|p| Arc::new(super::cli::Bin(p)) as Arc<dyn Runner>),
            gh,
            Arc::new(|t: &str| crate::paste::copy_text(t, true)),
        );
        f.kludge = super::kludge::detect();
        f.home = home;
        f.extras = extras;
        f.git.env = git::safe_env(&launch_path(), &git::failing_program());
        // Ermine's extras can name the host: resolved again with them.
        f.git.pre.clear();
        f.set_github("");
        f
    }

    /// Folders over these tools (tests: a scratch git env, fakes), host
    /// github.com until `set_github`.
    pub fn with(
        git_bin: PathBuf,
        ply: Option<Arc<dyn Runner>>,
        gh: Option<PathBuf>,
        copier: Copier,
    ) -> FoldersSource {
        let (tx, rx) = mpsc::channel();
        let host = super::github::DEFAULT_HOST.to_string();
        let mut f = FoldersSource {
            git: Git {
                bin: git_bin,
                env: Vec::new(),
                pre: Vec::new(),
                wrapper_dir: None,
            },
            ply,
            gh,
            kludge: None,
            host,
            host_cfg: String::new(),
            extras: None,
            home: None,
            list: Load::Idle,
            states: Vec::new(),
            repos: HashMap::new(),
            runs: HashMap::new(),
            used: std::time::Instant::now(),
            diffs: HashMap::new(),
            stamp: 0,
            typing: None,
            typed_back: None,
            armed: Armed::default(),
            status: Vec::new(),
            handoff: false,
            epoch: 0,
            copier,
            tx,
            rx,
        };
        f.set_github("");
        f
    }

    /// Tests: the environment and the wrapper folder git gets.
    #[cfg(test)]
    pub fn set_git_env(&mut self, env: Vec<(String, String)>, wrapper: Option<PathBuf>) {
        self.git.env = env;
        self.git.wrapper_dir = wrapper;
    }

    /// Config `browser_github_host` (Settings › Browser): the host a
    /// pull request's remote must be on, and gh's credential helper's.
    pub fn set_github(&mut self, host: &str) {
        if self.host_cfg == host && !self.git.pre.is_empty() {
            return;
        }
        self.host_cfg = host.to_string();
        let home = self.home.clone().unwrap_or_else(|| PathBuf::from("/"));
        self.host = super::github::resolve(host, &[], self.extras.as_ref(), &home).host;
        self.git.pre = git::pre_args(self.gh.as_deref(), &self.host);
    }

    fn folder(&self, f: usize) -> Option<&Folder> {
        self.list.ready()?.get(f)
    }

    fn run_of(&self, f: usize) -> Option<&Run> {
        self.runs.get(&self.folder(f)?.root)
    }

    fn repo_status(&self, f: usize) -> Option<&Status> {
        self.repos.get(&f)?.status.ready()
    }

    // ───────────────────────── loading ─────────────────────────

    fn reload_list(&mut self, wake: &Waker) {
        self.epoch += 1;
        self.repos.clear();
        self.diffs.clear();
        self.states.clear();
        self.typing = None;
        let epoch = self.epoch;
        let Some(ply) = self.ply.clone() else {
            self.list = Load::Failed(
                "Ply isn't installed: Folders lists the folders of your Ply tabs".into(),
            );
            return;
        };
        self.list = Load::Loading;
        let git = self.git.clone();
        let tx = self.tx.clone();
        let wake = wake.clone();
        std::thread::spawn(move || {
            let listed = crate::ply::list(&*ply, LOG).map(|sessions| {
                let cwds = list::cwds(&sessions);
                resolve_all(&git, cwds)
            });
            let listed = listed.map_err(|e| {
                format!("{e}: is Ply running? Folders lists the folders of its tabs (Ctrl+r)")
            });
            let repos: Vec<(usize, PathBuf)> = listed
                .as_ref()
                .map(|v| {
                    v.iter()
                        .enumerate()
                        .filter(|(_, f)| f.repo)
                        .map(|(i, f)| (i, f.root.clone()))
                        .collect()
                })
                .unwrap_or_default();
            let _ = tx.send(Done::Listed(epoch, listed));
            wake();
            for (i, root) in repos {
                let (git, tx, wake) = (git.clone(), tx.clone(), wake.clone());
                std::thread::spawn(move || {
                    let r = read_status(&git, &root);
                    let _ = tx.send(Done::State(epoch, i, r));
                    wake();
                });
            }
        });
    }

    /// Read repository `f`'s view again (its status, branches, stashes;
    /// then its pull request).
    fn load_repo(&mut self, f: usize, wake: &Waker) {
        let Some(root) = self.folder(f).filter(|x| x.repo).map(|x| x.root.clone()) else {
            return;
        };
        let d = self.repos.entry(f).or_default();
        if d.status == Load::Idle {
            d.status = Load::Loading;
        }
        if d.branches == Load::Idle {
            d.branches = Load::Loading;
        }
        if d.stashes == Load::Idle {
            d.stashes = Load::Loading;
        }
        let (git, tx, wake, epoch) = (self.git.clone(), self.tx.clone(), wake.clone(), self.epoch);
        std::thread::spawn(move || {
            let status = read_status(&git, &root);
            let branches = git
                .read(&root, &git::branch_args(), git::QUICK)
                .map(|t| git::parse_branches(&t));
            let stashes = git
                .read(&root, &git::stash_args(), git::QUICK)
                .map(|t| git::parse_stashes(&t));
            let remote = pick_remote(&git, &root, status.as_ref().ok());
            let _ = tx.send(Done::Repo {
                epoch,
                f,
                status,
                branches,
                stashes,
                remote,
            });
            wake();
        });
    }

    fn check_pr(&mut self, f: usize, wake: &Waker) {
        let (Some(folder), Some(st)) = (self.folder(f), self.repo_status(f)) else {
            return;
        };
        let root = folder.root.clone();
        let branch = st.branch.clone().filter(|_| st.oid.is_some());
        let (git, gh, host) = (self.git.clone(), self.gh.clone(), self.host.clone());
        let (tx, wake, epoch) = (self.tx.clone(), wake.clone(), self.epoch);
        if let Some(d) = self.repos.get_mut(&f) {
            d.pr = PrState::Checking;
        }
        std::thread::spawn(move || {
            let pr = pr_state(&git, gh.as_deref(), &host, &root, branch.as_deref());
            let _ = tx.send(Done::Pr(epoch, f, pr));
            wake();
        });
    }

    fn take_done(&mut self, wake: &Waker) {
        while let Ok(d) = self.rx.try_recv() {
            match d {
                Done::Listed(e, r) if e == self.epoch => {
                    let n = r.as_ref().map_or(0, Vec::len);
                    self.states = (0..n)
                        .map(|i| match &r {
                            Ok(v) if v[i].repo => Load::Loading,
                            _ => Load::Idle,
                        })
                        .collect();
                    self.list = match r {
                        Ok(v) => Load::Ready(v),
                        Err(e) => Load::Failed(e),
                    };
                    self.stamp += 1;
                }
                Done::State(e, i, r) if e == self.epoch => {
                    if let Some(s) = self.states.get_mut(i) {
                        *s = match r {
                            Ok(st) => Load::Ready(st),
                            Err(e) => Load::Failed(e),
                        };
                    }
                }
                Done::Repo {
                    epoch,
                    f,
                    status,
                    branches,
                    stashes,
                    remote,
                } if epoch == self.epoch => {
                    let st = status.clone();
                    let d = self.repos.entry(f).or_default();
                    let head_moved = match (&d.status, &st) {
                        (Load::Ready(a), Ok(b)) => {
                            a.branch != b.branch || a.oid != b.oid || a.upstream != b.upstream
                        }
                        _ => true,
                    };
                    d.status = match status {
                        Ok(s) => Load::Ready(s),
                        Err(e) => Load::Failed(e),
                    };
                    d.branches = match branches {
                        Ok(b) => Load::Ready(b),
                        Err(e) => Load::Failed(e),
                    };
                    d.stashes = match stashes {
                        Ok(s) => Load::Ready(s),
                        Err(e) => Load::Failed(e),
                    };
                    d.remote = remote;
                    if head_moved || matches!(d.pr, PrState::Unknown | PrState::Failed(_)) {
                        d.pr = PrState::Unknown;
                    }
                    if let (Some(s), Ok(st)) = (self.states.get_mut(f), st) {
                        *s = Load::Ready(st);
                    }
                    self.diffs.retain(|(g, _), _| *g != f);
                    self.stamp += 1;
                    if self
                        .repos
                        .get(&f)
                        .is_some_and(|d| d.pr == PrState::Unknown && d.status.ready().is_some())
                    {
                        self.check_pr(f, wake);
                    }
                }
                Done::Pr(e, f, pr) if e == self.epoch => {
                    if let Some(d) = self.repos.get_mut(&f) {
                        d.pr = pr;
                    }
                }
                Done::Diff(e, f, key, r) if e == self.epoch => {
                    self.diffs.insert(
                        (f, key),
                        match r {
                            Ok(t) => Load::Ready(t),
                            Err(e) => Load::Failed(e),
                        },
                    );
                    self.stamp += 1;
                }
                Done::Quick(e, f, msg) if e == self.epoch => {
                    if let Some(d) = self.repos.get_mut(&f) {
                        d.quick = false;
                    }
                    self.status.push(msg);
                    self.load_repo(f, wake);
                }
                Done::RunEnded(e, f, msg) if e == self.epoch => {
                    self.status.push(msg);
                    self.load_repo(f, wake);
                }
                Done::Said(msg, handoff) => {
                    self.status.push(msg);
                    self.handoff |= handoff;
                }
                _ => {}
            }
        }
    }

    // ───────────────────────── rows ─────────────────────────

    fn top_rows(&self, q: &str) -> Vec<Row> {
        let folders = match &self.list {
            Load::Idle | Load::Loading => return vec![note(0, "reading your Ply tabs…")],
            Load::Failed(e) => return vec![note(0, e)],
            Load::Ready(v) => v,
        };
        if folders.is_empty() {
            return vec![note(
                0,
                "no tabs open in Ply (Pluck's own and the debug session are left out): open \
                 one, then Ctrl+r",
            )];
        }
        let q = q.to_lowercase();
        let home = self.home.as_deref();
        folders
            .iter()
            .enumerate()
            .filter_map(|(i, f)| {
                let parent = list::parent_words(&f.root, home);
                let hint = if f.repo {
                    let state = match self.states.get(i) {
                        Some(Load::Ready(st)) => format!("{} · {}", st.head_words(), st.compact()),
                        Some(Load::Failed(e)) => format!("git: {e}"),
                        _ => "…".into(),
                    };
                    format!("{state} · {parent}")
                } else {
                    match &f.note {
                        Some(n) => format!("{n} · {parent}"),
                        None => format!("not a git folder · {parent}"),
                    }
                };
                let text = f.name();
                let tag = f.tabs_words(2);
                let hay = format!("{text} {hint} {tag} {}", f.root.display()).to_lowercase();
                (q.is_empty() || hay.contains(&q)).then(|| Row::Node {
                    source: SourceId::Folders,
                    text,
                    hint,
                    tag,
                    id: rid(K_FOLDER, i, 0),
                    child: f.repo.then_some(i),
                    dim: false,
                })
            })
            .collect()
    }

    fn repo_rows(&self, f: usize, q: &str) -> Vec<Row> {
        let Some(folder) = self.folder(f) else {
            return vec![note(0, "this folder is no longer listed: Esc, then Ctrl+r")];
        };
        let d = self.repos.get(&f);
        let st = match d.map(|d| &d.status) {
            Some(Load::Ready(st)) => st,
            Some(Load::Failed(e)) => return vec![note(0, &format!("git: {e} (Ctrl+r)"))],
            _ => return vec![note(0, "reading the repository…")],
        };
        let d = d.expect("status read");
        let mut v: Vec<Row> = Vec::new();
        let act = |a: Act, text: String, hint: String, tag: String| Row::Node {
            source: SourceId::Folders,
            text,
            hint,
            tag,
            id: rid(K_ACT, f, a as usize),
            child: None,
            dim: false,
        };
        if let Some(r) = self.run_of(f) {
            let o = run::lock(&r.out);
            let tag = o.end.clone().unwrap_or_else(|| "running…".into());
            drop(o);
            v.push(act(
                Act::LastRun,
                format!("Last run: {}", r.title),
                "its output (Ctrl+o)".into(),
                tag,
            ));
        }
        let staged = st.count(Group::Staged);
        let other = st.count(Group::Changed) + st.count(Group::Untracked);
        if staged > 0 {
            v.push(act(
                Act::Commit,
                format!("Commit {staged} staged…"),
                "the message, then Enter (Ctrl+Enter)".into(),
                String::new(),
            ));
        } else if other > 0 {
            v.push(act(
                Act::StageCommit,
                "Stage everything and commit…".into(),
                "nothing is staged: git add --all, then the message".into(),
                String::new(),
            ));
        }
        if st.branch.is_some() && st.oid.is_some() {
            let push_hint = match (&st.upstream, st.ahead_behind, &d.remote) {
                (Some(u), Some((0, _)), _) => format!("nothing to push to {u}"),
                (Some(u), Some((a, _)), _) => format!("↑{a} to {u}"),
                (Some(u), None, _) => format!("to {u} (gone: git says why)"),
                (None, _, Some(r)) => format!("sets the upstream: {r}/{}", st.head_words()),
                (None, _, None) => "no remote to push to".into(),
            };
            v.push(act(Act::Push, "Push".into(), push_hint, String::new()));
            if let Some(u) = &st.upstream {
                let behind = match st.ahead_behind {
                    Some((_, 0)) => String::new(),
                    Some((_, b)) => format!(" · ↓{b}"),
                    None => String::new(),
                };
                v.push(act(
                    Act::Pull,
                    "Pull".into(),
                    format!("fast-forward only, from {u}{behind}"),
                    String::new(),
                ));
            }
        }
        v.push(act(
            Act::Fetch,
            "Fetch".into(),
            match &d.remote {
                Some(r) => format!("from {r}"),
                None => "no remote".into(),
            },
            String::new(),
        ));
        let count = |l: Option<usize>| l.map_or_else(String::new, |n| n.to_string());
        v.push(Row::Node {
            source: SourceId::Folders,
            text: "Branches".into(),
            hint: format!("{} · switch, or a new one", st.head_words()),
            tag: count(d.branches.ready().map(Vec::len)),
            id: rid(K_ACT, f, 900),
            child: Some(BRANCHES),
            dim: false,
        });
        v.push(Row::Node {
            source: SourceId::Folders,
            text: "Stashes".into(),
            hint: "stash, apply, pop, drop".into(),
            tag: count(d.stashes.ready().map(Vec::len)),
            id: rid(K_ACT, f, 901),
            child: Some(STASHES),
            dim: false,
        });
        match &d.pr {
            PrState::Unknown | PrState::Checking => v.push(note(1, "pull request: checking…")),
            PrState::Absent(why) => v.push(note(1, &format!("no pull request here: {why}"))),
            PrState::Failed(e) => v.push(note(1, &format!("pull request: {e}"))),
            PrState::Open(p) => v.push(act(
                Act::PrOpen,
                format!("Pull request #{} · {}", p.number, p.title),
                "open it in the browser".into(),
                "open".into(),
            )),
            PrState::Create(p) => {
                let push = if st.upstream.is_none() {
                    " · pushes the branch first"
                } else if st.ahead_behind.is_some_and(|(a, _)| a > 0) {
                    " · pushes first"
                } else {
                    ""
                };
                v.push(act(
                    Act::PrCreate,
                    "Create pull request…".into(),
                    format!("{} into {}{push}", p.branch, p.base),
                    String::new(),
                ));
            }
        }
        if other > 0 {
            v.push(act(
                Act::StageAll,
                "Stage all".into(),
                format!(
                    "{} changed, {} untracked (Ctrl+a)",
                    st.count(Group::Changed),
                    st.count(Group::Untracked)
                ),
                String::new(),
            ));
        }
        if staged > 0 {
            v.push(act(
                Act::UnstageAll,
                "Unstage all".into(),
                format!("{staged} staged; the files stay as they are (Ctrl+u)"),
                String::new(),
            ));
        }
        for (n, e) in st.entries.iter().enumerate() {
            let text = match &e.orig {
                Some(o) => format!("{o} → {}", e.path),
                None => e.path.clone(),
            };
            let hint = match e.group {
                Group::Staged => format!("{} · Enter unstages", e.what),
                _ => format!("{} · Enter stages", e.what),
            };
            v.push(Row::Node {
                source: SourceId::Folders,
                text,
                hint,
                tag: e.group.word().into(),
                id: rid(K_FILE, f, n),
                child: None,
                dim: false,
            });
        }
        if st.entries.is_empty() {
            v.push(note(2, "nothing changed: the work tree is clean"));
        }
        if let Some(p) = folder.best_place() {
            v.push(act(
                Act::GoTo,
                "Go to its tab".into(),
                format!("{} tab {} (Ctrl+g)", p.session, p.tab + 1),
                String::new(),
            ));
        }
        v.push(act(
            Act::Kludge,
            "Open in Kludge".into(),
            "a new tab of its session (Ctrl+Shift+e)".into(),
            String::new(),
        ));
        filter(v, q)
    }

    fn branch_rows(&self, f: usize, q: &str) -> Vec<Row> {
        let d = self.repos.get(&f);
        let mut v = vec![Row::Node {
            source: SourceId::Folders,
            text: "New branch from here…".into(),
            hint: "its name, then Enter: made from HEAD and switched to (Ctrl+n)".into(),
            tag: String::new(),
            id: rid(K_ACT, f, Act::NewBranch as usize),
            child: None,
            dim: false,
        }];
        match d.map(|d| &d.branches) {
            Some(Load::Ready(bs)) => {
                for (n, b) in bs.iter().enumerate() {
                    let tag = if b.current {
                        "current".to_string()
                    } else {
                        b.track.clone()
                    };
                    v.push(Row::Node {
                        source: SourceId::Folders,
                        text: b.name.clone(),
                        hint: b.subject.clone(),
                        tag,
                        id: rid(K_BRANCH, f, n),
                        child: None,
                        dim: false,
                    });
                }
            }
            Some(Load::Failed(e)) => v.push(note(0, &format!("git: {e}"))),
            _ => v.push(note(0, "reading the branches…")),
        }
        filter(v, q)
    }

    fn stash_rows(&self, f: usize, q: &str) -> Vec<Row> {
        let d = self.repos.get(&f);
        let mut v = vec![Row::Node {
            source: SourceId::Folders,
            text: "Stash changes…".into(),
            hint: "untracked files too; a message if you like, then Enter".into(),
            tag: String::new(),
            id: rid(K_ACT, f, Act::StashPush as usize),
            child: None,
            dim: false,
        }];
        match d.map(|d| &d.stashes) {
            Some(Load::Ready(ss)) if ss.is_empty() => v.push(note(0, "no stashes")),
            Some(Load::Ready(ss)) => {
                for (n, s) in ss.iter().enumerate() {
                    v.push(Row::Node {
                        source: SourceId::Folders,
                        text: s.subject.clone(),
                        hint: format!(
                            "{} · Enter apply, Ctrl+Enter pop, Ctrl+Backspace drop",
                            s.name
                        ),
                        tag: stash_age(s.when),
                        id: rid(K_STASH, f, n),
                        child: None,
                        dim: false,
                    });
                }
            }
            Some(Load::Failed(e)) => v.push(note(0, &format!("git: {e}"))),
            _ => v.push(note(0, "reading the stashes…")),
        }
        filter(v, q)
    }

    /// While a text is typed: what it is about, below the field.
    fn typing_rows(&self) -> Vec<Row> {
        let line = |n: usize, t: String, tag: &str| Row::Node {
            source: SourceId::Folders,
            text: t,
            hint: String::new(),
            tag: tag.to_string(),
            id: rid(K_NOTE, 0, 100 + n),
            child: None,
            dim: true,
        };
        match &self.typing {
            Some(Typing::Commit { f, stage_all, .. }) => {
                let Some(st) = self.repo_status(*f) else {
                    return Vec::new();
                };
                st.entries
                    .iter()
                    .filter(|e| *stage_all || e.group == Group::Staged)
                    .enumerate()
                    .map(|(n, e)| line(n, e.path.clone(), e.what))
                    .collect()
            }
            Some(Typing::Pr { f, .. }) => match self.repos.get(f).map(|d| &d.pr) {
                Some(PrState::Create(p)) => p
                    .commits
                    .iter()
                    .enumerate()
                    .map(|(n, c)| line(n, c.clone(), "commit"))
                    .collect(),
                _ => Vec::new(),
            },
            Some(Typing::Branch { f }) => self
                .repos
                .get(f)
                .and_then(|d| d.branches.ready())
                .map(|bs| {
                    bs.iter()
                        .enumerate()
                        .map(|(n, b)| line(n, b.name.clone(), "exists"))
                        .collect()
                })
                .unwrap_or_default(),
            Some(Typing::Stash { f }) => self
                .repo_status(*f)
                .map(|st| {
                    st.entries
                        .iter()
                        .enumerate()
                        .map(|(n, e)| line(n, e.path.clone(), e.group.word()))
                        .collect()
                })
                .unwrap_or_default(),
            None => Vec::new(),
        }
    }

    /// The footer's keys for `row` at `path`.
    pub fn keys(&self, path: &[usize], row: Option<&Row>) -> Vec<String> {
        let m = crate::platform::MOD_LABEL;
        let id = match row {
            Some(Row::Node { id, dim: false, .. }) => Some(*id),
            _ => None,
        };
        let kind = id.map(|i| split(i).0);
        match path.len() {
            0 => match row {
                Some(Row::Node {
                    child: Some(_),
                    dim: false,
                    ..
                }) => vec![
                    "Enter open".into(),
                    format!("{m}g its tab"),
                    format!("{m}Shift+e Kludge"),
                    format!("{m}c copy path"),
                    format!("{m}r read again"),
                ],
                Some(Row::Node { dim: false, .. }) => vec![
                    "Enter its tab".into(),
                    format!("{m}Shift+e Kludge"),
                    format!("{m}c copy path"),
                    format!("{m}r read again"),
                ],
                _ => vec![format!("{m}r read again")],
            },
            1 => {
                let mut v = match kind {
                    Some(K_FILE) => vec!["Enter stage/unstage".into()],
                    Some(_) => vec!["Enter run".into()],
                    None => Vec::new(),
                };
                v.push(format!("{m}Enter commit"));
                v.push(format!("{m}a stage all"));
                v.push(format!("{m}u unstage all"));
                if self.run_of(path[0]).is_some() {
                    v.push(format!("{m}o last run"));
                }
                v.push(format!("{m}g its tab"));
                v
            }
            _ if path.get(1) == Some(&BRANCHES) => vec![
                "Enter switch".into(),
                format!("{m}n new branch"),
                format!("{m}r read again"),
            ],
            _ => match kind {
                Some(K_STASH) => vec![
                    "Enter apply".into(),
                    format!("{m}Enter pop"),
                    format!("{m}Backspace drop (twice)"),
                ],
                _ => vec!["Enter stash".into(), format!("{m}r read again")],
            },
        }
    }

    // ───────────────────────── acting ─────────────────────────

    /// `Action::Folders`: do it.
    pub fn act(&mut self, op: Op, wake: &Waker) -> Outcome {
        if !matches!(
            op,
            Op::Stash {
                verb: StashVerb::Drop,
                ..
            }
        ) {
            self.armed.clear();
        }
        match op {
            Op::Toggle { f, n } => {
                let Some(st) = self.repo_status(f) else {
                    return Outcome::Nothing;
                };
                let Some(e) = st.entries.get(n).cloned() else {
                    return Outcome::Nothing;
                };
                let unborn = st.oid.is_none();
                let (args, msg) = if e.group == Group::Staged {
                    (
                        git::unstage_args(&e.path, e.orig.as_deref(), unborn),
                        format!("unstaged {}", e.path),
                    )
                } else {
                    (git::stage_args(&e.path), format!("staged {}", e.path))
                };
                self.quick(f, args, msg, wake)
            }
            Op::StageAll(f) => {
                self.quick(f, git::stage_all_args(), "staged everything".into(), wake)
            }
            Op::UnstageAll(f) => {
                let unborn = self.repo_status(f).is_some_and(|s| s.oid.is_none());
                self.quick(
                    f,
                    git::unstage_all_args(unborn),
                    "unstaged everything (the files are as they were)".into(),
                    wake,
                )
            }
            Op::Commit { f, stage_all } => {
                let Some(st) = self.repo_status(f) else {
                    return Outcome::Nothing;
                };
                if !stage_all && st.count(Group::Staged) == 0 {
                    return Outcome::Say(
                        "nothing is staged: Enter on a file stages it, or Stage everything and \
                         commit"
                            .into(),
                    );
                }
                if st.entries.is_empty() {
                    return Outcome::Say("nothing to commit: the work tree is clean".into());
                }
                self.typing = Some(Typing::Commit {
                    f,
                    stage_all,
                    summary: None,
                });
                Outcome::Typing(String::new())
            }
            Op::Push(f) => {
                let Some(st) = self.repo_status(f) else {
                    return Outcome::Nothing;
                };
                let remote = self.repos.get(&f).and_then(|d| d.remote.clone());
                if st.upstream.is_none() && remote.is_none() {
                    return Outcome::Say("no remote to push to (git remote add …)".into());
                }
                let args = git::push_args(st.upstream.is_some(), remote.as_deref().unwrap_or(""));
                self.start(f, "push".into(), vec![Step::Git(args)], wake)
            }
            Op::Pull(f) => self.start(f, "pull".into(), vec![Step::Git(git::pull_args())], wake),
            Op::Fetch(f) => self.start(f, "fetch".into(), vec![Step::Git(git::fetch_args())], wake),
            Op::NewBranch(f) => {
                if self.repo_status(f).is_none() {
                    return Outcome::Nothing;
                }
                self.typing = Some(Typing::Branch { f });
                Outcome::Typing(String::new())
            }
            Op::Switch { f, name } => {
                if self
                    .repo_status(f)
                    .is_some_and(|s| s.branch.as_deref() == Some(name.as_str()))
                {
                    return Outcome::Say(format!("already on {name}"));
                }
                if let Err(e) = git::branch_name_ok(&name) {
                    return Outcome::Say(e);
                }
                self.start(
                    f,
                    format!("switch to {name}"),
                    vec![Step::Git(git::switch_args(&name))],
                    wake,
                )
            }
            Op::StashPush(f) => {
                let Some(st) = self.repo_status(f) else {
                    return Outcome::Nothing;
                };
                if st.entries.is_empty() {
                    return Outcome::Say("nothing to stash: the work tree is clean".into());
                }
                self.typing = Some(Typing::Stash { f });
                Outcome::Typing(String::new())
            }
            Op::Stash { f, verb, n } => {
                let Some(s) = self
                    .repos
                    .get(&f)
                    .and_then(|d| d.stashes.ready())
                    .and_then(|v| v.get(n))
                    .cloned()
                else {
                    return Outcome::Nothing;
                };
                if verb == StashVerb::Drop && !self.armed.confirm(format!("drop {f} {}", s.sha)) {
                    return Outcome::Say(format!(
                        "Ctrl+Backspace again drops {} ({}): it cannot be applied after",
                        s.name, s.subject
                    ));
                }
                self.start(
                    f,
                    format!("stash {} {}", verb.word(), s.name),
                    vec![
                        Step::CheckStash {
                            name: s.name.clone(),
                            sha: s.sha.clone(),
                        },
                        Step::Git(git::stash_verb_args(verb, &s.name)),
                    ],
                    wake,
                )
            }
            Op::PrOpen(url) => Outcome::Browser(browser::Op::Pr {
                url,
                to: Where::Tab,
            }),
            Op::PrCreate(f) => match self.repos.get(&f).map(|d| &d.pr) {
                Some(PrState::Create(p)) => {
                    let title = p.title.clone();
                    self.typing = Some(Typing::Pr { f, title: None });
                    Outcome::Typing(title)
                }
                Some(PrState::Open(p)) => Outcome::Browser(browser::Op::Pr {
                    url: p.url.clone(),
                    to: Where::Tab,
                }),
                _ => Outcome::Say("the pull request is still being checked".into()),
            },
            Op::GoTo(f) => self.go_to(f, wake),
            Op::Kludge(f) => self.open_kludge(f, wake),
            Op::Copy(p) => Outcome::Say(match (self.copier)(&p.to_string_lossy()) {
                Ok(()) => format!("copied {}", p.display()),
                Err(e) => e,
            }),
            Op::ShowRun(f) => match self.run_of(f) {
                Some(_) => Outcome::ShowRun(rid(K_RUN, f, 0)),
                None => Outcome::Say("no run here yet".into()),
            },
        }
    }

    /// A stage or unstage: quick, said in the footer, the view read again.
    fn quick(&mut self, f: usize, args: Vec<String>, msg: String, wake: &Waker) -> Outcome {
        let Some(root) = self.folder(f).map(|x| x.root.clone()) else {
            return Outcome::Nothing;
        };
        if self.run_of(f).is_some_and(Run::running) {
            return Outcome::Say(
                "a run is going in this repository: wait, or Ctrl+o, Ctrl+k".into(),
            );
        }
        let d = self.repos.entry(f).or_default();
        if d.quick {
            return Outcome::Nothing;
        }
        d.quick = true;
        let (git, tx, wake, epoch) = (self.git.clone(), self.tx.clone(), wake.clone(), self.epoch);
        std::thread::spawn(move || {
            let said = match git.write(&root, &args, git::INDEX_LIMIT) {
                Ok(()) => msg,
                Err(e) => format!("git: {e}"),
            };
            let _ = tx.send(Done::Quick(epoch, f, said));
            wake();
        });
        Outcome::Nothing
    }

    /// A run in the run view (one per repository at a time).
    fn start(&mut self, f: usize, title: String, steps: Vec<Step>, wake: &Waker) -> Outcome {
        let id = rid(K_RUN, f, 0);
        if self.run_of(f).is_some_and(Run::running) {
            self.status
                .push("a run is going in this repository: Ctrl+k stops it".into());
            return Outcome::ShowRun(id);
        }
        let Some(root) = self.folder(f).map(|x| x.root.clone()) else {
            return Outcome::Nothing;
        };
        if self.repos.get(&f).is_some_and(|d| d.quick) {
            return Outcome::Say("a stage or unstage is going: try again".into());
        }
        let r = Run::new(title.clone());
        let (stop, out) = (r.stop.clone(), r.out.clone());
        self.runs.insert(root.clone(), r);
        let job = Job {
            git: self.git.clone(),
            gh: self.gh.clone(),
            host: self.host.clone(),
            cwd: root.clone(),
            steps,
        };
        let name = self.folder(f).map(|x| x.name()).unwrap_or_default();
        let (tx, wake, epoch) = (self.tx.clone(), wake.clone(), self.epoch);
        std::thread::spawn(move || {
            let ok = run::run_steps(&job, &stop, &out);
            let end = run::lock(&out).end.clone().unwrap_or_default();
            let url = run::lock(&out).url.clone();
            let msg = match (ok, url) {
                (true, Some(u)) => {
                    format!("{name}: {title}: {u} (Ctrl+Enter in its view opens it)")
                }
                (true, None) => format!("{name}: {title}: {end}"),
                (false, _) => format!("{name}: {title}: {end} (Ctrl+o: what git said)"),
            };
            let _ = tx.send(Done::RunEnded(epoch, f, msg));
            wake();
        });
        Outcome::ShowRun(id)
    }

    fn go_to(&mut self, f: usize, wake: &Waker) -> Outcome {
        let Some(p) = self.folder(f).and_then(|x| x.best_place()).cloned() else {
            return Outcome::Say("not open in a Ply tab any more (Ctrl+r)".into());
        };
        let Some(ply) = self.ply.clone() else {
            return Outcome::Say("Ply isn't installed".into());
        };
        let (tx, wake) = (self.tx.clone(), wake.clone());
        let said_now = format!("going to {} tab {}…", p.session, p.tab + 1);
        std::thread::spawn(move || {
            let args = focus_args(&p);
            let (code, r) = ply.run(&args, crate::ply::TIMEOUT, None);
            let said = match r {
                Ok(_) => {
                    say!("{LOG}: ply focus-pane {} ({}): went", p.pane, p.session);
                    (format!("{} tab {}", p.session, p.tab + 1), true)
                }
                Err(e) => {
                    let e = match e {
                        crate::command::Failure::Exit(s) => git::one_line(&s),
                        f => f.to_string(),
                    };
                    say!(
                        "{LOG}: ply focus-pane {} exit {}",
                        p.pane,
                        code.map_or("-".to_string(), |c| c.to_string())
                    );
                    (format!("Ply: {e} (Ctrl+r reads the tabs again)"), false)
                }
            };
            let _ = tx.send(Done::Said(said.0, said.1));
            wake();
        });
        Outcome::Say(said_now)
    }

    fn open_kludge(&mut self, f: usize, wake: &Waker) -> Outcome {
        let Some(kludge) = self.kludge.clone() else {
            return Outcome::Say("Kludge isn't installed".into());
        };
        let Some(folder) = self.folder(f).cloned() else {
            return Outcome::Nothing;
        };
        let Some(ply) = self.ply.clone() else {
            return Outcome::Say("Ply isn't installed: Kludge opens in a Ply tab".into());
        };
        let session = folder
            .best_place()
            .map_or_else(|| "pluck".to_string(), |p| p.session.clone());
        let job = crate::ply::Job {
            place: crate::ply::Place::Tab(session),
            cwd: folder.root.clone(),
            title: format!("kludge · {}", folder.name()),
            keep: false,
            argv: vec![kludge.to_string_lossy().into_owned()],
            path: Some(launch_path()),
        };
        let (tx, wake) = (self.tx.clone(), wake.clone());
        std::thread::spawn(move || {
            let said = match crate::ply::start_noted(&*ply, LOG, &job) {
                Ok(w) => (
                    format!(
                        "Kludge: Ply {} · tab {}{}",
                        w.started.session,
                        w.started.tab + 1,
                        w.aside()
                    ),
                    true,
                ),
                Err(e) => (format!("Ply: {e}"), false),
            };
            let _ = tx.send(Done::Said(said.0, said.1));
            wake();
        });
        Outcome::Say(format!("Kludge in {}…", folder.name()))
    }

    /// The folder `row` stands for (a top row), or the open repository.
    pub fn folder_of(&self, path: &[usize], row: Option<&Row>) -> Option<usize> {
        if let Some(&f) = path.first() {
            return Some(f);
        }
        match row {
            Some(Row::Node {
                source: SourceId::Folders,
                id,
                dim: false,
                ..
            }) if split(*id).0 == K_FOLDER => Some(split(*id).1),
            _ => None,
        }
    }

    /// `Ctrl+c`: the folder's path, or a file's (in the repo view).
    pub fn copy_op(&self, path: &[usize], row: Option<&Row>) -> Option<Op> {
        let f = self.folder_of(path, row)?;
        let root = self.folder(f)?.root.clone();
        if let Some(Row::Node { id, .. }) = row
            && split(*id).0 == K_FILE
            && let Some(e) = self
                .repo_status(f)
                .and_then(|s| s.entries.get(split(*id).2))
        {
            return Some(Op::Copy(root.join(&e.path)));
        }
        Some(Op::Copy(root))
    }

    /// The stash `row` is (`Ctrl+Enter` pops it, `Ctrl+Backspace` drops it).
    pub fn stash_op(&self, row: Option<&Row>, verb: StashVerb) -> Option<Op> {
        match row {
            Some(Row::Node {
                source: SourceId::Folders,
                id,
                ..
            }) if split(*id).0 == K_STASH => {
                let (_, f, n) = split(*id);
                Some(Op::Stash { f, verb, n })
            }
            _ => None,
        }
    }

    // ───────────────────────── typing ─────────────────────────

    /// The search field's hint while a text is typed.
    pub fn text_hint(&self) -> Option<String> {
        Some(match self.typing.as_ref()? {
            Typing::Commit {
                summary: None,
                stage_all,
                ..
            } => format!(
                "Commit message: its first line{}",
                if *stage_all {
                    " (everything is staged first)"
                } else {
                    ""
                }
            ),
            Typing::Commit {
                summary: Some(_), ..
            } => "More of the message (optional): Enter commits".into(),
            Typing::Branch { .. } => "New branch: its name (made from HEAD, switched to)".into(),
            Typing::Stash { .. } => "Stash message (optional): Enter stashes".into(),
            Typing::Pr { title: None, .. } => "Pull request title".into(),
            Typing::Pr { title: Some(_), .. } => {
                "Pull request text (optional), above the commits listed below".into()
            }
        })
    }

    /// The footer while a text is typed.
    pub fn text_keys(&self) -> String {
        match &self.typing {
            Some(Typing::Commit { summary: None, .. }) | Some(Typing::Pr { title: None, .. }) => {
                "Enter next   Esc cancel".into()
            }
            Some(Typing::Commit { .. }) => "Enter commit   Esc cancel".into(),
            Some(Typing::Branch { .. }) => "Enter make it and switch   Esc cancel".into(),
            Some(Typing::Stash { .. }) => "Enter stash   Esc cancel".into(),
            Some(Typing::Pr { .. }) => "Enter create the pull request   Esc cancel".into(),
            None => "Esc cancel".into(),
        }
    }

    pub fn text_cancel(&mut self) {
        self.typing = None;
    }

    /// What the field held when the typing started (given back after).
    pub fn keep_query(&mut self, q: String) {
        self.typed_back = Some(q);
    }

    pub fn take_query_back(&mut self) -> Option<String> {
        self.typed_back.take()
    }

    /// Enter in the field.
    pub fn text_enter(&mut self, typed: &str, wake: &Waker) -> TextNext {
        let Some(t) = self.typing.clone() else {
            return TextNext::Gone;
        };
        match t {
            Typing::Commit {
                f,
                stage_all,
                summary: None,
            } => {
                let s = typed.trim();
                if s.is_empty() {
                    return TextNext::Refused("type the message's first line".into());
                }
                self.typing = Some(Typing::Commit {
                    f,
                    stage_all,
                    summary: Some(s.to_string()),
                });
                TextNext::Next(String::new())
            }
            Typing::Commit {
                f,
                stage_all,
                summary: Some(summary),
            } => {
                self.typing = None;
                let mut steps = Vec::new();
                if stage_all {
                    steps.push(Step::Git(git::stage_all_args()));
                }
                steps.push(Step::Commit {
                    summary,
                    body: typed.trim().to_string(),
                });
                self.run_outcome(f, "commit".into(), steps, wake)
            }
            Typing::Branch { f } => {
                let name = typed.trim().to_string();
                if let Err(e) = git::branch_name_ok(&name) {
                    return TextNext::Refused(e);
                }
                if self
                    .repos
                    .get(&f)
                    .and_then(|d| d.branches.ready())
                    .is_some_and(|bs| bs.iter().any(|b| b.name == name))
                {
                    return TextNext::Refused(format!(
                        "{name} exists: Esc, then Enter on it switches to it"
                    ));
                }
                self.typing = None;
                self.run_outcome(
                    f,
                    format!("new branch {name}"),
                    vec![
                        Step::CheckBranch(name.clone()),
                        Step::Git(git::create_args(&name)),
                    ],
                    wake,
                )
            }
            Typing::Stash { f } => {
                self.typing = None;
                self.run_outcome(
                    f,
                    "stash".into(),
                    vec![Step::Git(git::stash_push_args(typed))],
                    wake,
                )
            }
            Typing::Pr { f, title: None } => {
                let s = typed.trim();
                if s.is_empty() {
                    return TextNext::Refused("type a title".into());
                }
                self.typing = Some(Typing::Pr {
                    f,
                    title: Some(s.to_string()),
                });
                TextNext::Next(String::new())
            }
            Typing::Pr {
                f,
                title: Some(title),
            } => {
                let Some(PrState::Create(p)) = self.repos.get(&f).map(|d| d.pr.clone()) else {
                    self.typing = None;
                    return TextNext::Refused("the pull request is no longer to create".into());
                };
                let Some(st) = self.repo_status(f).cloned() else {
                    return TextNext::Gone;
                };
                self.typing = None;
                let body = match (typed.trim(), p.body.trim()) {
                    ("", b) => b.to_string(),
                    (t, "") => t.to_string(),
                    (t, b) => format!("{t}\n\n{b}"),
                };
                let mut steps = Vec::new();
                if st.upstream.is_none() {
                    steps.push(Step::Git(git::push_args(false, &p.remote)));
                } else if st.ahead_behind.is_some_and(|(a, _)| a > 0) {
                    steps.push(Step::Git(git::push_args(true, &p.remote)));
                }
                steps.push(Step::Gh(pr::create_args(
                    &p.repo, &p.base, &p.branch, &title, &body,
                )));
                self.run_outcome(f, "pull request".into(), steps, wake)
            }
        }
    }

    fn run_outcome(&mut self, f: usize, title: String, steps: Vec<Step>, wake: &Waker) -> TextNext {
        match self.start(f, title, steps, wake) {
            Outcome::ShowRun(id) => TextNext::Run(id),
            Outcome::Say(m) => TextNext::Refused(m),
            _ => TextNext::Gone,
        }
    }

    // ───────────────────────── run views ─────────────────────────

    /// `Ctrl+k` in a run view.
    pub fn stop(&mut self, id: u64) -> Option<String> {
        let (k, f, _) = split(id);
        if k != K_RUN {
            return None;
        }
        let r = self.run_of(f)?;
        Some(if r.ask_stop() {
            say!("{LOG}: {}: SIGTERM to its process group", r.title);
            "stopping… (one SIGTERM to git)".into()
        } else {
            "it has ended".into()
        })
    }

    /// `Ctrl+Enter` in a run view that made a pull request: open it.
    pub fn run_url(&self, id: u64) -> Option<Op> {
        let (k, f, _) = split(id);
        if k != K_RUN {
            return None;
        }
        let url = run::lock(&self.run_of(f)?.out).url.clone()?;
        Some(Op::PrOpen(url))
    }
}

/// A dim row (loading, an error, nothing here).
fn note(n: usize, text: &str) -> Row {
    Row::Node {
        source: SourceId::Folders,
        text: text.to_string(),
        hint: String::new(),
        tag: String::new(),
        id: rid(K_NOTE, 0, n),
        child: None,
        dim: true,
    }
}

/// The rows whose text or hint holds `q` (lowercased already).
fn filter(v: Vec<Row>, q: &str) -> Vec<Row> {
    if q.is_empty() {
        return v;
    }
    let q = q.to_lowercase();
    v.into_iter()
        .filter(|r| match r {
            Row::Node { text, hint, .. } => {
                text.to_lowercase().contains(&q) || hint.to_lowercase().contains(&q)
            }
            _ => true,
        })
        .collect()
}

/// `ply focus-pane <pane> --session S --json`: the pane is the user's
/// own, so no title is checked (a shell names itself as it likes).
pub fn focus_args(p: &list::Place) -> Vec<String> {
    let mut a = vec![
        "focus-pane".to_string(),
        p.pane.to_string(),
        "--session".into(),
        p.session.clone(),
    ];
    if crate::ply::no_window() {
        a.push("--no-window".into());
    }
    a.push("--json".into());
    a
}

/// Each cwd's repository, asked in parallel (each `git::QUICK` at most).
fn resolve_all(git: &Git, cwds: Vec<(String, Vec<list::Place>)>) -> Vec<Folder> {
    let answers: Vec<(String, list::Resolved)> = std::thread::scope(|s| {
        let hs: Vec<_> = cwds
            .iter()
            .map(|(cwd, _)| {
                let cwd = cwd.clone();
                s.spawn(move || {
                    let r = resolve_one(git, Path::new(&cwd));
                    (cwd, r)
                })
            })
            .collect();
        hs.into_iter().filter_map(|h| h.join().ok()).collect()
    });
    list::group(cwds, |cwd| {
        answers
            .iter()
            .find(|(c, _)| c == cwd)
            .map_or(list::Resolved::Plain, |(_, r)| r.clone())
    })
}

pub fn resolve_one(git: &Git, cwd: &Path) -> list::Resolved {
    if !cwd.is_dir() {
        return list::Resolved::Unknown("not there any more".into());
    }
    match git.read(cwd, &["rev-parse", "--show-toplevel"], git::QUICK) {
        Ok(t) if !t.trim().is_empty() => list::Resolved::Repo(PathBuf::from(t.trim())),
        Ok(_) => list::Resolved::Plain,
        Err(e)
            if e.contains("not a git repository") || e.contains("must be run in a work tree") =>
        {
            list::Resolved::Plain
        }
        Err(e) => list::Resolved::Unknown(e),
    }
}

pub fn read_status(git: &Git, root: &Path) -> Result<Status, String> {
    git.read_bytes(root, &git::status_args(), git::READ_LIMIT, git::READ_CAP)
        .and_then(|b| git::parse_status(&b))
}

/// The remote a push without an upstream goes to: the branch's own, else
/// `origin`, else the only one.
fn pick_remote(git: &Git, root: &Path, st: Option<&Status>) -> Option<String> {
    if let Some(b) = st.and_then(|s| s.branch.as_deref())
        && let Some(r) = git.config(root, &format!("branch.{b}.remote"))
        && r != "."
    {
        return Some(r);
    }
    let names: Vec<String> = git
        .read(root, &["remote"], git::QUICK)
        .ok()?
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty() && !l.starts_with('-'))
        .collect();
    names
        .iter()
        .find(|n| *n == "origin")
        .or(names.first())
        .cloned()
}

/// The pull request of `branch` in `root` (module docs of `pr.rs`).
fn pr_state(
    git: &Git,
    gh: Option<&Path>,
    host: &str,
    root: &Path,
    branch: Option<&str>,
) -> PrState {
    let Some(branch) = branch else {
        return PrState::Absent("not on a branch (detached, or no commits yet)".into());
    };
    let remote = pick_remote(git, root, None)
        .or_else(|| git.config(root, &format!("branch.{branch}.remote")));
    let Some(remote) = remote else {
        return PrState::Absent("no remote".into());
    };
    let url = git.config(root, &format!("remote.{remote}.url"));
    let repo = match pr::gh_repo(url.as_deref(), host, gh.is_some()) {
        Ok(r) => r,
        Err(why) => return PrState::Absent(why),
    };
    let gh = gh.expect("gh_repo checked it");
    let env = &git.env;
    match pr::gh_read(gh, env, host, root, &pr::list_args(&repo, branch))
        .and_then(|j| pr::parse_list(&j))
    {
        Ok(Some(p)) => return PrState::Open(p),
        Ok(None) => {}
        Err(e) => return PrState::Failed(e),
    }
    let base = git
        .read(
            root,
            &[
                "symbolic-ref",
                "--quiet",
                "--short",
                &format!("refs/remotes/{remote}/HEAD"),
            ],
            git::QUICK,
        )
        .ok()
        .map(|s| s.trim().to_string())
        .and_then(|s| s.strip_prefix(&format!("{remote}/")).map(str::to_string))
        .filter(|s| !s.is_empty())
        .or_else(|| {
            pr::gh_read(gh, env, host, root, &pr::default_branch_args(&repo))
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        });
    let Some(base) = base else {
        return PrState::Failed("could not tell the default branch".into());
    };
    if base == branch {
        return PrState::Absent(format!(
            "on the default branch ({base}): a new branch first (Branches)"
        ));
    }
    let commits = git
        .read(
            root,
            &pr::log_args(&format!("{remote}/{base}"))
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            git::QUICK,
        )
        .map(|t| pr::parse_log(&t))
        .unwrap_or_default();
    let (title, body) = pr::prefill(branch, &commits);
    PrState::Create(PrPlan {
        repo,
        remote,
        base,
        branch: branch.to_string(),
        title,
        body,
        commits: commits.into_iter().map(|(s, _)| s).collect(),
    })
}

/// A diff as preview lines: from its first hunk, `+` and `-` coloured.
fn diff_preview(file: &str, what: &str, text: &str) -> Preview {
    let start = text.find("\n@@").map_or(0, |i| i + 1);
    let body = if text.starts_with("@@") {
        text
    } else {
        &text[start..]
    };
    let all: Vec<&str> = body.lines().collect();
    let n = all.len().min(super::kludge::code::PREVIEW_LINES);
    let lines = all[..n]
        .iter()
        .map(|l| {
            let tone = if l.starts_with("@@") {
                Tone::Comment
            } else if l.starts_with('+') {
                Tone::Str
            } else if l.starts_with('-') {
                Tone::Kw
            } else {
                Tone::Text
            };
            vec![Span::toned(l.to_string(), tone)]
        })
        .collect();
    preview_of(file, what, lines, all.len())
}

fn preview_of(file: &str, what: &str, lines: Vec<Vec<Span>>, total: usize) -> Preview {
    let (dir, name) = match file.rsplit_once('/') {
        Some((d, n)) => (format!("{d}/"), n.to_string()),
        None => (String::new(), file.to_string()),
    };
    Preview {
        symbol: name,
        kind: what.to_string(),
        at: dir,
        place: file.to_string(),
        first: 1,
        lines,
        total,
        lit: None,
        bare: true,
    }
}

/// An untracked file's first lines (a folder: what is in it).
fn untracked_text(root: &Path, rel: &str) -> Result<String, String> {
    let p = root.join(rel);
    if p.is_dir() {
        let mut names: Vec<String> = std::fs::read_dir(&p)
            .map_err(|e| e.to_string())?
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        return Ok(names
            .into_iter()
            .take(200)
            .map(|n| format!("+{n}"))
            .collect::<Vec<_>>()
            .join("\n"));
    }
    use std::io::Read;
    let mut buf = Vec::new();
    std::fs::File::open(&p)
        .and_then(|f| f.take(git::DIFF_CAP as u64).read_to_end(&mut buf))
        .map_err(|e| e.to_string())?;
    if buf.contains(&0) {
        return Ok("(a binary file)".into());
    }
    Ok(String::from_utf8_lossy(&buf)
        .lines()
        .map(|l| format!("+{l}"))
        .collect::<Vec<_>>()
        .join("\n"))
}

impl Source for FoldersSource {
    fn id(&self) -> SourceId {
        SourceId::Folders
    }
    fn name(&self) -> &str {
        "Folders"
    }
    fn sections(&self) -> &[&str] {
        &[]
    }
    /// The main menu's search: none of Folders' rows (they are read when
    /// it opens; "git" finds its entry by its aliases).
    fn rows(&self, _section: usize, _query: &str) -> Vec<Row> {
        Vec::new()
    }
    fn is_tree(&self) -> bool {
        true
    }
    fn rows_at(&self, path: &[usize], _section: usize, query: &str) -> Vec<Row> {
        if self.typing.is_some() {
            return self.typing_rows();
        }
        match path {
            [] => self.top_rows(query),
            [f] => self.repo_rows(*f, query),
            [f, BRANCHES] => self.branch_rows(*f, query),
            [f, STASHES] => self.stash_rows(*f, query),
            _ => Vec::new(),
        }
    }
    fn crumbs(&self, path: &[usize]) -> Vec<String> {
        let mut v = vec!["Folders".to_string()];
        if let Some(&f) = path.first() {
            let name = self.folder(f).map(|x| x.name()).unwrap_or_default();
            match self.repo_status(f) {
                Some(st) => v.push(format!("{name} · {}", st.head_words())),
                None => v.push(name),
            }
        }
        match path.get(1) {
            Some(&BRANCHES) => v.push("Branches".into()),
            Some(&STASHES) => v.push("Stashes".into()),
            _ => {}
        }
        v
    }
    fn activate(&self, row: &Row) -> Action {
        let Row::Node {
            id,
            child,
            dim: false,
            ..
        } = row
        else {
            return Action::Nothing;
        };
        if let Some(c) = child {
            return Action::Descend(*c);
        }
        let (k, f, n) = split(*id);
        let op = match k {
            K_FOLDER => Op::GoTo(f),
            K_FILE => Op::Toggle { f, n },
            K_BRANCH => match self
                .repos
                .get(&f)
                .and_then(|d| d.branches.ready())
                .and_then(|b| b.get(n))
            {
                Some(b) => Op::Switch {
                    f,
                    name: b.name.clone(),
                },
                None => return Action::Nothing,
            },
            K_STASH => Op::Stash {
                f,
                verb: StashVerb::Apply,
                n,
            },
            K_ACT => match Act::of(n) {
                Some(Act::Commit) => Op::Commit {
                    f,
                    stage_all: false,
                },
                Some(Act::StageCommit) => Op::Commit { f, stage_all: true },
                Some(Act::Push) => Op::Push(f),
                Some(Act::Pull) => Op::Pull(f),
                Some(Act::Fetch) => Op::Fetch(f),
                Some(Act::PrOpen) | Some(Act::PrCreate) => Op::PrCreate(f),
                Some(Act::StageAll) => Op::StageAll(f),
                Some(Act::UnstageAll) => Op::UnstageAll(f),
                Some(Act::NewBranch) => Op::NewBranch(f),
                Some(Act::StashPush) => Op::StashPush(f),
                Some(Act::GoTo) => Op::GoTo(f),
                Some(Act::Kludge) => Op::Kludge(f),
                Some(Act::LastRun) => Op::ShowRun(f),
                None => return Action::Nothing,
            },
            _ => return Action::Nothing,
        };
        Action::Folders(op)
    }
    fn hint(&self) -> String {
        "Search the folders of your terminal tabs".into()
    }
    fn detail(&self, id: u64) -> Option<Detail> {
        let (k, f, _) = split(id);
        if k != K_RUN {
            return None;
        }
        let r = self.run_of(f)?;
        let name = self.folder(f).map(|x| x.name()).unwrap_or_default();
        Some(Detail {
            title: format!("{name} · {}", r.title),
            body: r.body(),
        })
    }
    fn detail_keys(&self, id: u64) -> Vec<String> {
        let m = crate::platform::MOD_LABEL;
        let (k, f, _) = split(id);
        let Some(r) = self.run_of(f).filter(|_| k == K_RUN) else {
            return Vec::new();
        };
        let mut v = Vec::new();
        if r.running() {
            v.push(format!("{m}k stop"));
        }
        if run::lock(&r.out).url.is_some() {
            v.push(format!("{m}Enter open the pull request"));
        }
        v
    }
    fn on_open(&mut self) {
        self.used = std::time::Instant::now();
        // Read the tabs again on each open (a level inside keeps its
        // folder: only the top reloads, `visit`).
        if !matches!(self.list, Load::Loading) {
            self.list = Load::Idle;
        }
    }
    fn visit(&mut self, path: &[usize], _query: &str, wake: &Waker) {
        self.used = std::time::Instant::now();
        self.take_done(wake);
        match path.first() {
            None => {
                if self.list == Load::Idle {
                    self.reload_list(wake);
                }
            }
            Some(&f) => {
                if self.list == Load::Idle {
                    // Opened straight at a level (a test, a tuck): the list first.
                    self.reload_list(wake);
                    return;
                }
                let idle = self.repos.get(&f).is_none_or(|d| d.status == Load::Idle);
                if idle && self.folder(f).is_some() {
                    self.load_repo(f, wake);
                }
            }
        }
    }
    fn reload(&mut self, path: &[usize]) {
        match path.first() {
            None => self.list = Load::Idle,
            Some(&f) => {
                if let Some(d) = self.repos.get_mut(&f) {
                    d.status = Load::Idle;
                    d.pr = PrState::Unknown;
                }
            }
        }
    }
    fn open_detail(&mut self, id: u64, wake: &Waker) {
        let (k, f, n) = split(id);
        if k != K_FILE {
            return;
        }
        let Some(root) = self.folder(f).map(|x| x.root.clone()) else {
            return;
        };
        let Some(e) = self.repo_status(f).and_then(|s| s.entries.get(n)).cloned() else {
            return;
        };
        let key = diff_key(&e);
        if self.diffs.contains_key(&(f, key.clone())) {
            return;
        }
        self.diffs.insert((f, key.clone()), Load::Loading);
        let (git, tx, wake, epoch) = (self.git.clone(), self.tx.clone(), wake.clone(), self.epoch);
        std::thread::spawn(move || {
            let r = match git::diff_args(&e) {
                Some(args) => git
                    .read_bytes(
                        &root,
                        &args.iter().map(String::as_str).collect::<Vec<_>>(),
                        git::DIFF_LIMIT,
                        git::DIFF_CAP,
                    )
                    .map(|b| String::from_utf8_lossy(&b).into_owned()),
                None => untracked_text(&root, &e.path),
            };
            let _ = tx.send(Done::Diff(epoch, f, key, r));
            wake();
        });
    }
    fn on_hide(&mut self) {
        self.typing = None;
        self.armed.clear();
    }

    /// Unreleased (`sweep`): each repository's last run, a day after it
    /// started (32 at most); after a day unused with nothing held, the
    /// list, its git states and diffs (read again on the next open, as
    /// each open does).
    fn sweep(&mut self, now: std::time::Instant, held: &InUse) {
        let keep_all = !held.is_empty();
        sweep::prune_runs(
            &mut self.runs,
            now,
            |r| r.since,
            |_, r| keep_all || r.running(),
        );
        if sweep::stale(self.used, now) && held.is_empty() && !matches!(self.list, Load::Loading) {
            self.epoch += 1;
            self.list = Load::Idle;
            self.repos.clear();
            self.diffs.clear();
            self.states.clear();
            self.stamp += 1;
        }
    }
    fn take_handoff(&mut self) -> bool {
        std::mem::take(&mut self.handoff)
    }
    fn take_status(&mut self) -> Option<String> {
        (!self.status.is_empty()).then(|| self.status.remove(0))
    }
}

/// A stash's age (`5 m`, `2 d`).
fn stash_age(when: i64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    super::notes::age(now.saturating_sub(when).max(0) as u64)
}

fn diff_key(e: &Entry) -> String {
    format!("{}:{}", e.group.word(), e.path)
}

impl FoldersSource {
    fn entry_of(&self, id: u64) -> Option<(usize, &Entry)> {
        let (k, f, n) = split(id);
        if k != K_FILE {
            return None;
        }
        Some((f, self.repo_status(f)?.entries.get(n)?))
    }
}

impl Hits for FoldersSource {
    fn is_hit(&self, id: u64) -> bool {
        self.entry_of(id).is_some()
    }
    fn hit_preview(&self, id: u64) -> Option<Preview> {
        let (f, e) = self.entry_of(id)?;
        let what = format!("{} · {}", e.group.word(), e.what);
        Some(match self.diffs.get(&(f, diff_key(e))) {
            Some(Load::Ready(t)) if t.trim().is_empty() => preview_of(
                &e.path,
                &what,
                vec![vec![Span::dim("(no text difference: a mode or a binary)")]],
                1,
            ),
            Some(Load::Ready(t)) => diff_preview(&e.path, &what, t),
            Some(Load::Failed(err)) => {
                preview_of(&e.path, &what, vec![vec![Span::dim(err.clone())]], 1)
            }
            _ => preview_of(&e.path, &what, vec![vec![Span::dim("…")]], 1),
        })
    }
    fn has_lines(&self, id: u64) -> bool {
        self.entry_of(id).is_some_and(|(f, e)| {
            matches!(
                self.diffs.get(&(f, diff_key(e))),
                Some(Load::Ready(_) | Load::Failed(_))
            )
        })
    }
    fn wants_lines(&self, id: u64) -> bool {
        self.entry_of(id)
            .is_some_and(|(f, e)| !self.diffs.contains_key(&(f, diff_key(e))))
    }
    fn stamp(&self) -> u64 {
        self.stamp
    }
}
