//! Kludge (3.7.0, plan `docs/plans/pluck-kludge.md`): Kludge's command-line
//! quick access as nested menus. "i dont mean to replace commandline but
//! sometimes it is useful to have a menu driven thing."
//!
//! ```text
//! Kludge
//!   Profile: local      the profile HTTP and Cloud verbs use (`--profile`)
//!   HTTP                Tokens, the collections tree (`http ls`), Help
//!   Notes               text / related search, the category tree, Help
//!   Code index (kg)     the verbs of `kg --help`: Search … Index, Help
//!   Cloud               Login, Logout, S3, DynamoDB, Valkey, Vault, Help
//!   DB                  `db list`, Help
//!   Help, Open Kludge
//! ```
//!
//! Every call runs `kludge` (found like Tatami) on a thread, never through
//! a shell, with a timeout, and is logged as verb, exit code and time;
//! its output (which can hold secrets) never is. Levels load when first
//! shown and are kept for this open of the source (`Ctrl+r` reloads).
//! Query levels (Code search, note search) run their verb on the typed
//! text, debounced, killing the call they replace. Everything is
//! read-only except what the user asks for explicitly: `Ctrl+Enter` sends,
//! indexes or opens a terminal; Login, Logout and token fetches.
//!
//! The tree is an arena of nodes; a row's `id` is its node's index, so a
//! detail view, a copy or a key can find what the row stands for.

mod parse;

use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::{Action, Body, Detail, Source, SourceId, Waker};
use crate::app::Row;
use crate::command::{self, Failure, Output};
use crate::platform::MOD_LABEL;

/// The root entry, the breadcrumb's first crumb, the root-search prefix.
pub const NAME: &str = "Kludge";
/// Rows of the top level (`top()`), for sizing the panel before it shows.
pub const TOP_ROWS: usize = 8;
/// Listings and shows.
const LIST_TIMEOUT: Duration = Duration::from_secs(5);
/// A verb that embeds the query loads the bundled model on its first
/// call in this process run.
const EMBED_FIRST: Duration = Duration::from_secs(30);
const EMBED_LATER: Duration = Duration::from_secs(10);
/// Most output kept from one call; past it the detail says `… truncated`.
pub const CAP: usize = 1024 * 1024;
/// What the root search loaded (HTTP requests, note titles) is reused
/// this long; a level loaded longer ago is loaded again on the next open.
const FRESH: Duration = Duration::from_secs(60);
pub const NOTES_DEBOUNCE: Duration = Duration::from_millis(300);
pub const KG_DEBOUNCE: Duration = Duration::from_millis(400);
/// An error row's id: this bit plus the failed group's node.
const ERROR_ID: u64 = 1 << 63;
/// A dim note (loading…, what to type): nothing to open.
pub const INFO_ID: u64 = u64::MAX;

/// Runs `kludge args…`: the real binary, or a fake in tests.
pub trait Runner: Send + Sync {
    fn run(
        &self,
        args: &[String],
        timeout: Duration,
        cancel: Option<&AtomicBool>,
    ) -> (Option<i32>, Result<Output, Failure>);
}

struct Bin(PathBuf);

impl Runner for Bin {
    fn run(
        &self,
        args: &[String],
        timeout: Duration,
        cancel: Option<&AtomicBool>,
    ) -> (Option<i32>, Result<Output, Failure>) {
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        command::run_with(&self.0, &a, timeout, cancel, CAP)
    }
}

/// The first `kludge` that `is_exe` accepts among `$PATH`, `~/.local/bin`,
/// `/opt/homebrew/bin` and `/usr/local/bin` (launchd's PATH is minimal).
pub fn find_binary(
    path_var: Option<&OsStr>,
    home: Option<&Path>,
    is_exe: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = path_var
        .map(|p| std::env::split_paths(p).map(|d| d.join("kludge")).collect())
        .unwrap_or_default();
    if let Some(h) = home {
        candidates.push(h.join(".local/bin/kludge"));
    }
    candidates.push(PathBuf::from("/opt/homebrew/bin/kludge"));
    candidates.push(PathBuf::from("/usr/local/bin/kludge"));
    candidates.into_iter().find(|c| is_exe(c))
}

/// The `kludge` CLI, looked up once per run. None off macOS.
pub fn detect() -> Option<PathBuf> {
    static BIN: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    BIN.get_or_init(|| {
        if !cfg!(target_os = "macos") {
            return None;
        }
        let home = directories::BaseDirs::new().map(|d| d.home_dir().to_path_buf());
        let found = find_binary(
            std::env::var_os("PATH").as_deref(),
            home.as_deref(),
            command::is_executable,
        );
        match &found {
            Some(p) => say!("kludge: found {}", p.display()),
            None => say!(
                "kludge: no kludge CLI in PATH, ~/.local/bin, /opt/homebrew/bin or /usr/local/bin; \
                 the Kludge source is off"
            ),
        }
        found
    })
    .clone()
}

/// The `kg` verbs whose output goes straight into a detail view.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RunVerb {
    Show,
    Why,
    Neighbourhood,
    Links,
}

impl RunVerb {
    pub fn word(self) -> &'static str {
        match self {
            RunVerb::Show => "show",
            RunVerb::Why => "why",
            RunVerb::Neighbourhood => "neighbourhood",
            RunVerb::Links => "links",
        }
    }
}

/// A level whose rows come from running a verb on the typed text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum QueryKind {
    NotesText,
    NotesRelated,
    KgSearch,
    KgSymbol,
    /// `kg show/why/neighbourhood/links <typed>`: one row, Enter runs it.
    Run(RunVerb),
}

impl QueryKind {
    fn prompt(self) -> &'static str {
        match self {
            QueryKind::NotesText => "type to search the notes' text",
            QueryKind::NotesRelated => "type to search the notes by meaning",
            QueryKind::KgSearch => "type to search the code index",
            QueryKind::KgSymbol => "type a symbol name",
            QueryKind::Run(RunVerb::Show) => "type a symbol or repo:path#symbol, then Enter",
            QueryKind::Run(RunVerb::Why) => "type a symbol or repo:path#symbol, then Enter",
            QueryKind::Run(RunVerb::Neighbourhood) => "type a question, then Enter",
            QueryKind::Run(RunVerb::Links) => "type repo:path#symbol or repo:path, then Enter",
        }
    }

    fn debounce(self) -> Duration {
        match self {
            QueryKind::NotesText | QueryKind::NotesRelated => NOTES_DEBOUNCE,
            _ => KG_DEBOUNCE,
        }
    }

    /// The call for `q`.
    fn args(self, q: &str) -> Vec<String> {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        match self {
            QueryKind::NotesText => v(&["notes", "search", q, "--json"]),
            QueryKind::NotesRelated => v(&["notes", "search", q, "--related", "--json"]),
            QueryKind::KgSearch => v(&["kg", "search", q, "--k", "20", "--json"]),
            QueryKind::KgSymbol => v(&["kg", "symbol", q, "--json"]),
            QueryKind::Run(verb) => parse::run_args(verb, q),
        }
    }

    /// It embeds the query (the first call loads the model).
    fn embeds(self) -> bool {
        matches!(
            self,
            QueryKind::NotesRelated | QueryKind::KgSearch | QueryKind::Run(RunVerb::Neighbourhood)
        )
    }
}

/// What a node stands for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    Top,
    ProfileMenu,
    /// Use Kludge's own `[profiles] active` (config `kludge_profile` empty).
    ProfileFollow,
    Profile(String),
    Http,
    Folder,
    Request {
        path: String,
    },
    Tokens,
    FetchAll,
    Token {
        path: String,
    },
    Notes,
    Category,
    Note {
        id: String,
    },
    Query(QueryKind),
    Kg,
    Hubs,
    Hub {
        root: String,
    },
    Deps,
    Dep {
        text: String,
    },
    Roots,
    Root {
        root: String,
    },
    IndexMenu,
    IndexAll,
    IndexRoot {
        root: String,
    },
    Hit {
        file: String,
        line: u32,
        show: Option<String>,
        snippet: String,
    },
    Run {
        verb: RunVerb,
        arg: String,
    },
    Cloud,
    Login,
    Logout,
    S3,
    Bucket {
        name: String,
    },
    S3Prefix {
        bucket: String,
        prefix: String,
    },
    S3Key {
        bucket: String,
        key: String,
    },
    Ddb,
    Table {
        name: String,
    },
    DynamoRow {
        json: String,
    },
    Valkey,
    ValkeyKey {
        key: String,
    },
    Vault,
    VaultPath {
        path: String,
    },
    Db,
    DbTable {
        raw: String,
    },
    Help {
        group: Option<&'static str>,
    },
    OpenKludge,
}

impl Item {
    /// Counted in a group's dim count (the things listed, not the menu's
    /// own rows).
    fn counts(&self) -> bool {
        matches!(
            self,
            Item::Request { .. }
                | Item::Note { .. }
                | Item::Hub { .. }
                | Item::Dep { .. }
                | Item::Root { .. }
                | Item::S3Key { .. }
                | Item::DynamoRow { .. }
                | Item::ValkeyKey { .. }
                | Item::VaultPath { .. }
                | Item::DbTable { .. }
        )
    }

    /// A subtree the count and the search skip (it repeats other rows).
    fn aside(&self) -> bool {
        matches!(self, Item::Tokens | Item::IndexMenu | Item::ProfileMenu)
    }
}

/// A token's expiry and where it came from (never the token).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TokenInfo {
    pub source: String,
    pub expires_at: i64,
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
    Query,
}

impl Built {
    pub fn leaf(text: &str, hint: &str, item: Item) -> Built {
        Built {
            text: text.into(),
            hint: hint.into(),
            item,
            kids: BuiltKids::Leaf,
        }
    }
    pub fn group(text: &str, hint: &str, item: Item, kids: Vec<Built>) -> Built {
        Built {
            text: text.into(),
            hint: hint.into(),
            item,
            kids: BuiltKids::Static(kids),
        }
    }
    pub fn lazy(text: &str, hint: &str, item: Item) -> Built {
        Built {
            text: text.into(),
            hint: hint.into(),
            item,
            kids: BuiltKids::Lazy,
        }
    }
    fn query(text: &str, kind: QueryKind) -> Built {
        Built {
            text: text.into(),
            hint: String::new(),
            item: Item::Query(kind),
            kids: BuiltKids::Query,
        }
    }
    fn help(group: Option<&'static str>) -> Built {
        let hint = match group {
            Some(g) => format!("kludge {g} --help"),
            None => "kludge --help".into(),
        };
        Built::leaf("Help", &hint, Item::Help { group })
    }
    pub fn kids_mut(&mut self) -> &mut Vec<Built> {
        if !matches!(self.kids, BuiltKids::Static(_)) {
            self.kids = BuiltKids::Static(Vec::new());
        }
        match &mut self.kids {
            BuiltKids::Static(k) => k,
            _ => unreachable!(),
        }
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
    Query,
}

#[derive(Clone, Debug)]
struct Node {
    text: String,
    hint: String,
    item: Item,
    kids: Kids,
}

/// A query level's state.
struct QueryState {
    /// What was typed, and when it last changed (the debounce).
    typed: String,
    changed: Instant,
    /// The query of the call running or done; its cancel flag.
    ran: Option<String>,
    cancel: Option<Arc<AtomicBool>>,
    /// The latest answer: its query and its rows (or the error).
    results: Option<(String, Result<Vec<usize>, String>)>,
}

enum DetailState {
    Loading,
    Ready(String, bool),
    Failed(String),
}

/// Something the panel does for a Kludge row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    /// Open `argv` in a terminal; `hold` keeps the window until Enter;
    /// `reload_cloud` drops the Cloud levels (a login changes them).
    Terminal {
        title: String,
        argv: Vec<String>,
        hold: bool,
        reload_cloud: bool,
    },
    /// Use this profile ("" = Kludge's active one); saved as config.
    SetProfile(String),
    Logout,
    FetchToken(String),
    FetchAll,
}

enum Target {
    Kids(usize),
    Detail(u64),
    Query { node: usize, q: String },
    Status,
}

/// `profile list`: (name, hint) per profile, and Kludge's active one.
type ProfileList = (Vec<(String, String)>, Option<String>);

enum Payload {
    Kids(Result<Vec<Built>, String>),
    Profiles(Result<ProfileList, String>),
    Text(Result<(String, bool), String>),
    Status(String),
    Tokens(Vec<(String, Result<TokenInfo, String>)>),
}

struct Done {
    epoch: u64,
    target: Target,
    payload: Payload,
}

pub struct KludgeSource {
    runner: Arc<dyn Runner>,
    bin: PathBuf,
    nodes: Vec<Node>,
    /// Config `kludge_profile` ("" = Kludge's active one).
    profile: String,
    /// Kludge's `[profiles] active` profile, once `profile list` ran.
    active: Option<String>,
    details: HashMap<u64, DetailState>,
    queries: HashMap<usize, QueryState>,
    tokens: HashMap<String, TokenInfo>,
    status: Vec<String>,
    /// Bumped when the profile changes or the tree resets: work started
    /// before is dropped when it comes back.
    epoch: u64,
    tx: Sender<Done>,
    rx: Receiver<Done>,
    /// A verb that embeds has run once (later calls get the short timeout).
    warm: Arc<AtomicBool>,
    pub debounce_scale: f32,
}

fn top() -> Built {
    let kg = vec![
        Built::query("Search", QueryKind::KgSearch),
        Built::query("Symbol", QueryKind::KgSymbol),
        Built::query("Show", QueryKind::Run(RunVerb::Show)),
        Built::query("Why", QueryKind::Run(RunVerb::Why)),
        Built::query("Neighbourhood", QueryKind::Run(RunVerb::Neighbourhood)),
        Built::query("Links", QueryKind::Run(RunVerb::Links)),
        Built::lazy("Hub", "kludge kg hub --all", Item::Hubs),
        Built::lazy("Deps", "kludge kg deps", Item::Deps),
        Built::lazy("Roots", "kludge kg roots", Item::Roots),
        Built::lazy("Index", "Ctrl+Enter runs kludge kg index", Item::IndexMenu),
        Built::help(Some("kg")),
    ];
    let cloud = vec![
        Built::leaf("Login", "kludge cloud check, in a terminal", Item::Login),
        Built::leaf("Logout", "kludge cloud logout", Item::Logout),
        Built::lazy("S3", "", Item::S3),
        Built::lazy("DynamoDB", "", Item::Ddb),
        Built::lazy("Valkey", "", Item::Valkey),
        Built::lazy("Vault", "", Item::Vault),
        Built::help(Some("cloud")),
    ];
    Built::group(
        NAME,
        "",
        Item::Top,
        vec![
            Built::lazy("Profile", "", Item::ProfileMenu),
            Built::lazy("HTTP", "", Item::Http),
            Built::lazy("Notes", "", Item::Notes),
            Built::group("Code index (kg)", "", Item::Kg, kg),
            Built::group("Cloud", "", Item::Cloud, cloud),
            Built::lazy("DB", "", Item::Db),
            Built::help(None),
            Built::leaf("Open Kludge", "kl, in a terminal", Item::OpenKludge),
        ],
    )
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// `http show` / `kg search` … : the words the log names a call by.
fn verb_of(args: &[String]) -> String {
    args.iter().take(2).cloned().collect::<Vec<_>>().join(" ")
}

/// Run one call: logged as verb, exit code and time (never its output).
fn call(
    runner: &dyn Runner,
    args: &[String],
    timeout: Duration,
    cancel: Option<&AtomicBool>,
) -> Result<Output, String> {
    let t = Instant::now();
    let (code, r) = runner.run(args, timeout, cancel);
    let ms = t.elapsed().as_millis();
    let verb = verb_of(args);
    match (&r, code) {
        (Err(Failure::Cancelled), _) => say!("kludge: {verb} cancelled after {ms} ms"),
        (Err(Failure::TimedOut), _) => say!("kludge: {verb} timed out after {ms} ms"),
        (_, Some(c)) => say!("kludge: {verb} exit {c} in {ms} ms"),
        (_, None) => say!("kludge: {verb} did not run ({ms} ms)"),
    }
    r.map_err(|f| match f {
        Failure::Exit(err) => parse::error_text(&err),
        Failure::TimedOut => format!("kludge {verb} did not answer in {} s", timeout.as_secs()),
        Failure::Cancelled => "cancelled".into(),
        Failure::Spawn(e) => format!("kludge: {e}"),
    })
}

/// A detail's text: stdout, or stderr when stdout is empty (Kludge prints
/// its `--help` on stderr).
fn text_of(o: Output) -> (String, bool) {
    let text = if o.text.trim().is_empty() {
        &o.stderr
    } else {
        &o.text
    };
    (parse::strip_ansi(text), o.truncated)
}

impl KludgeSource {
    pub fn new(bin: PathBuf) -> KludgeSource {
        KludgeSource::with_runner(Arc::new(Bin(bin.clone())), bin)
    }

    pub fn with_runner(runner: Arc<dyn Runner>, bin: PathBuf) -> KludgeSource {
        let (tx, rx) = mpsc::channel();
        let mut k = KludgeSource {
            runner,
            bin,
            nodes: Vec::new(),
            profile: String::new(),
            active: None,
            details: HashMap::new(),
            queries: HashMap::new(),
            tokens: HashMap::new(),
            status: Vec::new(),
            epoch: 0,
            tx,
            rx,
            warm: Arc::new(AtomicBool::new(false)),
            debounce_scale: 1.0,
        };
        k.insert(top());
        k
    }

    fn insert(&mut self, b: Built) -> usize {
        let id = self.nodes.len();
        self.nodes.push(Node {
            text: b.text,
            hint: b.hint,
            item: b.item,
            kids: Kids::Leaf,
        });
        let kids = match b.kids {
            BuiltKids::Leaf => Kids::Leaf,
            BuiltKids::Lazy => Kids::Lazy(Load::Idle),
            BuiltKids::Query => Kids::Query,
            BuiltKids::Static(v) => Kids::Static(v.into_iter().map(|c| self.insert(c)).collect()),
        };
        self.nodes[id].kids = kids;
        id
    }

    fn insert_all(&mut self, v: Vec<Built>) -> Vec<usize> {
        v.into_iter().map(|b| self.insert(b)).collect()
    }

    /// The profile HTTP and Cloud verbs use, when known.
    pub fn effective_profile(&self) -> Option<&str> {
        if self.profile.is_empty() {
            self.active.as_deref()
        } else {
            Some(&self.profile)
        }
    }

    /// Config `kludge_profile` changed: everything loaded under another
    /// profile goes.
    pub fn set_profile(&mut self, p: &str) {
        if self.profile == p {
            return;
        }
        self.profile = p.to_string();
        self.reset(None);
    }

    fn pflag(&self) -> Vec<String> {
        if self.profile.is_empty() {
            Vec::new()
        } else {
            vec!["--profile".into(), self.profile.clone()]
        }
    }

    /// The node at `path` (child indices from the top).
    fn resolve(&self, path: &[usize]) -> Option<usize> {
        let mut at = 0;
        for &i in path {
            at = *self.kids_of(at)?.get(i)?;
        }
        Some(at)
    }

    fn kids_of(&self, n: usize) -> Option<&Vec<usize>> {
        match &self.nodes.get(n)?.kids {
            Kids::Static(k) | Kids::Lazy(Load::Ready { kids: k, .. }) => Some(k),
            _ => None,
        }
    }

    /// The node of `want` in the tree as it is now (two levels deep:
    /// the top's groups and theirs). The arena keeps nodes of earlier
    /// loads, so a plain scan could find an old one.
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

    /// Drop loaded levels: all of them (`None`), or those loaded longer
    /// ago than `older` (an open of the source). Details and query
    /// answers go too.
    fn reset(&mut self, older: Option<Duration>) {
        for n in &mut self.nodes {
            if let Kids::Lazy(load) = &mut n.kids {
                let stale = match (&*load, older) {
                    (Load::Ready { at, .. }, Some(age)) => at.elapsed() > age,
                    (Load::Loading, Some(_)) => false,
                    _ => true,
                };
                if stale {
                    *load = Load::Idle;
                }
            }
        }
        if older.is_none() {
            self.epoch += 1;
            self.tokens.clear();
        }
        self.details.clear();
        for q in self.queries.values() {
            if let Some(c) = &q.cancel {
                c.store(true, Ordering::Relaxed);
            }
        }
        self.queries.clear();
    }

    /// Drop the Cloud levels (after a login or logout).
    pub fn reset_cloud(&mut self) {
        let Some(cloud) = self.find(&Item::Cloud) else {
            return;
        };
        self.idle_below(cloud);
        self.details.clear();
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

    fn spawn(
        &self,
        target: Target,
        wake: &Waker,
        f: impl FnOnce(&dyn Runner) -> Payload + Send + 'static,
    ) {
        let runner = self.runner.clone();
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
            if d.epoch != self.epoch {
                continue;
            }
            match (d.target, d.payload) {
                (Target::Kids(n), Payload::Kids(r)) => self.loaded(n, r),
                (Target::Kids(n), Payload::Profiles(r)) => {
                    let r = r.map(|(list, active)| {
                        self.active = active.clone();
                        let follow = match &active {
                            Some(a) => format!("Kludge's active ({a})"),
                            None => "Kludge's active".into(),
                        };
                        let mut v = vec![Built::leaf(&follow, "", Item::ProfileFollow)];
                        v.extend(list.into_iter().map(|(name, hint)| {
                            Built::leaf(&name, &hint, Item::Profile(name.clone()))
                        }));
                        v
                    });
                    self.loaded(n, r);
                }
                (Target::Kids(n), Payload::Tokens(list)) => {
                    let mut rows = vec![Built::leaf("Fetch all", "", Item::FetchAll)];
                    for (path, auth) in list {
                        let name = path.rsplit('/').next().unwrap_or(&path).to_string();
                        let hint = match auth {
                            Ok(i) => i.source,
                            Err(e) => e,
                        };
                        rows.push(Built::leaf(&name, &hint, Item::Token { path }));
                    }
                    if rows.len() == 1 {
                        rows.clear();
                    }
                    self.loaded(n, Ok(rows));
                }
                (Target::Detail(id), Payload::Text(r)) => {
                    let st = match r {
                        Ok((t, trunc)) => DetailState::Ready(t, trunc),
                        Err(e) => DetailState::Failed(e),
                    };
                    self.details.insert(id, st);
                }
                (Target::Query { node, q }, Payload::Kids(r)) => {
                    let current = self
                        .queries
                        .get(&node)
                        .is_some_and(|s| s.ran.as_deref() == Some(q.as_str()));
                    if !current {
                        continue; // a newer query replaced it
                    }
                    let r = r.map(|v| self.insert_all(v));
                    if let Some(s) = self.queries.get_mut(&node) {
                        s.results = Some((q, r));
                        s.cancel = None;
                    }
                }
                (_, Payload::Status(msg)) => self.status.push(msg),
                (_, Payload::Tokens(list)) => {
                    let (mut ok, mut bad) = (0, 0);
                    for (path, r) in list {
                        match r {
                            Ok(info) => {
                                ok += 1;
                                self.tokens.insert(path, info);
                            }
                            Err(_) => bad += 1,
                        }
                    }
                    self.status.push(format!("{ok} fetched, {bad} failed"));
                }
                _ => {}
            }
        }
    }

    fn loaded(&mut self, n: usize, r: Result<Vec<Built>, String>) {
        if !matches!(self.nodes[n].kids, Kids::Lazy(Load::Loading)) {
            return;
        }
        let item = self.nodes[n].item.clone();
        let load = match r {
            Ok(mut v) => {
                // The menu's own rows around what was listed.
                match item {
                    Item::Http => {
                        v.insert(
                            0,
                            Built::lazy("Tokens", "requests with a bearer token", Item::Tokens),
                        );
                        v.push(Built::help(Some("http")));
                    }
                    Item::Notes => {
                        v.insert(0, Built::query("Search text…", QueryKind::NotesText));
                        v.insert(
                            1,
                            Built::query("Related (vector)…", QueryKind::NotesRelated),
                        );
                        v.push(Built::help(Some("notes")));
                    }
                    Item::Db => v.push(Built::help(Some("db"))),
                    _ => {}
                }
                Load::Ready {
                    kids: self.insert_all(v),
                    at: Instant::now(),
                }
            }
            Err(e) => Load::Failed(e),
        };
        self.nodes[n].kids = Kids::Lazy(load);
    }

    /// Start loading node `n`'s children if nobody has.
    fn ensure(&mut self, n: usize, wake: &Waker) {
        if !matches!(self.nodes[n].kids, Kids::Lazy(Load::Idle)) {
            return;
        }
        let item = self.nodes[n].item.clone();
        let p = self.pflag();
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<String>>();
        let with_p = |mut v: Vec<String>| {
            v.extend(p.iter().cloned());
            v
        };
        let list = |args: Vec<String>, f: fn(&str) -> Result<Vec<Built>, String>| {
            move |r: &dyn Runner| {
                Payload::Kids(call(r, &args, LIST_TIMEOUT, None).and_then(|o| f(&o.text)))
            }
        };
        let target = Target::Kids(n);
        self.nodes[n].kids = Kids::Lazy(Load::Loading);
        match item {
            Item::ProfileMenu => {
                let args = a(&["profile", "list"]);
                self.spawn(target, wake, move |r| {
                    Payload::Profiles(
                        call(r, &args, LIST_TIMEOUT, None).map(|o| parse::profiles(&o.text)),
                    )
                });
            }
            Item::Http => self.spawn(
                target,
                wake,
                list(with_p(a(&["http", "ls", "--json"])), parse::http_tree),
            ),
            Item::Notes => self.spawn(
                target,
                wake,
                list(a(&["notes", "ls", "-n", "0", "--json"]), parse::notes_tree),
            ),
            Item::Hubs => self.spawn(
                target,
                wake,
                list(a(&["kg", "hub", "--all", "--json"]), parse::kg_hubs),
            ),
            Item::Deps => self.spawn(
                target,
                wake,
                list(a(&["kg", "deps", "--json"]), parse::kg_deps),
            ),
            Item::Roots | Item::IndexMenu => {
                let index = item == Item::IndexMenu;
                let args = a(&["kg", "roots", "--json"]);
                self.spawn(target, wake, move |r| {
                    let roots =
                        call(r, &args, LIST_TIMEOUT, None).and_then(|o| parse::kg_roots(&o.text));
                    Payload::Kids(roots.map(|roots| {
                        let mut v = Vec::new();
                        if index {
                            v.push(Built::leaf(
                                "Index all roots",
                                "kludge kg index --all",
                                Item::IndexAll,
                            ));
                        }
                        for (root, indexed) in roots {
                            let hint = if indexed {
                                "indexed"
                            } else {
                                "not indexed yet"
                            };
                            let item = if index {
                                Item::IndexRoot { root: root.clone() }
                            } else {
                                Item::Root { root: root.clone() }
                            };
                            v.push(Built::leaf(&root, hint, item));
                        }
                        v
                    }))
                });
            }
            Item::Tokens => {
                let ls = with_p(a(&["http", "ls", "--json"]));
                let p = p.clone();
                self.spawn(target, wake, move |r| {
                    let Ok(o) = call(r, &ls, LIST_TIMEOUT, None) else {
                        return Payload::Kids(Err("http ls failed".into()));
                    };
                    let paths = match parse::http_tree(&o.text) {
                        Ok(t) => request_paths(&t),
                        Err(e) => return Payload::Kids(Err(e)),
                    };
                    Payload::Tokens(token_requests(r, &paths, &p))
                });
            }
            Item::S3 => self.spawn(
                target,
                wake,
                list(
                    with_p(a(&["cloud", "s3", "ls", "--json"])),
                    parse::s3_buckets,
                ),
            ),
            Item::Bucket { name } => {
                let args = with_p(a(&["cloud", "s3", "ls", &name, "--json"]));
                self.spawn(target, wake, move |r| {
                    Payload::Kids(
                        call(r, &args, LIST_TIMEOUT, None)
                            .and_then(|o| parse::s3_page(&o.text, &name, "")),
                    )
                });
            }
            Item::S3Prefix { bucket, prefix } => {
                let args = with_p(a(&[
                    "cloud",
                    "s3",
                    "ls",
                    &format!("{bucket}/{prefix}"),
                    "--json",
                ]));
                self.spawn(target, wake, move |r| {
                    Payload::Kids(
                        call(r, &args, LIST_TIMEOUT, None)
                            .and_then(|o| parse::s3_page(&o.text, &bucket, &prefix)),
                    )
                });
            }
            Item::Ddb => {
                let args = with_p(a(&["cloud", "ddb", "ls", "--json"]));
                self.spawn(target, wake, move |r| {
                    Payload::Kids(call(r, &args, LIST_TIMEOUT, None).and_then(|o| {
                        Ok(parse::strings(&o.text, "ddb ls")?
                            .into_iter()
                            .map(|t| Built::lazy(&t, "", Item::Table { name: t.clone() }))
                            .collect())
                    }))
                });
            }
            Item::Table { name } => self.spawn(
                target,
                wake,
                list(
                    with_p(a(&["cloud", "ddb", "scan", &name, "-n", "50", "--json"])),
                    parse::ddb_items,
                ),
            ),
            Item::Valkey => {
                let args = with_p(a(&["cloud", "valkey", "keys", "--json"]));
                self.spawn(target, wake, move |r| {
                    Payload::Kids(call(r, &args, LIST_TIMEOUT, None).and_then(|o| {
                        Ok(parse::strings(&o.text, "valkey keys")?
                            .into_iter()
                            .map(|k| Built::leaf(&k, "", Item::ValkeyKey { key: k.clone() }))
                            .collect())
                    }))
                });
            }
            Item::Vault | Item::VaultPath { .. } => {
                let mut args = a(&["cloud", "vault", "ls"]);
                if let Item::VaultPath { path } = &item {
                    args.push(path.clone());
                }
                args.push("--json".into());
                let args = with_p(args);
                self.spawn(target, wake, move |r| {
                    Payload::Kids(call(r, &args, LIST_TIMEOUT, None).and_then(|o| {
                        Ok(parse::strings(&o.text, "vault ls")?
                            .into_iter()
                            .map(|p| {
                                let short =
                                    p.trim_end_matches('/').rsplit('/').next().unwrap_or(&p);
                                let item = Item::VaultPath { path: p.clone() };
                                if p.ends_with('/') {
                                    Built::lazy(&format!("{short}/"), "", item)
                                } else {
                                    Built::leaf(short, "", item)
                                }
                            })
                            .collect())
                    }))
                });
            }
            Item::Db => {
                let args = a(&["db", "list"]);
                self.spawn(target, wake, move |r| {
                    Payload::Kids(
                        call(r, &args, LIST_TIMEOUT, None).map(|o| parse::db_tables(&o.text)),
                    )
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

    fn query_state(&mut self, node: usize) -> &mut QueryState {
        self.queries.entry(node).or_insert_with(|| QueryState {
            typed: String::new(),
            changed: Instant::now(),
            ran: None,
            cancel: None,
            results: None,
        })
    }

    /// A query level: debounce what is typed, then run the verb on it,
    /// killing the call it replaces.
    fn drive_query(&mut self, node: usize, kind: QueryKind, q: &str, wake: &Waker) {
        if let QueryKind::Run(verb) = kind {
            let have = self
                .queries
                .get(&node)
                .and_then(|s| s.results.as_ref())
                .is_some_and(|(rq, _)| rq == q);
            if !q.is_empty() && !have {
                let id = self.insert(Built::leaf(
                    &format!("kludge kg {} {q}", verb.word()),
                    "Enter runs it",
                    Item::Run {
                        verb,
                        arg: q.to_string(),
                    },
                ));
                self.query_state(node).results = Some((q.to_string(), Ok(vec![id])));
            }
            return;
        }
        let debounce = kind.debounce().mul_f32(self.debounce_scale);
        let st = self.query_state(node);
        if st.typed != q {
            st.typed = q.to_string();
            st.changed = Instant::now();
            if !q.is_empty() {
                // A frame when the debounce is over.
                let w = wake.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(debounce + Duration::from_millis(10));
                    w();
                });
            }
        }
        if q.is_empty() {
            if let Some(c) = st.cancel.take() {
                c.store(true, Ordering::Relaxed);
            }
            st.ran = None;
            return;
        }
        if st.ran.as_deref() == Some(q) || st.changed.elapsed() < debounce {
            return;
        }
        if let Some(c) = st.cancel.take() {
            c.store(true, Ordering::Relaxed);
        }
        let flag = Arc::new(AtomicBool::new(false));
        st.cancel = Some(flag.clone());
        st.ran = Some(q.to_string());
        let args = kind.args(q);
        let warm = self.warm.clone();
        let embeds = kind.embeds();
        let q = q.to_string();
        let parse: fn(&str) -> Result<Vec<Built>, String> = match kind {
            QueryKind::NotesText | QueryKind::NotesRelated => parse::note_hits,
            QueryKind::KgSearch => parse::kg_hits,
            _ => parse::kg_symbols,
        };
        self.spawn(Target::Query { node, q }, wake, move |r| {
            let timeout = if embeds && !warm.load(Ordering::Relaxed) {
                EMBED_FIRST
            } else if embeds {
                EMBED_LATER
            } else {
                LIST_TIMEOUT
            };
            let out = call(r, &args, timeout, Some(&flag));
            if embeds && out.is_ok() {
                warm.store(true, Ordering::Relaxed);
            }
            Payload::Kids(out.and_then(|o| parse(&o.text)))
        });
    }

    /// The dim count of what is listed under `n`, when it is loaded.
    fn count(&self, n: usize) -> Option<usize> {
        match &self.nodes[n].kids {
            Kids::Leaf | Kids::Query | Kids::Lazy(Load::Idle | Load::Loading | Load::Failed(_)) => {
                None
            }
            Kids::Static(k) | Kids::Lazy(Load::Ready { kids: k, .. }) => {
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
        }
    }

    fn row(&self, n: usize, child: Option<usize>, tag: String) -> Row {
        let node = &self.nodes[n];
        let text = match &node.item {
            Item::ProfileMenu => match self.effective_profile() {
                Some(p) => format!("Profile: {p}"),
                None => "Profile".into(),
            },
            _ => node.text.clone(),
        };
        let hint = match &node.item {
            Item::ProfileMenu if self.profile.is_empty() => "Kludge's active profile".into(),
            Item::ProfileMenu => "chosen here (config kludge_profile)".into(),
            Item::Profile(p) if *p == self.profile => format!("{}  · in use", node.hint),
            Item::ProfileFollow if self.profile.is_empty() => "in use".into(),
            Item::Token { path } => match self.tokens.get(path) {
                Some(i) => parse::token_hint(i, now_secs()),
                None => node.hint.clone(),
            },
            _ => node.hint.clone(),
        };
        Row::Node {
            source: SourceId::Kludge,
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
            source: SourceId::Kludge,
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
            Kids::Query => return Vec::new(),
            Kids::Lazy(Load::Idle | Load::Loading) => return vec![Self::info("loading…", INFO_ID)],
            Kids::Lazy(Load::Failed(e)) => {
                let first = e.lines().next().unwrap_or("failed");
                return vec![Self::info(first, ERROR_ID | n as u64)];
            }
            Kids::Static(k) | Kids::Lazy(Load::Ready { kids: k, .. }) => k,
        };
        if kids.is_empty() {
            return vec![Self::info(empty_line(&self.nodes[n].item), INFO_ID)];
        }
        kids.iter()
            .enumerate()
            .map(|(i, &c)| {
                let group = !matches!(self.nodes[c].kids, Kids::Leaf);
                let tag = if group && !self.nodes[c].item.aside() {
                    self.count(c).map_or(String::new(), |n| n.to_string())
                } else {
                    String::new()
                };
                self.row(c, group.then_some(i), tag)
            })
            .collect()
    }

    /// The loaded leaves under `n` matching `q`, each tagged with the
    /// groups between `n` and it.
    fn search(&self, n: usize, q: &str, path: &mut Vec<String>, out: &mut Vec<Row>) {
        let Some(kids) = self.kids_of(n) else {
            return;
        };
        for &c in kids {
            let node = &self.nodes[c];
            match node.kids {
                Kids::Leaf => {
                    if super::matches(&node.text, q) || super::matches(&node.hint, q) {
                        out.push(self.row(c, None, path.join(" › ")));
                    }
                }
                Kids::Query => {}
                _ if node.item.aside() => {}
                _ => {
                    path.push(node.text.clone());
                    self.search(c, q, path, out);
                    path.pop();
                }
            }
        }
    }

    fn query_rows(&self, n: usize, kind: QueryKind, q: &str) -> Vec<Row> {
        if q.is_empty() {
            return vec![Self::info(kind.prompt(), INFO_ID)];
        }
        match self.queries.get(&n).and_then(|s| s.results.as_ref()) {
            Some((rq, Ok(ids))) if rq == q => {
                if ids.is_empty() {
                    vec![Self::info("no hits", INFO_ID)]
                } else {
                    ids.iter()
                        .map(|&i| self.row(i, None, String::new()))
                        .collect()
                }
            }
            Some((rq, Err(e))) if rq == q => {
                vec![Self::info(e.lines().next().unwrap_or("failed"), INFO_ID)]
            }
            _ => vec![Self::info("searching…", INFO_ID)],
        }
    }

    /// The node a row stands for (None for dim notes and error rows).
    fn node_of(&self, id: u64) -> Option<&Node> {
        if id & ERROR_ID != 0 {
            return None;
        }
        self.nodes.get(id as usize)
    }

    /// Footer words for the highlighted row.
    pub fn keys(&self, row: &Row) -> Vec<String> {
        let m = MOD_LABEL;
        let Row::Node { id, child, dim, .. } = row else {
            return Vec::new();
        };
        if child.is_some() {
            return vec!["Enter open".into(), format!("{m}r reload")];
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
        match &node.item {
            Item::Request { .. } => vec![
                "Enter details".into(),
                format!("{m}Enter send in terminal"),
                format!("{m}c copy curl"),
                format!("{m}t copy token"),
            ],
            Item::Token { .. } => vec![
                "Enter fetch".into(),
                format!("{m}Enter fetch in terminal"),
                format!("{m}c copy token"),
            ],
            Item::FetchAll => vec!["Enter fetch every token".into()],
            Item::Note { .. } => vec!["Enter details".into(), format!("{m}c copy text")],
            Item::Hit { .. } => vec![
                "Enter source".into(),
                format!("{m}Enter open in Kludge"),
                format!("{m}c copy path:line"),
            ],
            Item::IndexAll | Item::IndexRoot { .. } => {
                vec![
                    "Enter details".into(),
                    format!("{m}Enter index in terminal"),
                ]
            }
            Item::Login => vec!["Enter log in, in a terminal".into()],
            Item::Logout => vec!["Enter log out".into()],
            Item::Profile(_) | Item::ProfileFollow => vec!["Enter use it".into()],
            Item::OpenKludge => vec!["Enter open Kludge".into()],
            Item::Run { .. } => vec!["Enter run".into()],
            _ => vec!["Enter details".into()],
        }
    }

    /// `Ctrl+Enter` on a row: what to run in a terminal.
    pub fn ctrl_enter(&self, id: u64) -> Option<Op> {
        let node = self.node_of(id)?;
        let bin = self.bin.to_string_lossy().into_owned();
        let p = self.pflag();
        let term = |title: &str, args: Vec<String>, hold: bool| {
            let mut argv = vec![bin.clone()];
            argv.extend(args);
            Some(Op::Terminal {
                title: title.into(),
                argv,
                hold,
                reload_cloud: false,
            })
        };
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        match &node.item {
            Item::Request { path } => {
                let mut args = s(&["http", "send", path, "-i"]);
                args.extend(p);
                term("kludge http send", args, true)
            }
            Item::Hit { file, line, .. } => term("kludge", vec![format!("{file}:{line}")], false),
            Item::IndexAll => term("kludge kg index", s(&["kg", "index", "--all"]), true),
            Item::IndexRoot { root } => term("kludge kg index", s(&["kg", "index", root]), true),
            Item::Token { path } => {
                // The token goes to /dev/null: a terminal must not show it.
                let mut argv = s(&[
                    "/bin/sh",
                    "-c",
                    "\"$@\" >/dev/null && echo 'token fetched and stored by Kludge'",
                    "pluck-token",
                    &bin,
                    "http",
                    "token",
                    path,
                ]);
                argv.extend(p);
                Some(Op::Terminal {
                    title: "kludge http token".into(),
                    argv,
                    hold: true,
                    reload_cloud: false,
                })
            }
            Item::Login | Item::OpenKludge => match self.activate_node(id as usize) {
                Action::Kludge(op) => Some(op),
                _ => None,
            },
            _ => None,
        }
    }

    fn activate_node(&self, n: usize) -> Action {
        let bin = self.bin.to_string_lossy().into_owned();
        match &self.nodes[n].item {
            Item::Profile(p) => Action::Kludge(Op::SetProfile(p.clone())),
            Item::ProfileFollow => Action::Kludge(Op::SetProfile(String::new())),
            Item::Login => {
                let mut argv = vec![bin, "cloud".into(), "check".into()];
                argv.extend(self.effective_profile().map(str::to_string));
                Action::Kludge(Op::Terminal {
                    title: "kludge cloud check".into(),
                    argv,
                    hold: true,
                    reload_cloud: true,
                })
            }
            Item::Logout => Action::Kludge(Op::Logout),
            Item::Token { path } => Action::Kludge(Op::FetchToken(path.clone())),
            Item::FetchAll => Action::Kludge(Op::FetchAll),
            Item::OpenKludge => Action::Kludge(Op::Terminal {
                title: "kludge".into(),
                argv: vec![bin],
                hold: false,
                reload_cloud: false,
            }),
            _ => Action::Detail(n as u64),
        }
    }

    /// `Ctrl+c` (or `Ctrl+t`, `token`) on a row: copy what it stands for.
    /// Some(line) when it was copied at once; the slow ones report through
    /// `take_status`.
    pub fn copy(&mut self, id: u64, token: bool, wake: &Waker) -> Option<String> {
        let node = self.node_of(id)?.clone();
        let p = self.pflag();
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        match (&node.item, token) {
            (Item::Request { path } | Item::Token { path }, true)
            | (Item::Token { path }, false) => {
                let mut args = s(&["http", "token", path, "--json"]);
                args.extend(p);
                let path = path.clone();
                self.spawn(Target::Status, wake, move |r| {
                    let got =
                        call(r, &args, LIST_TIMEOUT, None).and_then(|o| parse::token(&o.text));
                    match got {
                        Ok((tok, info)) => match crate::paste::copy_text(&tok, false) {
                            Ok(()) => Payload::Tokens(vec![(path, Ok(info))]),
                            Err(e) => Payload::Status(e),
                        },
                        Err(e) => Payload::Status(e.lines().next().unwrap_or("").to_string()),
                    }
                });
                self.status.push("fetching the token…".into());
                None
            }
            (Item::Request { path }, false) => {
                let mut args = s(&["http", "curl", path, "--json"]);
                args.extend(p);
                self.spawn(Target::Status, wake, move |r| {
                    let got = call(r, &args, LIST_TIMEOUT, None).and_then(|o| parse::curl(&o.text));
                    Payload::Status(match got.and_then(|c| crate::paste::copy_text(&c, false)) {
                        Ok(()) => "copied the curl command".into(),
                        Err(e) => e.lines().next().unwrap_or("").to_string(),
                    })
                });
                None
            }
            (Item::Note { id }, false) => {
                let args = s(&["notes", "show", id, "--raw"]);
                self.spawn(Target::Status, wake, move |r| {
                    let got = call(r, &args, LIST_TIMEOUT, None);
                    Payload::Status(
                        match got.and_then(|o| crate::paste::copy_text(&o.text, true)) {
                            Ok(()) => "copied the note".into(),
                            Err(e) => e.lines().next().unwrap_or("").to_string(),
                        },
                    )
                });
                None
            }
            (Item::Hit { file, line, .. }, false) => {
                let at = format!("{file}:{line}");
                Some(match crate::paste::copy_text(&at, true) {
                    Ok(()) => format!("copied {at}"),
                    Err(e) => e,
                })
            }
            _ => None,
        }
    }

    /// Run an `Op` that stays in the panel (Logout, token fetches).
    pub fn background(&mut self, op: &Op, wake: &Waker) {
        let p = self.pflag();
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        match op {
            Op::Logout => {
                let mut args = s(&["cloud", "logout"]);
                args.extend(self.effective_profile().map(str::to_string));
                self.spawn(Target::Status, wake, move |r| {
                    Payload::Status(match call(r, &args, LIST_TIMEOUT, None) {
                        Ok(_) => "logged out (stored credentials removed)".into(),
                        Err(e) => e.lines().next().unwrap_or("").to_string(),
                    })
                });
                self.reset_cloud();
            }
            Op::FetchToken(path) => {
                let paths = vec![path.clone()];
                self.spawn(Target::Status, wake, move |r| {
                    Payload::Tokens(fetch_tokens(r, &paths, &p))
                });
                self.status.push("fetching…".into());
            }
            Op::FetchAll => {
                let paths: Vec<String> = self
                    .find(&Item::Tokens)
                    .and_then(|t| self.kids_of(t))
                    .map(|k| {
                        k.iter()
                            .filter_map(|&c| match &self.nodes[c].item {
                                Item::Token { path } => Some(path.clone()),
                                _ => None,
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                self.spawn(Target::Status, wake, move |r| {
                    Payload::Tokens(fetch_tokens(r, &paths, &p))
                });
                self.status.push("fetching every token…".into());
            }
            Op::Terminal { .. } | Op::SetProfile(_) => {}
        }
    }

    #[cfg(test)]
    fn node_text(&self, id: u64) -> &str {
        &self.nodes[id as usize].text
    }
}

/// Every request path in an `http_tree`.
fn request_paths(t: &[Built]) -> Vec<String> {
    let mut out = Vec::new();
    for b in t {
        match (&b.item, &b.kids) {
            (Item::Request { path }, _) => out.push(path.clone()),
            (_, BuiltKids::Static(k)) => out.extend(request_paths(k)),
            _ => {}
        }
    }
    out
}

/// The requests whose auth gives a bearer token (`http show --json`, four
/// at a time), with what kind of auth (the hint until a fetch).
fn token_requests(
    r: &dyn Runner,
    paths: &[String],
    p: &[String],
) -> Vec<(String, Result<TokenInfo, String>)> {
    let found = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for chunk in paths.chunks(paths.len().div_ceil(4).max(1)) {
            let found = &found;
            s.spawn(move || {
                for path in chunk {
                    let mut args: Vec<String> = ["http", "show", path, "--json"]
                        .iter()
                        .map(|x| x.to_string())
                        .collect();
                    args.extend(p.iter().cloned());
                    if let Ok(o) = call(r, &args, LIST_TIMEOUT, None)
                        && let Some(auth) = parse::token_auth(&o.text)
                    {
                        found.lock().unwrap().push((
                            path.clone(),
                            Ok(TokenInfo {
                                source: auth,
                                expires_at: 0,
                            }),
                        ));
                    }
                }
            });
        }
    });
    let mut v = found.into_inner().unwrap_or_default();
    v.sort_by_key(|(p, _)| paths.iter().position(|x| x == p));
    v
}

/// `http token <path> --json` for each path, in turn; the tokens are
/// dropped at once (Kludge caches them; that is what makes later sends fast).
fn fetch_tokens(
    r: &dyn Runner,
    paths: &[String],
    p: &[String],
) -> Vec<(String, Result<TokenInfo, String>)> {
    paths
        .iter()
        .map(|path| {
            let mut args: Vec<String> = ["http", "token", path, "--json"]
                .iter()
                .map(|x| x.to_string())
                .collect();
            args.extend(p.iter().cloned());
            let got =
                call(r, &args, Duration::from_secs(30), None).and_then(|o| parse::token(&o.text));
            (path.clone(), got.map(|(_, info)| info))
        })
        .collect()
}

fn empty_line(item: &Item) -> &'static str {
    match item {
        Item::Http => "no requests",
        Item::Tokens => "no request here has a token preset or a Bearer token",
        Item::Notes | Item::Category => "no notes",
        Item::Hubs | Item::Roots | Item::IndexMenu => "nothing indexed yet",
        Item::Deps => "no dependencies between indexed repos",
        Item::S3 => "no buckets",
        Item::Bucket { .. } | Item::S3Prefix { .. } => "nothing under this prefix",
        Item::Ddb => "no tables",
        Item::Table { .. } => "no items",
        Item::Valkey => "no keys",
        Item::Vault | Item::VaultPath { .. } => "nothing here",
        _ => "nothing here",
    }
}

impl Source for KludgeSource {
    fn id(&self) -> SourceId {
        SourceId::Kludge
    }

    fn name(&self) -> &str {
        NAME
    }

    fn sections(&self) -> &[&str] {
        &[]
    }

    /// Root search: the HTTP requests and the note titles loaded so far.
    fn rows(&self, _section: usize, query: &str) -> Vec<Row> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for item in [Item::Http, Item::Notes] {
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
                source: SourceId::Kludge,
                child: Some(i),
                ..
            } => Action::Descend(*i),
            Row::Node {
                source: SourceId::Kludge,
                id,
                ..
            } if *id == INFO_ID => Action::Nothing,
            Row::Node {
                source: SourceId::Kludge,
                id,
                ..
            } if id & ERROR_ID != 0 => Action::Detail(*id),
            Row::Node {
                source: SourceId::Kludge,
                id,
                ..
            } if (*id as usize) < self.nodes.len() => self.activate_node(*id as usize),
            _ => Action::Nothing,
        }
    }

    fn is_tree(&self) -> bool {
        true
    }

    fn rows_at(&self, path: &[usize], _section: usize, query: &str) -> Vec<Row> {
        let Some(n) = self.resolve(path) else {
            return Vec::new();
        };
        let q = query.trim();
        if let Item::Query(kind) = self.nodes[n].item {
            return self.query_rows(n, kind, q);
        }
        if q.is_empty() {
            return self.level_rows(n);
        }
        let mut out = Vec::new();
        self.search(n, &q.to_lowercase(), &mut Vec::new(), &mut out);
        out
    }

    fn crumbs(&self, path: &[usize]) -> Vec<String> {
        let mut v = vec![match self.effective_profile() {
            Some(p) => format!("{NAME} ({p})"),
            None => NAME.to_string(),
        }];
        let mut at = 0;
        for &i in path {
            let Some(&c) = self.kids_of(at).and_then(|k| k.get(i)) else {
                break;
            };
            v.push(self.nodes[c].text.clone());
            at = c;
        }
        v
    }

    fn detail(&self, id: u64) -> Option<Detail> {
        if id & ERROR_ID != 0 && id != INFO_ID {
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
            Item::Dep { text } => local(text.clone()),
            Item::DynamoRow { json } => local(json.clone()),
            Item::DbTable { raw } => local(raw.clone()),
            Item::VaultPath { path } => local(format!(
                "{path}\n\nVault values are never read here (Kludge's Vault view is read-only too)."
            )),
            Item::IndexAll => local(
                "Ctrl+Enter runs `kludge kg index --all` in a terminal: it indexes every root \
                 `kludge kg roots` lists (long; it writes the index)."
                    .into(),
            ),
            Item::IndexRoot { root } => local(format!(
                "Ctrl+Enter runs `kludge kg index {root}` in a terminal (long; it writes the index)."
            )),
            Item::Hit {
                show: None,
                snippet,
                ..
            } => local(snippet.clone()),
            _ => match self.details.get(&id) {
                None | Some(DetailState::Loading) => Body::Loading,
                Some(DetailState::Ready(t, trunc)) => Body::Text {
                    text: t.clone(),
                    truncated: *trunc,
                },
                Some(DetailState::Failed(e)) => Body::Failed(e.clone()),
            },
        };
        Some(Detail {
            title: node.text.clone(),
            body,
        })
    }

    fn on_open(&mut self) {
        self.receive();
        self.reset(Some(FRESH));
    }

    fn visit(&mut self, path: &[usize], query: &str, wake: &Waker) {
        self.receive();
        // The top level names the profile: list them once.
        if let Some(pm) = self.find(&Item::ProfileMenu) {
            self.ensure(pm, wake);
        }
        let Some(n) = self.resolve(path) else {
            return;
        };
        if let Item::Query(kind) = self.nodes[n].item {
            self.drive_query(n, kind, query.trim(), wake);
        } else {
            self.ensure(n, wake);
        }
    }

    fn visit_root(&mut self, _query: &str, wake: &Waker) {
        self.receive();
        for item in [Item::Http, Item::Notes] {
            let Some(n) = self.find(&item) else { continue };
            if at_elapsed(&self.nodes[n].kids) > FRESH {
                self.nodes[n].kids = Kids::Lazy(Load::Idle);
            }
            self.ensure(n, wake);
        }
    }

    fn reload(&mut self, path: &[usize]) {
        let Some(n) = self.resolve(path) else {
            return;
        };
        match &self.nodes[n].kids {
            Kids::Query => {
                if let Some(s) = self.queries.get_mut(&n) {
                    s.ran = None;
                    s.results = None;
                }
            }
            _ => self.idle_below(n),
        }
        self.details.clear();
        self.status.push("reloading…".into());
    }

    fn open_detail(&mut self, id: u64, wake: &Waker) {
        if id & ERROR_ID != 0 || self.details.contains_key(&id) {
            return;
        }
        let Some(node) = self.nodes.get(id as usize) else {
            return;
        };
        let p = self.pflag();
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let mut timeout = LIST_TIMEOUT;
        let mut s3 = false;
        let args = match &node.item {
            Item::Request { path } => {
                let mut a = s(&["http", "show", path]);
                a.extend(p);
                a
            }
            Item::Note { id } => s(&["notes", "show", id, "--raw"]),
            Item::Hit { show: Some(t), .. } => s(&["kg", "show", t]),
            Item::Run { verb, arg } => {
                if *verb == RunVerb::Neighbourhood {
                    timeout = if self.warm.load(Ordering::Relaxed) {
                        EMBED_LATER
                    } else {
                        EMBED_FIRST
                    };
                }
                parse::run_args(*verb, arg)
            }
            Item::Hub { root } | Item::Root { root } => s(&["kg", "hub", root]),
            Item::Help { group: Some(g) } => s(&[g, "--help"]),
            Item::Help { group: None } => s(&["--help"]),
            Item::S3Key { bucket, key } => {
                s3 = true;
                let mut a = s(&["cloud", "s3", "get", &format!("{bucket}/{key}"), "--json"]);
                a.extend(p);
                a
            }
            Item::ValkeyKey { key } => {
                let mut a = s(&["cloud", "valkey", "get", key]);
                a.extend(p);
                a
            }
            _ => return,
        };
        self.details.insert(id, DetailState::Loading);
        let warm = self.warm.clone();
        self.spawn(Target::Detail(id), wake, move |r| {
            let out = call(r, &args, timeout, None);
            if timeout == EMBED_FIRST && out.is_ok() {
                warm.store(true, Ordering::Relaxed);
            }
            Payload::Text(out.and_then(|o| {
                if s3 {
                    if o.truncated {
                        return Err("over 1 MiB; use `kludge cloud s3 get -o`".into());
                    }
                    parse::s3_body(&o.text).map(|b| (b, false))
                } else {
                    Ok(text_of(o))
                }
            }))
        });
    }

    fn take_status(&mut self) -> Option<String> {
        self.receive();
        self.status.pop()
    }
}

fn at_elapsed(k: &Kids) -> Duration {
    match k {
        Kids::Lazy(Load::Ready { at, .. }) => at.elapsed(),
        _ => Duration::ZERO,
    }
}

#[cfg(test)]
pub(crate) mod tests;
