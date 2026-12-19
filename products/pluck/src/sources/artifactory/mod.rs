//! Artifactory (3.15.0, plan `docs/plans/pluck-artifactory.md`): what was
//! deleted into Artifactory's trash can under an alias, and putting one
//! version back. "the idea is to go to artifactory with a userid/password.
//! look in the trash can. have all items under a certain alias
//! (xxx-xxxxxxx-<package name>) be listed. it will have a tar gz and whl.
//! pressing a key restores them."
//!
//! ```text
//! Artifactory
//!   <package>          its deleted versions, newest deletion first
//!     <version>        Enter: each file's original path, size, deleted time
//!                      Ctrl+Enter twice: restore this version only (its
//!                      .tar.gz and .whl together)
//!   Update credentials the user ID, then the password, in the search field
//!   Test connection    ping, the login, the trash can, AQL
//!   Refresh
//!   Help
//! ```
//!
//! Three settings say where and what (Settings › Artifactory, in this
//! order): `artifactory_url` the base URL (`https://` assumed; a base not
//! ending in `/artifactory` is pinged as typed and under `/artifactory`,
//! and the one that answers is used, `api::resolve`), `artifactory_repo`
//! the repositories files were deleted from (3.17.4; only
//! `auto-trashcan/<repo>/` is read; empty: the whole trash can, and a row
//! says the repository is recommended), and `artifactory_alias` the
//! package prefixes (a comma-separated list for each). The login is in
//! `~/.pluck/artifactory.json`, encrypted (`creds.rs`), and goes to curl
//! on stdin only (`api.rs`). Names and versions are matched as Python
//! normalises them (`names.rs`). Work runs on threads, as the tool
//! sources' does; a level loaded longer ago than `FRESH` is listed again
//! on the next open, and after every restore.

pub mod api;
pub mod creds;
pub mod names;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use super::cli::Armed;
use super::env::{KeyEdit, KeyEditor};
use super::{Action, Body, Detail, Source, SourceId, Waker};
use crate::app::Row;
use crate::platform::MOD_LABEL;
use api::{Http, Outcome, TrashFile, Via};
use creds::{Creds, Store};
use names::Kind;

/// The root entry, the breadcrumb's first crumb.
pub const NAME: &str = "Artifacts";
/// Rows of the top level before it loads, for sizing the panel.
pub const TOP_ROWS: usize = 5;
/// A listing older than this is read again on the next open.
const FRESH: Duration = Duration::from_secs(60);

/// A dim note (loading…, nothing here): nothing to open.
pub const INFO_ID: u64 = u64::MAX;
/// The failed listing's dim row: Enter shows all of the error.
const ERROR_ID: u64 = u64::MAX - 1;
const CREDS_ID: u64 = 1;
const TEST_ID: u64 = 2;
const REFRESH_ID: u64 = 3;
const HELP_ID: u64 = 4;
/// The URL or the alias is not set: Enter opens Settings.
const SETTINGS_ID: u64 = 5;
/// No repository set (recommended): Enter opens Settings.
const REPO_ID: u64 = 6;
/// A package row: this plus its child index.
const PKG_BASE: u64 = 1 << 32;
/// A version row: this plus its `Key`'s number.
const VERSION_BASE: u64 = 1 << 40;

/// `/usr/bin/curl`, when it is there (macOS has it; Linux, 3.38.0, as
/// its package puts it). None elsewhere.
pub fn detect() -> Option<PathBuf> {
    static BIN: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    BIN.get_or_init(|| {
        if !cfg!(any(target_os = "macos", target_os = "linux")) {
            return None;
        }
        let p = PathBuf::from("/usr/bin/curl");
        if crate::command::is_executable(&p) {
            Some(p)
        } else {
            say!("artifactory: no /usr/bin/curl; the Artifactory source is off");
            None
        }
    })
    .clone()
}

/// A deleted version: a package's version from one repo.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    pub package: String,
    /// PEP 440's normal form.
    pub version: String,
    pub repo: String,
}

/// A version's files in the trash can, sdist first.
#[derive(Clone, Debug)]
pub struct Version {
    pub key: Key,
    pub files: Vec<(TrashFile, Kind)>,
    /// The newest of its files' deletions.
    pub deleted_ms: Option<i64>,
    pub deleted_by: Option<String>,
    order: names::Version,
}

impl Version {
    fn kinds(&self) -> Vec<Kind> {
        self.files.iter().map(|(_, k)| *k).collect()
    }

    fn files_words(&self) -> String {
        api::files_words(&self.kinds())
    }
}

/// A package's deleted versions, newest deletion first.
#[derive(Clone, Debug)]
pub struct Package {
    pub name: String,
    pub versions: Vec<Version>,
}

impl Package {
    fn newest(&self) -> Option<i64> {
        self.versions.iter().filter_map(|v| v.deleted_ms).max()
    }
}

/// The alias's files as packages and versions: a version is its
/// normalised name, normalised version and repo, so its sdist and wheels
/// pair up however each spelled them.
pub fn group(files: Vec<TrashFile>) -> Vec<Package> {
    let mut by: HashMap<Key, Version> = HashMap::new();
    for f in files {
        let Some(d) = names::parse_file(&f.name) else {
            continue;
        };
        let key = Key {
            package: d.name.clone(),
            version: d.version.normalized(),
            repo: f.repo.clone(),
        };
        let v = by.entry(key.clone()).or_insert_with(|| Version {
            key,
            files: Vec::new(),
            deleted_ms: None,
            deleted_by: None,
            order: d.version.clone(),
        });
        // Who deleted it: whoever deleted its newest file (else anyone).
        if f.deleted_ms >= v.deleted_ms {
            v.deleted_ms = f.deleted_ms;
            if f.deleted_by.is_some() {
                v.deleted_by = f.deleted_by.clone();
            }
        } else if v.deleted_by.is_none() {
            v.deleted_by = f.deleted_by.clone();
        }
        v.files.push((f, d.kind));
    }
    let mut packages: HashMap<String, Package> = HashMap::new();
    for (_, mut v) in by {
        v.files
            .sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.name.cmp(&b.0.name)));
        packages
            .entry(v.key.package.clone())
            .or_insert_with(|| Package {
                name: v.key.package.clone(),
                versions: Vec::new(),
            })
            .versions
            .push(v);
    }
    let mut list: Vec<Package> = packages.into_values().collect();
    for p in &mut list {
        p.versions.sort_by(|a, b| {
            b.deleted_ms
                .cmp(&a.deleted_ms)
                .then_with(|| b.order.cmp(&a.order))
                .then_with(|| a.key.repo.cmp(&b.key.repo))
        });
    }
    list.sort_by(|a, b| {
        b.newest()
            .cmp(&a.newest())
            .then_with(|| a.name.cmp(&b.name))
    });
    list
}

enum Load {
    Idle,
    Loading,
    Ready {
        packages: Vec<Package>,
        via: Via,
        skipped: usize,
        at: Instant,
    },
    Failed(String),
}

/// What is known of the saved login.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Login {
    Unknown,
    Asking,
    None,
    /// Saved; the user ID masked.
    Saved(String),
    /// The file is there but does not read.
    Unreadable(String),
}

/// Which half of the login the search field holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    User,
    Password,
}

/// Something the panel does for an Artifactory row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    /// The user ID, then the password, in the search field.
    EditCredentials,
    Refresh,
    /// The URL or alias is missing (or no repository is set): open
    /// Settings.
    Settings,
}

enum Payload {
    Login(Login),
    /// The listing, the login, and the base the REST API answered under.
    Listed(Result<api::Found, String>, Login, Option<String>),
    Tested(String),
    Saved(Result<String, String>),
    Restored {
        key: Key,
        outcomes: Vec<(TrashFile, Outcome)>,
    },
}

struct Done {
    epoch: u64,
    payload: Payload,
}

pub struct ArtifactorySource {
    http: Arc<dyn Http>,
    store: Arc<Store>,
    /// The base URL as configured (`api::normalize_base`).
    url: String,
    /// The base the REST API answered under (`api::resolve`): `url`, or
    /// `url/artifactory`. None until a listing found it.
    base: Option<String>,
    repos: Vec<String>,
    aliases: Vec<String>,
    login: Login,
    listing: Load,
    /// Package names by child index; only ever added to, so a path into
    /// a package keeps naming it after a listing without it.
    order: Vec<String>,
    /// Version keys by number (`VERSION_BASE + n`), and back.
    keys: Vec<Key>,
    ids: HashMap<Key, u64>,
    /// The last restore of each version here: each file's outcome.
    outcomes: HashMap<Key, Vec<(TrashFile, Outcome)>>,
    restoring: Option<Key>,
    /// A version detail's version as it was opened (a restore re-reads the
    /// listing under it).
    held: HashMap<u64, Version>,
    /// Test connection's report; None while it runs.
    test: Option<String>,
    edit: Option<KeyEdit<Step>>,
    edit_seq: u64,
    /// The user ID typed, until the password is.
    pending_user: Option<String>,
    armed: Armed,
    status: Vec<String>,
    /// Bumped when the config changes: work started before is dropped.
    epoch: u64,
    tx: Sender<Done>,
    rx: Receiver<Done>,
}

const HELP: &str = "\
Artifactory (Pluck 3.15.0; the repository 3.17.4)

Lists the packages under your package prefixes in Artifactory's trash
can (auto-trashcan; with a repository set, only auto-trashcan/<repo>/),
then a package's deleted versions, newest deletion first. Enter on a version shows each of its files: where it was deleted
from, its size, when. Ctrl+Enter restores that version only, its .tar.gz
and its .whl together, each back to the repo and path it was deleted
from; press it again within 3 s to confirm. A file that is there already
is left as it is and reported; the list is read again after each restore.
Typing filters the packages; Ctrl+r reads the trash can again.

Settings › Artifactory (config.json), in this order:
  Base URL             artifactory_url, e.g. artifactory.example.com. https:// is
                       assumed. On a JFrog Platform host the REST API is under
                       /artifactory: a URL that does not end in it is tried as
                       typed, then with /artifactory, and the one that answers
                       is used (Test connection names each URL it tried).
  Repository           artifactory_repo, e.g. pypi-prereleases-local: the
                       repository the files were deleted from; only
                       auto-trashcan/<repo>/ is read. A comma-separated list for
                       more than one. Empty: the whole trash can (recommended
                       to set; a login that is not an admin may need it).
  Package prefixes     artifactory_alias, e.g. xxx-xxxx-; a comma-separated list
                       for more than one. -, _ and . count as the same and case
                       is ignored, so xxx_xxxx_pkg-1.2.3-py3-none-any.whl matches.
  artifactory_hotkey   opens this list (empty: off)

Credentials: Update credentials asks for the user ID, then the password.
An API key or an identity token works as the password. They are kept
encrypted in ~/.pluck/artifactory.json (owner-only), never logged and
never on a command line: Pluck runs /usr/bin/curl with its config on
stdin. Test connection checks the server (each URL it pinged), the
login, the trash can and each repository in it, and AQL.

How: AQL (POST api/search/aql) over auto-trashcan, with a repository
matching the path <repo> or <repo>/*; when the instance refuses AQL, the
file list (GET api/storage/auto-trashcan/<repo>?list&deep=1, or the whole
trash can's) and each file's properties instead. A restore is
POST api/trash/restore/<repo>/<path>?to=<repo>/<path>, one per file;
Artifactory lets an admin, or a user with Manage permission on the repo,
restore.";

impl ArtifactorySource {
    pub fn new(curl: PathBuf) -> ArtifactorySource {
        ArtifactorySource::with_parts(Arc::new(api::Curl(curl)), Store::pluck())
    }

    pub fn with_parts(http: Arc<dyn Http>, store: Store) -> ArtifactorySource {
        let (tx, rx) = mpsc::channel();
        ArtifactorySource {
            http,
            store: Arc::new(store),
            url: String::new(),
            base: None,
            repos: Vec::new(),
            aliases: Vec::new(),
            login: Login::Unknown,
            listing: Load::Idle,
            order: Vec::new(),
            keys: Vec::new(),
            ids: HashMap::new(),
            outcomes: HashMap::new(),
            restoring: None,
            held: HashMap::new(),
            test: None,
            edit: None,
            edit_seq: 0,
            pending_user: None,
            armed: Armed::default(),
            status: Vec::new(),
            epoch: 0,
            tx,
            rx,
        }
    }

    /// Config `artifactory_url`, `artifactory_repo` and
    /// `artifactory_alias`; a change lists the trash can again.
    pub fn set_config(&mut self, url: &str, repo: &str, alias: &str) {
        let url = api::normalize_base(url);
        let repos = api::repos(repo);
        let aliases = names::aliases(alias);
        if url == self.url && repos == self.repos && aliases == self.aliases {
            return;
        }
        if url != self.url {
            self.base = None;
        }
        self.url = url;
        self.repos = repos;
        self.aliases = aliases;
        self.epoch += 1;
        self.listing = Load::Idle;
        self.test = None;
    }

    fn configured(&self) -> bool {
        !self.url.is_empty() && !self.aliases.is_empty()
    }

    fn spawn(&self, wake: &Waker, f: impl FnOnce(&dyn Http, &Store) -> Payload + Send + 'static) {
        let (tx, wake, epoch) = (self.tx.clone(), wake.clone(), self.epoch);
        let (http, store) = (self.http.clone(), self.store.clone());
        std::thread::spawn(move || {
            let payload = f(&*http, &store);
            let _ = tx.send(Done { epoch, payload });
            wake();
        });
    }

    /// The saved login as rows show it.
    fn login_of(r: Result<Option<Creds>, String>) -> Login {
        match r {
            Ok(Some(c)) => Login::Saved(c.user_shown()),
            Ok(None) => Login::None,
            Err(e) => Login::Unreadable(e),
        }
    }

    /// Take in what the worker threads finished.
    fn receive(&mut self) {
        while let Ok(d) = self.rx.try_recv() {
            let payload = match d.payload {
                // A restore is reported whatever happened since it started.
                Payload::Restored { key, outcomes } => {
                    self.restored(key, outcomes);
                    continue;
                }
                _ if d.epoch != self.epoch => continue,
                p => p,
            };
            match payload {
                Payload::Login(l) => self.login = l,
                Payload::Listed(r, l, base) => {
                    self.login = l;
                    if !matches!(self.listing, Load::Loading) {
                        continue;
                    }
                    if base.is_some() {
                        self.base = base;
                    }
                    self.listing = match r {
                        Ok(found) => {
                            let packages = group(found.files);
                            self.number(&packages);
                            Load::Ready {
                                packages,
                                via: found.via,
                                skipped: found.skipped,
                                at: Instant::now(),
                            }
                        }
                        Err(e) => Load::Failed(e),
                    };
                }
                Payload::Tested(report) => self.test = Some(report),
                Payload::Saved(r) => match r {
                    Ok(shown) => {
                        self.login = Login::Saved(shown);
                        self.listing = Load::Idle;
                        self.test = None;
                        self.status
                            .push("credentials saved, encrypted · listing the trash can…".into());
                    }
                    Err(e) => self.status.push(e),
                },
                Payload::Restored { .. } => {}
            }
        }
    }

    /// Unreleased (`sweep`): while the panel holds nothing of Artifactory,
    /// a listing a day old goes, and the names and numbers it handed out
    /// are those of the listing kept (none without one), with the
    /// restores' outcomes of its versions. Held, nothing changes: a path
    /// into a package keeps naming it.
    fn sweep_at(&mut self, now: Instant, held: &super::sweep::InUse) {
        if !held.is_empty() {
            return;
        }
        if let Load::Ready { at, .. } = &self.listing
            && super::sweep::stale(*at, now)
        {
            self.listing = Load::Idle;
        }
        self.order.clear();
        self.keys.clear();
        self.ids.clear();
        self.held.clear();
        let packages = match &self.listing {
            Load::Ready { packages, .. } => packages.clone(),
            _ => Vec::new(),
        };
        self.number(&packages);
        let ids = &self.ids;
        let restoring = self.restoring.clone();
        self.outcomes
            .retain(|k, _| ids.contains_key(k) || restoring.as_ref() == Some(k));
    }

    /// Give each package a child index and each version a number.
    fn number(&mut self, packages: &[Package]) {
        for p in packages {
            if !self.order.contains(&p.name) {
                self.order.push(p.name.clone());
            }
            for v in &p.versions {
                if !self.ids.contains_key(&v.key) {
                    self.ids
                        .insert(v.key.clone(), VERSION_BASE + self.keys.len() as u64);
                    self.keys.push(v.key.clone());
                }
            }
        }
    }

    fn restored(&mut self, key: Key, outcomes: Vec<(TrashFile, Outcome)>) {
        let n = outcomes.len();
        let ok = outcomes.iter().filter(|(_, o)| o.ok()).count();
        let what = format!("{} {}", key.package, key.version);
        let first_bad = outcomes
            .iter()
            .find(|(_, o)| !o.ok())
            .map(|(f, o)| format!("{}: {}", f.name, o.words(f)));
        say!("artifactory: restore of {what}: {ok} of {n} files restored");
        let kinds: Vec<Kind> = outcomes
            .iter()
            .filter(|(_, o)| o.ok())
            .filter_map(|(f, _)| names::parse_file(&f.name).map(|d| d.kind))
            .collect();
        self.status.push(match (ok, first_bad) {
            (_, None) => format!(
                "{what}: restored {} to {}",
                api::files_words(&kinds),
                key.repo
            ),
            (0, Some(bad)) => format!("{what}: nothing restored · {bad}"),
            (_, Some(bad)) => format!("{what}: {ok} of {n} restored · {bad}"),
        });
        if self.restoring.as_ref() == Some(&key) {
            self.restoring = None;
        }
        self.outcomes.insert(key, outcomes);
        // What is in the trash can changed: read it again.
        if !matches!(self.listing, Load::Loading) {
            self.listing = Load::Idle;
        }
    }

    /// Start what the levels need: the login known, then the listing.
    fn ensure(&mut self, wake: &Waker) {
        if self.login == Login::Unknown {
            self.login = Login::Asking;
            self.spawn(wake, |_, store| {
                Payload::Login(Self::login_of(store.load()))
            });
        }
        if !self.configured()
            || !matches!(self.login, Login::Saved(_))
            || !matches!(self.listing, Load::Idle)
        {
            return;
        }
        self.listing = Load::Loading;
        let (typed, known) = (self.url.clone(), self.base.clone());
        let (repos, aliases) = (self.repos.clone(), self.aliases.clone());
        self.spawn(wake, move |http, store| match store.load() {
            Ok(Some(c)) => {
                let login = Login::Saved(c.user_shown());
                // Where the REST API is: found once per URL, then kept.
                let base = match known {
                    Some(b) => b,
                    None if api::needs_resolving(&typed) => {
                        let r = api::resolve(http, &typed);
                        if !r.found {
                            return Payload::Listed(Err(r.failure()), login, None);
                        }
                        r.base
                    }
                    None => typed,
                };
                Payload::Listed(
                    api::list_trash(http, &base, &c, &repos, &aliases),
                    login,
                    Some(base),
                )
            }
            other => Payload::Listed(
                Err("no credentials saved: Update credentials".into()),
                Self::login_of(other),
                None,
            ),
        });
    }

    /// Where the listing looks: `auto-trashcan`, or its repositories'
    /// folders.
    fn looked_in(&self) -> String {
        if self.repos.is_empty() {
            api::TRASH.to_string()
        } else {
            self.repos
                .iter()
                .map(|r| format!("{}/{r}", api::TRASH))
                .collect::<Vec<_>>()
                .join(", ")
        }
    }

    fn packages(&self) -> Option<&[Package]> {
        match &self.listing {
            Load::Ready { packages, .. } => Some(packages),
            _ => None,
        }
    }

    fn package(&self, child: usize) -> Option<&Package> {
        let name = self.order.get(child)?;
        self.packages()?.iter().find(|p| &p.name == name)
    }

    fn version(&self, id: u64) -> Option<&Version> {
        let key = self.key_of(id)?;
        self.packages()?
            .iter()
            .find(|p| p.name == key.package)?
            .versions
            .iter()
            .find(|v| &v.key == key)
    }

    fn key_of(&self, id: u64) -> Option<&Key> {
        id.checked_sub(VERSION_BASE)
            .and_then(|n| self.keys.get(n as usize))
    }

    fn node(text: &str, hint: String, tag: String, id: u64, child: Option<usize>) -> Row {
        Row::Node {
            source: SourceId::Artifactory,
            text: text.to_string(),
            hint,
            tag,
            id,
            child,
            dim: false,
        }
    }

    fn info(text: &str, id: u64) -> Row {
        Row::Node {
            source: SourceId::Artifactory,
            text: String::new(),
            hint: text.to_string(),
            tag: String::new(),
            id,
            child: None,
            dim: true,
        }
    }

    /// What is missing from the config, for the Settings row: the
    /// field and its config key.
    fn missing(&self) -> Option<String> {
        match (self.url.is_empty(), self.aliases.is_empty()) {
            (false, false) => None,
            (true, true) => {
                Some("Base URL (artifactory_url) and Package prefixes (artifactory_alias)".into())
            }
            (true, false) => Some("Base URL (artifactory_url)".into()),
            (false, true) => Some("Package prefixes (artifactory_alias)".into()),
        }
    }

    /// The top level: the packages, then Update credentials, Test
    /// connection, Refresh and Help; what to set first when something is
    /// missing.
    fn top_rows(&self, q: &str) -> Vec<Row> {
        let mut v = Vec::new();
        if let Some(what) = self.missing() {
            v.push(Self::node(
                "Set the base URL and package prefixes in Settings",
                format!(
                    "Enter opens Settings · {what} (e.g. artifactory.example.com, \
                     pypi-prereleases-local, xxx-xxxx-)"
                ),
                String::new(),
                SETTINGS_ID,
                None,
            ));
        }
        let creds_row = match &self.login {
            Login::None => Some(Self::node(
                "Set credentials",
                "Enter: set credentials (your user ID, then your password or API key)".into(),
                String::new(),
                CREDS_ID,
                None,
            )),
            Login::Unreadable(e) => Some(Self::node(
                "Set credentials",
                format!("Enter: set credentials · {e}"),
                String::new(),
                CREDS_ID,
                None,
            )),
            _ => None,
        };
        let no_login = creds_row.is_some();
        if let Some(r) = creds_row.clone() {
            v.push(r);
        }
        if self.configured() && matches!(self.login, Login::Saved(_)) {
            match &self.listing {
                Load::Idle | Load::Loading => v.push(Self::info("loading the trash can…", INFO_ID)),
                Load::Failed(e) => {
                    v.push(Self::info(e.lines().next().unwrap_or("failed"), ERROR_ID))
                }
                Load::Ready { packages, .. } if packages.is_empty() => v.push(Self::info(
                    &format!(
                        "nothing under {} in {}",
                        self.aliases.join(", "),
                        self.looked_in()
                    ),
                    INFO_ID,
                )),
                Load::Ready { packages, .. } => {
                    let now = api::now_ms();
                    for p in packages {
                        if !super::matches(&p.name, q) {
                            continue;
                        }
                        let Some(child) = self.order.iter().position(|n| n == &p.name) else {
                            continue;
                        };
                        let n = p.versions.len();
                        let mut hint =
                            format!("{n} deleted version{}", if n == 1 { "" } else { "s" });
                        if let Some(ms) = p.newest() {
                            hint.push_str(&format!(
                                " · newest deleted {} ({})",
                                api::utc(ms),
                                api::ago(ms, now)
                            ));
                        }
                        v.push(Self::node(
                            &p.name,
                            hint,
                            n.to_string(),
                            PKG_BASE + child as u64,
                            Some(child),
                        ));
                    }
                }
            }
        }
        let user = match &self.login {
            Login::Saved(u) => format!("user {u} · "),
            _ => String::new(),
        };
        let refreshed = match &self.listing {
            Load::Ready {
                via, at, skipped, ..
            } => {
                let how = match via {
                    Via::Aql => "AQL".to_string(),
                    Via::Storage(s) => format!("the file list (AQL refused: {s})"),
                };
                let mut s = String::new();
                if !self.repos.is_empty() {
                    s.push_str(&format!(" · in {}", self.looked_in()));
                }
                if let Some(b) = self.base.as_ref().filter(|b| **b != self.url) {
                    s.push_str(&format!(" · the API answered at {b}"));
                }
                s.push_str(&format!(
                    " · listed {} s ago via {how}",
                    at.elapsed().as_secs()
                ));
                if *skipped > 0 {
                    s.push_str(&format!(
                        " · {skipped} other file{} under the alias left out",
                        if *skipped == 1 { "" } else { "s" }
                    ));
                }
                s
            }
            _ => String::new(),
        };
        let mut actions = Vec::new();
        if self.configured() && self.repos.is_empty() {
            actions.push(Self::node(
                "Set the repository in Settings (recommended)",
                "Enter opens Settings · Repository (artifactory_repo), e.g. pypi-prereleases-local: \
                 only auto-trashcan/<repo>/ is read, which a login that is not an admin may need"
                    .into(),
                String::new(),
                REPO_ID,
                None,
            ));
        }
        if !no_login {
            actions.push(Self::node(
                "Update credentials",
                format!("{user}Enter: the user ID, then the password or API key"),
                String::new(),
                CREDS_ID,
                None,
            ));
        }
        actions.push(Self::node(
            "Test connection",
            "ping (each URL tried), the login, the trash can and repositories, AQL".into(),
            String::new(),
            TEST_ID,
            None,
        ));
        actions.push(Self::node(
            "Refresh",
            format!("read the trash can again{refreshed}"),
            String::new(),
            REFRESH_ID,
            None,
        ));
        actions.push(Self::node(
            "Help",
            "what this does, the config keys".into(),
            String::new(),
            HELP_ID,
            None,
        ));
        let typed = !q.is_empty();
        v.retain(|r| match r {
            Row::Node { dim: true, .. } => !typed,
            Row::Node { child: Some(_), .. } => true,
            Row::Node { text, .. } => super::matches(text, q),
            _ => true,
        });
        v.extend(
            actions
                .into_iter()
                .filter(|r| matches!(r, Row::Node { text, .. } if super::matches(text, q))),
        );
        v
    }

    /// A version's row: `1.2.3`, its files, when and by whom it was
    /// deleted and from where; the tag says a restore's state.
    fn version_row(&self, v: &Version, text: String) -> Row {
        let mut hint = v.files_words();
        if let Some(ms) = v.deleted_ms {
            hint.push_str(&format!(" · deleted {}", api::utc(ms)));
        }
        if let Some(by) = &v.deleted_by {
            hint.push_str(&format!(" by {by}"));
        }
        hint.push_str(&format!(" · from {}", v.key.repo));
        Self::node(
            &text,
            hint,
            self.restore_tag(&v.key),
            self.ids.get(&v.key).copied().unwrap_or(INFO_ID),
            None,
        )
    }

    fn restore_tag(&self, key: &Key) -> String {
        if self.restoring.as_ref() == Some(key) {
            return "restoring…".into();
        }
        let Some(o) = self.outcomes.get(key) else {
            return String::new();
        };
        let ok = o.iter().filter(|(_, o)| o.ok()).count();
        match ok {
            0 => "not restored".into(),
            n if n == o.len() => "restored".into(),
            n => format!("{n} of {} restored", o.len()),
        }
    }

    fn package_rows(&self, child: usize, q: &str) -> Vec<Row> {
        match &self.listing {
            Load::Idle | Load::Loading => {
                return vec![Self::info("loading the trash can…", INFO_ID)];
            }
            Load::Failed(e) => {
                return vec![Self::info(e.lines().next().unwrap_or("failed"), ERROR_ID)];
            }
            Load::Ready { .. } => {}
        }
        let Some(p) = self.package(child) else {
            let name = self.order.get(child).map_or("it", String::as_str);
            return vec![Self::info(
                &format!("nothing of {name} is left in the trash can"),
                INFO_ID,
            )];
        };
        p.versions
            .iter()
            .map(|v| self.version_row(v, v.key.version.clone()))
            .filter(|r| match r {
                Row::Node { text, hint, .. } => super::matches(text, q) || super::matches(hint, q),
                _ => false,
            })
            .collect()
    }

    /// Footer words for the highlighted row.
    pub fn keys(&self, row: &Row) -> Vec<String> {
        let m = MOD_LABEL;
        let Row::Node { id, child, dim, .. } = row else {
            return Vec::new();
        };
        if *dim {
            return if *id == ERROR_ID {
                vec!["Enter details".into(), format!("{m}r retry")]
            } else {
                Vec::new()
            };
        }
        if child.is_some() {
            return vec!["Enter open".into(), format!("{m}r reload")];
        }
        match *id {
            CREDS_ID => vec!["Enter edit".into()],
            TEST_ID => vec!["Enter run".into()],
            REFRESH_ID => vec!["Enter refresh".into()],
            HELP_ID => vec!["Enter show".into()],
            SETTINGS_ID | REPO_ID => vec!["Enter open Settings".into()],
            _ => vec![
                "Enter details".into(),
                format!("{m}Enter restore (twice)"),
                format!("{m}r reload"),
            ],
        }
    }

    /// Enter on Update credentials: the user ID first (an empty one keeps
    /// the saved one). The footer line.
    pub fn begin_edit(&mut self) -> Option<String> {
        self.edit_seq += 1;
        let mut e = KeyEdit::existing(Step::User, "user ID".into(), false, self.edit_seq);
        e.value = Some(Ok(String::new()));
        self.edit = Some(e);
        self.pending_user = None;
        Some("your Artifactory user ID".into())
    }

    /// Refresh (or `Ctrl+r`): read the trash can again.
    pub fn refresh(&mut self) -> String {
        if !matches!(self.listing, Load::Loading) {
            self.listing = Load::Idle;
        }
        if self.login != Login::Asking {
            self.login = Login::Unknown;
        }
        "reading the trash can again…".into()
    }

    /// `Ctrl+Enter` on a version (its row or its detail): a second press
    /// within 3 s restores its files, each back where it was deleted
    /// from. The footer line; None when `id` is not a version.
    pub fn restore(&mut self, id: u64, wake: &Waker) -> Option<String> {
        if (PKG_BASE..VERSION_BASE).contains(&id) {
            return Some("open the package: Ctrl+Enter restores one of its versions".into());
        }
        let key = self.key_of(id)?.clone();
        if let Some(k) = &self.restoring {
            return Some(format!(
                "restoring {} {}: wait for it",
                k.package, k.version
            ));
        }
        let Some(v) = self.version(id).cloned() else {
            return Some(format!(
                "{} {} is not in the trash can now",
                key.package, key.version
            ));
        };
        let what = format!("{} {}", key.package, key.version);
        if !self.armed.confirm(format!("restore {what} {}", key.repo)) {
            return Some(format!(
                "Ctrl+Enter again within 3 s to restore {what} ({}) to {}",
                v.files_words(),
                key.repo
            ));
        }
        self.restoring = Some(key.clone());
        self.outcomes.remove(&key);
        let base = self.base.clone().unwrap_or_else(|| self.url.clone());
        let files: Vec<TrashFile> = v.files.into_iter().map(|(f, _)| f).collect();
        self.spawn(wake, move |http, store| {
            let outcomes = match store.load() {
                Ok(Some(c)) => files
                    .into_iter()
                    .map(|f| {
                        let o = api::restore(http, &base, &c, &f);
                        (f, o)
                    })
                    .collect(),
                _ => files
                    .into_iter()
                    .map(|f| (f, Outcome::Failed("no credentials saved".into())))
                    .collect(),
            };
            Payload::Restored { key, outcomes }
        });
        Some(format!("restoring {what}…"))
    }

    /// A version's detail: each file's original path, size and deleted
    /// time, and the last restore's outcome of each.
    fn version_text(&self, v: Option<&Version>, key: &Key) -> String {
        let mut t = format!("{} {} · from {}\n", key.package, key.version, key.repo);
        let restored = self.outcomes.get(key);
        if let Some(v) = v {
            if let Some(ms) = v.deleted_ms {
                t.push_str(&format!("deleted {}", api::utc(ms)));
                if let Some(by) = &v.deleted_by {
                    t.push_str(&format!(" by {by}"));
                }
                t.push('\n');
            }
            t.push_str(&format!("{}\n", v.files_words()));
            for (f, _) in &v.files {
                t.push_str(&format!("\n{}\n  {}\n", f.name, f.target()));
                let mut facts = Vec::new();
                if let Some(n) = f.size {
                    facts.push(api::size_words(n));
                }
                if let Some(ms) = f.deleted_ms {
                    facts.push(format!("deleted {}", api::utc(ms)));
                }
                if !facts.is_empty() {
                    t.push_str(&format!("  {}\n", facts.join(" · ")));
                }
                if let Some((_, o)) =
                    restored.and_then(|r| r.iter().find(|(g, _)| g.name == f.name))
                {
                    t.push_str(&format!("  last restore: {}\n", o.words(f)));
                }
            }
        }
        if let Some(r) = restored {
            let gone: Vec<&(TrashFile, Outcome)> = r
                .iter()
                .filter(|(f, _)| !v.is_some_and(|v| v.files.iter().any(|(g, _)| g.name == f.name)))
                .collect();
            if !gone.is_empty() {
                t.push_str("\nlast restore:\n");
                for (f, o) in gone {
                    t.push_str(&format!("  {}: {}\n", f.name, o.words(f)));
                }
            }
        }
        if self.restoring.as_ref() == Some(key) {
            t.push_str("\nrestoring…\n");
        } else if v.is_some() {
            t.push_str("\nCtrl+Enter restores this version only (all of its files); press it again within 3 s.\n");
        }
        t
    }
}

/// The login, edited in the panel's search field: the user ID, then the
/// password (drawn as dots), each on Enter; empty keeps the saved one.
impl KeyEditor for ArtifactorySource {
    fn edit_hint(&self, _naming: bool) -> Option<String> {
        let e = self.edit.as_ref()?;
        let saved = match &self.login {
            Login::Saved(u) => Some(u.as_str()),
            _ => None,
        };
        Some(match (e.at, saved) {
            (Step::User, Some(u)) => {
                format!("Artifactory user ID (now {u}; empty keeps it), then Enter")
            }
            (Step::User, None) => "Artifactory user ID, then Enter (the password next)".into(),
            (Step::Password, Some(_)) => {
                "Password, API key or identity token (empty keeps the saved one), then Enter".into()
            }
            (Step::Password, None) => "Password, API key or identity token, then Enter".into(),
        })
    }

    fn edit_secret(&self) -> Option<bool> {
        self.edit.as_ref().map(|e| e.at == Step::Password)
    }

    fn secret_fixed(&self) -> bool {
        true
    }

    fn take_edit_value(&mut self) -> Option<Result<String, String>> {
        super::env::take_value(&mut self.edit)
    }

    fn name_edit(&mut self, _name: &str) -> Result<(), String> {
        Err("nothing to name here".into())
    }

    /// The user ID is never secret, the password always.
    fn toggle_edit_secret(&mut self) {}

    fn cancel_edit(&mut self) {
        self.edit = None;
        self.pending_user = None;
    }

    fn save_edit(&mut self, value: &str, wake: &Waker) -> Option<String> {
        let e = self.edit.take()?;
        let saved = matches!(self.login, Login::Saved(_));
        match e.at {
            Step::User => {
                let user = value.trim();
                if user.is_empty() && !saved {
                    return Some("a user ID is needed".into());
                }
                self.pending_user = (!user.is_empty()).then(|| user.to_string());
                self.edit_seq += 1;
                let mut next =
                    KeyEdit::existing(Step::Password, "password".into(), true, self.edit_seq);
                next.value = Some(Ok(String::new()));
                self.edit = Some(next);
                Some("now the password, API key or identity token".into())
            }
            Step::Password => {
                let user = self.pending_user.take();
                if value.is_empty() && !saved {
                    return Some("a password or API key is needed".into());
                }
                let password = (!value.is_empty()).then(|| value.to_string());
                self.spawn(wake, move |_, store| {
                    let old = store.load().ok().flatten();
                    let c = Creds {
                        user: user
                            .or_else(|| old.as_ref().map(|o| o.user.clone()))
                            .unwrap_or_default(),
                        password: password
                            .or_else(|| old.as_ref().map(|o| o.password.clone()))
                            .unwrap_or_default(),
                    };
                    if c.user.is_empty() || c.password.is_empty() {
                        return Payload::Saved(Err(
                            "both a user ID and a password are needed".into()
                        ));
                    }
                    let r = store.save(&c).map(|()| c.user_shown());
                    match &r {
                        Ok(_) => say!("artifactory: credentials saved (encrypted)"),
                        Err(e) => say!("artifactory: credentials not saved: {e}"),
                    }
                    Payload::Saved(r)
                });
                Some("saving the credentials…".into())
            }
        }
    }

    fn begin_new(&mut self, _path: &[usize], _row: Option<u64>) -> bool {
        false
    }

    fn toggle_env_reveal(&mut self, _path: &[usize], _wake: &Waker) -> Option<String> {
        None
    }

    fn delete_key(&mut self, _id: u64, _wake: &Waker) -> Option<String> {
        None
    }
}

impl Source for ArtifactorySource {
    fn id(&self) -> SourceId {
        SourceId::Artifactory
    }

    fn name(&self) -> &str {
        NAME
    }

    fn sections(&self) -> &[&str] {
        &[]
    }

    /// Root search: the versions of the packages listed so far whose name
    /// matches (nothing is fetched from the root).
    fn rows(&self, _section: usize, query: &str) -> Vec<Row> {
        let q = query.trim().to_lowercase();
        let Some(packages) = self.packages().filter(|_| !q.is_empty()) else {
            return Vec::new();
        };
        packages
            .iter()
            .filter(|p| super::matches(&p.name, &q))
            .flat_map(|p| p.versions.iter())
            .map(|v| self.version_row(v, format!("{} {}", v.key.package, v.key.version)))
            .collect()
    }

    fn activate(&self, row: &Row) -> Action {
        let Row::Node {
            source: SourceId::Artifactory,
            id,
            child,
            ..
        } = row
        else {
            return Action::Nothing;
        };
        if let Some(i) = child {
            return Action::Descend(*i);
        }
        match *id {
            INFO_ID => Action::Nothing,
            CREDS_ID => Action::Artifactory(Op::EditCredentials),
            REFRESH_ID => Action::Artifactory(Op::Refresh),
            SETTINGS_ID | REPO_ID => Action::Artifactory(Op::Settings),
            id => Action::Detail(id),
        }
    }

    fn is_tree(&self) -> bool {
        true
    }

    fn rows_at(&self, path: &[usize], _section: usize, query: &str) -> Vec<Row> {
        let q = query.trim().to_lowercase();
        match path {
            [] => self.top_rows(&q),
            [child] => self.package_rows(*child, &q),
            _ => Vec::new(),
        }
    }

    fn crumbs(&self, path: &[usize]) -> Vec<String> {
        let mut v = vec![NAME.to_string()];
        if let Some(name) = path.first().and_then(|&c| self.order.get(c)) {
            v.push(name.clone());
        }
        v
    }

    fn detail(&self, id: u64) -> Option<Detail> {
        let text = |t: String| Body::Text {
            text: t,
            truncated: false,
        };
        match id {
            INFO_ID => None,
            ERROR_ID => match &self.listing {
                Load::Failed(e) => Some(Detail {
                    title: "Listing the trash can failed".into(),
                    body: Body::Failed(e.clone()),
                }),
                _ => None,
            },
            HELP_ID => Some(Detail {
                title: "Artifactory: help".into(),
                body: text(HELP.into()),
            }),
            TEST_ID => Some(Detail {
                title: format!("Test connection · {}", self.url),
                body: match &self.test {
                    None => Body::Loading,
                    Some(t) => text(t.clone()),
                },
            }),
            id => {
                let key = self.key_of(id)?;
                let v = self.version(id).or_else(|| self.held.get(&id));
                Some(Detail {
                    title: format!("{} {}", key.package, key.version),
                    body: text(self.version_text(v, key)),
                })
            }
        }
    }

    fn sweep(&mut self, now: Instant, held: &super::sweep::InUse) {
        self.sweep_at(now, held);
    }

    fn on_open(&mut self) {
        self.receive();
        let stale = match &self.listing {
            Load::Ready { at, .. } => at.elapsed() > FRESH,
            Load::Failed(_) => true,
            Load::Idle | Load::Loading => false,
        };
        if stale {
            self.listing = Load::Idle;
        }
        if self.login != Login::Asking {
            self.login = Login::Unknown;
        }
    }

    fn visit(&mut self, _path: &[usize], _query: &str, wake: &Waker) {
        self.receive();
        self.ensure(wake);
    }

    fn visit_root(&mut self, _query: &str, _wake: &Waker) {
        self.receive();
    }

    fn reload(&mut self, _path: &[usize]) {
        let msg = self.refresh();
        self.status.push(msg);
    }

    fn open_detail(&mut self, id: u64, wake: &Waker) {
        match id {
            TEST_ID => {
                self.test = None;
                let (base, repos) = (self.url.clone(), self.repos.clone());
                if base.is_empty() {
                    self.test = Some(
                        "the Base URL (artifactory_url) is not set: set it in Settings › Artifactory"
                            .into(),
                    );
                    return;
                }
                self.spawn(wake, move |http, store| {
                    let c = store.load().ok().flatten();
                    Payload::Tested(api::test(http, &base, c.as_ref(), &repos))
                });
            }
            id if id >= VERSION_BASE => {
                if let Some(v) = self.version(id).cloned() {
                    self.held.insert(id, v);
                }
            }
            _ => {}
        }
    }

    fn close_detail(&mut self, id: u64) {
        self.held.remove(&id);
        if id == TEST_ID {
            self.test = None;
        }
    }

    fn detail_keys(&self, id: u64) -> Vec<String> {
        if self.key_of(id).is_some() {
            vec![format!("{MOD_LABEL}Enter restore (twice)")]
        } else {
            Vec::new()
        }
    }

    fn take_status(&mut self) -> Option<String> {
        self.receive();
        self.status.pop()
    }

    /// A login being typed, and a first restore press, do not outlive the
    /// panel.
    fn on_hide(&mut self) {
        self.edit = None;
        self.pending_user = None;
        self.armed.clear();
    }
}

#[cfg(test)]
pub(crate) mod tests;
