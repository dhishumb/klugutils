//! Issei (3.12.0, plan `docs/plans/pluck-issei.md`): the user's "one env
//! store and launcher for all your projects", as nested menus over its
//! CLI. "lastly can we also build a last tab called issei."
//!
//! ```text
//! Issei
//!   Projects       each project's apps (Enter: an app's details)
//!   Env            project › local | dev | qa | prod › app › its keys
//!   Run            a row per saved profile and per project (3.24.0),
//!                  Restore after a crash (1.6.0: the open runs first)
//!   Stories        `story show` (Enter), branch (Ctrl+Enter); a typed key
//!                  adds one, `@userid` finds theirs in Jira (3.26.0);
//!                  your open Jira issues follow yours (3.33.0)
//!   Lint           the findings, errors first
//!   Doctor
//!   Help
//!   Open Issei     the Ply sessions to type `issei` into
//! ```
//!
//! Built like the Kludge source: an arena of nodes (a row's `id` is its
//! node), lazy levels loaded on a thread when first shown and kept for
//! `FRESH` across opens, `Ctrl+r` reloads; every call goes through a
//! `Runner` (never a shell), with a timeout, logged as verb, exit code
//! and time, never its output (`sources::cli`). A project's keys work as
//! a Kludge profile's (`sources::env`): masked until `Ctrl+e`, copied for
//! real, edited with the value on stdin. A launch streams into a run
//! view the source keeps (`launch.rs`) and is stopped with SIGTERM only.
//!
//! Issei 1.4.0 has the verbs (`--json`, `env`, `launch --json`); an older
//! one's levels say `needs a newer Issei (1.4.0 or later)`, from `issei
//! --version` or from clap's usage error. 1.6.0 (3.13.0) knows a run's
//! owner: the Restore row lists `restore --dry-run --json` before it
//! restores, the daemon restores the crashed runs at start
//! (`restore.rs`), and `env set | unset` answer `--json`. 1.6.3 (3.14.1)
//! gives each file of a run its state, so the Restore level flags a LOST
//! file (its backup gone) from the dry run itself.
//!
//! 3.16.0 (plan `docs/plans/pluck-ply.md`): "where should this run?" With
//! Ply 2.7.0, Enter on a launch (or a profile) opens a picker level
//! (`Item::Places`, reached as child `PICK`): the Ply sessions in the
//! project's root, the other live ones, those on disk, a new session
//! named after the project (or the name typed), and Here in Pluck (the
//! run view, as before). The place picked last for the project is
//! highlighted (config `run_places`), so Enter twice launches. A Ply
//! launch is `ply run … --tab --keep -- issei launch …` (human output,
//! never `--json`), with the launch PATH; Pluck tracks its pane under Run
//! ("Running in Ply", `inply.rs`) and `Ctrl+k` closes it through Ply
//! (SIGHUP: Issei puts the `.env` files back). Open Issei uses the same
//! picker. Issei 1.8.0's env policy: an app's own (Projects › app › Env
//! policy, `app set --env-policy`), the one a launch will use in its
//! row's hint, `Ctrl+p` for a one-off `--env-policy`, and the `env`
//! event's policy and kept keys in the run view.
//!
//! 3.17.4: the picker offers a new pane in a Ply window already open
//! first (`ply::choices`). With Ply 3.2.0 (`ply::FOCUS`), `Ctrl+g` on a
//! Running in Ply row goes to it (`ply focus-pane`), and the picker of a
//! launch that already runs in Ply starts with "Go to the running one"
//! (`Item::GoTo`), highlighted.
//!
//! 3.18.0, Issei 2.1.0's venvs: the run view shows each app's pre-flight
//! `info` line (the venv it runs in) dim, never as a warning, and under
//! the plan a `venv …` line per app (`venv none` for a Python app the
//! no-venv warning named); an import error's `fail` reason is drawn
//! whole, a part a line. An app's details show its *venv* setting
//! read-only, with the `issei app set … --venv` that changes it.
//!
//! 3.19.0, Issei 2.2.0's work token (`token.rs`): a Token level after
//! Doctor. Its first row is `issei token --json` in words (`token:
//! cached, expires in 42m · host`, or the line it failed with); Refresh
//! (`--refresh`), Test (`token test [KEY]`, the KEY typed at the level),
//! Set Jira token and Set client secret (the panel's value field, the
//! value on stdin only), Clear… (Enter twice) and Settings (`settings get
//! --json`'s work keys; each edited in the value field, a secret one on
//! stdin, `********` until then). Never `--print`: Pluck has no use for
//! the bare token. Below 2.2.0 the level is one dim row.
//!
//! 3.24.0 (plan `docs/plans/pluck-run-debug-http.md`): "i think the run
//! debug menu options could be cleaned up". Run is one row per project
//! and per profile, the env on the row (Left and Right, config
//! `run_envs`); Enter runs, `Ctrl+t` tests, Shift+Enter debugs in 3.25.0.
//! Issei 3.0.0's per-app profiles (`"default": true`) are left out.
//!
//! 3.26.0 (plan `docs/plans/pluck-flows-export-jira.md`): "jira needs a
//! little more help our tickets have format like PR....-21... the text
//! and number with a - in the middle. i also want to pull up stories by
//! userid." At Stories, a Jira key typed whole (`browser::jira_key`, any
//! case) that is not stored yet is `Add story PROJ-2134`, first: `issei
//! story add PROJ-2134` (upper case), then Stories lists again; a stored
//! one is just its row. `@userid` (`@me`) is `Find @userid's open Jira
//! issues`: Enter (never a keypress) opens its level (child `FIND`), `issei
//! story find @userid --json` on a thread (Issei 3.1.0; before, the row
//! says what it needs). Each issue reads `KEY  status  summary
//! assignee`; a stored one is tagged `stored` and opens as a story, any
//! other is added on Enter. `Include done` lists them with `--all`. Exit
//! 3 (no Jira URL or token, a 401 or 403) says where Pluck sets them
//! (Token › Settings, Set Jira token), exit 1 Issei's line, `[]` `no open
//! issues for @userid`.
//!
//! 3.33.0 (plan `docs/plans/pluck-issei-my-jira-stories.md`): "this can
//! be more feature rich where when i land on story i see open and in
//! progress stories and have the option of moving on from here", that is
//! "those stories show in the list. then the flow continues as we have
//! designed". Opening Stories runs `story list --json` as before and
//! `story find @me --json` on a thread of its own (`ask_mine`, Issei
//! 3.1.0; before it, never). Your stored stories show at once; the Jira
//! issues that are not stored join below them when `find` answers, in its
//! order, `KEY  summary`, hint `Jira · <status> · not added`, then Help.
//! Each keeps its node across fetches (`Mine::nodes`), so the panel keeps
//! the highlight on its row when they join (`mine_waiting`,
//! `take_mine_joined`). Enter adds one (`story add KEY`, the 3.26.0
//! `Item::StoryAdd`); Stories lists again with the cursor on it, a stored
//! story now. Exit 3 is one dim `Jira: <Issei's line>` row whose Enter
//! opens Token › Settings (`Item::JiraUnset`, `Op::JiraSettings`); any
//! other failure one dim `Jira: <the error>` row; `[]` nothing. Typing
//! filters both groups; the typed-key and `@who` rows still lead. They
//! are fetched again each time Stories is entered or lists again.

pub mod debug;
pub mod editor;
pub mod inply;
mod keep;
pub mod launch;
pub mod native;
pub mod parse;
pub mod restore;
pub mod token;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::browser::{jira_key, jira_person};
use super::cli::{self, Armed, Bin, Runner, Tool};
use super::env::{EnvEntry, Envs, KeyEdit, KeyEditor};
use super::sweep::{Arena, InUse};
use super::{Action, Body, Detail, RunState, Source, SourceId, Span, Waker};
use crate::app::Row;
use crate::command;
use crate::platform::MOD_LABEL;
use crate::ply;
use inply::PlyRun;
use launch::{Run, RunKind, RunOut, lock, run_tag, run_thread};
pub use parse::NEEDS_NEWER;
use parse::{
    ENVS, ISSEI_MASK, OUTCOMES, OWNER_AWARE, POLICIES, POLICY, POLICY_NEWER, Project,
    RESTORE_BY_RUN, RestorePlan,
};
use token::{Clear, Secret, TOKEN, TOKEN_NEWER};

/// The root entry, the breadcrumb's first crumb.
pub const NAME: &str = "Projects";
/// Rows of the top level, for sizing the panel before it shows.
pub const TOP_ROWS: usize = 9;
/// `issei token`: it may fetch one from the token endpoint.
const TOKEN_TIMEOUT: Duration = Duration::from_secs(30);
/// Listings, shows, an `env set`: 10–30 ms measured.
const LIST_TIMEOUT: Duration = Duration::from_secs(10);
/// `doctor` asks the local model servers (0.6 s measured).
const DOCTOR_TIMEOUT: Duration = Duration::from_secs(30);
/// A level loaded longer ago is loaded again on the next open.
const FRESH: Duration = Duration::from_secs(60);
/// An error row's id: this bit plus the failed group's node.
const ERROR_ID: u64 = 1 << 63;
/// A dim note (loading…): nothing to open.
pub const INFO_ID: u64 = u64::MAX;
/// A run view's detail id: this bit plus the row's node.
pub const RUN_ID: u64 = 1 << 62;
/// A "Running in Ply" row: this bit plus its index in `ply_runs`.
pub const PLY_ID: u64 = 1 << 61;
/// The picker's row for a typed session name: this bit plus the level's
/// node.
const TYPED_ID: u64 = 1 << 60;
/// The child index of the picker level a launch opens (`Op::Pick`).
pub const PICK: usize = usize::MAX;
/// The child index of a chooser (3.25.0: the debug chooser, a story's
/// repos), before any picker.
pub const CHOOSE: usize = usize::MAX - 1;
/// The child index of a person's Jira issues (3.26.0: `Op::Find`).
pub const FIND: usize = usize::MAX - 2;

/// Issei's calls in the log and in what a failure says.
pub const TOOL: Tool = Tool {
    log: "issei",
    name: "Issei",
    newer: NEEDS_NEWER,
};

/// The `issei` CLI, looked up once per run. None off macOS and Linux
/// (3.38.0: Linux too, behind the same version checks).
pub fn detect() -> Option<PathBuf> {
    static BIN: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    BIN.get_or_init(|| {
        if !cfg!(any(target_os = "macos", target_os = "linux")) {
            return None;
        }
        let home = home_dir();
        let found = cli::find_binary(
            "issei",
            std::env::var_os("PATH").as_deref(),
            home.as_deref(),
            command::is_executable,
        );
        match &found {
            Some(p) => say!("issei: found {}", p.display()),
            None => say!(
                "issei: no issei CLI in PATH, ~/.local/bin, /opt/homebrew/bin or /usr/local/bin; \
                 the Issei source is off"
            ),
        }
        found
    })
    .clone()
}

fn home_dir() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|d| d.home_dir().to_path_buf())
}

/// What a node stands for (also what a run is kept under, so a level
/// loaded again finds its rows' runs).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Item {
    /// What a freed node's id reads as (Unreleased, `Node::gone`).
    Gone,
    Top,
    Projects,
    Project {
        slug: String,
    },
    App {
        slug: String,
        id: String,
    },
    Env,
    /// A project's keys (`env show <slug>`): its envs below.
    EnvProject {
        slug: String,
    },
    EnvName {
        slug: String,
        env: String,
    },
    EnvApp {
        slug: String,
        env: String,
        app: String,
    },
    /// One key (its value is in `IsseiSource::env`).
    EnvKey {
        slug: String,
        env: String,
        app: String,
        key: String,
        secret: bool,
    },
    Run,
    /// A saved run profile's launch (`launch --profile`): `env` the one it
    /// runs in, `saved` its own (`--env` only when they differ), `mode`
    /// a one-off one (`test`; empty: its own); `project`: its first app's
    /// (where its Ply tab opens). Never a row (3.24.0): a node of its own
    /// that the profile's row launches (`IsseiSource::launch_node`).
    Profile {
        name: String,
        env: String,
        saved: String,
        mode: String,
        project: String,
    },
    /// A project's row in Run (3.24.0): Enter runs it in the env on the
    /// row, `Ctrl+t` tests, Left and Right change the env.
    RunProject {
        slug: String,
    },
    /// A saved profile's row in Run (3.24.0): its own env and mode;
    /// `members` its apps as (project, app) (3.25.0: the debug chooser).
    RunProfile {
        name: String,
        env: String,
        mode: String,
        project: String,
        apps: usize,
        members: Vec<(String, String)>,
    },
    /// 3.49.0: Run's `Sync dependencies` group: a row per app Issei
    /// reports a sync command for (`list --json`'s `sync`, Issei 6.1.0).
    SyncApps,
    /// One of them: Enter runs its command in session `issei`, tab
    /// `sync - <slug>/<app>`.
    Sync {
        slug: String,
        app: String,
    },
    /// 3.50.0: a target of the project's root Makefile (Issei 7.1.0's
    /// `make`), a row `make <target>` under the project in All projects.
    /// 3.52.0: Enter runs `make <target>` in the project's root here in
    /// the panel (its run view); Shift+Enter in session `issei`, tab `make
    /// - <slug>: <target>`, the pane kept for its output.
    Make {
        slug: String,
        target: String,
    },
    /// The debug chooser of Run row `row` (3.25.0): its apps, each debug
    /// or run, reached as child `CHOOSE`.
    DebugApps {
        row: usize,
    },
    /// One app of it: `app` as `planned.apps[].app` has it; `adapter`
    /// None: it runs (no debugger Kludge attaches to).
    DebugApp {
        row: usize,
        app: String,
        adapter: Option<String>,
    },
    /// A story's repos to branch in (Issei 3.0.0, several), reached as
    /// child `CHOOSE`.
    BranchRoots {
        key: String,
    },
    /// Branch in Kludge's Git tab: `kludge --tab g` in `root`, in the
    /// place picked (Issei 3.0.0; it replaces `story prep`).
    Branch {
        key: String,
        root: String,
    },
    /// A project's launch in an env and a mode: never a row (3.24.0), a
    /// node of its own that the project's row launches.
    Launch {
        slug: String,
        env: String,
        mode: String,
    },
    /// Restore after a crash: `issei restore` on a second Enter (1.4–1.5);
    /// 1.6.0, a level of the open runs `restore --dry-run --json` lists.
    Restore,
    /// An open run of the dry run (`restore`: it would be restored).
    OpenRun {
        run: u64,
        restore: bool,
    },
    /// Restore the runs listed, on a second Enter.
    RestoreNow,
    Stories,
    Story {
        key: String,
        url: Option<String>,
    },
    /// 3.26.0: `Add story KEY` (a key typed at Stories), or an issue `story
    /// find` listed that is not stored yet: Enter runs `story add KEY`.
    StoryAdd {
        key: String,
    },
    /// 3.26.0 (Issei 3.1.0): `who`'s Jira issues (`story find @who
    /// --json`; `all`: `--all`, done ones too), a level loaded on Enter.
    StoryFind {
        who: String,
        all: bool,
    },
    /// 3.33.0: the dim `Jira: …` row at Stories when `story find @me`
    /// exits 3 (no Jira address or token, or Jira refused them): Enter
    /// opens Token › Settings.
    JiraUnset,
    Lint,
    /// A lint finding: its detail's text.
    Finding {
        text: String,
    },
    Doctor,
    /// `issei [verb] --help`.
    Help {
        verb: Option<&'static str>,
    },
    /// The Ply sessions to type `argv` into (Open Issei); with Ply 2.7.0
    /// the places to run it in.
    Sessions {
        argv: Vec<String>,
    },
    Session {
        name: String,
        attached: bool,
        argv: Vec<String>,
    },
    /// An app's details, under the app with Issei 1.8.0 (its env policy
    /// beside them).
    AppDetails {
        slug: String,
        id: String,
    },
    /// An app's env policy: the level of the four choices.
    AppPolicy {
        slug: String,
        id: String,
    },
    /// One of them (`replace`, `issei-wins`, `project-wins`, `inherit`).
    PolicyPick {
        slug: String,
        id: String,
        policy: String,
    },
    /// "Where should this run?" for node `of` (a launch, a profile).
    Places {
        of: usize,
    },
    /// One place: Enter runs node `of` (a launch, a profile, or the Open
    /// Issei level itself) there.
    Place {
        of: usize,
        place: ply::Place,
    },
    /// The picker's "Go to the running one" (Ply 3.2.0): the pane of a
    /// Running in Ply row with the launch's title.
    GoTo {
        session: String,
        pane: u64,
        title: String,
    },
    /// Issei 2.2.0's work token (`token.rs`): its level.
    Token,
    /// The first row: `issei token --json` in words (or what it said).
    TokenStatus,
    /// `issei token --refresh --json`.
    TokenRefresh,
    /// `issei token test [KEY] --json`, the KEY typed at the level.
    TokenTest,
    /// Set Jira token, Set client secret: the value on stdin.
    TokenSet {
        which: Secret,
    },
    /// Clear…: its three rows.
    TokenClears,
    /// `issei token clear --jira | --client-secret | --cached --json`,
    /// on a second Enter.
    TokenClear {
        what: Clear,
    },
    /// The work settings (`settings get --json`).
    WorkSettings,
    /// One of them: Enter edits it (`prefill`: what the field starts
    /// with, never a secret's value).
    Setting {
        key: String,
        label: String,
        hidden: bool,
        prefill: String,
    },
}

impl Item {
    /// Counted in a group's dim count.
    fn counts(&self) -> bool {
        matches!(
            self,
            Item::Project { .. }
                | Item::App { .. }
                | Item::EnvProject { .. }
                | Item::EnvKey { .. }
                | Item::RunProfile { .. }
                | Item::RunProject { .. }
                | Item::Story { .. }
                | Item::Finding { .. }
                | Item::OpenRun { .. }
                | Item::Setting { .. }
        )
    }

    /// A subtree the count and the search skip.
    fn aside(&self) -> bool {
        matches!(
            self,
            Item::Sessions { .. }
                | Item::Lint
                | Item::Places { .. }
                | Item::AppPolicy { .. }
                | Item::Token
                | Item::StoryFind { .. }
        )
    }

    /// A level that needs the 1.4.0 verbs.
    fn gated(&self) -> bool {
        !matches!(
            self,
            Item::Top
                | Item::Help { .. }
                | Item::Sessions { .. }
                | Item::Session { .. }
                | Item::Places { .. }
                | Item::Place { .. }
                | Item::GoTo { .. }
        )
    }

    /// A launch into prod (asks twice).
    fn prod(&self) -> bool {
        matches!(self, Item::Launch { env, .. } | Item::Profile { env, .. } if env == "prod")
    }

    /// A row of Run that launches (a project, a profile; 3.24.0).
    fn run_row(&self) -> bool {
        matches!(self, Item::RunProject { .. } | Item::RunProfile { .. })
    }

    /// A row whose one command runs in its own tab of session `issei`
    /// (3.49.0 Sync dependencies, 3.50.0 a make target): Enter starts it
    /// or goes to it, `Ctrl+k` stops it, `Ctrl+g` goes to it, `Ctrl+o`
    /// shows the command. 3.52.0: a make target runs in the panel on
    /// Enter, in its tab on Shift+Enter; `Ctrl+k` stops either.
    fn tab_row(&self) -> bool {
        matches!(self, Item::Sync { .. } | Item::Make { .. })
    }
}

/// A parsed level, before it goes into the arena.
#[derive(Clone, Debug)]
pub struct Built {
    pub text: String,
    pub hint: String,
    pub item: Item,
    pub kids: BuiltKids,
}

#[derive(Clone, Debug)]
pub enum BuiltKids {
    Leaf,
    Static(Vec<Built>),
    Lazy,
}

impl Built {
    fn leaf(text: &str, hint: &str, item: Item) -> Built {
        Built {
            text: text.into(),
            hint: hint.into(),
            item,
            kids: BuiltKids::Leaf,
        }
    }
    fn group(text: &str, hint: &str, item: Item, kids: Vec<Built>) -> Built {
        Built {
            text: text.into(),
            hint: hint.into(),
            item,
            kids: BuiltKids::Static(kids),
        }
    }
    fn lazy(text: &str, hint: &str, item: Item) -> Built {
        Built {
            text: text.into(),
            hint: hint.into(),
            item,
            kids: BuiltKids::Lazy,
        }
    }
    fn help(verb: Option<&'static str>) -> Built {
        let hint = match verb {
            Some(v) => format!("issei {v} --help"),
            None => "issei --help".into(),
        };
        Built::leaf("Help", &hint, Item::Help { verb })
    }
}

#[derive(Clone, Debug)]
enum Load {
    Idle,
    Loading,
    Ready { kids: Vec<usize>, at: Instant },
    Failed(String),
}

#[derive(Clone, Debug)]
enum Kids {
    Leaf,
    Static(Vec<usize>),
    Lazy(Load),
}

#[derive(Clone, Debug)]
struct Node {
    text: String,
    hint: String,
    item: Item,
    kids: Kids,
}

impl Node {
    /// What a freed node's id reads as (`sweep::Arena`): a leaf that does
    /// nothing.
    fn gone() -> Node {
        Node {
            text: String::new(),
            hint: String::new(),
            item: Item::Gone,
            kids: Kids::Leaf,
        }
    }
}

enum DetailState {
    Loading,
    Ready(String),
    Failed(String),
}

/// What `issei --version` said, and when.
enum Version {
    Unknown,
    Asking,
    /// None: a version line it could not read (the calls then decide).
    Known(Result<Option<(u32, u32, u32)>, String>, Instant),
}

/// Something the panel does for an Issei row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    /// Start node `n`'s run (a launch, a prep, a restore) unless it is
    /// running, and show its view.
    Run(usize),
    /// The same, with `--force` (pre-flight warnings refused it).
    Force(usize),
    /// Show node `n`'s last run.
    LastRun(usize),
    /// Edit node `n`'s value: fetched, then the field.
    EditKey(usize),
    /// Type `argv` into Ply session `session`, then bring Plyterm forward
    /// (a Ply before 2.7.0).
    TypeInto {
        session: String,
        attached: bool,
        argv: Vec<String>,
    },
    /// "Where should this run?" for node `n` (a launch, a profile): the
    /// picker level, reached as child `PICK`.
    Pick(usize),
    /// Run what place row `n` is for, there.
    RunIn(usize),
    /// The same, in a session typed at the picker of node `of`.
    RunTyped { of: usize, place: ply::Place },
    /// Set an app's env policy (a `PolicyPick` row).
    SetPolicy(usize),
    /// Enter (`test`: `Ctrl+t`) on Run's row `row` (3.24.0): its launch
    /// in the env on the row (`IsseiSource::launch_row`).
    Launch { row: usize, test: bool },
    /// Shift+Enter on Run's row `row` (3.25.0): debug it
    /// (`IsseiSource::debug`).
    Debug { row: usize },
    /// Enter in its chooser: start the debug tab for row `row`.
    DebugStart { row: usize },
    /// `Ctrl+Enter` on a story with Issei 3.0.0: Branch in Kludge's Git
    /// tab (its repos read first).
    Branch(usize),
    /// Enter on `Find @who's open Jira issues` (3.26.0): the level of
    /// node `n`, reached as child `FIND`.
    Find(usize),
    /// Enter on `Add story KEY` or an issue not stored yet: `story add`.
    AddStory(usize),
    /// Enter on the dim `Jira: …` row at Stories (3.33.0, exit 3): the
    /// panel opens Token › Settings (`IsseiSource::settings_path`).
    JiraSettings,
    /// 3.49.0: Enter on a `Sync dependencies` row (node `n`): its command
    /// in its tab of session `issei`.
    Sync(usize),
    /// 3.50.0: Enter on a `make <target>` row (node `n`): `make <target>`
    /// in its tab of session `issei`. 3.52.0: in the panel, its run view
    /// (`IsseiSource::make`).
    Make(usize),
    /// 3.52.0: Shift+Enter on a `make <target>` row: in its tab of
    /// session `issei`, as 3.50.0's Enter (`IsseiSource::make_in_ply`).
    MakeInPly(usize),
    /// 3.49.0: `Ctrl+o` on a Run or Sync row: the detail `id` (its tab's,
    /// what it said and why it failed; or the sync command).
    Show(u64),
}

/// What Shift+Enter (or Enter in the chooser) did (3.25.0).
#[derive(Debug, PartialEq, Eq)]
pub enum DebugGo {
    /// The chooser: the panel goes to child `CHOOSE`.
    Choose,
    /// The debug tab is on its way to Ply.
    Started,
    /// Nothing (a version said, prod's first press, nothing to debug).
    Wait,
}

/// Where the panel goes once an answer is in (3.25.0, `take_nav`).
#[derive(Debug, PartialEq, Eq)]
pub enum Nav {
    /// The picker of node `n` (child `PICK`).
    Pick(usize),
    /// The chooser (child `CHOOSE`).
    Choose,
}

/// What Enter or `Ctrl+t` on a Run row did (3.24.0).
#[derive(Debug, PartialEq, Eq)]
pub enum RowLaunch {
    /// 3.49.0: on its way to its tab of Ply session `issei` (or to the
    /// tab already running it): the panel hands off.
    InPly,
    /// Show run view `id` (it runs here, or it just started here).
    Show(u64),
    /// Nothing yet (prod's first press, an error said).
    Wait,
}

/// What Enter on a place did.
#[derive(Debug, PartialEq, Eq)]
pub enum RunIn {
    /// Here in Pluck: the panel starts node `n`'s run and shows it.
    Here(usize),
    /// `ply run` is on its way: the panel leaves the picker.
    Started,
    /// Nothing yet (a prod launch's first press, an error said).
    Wait,
}

enum Target {
    Kids(usize),
    Detail(u64),
    Version,
    /// A project's values fetched again revealed (`Ctrl+e`).
    EnvValues,
    /// The value an edit starts from (`KeyEdit::seq`).
    Edit(u64),
    Status,
    Run,
    /// 3.33.0: `story find @me --json` for Stories.
    Mine,
}

enum Payload {
    /// A level; with the projects `list` gave when it is one of theirs.
    Kids {
        kids: Result<Vec<Built>, String>,
        projects: Option<Vec<Project>>,
        tally: Option<String>,
    },
    /// A project's keys: the level, and the values.
    Env {
        slug: String,
        revealed: bool,
        got: Result<(Vec<Built>, Vec<EnvEntry>), String>,
    },
    /// The project's values only (`Ctrl+e`).
    Values {
        slug: String,
        entries: Result<Vec<EnvEntry>, String>,
    },
    /// The Restore level: what `restore --dry-run --json` said.
    Plan(Result<RestorePlan, String>),
    Text(Result<String, String>),
    Version(Result<Option<(u32, u32, u32)>, String>),
    EditValue(Result<String, String>),
    /// An `env set` or `unset` ended: the footer line; the project lists
    /// again.
    Saved {
        slug: String,
        status: String,
    },
    Status(String),
    /// A run ended: the footer line; a restore's level lists again.
    /// `failed`: what a JSON restore could not put back (1.6.2).
    Ran {
        status: String,
        restore: bool,
        failed: Option<Vec<(u64, String)>>,
    },
    /// A picker level: what `ply ls --json` lists, or None for a Ply
    /// before 2.7.0 (or none).
    Places(Result<Option<ply::Listed>, String>),
    /// `ply run` answered; `track`: a launch (a "Running in Ply" row).
    PlyStarted {
        title: String,
        track: bool,
        got: Result<ply::Went, String>,
    },
    /// `ply ls --json` for the "Running in Ply" rows.
    PlyPoll(Result<Vec<ply::Session>, String>),
    /// A debug tab's worker (3.47.0): what it waits for, or why its flow
    /// failed, for the newest Running in Ply row titled `title` and the
    /// footer.
    DebugNote {
        title: String,
        note: inply::Note,
    },
    /// `ply focus-pane` answered for the Running in Ply row of this
    /// session, pane and title.
    Focused {
        session: String,
        pane: u64,
        title: String,
        got: Result<ply::Started, ply::FocusRefused>,
        /// 3.49.0: Enter on a target its tab runs already (one copy).
        already: bool,
    },
    /// `app set … --env-policy … --json` answered.
    PolicySet(Result<parse::AppPolicy, String>),
    /// A story's repo roots (`story show --json`), to branch in.
    BranchRoots {
        key: String,
        got: Result<Vec<(String, String)>, String>,
    },
    /// The Token level: what `token --json` said (an error: its line).
    Token(Result<token::Status, String>),
    /// `token --refresh --json` answered.
    Refreshed(Result<token::Status, String>),
    /// The Settings level: `settings get --json`'s work keys.
    Settings(Result<Vec<token::Setting>, String>),
    /// A person's issues (`story find --json`, 3.26.0).
    Found(Result<Vec<parse::Issue>, String>),
    /// `story add KEY` ended (node `n`'s row); Err: Issei's line.
    StoryAdded {
        key: String,
        node: usize,
        got: Result<(), String>,
    },
    /// A `token set` or `settings set` ended: the footer line; `key`: the
    /// setting (its row says a refusal, and the level lists again).
    WorkSaved {
        key: Option<String>,
        ok: bool,
        msg: String,
    },
}

struct Done {
    epoch: u64,
    target: Target,
    payload: Payload,
}

/// Where a key being added or edited goes.
pub struct AppEnv {
    pub slug: String,
    pub env: String,
    pub app: String,
}

pub struct IsseiSource {
    runner: Arc<dyn Runner>,
    bin: PathBuf,
    /// Unreleased: freed once nothing reaches them (`keep`); an id is
    /// never handed out twice (`sweep::Arena`).
    nodes: Arena<Node>,
    details: HashMap<u64, DetailState>,
    /// What `list` said last (an app's details, a project's apps).
    projects: Vec<Project>,
    /// The Lint row's tag once it ran (`6 errors · 9 warnings`).
    lint_tally: Option<String>,
    /// What the Restore level's dry run said (its rows' details, the runs
    /// Restore acts on).
    restore_plan: Option<RestorePlan>,
    /// What the last restore here could not put back, by run (1.6.2);
    /// None until one ran here, and the restore at start's is used. 1.6.3's
    /// dry run says LOST itself, but not why a file it still lists as
    /// `backup` was not put back (a dir it cannot write): this does. Not
    /// used with 1.7.0, whose dry run keeps each file's `last_error`.
    restore_failed: Option<Vec<(u64, String)>>,
    version: Version,
    runs: HashMap<Item, Run>,
    /// 3.52.0: `make`, for a target run in the panel (its args the
    /// target, run in the Makefile's dir; a fake in tests).
    pub(crate) make: Arc<dyn Runner>,
    /// `ply`, when found: Open Issei lists `ply ls`.
    pub(crate) ply: Option<Arc<dyn Runner>>,
    /// The level `visit` saw last (the Ply sessions list again on entry).
    last_level: Option<usize>,
    pub(crate) home: Option<PathBuf>,
    armed: Armed,
    /// Each project's values (`env show`), masked unless revealed.
    env: Envs,
    edit: Option<KeyEdit<AppEnv>>,
    edit_seq: u64,
    status: Vec<String>,
    /// A run (or a go-to) reached Ply's window (3.22.1, `take_handoff`).
    handed_off: bool,
    /// Config `issei_path` (empty: `launch::launch_path` builds one).
    path_setting: String,
    /// What `ply --version` said (Enter on a launch opens the picker with
    /// 2.7.0, or before it is known).
    ply_probe: ply::Probe,
    /// The picker level a launch opened (child `PICK`).
    picker: Option<usize>,
    /// A picker's row to highlight once it loaded: (its node, the row).
    preselect: Option<(usize, usize)>,
    /// Each picker level's sessions and where a new one would open (the
    /// typed name's row).
    picked: HashMap<usize, (Vec<ply::Session>, String)>,
    /// The row for the name typed at a picker: (its node, the row).
    typed: Option<(usize, ply::Choice)>,
    /// Config `run_places`: the place picked last, by project.
    places: BTreeMap<String, String>,
    /// Launches in Ply tabs, oldest first.
    ply_runs: Vec<PlyRun>,
    /// When `ply ls` was last asked for them, and whether it is out.
    ply_poll: Option<Instant>,
    polling: bool,
    /// A one-off `--env-policy` for a Run row's next launch (`Ctrl+p`),
    /// by the row's key (`row_key`).
    policy_once: HashMap<String, String>,
    /// Config `run_envs` (3.24.0): the env on each Run row, by its key
    /// (`issei:<slug>`, `issei-profile:<name>`); none: `local`, or a
    /// profile's own.
    envs: BTreeMap<String, String>,
    /// The node of each launch a Run row made (`launch_node`).
    launch_nodes: HashMap<Item, usize>,
    /// Each Run row's launch started last, by the row's key: what its
    /// tag, `Ctrl+Enter` and `Ctrl+o` are about.
    last_launch: HashMap<String, usize>,
    /// A prod launch confirmed on its row (the second Enter), and when:
    /// the picker's place does not ask a third time.
    prod_ok: Option<(Item, Instant)>,
    /// `kludge` (3.25.0: the debug tab's left pane, Branch's Git tab), and
    /// what `kludge --version` said, asked once per run.
    pub(crate) kludge: Option<(PathBuf, Arc<dyn Runner>)>,
    kludge_version: Arc<Mutex<debug::Known>>,
    kludge_asking: Arc<AtomicBool>,
    /// 3.56.0: `kludge debug --native-check --json`, asked once per run
    /// (`native::IsseiSource::ask_native`), and how long it may take.
    native_check: Arc<Mutex<native::Answer>>,
    native_asking: Arc<AtomicBool>,
    pub(crate) native_timeout: Duration,
    /// When the check (and the editor) was last asked: a not-ready answer
    /// is asked again when the source opens, at most once per
    /// `native::REASK_EVERY` (3.56.0).
    native_asked_at: Option<Instant>,
    /// Issei's editor and whether its CodeLLDB is there, asked once per
    /// run when a native app is listed and the route may be the editor's
    /// (`native::IsseiSource::ask_native`).
    native_editor: Arc<Mutex<Option<native::EditorAnswer>>>,
    native_editor_asking: Arc<AtomicBool>,
    /// Where the editors' extension folders are looked for (`$HOME`;
    /// tests set a scratch folder).
    pub(crate) native_home: Option<PathBuf>,
    /// Config `debug_apps`: the apps debugged, by Run row key.
    debug_sel: BTreeMap<String, Vec<String>>,
    /// Config `debug_editor` (3.47.0): `auto`, `kludge` or `editor`
    /// (`editor::decide`).
    debug_editor: String,
    /// The chooser level shown (child `CHOOSE`).
    chooser: Option<usize>,
    /// Where the panel goes once an answer is in (`take_nav`).
    nav: Option<Nav>,
    /// How often a debug launch asks `ply ls` whether its tab is there.
    pub(crate) debug_alive: Duration,
    /// How long a debug launch waits with nothing new before it stops
    /// waiting for apps that never reported (`debug::QUIET`).
    pub(crate) debug_quiet: Duration,
    /// Where events files go (None: `outside::dir`; a test's scratch).
    pub(crate) events_dir: Option<PathBuf>,
    /// What `token --json` (or `--refresh`) said last.
    token_status: Option<Result<token::Status, String>>,
    /// A token secret or a work setting being typed (`edit` is a project
    /// key's).
    work_edit: Option<KeyEdit<WorkAt>>,
    /// What `settings set` refused, by key (its row says it until the
    /// next save of it).
    setting_errors: HashMap<String, String>,
    /// What is typed at the Token level: Test's KEY.
    test_key: String,
    /// 3.26.0: the person's issues shown (child `FIND`), the nodes of the
    /// rows typing makes at Stories (`Add story KEY`, `Find @who…`), the
    /// stored issues `story find` listed (their `stored` tag), and the
    /// keys added here (stored, as Stories lists again).
    finder: Option<usize>,
    story_nodes: HashMap<Item, usize>,
    found_stored: std::collections::HashSet<usize>,
    added: std::collections::HashSet<String>,
    /// 3.33.0: your open Jira issues at Stories (`story find @me`).
    mine: Mine,
    /// Bumped when the tree resets: work started before is dropped.
    epoch: u64,
    tx: Sender<Done>,
    rx: Receiver<Done>,
    /// Unreleased (`sweep`): when the source was last opened or shown,
    /// and the arena's size after its last compaction.
    used: Instant,
    compacted: usize,
}

/// Your open Jira issues at Stories (3.33.0): `story find @me --json`,
/// fetched on a thread each time Stories is entered or lists again.
#[derive(Default)]
struct Mine {
    /// Fetch at the next visit of Stories (once the version is known).
    want: bool,
    /// The call is out.
    asking: bool,
    /// The answer joined since the panel last asked (`take_mine_joined`).
    joined: bool,
    /// The row node of each key, kept across fetches (a row's id stays).
    nodes: HashMap<String, usize>,
    /// The issues not stored, in `find`'s order (their nodes).
    rows: Vec<usize>,
    /// The dim row when `find` failed: its text, and whether it is exit
    /// 3's (Enter: Token › Settings, `unset`).
    note: Option<(String, bool)>,
    /// The `Item::JiraUnset` node (exit 3's row id).
    unset: Option<usize>,
    /// The key just added from Stories: its row is highlighted once
    /// Stories lists again.
    select: Option<String>,
}

fn top(bin: &str) -> Built {
    Built::group(
        NAME,
        "",
        Item::Top,
        vec![
            Built::lazy("All projects", "", Item::Projects),
            Built::lazy("Env", "each project's values per env", Item::Env),
            Built::lazy("Run", "profiles and launches", Item::Run),
            Built::lazy("Stories", "", Item::Stories),
            Built::lazy("Lint", "Enter runs issei lint", Item::Lint),
            Built::leaf(
                "Doctor",
                "issei doctor: model servers, ACP command, Kludge's store",
                Item::Doctor,
            ),
            Built::lazy(
                "Token",
                "the work token, its secrets and settings (Issei 2.2.0)",
                Item::Token,
            ),
            Built::help(None),
            Built::lazy(
                "Open project runner",
                "in one of your Ply sessions",
                Item::Sessions {
                    argv: vec![bin.to_string()],
                },
            ),
        ],
    )
}

/// Where a work edit goes (`IsseiSource::work_edit`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkAt {
    /// `token set --jira | --client-secret -`.
    Token(Secret),
    /// `settings set KEY VALUE` (`hidden`: `KEY -`, the value on stdin).
    Setting {
        key: String,
        label: String,
        hidden: bool,
    },
}

/// The Token level: the status row (`status`: `token --json` in words,
/// or the line it failed with), then what can be done.
fn token_level(status: &str) -> Vec<Built> {
    let clear = |what: Clear, text: &str| {
        Built::leaf(
            text,
            &format!("Enter twice: issei token clear {}", what.flag()),
            Item::TokenClear { what },
        )
    };
    vec![
        Built::leaf(status, "issei token", Item::TokenStatus),
        Built::leaf(
            "Refresh",
            "fetch a new one (issei token --refresh)",
            Item::TokenRefresh,
        ),
        Built::leaf(
            "Test",
            "type a KEY to test with it, then Enter (issei token test)",
            Item::TokenTest,
        ),
        Built::leaf(
            "Set Jira token",
            "typed hidden, sent on stdin",
            Item::TokenSet {
                which: Secret::Jira,
            },
        ),
        Built::leaf(
            "Set client secret",
            "typed hidden, sent on stdin",
            Item::TokenSet {
                which: Secret::ClientSecret,
            },
        ),
        Built::group(
            "Clear…",
            "the Jira token, the client secret, the cached token",
            Item::TokenClears,
            vec![
                clear(Clear::Jira, "Jira token"),
                clear(Clear::ClientSecret, "Client secret"),
                clear(Clear::Cached, "Cached token"),
            ],
        ),
        Built::lazy(
            "Settings",
            "Jira, the story API, the token endpoint (issei settings)",
            Item::WorkSettings,
        ),
        Built::help(Some("token")),
    ]
}

/// The Settings level: a row per work key, its value (a secret one as
/// `********`).
fn settings_level(list: &[token::Setting]) -> Vec<Built> {
    let mut v: Vec<Built> = list
        .iter()
        .map(|st| {
            Built::leaf(
                st.name(),
                &st.hint(),
                Item::Setting {
                    key: st.key.clone(),
                    label: st.name().to_string(),
                    hidden: st.hidden(),
                    prefill: st.edit_text(),
                },
            )
        })
        .collect();
    v.push(Built::help(Some("settings")));
    v
}

/// A token call's answer: stdout, or (it failed) the one line it said
/// on stderr, verbatim (a usage error's too: exit 2). Logged as `call`
/// is (verb, exit, time); `input` goes on stdin only.
fn said_call(
    r: &dyn Runner,
    args: &[String],
    input: Option<&[u8]>,
    timeout: Duration,
) -> Result<String, String> {
    let t = Instant::now();
    let (code, res) = match input {
        Some(i) => r.run_in(args, Some(i), timeout, None),
        None => r.run(args, timeout, None),
    };
    match res {
        Err(command::Failure::Exit(err)) => {
            let line =
                parse::store_closed(&err).unwrap_or_else(|| token::line(&cli::error_text(&err)));
            let _ = cli::reported(
                &TOOL,
                args,
                timeout,
                t,
                code,
                Err(command::Failure::Exit(err)),
            );
            Err(line)
        }
        other => cli::reported(&TOOL, args, timeout, t, code, other)
            .map(|o| o.text)
            .map_err(|e| token::line(&e)),
    }
}

/// `n app(s)` (or `n app`).
fn apps_words(n: usize) -> String {
    format!("{n} app{}", if n == 1 { "" } else { "s" })
}

/// What each env policy does, for its row.
fn policy_hint(p: &str) -> &'static str {
    match p {
        "replace" => "the .env holds Issei's values only",
        "issei-wins" => "the project's file kept line for line, Issei's keys written over it",
        "project-wins" => "the project's non-blank keys kept, Issei fills in the rest",
        _ => "Issei's env policy setting",
    }
}

/// An app of Projects: its details, or with Issei 1.8.0 (`policy`) a
/// group of its details and its env policy.
fn app_row(slug: &str, a: &parse::App, policy: bool) -> Built {
    let item = Item::App {
        slug: slug.to_string(),
        id: a.id.clone(),
    };
    if !policy {
        return Built::leaf(&a.id, &a.hint(), item);
    }
    let (slug, id) = (slug.to_string(), a.id.clone());
    let picks = POLICIES
        .iter()
        .chain(["inherit"].iter())
        .map(|p| {
            Built::leaf(
                p,
                policy_hint(p),
                Item::PolicyPick {
                    slug: slug.clone(),
                    id: id.clone(),
                    policy: p.to_string(),
                },
            )
        })
        .collect();
    Built::group(
        &a.id,
        &a.hint(),
        item,
        vec![
            Built::leaf(
                "Details",
                // Issei 2.1.0 lists each app's venv setting.
                if a.venv.is_some() {
                    "kind, dirs, ports, commands, venv"
                } else {
                    "kind, dirs, ports, commands"
                },
                Item::AppDetails {
                    slug: slug.clone(),
                    id: id.clone(),
                },
            ),
            Built::group(
                "Env policy",
                "what a launch does with the app's own .env",
                Item::AppPolicy { slug, id },
                picks,
            ),
        ],
    )
}

/// Projects: each project with its apps, then (3.50.0, Issei 7.1.0) a
/// row per target of its root Makefile, `make <target>`, its `## text`
/// as the hint; then Help.
fn projects_level(list: &[Project], home: Option<&Path>, policy: bool) -> Vec<Built> {
    let mut v: Vec<Built> = list
        .iter()
        .map(|p| {
            let mut apps: Vec<Built> = p.apps.iter().map(|a| app_row(&p.slug, a, policy)).collect();
            apps.extend(make_rows(p));
            let hint = format!(
                "{} · {}",
                apps_words(p.apps.len()),
                parse::tilde(&p.root, home)
            );
            Built::group(
                &p.slug,
                &hint,
                Item::Project {
                    slug: p.slug.clone(),
                },
                apps,
            )
        })
        .collect();
    v.push(Built::help(Some("list")));
    v
}

/// A project's make targets as rows (3.50.0): `make <target>`, the hint
/// its `## text` when the Makefile gives one, else the file it is from.
/// A name that is no safe single argument (`parse::safe_target`) is left
/// out.
fn make_rows(p: &Project) -> Vec<Built> {
    let Some(m) = &p.make else {
        return Vec::new();
    };
    let file = m.file_name();
    m.runnable()
        .map(|t| {
            let hint = match t.desc.as_deref().map(str::trim) {
                Some(d) if !d.is_empty() => d.to_string(),
                _ => format!("from {file}"),
            };
            Built::leaf(
                &format!("make {}", t.name),
                &hint,
                Item::Make {
                    slug: p.slug.clone(),
                    target: t.name.clone(),
                },
            )
        })
        .collect()
}

/// A make target's tab (3.50.0): `make - <slug>: <target>`.
pub fn make_title(slug: &str, target: &str) -> String {
    debug::kind_title("make", &format!("{slug}: {target}"))
}

/// Env: each project, its keys loaded when opened, then Help.
fn env_level(list: &[Project]) -> Vec<Built> {
    let mut v: Vec<Built> = list
        .iter()
        .map(|p| {
            Built::lazy(
                &p.slug,
                &format!("{} · local, dev, qa, prod", apps_words(p.apps.len())),
                Item::EnvProject {
                    slug: p.slug.clone(),
                },
            )
        })
        .collect();
    v.push(Built::help(Some("env")));
    v
}

/// A project's keys: local, dev, qa, prod, each with the project's apps
/// (`apps`, from `list`, so one with no keys is there too), each with its
/// keys in Issei's order.
fn env_project(slug: &str, apps: &[String], entries: &[EnvEntry]) -> Vec<Built> {
    let mut apps: Vec<String> = apps.to_vec();
    for e in entries {
        let app = e.part.split_once('/').map_or("", |(_, a)| a);
        if !app.is_empty() && !apps.iter().any(|a| a == app) {
            apps.push(app.to_string());
        }
    }
    ENVS.iter()
        .map(|env| {
            let kids = apps
                .iter()
                .map(|app| {
                    let part = parse::part(env, app);
                    let keys = entries
                        .iter()
                        .filter(|e| e.part == part)
                        .map(|e| {
                            Built::leaf(
                                &e.key,
                                "",
                                Item::EnvKey {
                                    slug: slug.to_string(),
                                    env: env.to_string(),
                                    app: app.clone(),
                                    key: e.key.clone(),
                                    secret: e.secret,
                                },
                            )
                        })
                        .collect();
                    Built::group(
                        app,
                        "",
                        Item::EnvApp {
                            slug: slug.to_string(),
                            env: env.to_string(),
                            app: app.clone(),
                        },
                        keys,
                    )
                })
                .collect();
            Built::group(
                env,
                "",
                Item::EnvName {
                    slug: slug.to_string(),
                    env: env.to_string(),
                },
                kids,
            )
        })
        .collect()
}

/// Run (3.24.0): a row per saved profile, then a row per project (the
/// env on the row, Enter runs it: "i think the run debug menu options
/// could be cleaned up"); Restore after a crash (`preview`, Issei 1.6.0:
/// the open runs listed first), Help. A profile Issei made for one app
/// (3.0.0, `"default": true`) is left out: the app's project is there.
fn run_level(profiles: &[parse::Profile], list: &[Project], preview: bool) -> Vec<Built> {
    let mut v: Vec<Built> = profiles
        .iter()
        .filter(|p| !p.generated())
        .map(|p| {
            let mode = if p.mode.is_empty() { "run" } else { &p.mode };
            Built::leaf(
                &p.name,
                &format!("(profile) · {mode} · {}", apps_words(p.apps.len())),
                Item::RunProfile {
                    name: p.name.clone(),
                    env: p.env.clone(),
                    mode: p.mode.clone(),
                    project: p
                        .apps
                        .first()
                        .and_then(|a| a["project"].as_str())
                        .unwrap_or("")
                        .to_string(),
                    apps: p.apps.len(),
                    members: p
                        .apps
                        .iter()
                        .map(|a| {
                            let f = |k: &str| a[k].as_str().unwrap_or("").to_string();
                            (f("project"), f("app"))
                        })
                        .collect(),
                },
            )
        })
        .collect();
    for p in list {
        v.push(Built::leaf(
            &p.slug,
            &apps_words(p.apps.len()),
            Item::RunProject {
                slug: p.slug.clone(),
            },
        ));
    }
    // 3.49.0: the apps Issei 6.1.0 reports a sync command for. 3.50.0: not
    // in a project with a root Makefile (Issei 7.1.0's `make`): its own
    // targets say how it installs, under the project in All projects.
    let syncs: Vec<Built> = list
        .iter()
        .filter(|p| p.make.is_none())
        .flat_map(|p| {
            p.apps.iter().filter_map(move |a| {
                let s = a.sync.as_ref().filter(|s| !s.argv.is_empty())?;
                let hint = if s.by.is_empty() {
                    s.line()
                } else {
                    format!("{} · from {}", s.line(), s.by)
                };
                Some(Built::leaf(
                    &sync_name(&p.slug, &a.id),
                    &hint,
                    Item::Sync {
                        slug: p.slug.clone(),
                        app: a.id.clone(),
                    },
                ))
            })
        })
        .collect();
    if !syncs.is_empty() {
        v.push(Built::group(
            "Sync dependencies",
            "uv sync, npm install, cargo fetch … per app, in a Ply tab",
            Item::SyncApps,
            syncs,
        ));
    }
    v.push(if preview {
        Built::lazy(
            "Restore after a crash",
            "the runs a killed launch left open, then issei restore",
            Item::Restore,
        )
    } else {
        Built::leaf(
            "Restore after a crash",
            "issei restore: stops what a killed launch left running, puts its .env files back",
            Item::Restore,
        )
    });
    v.push(Built::help(Some("launch")));
    v.push(Built {
        text: "Help: profiles".into(),
        ..Built::help(Some("profile"))
    });
    v
}

/// A sync row's name and its tab's (`sync - <name>`, 3.49.0): the app as
/// `slug/app`, or the slug alone when the app is named as its project.
pub fn sync_name(slug: &str, app: &str) -> String {
    if slug == app {
        slug.to_string()
    } else {
        format!("{slug}/{app}")
    }
}

/// The Restore level (Issei 1.6.0): a row per open run (`run 2 ·
/// demo-web`, started, owner alive or dead or unknown, files and apps;
/// tagged `restore` or `skip`), then the row that restores those it
/// would (`by_run`, 1.6.1: exactly those, by id). A run with a LOST file
/// (1.6.3: its backup gone, from the dry run itself) says so first, and
/// so does one whose file the last restore could not put back (`failed`,
/// 1.6.2; on 1.6.3 only a file the dry run still has to put back, as in a
/// dir it cannot write; 1.7.0's dry run says it itself, `last_error`).
fn restore_level(
    plan: &RestorePlan,
    by_run: bool,
    failed: &parse::NotPutBack,
    home: Option<&std::path::Path>,
) -> Vec<Built> {
    let mut v: Vec<Built> = plan
        .runs
        .iter()
        .map(|r| {
            Built::leaf(
                &r.title(),
                &r.hint(failed, home),
                Item::OpenRun {
                    run: r.run,
                    restore: r.restorable(),
                },
            )
        })
        .collect();
    let ids = plan.restorable();
    if !ids.is_empty() {
        let n = ids.len();
        let unknown = plan.ownerless();
        let mut hint = if by_run {
            format!(
                "issei restore {}: stops their apps, puts their .env files back",
                ids.iter()
                    .map(|i| format!("--run {i}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            )
        } else {
            "issei restore: stops their apps, puts their .env files back".to_string()
        };
        if unknown > 0 {
            hint.push_str(&format!(
                " · {unknown} with no owner recorded: if it is a launch running now, it is stopped \
                 too"
            ));
        }
        // 1.6.3: a LOST file is left as it is and keeps its run open.
        if let n @ 1.. = plan.lost_files() {
            hint.push_str(&format!(
                " · {} LOST (backup gone): left as it is, its run stays open",
                parse::count(n, "file")
            ));
        }
        v.push(Built::leaf(
            &format!("Restore {n} run{}", if n == 1 { "" } else { "s" }),
            &hint,
            Item::RestoreNow,
        ));
    }
    v
}

/// Stories: `KEY  summary` (`state · status`), then Help.
fn stories_level(list: &[parse::Story]) -> Vec<Built> {
    let mut v: Vec<Built> = list
        .iter()
        .map(|s| {
            Built::leaf(
                &format!("{}  {}", s.key, s.summary),
                &s.hint(),
                Item::Story {
                    key: s.key.clone(),
                    url: s.url.clone().filter(|u| !u.is_empty()),
                },
            )
        })
        .collect();
    v.push(Built::help(Some("story")));
    v
}

/// Lint's findings, errors first.
fn lint_level(l: &parse::Lint) -> Vec<Built> {
    l.sorted()
        .into_iter()
        .map(|f| Built::leaf(&f.line(), "", Item::Finding { text: f.text() }))
        .collect()
}

/// A level built from `list --json` by `f`, the projects kept.
fn listed(
    f: impl FnOnce(&[Project], Option<&Path>) -> Vec<Built> + Send + 'static,
    home: Option<PathBuf>,
) -> impl FnOnce(&dyn Runner) -> Payload + Send + 'static {
    move |r: &dyn Runner| {
        let args = s(&["list", "--json"]);
        match call(r, &args, LIST_TIMEOUT).and_then(|t| read(&args, parse::projects(&t))) {
            Ok(p) => Payload::Kids {
                kids: Ok(f(&p, home.as_deref())),
                projects: Some(p),
                tally: None,
            },
            Err(e) => Payload::Kids {
                kids: Err(e),
                projects: None,
                tally: None,
            },
        }
    }
}

/// `call` through Issei's `Tool`. A store this Mac cannot open (2.0.0's
/// Keychain lines, `parse::store_closed`) fails with that line alone,
/// verbatim (also when stdout came back empty), never a generic failure
/// or an empty list.
fn call(r: &dyn Runner, args: &[String], timeout: Duration) -> Result<String, String> {
    let t = Instant::now();
    let (code, res) = r.run(args, timeout, None);
    let closed = closed_line(&res);
    match cli::reported(&TOOL, args, timeout, t, code, res) {
        Ok(o) if o.text.trim().is_empty() => match parse::store_closed(&o.stderr) {
            Some(line) => Err(line),
            None => Ok(o.text),
        },
        Ok(o) => Ok(o.text),
        Err(e) => Err(closed.unwrap_or(e)),
    }
}

/// The store-closed line of a failed call (`parse::store_closed`).
fn closed_line<T>(res: &Result<T, command::Failure>) -> Option<String> {
    match res {
        Err(command::Failure::Exit(err)) => parse::store_closed(err),
        _ => None,
    }
}

/// `cli::call_in` (a value on stdin), a store-closed line as `call` has it.
fn call_in(
    r: &dyn Runner,
    args: &[String],
    input: &[u8],
    timeout: Duration,
) -> Result<String, String> {
    cli::call_in(&TOOL, r, args, Some(input), timeout)
        .map(|o| o.text)
        .map_err(|e| parse::store_closed(&e).unwrap_or(e))
}

/// A failed edit's footer: `KEY: its first line`, or a store-closed line
/// alone (it names the fix itself).
fn key_failed(key: &str, e: &str) -> String {
    parse::store_closed(e).unwrap_or_else(|| format!("{key}: {}", e.lines().next().unwrap_or("")))
}

fn read<T>(args: &[String], r: Result<T, String>) -> Result<T, String> {
    cli::read(&TOOL, args, r)
}

/// A call whose answer is on stdout also when it exits 1 (`lint --json`
/// with errors, 1.6.2's `restore --json` with errors): logged like
/// `call`; Err for any other failure (a store-closed line as `call` has
/// it).
pub(super) fn call_stdout(
    r: &dyn Runner,
    args: &[String],
    timeout: Duration,
) -> Result<String, String> {
    let (code, res) = cli::answer(&TOOL, r, args, timeout, None);
    let o = res.map_err(|f| cli::failure_text(&TOOL, args, timeout, code, f))?;
    let answered = !o.text.trim().is_empty();
    match (code, parse::store_closed(&o.stderr)) {
        (Some(0 | 1), _) if answered => Ok(o.text),
        (_, Some(line)) => Err(line),
        (Some(0), None) => Ok(o.text),
        _ => Err(cli::failure_text(
            &TOOL,
            args,
            timeout,
            code,
            command::Failure::Exit(o.stderr),
        )),
    }
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

// ───────── 3.26.0: Jira keys and people in Stories ─────────

/// What a person's empty issues level says.
fn no_issues(who: &str, all: bool) -> String {
    if all {
        format!("no issues for @{who}")
    } else {
        format!("no open issues for @{who}")
    }
}

/// A person's issues (`story find`): `Include done` first (open ones
/// only), then a row per issue, `KEY  status  summary  assignee`; a
/// stored one is a story (Enter opens it, as Stories), any other adds it.
fn found_level(item: &Item, list: &[parse::Issue]) -> Vec<Built> {
    let mut v = Vec::new();
    if let Item::StoryFind { who, all: false } = item {
        v.push(Built::lazy(
            "Include done",
            &format!("issei story find @{who} --all"),
            Item::StoryFind {
                who: who.clone(),
                all: true,
            },
        ));
    }
    v.extend(list.iter().map(|i| {
        if i.stored {
            Built::leaf(
                &i.line(),
                "stored · Enter details",
                Item::Story {
                    key: i.key.clone(),
                    url: Some(i.url.clone()).filter(|u| !u.is_empty()),
                },
            )
        } else {
            Built::leaf(
                &i.line(),
                &format!("Enter adds it: issei story add {}", i.key),
                Item::StoryAdd { key: i.key.clone() },
            )
        }
    }));
    v
}

/// `story find … --json` (Issei 3.1.0): the issues, or what to say. Exit
/// 3 (no Jira URL or token, a 401 or 403) says where to set them; exit 1
/// (not found, an unknown user) is Issei's line. Logged as `call` is.
fn find_call(r: &dyn Runner, args: &[String]) -> Result<Vec<parse::Issue>, String> {
    let t = Instant::now();
    let (code, res) = r.run(args, TOKEN_TIMEOUT, None);
    let said = match &res {
        Err(command::Failure::Exit(err)) => Some(err.clone()),
        _ => None,
    };
    let out = cli::reported(&TOOL, args, TOKEN_TIMEOUT, t, code, res);
    match (out, code, said) {
        (Ok(o), _, _) => read(args, parse::issues(&o.text)),
        (Err(_), _, Some(err)) if parse::store_closed(&err).is_some() => {
            Err(parse::store_closed(&err).unwrap_or_default())
        }
        (Err(_), Some(3), Some(err)) => {
            let line = cli::error_text(&err);
            let first = line.lines().next().unwrap_or("");
            Err(format!("{}\n{first}", parse::JIRA_UNSET))
        }
        (Err(_), Some(1), Some(err)) => Err(err
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("story find failed")
            .to_string()),
        (Err(e), _, _) => Err(e),
    }
}

impl IsseiSource {
    pub fn new(bin: PathBuf) -> IsseiSource {
        let mut k = IsseiSource::with_runner(Arc::new(Bin(bin.clone())), bin);
        k.ply = crate::terminal::Installed::detect()
            .ply
            .map(|p| Arc::new(Bin(p)) as Arc<dyn Runner>);
        k.kludge =
            super::kludge::detect().map(|p| (p.clone(), Arc::new(Bin(p)) as Arc<dyn Runner>));
        k
    }

    pub fn with_runner(runner: Arc<dyn Runner>, bin: PathBuf) -> IsseiSource {
        let (tx, rx) = mpsc::channel();
        let mut k = IsseiSource {
            runner,
            bin,
            nodes: Arena::new(Node::gone()),
            details: HashMap::new(),
            projects: Vec::new(),
            lint_tally: None,
            restore_plan: None,
            restore_failed: None,
            version: Version::Unknown,
            runs: HashMap::new(),
            make: Arc::new(Bin(PathBuf::from("make"))),
            ply: None,
            last_level: None,
            home: home_dir(),
            armed: Armed::default(),
            env: Envs::default(),
            edit: None,
            edit_seq: 0,
            status: Vec::new(),
            handed_off: false,
            path_setting: String::new(),
            ply_probe: ply::Probe::default(),
            picker: None,
            preselect: None,
            picked: HashMap::new(),
            typed: None,
            places: BTreeMap::new(),
            ply_runs: Vec::new(),
            ply_poll: None,
            polling: false,
            policy_once: HashMap::new(),
            envs: BTreeMap::new(),
            launch_nodes: HashMap::new(),
            last_launch: HashMap::new(),
            prod_ok: None,
            kludge: None,
            kludge_version: Arc::new(Mutex::new(None)),
            kludge_asking: Arc::new(AtomicBool::new(false)),
            native_check: Arc::new(Mutex::new(None)),
            native_asking: Arc::new(AtomicBool::new(false)),
            native_timeout: native::CHECK_TIMEOUT,
            native_asked_at: None,
            native_editor: Arc::new(Mutex::new(None)),
            native_editor_asking: Arc::new(AtomicBool::new(false)),
            native_home: std::env::var_os("HOME").map(PathBuf::from),
            debug_sel: BTreeMap::new(),
            debug_editor: "auto".into(),
            chooser: None,
            nav: None,
            debug_alive: debug::ALIVE,
            debug_quiet: debug::QUIET,
            events_dir: None,
            token_status: None,
            work_edit: None,
            setting_errors: HashMap::new(),
            test_key: String::new(),
            finder: None,
            story_nodes: HashMap::new(),
            found_stored: std::collections::HashSet::new(),
            added: std::collections::HashSet::new(),
            mine: Mine::default(),
            epoch: 0,
            tx,
            rx,
            used: Instant::now(),
            compacted: 0,
        };
        let top = top(&k.bin.to_string_lossy());
        k.insert(top);
        k
    }

    /// Config `issei_path` (the PATH a launch gets; empty: built).
    pub fn set_path(&mut self, p: &str) {
        self.path_setting = p.to_string();
    }

    /// Config `run_places` (the place picked last, by project).
    pub fn set_places(&mut self, p: &BTreeMap<String, String>) {
        self.places.clone_from(p);
    }

    /// Config `run_envs` (3.24.0: the env on each Run row).
    pub fn set_envs(&mut self, e: &BTreeMap<String, String>) {
        self.envs.clone_from(e);
    }

    /// Config `debug_apps` (3.25.0: the apps debugged, by Run row).
    pub fn set_debug_apps(&mut self, d: &BTreeMap<String, Vec<String>>) {
        self.debug_sel.clone_from(d);
    }

    /// Config `debug_editor` (3.47.0: Kludge or Issei's editor on Debug).
    pub fn set_debug_editor(&mut self, d: &str) {
        self.debug_editor = d.to_string();
    }

    /// The PATH a launch gets (`launch::launch_path`).
    fn launch_path(&self) -> String {
        launch::launch_path(
            &self.path_setting,
            self.home.as_deref(),
            &std::env::var("PATH").unwrap_or_default(),
        )
    }

    /// Enter on a launch or a profile: the picker level for node `of`,
    /// reached as child `PICK` of the level the panel shows.
    pub fn set_picker(&mut self, of: usize) {
        let n = self.insert(Built::lazy(
            "Where should this run?",
            "",
            Item::Places { of },
        ));
        self.picker = Some(n);
    }

    fn insert(&mut self, b: Built) -> usize {
        let id = self.nodes.push(Node {
            text: b.text,
            hint: b.hint,
            item: b.item,
            kids: Kids::Leaf,
        });
        let kids = match b.kids {
            BuiltKids::Leaf => Kids::Leaf,
            BuiltKids::Lazy => Kids::Lazy(Load::Idle),
            BuiltKids::Static(v) => Kids::Static(v.into_iter().map(|c| self.insert(c)).collect()),
        };
        self.nodes[id].kids = kids;
        id
    }

    fn resolve(&self, path: &[usize]) -> Option<usize> {
        let mut at = 0;
        for &i in path {
            at = self.child(at, i)?;
        }
        Some(at)
    }

    fn child(&self, at: usize, i: usize) -> Option<usize> {
        if i == PICK {
            self.picker
        } else if i == CHOOSE {
            self.chooser
        } else if i == FIND {
            self.finder
        } else {
            self.kids_of(at)?.get(i).copied()
        }
    }

    fn kids_of(&self, n: usize) -> Option<&Vec<usize>> {
        match &self.nodes.get(n)?.kids {
            Kids::Static(k) | Kids::Lazy(Load::Ready { kids: k, .. }) => Some(k),
            _ => None,
        }
    }

    /// The node of `want` in the tree as it is now (the top's rows and
    /// theirs; the arena keeps nodes of earlier loads).
    fn find(&self, want: &Item) -> Option<usize> {
        let top = self.kids_of(0)?;
        top.iter()
            .copied()
            .chain(
                top.iter()
                    .filter_map(|&c| self.kids_of(c))
                    .flatten()
                    .copied(),
            )
            .find(|&c| &self.nodes[c].item == want)
    }

    fn idle_below(&mut self, n: usize) {
        let kids: Vec<usize> = self.kids_of(n).cloned().unwrap_or_default();
        if let Kids::Lazy(load) = &mut self.nodes[n].kids {
            *load = Load::Idle;
        }
        for k in kids {
            self.idle_below(k);
        }
    }

    /// Drop the levels loaded longer ago than `older` (an open of the
    /// source); details go too. The version is asked again then.
    fn reset(&mut self, older: Duration) {
        for (_, n) in self.nodes.iter_mut() {
            if let Kids::Lazy(load) = &mut n.kids {
                let stale = match &*load {
                    Load::Ready { at, .. } => at.elapsed() > older,
                    Load::Failed(_) => true,
                    Load::Idle | Load::Loading => false,
                };
                if stale {
                    *load = Load::Idle;
                }
            }
        }
        if let Version::Known(_, at) = &self.version
            && at.elapsed() > older
        {
            self.version = Version::Unknown;
        }
        self.details.clear();
    }

    fn spawn(
        &self,
        target: Target,
        wake: &Waker,
        f: impl FnOnce(&dyn Runner) -> Payload + Send + 'static,
    ) {
        self.spawn_with(self.runner.clone(), target, wake, f);
    }

    fn spawn_with(
        &self,
        runner: Arc<dyn Runner>,
        target: Target,
        wake: &Waker,
        f: impl FnOnce(&dyn Runner) -> Payload + Send + 'static,
    ) {
        let tx = self.tx.clone();
        let wake = wake.clone();
        let epoch = self.epoch;
        std::thread::spawn(move || {
            let payload = f(&*runner);
            let _ = tx.send(Done {
                epoch,
                target,
                payload,
            });
            wake();
        });
    }

    /// Take in what the worker threads finished.
    fn receive(&mut self) {
        while let Ok(d) = self.rx.try_recv() {
            // A run's end is reported whatever happened since it started.
            if let (
                Target::Run,
                Payload::Ran {
                    status,
                    restore,
                    failed,
                },
            ) = (&d.target, &d.payload)
            {
                self.status.push(status.clone());
                if failed.is_some() {
                    self.restore_failed.clone_from(failed);
                }
                // What is open changed (or a run named had closed): the
                // dry run is read again.
                if *restore && let Some(n) = self.find(&Item::Restore) {
                    self.idle_below(n);
                }
                continue;
            }
            // Where `focus-pane` found a pane, whatever happened since.
            if let Payload::Focused {
                session,
                pane,
                title,
                got,
                already,
            } = d.payload
            {
                let known = self
                    .ply_runs
                    .iter()
                    .any(|r| r.session == session && r.pane == pane && r.title == title);
                // 3.49.0: a run of this tab Pluck did not start (an earlier
                // Pluck's, or one started by hand) is tracked from now on,
                // so Ctrl+k on its row stops it.
                if already
                    && !known
                    && let Ok(st) = &got
                {
                    self.ply_runs.push(PlyRun::new(title.clone(), st));
                    inply::trim(&mut self.ply_runs);
                    self.ply_poll = Some(Instant::now());
                }
                let r = self
                    .ply_runs
                    .iter_mut()
                    .find(|r| r.session == session && r.pane == pane && r.title == title);
                match (got, r) {
                    (Ok(st), r) => {
                        if let Some(r) = r {
                            r.focused(&st);
                        }
                        self.handed_off = true;
                        self.status.push(if already {
                            format!(
                                "{title}: running already; went to its tab (Ply {} · tab {}) · Ctrl+k stops it",
                                st.session,
                                st.tab + 1
                            )
                        } else {
                            format!(
                                "{title}: in Ply {} · tab {} · pane {}",
                                st.session,
                                st.tab + 1,
                                st.pane
                            )
                        });
                    }
                    (Err(e), r) => {
                        if let Some(r) = r
                            && r.refused_by(&e)
                        {
                            say!("issei: {title}: ended in Ply (pane {pane})");
                        }
                        self.status
                            .push(format!("{title}: Ply did not go to it: {}", e.said));
                    }
                }
                continue;
            }
            // What a debug tab's worker says, whatever happened since.
            if let Payload::DebugNote { title, note } = d.payload {
                if let Some(line) = note.footer(&title) {
                    self.status.push(line);
                }
                if let Some(r) = self.ply_runs.iter_mut().rev().find(|r| r.title == title) {
                    r.noted(note);
                }
                continue;
            }
            // A Ply launch is tracked whatever happened since it started.
            if let Payload::PlyStarted { title, track, got } = d.payload {
                match got {
                    Ok(went) => {
                        self.handed_off = true;
                        let st = &went.started;
                        self.status.push(format!(
                            "{title}: running in Ply {} · tab {}{}",
                            st.session,
                            st.tab + 1,
                            went.aside()
                        ));
                        if track {
                            self.ply_runs.push(PlyRun::new(title, st));
                            inply::trim(&mut self.ply_runs);
                            self.ply_poll = Some(Instant::now());
                        }
                    }
                    Err(e) => self.status.push(format!("Ply: {e}")),
                }
                continue;
            }
            if d.epoch != self.epoch {
                continue;
            }
            match (d.target, d.payload) {
                (
                    Target::Kids(n),
                    Payload::Kids {
                        kids,
                        projects,
                        tally,
                    },
                ) => {
                    if let Some(p) = projects {
                        self.projects = p;
                    }
                    if tally.is_some() {
                        self.lint_tally = tally;
                    }
                    self.loaded(n, kids);
                    self.select_added(n);
                }
                (
                    Target::Kids(n),
                    Payload::Env {
                        slug,
                        revealed,
                        got,
                    },
                ) => {
                    let kids = got.map(|(kids, entries)| {
                        self.env.put(slug, revealed, entries);
                        kids
                    });
                    self.loaded(n, kids);
                }
                (Target::Kids(n), Payload::Plan(got)) => {
                    let by_run = self.at_least(RESTORE_BY_RUN);
                    let failed = self.restore_failed();
                    let kids = got.map(|plan| {
                        let kids = restore_level(&plan, by_run, &failed, self.home.as_deref());
                        self.restore_plan = Some(plan);
                        kids
                    });
                    self.loaded(n, kids);
                }
                (Target::Kids(n), Payload::Places(got)) => {
                    let kids = got.map(|sessions| self.picker_rows(n, sessions));
                    self.loaded(n, kids);
                }
                (_, Payload::PlyPoll(got)) => {
                    self.polling = false;
                    if let Ok(sessions) = got {
                        for r in &mut self.ply_runs {
                            if r.update(&sessions) {
                                say!("issei: {}: ended in Ply (pane {})", r.title, r.pane);
                                self.status.push(format!("{}: ended in Ply", r.title));
                            }
                        }
                    }
                }
                (_, Payload::BranchRoots { key, got }) => self.branch_roots(key, got),
                (_, Payload::PolicySet(got)) => match got {
                    Ok(p) => {
                        let words = match &p.env_policy {
                            Some(_) => format!("{} (set)", p.env_policy_effective),
                            None => format!("{} (inherited)", p.env_policy_effective),
                        };
                        say!("issei: {}/{}: env policy {words}", p.project, p.app);
                        self.status.push(format!("{}: env policy {words}", p.app));
                        if let Some(a) = self
                            .projects
                            .iter_mut()
                            .find(|x| x.slug == p.project)
                            .and_then(|x| x.apps.iter_mut().find(|a| a.id == p.app))
                        {
                            a.env_policy = p.env_policy;
                            a.env_policy_effective = Some(p.env_policy_effective);
                        }
                    }
                    Err(e) => self.status.push(e.lines().next().unwrap_or("").to_string()),
                },
                (Target::EnvValues, Payload::Values { slug, entries }) => match entries {
                    Ok(list) => {
                        self.env.put_revealed(slug, list);
                    }
                    Err(e) => {
                        self.env.reveal_failed();
                        self.status.push(e.lines().next().unwrap_or("").to_string());
                    }
                },
                (Target::Version, Payload::Version(r)) => {
                    if let Ok(Some(v)) = &r {
                        say!("issei: version {}.{}.{}", v.0, v.1, v.2);
                    }
                    self.version = Version::Known(r, Instant::now());
                }
                (Target::Detail(id), Payload::Text(r)) => {
                    let st = match r {
                        Ok(t) => DetailState::Ready(t),
                        Err(e) => DetailState::Failed(e),
                    };
                    self.details.insert(id, st);
                }
                (Target::Edit(seq), Payload::EditValue(r)) => {
                    if let Some(e) = self.edit.as_mut().filter(|e| e.seq == seq) {
                        e.value = Some(r);
                    }
                }
                (_, Payload::Saved { slug, status }) => {
                    self.status.push(status);
                    if let Some(n) = self.env_project_node(&slug) {
                        self.idle_below(n);
                    }
                }
                (_, Payload::Status(msg)) => self.status.push(msg),
                (Target::Kids(n), Payload::Token(got)) => {
                    let line = match &got {
                        Ok(st) => st.line(),
                        Err(e) => e.clone(),
                    };
                    // An Issei without `token`: what the level says.
                    let older = got
                        .as_ref()
                        .err()
                        .is_some_and(|e| e == NEEDS_NEWER || cli::needs_newer(e));
                    let kids = if older {
                        Err(TOKEN_NEWER.to_string())
                    } else {
                        Ok(token_level(&line))
                    };
                    self.token_status = Some(got);
                    self.loaded(n, kids);
                }
                (_, Payload::Refreshed(got)) => {
                    let line = match &got {
                        Ok(st) => st.line(),
                        Err(e) => e.clone(),
                    };
                    for (_, node) in self.nodes.iter_mut() {
                        if node.item == Item::TokenStatus {
                            node.text.clone_from(&line);
                        }
                    }
                    self.token_status = Some(got);
                    self.status.push(line);
                }
                (Target::Kids(n), Payload::Settings(got)) => {
                    let kids = got.map(|l| settings_level(&l));
                    self.loaded(n, kids);
                }
                (Target::Kids(n), Payload::Found(got)) => {
                    let kids = got.map(|list| found_level(&self.nodes[n].item, &list));
                    self.loaded(n, kids);
                    let stored: Vec<usize> = self
                        .kids_of(n)
                        .into_iter()
                        .flatten()
                        .copied()
                        .filter(|&c| matches!(self.nodes[c].item, Item::Story { .. }))
                        .collect();
                    self.found_stored.extend(stored);
                }
                (Target::Mine, Payload::Found(got)) => self.mine_in(got),
                (_, Payload::StoryAdded { key, node, got }) => match got {
                    Ok(()) => {
                        say!("issei: added story {key}");
                        self.status.push(format!("added {key} to your stories"));
                        self.added.insert(key.clone());
                        // 3.33.0: its row is highlighted once Stories lists
                        // again.
                        self.mine.select = Some(key.clone());
                        // An issue `story find` listed is stored now.
                        if let Some(nd) = self.nodes.get_mut(node)
                            && matches!(nd.item, Item::StoryAdd { .. })
                        {
                            nd.item = Item::Story {
                                key: key.clone(),
                                url: None,
                            };
                            nd.hint = "stored · Enter details".into();
                            self.found_stored.insert(node);
                        }
                        if let Some(st) = self.find(&Item::Stories) {
                            self.idle_below(st);
                        }
                    }
                    Err(e) => self
                        .status
                        .push(format!("{key}: {}", e.lines().next().unwrap_or(""))),
                },
                (_, Payload::WorkSaved { key, ok, msg }) => {
                    if let Some(k) = key {
                        if ok {
                            self.setting_errors.remove(&k);
                        } else {
                            self.setting_errors.insert(k, msg.clone());
                        }
                        if let Some(n) = self.work_settings_node() {
                            self.idle_below(n);
                        }
                    }
                    self.status.push(msg);
                }
                _ => {}
            }
        }
    }

    /// The Settings level's node (under Token).
    fn work_settings_node(&self) -> Option<usize> {
        let t = self.find(&Item::Token)?;
        self.kids_of(t)?
            .iter()
            .copied()
            .find(|&c| self.nodes[c].item == Item::WorkSettings)
    }

    fn loaded(&mut self, n: usize, r: Result<Vec<Built>, String>) {
        // A level freed while it loaded (`compact`) takes nothing.
        if !matches!(
            self.nodes.get(n).map(|n| &n.kids),
            Some(Kids::Lazy(Load::Loading))
        ) {
            return;
        }
        let load = match r {
            Ok(v) => Load::Ready {
                kids: v.into_iter().map(|b| self.insert(b)).collect(),
                at: Instant::now(),
            },
            Err(e) => Load::Failed(e),
        };
        self.nodes[n].kids = Kids::Lazy(load);
    }

    /// The version check's verdict for a level that needs the 1.4.0
    /// verbs: Some(Ok) go, Some(Err) the row to show, None not known yet.
    fn version_ok(&self) -> Option<Result<(), String>> {
        match &self.version {
            Version::Known(Ok(Some(v)), _) if *v < parse::NEWEST_NEEDED => {
                Some(Err(NEEDS_NEWER.into()))
            }
            Version::Known(Ok(_), _) => Some(Ok(())),
            Version::Known(Err(e), _) => Some(Err(e.clone())),
            Version::Unknown | Version::Asking => None,
        }
    }

    /// What the last restore could not put back: one run here, else the
    /// restore at start. None with 1.7.0: its dry run says (`last_error`).
    fn restore_failed(&self) -> Vec<(u64, String)> {
        if self.at_least(OUTCOMES) {
            return Vec::new();
        }
        self.restore_failed.clone().unwrap_or_else(restore::noted)
    }

    /// Issei is `v` or newer, as far as `--version` said.
    fn at_least(&self, v: (u32, u32, u32)) -> bool {
        matches!(&self.version, Version::Known(Ok(Some(have)), _) if *have >= v)
    }

    fn ask_version(&mut self, wake: &Waker) {
        if !matches!(self.version, Version::Unknown) {
            return;
        }
        self.version = Version::Asking;
        let args = s(&["--version"]);
        self.spawn(Target::Version, wake, move |r| {
            Payload::Version(call(r, &args, LIST_TIMEOUT).map(|t| {
                let v = parse::version(&t);
                if v.is_none() {
                    say!("issei: couldn't read its version line; trying the verbs");
                }
                v
            }))
        });
    }

    /// Start loading node `n`'s children if nobody has.
    fn ensure(&mut self, n: usize, wake: &Waker) {
        if !matches!(self.nodes[n].kids, Kids::Lazy(Load::Idle)) {
            return;
        }
        let item = self.nodes[n].item.clone();
        if item.gated() {
            match self.version_ok() {
                None => return,
                Some(Err(e)) => {
                    self.nodes[n].kids = Kids::Lazy(Load::Failed(e));
                    return;
                }
                Some(Ok(())) => {}
            }
        }
        // Issei 2.2.0's token (an unreadable version line: the call says).
        if matches!(item, Item::Token | Item::WorkSettings)
            && matches!(&self.version, Version::Known(Ok(Some(v)), _) if *v < TOKEN)
        {
            self.nodes[n].kids = Kids::Lazy(Load::Failed(TOKEN_NEWER.into()));
            return;
        }
        let target = Target::Kids(n);
        let home = self.home.clone();
        self.nodes[n].kids = Kids::Lazy(Load::Loading);
        match item {
            Item::Token => self.spawn(target, wake, |r| {
                let args = s(&["token", "--json"]);
                Payload::Token(
                    said_call(r, &args, None, TOKEN_TIMEOUT)
                        .and_then(|t| read(&args, token::status(&t))),
                )
            }),
            Item::WorkSettings => self.spawn(target, wake, |r| {
                let args = s(&["settings", "get", "--json"]);
                Payload::Settings(
                    said_call(r, &args, None, LIST_TIMEOUT)
                        .and_then(|t| read(&args, token::work_settings(&t))),
                )
            }),
            Item::Projects => {
                let policy = self.at_least(POLICY);
                self.spawn(
                    target,
                    wake,
                    listed(move |p, h| projects_level(p, h, policy), home),
                )
            }
            Item::Env => self.spawn(target, wake, listed(|p, _| env_level(p), home)),
            Item::Run => {
                let preview = self.at_least(OWNER_AWARE);
                self.spawn(target, wake, move |r| {
                    let pa = s(&["profile", "list", "--json"]);
                    let la = s(&["list", "--json"]);
                    let profiles =
                        call(r, &pa, LIST_TIMEOUT).and_then(|t| read(&pa, parse::profiles(&t)));
                    let projects =
                        call(r, &la, LIST_TIMEOUT).and_then(|t| read(&la, parse::projects(&t)));
                    match (profiles, projects) {
                        (Ok(pr), Ok(p)) => Payload::Kids {
                            kids: Ok(run_level(&pr, &p, preview)),
                            projects: Some(p),
                            tally: None,
                        },
                        (Err(e), _) | (_, Err(e)) => Payload::Kids {
                            kids: Err(e),
                            projects: None,
                            tally: None,
                        },
                    }
                })
            }
            Item::Restore => self.spawn(target, wake, |r| {
                let args = s(&["restore", "--dry-run", "--json"]);
                Payload::Plan(
                    call(r, &args, LIST_TIMEOUT)
                        .and_then(|t| read(&args, parse::restore_plan(&t)))
                        .map_err(|e| {
                            if e == NEEDS_NEWER {
                                parse::RESTORE_NEWER.to_string()
                            } else {
                                e
                            }
                        }),
                )
            }),
            Item::EnvProject { slug } => {
                let revealed = self.env.revealing() == Some(slug.as_str());
                let apps: Vec<String> = self
                    .projects
                    .iter()
                    .find(|p| p.slug == slug)
                    .map(|p| p.apps.iter().map(|a| a.id.clone()).collect())
                    .unwrap_or_default();
                let args = env_show_args(&slug, None, revealed);
                self.spawn(target, wake, move |r| {
                    let got = call(r, &args, LIST_TIMEOUT)
                        .and_then(|t| read(&args, parse::env_entries(&t)))
                        .map(|entries| (env_project(&slug, &apps, &entries), entries));
                    Payload::Env {
                        slug,
                        revealed,
                        got,
                    }
                });
            }
            Item::StoryFind { who, all } => self.spawn(target, wake, move |r| {
                let mut args = s(&["story", "find", &format!("@{who}")]);
                if all {
                    args.push("--all".into());
                }
                args.push("--json".into());
                Payload::Found(find_call(r, &args))
            }),
            Item::Stories => self.spawn(target, wake, |r| {
                let args = s(&["story", "list", "--json"]);
                Payload::Kids {
                    kids: call(r, &args, LIST_TIMEOUT)
                        .and_then(|t| read(&args, parse::stories(&t)))
                        .map(|l| stories_level(&l)),
                    projects: None,
                    tally: None,
                }
            }),
            Item::Lint => self.spawn(target, wake, |r| {
                let args = s(&["lint", "--json"]);
                match call_stdout(r, &args, LIST_TIMEOUT).and_then(|t| read(&args, parse::lint(&t)))
                {
                    Ok(l) => Payload::Kids {
                        kids: Ok(lint_level(&l)),
                        projects: None,
                        tally: Some(l.tally()),
                    },
                    Err(e) => Payload::Kids {
                        kids: Err(e),
                        projects: None,
                        tally: None,
                    },
                }
            }),
            Item::Places { .. } => {
                let Some(ply) = self.ply.clone() else {
                    let kids = self.picker_rows(n, None);
                    self.loaded(n, Ok(kids));
                    return;
                };
                self.spawn_with(ply, target, wake, |r| {
                    Payload::Places(match ply::ask_version(r, TOOL.log) {
                        Some(v) if v >= ply::RUNS => {
                            ply::list_noted(r, TOOL.log, Some(v)).map(Some)
                        }
                        _ => Ok(None),
                    })
                });
            }
            Item::Sessions { argv } => {
                let Some(ply) = self.ply.clone() else {
                    self.nodes[n].kids = Kids::Lazy(Load::Ready {
                        kids: Vec::new(),
                        at: Instant::now(),
                    });
                    return;
                };
                self.spawn_with(ply, target, wake, move |r| {
                    // Ply 2.7.0: the places to run it in, never typed.
                    if let Some(v) = ply::ask_version(r, TOOL.log).filter(|v| *v >= ply::RUNS) {
                        return Payload::Places(ply::list_noted(r, TOOL.log, Some(v)).map(Some));
                    }
                    let found = cli::ply_sessions(r, &argv, TOOL.log, LIST_TIMEOUT);
                    Payload::Kids {
                        kids: Ok(found
                            .into_iter()
                            .map(|(name, attached, hint)| {
                                let item = Item::Session {
                                    name: name.clone(),
                                    attached,
                                    argv: argv.clone(),
                                };
                                Built::leaf(&name, &hint, item)
                            })
                            .collect()),
                        projects: None,
                        tally: None,
                    }
                });
            }
            _ => {
                self.nodes[n].kids = Kids::Lazy(Load::Ready {
                    kids: Vec::new(),
                    at: Instant::now(),
                })
            }
        }
    }

    /// The Env level's node of project `slug`.
    fn env_project_node(&self, slug: &str) -> Option<usize> {
        self.find(&Item::EnvProject {
            slug: slug.to_string(),
        })
    }

    fn node_index(&self, id: u64) -> Option<usize> {
        if id & (ERROR_ID | PLY_ID | TYPED_ID) != 0 {
            return None;
        }
        let n = (id & !RUN_ID) as usize;
        self.nodes.contains(n).then_some(n)
    }

    fn node_of(&self, id: u64) -> Option<&Node> {
        self.node_index(id).map(|n| &self.nodes[n])
    }

    /// Whether node `n` has a run (going or done).
    pub fn has_run(&self, n: usize) -> bool {
        self.nodes
            .get(n)
            .is_some_and(|node| self.runs.contains_key(&node.item))
    }

    /// The dim count of what is listed under `n`, when it is loaded.
    fn count(&self, n: usize) -> Option<usize> {
        let k = match &self.nodes[n].kids {
            Kids::Static(k) | Kids::Lazy(Load::Ready { kids: k, .. }) => k,
            _ => return None,
        };
        let mut total = 0;
        let mut known = matches!(self.nodes[n].kids, Kids::Lazy(_));
        for &c in k {
            let node = &self.nodes[c];
            if node.item.aside() {
                continue;
            }
            if node.item.counts() {
                total += 1;
                known = true;
            } else if let Some(sub) = self.count(c) {
                total += sub;
                known = true;
            }
        }
        known.then_some(total)
    }

    fn row(&self, n: usize, child: Option<usize>, tag: String) -> Row {
        let node = &self.nodes[n];
        let hint = match &node.item {
            Item::EnvKey {
                slug,
                env,
                app,
                key,
                ..
            } => self.env.hint(slug, &parse::part(env, app), key),
            item @ (Item::RunProject { .. } | Item::RunProfile { .. }) => {
                // 3.56.0: `· debug python + rust` for a native app.
                self.native_hint(n, self.launch_hint(item, &node.hint))
            }
            Item::Setting { key, .. } => self
                .setting_errors
                .get(key)
                .cloned()
                .unwrap_or_else(|| node.hint.clone()),
            _ => node.hint.clone(),
        };
        let text = match &node.item {
            Item::AppPolicy { slug, id } => match self.app(slug, id).and_then(|a| a.policy_words())
            {
                Some(w) => format!("Env policy: {w}"),
                None => node.text.clone(),
            },
            _ => node.text.clone(),
        };
        // A Run row: its env, then how its launch is doing (3.49.0: its
        // tab that runs, or why its flow failed, as the hint).
        if node.item.run_row() {
            let tag = self.row_tag(n);
            let hint = match self.row_ply(n, true).map(|i| &self.ply_runs[i]) {
                Some(r) if (r.running() && !r.over) || r.failed.is_some() => r.hint(),
                _ => hint,
            };
            return Row::Node {
                source: SourceId::Issei,
                text,
                hint,
                tag,
                id: n as u64,
                child,
                dim: false,
            };
        }
        // A launch (3.49.0: or a sync) running in a Ply tab of Pluck's;
        // 3.50.0: a sync's or a make target's ended one too while its pane
        // is held (`ended · its tab is held`: its output is there).
        let tab_row = node.item.tab_row();
        let in_ply = self.ply_title(&node.item).and_then(|t| {
            self.ply_runs
                .iter()
                .rev()
                .find(|r| r.title == t && (r.running() || (tab_row && r.reachable())))
        });
        let here = self.runs.get(&node.item);
        let in_ply = in_ply.filter(|_| !here.is_some_and(Run::running));
        let tag = match (&node.item, here) {
            // 3.49.0: a sync (3.50.0: a make target) runs only in Ply:
            // its state alone.
            (item, _) if item.tab_row() && in_ply.is_some() => {
                in_ply.map_or_else(String::new, PlyRun::tag)
            }
            _ if in_ply.is_some() => {
                format!("in Ply · {}", in_ply.map_or_else(String::new, PlyRun::tag))
            }
            (_, Some(r)) => run_tag(r),
            (Item::PolicyPick { slug, id, policy }, None) => {
                let own = self.app(slug, id).map(|a| a.env_policy.clone());
                match own {
                    Some(Some(p)) if &p == policy => "current".into(),
                    Some(None) if policy == "inherit" => "current".into(),
                    _ => String::new(),
                }
            }
            (Item::Lint, None) => self.lint_tally.clone().unwrap_or(tag),
            (Item::Story { .. }, None) if self.found_stored.contains(&n) => "stored".into(),
            (Item::DebugApp { .. }, None) => self.debug_tag(n),
            (Item::OpenRun { restore, .. }, None) => {
                if *restore { "restore" } else { "skip" }.into()
            }
            _ => tag,
        };
        Row::Node {
            source: SourceId::Issei,
            text,
            hint,
            tag,
            id: n as u64,
            child,
            dim: false,
        }
    }

    fn info(text: &str, id: u64) -> Row {
        Row::Node {
            source: SourceId::Issei,
            text: String::new(),
            hint: text.to_string(),
            tag: String::new(),
            id,
            child: None,
            dim: true,
        }
    }

    /// A level's own rows (no search).
    fn level_rows(&self, n: usize) -> Vec<Row> {
        let kids = match &self.nodes[n].kids {
            Kids::Leaf => return Vec::new(),
            Kids::Lazy(Load::Idle | Load::Loading) => return vec![Self::info("loading…", INFO_ID)],
            Kids::Lazy(Load::Failed(e))
                if e == NEEDS_NEWER || e == parse::RESTORE_NEWER || e == TOKEN_NEWER =>
            {
                return vec![Self::info(e, INFO_ID)];
            }
            Kids::Lazy(Load::Failed(e)) => {
                let first = e.lines().next().unwrap_or("failed");
                return vec![Self::info(first, ERROR_ID | n as u64)];
            }
            Kids::Static(k) | Kids::Lazy(Load::Ready { kids: k, .. }) => k,
        };
        // 3.49.0: no "Running in Ply" rows (the user: "i dont really care
        // about debug history"): a Run row's tag says what its tabs do.
        let mut rows = Vec::new();
        if kids.is_empty() {
            rows.push(Self::info(empty_line(&self.nodes[n].item), INFO_ID));
            return rows;
        }
        // A person's issues: none (the level is only `Include done`).
        if let Item::StoryFind { who, all } = &self.nodes[n].item
            && kids
                .iter()
                .all(|&c| matches!(self.nodes[c].item, Item::StoryFind { .. }))
        {
            rows.extend(
                kids.iter()
                    .enumerate()
                    .map(|(i, &c)| self.row(c, Some(i), String::new())),
            );
            rows.push(Self::info(&no_issues(who, *all), INFO_ID));
            return rows;
        }
        rows.extend(kids.iter().enumerate().map(|(i, &c)| {
            let group = !matches!(self.nodes[c].kids, Kids::Leaf);
            let tag = if group && !self.nodes[c].item.aside() {
                self.count(c).map_or(String::new(), |n| n.to_string())
            } else {
                String::new()
            };
            self.row(c, group.then_some(i), tag)
        }));
        // 3.33.0: your Jira issues not stored, before Help.
        if self.nodes[n].item == Item::Stories {
            let mine = self.mine_rows(n, None);
            self.before_help(&mut rows, mine);
        }
        // 3.56.0: what the Rust side of a native app still needs, one dim
        // line under its Run row, and at the end of its debug chooser.
        if self.nodes[n].item == Item::Run {
            let mut i = 0;
            while i < rows.len() {
                if let Row::Node { id, dim: false, .. } = &rows[i]
                    && let Some(line) = self.native_line(*id as usize)
                {
                    rows.insert(i + 1, Self::info(&line, INFO_ID));
                    i += 1;
                }
                i += 1;
            }
        }
        if let Item::DebugApps { row } = self.nodes[n].item
            && let Some(line) = self.native_line(row)
        {
            rows.push(Self::info(&line, INFO_ID));
        }
        // The sessions a Ply before 2.7.0 lists: typed into, as before.
        if matches!(self.nodes[n].item, Item::Sessions { .. })
            && kids
                .iter()
                .any(|&c| matches!(self.nodes[c].item, Item::Session { .. }))
        {
            rows.push(Self::info(ply::OLDER, INFO_ID));
        }
        rows
    }

    /// The loaded leaves under `n` matching `q`, each tagged with the
    /// groups between `n` and it.
    fn search(&self, n: usize, q: &str, path: &mut Vec<String>, out: &mut Vec<Row>) {
        let Some(kids) = self.kids_of(n) else {
            return;
        };
        for &c in kids {
            let node = &self.nodes[c];
            if node.item.aside() {
                continue;
            }
            let hit = super::matches(&node.text, q) || super::matches(&node.hint, q);
            // An app is a hit itself (with 1.8.0 it is a group of its
            // details and its env policy).
            let app = matches!(node.item, Item::App { .. });
            match node.kids {
                _ if app => {
                    if hit {
                        out.push(self.row(c, None, path.join(" › ")));
                    }
                }
                Kids::Leaf => {
                    if hit {
                        out.push(self.row(c, None, path.join(" › ")));
                    }
                }
                _ => {
                    path.push(node.text.clone());
                    self.search(c, q, path, out);
                    path.pop();
                }
            }
        }
    }

    /// Footer words for the highlighted row.
    pub fn keys(&self, row: &Row) -> Vec<String> {
        let m = MOD_LABEL;
        let Row::Node { id, child, dim, .. } = row else {
            return Vec::new();
        };
        if let Some(r) = self.ply_run(*id) {
            let mut v = match r.state {
                ply::PaneState::Running { .. } => {
                    vec!["Enter details".into(), format!("{m}k stop (SIGHUP)")]
                }
                ply::PaneState::Held { .. } => {
                    vec!["Enter details".into(), format!("{m}k close its tab")]
                }
                ply::PaneState::Gone => vec!["Enter details".into()],
            };
            if r.reachable() && self.can_focus() {
                v.insert(1, format!("{m}g go to it"));
            }
            return v;
        }
        if *id != INFO_ID && id & TYPED_ID != 0 {
            return vec!["Enter run it there".into()];
        }
        // 3.33.0: exit 3's `Jira: …` row at Stories.
        if *dim && self.mine.unset.is_some_and(|n| n as u64 == *id) {
            return vec!["Enter set the Jira address and token (Token › Settings)".into()];
        }
        if *dim {
            return if id & ERROR_ID != 0 && *id != INFO_ID {
                vec!["Enter details".into(), format!("{m}r retry")]
            } else {
                Vec::new()
            };
        }
        let Some(node) = self.node_of(*id) else {
            return Vec::new();
        };
        if child.is_some() {
            let mut v = vec!["Enter open".to_string()];
            match &node.item {
                Item::Project { .. } => v.push(format!("{m}c copy the root")),
                Item::EnvApp { .. } => v.push(format!("{m}n new key")),
                Item::EnvProject { slug } | Item::EnvName { slug, .. } => {
                    v.push(self.env.reveal_key(slug))
                }
                _ => {}
            }
            v.push(format!("{m}r reload"));
            return v;
        }
        let run = self.runs.get(&node.item);
        let mut v: Vec<String> = match &node.item {
            Item::App { .. } | Item::Finding { .. } | Item::OpenRun { .. } => {
                vec!["Enter details".into()]
            }
            Item::EnvKey { slug, .. } => vec![
                "Enter edit".into(),
                format!("{m}c copy value"),
                self.env.reveal_key(slug),
                format!("{m}n new key"),
                format!("{m}Backspace delete"),
            ],
            // 3.24.0: "Enter run   Shift+Enter debug   Ctrl+t test   Left/Right
            // env", then what its last launch offers.
            // 3.49.0: "Enter run  Shift+Enter debug  Ctrl+k stop", in a
            // few words, then the rest.
            Item::RunProject { .. } | Item::RunProfile { .. } => {
                let n = *id as usize;
                let last = self.row_launch(n);
                let shown = last.filter(|&l| self.runs.contains_key(&self.nodes[l].item));
                let here = self.row_running(n).is_some();
                let tab = self.row_ply(n, false).map(|i| &self.ply_runs[i]);
                let run_tab =
                    self.can_focus() && tab.is_some_and(|r| r.title.starts_with("run - "));
                let mut v = vec![
                    if here {
                        "Enter show it"
                    } else if run_tab {
                        "Enter go to it"
                    } else {
                        "Enter run"
                    }
                    .to_string(),
                    "Shift+Enter debug".into(),
                ];
                if here || tab.is_some() {
                    v.push(format!("{m}k stop"));
                }
                v.push(format!("{m}t test"));
                if self.row_envs(n).len() > 1 {
                    v.push("Left/Right env".into());
                }
                if shown.is_some() || self.row_ply(n, true).is_some() {
                    v.push(format!("{m}o details"));
                }
                if self.at_least(POLICY) {
                    v.push(format!("{m}p env policy"));
                }
                return v;
            }
            Item::Sync { .. } => {
                let n = *id as usize;
                let running = self.row_ply(n, false).is_some();
                let mut v = vec![if running && self.can_focus() {
                    "Enter go to it".to_string()
                } else {
                    "Enter sync dependencies".to_string()
                }];
                if running {
                    v.push(format!("{m}k stop"));
                }
                v.push(format!("{m}o the command"));
                return v;
            }
            // 3.50.0: a make target, as a sync row. 3.52.0: Enter runs it
            // here in the panel, Shift+Enter in its Ply tab (a terminal:
            // a target that asks for input).
            Item::Make { target, .. } => {
                let n = *id as usize;
                let in_ply = self.row_ply(n, false).is_some();
                let here = run.is_some_and(Run::running);
                let mut v = vec![if here {
                    "Enter its output".to_string()
                } else if in_ply && self.can_focus() {
                    "Enter go to it".to_string()
                } else {
                    format!("Enter make {target} here")
                }];
                if !here && !in_ply {
                    v.push("Shift+Enter in a Ply tab".into());
                }
                if here || in_ply {
                    v.push(format!("{m}k stop"));
                }
                // Ended, its pane held: its output is there to read.
                let held = self
                    .row_ply(n, true)
                    .is_some_and(|i| self.ply_runs[i].reachable());
                if held && !in_ply && self.can_focus() {
                    v.push(format!("{m}g its tab"));
                }
                v.push(if run.is_some() && !here {
                    format!("{m}o last run")
                } else {
                    format!("{m}o the command")
                });
                return v;
            }
            Item::GoTo { .. } => vec!["Enter go to it".into()],
            Item::DebugApp { .. } => vec!["Enter start".into(), "Space debug or run".into()],
            Item::Branch { .. } => vec!["Enter where to open Kludge's Git tab".into()],
            Item::Place { of, .. } => {
                let prod = self
                    .nodes
                    .get(*of)
                    .is_some_and(|n| n.item.prod() && !self.prod_confirmed(&n.item));
                vec![if prod {
                    "Enter run it there (twice: prod)".into()
                } else {
                    "Enter run it there".into()
                }]
            }
            Item::PolicyPick { .. } => vec!["Enter set it".into()],
            Item::AppDetails { .. } => vec!["Enter details".into()],
            Item::Restore | Item::RestoreNow => vec!["Enter restore (twice)".into()],
            Item::Story { .. } => vec![
                "Enter details".into(),
                if self.at_least(debug::ISSEI_DEBUG) {
                    format!("{m}Enter branch in Kludge's Git tab")
                } else {
                    format!("{m}Enter prep branches")
                },
                format!("{m}c copy URL"),
            ],
            Item::Session { .. } => vec!["Enter type it there".into()],
            // 3.33.0: one of your Jira issues at Stories.
            Item::StoryAdd { key } if self.mine.nodes.get(key) == Some(&(*id as usize)) => {
                vec!["Enter add (issei story add)".into()]
            }
            Item::StoryAdd { .. } => vec!["Enter add it to your stories".into()],
            Item::StoryFind { .. } => vec!["Enter find them (issei story find)".into()],
            Item::TokenStatus => vec!["Enter details".into(), format!("{m}r check again")],
            Item::TokenRefresh => vec!["Enter refresh".into()],
            Item::TokenTest => vec!["type a KEY (optional)".into(), "Enter test".into()],
            Item::TokenSet { .. } => vec!["Enter type it (hidden, sent on stdin)".into()],
            Item::TokenClear { .. } => vec!["Enter clear (twice)".into()],
            Item::Setting { hidden: true, .. } => {
                vec!["Enter set it (hidden, sent on stdin)".into()]
            }
            Item::Setting { .. } => vec!["Enter edit".into()],
            _ => vec!["Enter show".into()],
        };
        if run.is_some() {
            v.push(format!("{m}o last run"));
        }
        v
    }

    /// `Ctrl+Enter` on a row or in its view: prep a story's branches,
    /// launch again with `--force` after pre-flight warnings, run again.
    pub fn ctrl_enter(&self, id: u64) -> Option<Op> {
        let n = self.node_index(id)?;
        let item = &self.nodes[n].item;
        // A Run row: its last launch.
        if item.run_row() {
            let l = self.row_launch(n)?;
            let r = self.runs.get(&self.nodes[l].item)?;
            return lock(&r.out).needs_force.then_some(Op::Force(l));
        }
        let run = self.runs.get(item);
        match item {
            // Issei 3.0.0: no `story prep`; Branch in Kludge's Git tab.
            Item::Story { .. } if id & RUN_ID == 0 && self.at_least(debug::ISSEI_DEBUG) => {
                Some(Op::Branch(n))
            }
            Item::Story { .. } => Some(Op::Run(n)),
            Item::Launch { .. } | Item::Profile { .. } => match run {
                Some(r) if lock(&r.out).needs_force => Some(Op::Force(n)),
                Some(r) if id & RUN_ID != 0 && !r.running() => Some(Op::Run(n)),
                _ => None,
            },
            // 3.52.0: in a make target's ended run view: run it again.
            Item::Make { .. } => match run {
                Some(r) if id & RUN_ID != 0 && !r.running() => Some(Op::Make(n)),
                _ => None,
            },
            _ => None,
        }
    }

    /// `Ctrl+o` on a row: its last run.
    pub fn ctrl_o(&self, id: u64) -> Option<Op> {
        let n = self.node_index(id)?;
        // 3.49.0: a sync row (3.50.0: a make row): its command. 3.52.0: a
        // make target's run here that ended: its output again.
        if self.nodes[n].item.tab_row() {
            if matches!(self.nodes[n].item, Item::Make { .. })
                && self
                    .runs
                    .get(&self.nodes[n].item)
                    .is_some_and(|r| !r.running())
            {
                return Some(Op::LastRun(n));
            }
            return Some(Op::Show(n as u64));
        }
        // A Run row: its tab in Ply that runs, else its newest one (what
        // it said, why its flow failed), else its last launch here.
        let n = if self.nodes[n].item.run_row() {
            if let Some(i) = self.row_ply(n, true) {
                return Some(Op::Show(PLY_ID | i as u64));
            }
            self.row_launch(n)?
        } else {
            n
        };
        self.has_run(n).then_some(Op::LastRun(n))
    }

    fn activate_node(&self, n: usize) -> Action {
        let item = &self.nodes[n].item;
        match item {
            Item::RunProject { .. } | Item::RunProfile { .. } => Action::Issei(Op::Launch {
                row: n,
                test: false,
            }),
            Item::Sync { .. } => Action::Issei(Op::Sync(n)),
            Item::Make { .. } => Action::Issei(Op::Make(n)),
            Item::Place { .. } | Item::GoTo { .. } => Action::Issei(Op::RunIn(n)),
            Item::DebugApp { row, .. } => Action::Issei(Op::DebugStart { row: *row }),
            Item::Branch { .. } => Action::Issei(Op::Pick(n)),
            Item::StoryAdd { .. } => Action::Issei(Op::AddStory(n)),
            Item::StoryFind { .. } => Action::Issei(Op::Find(n)),
            Item::JiraUnset => Action::Issei(Op::JiraSettings),
            Item::PolicyPick { .. } => Action::Issei(Op::SetPolicy(n)),
            Item::EnvKey { .. } | Item::TokenSet { .. } | Item::Setting { .. } => {
                Action::Issei(Op::EditKey(n))
            }
            Item::TokenRefresh | Item::TokenClear { .. } => Action::Issei(Op::Run(n)),
            Item::Launch { .. } | Item::Profile { .. } | Item::Restore | Item::RestoreNow => {
                Action::Issei(Op::Run(n))
            }
            Item::Session {
                name,
                attached,
                argv,
            } => Action::Issei(Op::TypeInto {
                session: name.clone(),
                attached: *attached,
                argv: argv.clone(),
            }),
            _ => Action::Detail(n as u64),
        }
    }

    /// Whether a launch of Pluck's runs now.
    fn launching(&self) -> bool {
        self.runs
            .values()
            .any(|r| r.kind == RunKind::Launch && r.running())
    }

    /// Start node `n`'s run unless it is running (a prod launch and a
    /// restore only on a second press); the id of its run view.
    pub fn start_run(&mut self, n: usize, force: bool, wake: &Waker) -> Option<u64> {
        let item = self.nodes.get(n)?.item.clone();
        if matches!(item, Item::TokenRefresh | Item::TokenClear { .. }) {
            self.token_call(&item, wake);
            return None;
        }
        let id = RUN_ID | n as u64;
        if let Some(r) = self.runs.get(&item)
            && r.running()
        {
            return Some(id);
        }
        if let Some(Err(e)) = self.version_ok() {
            self.status.push(e);
            return None;
        }
        let (kind, title, mut args) = match &item {
            Item::Launch { .. } | Item::Profile { .. } => {
                let a = self.launch_args(&item)?;
                (RunKind::Launch, format!("issei {}", a.join(" ")), a)
            }
            Item::Story { key, .. } => (
                RunKind::Prep,
                format!("issei story prep {key}"),
                s(&["story", "prep", key]),
            ),
            Item::Restore => (RunKind::Restore, "issei restore".into(), s(&["restore"])),
            // The runs the dry run listed as restorable; by id with 1.6.1,
            // so a run that opened since is not touched.
            Item::RestoreNow => {
                let ids = self
                    .restore_plan
                    .as_ref()
                    .map(RestorePlan::restorable)
                    .unwrap_or_default();
                if ids.is_empty() {
                    self.status.push("nothing to restore".into());
                    return None;
                }
                let mut a = s(&["restore"]);
                if self.at_least(RESTORE_BY_RUN) {
                    for id in &ids {
                        a.extend(["--run".to_string(), id.to_string()]);
                    }
                }
                let title = format!("issei {}", a.join(" "));
                a.push("--json".into());
                (RunKind::RestoreJson, title, a)
            }
            _ => return None,
        };
        if kind == RunKind::Launch {
            // 3.49.0: always: a pre-flight warning never stops a launch
            // from Pluck (Issei 6.1.0 stops only on an error and ignores
            // the flag; an older one starts despite its warnings).
            args.push("--force".into());
            args.push("--json".into());
        }
        if kind.restore() {
            // Before 1.6.0 it would also stop a launch of Pluck's own as
            // crashed; with it, a run listed with no owner could be one.
            if self.launching() {
                self.status
                    .push("a launch runs here: stop it first (Ctrl+k in its view)".into());
                return None;
            }
            if !self.armed.confirm("restore".into()) {
                self.status.push(if kind == RunKind::RestoreJson {
                    "Enter again within 3 s: restores the runs listed (stops their apps, puts \
                     their .env files back)"
                        .into()
                } else {
                    "Enter again within 3 s: stops any run Issei lost track of (its TUI's too)"
                        .into()
                });
                return None;
            }
        } else if item.prod() && !self.prod_confirmed(&item) {
            if !self.armed.confirm(format!("launch {title} {force}")) {
                self.status
                    .push("prod: Enter again within 3 s to launch".into());
                return None;
            }
        } else {
            self.armed.clear();
        }
        self.prod_ok = None;
        let title = if force {
            format!("{title} --force")
        } else {
            title
        };
        let env = vec![("PATH".to_string(), self.launch_path())];
        if kind == RunKind::Launch
            && let Some(k) = row_key(&item)
        {
            self.policy_once.remove(&k);
        }
        // Below Ply 2.7.0 (or without it) a launch runs here; its view
        // says what 2.7.0 would do.
        let note = (kind == RunKind::Launch && self.ply_probe.runs() == Some(false))
            .then(|| ply::OLDER.into());
        let mut fresh = RunOut::default();
        fresh.home = self.home.clone();
        let out = Arc::new(Mutex::new(fresh));
        let stop = Arc::new(AtomicBool::new(false));
        self.runs.insert(
            item.clone(),
            Run {
                title: title.clone(),
                note,
                kind,
                since: Instant::now(),
                stop: stop.clone(),
                out: out.clone(),
            },
        );
        let runner = self.runner.clone();
        let tx = self.tx.clone();
        let wake = wake.clone();
        let epoch = self.epoch;
        std::thread::spawn(move || {
            let payload = run_thread(&*runner, &args, &env, None, &stop, &out, kind, &title);
            let _ = tx.send(Done {
                epoch,
                target: Target::Run,
                payload,
            });
            wake();
        });
        Some(id)
    }

    /// `Ctrl+k` in a run view: one SIGTERM (`launch.rs`). False when
    /// nothing runs; the footer line otherwise.
    pub fn stop(&mut self, id: u64, wake: &Waker) -> Option<String> {
        if self.ply_run(id).is_some() {
            return self.stop_ply(id, wake);
        }
        // 3.49.0: Ctrl+k on a Run row (or a sync row) stops its tab that
        // runs (its newest), or its launch here.
        if id & (RUN_ID | PLY_ID | ERROR_ID | TYPED_ID) == 0
            && let Some(n) = self.node_index(id)
            && (self.nodes[n].item.run_row() || self.nodes[n].item.tab_row())
        {
            if let Some(i) = self.row_ply(n, false) {
                return self.stop_ply(PLY_ID | i as u64, wake);
            }
            if let Some(l) = self.row_running(n) {
                return self.stop(RUN_ID | l as u64, wake);
            }
            // 3.52.0: a make target running here in the panel.
            if self.runs.get(&self.nodes[n].item).is_some_and(Run::running) {
                return self.stop(RUN_ID | n as u64, wake);
            }
            return Some(format!("{}: nothing of it runs", self.nodes[n].text));
        }
        if id & RUN_ID == 0 {
            return None;
        }
        let r = self.node_of(id).and_then(|n| self.runs.get(&n.item))?;
        let mut o = lock(&r.out);
        if o.end.is_some() {
            return None;
        }
        Some(match o.stop_at {
            Some(at) => format!(
                "stopping… (SIGTERM sent {} s ago; Pluck sends nothing more)",
                at.elapsed().as_secs()
            ),
            None => {
                o.stop_at = Some(Instant::now());
                r.stop.store(true, std::sync::atomic::Ordering::Relaxed);
                say!(
                    "issei: {}: SIGTERM sent",
                    r.title.trim_start_matches("issei ")
                );
                "stopping… (SIGTERM sent)".into()
            }
        })
    }

    /// Whether `id` is a run view that is still going.
    #[cfg(test)]
    pub fn running(&self, id: u64) -> bool {
        id & RUN_ID != 0
            && id != INFO_ID
            && self
                .node_of(id)
                .and_then(|n| self.runs.get(&n.item))
                .is_some_and(Run::running)
    }

    /// The run view of node `n`.
    fn run_detail(&self, n: usize) -> Option<Detail> {
        let node = self.nodes.get(n)?;
        let run = self.runs.get(&node.item)?;
        let o = lock(&run.out);
        let mut spans = Vec::new();
        if let Some(n) = &run.note {
            spans.push(Span::dim(format!("{n}\n")));
        }
        if o.dropped {
            spans.push(Span::dim(
                "… older output dropped (the last 1 MiB is kept)\n",
            ));
        }
        for l in &o.lines {
            let t = format!("{}\n", l.text);
            spans.push(if l.dim { Span::dim(t) } else { Span::plain(t) });
        }
        if o.newer {
            spans.push(Span::plain(format!("\n{NEEDS_NEWER}\n")));
        }
        if o.needs_force {
            spans.push(Span::plain(
                "\npre-flight has warnings: Ctrl+Enter launches with --force\n",
            ));
        }
        let make = run.kind == RunKind::Make;
        if let (None, Some(at)) = (&o.end, o.stop_at) {
            let secs = at.elapsed().as_secs();
            spans.push(Span::dim(
                if make && at.elapsed() >= launch::STILL_STOPPING {
                    format!(
                        "\nstill stopping… {secs} s since the SIGTERM to make and what it started; \
                     Pluck sends nothing more (a recipe that ignores it: stop it in a terminal)\n"
                    )
                } else if make {
                    "\nstopping… SIGTERM sent to make and every recipe it started\n".to_string()
                } else if at.elapsed() >= launch::STILL_STOPPING {
                    format!(
                        "\nstill stopping… {secs} s since the SIGTERM; Issei is still tearing down \
                     (its own grace kills what does not stop); Pluck sends nothing more\n"
                    )
                } else {
                    "\nstopping… SIGTERM sent; waiting for Issei to stop the apps and put the \
                 .env files back\n"
                        .to_string()
                },
            ));
        }
        // 3.52.0: a make target that failed may have wanted what the panel
        // cannot give it (input, a terminal): where it can have them.
        if make && o.end.is_some() && !o.ok && o.stop_at.is_none() {
            spans.push(Span::dim(
                "\nif it asked for input or needed a terminal: Shift+Enter on its row runs it in \
                 a Ply tab\n",
            ));
        }
        let state = match &o.end {
            None => RunState::Running { since: run.since },
            Some(e) => RunState::Done(e.clone()),
        };
        Some(Detail {
            title: run.title.clone(),
            body: Body::Rich {
                spans,
                truncated: false,
                run: Some(state),
            },
        })
    }

    /// `Ctrl+c` on a row: a project's root, a story's URL, a key's real
    /// value (through the copy history skips; fetched revealed when only
    /// the mask is here, never the mask). Some(footer line) at once.
    pub fn copy(&mut self, id: u64, wake: &Waker) -> Option<String> {
        let node = self.node_of(id)?.clone();
        match &node.item {
            Item::Project { slug } | Item::RunProject { slug } => {
                let root = self.projects.iter().find(|p| &p.slug == slug)?.root.clone();
                let shown = parse::tilde(&root, self.home.as_deref());
                Some(match crate::paste::copy_text(&root, true) {
                    Ok(()) => format!("copied {shown}"),
                    Err(e) => e,
                })
            }
            Item::Story { key, url } => Some(match url {
                Some(u) => match crate::paste::copy_text(u, true) {
                    Ok(()) => format!("copied {key}'s URL"),
                    Err(e) => e,
                },
                None => format!("{key} has no URL"),
            }),
            Item::EnvKey {
                slug,
                env,
                app,
                key,
                ..
            } => {
                let part = parse::part(env, app);
                if let Some(v) = self.env.real_value(slug, &part, key) {
                    return Some(match crate::paste::copy_text(&v, false) {
                        Ok(()) => format!("copied {key}"),
                        Err(e) => e,
                    });
                }
                let args = env_show_args(slug, Some((app, env)), true);
                let key = key.clone();
                self.spawn(Target::Status, wake, move |r| {
                    let got = call(r, &args, LIST_TIMEOUT)
                        .and_then(|t| read(&args, parse::env_entries(&t)))
                        .and_then(|list| find_value(list, &part, &key));
                    Payload::Status(match got.and_then(|v| crate::paste::copy_text(&v, false)) {
                        Ok(()) => format!("copied {key}"),
                        Err(e) => e.lines().next().unwrap_or("").to_string(),
                    })
                });
                Some("fetching the value…".into())
            }
            _ => None,
        }
    }

    // ───────── a project's keys (`sources::env`) ─────────

    /// The project whose keys `path` is in (its Env level or below).
    pub fn env_scope(&self, path: &[usize]) -> Option<String> {
        let mut at = 0;
        let mut found = None;
        for &i in path {
            at = self.child(at, i)?;
            if let Item::EnvProject { slug } = &self.nodes[at].item {
                found = Some(slug.clone());
            }
        }
        found
    }

    /// Mask the revealed project again; its level loads masked again.
    fn unreveal(&mut self) {
        let Some(slug) = self.env.unreveal(ISSEI_MASK) else {
            return;
        };
        if let Some(n) = self.env_project_node(&slug) {
            self.idle_below(n);
        }
    }

    /// `Enter` on a key: fetch its real value for the edit field.
    pub fn begin_edit(&mut self, n: usize, wake: &Waker) -> Option<String> {
        if let Some(msg) = self.begin_work_edit(n) {
            return Some(msg);
        }
        let Item::EnvKey {
            slug,
            env,
            app,
            key,
            secret,
        } = self.nodes.get(n)?.item.clone()
        else {
            return None;
        };
        self.edit_seq += 1;
        let seq = self.edit_seq;
        let args = env_show_args(&slug, Some((&app, &env)), true);
        let (part, k2) = (parse::part(&env, &app), key.clone());
        self.spawn(Target::Edit(seq), wake, move |r| {
            Payload::EditValue(
                call(r, &args, LIST_TIMEOUT)
                    .and_then(|t| read(&args, parse::env_entries(&t)))
                    .and_then(|list| find_value(list, &part, &k2)),
            )
        });
        let msg = format!("fetching {key}…");
        self.edit = Some(KeyEdit::existing(
            AppEnv { slug, env, app },
            key,
            secret,
            seq,
        ));
        Some(msg)
    }
}

// ───────── Issei 2.2.0's token (`token.rs`) ─────────

impl IsseiSource {
    /// The rows typing makes at Stories (`visit`): `Add story KEY` for a
    /// Jira key, the find row for `@who` (Issei 3.1.0), their nodes kept.
    fn story_typed(&mut self, q: &str) {
        let item = if let Some(key) = jira_key(q) {
            Item::StoryAdd { key }
        } else if let Some(who) = jira_person(q) {
            Item::StoryFind { who, all: false }
        } else {
            return;
        };
        if self.story_nodes.contains_key(&item) {
            return;
        }
        let b = match &item {
            Item::StoryAdd { key } => Built::leaf(
                &format!("Add story {key}"),
                &format!("issei story add {key}"),
                item.clone(),
            ),
            Item::StoryFind { who, .. } => Built::lazy(
                &format!("Find @{who}'s open Jira issues"),
                &format!("issei story find @{who} --json"),
                item.clone(),
            ),
            _ => return,
        };
        let n = self.insert(b);
        self.story_nodes.insert(item, n);
    }

    /// Stories' rows for what is typed, before its matches: `Add story
    /// KEY` (a key that is not stored: a stored one is its own row, as
    /// typing filters), the find row for `@who` (before Issei 3.1.0, what
    /// it needs).
    fn story_rows(&self, stories: usize, q: &str) -> Vec<Row> {
        if let Some(key) = jira_key(q) {
            let stored = self.added.contains(&key)
                || self.kids_of(stories).into_iter().flatten().any(|&c| {
                    matches!(&self.nodes[c].item, Item::Story { key: k, .. } if k.eq_ignore_ascii_case(&key))
                });
            return match self.story_nodes.get(&Item::StoryAdd { key }) {
                Some(&n) if !stored => vec![self.row(n, None, String::new())],
                _ => Vec::new(),
            };
        }
        let Some(who) = jira_person(q) else {
            return Vec::new();
        };
        if let Version::Known(Ok(Some(v)), _) = &self.version
            && *v < parse::STORY_FIND
        {
            let (a, b, c) = parse::STORY_FIND;
            return vec![Self::info(
                &format!(
                    "Find @{who}'s open Jira issues needs Issei {a}.{b}.{c} (this is {}.{}.{})",
                    v.0, v.1, v.2
                ),
                INFO_ID,
            )];
        }
        match self.story_nodes.get(&Item::StoryFind { who, all: false }) {
            Some(&n) => vec![self.row(n, None, String::new())],
            None => Vec::new(),
        }
    }

    /// Enter on the find row: the level shown as child `FIND`.
    pub fn set_finder(&mut self, n: usize) {
        self.finder = Some(n);
    }

    /// Enter on `Add story KEY` or an issue not stored: `story add KEY`
    /// on a thread; Stories lists again once it is in. The footer line.
    pub fn add_story(&mut self, n: usize, wake: &Waker) -> Option<String> {
        let Item::StoryAdd { key } = self.nodes.get(n)?.item.clone() else {
            return None;
        };
        let args = s(&["story", "add", &key]);
        let k = key.clone();
        self.spawn(Target::Status, wake, move |r| Payload::StoryAdded {
            got: call(r, &args, LIST_TIMEOUT).map(|_| ()),
            key: k,
            node: n,
        });
        Some(format!("adding {key}…"))
    }
}

// ───────── 3.33.0: your open Jira issues at Stories ─────────

impl IsseiSource {
    /// `story find @me --json` on its own thread when asked for and not
    /// out already. Before Issei 3.1.0 (or with a version that failed),
    /// never; until the version is known, later.
    fn ask_mine(&mut self, wake: &Waker) {
        if !self.mine.want || self.mine.asking {
            return;
        }
        match &self.version {
            Version::Known(Ok(Some(v)), _) if *v < parse::STORY_FIND => {}
            Version::Known(Ok(_), _) => {
                self.mine.asking = true;
                self.spawn(Target::Mine, wake, |r| {
                    Payload::Found(find_call(r, &s(&["story", "find", "@me", "--json"])))
                });
            }
            Version::Known(Err(_), _) => {}
            Version::Unknown | Version::Asking => return,
        }
        self.mine.want = false;
    }

    /// `story find @me` answered: the issues not stored (each row's node
    /// kept by key), or the dim row saying why there are none. An Issei
    /// without the verb adds nothing.
    fn mine_in(&mut self, got: Result<Vec<parse::Issue>, String>) {
        self.mine.asking = false;
        self.mine.joined = true;
        self.mine.rows.clear();
        self.mine.note = None;
        let list = match got {
            Ok(list) => list,
            Err(e) if e == NEEDS_NEWER || cli::needs_newer(&e) => return,
            Err(e) => {
                // Exit 3: `JIRA_UNSET`, then Issei's line (`find_call`).
                let unset = e.starts_with(parse::JIRA_UNSET);
                let line = if unset {
                    e.lines().nth(1)
                } else {
                    e.lines().next()
                }
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .unwrap_or(if unset {
                    parse::JIRA_UNSET
                } else {
                    "story find failed"
                })
                .to_string();
                say!("issei: Stories: your Jira issues: {line}");
                if unset && self.mine.unset.is_none() {
                    self.mine.unset = Some(self.insert(Built::leaf("", "", Item::JiraUnset)));
                }
                self.mine.note = Some((format!("Jira: {line}"), unset));
                return;
            }
        };
        for i in list.iter().filter(|i| !i.stored) {
            let (text, hint) = (i.mine_line(), i.mine_hint());
            let item = Item::StoryAdd { key: i.key.clone() };
            let n = match self.mine.nodes.get(&i.key) {
                Some(&n) => {
                    let node = &mut self.nodes[n];
                    node.text = text;
                    node.hint = hint;
                    node.item = item;
                    n
                }
                None => {
                    let n = self.insert(Built::leaf(&text, &hint, item));
                    self.mine.nodes.insert(i.key.clone(), n);
                    n
                }
            };
            self.found_stored.remove(&n);
            if !self.mine.rows.contains(&n) {
                self.mine.rows.push(n);
            }
        }
    }

    /// Whether your Jira issues are on their way (the panel notes the
    /// highlighted row, to keep it when they join).
    pub fn mine_waiting(&self) -> bool {
        self.mine.asking
    }

    /// Whether they joined since the last call.
    pub fn take_mine_joined(&mut self) -> bool {
        std::mem::take(&mut self.mine.joined)
    }

    /// Stories' rows of your Jira issues that are not stored (`q`: what
    /// is typed, lower case; they match on the text or the hint), then,
    /// with nothing typed, the dim row of a failed `find`.
    fn mine_rows(&self, stories: usize, q: Option<&str>) -> Vec<Row> {
        let stored: std::collections::HashSet<String> = self
            .kids_of(stories)
            .into_iter()
            .flatten()
            .filter_map(|&c| match &self.nodes[c].item {
                Item::Story { key, .. } => Some(key.to_uppercase()),
                _ => None,
            })
            .collect();
        let mut v: Vec<Row> = self
            .mine
            .rows
            .iter()
            .copied()
            .filter(|&c| {
                matches!(&self.nodes[c].item, Item::StoryAdd { key } if !stored.contains(&key.to_uppercase()))
            })
            .filter(|&c| {
                q.is_none_or(|q| {
                    super::matches(&self.nodes[c].text, q) || super::matches(&self.nodes[c].hint, q)
                })
            })
            .map(|c| self.row(c, None, String::new()))
            .collect();
        if q.is_none()
            && let Some((text, unset)) = &self.mine.note
        {
            let id = match self.mine.unset {
                Some(n) if *unset => n as u64,
                _ => INFO_ID,
            };
            v.push(Self::info(text, id));
        }
        v
    }

    /// `extra` before the Help row of `rows` (at the end without one).
    fn before_help(&self, rows: &mut Vec<Row>, extra: Vec<Row>) {
        let at = rows
            .iter()
            .position(|r| {
                matches!(r, Row::Node { id, dim: false, .. }
                    if self.node_of(*id).is_some_and(|n| matches!(n.item, Item::Help { .. })))
            })
            .unwrap_or(rows.len());
        rows.splice(at..at, extra);
    }

    /// Stories listed again after an add: the added key's row is
    /// highlighted (`take_preselect`).
    fn select_added(&mut self, n: usize) {
        if self.nodes[n].item != Item::Stories {
            return;
        }
        let Some(key) = self.mine.select.take() else {
            return;
        };
        let at = self.level_rows(n).iter().position(|r| {
            matches!(r, Row::Node { id, .. }
                if self.node_of(*id).is_some_and(|nd| matches!(&nd.item, Item::Story { key: k, .. } if k.eq_ignore_ascii_case(&key))))
        });
        if let Some(row) = at {
            self.preselect = Some((n, row));
        }
    }

    /// Token › Settings as a path from the top (Enter on exit 3's row).
    pub fn settings_path(&self) -> Option<Vec<usize>> {
        let token = self
            .kids_of(0)?
            .iter()
            .position(|&c| self.nodes[c].item == Item::Token)?;
        let settings = token_level("")
            .iter()
            .position(|b| b.item == Item::WorkSettings)?;
        Some(vec![token, settings])
    }
}

impl IsseiSource {
    /// Refresh, or a Clear row (on a second Enter within 3 s): the call,
    /// its answer in the footer.
    fn token_call(&mut self, item: &Item, wake: &Waker) {
        match *item {
            Item::TokenRefresh => {
                self.status.push("refreshing the token…".into());
                self.spawn(Target::Status, wake, |r| {
                    let args = s(&["token", "--refresh", "--json"]);
                    Payload::Refreshed(
                        said_call(r, &args, None, TOKEN_TIMEOUT)
                            .and_then(|t| read(&args, token::status(&t))),
                    )
                });
            }
            Item::TokenClear { what } => {
                if !self.armed.confirm(format!("token clear {}", what.flag())) {
                    self.status
                        .push(format!("Enter again within 3 s to clear {}", what.words()));
                    return;
                }
                self.spawn(Target::Status, wake, move |r| {
                    let args = s(&["token", "clear", what.flag(), "--json"]);
                    Payload::Status(match said_call(r, &args, None, LIST_TIMEOUT) {
                        Ok(t) => token::clear_said(&t),
                        Err(e) => e,
                    })
                });
            }
            _ => {}
        }
    }

    /// Enter on Set Jira token, Set client secret or a setting: the
    /// value field (a secret starts empty and is typed hidden; a setting
    /// with its value). The footer line; None for any other row.
    fn begin_work_edit(&mut self, n: usize) -> Option<String> {
        let (at, name, hidden, prefill) = match self.nodes.get(n)?.item.clone() {
            Item::TokenSet { which } => (
                WorkAt::Token(which),
                which.words().to_string(),
                true,
                String::new(),
            ),
            Item::Setting {
                key,
                label,
                hidden,
                prefill,
            } => (
                WorkAt::Setting {
                    key: key.clone(),
                    label: label.clone(),
                    hidden,
                },
                label,
                hidden,
                prefill,
            ),
            _ => return None,
        };
        self.edit = None;
        self.edit_seq += 1;
        let mut e = KeyEdit::existing(at, name.clone(), hidden, self.edit_seq);
        e.value = Some(Ok(prefill));
        self.work_edit = Some(e);
        Some(if hidden {
            format!("type {name} (hidden; it goes to Issei on stdin)")
        } else {
            format!("edit {name}")
        })
    }

    /// Enter in the value field on a work edit: `token set <flag> -` or
    /// `settings set KEY -` with the value on stdin, an ordinary setting
    /// as `settings set KEY VALUE`. The footer line.
    fn save_work_edit(&mut self, e: KeyEdit<WorkAt>, value: &str, wake: &Waker) -> String {
        let input = value.as_bytes().to_vec();
        match e.at {
            WorkAt::Token(which) => {
                if value.is_empty() {
                    return format!("nothing typed: {} is unchanged", which.words());
                }
                self.spawn(Target::Status, wake, move |r| {
                    let args = s(&["token", "set", which.flag(), "-", "--json"]);
                    let (ok, msg) = match said_call(r, &args, Some(&input), LIST_TIMEOUT) {
                        Ok(t) => (true, token::set_said(&t, which.words())),
                        Err(e) => (false, e),
                    };
                    Payload::WorkSaved { key: None, ok, msg }
                });
                format!("saving {}…", which.words())
            }
            WorkAt::Setting { key, label, hidden } => {
                let args = if hidden {
                    s(&["settings", "set", &key, "-", "--json"])
                } else {
                    s(&["settings", "set", &key, value, "--json"])
                };
                let saving = format!("saving {label}…");
                self.spawn(Target::Status, wake, move |r| {
                    let stdin = hidden.then_some(input.as_slice());
                    let (ok, msg) = match said_call(r, &args, stdin, LIST_TIMEOUT) {
                        Ok(_) => (true, format!("saved {label}")),
                        Err(e) => (false, e),
                    };
                    Payload::WorkSaved {
                        key: Some(key),
                        ok,
                        msg,
                    }
                });
                saving
            }
        }
    }
}

// ───────── where a run goes (`crate::ply`) ─────────

/// The key a Run row (or a launch of one) is kept under in config
/// `run_envs` and `run_places`, and `policy_once`: `issei:<slug>`,
/// `issei-profile:<name>`.
fn row_key(item: &Item) -> Option<String> {
    match item {
        Item::RunProject { slug } | Item::Launch { slug, .. } => Some(format!("issei:{slug}")),
        Item::RunProfile { name, .. } | Item::Profile { name, .. } => {
            Some(format!("issei-profile:{name}"))
        }
        _ => None,
    }
}

/// A prod launch's first press on its row (3.24.0).
pub const PROD_AGAIN: &str = "Enter again runs on prod · Esc cancels";
/// How long a prod launch confirmed on its row skips the picker's own
/// press-twice.
const PROD_OK: Duration = Duration::from_secs(60);

/// 3.24.0, "i think the run debug menu options could be cleaned up": Run
/// is a row per project and per profile. Enter runs it in the env on the
/// row (through the place picker, as a launch did), `Ctrl+t` tests it,
/// Left and Right change the env (`local → dev → qa → prod`, kept in
/// config `run_envs`), Shift+Enter debugs it (3.25.0, `debug.rs`). Each launch is
/// a node of its own (`launch_node`), so its run view, its Ply tab and
/// `Ctrl+Enter --force` work as before.
impl IsseiSource {
    /// Whether `id` is a Run row (a project's or a profile's).
    pub fn is_run_row(&self, id: u64) -> bool {
        self.node_of(id).is_some_and(|n| n.item.run_row())
    }

    /// The envs Run row `n` cycles through and launches with (3.48.0):
    /// its project's own names from `list --json` (Issei 6.0.0, `envs`:
    /// `local`, `dit`, `xq1`, `prod`), in Issei's order; a profile's,
    /// those its projects share (in its first project's order); else, an
    /// older Issei, `ENVS`.
    fn row_envs(&self, n: usize) -> Vec<String> {
        let fixed = || ENVS.iter().map(|e| e.to_string()).collect::<Vec<_>>();
        let of = |slug: &str| {
            self.projects
                .iter()
                .find(|p| p.slug == slug)
                .filter(|p| !p.envs.is_empty())
                .map(Project::env_names)
        };
        match &self.nodes[n].item {
            Item::RunProject { slug } => of(slug).unwrap_or_else(fixed),
            Item::RunProfile { members, .. } => {
                let mut slugs: Vec<&str> = Vec::new();
                for (p, _) in members {
                    if !slugs.contains(&p.as_str()) {
                        slugs.push(p);
                    }
                }
                let lists: Option<Vec<Vec<String>>> = slugs.iter().map(|s| of(s)).collect();
                match lists {
                    Some(lists) if !lists.is_empty() => {
                        let shared: Vec<String> = lists[0]
                            .iter()
                            .filter(|e| lists.iter().all(|l| l.contains(e)))
                            .cloned()
                            .collect();
                        if shared.is_empty() { fixed() } else { shared }
                    }
                    _ => fixed(),
                }
            }
            _ => fixed(),
        }
    }

    /// The env on Run row `n`: the one Left and Right set (when it is
    /// still one of `row_envs`), else `local` (a profile: its own; a
    /// project without `local`: its first).
    fn row_env(&self, n: usize) -> String {
        let item = &self.nodes[n].item;
        let names = self.row_envs(n);
        let own = match item {
            Item::RunProfile { env, .. } if !env.is_empty() => env.clone(),
            _ if names.iter().any(|e| e == "local") => "local".to_string(),
            _ => names
                .first()
                .cloned()
                .unwrap_or_else(|| "local".to_string()),
        };
        row_key(item)
            .and_then(|k| self.envs.get(&k))
            .filter(|e| names.contains(e))
            .cloned()
            .unwrap_or(own)
    }

    /// Left (`back`) or Right on a Run row: the env before or after the
    /// one on it among `row_envs`, kept in config `run_envs`. The footer
    /// line; None when `id` is no Run row.
    pub fn cycle_env(&mut self, id: u64, back: bool) -> Option<String> {
        let n = self.node_index(id)?;
        if !self.nodes[n].item.run_row() {
            return None;
        }
        let key = row_key(&self.nodes[n].item)?;
        let now = self.row_env(n);
        let names = self.row_envs(n);
        let len = names.len().max(1);
        let next = match names.iter().position(|e| *e == now) {
            Some(i) if back => names[(i + len - 1) % len].clone(),
            Some(i) => names[(i + 1) % len].clone(),
            None => names.first().cloned().unwrap_or_else(|| "local".into()),
        };
        let next = next.as_str();
        // A prod press waiting is for the env it was made on.
        self.armed.clear();
        self.prod_ok = None;
        self.envs.insert(key.clone(), next.to_string());
        crate::config::try_update(|c| {
            c.run_envs.insert(key, next.to_string());
        });
        let prod = if next == "prod" {
            " (Enter asks twice)"
        } else {
            ""
        };
        Some(format!("{}: {next}{prod}", self.nodes[n].text))
    }

    /// What Run row `n` launches now: its env, run (`test`: test). A
    /// profile runs in its own mode, tests with `--mode test`.
    fn launch_item(&self, n: usize, test: bool) -> Option<Item> {
        let env = self.row_env(n);
        match &self.nodes.get(n)?.item {
            Item::RunProject { slug } => Some(Item::Launch {
                slug: slug.clone(),
                env,
                mode: if test { "test" } else { "run" }.into(),
            }),
            Item::RunProfile {
                name,
                env: saved,
                project,
                ..
            } => Some(Item::Profile {
                name: name.clone(),
                env,
                saved: saved.clone(),
                mode: if test { "test".into() } else { String::new() },
                project: project.clone(),
            }),
            _ => None,
        }
    }

    /// The node of launch `item` (made once; outside any level).
    fn launch_node(&mut self, item: Item) -> usize {
        if let Some(&n) = self.launch_nodes.get(&item) {
            return n;
        }
        let text = self.ply_title(&item).unwrap_or_default();
        let n = self.insert(Built::leaf(&text, "", item.clone()));
        self.launch_nodes.insert(item, n);
        n
    }

    /// The launches Run row `n` has made.
    fn row_launches(&self, n: usize) -> Vec<usize> {
        let Some(key) = self.nodes.get(n).and_then(|x| row_key(&x.item)) else {
            return Vec::new();
        };
        let mut v: Vec<usize> = self
            .launch_nodes
            .iter()
            .filter(|(item, _)| row_key(item).as_ref() == Some(&key))
            .map(|(_, &l)| l)
            .collect();
        v.sort_unstable();
        v
    }

    /// Run row `n`'s launch started last.
    fn row_launch(&self, n: usize) -> Option<usize> {
        let item = &self.nodes.get(n)?.item;
        if !item.run_row() {
            return None;
        }
        self.last_launch.get(&row_key(item)?).copied()
    }

    /// Run row `n`'s launch running here (in Pluck), the last one first.
    fn row_running(&self, n: usize) -> Option<usize> {
        let running = |l: &usize| {
            self.runs
                .get(&self.nodes[*l].item)
                .is_some_and(Run::running)
        };
        self.row_launch(n)
            .filter(running)
            .or_else(|| self.row_launches(n).into_iter().find(running))
    }

    /// Launch node `l` as Run row `n`'s tag names it, beside the env on
    /// the row: its env when another, `test` when it tests.
    fn launch_label(&self, l: usize, env: &str) -> String {
        let (e, mode) = match &self.nodes[l].item {
            Item::Launch { env, mode, .. } => (env, mode.as_str()),
            Item::Profile { env, mode, .. } => (env, mode.as_str()),
            _ => return String::new(),
        };
        let mut v = Vec::new();
        if e != env {
            v.push(e.as_str());
        }
        if !mode.is_empty() && mode != "run" {
            v.push(mode);
        }
        v.join(" ")
    }

    /// Run row `n`'s tag: the env on it, then how its launch is doing (a
    /// run here, a tab in Ply, the last one's end in this env).
    fn row_tag(&self, n: usize) -> String {
        let env = self.row_env(n);
        // 3.49.0: its tab in session `issei` that runs (`run: running 3 m`,
        // `debug: waiting for api (1 of 2 ready)`), or the newest one whose
        // flow failed (`debug: failed`; Ctrl+o says why). An ended run
        // leaves no word: no history.
        if let Some(i) = self.row_ply(n, true) {
            let r = &self.ply_runs[i];
            let kind = r.title.split(" - ").next().unwrap_or("");
            if (r.running() && !r.over) || r.failed.is_some() {
                return format!("{env} · {kind}: {}", r.tag());
            }
        }
        let last = || {
            let l = self.row_launch(n)?;
            let r = self.runs.get(&self.nodes[l].item)?;
            let same = matches!(
                &self.nodes[l].item,
                Item::Launch { env: e, .. } | Item::Profile { env: e, .. } if *e == env
            );
            same.then(|| (l, run_tag(r)))
        };
        let state = self
            .row_running(n)
            .map(|l| (l, run_tag(&self.runs[&self.nodes[l].item])))
            .or_else(last);
        match state {
            None => env,
            Some((l, said)) => match self.launch_label(l, &env) {
                label if label.is_empty() => format!("{env} · {said}"),
                label => format!("{env} · {label}: {said}"),
            },
        }
    }

    /// Enter (`test`: `Ctrl+t`) on Run row `n`: its launch in the env on
    /// the row. Running here: its view. 3.49.0, "maybe we just follow what
    /// debug does": with Ply, no "where should this run?" question; it
    /// goes to session `issei`, tab `run - <name>` (`test - <name>`),
    /// made when missing, used again when there (`debug::land`); a tab
    /// that runs it already is gone to, nothing started. Prod: a second
    /// Enter first ("Enter again runs on prod · Esc cancels"). Without
    /// Ply 2.7.0, here.
    pub fn launch_row(&mut self, n: usize, test: bool, wake: &Waker) -> RowLaunch {
        let Some(item) = self.launch_item(n, test) else {
            return RowLaunch::Wait;
        };
        let Some(key) = row_key(&item) else {
            return RowLaunch::Wait;
        };
        let l = self.launch_node(item.clone());
        if self.runs.get(&item).is_some_and(Run::running) {
            self.last_launch.insert(key, l);
            return RowLaunch::Show(RUN_ID | l as u64);
        }
        let in_ply = self.ply.is_some() && self.ply_probe.runs() != Some(false);
        // Its tab runs it: go there, whatever the env (one copy).
        let title = self.ply_title(&item);
        if in_ply
            && let Some(r) = self
                .ply_runs
                .iter()
                .rev()
                .find(|r| Some(&r.title) == title.as_ref() && r.running() && !r.over)
        {
            let (session, pane, title) = (r.session.clone(), r.pane, r.title.clone());
            self.armed.clear();
            return match self.go_to_running(session, pane, title, wake) {
                Some(msg) => {
                    self.status.push(msg);
                    RowLaunch::InPly
                }
                None => RowLaunch::Wait,
            };
        }
        if item.prod() {
            if !self.armed.confirm(format!("prod {key} {test}")) {
                self.status.push(PROD_AGAIN.into());
                return RowLaunch::Wait;
            }
            self.prod_ok = Some((item.clone(), Instant::now()));
        } else {
            self.armed.clear();
            self.prod_ok = None;
        }
        self.last_launch.insert(key.clone(), l);
        if in_ply {
            if let Some(Err(e)) = self.version_ok() {
                self.status.push(e);
                return RowLaunch::Wait;
            }
            self.prod_ok = None;
            let job = self.tab_job(l);
            self.policy_once.remove(&key);
            return match job {
                Some((title, cwd, argv)) => {
                    self.land_in_tab(title, cwd, argv, wake);
                    RowLaunch::InPly
                }
                None => RowLaunch::Wait,
            };
        }
        match self.start_run(l, false, wake) {
            Some(id) => RowLaunch::Show(id),
            None => RowLaunch::Wait,
        }
    }

    /// Whether prod launch `item` was confirmed on its row just now.
    fn prod_confirmed(&self, item: &Item) -> bool {
        matches!(&self.prod_ok, Some((i, at)) if i == item && at.elapsed() < PROD_OK)
    }

    /// Esc while a prod launch waits for its second Enter: it is
    /// forgotten, nothing runs. False when none waits (Esc goes back).
    pub fn cancel_prod(&mut self) -> bool {
        if !self.armed.pending().is_some_and(|w| w.starts_with("prod ")) {
            return false;
        }
        self.armed.clear();
        self.prod_ok = None;
        self.status.push("prod: cancelled, nothing ran".into());
        true
    }

    /// `Ctrl+t` on a Run row: its test launch.
    pub fn test_op(&self, id: u64) -> Option<Op> {
        let n = self.node_index(id)?;
        self.nodes[n]
            .item
            .run_row()
            .then_some(Op::Launch { row: n, test: true })
    }

    /// Shift+Enter on a Run row (3.25.0): its debug (`debug.rs`). None
    /// when `id` is no Run row.
    pub fn debug_op(&self, id: u64) -> Option<Op> {
        let n = self.node_index(id)?;
        self.nodes[n].item.run_row().then_some(Op::Debug { row: n })
    }

    /// What launch node `l` runs in its Ply tab (3.49.0): the tab's title,
    /// the folder (the project's root, else home), and the argv: `issei
    /// launch …` with `--force` (a pre-flight warning never stops a launch
    /// from Pluck; Issei 6.1.0 stops only on an error and ignores the
    /// flag), the pane's variables in front (`ply::with_pane_env`).
    fn tab_job(&self, l: usize) -> Option<(String, PathBuf, Vec<String>)> {
        let item = &self.nodes.get(l)?.item;
        let title = self.ply_title(item)?;
        let (root, _, _) = self.picker_target(l);
        let cwd = root
            .filter(|r| r.is_dir())
            .or_else(|| self.home.clone())
            .unwrap_or_else(|| PathBuf::from("/"));
        let mut argv = vec![self.bin.to_string_lossy().into_owned()];
        argv.extend(self.launch_args(item)?);
        argv.push("--force".into());
        Some((title, cwd, ply::with_pane_env(argv, &ply::pane_vars())))
    }

    /// `argv` in tab `title`, on a thread (`debug::land`): a new tab of
    /// the Ply window the user was in (3.54.0, Ply 3.29.0; session
    /// `issei` with none open, or an older Ply, said) or its own again,
    /// or (its tab runs it already, wherever it is) a go-to and the
    /// footer saying so. The run is tracked for its row's tag and
    /// `Ctrl+k`.
    fn land_in_tab(&mut self, title: String, cwd: PathBuf, argv: Vec<String>, wake: &Waker) {
        let Some(ply) = self.ply.clone() else {
            self.status.push("Plyterm is not installed".into());
            return;
        };
        let ply_v = self.ply_probe.version();
        let env = vec![("PATH".to_string(), self.launch_path())];
        self.status
            .push(debug::starting(&title, &debug::front_ok(ply_v)));
        self.spawn_with(ply, Target::Status, wake, move |r| {
            // Unreleased (the scenarios): a key pressed before `ply
            // --version` had answered (the probe asked when Projects
            // opened) placed the tab as for an unknown Ply: session
            // `issei` and an unnamed tab (`1`), not the window the user
            // was in. The version is read here first, as `go_to` and the
            // stop do.
            let v = ply_v.unwrap_or_else(|| ply::ask_version(r, TOOL.log));
            let tab_named = v.is_some_and(|v| v >= ply::TAB_TITLE);
            let front = debug::front_ok(Some(v)).is_ok();
            match debug::land(r, TOOL.log, &title, &cwd, &argv, &env, tab_named, front) {
                debug::Landed::Running(session, pane) => Payload::Focused {
                    got: ply::focus(r, TOOL.log, &session, pane, &title),
                    session,
                    pane,
                    title,
                    already: true,
                },
                debug::Landed::Started(started) => Payload::PlyStarted {
                    title,
                    track: true,
                    got: Ok(ply::Went {
                        started,
                        instead: None,
                    }),
                },
                debug::Landed::Failed(e) => Payload::PlyStarted {
                    title,
                    track: true,
                    got: Err(e),
                },
            }
        });
    }

    /// Go to the tab of a run Pluck knows runs (3.49.0: Enter on its row,
    /// one copy), saying so; below Ply 3.2.0 only said (None: nothing to
    /// hand off to).
    fn go_to_running(
        &mut self,
        session: String,
        pane: u64,
        title: String,
        wake: &Waker,
    ) -> Option<String> {
        let ply = self.ply.clone()?;
        if !self.can_focus() {
            self.status
                .push(format!("{title}: running already (Ctrl+k stops it)"));
            return None;
        }
        let msg = format!("{title}: running already; going to its tab…");
        self.spawn_with(ply, Target::Status, wake, move |rn| {
            let got = ply::focus(rn, TOOL.log, &session, pane, &title);
            Payload::Focused {
                session,
                pane,
                title,
                got,
                already: true,
            }
        });
        Some(msg)
    }

    /// Enter on a `Sync dependencies` row (3.49.0): its command (Issei's
    /// `sync`, exactly as reported) in session `issei`, tab `sync -
    /// <name>`, the pane kept when it ends so its output can be read. A
    /// sync running there is gone to instead. Issei runs nothing itself.
    pub fn sync(&mut self, n: usize, wake: &Waker) -> RowLaunch {
        let Some(item @ Item::Sync { .. }) = self.nodes.get(n).map(|x| x.item.clone()) else {
            return RowLaunch::Wait;
        };
        let Item::Sync { slug, app } = &item else {
            return RowLaunch::Wait;
        };
        let Some(s) = self.app(slug, app).and_then(|a| a.sync.clone()) else {
            return RowLaunch::Wait;
        };
        if self.ply.is_none() || self.ply_probe.runs() == Some(false) {
            self.status.push(format!(
                "Sync dependencies runs in a Ply tab: {} (or in a terminal: cd {} && {})",
                ply::OLDER,
                crate::terminal::shell_quote(&s.cwd),
                s.line()
            ));
            return RowLaunch::Wait;
        }
        let Some(title) = self.ply_title(&item) else {
            return RowLaunch::Wait;
        };
        if let Some(i) = self.row_ply(n, false) {
            let r = &self.ply_runs[i];
            let (session, pane, t) = (r.session.clone(), r.pane, r.title.clone());
            return match self.go_to_running(session, pane, t, wake) {
                Some(msg) => {
                    self.status.push(msg);
                    RowLaunch::InPly
                }
                None => RowLaunch::Wait,
            };
        }
        let cwd = PathBuf::from(&s.cwd);
        if !cwd.is_dir() {
            self.status
                .push(format!("{title}: {} is not a folder", s.cwd));
            return RowLaunch::Wait;
        }
        let argv = ply::with_pane_env(s.argv.clone(), &ply::pane_vars());
        self.land_in_tab(title, cwd, argv, wake);
        RowLaunch::InPly
    }

    /// A make row's target (node `n`): the row's item, its project's
    /// slug, the target and the project's Makefile as Issei reports it.
    /// None (said) when the name is no safe single argument
    /// (`parse::safe_target`: Issei 7.1.0 lists none such; checked again).
    fn make_target(&mut self, n: usize) -> Option<(Item, String, String, parse::Make)> {
        let item @ Item::Make { .. } = self.nodes.get(n)?.item.clone() else {
            return None;
        };
        let Item::Make { slug, target } = &item else {
            return None;
        };
        let m = self
            .projects
            .iter()
            .find(|p| &p.slug == slug)
            .and_then(|p| p.make.clone())?;
        if !parse::safe_target(target) {
            self.status
                .push(format!("make {target}: not a target Pluck runs"));
            return None;
        }
        let (slug, target) = (slug.clone(), target.clone());
        Some((item, slug, target, m))
    }

    /// Enter on a `make <target>` row (3.52.0, the user's "on pluck when i
    /// run make commands seem like they spin up a new terminal session.
    /// they should be done on plucks own ui"): `make <target>` here in the
    /// panel, in its run view (`launch.rs`, `RunKind::Make`): make itself,
    /// the target its one argument (no shell), in the Makefile's dir
    /// (Issei's `make.cwd`), with the launch PATH and Pluck's own
    /// environment (`ply::PANE_VARS` with it: they are Pluck's), stdin
    /// closed, the leader of a process group of its own (`Ctrl+k`: one
    /// SIGTERM to it all). No Ply needed. Running here: its view again,
    /// nothing started; running in its Ply tab (Shift+Enter): gone to,
    /// as before. Its run view stays, output and all, once it ends, until
    /// the next run of the target replaces it.
    pub fn make(&mut self, n: usize, wake: &Waker) -> RowLaunch {
        let Some((item, slug, target, m)) = self.make_target(n) else {
            return RowLaunch::Wait;
        };
        let id = RUN_ID | n as u64;
        if self.runs.get(&item).is_some_and(Run::running) {
            return RowLaunch::Show(id);
        }
        if let Some(i) = self.row_ply(n, false) {
            let r = &self.ply_runs[i];
            let (session, pane, t) = (r.session.clone(), r.pane, r.title.clone());
            return match self.go_to_running(session, pane, t, wake) {
                Some(msg) => {
                    self.status.push(msg);
                    RowLaunch::InPly
                }
                None => RowLaunch::Wait,
            };
        }
        let title = make_title(&slug, &target);
        let cwd = PathBuf::from(&m.cwd);
        if !cwd.is_dir() {
            self.status
                .push(format!("{title}: {} is not a folder", m.cwd));
            return RowLaunch::Wait;
        }
        self.armed.clear();
        let args = vec![target.clone()];
        let env = vec![("PATH".to_string(), self.launch_path())];
        let note = format!(
            "make {target} in {} · stdin closed (no terminal): a target that asks for input \
             reads end-of-file; Shift+Enter on its row runs it in a Ply tab",
            parse::tilde(&m.cwd, self.home.as_deref())
        );
        let out = Arc::new(Mutex::new(RunOut::default()));
        let stop = Arc::new(AtomicBool::new(false));
        self.runs.insert(
            item,
            Run {
                title: title.clone(),
                note: Some(note),
                kind: RunKind::Make,
                since: Instant::now(),
                stop: stop.clone(),
                out: out.clone(),
            },
        );
        let runner = self.make.clone();
        let tx = self.tx.clone();
        let wake = wake.clone();
        let epoch = self.epoch;
        std::thread::spawn(move || {
            let payload = run_thread(
                &*runner,
                &args,
                &env,
                Some(&cwd),
                &stop,
                &out,
                RunKind::Make,
                &title,
            );
            let _ = tx.send(Done {
                epoch,
                target: Target::Run,
                payload,
            });
            wake();
        });
        RowLaunch::Show(id)
    }

    /// Shift+Enter on a `make <target>` row (3.52.0; 3.50.0's Enter):
    /// `make <target>` in the project's root (Issei's `make.cwd`), session
    /// `issei`, tab `make - <slug>: <target>`, the pane kept when make ends
    /// so its output can be read: a real terminal, for a target that asks
    /// for input. The target is one argument after `make` (no shell). A
    /// target running there is gone to instead; one that ended has its
    /// held pane closed once the new tab is open (`debug::land`). One
    /// running here in the panel is not started twice: its view.
    pub fn make_in_ply(&mut self, n: usize, wake: &Waker) -> RowLaunch {
        let Some((item, slug, target, m)) = self.make_target(n) else {
            return RowLaunch::Wait;
        };
        let title = make_title(&slug, &target);
        if self.runs.get(&item).is_some_and(Run::running) {
            self.status.push(format!(
                "{title}: running here in the panel already (Ctrl+k stops it)"
            ));
            return RowLaunch::Show(RUN_ID | n as u64);
        }
        let argv = vec!["make".to_string(), target.clone()];
        if self.ply.is_none() || self.ply_probe.runs() == Some(false) {
            self.status.push(format!(
                "a make target in a Ply tab: {}; Enter runs it here in the panel (or in a terminal: cd {} && {})",
                ply::OLDER,
                crate::terminal::shell_quote(&m.cwd),
                crate::terminal::shell_line(&argv)
            ));
            return RowLaunch::Wait;
        }
        if let Some(i) = self.row_ply(n, false) {
            let r = &self.ply_runs[i];
            let (session, pane, t) = (r.session.clone(), r.pane, r.title.clone());
            return match self.go_to_running(session, pane, t, wake) {
                Some(msg) => {
                    self.status.push(msg);
                    RowLaunch::InPly
                }
                None => RowLaunch::Wait,
            };
        }
        let cwd = PathBuf::from(&m.cwd);
        if !cwd.is_dir() {
            self.status
                .push(format!("{title}: {} is not a folder", m.cwd));
            return RowLaunch::Wait;
        }
        let argv = ply::with_pane_env(argv, &ply::pane_vars());
        self.land_in_tab(title, cwd, argv, wake);
        RowLaunch::InPly
    }

    /// Shift+Enter on a make row (3.52.0): in its Ply tab. None on any
    /// other row.
    pub fn make_tab_op(&self, id: u64) -> Option<Op> {
        let n = self.node_index(id)?;
        matches!(self.nodes[n].item, Item::Make { .. }).then_some(Op::MakeInPly(n))
    }

    /// A make row's detail (3.50.0): the command, where it runs, the file,
    /// its tab. 3.52.0: Enter runs it in the panel, Shift+Enter in the tab.
    fn make_text(&self, slug: &str, target: &str) -> Option<String> {
        let p = self.projects.iter().find(|p| p.slug == slug)?;
        let m = p.make.as_ref()?;
        let t = m.targets.iter().find(|t| t.name == target)?;
        Some(format!(
            "make {target} · {slug}\n\n{}command     make {target}\nin          {}\nfrom        {}\nphony       {}\ntab         {} ({})\n\n\
             Enter runs it here in the panel: its output as it comes, kept once it ends (Ctrl+o on the row shows it again). \
             Its stdin is closed and it has no terminal, so a target that asks for input reads end-of-file and goes on or stops; \
             Shift+Enter runs it in that Ply tab instead, a real terminal, its pane kept when make ends (Ctrl+g goes to it). \
             Ctrl+k stops it either way.\n\
             Issei reads the targets from the file; neither it nor Pluck runs make to list them, and nothing is written in the project.\n",
            t.desc
                .as_deref()
                .filter(|d| !d.trim().is_empty())
                .map(|d| format!("{}\n\n", d.trim()))
                .unwrap_or_default(),
            parse::tilde(&m.cwd, self.home.as_deref()),
            parse::tilde(&m.file, self.home.as_deref()),
            if t.phony { "yes" } else { "no" },
            make_title(slug, target),
            debug::WHERE_TABS_GO,
        ))
    }

    /// A sync row's detail (3.49.0): the exact command, where it runs, what
    /// decided it, its tab.
    fn sync_text(&self, slug: &str, app: &str) -> Option<String> {
        let s = self.app(slug, app)?.sync.as_ref()?;
        let cwd = parse::tilde(&s.cwd, self.home.as_deref());
        Some(format!(
            "Sync dependencies · {}\n\ncommand     {}\nin          {cwd}\nfrom        {}\ntool        {}\ntab         {} ({})\n\n\
             Enter runs it there; the pane stays when it ends, so its output can be read. Ctrl+k stops it.\n\
             Issei only reports the command (from the files in the app's folder); it runs nothing and writes nothing.\n",
            sync_name(slug, app),
            s.line(),
            if s.by.is_empty() { "-" } else { &s.by },
            if s.tool.is_empty() { "-" } else { &s.tool },
            debug::kind_title("sync", &sync_name(slug, app)),
            debug::WHERE_TABS_GO,
        ))
    }
}

impl IsseiSource {
    /// What picker node `n` runs: node `of` (a launch, a profile, or the
    /// Open Issei level itself).
    fn picker_of(&self, n: usize) -> usize {
        match &self.nodes[n].item {
            Item::Places { of } => *of,
            _ => n,
        }
    }

    /// For node `of`: the project's root (where its tab opens), the new
    /// session's name, and the key config `run_places` keeps it under.
    fn picker_target(&self, of: usize) -> (Option<PathBuf>, String, String) {
        let root = |slug: &str| {
            self.projects
                .iter()
                .find(|p| p.slug == slug)
                .map(|p| PathBuf::from(&p.root))
                .filter(|r| !r.as_os_str().is_empty())
        };
        let item = self.nodes.get(of).map(|n| &n.item);
        let key = item.and_then(row_key);
        match (item, key) {
            (Some(Item::Launch { slug, .. }), Some(key)) => (root(slug), slug.clone(), key),
            (Some(Item::Profile { name, project, .. }), Some(key)) => {
                (root(project), name.clone(), key)
            }
            // Issei 3.0.0: Kludge's Git tab in a story's repo (as Kludge's
            // own runs keep it, by root).
            (Some(Item::Branch { root, .. }), _) => (
                Some(PathBuf::from(root)),
                Path::new(root)
                    .file_name()
                    .map_or("kludge".into(), |f| f.to_string_lossy().into_owned()),
                format!("kludge:{root}"),
            ),
            _ => (None, "issei".into(), "issei:open".into()),
        }
    }

    /// A picker level's rows (`sessions` None: a Ply before 2.7.0, so
    /// only Here in Pluck), the remembered place highlighted.
    fn picker_rows(&mut self, n: usize, listed: Option<ply::Listed>) -> Vec<Built> {
        let of = self.picker_of(n);
        let here = matches!(
            self.nodes[of].item,
            Item::Launch { .. } | Item::Profile { .. }
        );
        let (root, base, key) = self.picker_target(of);
        let Some(ply::Listed {
            sessions,
            locked,
            split_at,
        }) = listed
        else {
            self.picked.remove(&n);
            return vec![Built::leaf(
                "Here in Pluck",
                ply::OLDER,
                Item::Place {
                    of,
                    place: ply::Place::Here,
                },
            )];
        };
        let home = self.home.clone();
        let choices = ply::choices_for(
            split_at,
            &sessions,
            root.as_deref(),
            &base,
            here,
            home.as_deref(),
            ply::now(),
        );
        let at = root.as_ref().map_or_else(
            || "~".to_string(),
            |r| parse::tilde(&r.to_string_lossy(), home.as_deref()),
        );
        // Ply 3.2.0: this launch already runs in Ply: going there first.
        let running = self
            .ply_title(&self.nodes[of].item)
            .filter(|_| self.can_focus())
            .and_then(|t| {
                self.ply_runs
                    .iter()
                    .rev()
                    .find(|r| r.title == t && r.running())
            });
        let go = running.map(|r| {
            let ply::PaneState::Running { tab } = r.state else {
                unreachable!("running")
            };
            Built::leaf(
                &format!(
                    "Go to the running one ({} · tab {} · pane {})",
                    r.session,
                    tab + 1,
                    r.pane
                ),
                &ply::noted_hint("its tab, in the window open (Ply focus-pane)", locked),
                Item::GoTo {
                    session: r.session.clone(),
                    pane: r.pane,
                    title: r.title.clone(),
                },
            )
        });
        self.preselect = Some((
            n,
            if go.is_some() {
                0
            } else {
                ply::preselect(&choices, self.places.get(&key).map(String::as_str))
            },
        ));
        self.picked.insert(n, (sessions, at));
        go.into_iter()
            .chain(choices.into_iter().map(|c| {
                Built::leaf(
                    &c.text,
                    &ply::noted_hint(&c.hint, locked),
                    Item::Place { of, place: c.place },
                )
            }))
            .collect()
    }

    /// Ply can go to a pane (3.2.0, `focus-pane`), as the probe last said.
    fn can_focus(&self) -> bool {
        self.ply.is_some()
            && self
                .ply_probe
                .version()
                .flatten()
                .is_some_and(|v| v >= ply::FOCUS)
    }

    /// `ply focus-pane` for a Running in Ply pane, on a thread; the footer
    /// line. None below Ply 3.2.0 (as before it: nothing).
    fn go_to(&mut self, session: String, pane: u64, title: String, wake: &Waker) -> Option<String> {
        let ply = self.ply.clone()?;
        let known = self.ply_probe.version();
        if known.is_some_and(|v| !v.is_some_and(|v| v >= ply::FOCUS)) {
            return None;
        }
        let msg = format!("{title}: going to it in Ply…");
        self.spawn_with(ply, Target::Status, wake, move |rn| {
            let v = known.unwrap_or_else(|| ply::ask_version(rn, TOOL.log));
            if !v.is_some_and(|v| v >= ply::FOCUS) {
                return Payload::Status(format!("{title}: {}", ply::FOCUS_OLDER));
            }
            let got = ply::focus(rn, TOOL.log, &session, pane, &title);
            Payload::Focused {
                session,
                pane,
                title,
                got,
                already: false,
            }
        });
        Some(msg)
    }

    /// `Ctrl+g` on a Running in Ply row (or its detail): go to its pane.
    /// None when `id` is not one, or Ply is older than 3.2.0.
    pub fn focus(&mut self, id: u64, wake: &Waker) -> Option<String> {
        // 3.49.0: a Run or sync row: its tab that runs.
        let id = match self.node_index(id) {
            Some(n)
                if id & (RUN_ID | PLY_ID | ERROR_ID | TYPED_ID) == 0
                    && (self.nodes[n].item.run_row() || self.nodes[n].item.tab_row()) =>
            {
                PLY_ID | self.row_ply(n, true)? as u64
            }
            _ => id,
        };
        let r = self.ply_run(id)?;
        if !r.reachable() {
            return Some(format!("{}: it has ended", r.title));
        }
        let (session, pane, title) = (r.session.clone(), r.pane, r.title.clone());
        self.go_to(session, pane, title, wake)
    }

    /// The tab's title for a launch, a profile's or a sync (3.49.0, the
    /// user's "run- appname/profile name"): `run - demo`, a test `test -
    /// demo`, a profile `run - shop` (`shop (profile)` when a project is
    /// named `shop`), a sync `sync - demo/api`. The env is not in it: a
    /// target has one tab, whatever env it runs in.
    fn ply_title(&self, item: &Item) -> Option<String> {
        match item {
            Item::Launch { slug, mode, .. } => Some(debug::kind_title(mode, slug)),
            Item::Profile { name, mode, .. } => Some(debug::kind_title(
                if mode.is_empty() { "run" } else { mode },
                &self.profile_name(name),
            )),
            Item::Sync { slug, app } => Some(debug::kind_title("sync", &sync_name(slug, app))),
            Item::Make { slug, target } => Some(make_title(slug, target)),
            _ => None,
        }
    }

    /// A profile's name in its tabs' titles and its Kludge set
    /// (`debug::target_name`).
    pub(super) fn profile_name(&self, name: &str) -> String {
        let slugs: Vec<&str> = self.projects.iter().map(|p| p.slug.as_str()).collect();
        debug::target_name(None, Some(name), &slugs)
    }

    /// The tabs of Run row (or Sync row) `n` (3.49.0): a project's or a
    /// profile's `run`, `test` and `debug` tabs; a sync row's one.
    fn row_titles(&self, n: usize) -> Vec<String> {
        let name = match &self.nodes.get(n).map(|x| &x.item) {
            Some(Item::RunProject { slug }) => slug.clone(),
            Some(Item::RunProfile { name, .. }) => self.profile_name(name),
            Some(item) if item.tab_row() => return self.ply_title(item).into_iter().collect(),
            _ => return Vec::new(),
        };
        ["run", "test", "debug"]
            .iter()
            .map(|k| debug::kind_title(k, &name))
            .collect()
    }

    /// The tab of row `n` that runs now, its newest launch (`ply_runs`)
    /// first; else, with `any`, its newest whatever its state.
    fn row_ply(&self, n: usize, any: bool) -> Option<usize> {
        let titles = self.row_titles(n);
        let mine = |r: &&PlyRun| titles.contains(&r.title);
        let newest = |want: &dyn Fn(&PlyRun) -> bool| {
            self.ply_runs
                .iter()
                .enumerate()
                .rev()
                .find(|(_, r)| mine(r) && want(r))
                .map(|(i, _)| i)
        };
        newest(&|r| r.running() && !r.over).or_else(|| any.then(|| newest(&|_| true)).flatten())
    }

    /// A launch's `issei` arguments (after the binary): its one-off env
    /// policy added (1.8.0). A profile's `--env` only off its own env
    /// (Issei: "`--env` / `--mode` override"), so one on its own env is
    /// 3.23.0's `launch --profile <name>` exactly.
    fn launch_args(&self, item: &Item) -> Option<Vec<String>> {
        let mut a = match item {
            Item::Launch { slug, env, mode } => s(&["launch", slug, "--env", env, "--mode", mode]),
            Item::Profile {
                name,
                env,
                saved,
                mode,
                ..
            } => {
                let mut a = s(&["launch", "--profile", name]);
                if env != saved {
                    a.extend(s(&["--env", env]));
                }
                if !mode.is_empty() {
                    a.extend(s(&["--mode", mode]));
                }
                a
            }
            _ => return None,
        };
        if let Some(p) = row_key(item).and_then(|k| self.policy_once.get(&k))
            && self.at_least(POLICY)
        {
            a.extend(["--env-policy".to_string(), p.clone()]);
        }
        Some(a)
    }

    /// The `ply run` for node `of` in `place`, and whether it is a launch
    /// to track.
    fn job_for(&self, of: usize, place: &ply::Place) -> Option<(ply::Job, bool)> {
        let item = &self.nodes.get(of)?.item;
        let (root, _, _) = self.picker_target(of);
        // `ply run --cwd` must exist.
        let cwd = root
            .filter(|r| r.is_dir())
            .or_else(|| self.home.clone())
            .unwrap_or_else(|| PathBuf::from("/"));
        let bin = self.bin.to_string_lossy().into_owned();
        let (title, argv, keep, track) = match item {
            Item::Sessions { argv } => ("issei".to_string(), argv.clone(), false, false),
            Item::Branch { root, .. } => {
                let (k, _) = self.kludge.as_ref()?;
                let dir = Path::new(root)
                    .file_name()
                    .map_or_else(|| root.clone(), |f| f.to_string_lossy().into_owned());
                (
                    format!("kludge · {dir}"),
                    vec![k.to_string_lossy().into_owned(), "--tab".into(), "g".into()],
                    false,
                    false,
                )
            }
            _ => {
                let mut argv = vec![bin];
                argv.extend(self.launch_args(item)?);
                let argv = ply::with_pane_env(argv, &ply::pane_vars());
                (self.ply_title(item)?, argv, true, true)
            }
        };
        Some((
            ply::Job {
                place: place.clone(),
                cwd,
                title,
                keep,
                argv,
                path: Some(self.launch_path()),
            },
            track,
        ))
    }

    /// Enter on place row `n`.
    pub fn run_in(&mut self, n: usize, wake: &Waker) -> RunIn {
        match self.nodes.get(n).map(|x| x.item.clone()) {
            Some(Item::Place { of, place }) => self.run_at(of, place, wake),
            Some(Item::GoTo {
                session,
                pane,
                title,
            }) => match self.go_to(session, pane, title, wake) {
                Some(msg) => {
                    self.status.push(msg);
                    RunIn::Started
                }
                None => RunIn::Wait,
            },
            _ => RunIn::Wait,
        }
    }

    /// Run node `of` in `place`: Here hands it back to the panel (its own
    /// press-twice for prod); a Ply place asks twice for prod, then `ply
    /// run` on a thread. The place is remembered for the project.
    pub fn run_at(&mut self, of: usize, place: ply::Place, wake: &Waker) -> RunIn {
        let Some(item) = self.nodes.get(of).map(|n| n.item.clone()) else {
            return RunIn::Wait;
        };
        let (_, _, key) = self.picker_target(of);
        if place == ply::Place::Here {
            self.remember(key, &place);
            return RunIn::Here(of);
        }
        if item.gated()
            && let Some(Err(e)) = self.version_ok()
        {
            self.status.push(e);
            return RunIn::Wait;
        }
        let Some(ply) = self.ply.clone() else {
            self.status.push("Plyterm is not installed".into());
            return RunIn::Wait;
        };
        let Some((job, track)) = self.job_for(of, &place) else {
            return RunIn::Wait;
        };
        if item.prod() && !self.prod_confirmed(&item) {
            if !self
                .armed
                .confirm(format!("ply {} {}", job.title, place.key()))
            {
                self.status
                    .push("prod: Enter again within 3 s to launch in Ply".into());
                return RunIn::Wait;
            }
        } else {
            self.armed.clear();
        }
        self.prod_ok = None;
        self.remember(key.clone(), &place);
        self.policy_once.remove(&key);
        let title = job.title.clone();
        self.status.push(format!("{title}: starting in Ply…"));
        self.spawn_with(ply, Target::Status, wake, move |r| Payload::PlyStarted {
            got: ply::start_noted(r, TOOL.log, &job),
            title,
            track,
        });
        RunIn::Started
    }

    /// Keep `place` as the one picked last for `key` (config `run_places`).
    fn remember(&mut self, key: String, place: &ply::Place) {
        let v = place.key();
        if self.places.get(&key) == Some(&v) {
            return;
        }
        self.places.insert(key.clone(), v.clone());
        crate::config::try_update(|c| {
            c.run_places.insert(key, v);
        });
    }

    /// A tab Pluck started (its detail, `PLY_ID | index`; 3.49.0: no row of
    /// its own any more, reached from its Run row by `Ctrl+o`).
    fn ply_run(&self, id: u64) -> Option<&PlyRun> {
        (id & PLY_ID != 0 && id != INFO_ID)
            .then(|| self.ply_runs.get((id & !PLY_ID) as usize))
            .flatten()
    }

    /// Re-read `ply ls --json` every `inply::POLL` while one runs.
    fn poll_ply(&mut self, wake: &Waker) {
        if self.polling
            || !self.ply_runs.iter().any(PlyRun::running)
            || self.ply_poll.is_some_and(|t| t.elapsed() < inply::POLL)
        {
            return;
        }
        let Some(ply) = self.ply.clone() else {
            return;
        };
        self.polling = true;
        self.ply_poll = Some(Instant::now());
        self.spawn_with(ply, Target::Status, wake, |r| {
            Payload::PlyPoll(ply::list(r, TOOL.log))
        });
    }

    /// `Ctrl+k` on a "Running in Ply" row: `ply close-pane` for its pane
    /// (SIGHUP), once `ls` shows it is still ours; on Ply 2.8.0 or later
    /// with `--session` and `--title`, so Ply checks it too. The version
    /// is the probe's, or asked first when the probe has aged out. The
    /// footer line.
    fn stop_ply(&mut self, id: u64, wake: &Waker) -> Option<String> {
        let i = (id & !PLY_ID) as usize;
        let ply = self.ply.clone()?;
        let r = self.ply_runs.get_mut(i)?;
        if r.state == ply::PaneState::Gone {
            return Some(format!("{}: it has ended", r.title));
        }
        if r.running() && r.stop_at.is_some() && r.kludge_stop.is_some() {
            return Some(format!(
                "{}: stopping… (Kludge is stopping the apps; Pluck sends nothing more)",
                r.title
            ));
        }
        if r.running() && r.stop_at.is_some() {
            return Some(format!(
                "{}: stopping… (SIGHUP sent; Pluck sends nothing more)",
                r.title
            ));
        }
        // Kludge 8.19.1's one tab: `kludge debug … --stop`, which stops
        // the launch from anywhere and waits for Issei's `down`.
        if let Some(stop) = r.kludge_stop.clone() {
            let Some((_, kludge)) = self.kludge.clone() else {
                return Some(format!("{}: Kludge is not installed", r.title));
            };
            r.stop_at = Some(Instant::now());
            let (title, session, pane) = (r.title.clone(), r.session.clone(), r.pane);
            let age = r.since.elapsed();
            self.ply_poll = None;
            self.spawn_with(kludge, Target::Status, wake, move |k| {
                let got = debug::stop_one_tab(
                    k,
                    &*ply,
                    TOOL.log,
                    (&title, &session, pane),
                    &stop,
                    age,
                    debug::StopWaits::default(),
                );
                Payload::DebugNote {
                    note: inply::Note::Stopped(got),
                    title,
                }
            });
            return Some("stopping…".into());
        }
        r.stop_at = Some(Instant::now());
        let (session, pane, title) = (r.session.clone(), r.pane, r.title.clone());
        let known = self.ply_probe.version();
        self.ply_poll = None;
        self.spawn_with(ply, Target::Status, wake, move |rn| {
            let v = known.unwrap_or_else(|| ply::ask_version(rn, TOOL.log));
            let checked = v.is_some_and(|v| v >= ply::CHECKS);
            Payload::Status(ply::close(rn, TOOL.log, &session, pane, &title, checked))
        });
        Some("stopping…".into())
    }

    /// `Ctrl+p` on a project's or a profile's row: its next launch's
    /// one-off env policy, round the three and back to the apps' own. The
    /// footer line.
    pub fn cycle_policy(&mut self, id: u64) -> Option<String> {
        let n = self.node_index(id)?;
        let item = row_key(&self.nodes[n].item)?;
        if !self.at_least(POLICY) {
            return Some(POLICY_NEWER.into());
        }
        let next = match self.policy_once.get(&item).map(String::as_str) {
            None => Some(POLICIES[0]),
            Some(p) => POLICIES
                .iter()
                .position(|x| *x == p)
                .and_then(|i| POLICIES.get(i + 1))
                .copied(),
        };
        Some(match next {
            Some(p) => {
                self.policy_once.insert(item, p.to_string());
                format!("next launch: --env-policy {p} (Ctrl+p again for the next one)")
            }
            None => {
                self.policy_once.remove(&item);
                "next launch: each app's own env policy".into()
            }
        })
    }

    /// Enter on an env policy choice: `app set … --env-policy p --json`.
    /// The footer line.
    pub fn set_policy(&mut self, n: usize, wake: &Waker) -> Option<String> {
        let Item::PolicyPick { slug, id, policy } = self.nodes.get(n)?.item.clone() else {
            return None;
        };
        if !self.at_least(POLICY) {
            return Some(POLICY_NEWER.into());
        }
        let args = s(&["app", "set", &slug, &id, "--env-policy", &policy, "--json"]);
        self.spawn(Target::Status, wake, move |r| {
            Payload::PolicySet(
                call(r, &args, LIST_TIMEOUT).and_then(|t| read(&args, parse::app_policy(&t))),
            )
        });
        Some(format!("setting {id}'s env policy to {policy}…"))
    }

    /// The app of `slug`, `id` as `list` said last.
    fn app(&self, slug: &str, id: &str) -> Option<&parse::App> {
        self.projects
            .iter()
            .find(|p| p.slug == slug)?
            .apps
            .iter()
            .find(|a| a.id == id)
    }

    /// A Run row's hint: what it is, then the env policy its launch will
    /// use (its one-off one, or the project's apps'; 1.8.0).
    fn launch_hint(&self, item: &Item, base: &str) -> String {
        if !self.at_least(POLICY) {
            return base.to_string();
        }
        if let Some(p) = row_key(item).and_then(|k| self.policy_once.get(&k)) {
            return format!("{base} · env policy {p} (one-off)");
        }
        let project = match item {
            Item::RunProject { slug } => self.projects.iter().find(|p| &p.slug == slug),
            _ => None,
        };
        match project.and_then(Project::policy) {
            Some(p) => format!("{base} · env policy {p}"),
            None => base.to_string(),
        }
    }
}

/// What a detail view runs on a thread: its text, or why not.
type DetailJob = Box<dyn FnOnce(&dyn Runner) -> Result<String, String> + Send>;

/// `env show <slug> [--app a --env e] [--reveal] --json`.
fn env_show_args(slug: &str, one: Option<(&str, &str)>, reveal: bool) -> Vec<String> {
    let mut a = s(&["env", "show", slug]);
    if let Some((app, env)) = one {
        a.extend(s(&["--app", app, "--env", env]));
    }
    if reveal {
        a.push("--reveal".into());
    }
    a.push("--json".into());
    a
}

/// The value of `part`/`key` in a revealed answer; never Issei's mask.
fn find_value(list: Vec<EnvEntry>, part: &str, key: &str) -> Result<String, String> {
    super::env::find_value(list, part, key, "Issei", "the project")
}

fn empty_line(item: &Item) -> &'static str {
    match item {
        Item::Projects | Item::Env => "no projects: issei add <path> onboards one",
        Item::Run => "no profiles or projects",
        Item::Restore => "nothing to restore: no run was left open",
        Item::Project { .. } | Item::RunProject { .. } => "no apps",
        Item::EnvName { .. } => "no apps",
        Item::EnvApp { .. } => "no keys (Ctrl+n adds one)",
        Item::Stories => "no stories",
        Item::Lint => "no findings",
        Item::Sessions { .. } => super::kludge::NO_SESSION,
        Item::Places { .. } => "nowhere to run it",
        _ => "nothing here",
    }
}

/// A project's keys, edited in the panel's search field.
impl KeyEditor for IsseiSource {
    fn edit_hint(&self, naming: bool) -> Option<String> {
        if let Some(w) = &self.work_edit {
            return Some(match &w.at {
                WorkAt::Token(which) => {
                    format!("Type {} (hidden, sent on stdin), then Enter", which.words())
                }
                WorkAt::Setting {
                    label,
                    hidden: true,
                    ..
                } => format!("Type {label} (hidden, sent on stdin), then Enter"),
                WorkAt::Setting { label, key, .. } => format!("{label} ({key}), then Enter"),
            });
        }
        let e = self.edit.as_ref()?;
        let AppEnv { slug, env, app } = &e.at;
        let new = if e.new { "new " } else { "" };
        Some(if naming {
            format!("Name the new key of {app} ({slug} {env}), then Enter")
        } else {
            format!("Value of {new}{} ({slug} {app} {env}), then Enter", e.key)
        })
    }

    fn edit_secret(&self) -> Option<bool> {
        if let Some(w) = &self.work_edit {
            return Some(w.secret);
        }
        self.edit.as_ref().map(|e| e.secret)
    }

    /// A work edit's secret is the setting's kind, not a choice.
    fn secret_fixed(&self) -> bool {
        self.work_edit.is_some()
    }

    fn take_edit_value(&mut self) -> Option<Result<String, String>> {
        self.receive();
        if self.work_edit.is_some() {
            return super::env::take_value(&mut self.work_edit);
        }
        super::env::take_value(&mut self.edit)
    }

    fn name_edit(&mut self, name: &str) -> Result<(), String> {
        self.edit.as_mut().ok_or("nothing being added")?.name(name)
    }

    fn toggle_edit_secret(&mut self) {
        if self.work_edit.is_some() {
            return;
        }
        if let Some(e) = self.edit.as_mut() {
            e.secret = !e.secret;
        }
    }

    fn cancel_edit(&mut self) {
        self.edit = None;
        self.work_edit = None;
    }

    /// Enter in the value field: `env set <slug> <app> <env> <KEY>` with
    /// the value on stdin; `--secret` / `--plain` only when `Ctrl+s`
    /// changed the flag (they set it in every env of the app; a new key
    /// is otherwise flagged by its name). The footer line.
    fn save_edit(&mut self, value: &str, wake: &Waker) -> Option<String> {
        if let Some(w) = self.work_edit.take() {
            return Some(self.save_work_edit(w, value, wake));
        }
        let e = self.edit.take()?;
        if e.key.is_empty() {
            return None;
        }
        let AppEnv { slug, env, app } = e.at;
        let mut args = s(&["env", "set", &slug, &app, &env, &e.key]);
        if e.secret != e.was_secret {
            args.push(if e.secret { "--secret" } else { "--plain" }.into());
        }
        // 1.6.0 answers in JSON (its errors stay text on stderr).
        let json = self.at_least(OWNER_AWARE);
        if json {
            args.push("--json".into());
        }
        let input = value.as_bytes().to_vec();
        let key = e.key.clone();
        self.spawn(Target::Status, wake, move |r| {
            let got = call_in(r, &args, &input, LIST_TIMEOUT);
            Payload::Saved {
                slug,
                status: match got {
                    Ok(t) => json
                        .then(|| parse::set_said(&t))
                        .flatten()
                        .or_else(|| parse::said(&t))
                        .unwrap_or_else(|| format!("saved {key}")),
                    Err(e) => key_failed(&key, &e),
                },
            }
        });
        Some(format!("saving {}…", e.key))
    }

    /// `Ctrl+n` in an app's keys (or on an app in an env): a new key of
    /// that app in that env.
    fn begin_new(&mut self, path: &[usize], row: Option<u64>) -> bool {
        let level = self.resolve(path).map(|n| self.nodes[n].item.clone());
        let at_row = row.and_then(|id| self.node_of(id)).map(|n| n.item.clone());
        let target = match (level, at_row) {
            (Some(Item::EnvApp { slug, env, app }), _) => Some((slug, env, app)),
            (
                Some(Item::EnvName { .. }),
                Some(Item::EnvApp { slug, env, app } | Item::EnvKey { slug, env, app, .. }),
            ) => Some((slug, env, app)),
            _ => None,
        };
        let Some((slug, env, app)) = target else {
            return false;
        };
        self.edit_seq += 1;
        self.edit = Some(KeyEdit::fresh(AppEnv { slug, env, app }, self.edit_seq));
        true
    }

    /// `Ctrl+e` under a project in Env: fetch its values revealed, or
    /// mask them again (the real values are dropped). The footer line.
    fn toggle_env_reveal(&mut self, path: &[usize], wake: &Waker) -> Option<String> {
        let slug = self.env_scope(path)?;
        if !self.env.has(&slug) {
            return None;
        }
        if self.env.revealing() == Some(slug.as_str()) {
            self.unreveal();
            return Some("values hidden".into());
        }
        self.unreveal();
        self.env.start_reveal(&slug, ISSEI_MASK);
        let args = env_show_args(&slug, None, true);
        self.spawn(Target::EnvValues, wake, move |r| Payload::Values {
            entries: call(r, &args, LIST_TIMEOUT).and_then(|t| read(&args, parse::env_entries(&t))),
            slug,
        });
        Some("revealing…".into())
    }

    /// `Ctrl+Backspace` on a key: a second press within 3 s deletes it
    /// (`env unset`). The footer line.
    fn delete_key(&mut self, id: u64, wake: &Waker) -> Option<String> {
        let Item::EnvKey {
            slug,
            env,
            app,
            key,
            ..
        } = self.node_of(id)?.item.clone()
        else {
            return None;
        };
        if !self
            .armed
            .confirm(format!("unset {slug} {app} {env} {key}"))
        {
            return Some(format!("Ctrl+Backspace again within 3 s to delete {key}"));
        }
        let mut args = s(&["env", "unset", &slug, &app, &env, &key]);
        let json = self.at_least(OWNER_AWARE);
        if json {
            args.push("--json".into());
        }
        self.spawn(Target::Status, wake, move |r| {
            let got = call(r, &args, LIST_TIMEOUT);
            Payload::Saved {
                slug,
                status: match got {
                    Ok(t) => json
                        .then(|| parse::unset_said(&t))
                        .flatten()
                        .or_else(|| parse::said(&t))
                        .unwrap_or_else(|| format!("deleted {key}")),
                    Err(e) => key_failed(&key, &e),
                },
            }
        });
        Some("deleting…".into())
    }
}

impl Source for IsseiSource {
    fn id(&self) -> SourceId {
        SourceId::Issei
    }

    fn name(&self) -> &str {
        NAME
    }

    fn sections(&self) -> &[&str] {
        &[]
    }

    /// Root search: the projects' apps and the stories loaded so far.
    fn rows(&self, _section: usize, query: &str) -> Vec<Row> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for item in [Item::Projects, Item::Stories] {
            if let Some(n) = self.find(&item) {
                let mut path = vec![self.nodes[n].text.clone()];
                self.search(n, &q, &mut path, &mut out);
            }
        }
        out
    }

    fn activate(&self, row: &Row) -> Action {
        match row {
            Row::Node {
                source: SourceId::Issei,
                child: Some(i),
                ..
            } => Action::Descend(*i),
            Row::Node {
                source: SourceId::Issei,
                id,
                ..
            } if *id == INFO_ID => Action::Nothing,
            Row::Node {
                source: SourceId::Issei,
                id,
                ..
            } if id & ERROR_ID != 0 => Action::Detail(*id),
            Row::Node {
                source: SourceId::Issei,
                id,
                ..
            } if self.ply_run(*id).is_some() => Action::Detail(*id),
            Row::Node {
                source: SourceId::Issei,
                id,
                ..
            } if id & TYPED_ID != 0 => match &self.typed {
                Some((n, c)) if *n as u64 == id & !TYPED_ID => Action::Issei(Op::RunTyped {
                    of: self.picker_of(*n),
                    place: c.place.clone(),
                }),
                _ => Action::Nothing,
            },
            Row::Node {
                source: SourceId::Issei,
                id,
                ..
            } if self.nodes.contains(*id as usize) => self.activate_node(*id as usize),
            _ => Action::Nothing,
        }
    }

    fn is_tree(&self) -> bool {
        true
    }

    fn rows_at(&self, path: &[usize], _section: usize, query: &str) -> Vec<Row> {
        let Some(n) = self.resolve(path) else {
            return vec![Self::info("loading…", INFO_ID)];
        };
        let q = query.trim();
        if q.is_empty() {
            return self.level_rows(n);
        }
        let mut out = Vec::new();
        // Stories (3.26.0): a Jira key not stored is `Add story KEY`, an
        // `@who` is `Find @who's open Jira issues`, first.
        if self.nodes[n].item == Item::Stories {
            out.extend(self.story_rows(n, q));
        }
        // The Token level: what is typed is Test's KEY.
        if self.nodes[n].item == Item::Token
            && let Some(&t) = self
                .kids_of(n)
                .and_then(|k| k.iter().find(|&&c| self.nodes[c].item == Item::TokenTest))
        {
            let mut row = self.row(t, None, String::new());
            if let Row::Node { text, hint, .. } = &mut row {
                *text = format!("Test with {q}");
                *hint = format!("issei token test {q}");
            }
            out.push(row);
        }
        let lower = q.to_lowercase();
        self.search(n, &lower, &mut Vec::new(), &mut out);
        // 3.33.0: your Jira issues that match, after the stored ones.
        if self.nodes[n].item == Item::Stories {
            let mine = self.mine_rows(n, Some(&lower));
            self.before_help(&mut out, mine);
        }
        // A picker: the session named as typed (a new one when no session
        // has that name).
        if let Some((at, c)) = &self.typed
            && *at == n
        {
            out.push(Row::Node {
                source: SourceId::Issei,
                text: c.text.clone(),
                hint: c.hint.clone(),
                tag: String::new(),
                id: TYPED_ID | n as u64,
                child: None,
                dim: false,
            });
        }
        out
    }

    fn crumbs(&self, path: &[usize]) -> Vec<String> {
        let mut v = vec![NAME.to_string()];
        let mut at = 0;
        for &i in path {
            let Some(c) = self.child(at, i) else {
                break;
            };
            v.push(self.nodes[c].text.clone());
            at = c;
        }
        v
    }

    fn detail(&self, id: u64) -> Option<Detail> {
        if id == INFO_ID {
            return None;
        }
        if let Some(r) = self.ply_run(id) {
            return Some(Detail {
                title: format!("{} (in Ply)", r.title),
                body: Body::Text {
                    text: r.text(self.can_focus()),
                    truncated: false,
                },
            });
        }
        if id & ERROR_ID == 0 && id & RUN_ID != 0 {
            return self.run_detail(self.node_index(id)?);
        }
        if id & ERROR_ID != 0 {
            let n = (id & !ERROR_ID) as usize;
            let Kids::Lazy(Load::Failed(e)) = &self.nodes.get(n)?.kids else {
                return None;
            };
            return Some(Detail {
                title: format!("{} failed", self.nodes[n].text),
                body: Body::Failed(e.clone()),
            });
        }
        let node = self.nodes.get(id as usize)?;
        let local = |t: String| Body::Text {
            text: t,
            truncated: false,
        };
        let body = match &node.item {
            Item::App { slug, id: app } | Item::AppDetails { slug, id: app } => {
                let p = self.projects.iter().find(|p| &p.slug == slug)?;
                let a = p.apps.iter().find(|a| &a.id == app)?;
                local(a.text(p, self.home.as_deref()))
            }
            Item::Finding { text } => local(text.clone()),
            Item::Sync { slug, app } => local(self.sync_text(slug, app)?),
            Item::Make { slug, target } => local(self.make_text(slug, target)?),
            Item::TokenStatus => match self.token_status.as_ref()? {
                Ok(st) => local(st.text()),
                Err(e) => Body::Failed(e.clone()),
            },
            Item::OpenRun { run, .. } => {
                let r = self
                    .restore_plan
                    .as_ref()?
                    .runs
                    .iter()
                    .find(|r| r.run == *run)?;
                local(r.text(self.home.as_deref(), &self.restore_failed()))
            }
            _ => match self.details.get(&id) {
                None | Some(DetailState::Loading) => Body::Loading,
                Some(DetailState::Ready(t)) => local(t.clone()),
                Some(DetailState::Failed(e)) => Body::Failed(e.clone()),
            },
        };
        let title = match &node.item {
            Item::Doctor => "issei doctor".into(),
            Item::Help { verb: Some(v) } => format!("issei {v} --help"),
            Item::Help { verb: None } => "issei --help".into(),
            Item::Story { key, .. } => format!("issei story show {key}"),
            Item::AppDetails { slug, id } => format!("{slug} · {id}"),
            Item::TokenStatus => "issei token".into(),
            Item::TokenTest if self.test_key.is_empty() => "issei token test".into(),
            Item::TokenTest => format!("issei token test {}", self.test_key),
            _ => node.text.clone(),
        };
        Some(Detail { title, body })
    }

    fn on_open(&mut self) {
        self.receive();
        self.used = Instant::now();
        self.reset(FRESH);
        self.ply_probe.age(FRESH);
        // Shown again at Stories: your Jira issues are fetched again.
        self.mine.want = true;
        // 3.56.0: a Rust side not ready is asked again (an install made
        // since clears the line without a restart).
        self.native_reask(Instant::now());
    }

    fn visit(&mut self, path: &[usize], query: &str, wake: &Waker) {
        self.receive();
        self.used = Instant::now();
        self.ask_version(wake);
        // Kludge's version, once per run (Shift+Enter's gate, 3.25.0).
        self.ask_kludge(wake);
        // 3.56.0: what the Rust side of a native app needs, once per run.
        self.ask_native(wake);
        self.ply_probe.ask(self.ply.clone(), TOOL.log, wake);
        self.poll_ply(wake);
        let mut n = 0;
        for &i in path {
            self.ensure(n, wake);
            let Some(c) = self.child(n, i) else {
                return;
            };
            n = c;
        }
        // Leaving a project's keys masks them again.
        if let Some(p) = self.env.revealing().map(str::to_string)
            && self.env_scope(path).as_ref() != Some(&p)
        {
            self.unreveal();
        }
        let entered = self.last_level != Some(n);
        // The Ply sessions are listed afresh each time the level is entered.
        if self.last_level != Some(n) {
            self.last_level = Some(n);
            if matches!(
                self.nodes[n].item,
                Item::Sessions { .. } | Item::Places { .. }
            ) && !matches!(self.nodes[n].kids, Kids::Lazy(Load::Loading))
            {
                self.nodes[n].kids = Kids::Lazy(Load::Idle);
            }
        }
        // A name typed at a picker: its row. At Token: Test's KEY.
        let q = query.trim();
        if self.nodes[n].item == Item::Token {
            self.test_key = q.to_string();
        }
        if self.nodes[n].item == Item::Stories {
            self.story_typed(q);
        }
        self.typed = match self.picked.get(&n) {
            Some((sessions, at)) if !q.is_empty() => {
                ply::typed_choice(q, sessions, at).map(|c| (n, c))
            }
            _ => None,
        };
        let idle = matches!(self.nodes[n].kids, Kids::Lazy(Load::Idle));
        self.ensure(n, wake);
        // 3.33.0: your Jira issues, each time Stories is entered or lists
        // again (never per keypress).
        if self.nodes[n].item == Item::Stories {
            let started = idle && matches!(self.nodes[n].kids, Kids::Lazy(Load::Loading));
            if entered || started {
                self.mine.want = true;
            }
            self.ask_mine(wake);
        }
    }

    fn visit_root(&mut self, _query: &str, wake: &Waker) {
        self.receive();
        self.ask_version(wake);
        for item in [Item::Projects, Item::Stories] {
            if let Some(n) = self.find(&item) {
                self.ensure(n, wake);
            }
        }
    }

    fn reload(&mut self, path: &[usize]) {
        let Some(n) = self.resolve(path) else {
            return;
        };
        self.idle_below(n);
        if n == 0 {
            self.version = Version::Unknown;
        }
        self.details.clear();
        self.status.push("reloading…".into());
    }

    fn open_detail(&mut self, id: u64, wake: &Waker) {
        if id & (ERROR_ID | RUN_ID | PLY_ID) != 0 || self.details.contains_key(&id) {
            return;
        }
        let Some(node) = self.nodes.get(id as usize) else {
            return;
        };
        let item = node.item.clone();
        if item.gated()
            && matches!(item, Item::Story { .. } | Item::Doctor | Item::TokenTest)
            && let Some(Err(e)) = self.version_ok()
        {
            self.details.insert(id, DetailState::Failed(e));
            return;
        }
        let home = self.home.clone();
        let job: DetailJob = match item {
            Item::Story { key, .. } => Box::new(move |r| {
                let args = s(&["story", "show", &key, "--json"]);
                call(r, &args, LIST_TIMEOUT)
                    .and_then(|t| read(&args, parse::story(&t)))
                    .map(|st| st.text(home.as_deref()))
            }),
            Item::Doctor => Box::new(|r| {
                let args = s(&["doctor", "--json"]);
                call(r, &args, DOCTOR_TIMEOUT).and_then(|t| read(&args, parse::doctor_text(&t)))
            }),
            // Exit 1 still prints the object (`ok: false`, its `error`).
            Item::TokenTest => {
                let mut args = s(&["token", "test"]);
                if !self.test_key.is_empty() {
                    args.push(self.test_key.clone());
                }
                args.push("--json".into());
                Box::new(move |r| {
                    call_stdout(r, &args, TOKEN_TIMEOUT)
                        .map_err(|e| token::line(&e))
                        .and_then(|t| read(&args, token::test_text(&t)))
                })
            }
            Item::Help { verb } => Box::new(move |r| {
                let mut args: Vec<String> = verb.map(|v| vec![v.to_string()]).unwrap_or_default();
                args.push("--help".into());
                call(r, &args, LIST_TIMEOUT).map(|t| cli::strip_ansi(&t))
            }),
            _ => return,
        };
        self.details.insert(id, DetailState::Loading);
        self.spawn(Target::Detail(id), wake, move |r| Payload::Text(job(r)));
    }

    fn take_status(&mut self) -> Option<String> {
        self.receive();
        self.status.pop()
    }

    fn take_preselect(&mut self, path: &[usize]) -> Option<usize> {
        let n = self.resolve(path)?;
        match self.preselect {
            Some((at, row)) if at == n => {
                self.preselect = None;
                Some(row)
            }
            _ => None,
        }
    }

    /// Revealed values and an edit do not outlive the panel.
    fn on_hide(&mut self) {
        self.unreveal();
        self.edit = None;
        self.work_edit = None;
    }

    fn sweep(&mut self, now: Instant, held: &InUse) {
        self.sweep_at(now, held);
    }

    fn compact(&mut self, held: &InUse) {
        self.compact_if_grown(held);
    }

    fn forget_values(&mut self) {
        self.forget_env();
    }

    fn on_tuck(&mut self) {
        self.unreveal();
    }

    fn take_handoff(&mut self) -> bool {
        std::mem::take(&mut self.handed_off)
    }

    /// A story or the doctor's report is fetched again next time.
    fn close_detail(&mut self, id: u64) {
        if id & (ERROR_ID | RUN_ID) == 0
            && self.node_of(id).is_some_and(|n| {
                matches!(n.item, Item::Story { .. } | Item::Doctor | Item::TokenTest)
            })
        {
            self.details.remove(&id);
        }
    }

    /// Ctrl+c in a debug tab's detail on the editor route (3.47.0): the
    /// VS Code attach configurations to paste, alone; otherwise the
    /// panel copies the detail's text.
    fn copy_detail(&mut self, id: u64, _wake: &Waker) -> Option<String> {
        let paste = self.ply_run(id)?.attach.as_ref()?.paste.clone()?;
        Some(match crate::paste::copy_text(&paste, true) {
            Ok(()) => "copied the attach configurations (paste them into .vscode/launch.json \
                       \"configurations\")"
                .into(),
            Err(e) => e,
        })
    }

    fn detail_keys(&self, id: u64) -> Vec<String> {
        let m = MOD_LABEL;
        if let Some(r) = self.ply_run(id) {
            let mut v = match r.state {
                ply::PaneState::Running { .. } => vec![format!("{m}k stop (SIGHUP)")],
                ply::PaneState::Held { .. } => vec![format!("{m}k close its tab")],
                ply::PaneState::Gone => Vec::new(),
            };
            if r.reachable() && self.can_focus() {
                v.insert(0, format!("{m}g go to it"));
            }
            return v;
        }
        let Some(n) = self.node_index(id) else {
            return Vec::new();
        };
        let item = &self.nodes[n].item;
        if id & RUN_ID != 0 {
            let Some(r) = self.runs.get(item) else {
                return Vec::new();
            };
            if r.running() {
                return vec![format!("{m}k stop")];
            }
            if lock(&r.out).needs_force {
                return vec![format!("{m}Enter launch with --force")];
            }
            return match item {
                Item::Story { .. } => vec![format!("{m}Enter prep again")],
                Item::Launch { .. } | Item::Profile { .. } => {
                    vec![format!("{m}Enter launch again")]
                }
                _ => Vec::new(),
            };
        }
        match item {
            Item::Story { .. } if self.at_least(debug::ISSEI_DEBUG) => {
                vec![format!("{m}Enter branch in Kludge's Git tab")]
            }
            Item::Story { .. } => vec![format!("{m}Enter prep branches")],
            _ => Vec::new(),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
