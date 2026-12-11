//! Keys (3.51.0, System › Keys, jump `y`): every installed klugutils
//! product's keys in one search. "finding keybind for something we have
//! developed has been a royal pain ... the help needs to run across
//! everything" (the user).
//!
//! Each product prints its key table as `<product> keys --json`
//! (`klug_help::Help::to_json`, schema 1: `{"schema":1,"product":"…",
//! "keys":[{"keys","what","topic","section"}]}`); Pluck's own table is
//! read in-process (`keys::help`).
//!
//! - The binaries are found the way the other sources find theirs
//!   (`$PATH`, `~/.local/bin`, `/opt/homebrew/bin`, `/usr/local/bin`).
//!   Ermine is asked through `ermine`, the app's binary, which answers
//!   `--version` and `keys` before it loads anything (`ermine-cli keys`
//!   would go to a running Ermine).
//! - **Only a product new enough is asked for its keys.** An older one
//!   may take `keys` for something else: an Ermine before 3.15.0 opens it
//!   as a page (a window), a Tatami before 3.1.0 shows its help on screen,
//!   a Kludge before 8.16.0 runs a search that writes to its store. So each
//!   is first asked `--version` (windowless and side-effect free in every
//!   product); `keys --json` runs only when that says at least the first
//!   version with the shared export (`PRODUCTS`). Too old, a version that
//!   does not read as `X.Y.Z`, or `--version` failing: listed once as
//!   `ermine: no key list (update it — needs 3.15.0)`, and `keys` never
//!   runs on it.
//! - Each answer (the version and the keys) is kept, keyed by the binary's
//!   path, modification time and size, and those of the program a
//!   launcher script `exec`s (`~/.local/bin/ermine` runs the app's): a new
//!   build is asked again when the source opens (and every few seconds
//!   while it shows); `Ctrl+r` asks every one again.
//! - Every call runs on a worker thread with a 2 s deadline (a product
//!   that hangs is killed); one that is missing or fails is listed once
//!   and never holds the others back.
//! - Nothing typed: the products, then a product's topics, then a topic's
//!   keys (the same drill-down as the help). A word: the rows of every
//!   product that hold every word, `product · topic · keys  what`. Enter
//!   on one copies its keys.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use serde_json::Value;

use super::{Action, Source, SourceId, Waker};
use crate::app::Row;

pub const NAME: &str = "Keys";

/// A product Keys asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spec {
    /// Its name in the list.
    pub name: &'static str,
    /// The binary asked.
    pub bin: &'static str,
    /// The first version whose `keys --json` is the shared export: an
    /// older one is never given `keys`.
    pub needs: Version,
}

/// The products asked, in the order they are listed.
pub const PRODUCTS: [Spec; 6] = [
    Spec {
        name: "ply",
        bin: "ply",
        needs: Version(3, 25, 0),
    },
    Spec {
        name: "kludge",
        bin: "kludge",
        needs: Version(8, 16, 0),
    },
    Spec {
        name: "issei",
        bin: "issei",
        needs: Version(7, 2, 0),
    },
    Spec {
        name: "tatami",
        bin: "tatami",
        needs: Version(3, 1, 0),
    },
    Spec {
        name: "ermine",
        bin: "ermine",
        needs: Version(3, 15, 0),
    },
    Spec {
        name: "yoink",
        bin: "yoink",
        needs: Version(2, 4, 0),
    },
];

/// Pluck's own name in the list (its table is read in-process).
pub const PLUCK: &str = "pluck";

/// How long a product has to answer, `--version` and `keys` each.
pub const TIMEOUT: Duration = Duration::from_secs(2);
/// How often the binaries are looked at again while the source shows.
const RESTAT: Duration = Duration::from_secs(5);
/// The most output kept from one answer.
const CAP: usize = 4 * 1024 * 1024;
/// The most a launcher script is read to find what it `exec`s.
const SCRIPT_MAX: u64 = 4096;

/// `X.Y.Z`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub u32, pub u32, pub u32);

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

impl Version {
    /// `1.2.3`, `v1.2.3`, `1.2.3-rc1`, `1.2.3+abc`.
    fn parse(word: &str) -> Option<Version> {
        let w = word.strip_prefix('v').unwrap_or(word);
        let core = w.split(['-', '+']).next()?;
        let mut it = core.split('.');
        let v = Version(
            it.next()?.parse().ok()?,
            it.next()?.parse().ok()?,
            it.next()?.parse().ok()?,
        );
        it.next().is_none().then_some(v)
    }
}

/// The version `--version` printed: the first word that reads as `X.Y.Z`
/// on its first line (`ply 3.25.0`, `tatami 3.1.0 (protocol 4)`, Kludge's
/// `:(){:k|…};: 8.16.0`).
pub fn version_in(text: &str) -> Option<Version> {
    text.lines()
        .next()?
        .split_whitespace()
        .find_map(Version::parse)
}

/// One key row of a product.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyRow {
    pub keys: String,
    pub what: String,
    pub topic: String,
    pub section: String,
}

/// What a product said.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Listing {
    /// Being asked.
    Asking,
    /// Its whole table.
    Rows(Vec<KeyRow>),
    /// Older than its shared export, or no version read: never given
    /// `keys`. `why` is for the log.
    Old { needs: Version, why: String },
    /// No list: not found, or new enough but `keys --json` failed, timed
    /// out or printed something else. `why` is for the log.
    Missing { found: bool, why: String },
}

/// A binary as it is on disk, and the program it `exec`s when it is a
/// launcher script: a change in either means a new build to ask again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub path: PathBuf,
    pub mtime: Option<SystemTime>,
    pub size: u64,
    /// What a launcher script runs (`exec "/Applications/…/ermine" "$@"`),
    /// stamped the same way.
    pub runs: Option<Box<Stamp>>,
}

impl Stamp {
    pub fn of(path: &Path) -> Option<Stamp> {
        Stamp::at(path, true)
    }

    fn at(path: &Path, follow: bool) -> Option<Stamp> {
        // Symlinks followed: the file's own time and size.
        let m = std::fs::metadata(path).ok()?;
        let runs = if follow && m.len() <= SCRIPT_MAX {
            launched_by(path).and_then(|p| Stamp::at(&p, false).map(Box::new))
        } else {
            None
        };
        Some(Stamp {
            path: path.to_path_buf(),
            mtime: m.modified().ok(),
            size: m.len(),
            runs,
        })
    }
}

/// The absolute program a small `#!` script `exec`s, if it is one.
fn launched_by(path: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(path).ok()?;
    if !text.starts_with("#!") {
        return None;
    }
    text.lines().find_map(|l| {
        let rest = l.trim().strip_prefix("exec ")?.trim_start();
        let prog = match rest.strip_prefix('"') {
            Some(q) => q.split('"').next()?,
            None => rest.split_whitespace().next()?,
        };
        let p = PathBuf::from(prog);
        p.is_absolute().then_some(p)
    })
}

/// How a product's answer parsed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Parsed {
    /// The shared schema 1 (`klug_help::SCHEMA`).
    Schema(Vec<KeyRow>),
    /// Kludge's older array of hits (`[{key, what, tab, …}]`).
    Old(Vec<KeyRow>),
}

impl Parsed {
    pub fn rows(self) -> Vec<KeyRow> {
        match self {
            Parsed::Schema(r) | Parsed::Old(r) => r,
        }
    }
}

fn text_of(v: &Value, k: &str) -> String {
    v.get(k)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// A `keys --json` output: the shared schema 1, or Kludge's older
/// `[{key, what, tab, section, source, score}]` (its tab is the topic).
/// Anything else, or a schema this does not know, is an error.
pub fn parse(text: &str) -> Result<Parsed, String> {
    let v: Value = serde_json::from_str(text.trim()).map_err(|e| format!("not JSON: {e}"))?;
    match &v {
        Value::Object(o) => {
            let schema = o.get("schema").and_then(Value::as_u64);
            if schema != Some(u64::from(klug_help::SCHEMA)) {
                return Err(format!("schema {schema:?}, not {}", klug_help::SCHEMA));
            }
            let keys = o
                .get("keys")
                .and_then(Value::as_array)
                .ok_or("no keys array")?;
            Ok(Parsed::Schema(
                keys.iter()
                    .map(|r| KeyRow {
                        keys: text_of(r, "keys"),
                        what: text_of(r, "what"),
                        topic: text_of(r, "topic"),
                        section: text_of(r, "section"),
                    })
                    .filter(|r| !r.keys.is_empty() || !r.what.is_empty())
                    .collect(),
            ))
        }
        Value::Array(a) => Ok(Parsed::Old(
            a.iter()
                .filter(|r| r.get("key").is_some())
                .map(|r| {
                    let tab = text_of(r, "tab");
                    KeyRow {
                        keys: text_of(r, "key"),
                        what: text_of(r, "what"),
                        topic: if tab.is_empty() { "other".into() } else { tab },
                        section: text_of(r, "section"),
                    }
                })
                .collect(),
        )),
        _ => Err("neither the schema nor a list".into()),
    }
}

/// Finds a product's binary (None: not installed).
pub type Locate = Arc<dyn Fn(&str) -> Option<PathBuf> + Send + Sync>;

/// The usual places: `$PATH`, `~/.local/bin`, `/opt/homebrew/bin`,
/// `/usr/local/bin` (launchd's PATH is minimal).
pub fn locate_installed() -> Locate {
    Arc::new(|bin: &str| {
        let home = directories::BaseDirs::new().map(|d| d.home_dir().to_path_buf());
        super::cli::find_binary(
            bin,
            std::env::var_os("PATH").as_deref(),
            home.as_deref(),
            crate::command::is_executable,
        )
    })
}

/// Ask `bin --version`, then, only when it is at least `needs`,
/// `bin keys --json`. Blocking, at most `TIMEOUT` each.
pub fn ask(bin: &Path, needs: Version) -> Listing {
    let old = |why: String| Listing::Old { needs, why };
    let (_, out) = crate::command::run_with(bin, &["--version"], TIMEOUT, None, CAP);
    let said = match out {
        Ok(o) => o.text,
        Err(crate::command::Failure::TimedOut) => {
            return old("--version did not answer in 2 s".into());
        }
        Err(e) => return old(format!("--version: {e}")),
    };
    let Some(v) = version_in(&said) else {
        let first = said.lines().next().unwrap_or_default();
        return old(format!("--version said {first:?}, no X.Y.Z"));
    };
    if v < needs {
        return old(format!("version {v}"));
    }
    let (_, out) = crate::command::run_with(bin, &["keys", "--json"], TIMEOUT, None, CAP);
    let found = |why: String| Listing::Missing { found: true, why };
    match out {
        Ok(o) => match parse(&o.text) {
            Ok(p) => Listing::Rows(p.rows()),
            Err(e) => found(format!("{v}: keys --json: {e}")),
        },
        Err(crate::command::Failure::TimedOut) => {
            found(format!("{v}: keys --json did not answer in 2 s"))
        }
        Err(e) => found(format!("{v}: keys --json: {e}")),
    }
}

/// A product as the source knows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Product {
    pub name: String,
    pub bin: &'static str,
    pub needs: Version,
    /// The binary when it was last asked (None: not found).
    pub stamp: Option<Stamp>,
    pub listing: Listing,
}

/// What a worker sends back.
struct Answer {
    name: String,
    stamp: Option<Stamp>,
    listing: Listing,
}

/// Pluck's own rows, read in-process.
pub type Own = Arc<dyn Fn() -> Vec<KeyRow> + Send + Sync>;

fn pluck_rows() -> Vec<KeyRow> {
    let cfg = if crate::config::is_initialized() {
        crate::config::get()
    } else {
        crate::config::Config::default()
    };
    let help = crate::keys::help(&cfg);
    help.rows()
        .into_iter()
        .map(|r| KeyRow {
            keys: r.keys.clone(),
            what: r.what.clone(),
            topic: klug_help::topic_of(r).to_string(),
            section: r.section.id().to_string(),
        })
        .collect()
}

pub struct KeysSource {
    products: Vec<Product>,
    own: Own,
    locate: Locate,
    tx: Sender<Answer>,
    rx: Receiver<Answer>,
    /// The products being asked now.
    asking: Arc<Mutex<Vec<String>>>,
    /// When the binaries were last looked at.
    statted: Option<Instant>,
    /// Pluck's rows, read when the source opens.
    pluck: Vec<KeyRow>,
    /// `Ctrl+r` was pressed: every product is asked again.
    force: bool,
}

impl KeysSource {
    pub fn new() -> KeysSource {
        KeysSource::with(locate_installed(), Arc::new(pluck_rows))
    }

    /// Products found by `locate`, Pluck's own rows from `own` (a test's).
    pub fn with(locate: Locate, own: Own) -> KeysSource {
        let (tx, rx) = mpsc::channel();
        KeysSource {
            products: PRODUCTS
                .iter()
                .map(|s| Product {
                    name: s.name.to_string(),
                    bin: s.bin,
                    needs: s.needs,
                    stamp: None,
                    listing: Listing::Asking,
                })
                .collect(),
            own,
            locate,
            tx,
            rx,
            asking: Arc::new(Mutex::new(Vec::new())),
            statted: None,
            pluck: Vec::new(),
            force: false,
        }
    }

    /// For a test's panel: no product found (nothing is run), Pluck's own
    /// table.
    #[cfg(test)]
    pub fn offline() -> KeysSource {
        KeysSource::with(Arc::new(|_: &str| None), Arc::new(pluck_rows))
    }

    /// For a test: every product's first version with the export is
    /// `needs` (the real-binaries proof, whose builds predate the bump).
    #[cfg(test)]
    pub fn needing(mut self, needs: Version) -> KeysSource {
        for p in &mut self.products {
            p.needs = needs;
        }
        self
    }

    #[cfg(test)]
    pub fn products(&self) -> &[Product] {
        &self.products
    }

    /// Look at every binary; ask each one that is new or changed since it
    /// was asked (`all`: every one). Off the UI thread.
    pub fn refresh(&mut self, all: bool, wake: &Waker) {
        self.statted = Some(Instant::now());
        for p in &mut self.products {
            let stamp = (self.locate)(p.bin).and_then(|path| Stamp::of(&path));
            let same = p.stamp == stamp && !matches!(p.listing, Listing::Asking);
            if same && !all {
                continue;
            }
            let name = p.name.clone();
            let busy = self.asking.lock().map_or(true, |a| a.contains(&name));
            if busy {
                continue;
            }
            let Some(st) = stamp else {
                p.stamp = None;
                p.listing = Listing::Missing {
                    found: false,
                    why: format!(
                        "no {} in PATH, ~/.local/bin, /opt/homebrew/bin or /usr/local/bin",
                        p.bin
                    ),
                };
                continue;
            };
            p.listing = Listing::Asking;
            if let Ok(mut a) = self.asking.lock() {
                a.push(name.clone());
            }
            let (tx, asking, wake, needs) =
                (self.tx.clone(), self.asking.clone(), wake.clone(), p.needs);
            std::thread::spawn(move || {
                let listing = ask(&st.path, needs);
                match &listing {
                    Listing::Old { why, .. } | Listing::Missing { why, .. } => {
                        say!("keys: {name}: {why}");
                    }
                    _ => {}
                }
                if let Ok(mut a) = asking.lock() {
                    a.retain(|n| *n != name);
                }
                let _ = tx.send(Answer {
                    name,
                    stamp: Some(st),
                    listing,
                });
                wake();
            });
        }
    }

    /// Take in what the workers answered.
    pub fn receive(&mut self) {
        while let Ok(a) = self.rx.try_recv() {
            if let Some(p) = self.products.iter_mut().find(|p| p.name == a.name) {
                p.stamp = a.stamp;
                p.listing = a.listing;
            }
        }
    }

    /// Every product with its rows: Pluck first, then the others with a
    /// table.
    fn tables(&self) -> Vec<(String, Vec<KeyRow>)> {
        let mut v = vec![(PLUCK.to_string(), self.pluck.clone())];
        for p in &self.products {
            if let Listing::Rows(r) = &p.listing {
                v.push((p.name.clone(), r.clone()));
            }
        }
        v
    }

    /// The products with no table, as their one line each.
    pub fn missing_lines(&self) -> Vec<String> {
        self.products
            .iter()
            .filter_map(|p| match &p.listing {
                Listing::Missing { found: false, .. } => {
                    Some(format!("{}: no key list (not installed)", p.name))
                }
                Listing::Missing { found: true, .. } => {
                    Some(format!("{}: no key list (update it)", p.name))
                }
                Listing::Old { needs, .. } => Some(format!(
                    "{}: no key list (update it — needs {needs})",
                    p.name
                )),
                _ => None,
            })
            .collect()
    }

    /// The topics of `rows`, in the order they first appear, with counts.
    fn topics(rows: &[KeyRow]) -> Vec<(String, usize)> {
        let mut out: Vec<(String, usize)> = Vec::new();
        for r in rows {
            match out.iter_mut().find(|(t, _)| *t == r.topic) {
                Some((_, n)) => *n += 1,
                None => out.push((r.topic.clone(), 1)),
            }
        }
        out
    }

    fn node(text: String, hint: String, tag: String, id: u64, child: Option<usize>) -> Row {
        Row::Node {
            source: SourceId::Keys,
            text,
            hint,
            tag,
            id,
            child,
            dim: false,
        }
    }

    fn note(text: String, id: u64) -> Row {
        Row::Node {
            source: SourceId::Keys,
            text,
            hint: String::new(),
            tag: String::new(),
            id,
            child: None,
            dim: true,
        }
    }

    /// A key row's id: its table and its index there.
    fn key_id(table: usize, row: usize) -> u64 {
        KEY_TAG | ((table as u64) << 32) | row as u64
    }

    /// The keys of key row `id`.
    fn keys_of(&self, id: u64) -> Option<String> {
        if id & KEY_TAG == 0 {
            return None;
        }
        let table = ((id & !KEY_TAG) >> 32) as usize;
        let row = (id & 0xFFFF_FFFF) as usize;
        let tables = self.tables();
        tables.get(table)?.1.get(row).map(|r| r.keys.clone())
    }

    fn hits(&self, path: &[usize], query: &str) -> Vec<Row> {
        let q = query.trim().to_lowercase();
        let mut out = Vec::new();
        for (t, (name, rows)) in self.tables().iter().enumerate() {
            if let Some(&p) = path.first()
                && p != t
            {
                continue;
            }
            let topic = path
                .get(1)
                .and_then(|&i| Self::topics(rows).get(i).cloned());
            for (i, r) in rows.iter().enumerate() {
                if topic.as_ref().is_some_and(|(n, _)| *n != r.topic) {
                    continue;
                }
                let hay = format!("{name} {} {} {} {}", r.topic, r.section, r.keys, r.what);
                if !klug_help::matches(&hay, &q) {
                    continue;
                }
                let text = match path.len() {
                    0 => format!("{name} · {} · {}", r.topic, r.keys),
                    1 => format!("{} · {}", r.topic, r.keys),
                    _ => r.keys.clone(),
                };
                out.push(Self::node(
                    text,
                    r.what.clone(),
                    String::new(),
                    Self::key_id(t, i),
                    None,
                ));
            }
        }
        if path.is_empty() {
            let asking: Vec<String> = self
                .products
                .iter()
                .filter(|p| p.listing == Listing::Asking)
                .map(|p| p.name.clone())
                .collect();
            if !asking.is_empty() {
                out.push(Self::note(
                    format!("asking {}…", asking.join(", ")),
                    INFO_ID,
                ));
            }
            let missing: Vec<String> = self
                .products
                .iter()
                .filter(|p| matches!(p.listing, Listing::Missing { .. } | Listing::Old { .. }))
                .map(|p| p.name.clone())
                .collect();
            if !missing.is_empty() {
                out.push(Self::note(
                    format!(
                        "no key list: {} (update or install them)",
                        missing.join(", ")
                    ),
                    INFO_ID,
                ));
            }
        }
        out
    }

    fn top(&self) -> Vec<Row> {
        let mut out = Vec::new();
        for (t, (name, rows)) in self.tables().iter().enumerate() {
            out.push(Self::node(
                name.clone(),
                format!("{} topics", Self::topics(rows).len()),
                format!("{} keys", rows.len()),
                PRODUCT_TAG | t as u64,
                Some(t),
            ));
        }
        for p in &self.products {
            if p.listing == Listing::Asking {
                out.push(Self::note(format!("{}: asking…", p.name), INFO_ID));
            }
        }
        for line in self.missing_lines() {
            out.push(Self::note(line, INFO_ID));
        }
        out
    }
}

/// A product row's id carries this, its table's index below.
const PRODUCT_TAG: u64 = 1 << 62;
/// A topic row's.
const TOPIC_TAG: u64 = 1 << 61;
/// A key row's.
const KEY_TAG: u64 = 1 << 60;
/// A note (asking…, no key list).
const INFO_ID: u64 = u64::MAX;

impl Source for KeysSource {
    fn id(&self) -> SourceId {
        SourceId::Keys
    }

    fn name(&self) -> &str {
        NAME
    }

    fn sections(&self) -> &[&str] {
        &[]
    }

    /// Root search: none here (the main menu's search finds the entry).
    fn rows(&self, _section: usize, _query: &str) -> Vec<Row> {
        Vec::new()
    }

    fn hint(&self) -> String {
        "Search every product's keys: what do you want to do?".into()
    }

    fn is_tree(&self) -> bool {
        true
    }

    fn rows_at(&self, path: &[usize], _section: usize, query: &str) -> Vec<Row> {
        if !query.trim().is_empty() {
            return self.hits(path, query);
        }
        let tables = self.tables();
        match path {
            [] => self.top(),
            [p] => match tables.get(*p) {
                Some((_, rows)) => Self::topics(rows)
                    .into_iter()
                    .enumerate()
                    .map(|(i, (t, n))| {
                        Self::node(
                            t,
                            String::new(),
                            format!("{n} keys"),
                            TOPIC_TAG | i as u64,
                            Some(i),
                        )
                    })
                    .collect(),
                None => Vec::new(),
            },
            _ => self.hits(path, ""),
        }
    }

    fn crumbs(&self, path: &[usize]) -> Vec<String> {
        let mut v = vec![NAME.to_string()];
        let tables = self.tables();
        if let Some((name, rows)) = path.first().and_then(|&p| tables.get(p)) {
            v.push(name.clone());
            if let Some((t, _)) = path
                .get(1)
                .and_then(|&i| Self::topics(rows).get(i).cloned())
            {
                v.push(t);
            }
        }
        v
    }

    fn activate(&self, row: &Row) -> Action {
        match row {
            Row::Node {
                source: SourceId::Keys,
                child: Some(c),
                ..
            } => Action::Descend(*c),
            Row::Node {
                source: SourceId::Keys,
                id,
                dim: false,
                ..
            } => self.keys_of(*id).map_or(Action::Nothing, Action::CopyKeys),
            _ => Action::Nothing,
        }
    }

    fn on_open(&mut self) {
        self.pluck = (self.own)();
        self.statted = None;
    }

    fn visit(&mut self, _path: &[usize], _query: &str, wake: &Waker) {
        self.receive();
        if self.statted.is_none_or(|t| t.elapsed() >= RESTAT) {
            let all = std::mem::take(&mut self.force);
            self.refresh(all, wake);
        }
        if self.pluck.is_empty() {
            self.pluck = (self.own)();
        }
    }

    /// `Ctrl+r`: ask every product again.
    fn reload(&mut self, _path: &[usize]) {
        self.statted = None;
        self.force = true;
        self.pluck = (self.own)();
    }

    fn take_status(&mut self) -> Option<String> {
        self.receive();
        None
    }
}

#[cfg(test)]
mod tests;
