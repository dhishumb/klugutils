//! Passwords (3.35.0, plan `docs/plans/yoink-2.0.md`, Design 9): "lets
//! get yoink integrated and make sure its compliant" (the user). The
//! user's own password manager, Yoink 2.0.0, through its CLI (Design 8's
//! contract: JSON on stdout; exit 0 ok, 1 not found, 2 usage, 3 locked or
//! no key). A root entry right after Notes, shown when `yoink` is found
//! (`$PATH`, then `~/.local/bin`, as the other tools).
//!
//! ```text
//! Passwords                 type: a title, a username, a site, a tag
//!   New password…         › length and symbols; Enter copies one
//!   GitHub        vgupta             github.com
//!   Work VPN      vikram.gupta       vpn.work.example
//!   Visa card                        card
//!
//! locked (exit 3)           The vault is locked · Enter unlocks it in a terminal
//! ```
//!
//! - **The list** is `yoink ls --json` (no secrets in it), read on a
//!   thread once per panel show (by Passwords' top, or by a root search),
//!   searched by title, username, URL and tags. A row shows the title and
//!   the username, never a password. Root search finds a login by title.
//! - **Enter** runs `yoink reveal <id> --field password` (a card's
//!   `card.number`, a note's `notes`) after the panel hid; the value is read from the
//!   child's stdout pipe, never put in argv or the log, and goes through
//!   `paste::paste_secret`: capture suppressed (never in history), and
//!   off the clipboard once pasted, or after `paste::SECRET_LINGER`.
//! - **Ctrl+u** copies the username as a normal clip (it is not secret).
//! - **Ctrl+o** opens the login's site in the Browser entry (Ermine, else
//!   the default browser), then puts the password on the clipboard the
//!   same way, without a paste keystroke (`paste::copy_secret`: the focus
//!   is in the browser, maybe in its address bar).
//! - **New password…** asks the length and symbols in the search field
//!   (`24`, `no symbols`), runs `yoink gen`, and copies the result as a
//!   secret. **Save as login…** under it asks `title, username, URL` and
//!   runs `yoink gen --save <title> [--username u] [--url u]`.
//! - **Locked** (exit 3: no key, or the Keychain refused it without a
//!   prompt): one row, whose Enter runs `yoink store unlock` in a terminal
//!   session (`terminal::open`, Plyterm first, as Containers' shells), where
//!   the Keychain can ask. The list is read again on the next show.

use std::collections::hash_map::DefaultHasher;
use std::ffi::OsStr;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::Value;

use super::cli::{self, Bin, Runner, Tool};
use super::{Action, Source, SourceId, Waker};
use crate::app::Row;
use crate::command;
use crate::platform::MOD_LABEL;

pub const NAME: &str = "Passwords";

/// What an older Yoink's usage error turns into.
pub const NEEDS_NEWER: &str = "needs Yoink 2.0.0";

/// Yoink's calls in the log and in what a failure says.
pub const TOOL: Tool = Tool {
    log: "yoink",
    name: "Yoink",
    newer: NEEDS_NEWER,
};

/// Design 8's exit codes Pluck tells apart (2, usage, is a failure like
/// any other: an older Yoink's is `NEEDS_NEWER`).
pub const EXIT_NOT_FOUND: i32 = 1;
pub const EXIT_LOCKED: i32 = 3;

/// A listing, a reveal, a generation: Yoink reads the Keychain with
/// dialogs off, so it answers or refuses quickly.
const TIMEOUT: Duration = Duration::from_secs(10);

/// The locked row.
pub const LOCKED_LINE: &str = "The vault is locked · Enter unlocks it in a terminal";
/// The terminal window's title for `yoink store unlock`.
pub const UNLOCK_TITLE: &str = "Yoink unlock";

/// Generated passwords: Yoink's range, and Pluck's default.
pub const GEN_MIN: u32 = 8;
pub const GEN_MAX: u32 = 128;
pub const GEN_DEFAULT: Gen = Gen {
    length: 20,
    symbols: true,
};

// Row ids. A login's is a hash of its Yoink id with the top two bits
// clear; the rest have both set.
const SPECIAL: u64 = 0xC000_0000_0000_0000;
const NEW_ID: u64 = SPECIAL | 1;
const LOCKED_ID: u64 = SPECIAL | 2;
const INFO_ID: u64 = SPECIAL | 3;
const SAVE_ROW_ID: u64 = SPECIAL | 4;
const SAVE_ID: u64 = SPECIAL | 5;
/// A generate row: `GEN_TAG | length << 1 | symbols`.
const GEN_TAG: u64 = 0xE000_0000_0000_0000;

/// The `yoink` CLI, looked up once per run.
pub fn detect() -> Option<PathBuf> {
    static BIN: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    BIN.get_or_init(|| {
        let home = directories::BaseDirs::new().map(|d| d.home_dir().to_path_buf());
        let found = find_binary(
            std::env::var_os("PATH").as_deref(),
            home.as_deref(),
            command::is_executable,
        );
        match &found {
            Some(p) => say!("yoink: found {}", p.display()),
            None => say!(
                "yoink: no yoink CLI in PATH, ~/.local/bin, /opt/homebrew/bin or /usr/local/bin; \
                 the Passwords entry is off"
            ),
        }
        found
    })
    .clone()
}

/// The first `yoink` among `$PATH`, `~/.local/bin`, `/opt/homebrew/bin`
/// and `/usr/local/bin` that `is_exe` accepts.
pub fn find_binary(
    path_var: Option<&OsStr>,
    home: Option<&Path>,
    is_exe: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    cli::find_binary("yoink", path_var, home, is_exe)
}

/// One entry of `yoink ls --json`: no secrets in it.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Login {
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    /// `"Login"`, `"CreditCard"`, `"SecureNote"` or `{"Custom": "…"}`.
    #[serde(default)]
    pub category: Value,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
}

impl Login {
    /// The category in a word: `login`, `card`, `note`, or a custom one.
    pub fn kind(&self) -> String {
        match &self.category {
            Value::String(s) => match s.to_lowercase().replace(['_', ' ', '-'], "").as_str() {
                "login" => "login".into(),
                "creditcard" | "card" => "card".into(),
                "securenote" | "note" => "note".into(),
                _ => s.clone(),
            },
            Value::Object(o) => o
                .get("Custom")
                .or_else(|| o.get("custom"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            _ => String::new(),
        }
    }

    /// What Enter copies: a card's number, a note's text, anything
    /// else's password (Yoink 2.0.0 has no password for a card or a note:
    /// `reveal --field password` is exit 1 there).
    pub fn secret_field(&self) -> &'static str {
        match self.kind().as_str() {
            "card" => "card.number",
            "note" => "notes",
            _ => "password",
        }
    }

    fn username(&self) -> Option<&str> {
        self.username.as_deref().filter(|u| !u.trim().is_empty())
    }

    /// The search inside Passwords: title, username, URL, tags (`q`
    /// lowercased).
    pub fn matches(&self, q: &str) -> bool {
        q.is_empty()
            || self.title.to_lowercase().contains(q)
            || self
                .username()
                .is_some_and(|u| u.to_lowercase().contains(q))
            || self
                .url
                .as_deref()
                .is_some_and(|u| u.to_lowercase().contains(q))
            || self.tags.iter().any(|t| t.to_lowercase().contains(q))
    }

    /// The row's id: its Yoink id hashed, top bits clear.
    pub fn row_id(&self) -> u64 {
        let mut h = DefaultHasher::new();
        self.id.hash(&mut h);
        h.finish() & !SPECIAL
    }
}

/// The site's host, for the row's tag (`https://github.com/login` →
/// `github.com`).
pub fn host(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let rest = rest.rsplit_once('@').map_or(rest, |(_, r)| r);
    rest.split(['/', '?', '#']).next().unwrap_or("").to_string()
}

/// The address Open site opens: `https://` added when it names no scheme;
/// only `http` and `https`, nothing with a space in it.
pub fn site_url(raw: &str) -> Option<String> {
    let t = raw.trim();
    if t.is_empty() || t.chars().any(char::is_whitespace) || t.starts_with('-') {
        return None;
    }
    match t.split_once("://") {
        Some((scheme, rest)) => {
            let s = scheme.to_ascii_lowercase();
            (matches!(s.as_str(), "http" | "https") && !rest.is_empty())
                .then(|| format!("{s}://{rest}"))
        }
        // No scheme: a host (and port) first, so `javascript:…` or
        // `mailto:…` is never made into a page.
        None => {
            let hostport = t.split(['/', '?', '#']).next().unwrap_or("");
            let port_ok = hostport
                .split_once(':')
                .is_none_or(|(_, p)| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()));
            port_ok.then(|| format!("https://{t}"))
        }
    }
}

/// `yoink ls --json`'s list.
pub fn parse_list(out: &str) -> Result<Vec<Login>, String> {
    serde_json::from_str(out.trim()).map_err(|e| format!("yoink ls --json: {e}"))
}

/// How a call ended, by Design 8's exit codes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Called {
    Ok(String),
    /// Exit 3: the vault is locked or this Mac has no key; Yoink's line.
    Locked(String),
    /// Exit 1.
    NotFound(String),
    /// Anything else, in words (`cli::failure_text`).
    Failed(String),
}

/// Run one call: logged as verb, exit code and time (`cli::reported`),
/// never its output.
pub fn call(r: &dyn Runner, args: &[String]) -> Called {
    let t = Instant::now();
    let (code, res) = r.run(args, TIMEOUT, None);
    let stderr = match &res {
        Err(command::Failure::Exit(e)) => cli::error_text(e),
        _ => String::new(),
    };
    match (code, cli::reported(&TOOL, args, TIMEOUT, t, code, res)) {
        (_, Ok(o)) => Called::Ok(o.text),
        (Some(EXIT_LOCKED), Err(_)) => Called::Locked(stderr),
        (Some(EXIT_NOT_FOUND), Err(e)) => Called::NotFound(e),
        (_, Err(e)) => Called::Failed(e),
    }
}

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

/// What failed, in words for the log (`Locked`: what unlocks it).
fn failed(c: Called) -> String {
    match c {
        Called::Ok(_) => String::new(),
        Called::Locked(line) if line.trim().is_empty() => {
            "the vault is locked: run `yoink store unlock` in a terminal".into()
        }
        Called::Locked(line) | Called::NotFound(line) | Called::Failed(line) => line,
    }
}

/// A secret value as Yoink printed it: no newline is expected (Design 8);
/// one at the end is dropped all the same, so a paste never presses Enter.
fn value_of(out: String, what: &str) -> Result<String, String> {
    let mut v = out;
    if v.ends_with('\n') {
        v.pop();
        if v.ends_with('\r') {
            v.pop();
        }
    }
    if v.is_empty() {
        Err(format!("yoink: {what} is empty"))
    } else {
        Ok(v)
    }
}

/// `yoink reveal <id> --field <field>`: the value, read from the child's
/// stdout. Blocking; on a worker thread.
pub fn reveal(r: &dyn Runner, id: &str, field: &str) -> Result<String, String> {
    if id.is_empty() || id.starts_with('-') {
        return Err(format!("yoink: not an entry id: {id}"));
    }
    match call(r, &args(&["reveal", id, "--field", field])) {
        Called::Ok(out) => value_of(out, field),
        c => Err(failed(c)),
    }
}

/// `yoink gen [--length N] [--no-symbols]`'s arguments.
pub fn gen_args(g: Gen) -> Vec<String> {
    let mut a = args(&["gen", "--length"]);
    a.push(g.length.to_string());
    if !g.symbols {
        a.push("--no-symbols".into());
    }
    a
}

/// `gen_args` with `--save <title> [--username u] [--url u]`.
pub fn save_args(g: Gen, l: &NewLogin) -> Vec<String> {
    let mut a = gen_args(g);
    a.push("--save".into());
    a.push(l.title.clone());
    if let Some(u) = &l.username {
        a.push("--username".into());
        a.push(u.clone());
    }
    if let Some(u) = &l.url {
        a.push("--url".into());
        a.push(u.clone());
    }
    a
}

/// A new password. Blocking.
pub fn generate(r: &dyn Runner, g: Gen) -> Result<String, String> {
    match call(r, &gen_args(g)) {
        Called::Ok(out) => value_of(out, "the new password"),
        c => Err(failed(c)),
    }
}

/// A new password stored as a new login. Blocking.
pub fn save(r: &dyn Runner, g: Gen, l: &NewLogin) -> Result<String, String> {
    match call(r, &save_args(g, l)) {
        Called::Ok(out) => value_of(out, "the new password"),
        c => Err(failed(c)),
    }
}

/// A generated password's length and symbols.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Gen {
    pub length: u32,
    pub symbols: bool,
}

impl Gen {
    fn words(self) -> String {
        format!(
            "{} characters, {}",
            self.length,
            if self.symbols {
                "with symbols"
            } else {
                "no symbols"
            }
        )
    }

    fn row_id(self) -> u64 {
        GEN_TAG | (u64::from(self.length) << 1) | u64::from(self.symbols)
    }

    fn of_row(id: u64) -> Option<Gen> {
        (id & GEN_TAG == GEN_TAG).then_some(Gen {
            length: ((id & !GEN_TAG) >> 1) as u32,
            symbols: id & 1 == 1,
        })
    }
}

/// What the generator's search field says (`24`, `no symbols`, `32
/// nosym`); empty is `GEN_DEFAULT`.
pub fn parse_gen(q: &str) -> Result<Gen, String> {
    let mut g = GEN_DEFAULT;
    let low = q.trim().to_lowercase();
    let squashed: String = low.chars().filter(|c| c.is_alphanumeric()).collect();
    if squashed.contains("nosym") || squashed.contains("withoutsym") {
        g.symbols = false;
    }
    for w in low.split(|c: char| c.is_whitespace() || c == ',') {
        let w = w.trim();
        if w.is_empty() {
            continue;
        }
        if let Ok(n) = w.parse::<u32>() {
            if !(GEN_MIN..=GEN_MAX).contains(&n) {
                return Err(format!("a length from {GEN_MIN} to {GEN_MAX}"));
            }
            g.length = n;
        } else if !(w.starts_with("no") || w.starts_with("sym") || w.starts_with("without")) {
            return Err(format!(
                "type a length ({GEN_MIN}–{GEN_MAX}), and `no symbols` to leave them out"
            ));
        }
    }
    Ok(g)
}

/// A login to save with a new password: `title, username, URL`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewLogin {
    pub title: String,
    pub username: Option<String>,
    pub url: Option<String>,
}

/// `title, username, URL` (the last two may be left out or empty).
pub fn parse_login(q: &str) -> Result<NewLogin, String> {
    let parts: Vec<&str> = q.split(',').map(str::trim).collect();
    if parts.len() > 3 {
        return Err("three parts at most: title, username, URL".into());
    }
    let title = parts.first().copied().unwrap_or("").to_string();
    if title.is_empty() {
        return Err("type a title first, then `, username`, then `, URL`".into());
    }
    let opt = |i: usize| {
        parts
            .get(i)
            .map(|s| s.to_string())
            .filter(|s| !s.is_empty())
    };
    let l = NewLogin {
        title,
        username: opt(1),
        url: opt(2),
    };
    // Each goes after its flag; one starting with `-` would read as a flag.
    let fields = [Some(&l.title), l.username.as_ref(), l.url.as_ref()];
    if fields.iter().flatten().any(|f| f.starts_with('-')) {
        return Err("a title, username or URL cannot start with -".into());
    }
    if l.url.as_deref().is_some_and(|u| site_url(u).is_none()) {
        return Err("the URL: an http or https address, no spaces".into());
    }
    Ok(l)
}

/// Something only Passwords does; the panel runs it (`app.rs`,
/// `passwords_op`) after it hid, on a thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    /// Reveal `field` of `id` into `paste::paste_secret`.
    Copy { id: String, field: &'static str },
    /// The username, as a normal clip.
    Username { username: String },
    /// Open `url` in the Browser entry, then copy `field` of `id` as a
    /// secret, with no paste keystroke.
    Site {
        id: String,
        field: &'static str,
        url: String,
    },
    /// `yoink gen` into `paste::paste_secret`.
    Generate(Gen),
    /// `yoink gen --save` into `paste::paste_secret`.
    Save(Gen, NewLogin),
    /// `yoink store unlock` in a terminal session.
    Unlock,
    /// Nothing to run: this footer line.
    Say(String),
}

/// The list, once per panel show.
#[derive(Clone, Debug, PartialEq)]
enum Load {
    Idle,
    Loading,
    Ready(Vec<Login>),
    /// Exit 3: Yoink's line.
    Locked(String),
    Failed(String),
}

/// What the search fields of the generator and of Save as login said, as
/// the rows were built (so Enter acts on what was shown).
#[derive(Clone, Debug, Default)]
struct Typed {
    choice: Option<Gen>,
    login: Option<NewLogin>,
}

pub struct PasswordsSource {
    bin: PathBuf,
    runner: Arc<dyn Runner>,
    list: Load,
    tx: Sender<Called>,
    rx: Receiver<Called>,
    typed: Mutex<Typed>,
    status: Vec<String>,
}

impl PasswordsSource {
    pub fn new(bin: PathBuf) -> PasswordsSource {
        let runner: Arc<dyn Runner> = Arc::new(Bin(bin.clone()));
        PasswordsSource::with_runner(bin, runner)
    }

    /// The source over `runner` (a fixture in tests).
    pub fn with_runner(bin: PathBuf, runner: Arc<dyn Runner>) -> PasswordsSource {
        let (tx, rx) = mpsc::channel();
        PasswordsSource {
            bin,
            runner,
            list: Load::Idle,
            tx,
            rx,
            typed: Mutex::new(Typed::default()),
            status: Vec::new(),
        }
    }

    pub fn runner(&self) -> Arc<dyn Runner> {
        self.runner.clone()
    }

    /// `yoink store unlock`, for a terminal session.
    pub fn unlock_argv(&self) -> Vec<String> {
        vec![
            self.bin.to_string_lossy().into_owned(),
            "store".into(),
            "unlock".into(),
        ]
    }

    /// The panel shows: the list is read again, once, by whichever of
    /// Passwords' top or a root search shows first.
    pub fn on_show(&mut self) {
        self.receive();
        if self.list != Load::Loading {
            self.list = Load::Idle;
        }
    }

    /// The list will be read again (a login saved, an unlock started).
    pub fn forget(&mut self) {
        self.on_show();
    }

    /// Whether the list was read and the vault was locked.
    #[cfg(test)]
    pub fn locked(&self) -> bool {
        matches!(self.list, Load::Locked(_))
    }

    #[cfg(test)]
    pub fn loaded(&self) -> bool {
        matches!(
            self.list,
            Load::Ready(_) | Load::Locked(_) | Load::Failed(_)
        )
    }

    fn typed(&self) -> std::sync::MutexGuard<'_, Typed> {
        self.typed.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn load(&mut self, wake: &Waker) {
        self.list = Load::Loading;
        let r = self.runner.clone();
        let tx = self.tx.clone();
        let wake = wake.clone();
        std::thread::spawn(move || {
            let _ = tx.send(call(r.as_ref(), &args(&["ls", "--json"])));
            wake();
        });
    }

    fn receive(&mut self) {
        while let Ok(c) = self.rx.try_recv() {
            self.list = match c {
                Called::Ok(out) => match parse_list(&out) {
                    Ok(v) => Load::Ready(v),
                    Err(e) => Load::Failed(e),
                },
                Called::Locked(line) => {
                    say!("yoink: the vault is locked; Passwords offers `yoink store unlock`");
                    Load::Locked(line)
                }
                Called::NotFound(e) | Called::Failed(e) => Load::Failed(e),
            };
        }
    }

    fn logins(&self) -> &[Login] {
        match &self.list {
            Load::Ready(v) => v,
            _ => &[],
        }
    }

    fn login(&self, id: u64) -> Option<&Login> {
        self.logins().iter().find(|l| l.row_id() == id)
    }

    fn login_row(l: &Login) -> Row {
        let kind = l.kind();
        let tag = match l.url.as_deref().map(host).filter(|h| !h.is_empty()) {
            Some(h) => h,
            None if kind != "login" => kind,
            None => String::new(),
        };
        Row::Node {
            source: SourceId::Passwords,
            text: l.title.clone(),
            hint: l.username().unwrap_or_default().to_string(),
            tag,
            id: l.row_id(),
            child: None,
            dim: false,
        }
    }

    fn node(
        text: impl Into<String>,
        hint: impl Into<String>,
        id: u64,
        child: Option<usize>,
    ) -> Row {
        Row::Node {
            source: SourceId::Passwords,
            text: text.into(),
            hint: hint.into(),
            tag: String::new(),
            id,
            child,
            dim: false,
        }
    }

    /// A dim row: what it says is its hint (how the panel draws a note).
    fn note(text: impl Into<String>) -> Row {
        Row::Node {
            source: SourceId::Passwords,
            text: String::new(),
            hint: text.into(),
            tag: String::new(),
            id: INFO_ID,
            child: None,
            dim: true,
        }
    }

    fn top_rows(&self, query: &str) -> Vec<Row> {
        let q = query.trim().to_lowercase();
        let new = Self::node(
            "New password…",
            "length and symbols; Enter copies one",
            NEW_ID,
            Some(0),
        );
        let new_hit = q.is_empty() || "new password generate".contains(q.as_str());
        let mut v = Vec::new();
        match &self.list {
            Load::Locked(line) => {
                v.push(Self::node(LOCKED_LINE, line.clone(), LOCKED_ID, None));
                if new_hit {
                    v.push(new);
                }
            }
            Load::Idle | Load::Loading => {
                if new_hit {
                    v.push(new);
                }
                v.push(Self::note("loading…"));
            }
            Load::Failed(e) => {
                if new_hit {
                    v.push(new);
                }
                v.push(Self::note(e.clone()));
            }
            Load::Ready(list) => {
                if new_hit {
                    v.push(new);
                }
                v.extend(list.iter().filter(|l| l.matches(&q)).map(Self::login_row));
                if list.is_empty() {
                    v.push(Self::note("No logins in the vault yet."));
                }
            }
        }
        v
    }

    fn gen_rows(&self, query: &str) -> Vec<Row> {
        match parse_gen(query) {
            Err(e) => {
                self.typed().choice = None;
                vec![Self::note(e)]
            }
            Ok(g) => {
                self.typed().choice = Some(g);
                let other = Gen {
                    symbols: !g.symbols,
                    ..g
                };
                vec![
                    Self::node("Copy a new password", g.words(), g.row_id(), None),
                    Self::node(
                        if other.symbols {
                            "Copy one with symbols"
                        } else {
                            "Copy one without symbols"
                        },
                        other.words(),
                        other.row_id(),
                        None,
                    ),
                    Self::node(
                        "Save as login…",
                        "a title, a username, a URL",
                        SAVE_ROW_ID,
                        Some(0),
                    ),
                ]
            }
        }
    }

    fn save_rows(&self, query: &str) -> Vec<Row> {
        let g = self.typed().choice.unwrap_or(GEN_DEFAULT);
        if query.trim().is_empty() {
            self.typed().login = None;
            return vec![Self::note(
                "Type: title, username, URL (the last two may be left out)",
            )];
        }
        match parse_login(query) {
            Err(e) => {
                self.typed().login = None;
                vec![Self::note(e)]
            }
            Ok(l) => {
                let mut hint = Vec::new();
                if let Some(u) = &l.username {
                    hint.push(u.clone());
                }
                if let Some(u) = &l.url {
                    hint.push(host(u));
                }
                hint.push(g.words());
                let row = Self::node(
                    format!("Save “{}” and copy its password", l.title),
                    hint.join(" · "),
                    SAVE_ID,
                    None,
                );
                self.typed().login = Some(l);
                vec![row]
            }
        }
    }

    /// The footer's keys for `row`.
    pub fn keys(&self, row: Option<&Row>) -> Vec<String> {
        let m = MOD_LABEL;
        let Some(Row::Node { id, child, dim, .. }) = row else {
            return Vec::new();
        };
        if *dim {
            return Vec::new();
        }
        match (*id, child) {
            (NEW_ID, _) => vec!["Enter choose length and symbols".into()],
            (SAVE_ROW_ID, _) => vec!["Enter name it".into()],
            (SAVE_ID, _) => vec!["Enter save and copy".into()],
            (LOCKED_ID, _) => vec!["Enter unlock in a terminal".into()],
            (id, _) if Gen::of_row(id).is_some() => vec!["Enter copy".into()],
            (id, _) => match self.login(id) {
                Some(l) => {
                    let mut v = vec![match l.secret_field() {
                        "card.number" => "Enter copy number".to_string(),
                        "notes" => "Enter copy note".to_string(),
                        _ => "Enter copy password".to_string(),
                    }];
                    if l.username().is_some() {
                        v.push(format!("{m}u copy username"));
                    }
                    if l.url.as_deref().and_then(site_url).is_some() {
                        v.push(format!("{m}o open site"));
                    }
                    v
                }
                None => Vec::new(),
            },
        }
    }

    /// `Ctrl+u` on a login: its username as a normal clip.
    pub fn username_op(&self, row: &Row) -> Option<Op> {
        let Row::Node {
            source: SourceId::Passwords,
            id,
            dim: false,
            ..
        } = row
        else {
            return None;
        };
        let l = self.login(*id)?;
        Some(match l.username() {
            Some(u) => Op::Username {
                username: u.to_string(),
            },
            None => Op::Say(format!("{}: no username", l.title)),
        })
    }

    /// `Ctrl+o` on a login: its site, then its password.
    pub fn site_op(&self, row: &Row) -> Option<Op> {
        let Row::Node {
            source: SourceId::Passwords,
            id,
            dim: false,
            ..
        } = row
        else {
            return None;
        };
        let l = self.login(*id)?;
        Some(match l.url.as_deref().and_then(site_url) {
            Some(url) => Op::Site {
                id: l.id.clone(),
                field: l.secret_field(),
                url,
            },
            None => Op::Say(format!("{}: no site to open", l.title)),
        })
    }
}

impl Source for PasswordsSource {
    fn id(&self) -> SourceId {
        SourceId::Passwords
    }

    fn name(&self) -> &str {
        NAME
    }

    fn sections(&self) -> &[&str] {
        &[]
    }

    /// Root search: the logins whose title matches (once the list is in).
    fn rows(&self, _section: usize, query: &str) -> Vec<Row> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return Vec::new();
        }
        self.logins()
            .iter()
            .filter(|l| l.title.to_lowercase().contains(&q))
            .map(Self::login_row)
            .collect()
    }

    fn activate(&self, row: &Row) -> Action {
        let Row::Node {
            source: SourceId::Passwords,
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
        let op = match *id {
            LOCKED_ID => Op::Unlock,
            SAVE_ID => {
                let t = self.typed().clone();
                match t.login {
                    Some(l) => Op::Save(t.choice.unwrap_or(GEN_DEFAULT), l),
                    None => return Action::Nothing,
                }
            }
            id => match Gen::of_row(id) {
                Some(g) => Op::Generate(g),
                None => match self.login(id) {
                    Some(l) => Op::Copy {
                        id: l.id.clone(),
                        field: l.secret_field(),
                    },
                    None => return Action::Nothing,
                },
            },
        };
        Action::Passwords(op)
    }

    fn is_tree(&self) -> bool {
        true
    }

    fn rows_at(&self, path: &[usize], _section: usize, query: &str) -> Vec<Row> {
        match path {
            [] => self.top_rows(query),
            [0] => self.gen_rows(query),
            [0, 0] => self.save_rows(query),
            _ => Vec::new(),
        }
    }

    fn crumbs(&self, path: &[usize]) -> Vec<String> {
        let mut v = vec![NAME.to_string()];
        if !path.is_empty() {
            v.push("New password".into());
        }
        if path.len() > 1 {
            v.push("Save as login".into());
        }
        v
    }

    fn search_tip(&self, path: &[usize]) -> Option<&'static str> {
        match path {
            [0] => Some("a length, `no symbols`"),
            [0, 0] => Some("title, username, URL"),
            _ => None,
        }
    }

    fn visit(&mut self, path: &[usize], _query: &str, wake: &Waker) {
        self.receive();
        if path.is_empty() && self.list == Load::Idle {
            self.load(wake);
        }
    }

    /// A root search lists logins: the list is read once per show, when
    /// something is typed (an empty root runs nothing).
    fn visit_root(&mut self, query: &str, wake: &Waker) {
        self.receive();
        if !query.trim().is_empty() && self.list == Load::Idle {
            self.load(wake);
        }
    }

    fn reload(&mut self, path: &[usize]) {
        if path.is_empty() {
            self.forget();
        }
    }

    fn on_hide(&mut self) {
        *self.typed() = Typed::default();
    }

    fn take_status(&mut self) -> Option<String> {
        (!self.status.is_empty()).then(|| self.status.remove(0))
    }
}

/// Fixtures for tests elsewhere (app.rs): the spec script in a folder of
/// its own.
#[cfg(test)]
pub mod fixture {
    use std::path::PathBuf;

    pub const SCRIPT: &str = include_str!("testdata/yoink-2.0-spec.sh");
    pub const GH_ID: &str = "0d8f4c2e-1111-4a6b-9c1d-000000000001";
    pub const GH_PASSWORD: &str = "gh-Pa55w0rd!fixture";

    /// `<test dir>/yoink`, executable; `locked` marks the vault locked.
    pub fn yoink(name: &str, locked: bool) -> PathBuf {
        let d = crate::paths::test_dir(name);
        let bin = d.join("yoink");
        std::fs::write(&bin, SCRIPT).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        if locked {
            std::fs::write(d.join("locked"), "").unwrap();
        }
        bin
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::fixture::{GH_ID, GH_PASSWORD, yoink};
    use super::*;

    fn source(bin: &Path) -> PasswordsSource {
        PasswordsSource::new(bin.to_path_buf())
    }

    fn noop() -> Waker {
        Arc::new(|| {})
    }

    /// Visit the top until the list is in.
    fn loaded(s: &mut PasswordsSource) {
        let wake = noop();
        let until = Instant::now() + Duration::from_secs(10);
        s.visit(&[], "", &wake);
        while !s.loaded() {
            assert!(Instant::now() < until, "yoink ls did not answer");
            std::thread::sleep(Duration::from_millis(10));
            s.visit(&[], "", &wake);
        }
    }

    fn texts(rows: &[Row]) -> Vec<String> {
        rows.iter()
            .map(|r| match r {
                Row::Node { text, .. } => text.clone(),
                _ => panic!("tree rows"),
            })
            .collect()
    }

    fn argv_log(bin: &Path) -> String {
        std::fs::read_to_string(bin.parent().unwrap().join("argv.log")).unwrap_or_default()
    }

    #[test]
    fn yoink_is_found_on_path_then_in_local_bin() {
        let d = crate::paths::test_dir("yoink-find");
        let (a, home) = (d.join("a"), d.join("home"));
        std::fs::create_dir_all(&a).unwrap();
        let path = std::env::join_paths([&a]).unwrap();
        let none = |_: &Path| false;
        assert_eq!(find_binary(Some(&path), Some(&home), none), None);
        let local = home.join(".local/bin/yoink");
        let only = |p: &Path| p == local;
        assert_eq!(
            find_binary(Some(&path), Some(&home), only),
            Some(local.clone())
        );
        let on_path = a.join("yoink");
        let both = |p: &Path| p == local || p == on_path;
        assert_eq!(
            find_binary(Some(&path), Some(&home), both),
            Some(on_path),
            "PATH first"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_list_from_the_fixture_shows_titles_and_usernames_never_a_password() {
        let bin = yoink("yoink-list", false);
        let mut s = source(&bin);
        loaded(&mut s);
        let rows = s.rows_at(&[], 0, "");
        assert_eq!(
            texts(&rows),
            [
                "New password…",
                "GitHub",
                "Work VPN",
                "Visa card",
                "Home wifi"
            ]
        );
        let Row::Node { hint, tag, .. } = &rows[1] else {
            unreachable!()
        };
        assert_eq!((hint.as_str(), tag.as_str()), ("vgupta", "github.com"));
        let Row::Node { hint, tag, .. } = &rows[3] else {
            unreachable!()
        };
        assert_eq!((hint.as_str(), tag.as_str()), ("", "card"));
        let all = format!("{rows:?}");
        assert!(!all.contains(GH_PASSWORD) && !all.contains("vpn-s3cret"));
        // Searched by username, URL and tag.
        assert_eq!(texts(&s.rows_at(&[], 0, "vikram")), ["Work VPN"]);
        assert_eq!(texts(&s.rows_at(&[], 0, "github.com")), ["GitHub"]);
        assert_eq!(texts(&s.rows_at(&[], 0, "code")), ["GitHub"]);
        assert_eq!(texts(&s.rows_at(&[], 0, "work")), ["GitHub", "Work VPN"]);
        // Root search: by title only.
        assert_eq!(texts(&s.rows(0, "git")), ["GitHub"]);
        assert!(s.rows(0, "vikram").is_empty());
        assert!(s.rows(0, "").is_empty(), "an empty root lists no logins");
        // Read once per show: a second visit runs nothing.
        s.visit(&[], "", &noop());
        assert_eq!(argv_log(&bin).matches("ls --json").count(), 1);
        s.on_show();
        loaded(&mut s);
        assert_eq!(argv_log(&bin).matches("ls --json").count(), 2);
        let _ = std::fs::remove_dir_all(bin.parent().unwrap());
    }

    #[test]
    fn a_root_search_reads_the_list_and_an_empty_root_does_not() {
        let bin = yoink("yoink-root", false);
        let mut s = source(&bin);
        s.visit_root("", &noop());
        std::thread::sleep(Duration::from_millis(50));
        assert!(argv_log(&bin).is_empty(), "an empty root runs nothing");
        let until = Instant::now() + Duration::from_secs(10);
        s.visit_root("git", &noop());
        while !s.loaded() {
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(10));
            s.visit_root("git", &noop());
        }
        let hits = s.rows(0, "git");
        assert_eq!(texts(&hits), ["GitHub"]);
        assert_eq!(
            s.activate(&hits[0]),
            Action::Passwords(Op::Copy {
                id: GH_ID.into(),
                field: "password"
            })
        );
        let _ = std::fs::remove_dir_all(bin.parent().unwrap());
    }

    #[test]
    fn enter_reveals_through_the_pipe_and_the_value_is_never_in_argv() {
        let bin = yoink("yoink-reveal", false);
        let mut s = source(&bin);
        loaded(&mut s);
        let rows = s.rows_at(&[], 0, "github");
        let Action::Passwords(Op::Copy { id, field }) = s.activate(&rows[0]) else {
            panic!("Enter on a login copies it");
        };
        let got = reveal(s.runner().as_ref(), &id, field).unwrap();
        assert_eq!(got, GH_PASSWORD, "exactly as printed, no newline added");
        let argv = argv_log(&bin);
        assert!(argv.contains(&format!("reveal {GH_ID} --field password")));
        assert!(!argv.contains(GH_PASSWORD), "never on a command line");
        // A card copies its number.
        let card = s.rows_at(&[], 0, "visa");
        let Action::Passwords(Op::Copy { id, field }) = s.activate(&card[0]) else {
            panic!("Enter on a card copies its number");
        };
        assert_eq!(field, "card.number");
        assert_eq!(
            reveal(s.runner().as_ref(), &id, field).unwrap(),
            "4111 1111 1111 1111"
        );
        // A note copies its text.
        let note = s.rows_at(&[], 0, "wifi");
        let Action::Passwords(Op::Copy { id, field }) = s.activate(&note[0]) else {
            panic!("Enter on a note copies its text");
        };
        assert_eq!(field, "notes");
        assert_eq!(
            reveal(s.runner().as_ref(), &id, field).unwrap(),
            "ssid home; key not-a-real-key"
        );
        assert_eq!(s.keys(Some(&note[0])), ["Enter copy note"]);
        // Not found (exit 1) and a flag for an id: errors, no value.
        let e = reveal(s.runner().as_ref(), "nope", "password").unwrap_err();
        assert!(e.contains("no entry nope"), "{e}");
        assert!(reveal(s.runner().as_ref(), "--field", "password").is_err());
        let _ = std::fs::remove_dir_all(bin.parent().unwrap());
    }

    #[test]
    fn copy_username_and_open_site_are_the_rows_second_actions() {
        let bin = yoink("yoink-second", false);
        let mut s = source(&bin);
        loaded(&mut s);
        let gh = &s.rows_at(&[], 0, "github")[0];
        assert_eq!(
            s.username_op(gh),
            Some(Op::Username {
                username: "vgupta".into()
            })
        );
        assert_eq!(
            s.site_op(gh),
            Some(Op::Site {
                id: GH_ID.into(),
                field: "password",
                url: "https://github.com/login".into()
            })
        );
        // A bare host gets https://.
        let vpn = &s.rows_at(&[], 0, "vpn")[0];
        assert!(matches!(
            s.site_op(vpn),
            Some(Op::Site { ref url, .. }) if url == "https://vpn.work.example"
        ));
        // A card has neither: said, nothing run.
        let card = &s.rows_at(&[], 0, "visa")[0];
        assert!(matches!(s.username_op(card), Some(Op::Say(_))));
        assert!(matches!(s.site_op(card), Some(Op::Say(_))));
        assert_eq!(
            s.keys(Some(gh)),
            [
                "Enter copy password",
                &format!("{MOD_LABEL}u copy username"),
                &format!("{MOD_LABEL}o open site")
            ]
        );
        assert_eq!(s.keys(Some(card)), ["Enter copy number"]);
        let _ = std::fs::remove_dir_all(bin.parent().unwrap());
    }

    #[test]
    fn site_urls_are_http_or_https_only() {
        assert_eq!(
            site_url("github.com").as_deref(),
            Some("https://github.com")
        );
        assert_eq!(
            site_url(" HTTP://x.example/a ").as_deref(),
            Some("http://x.example/a")
        );
        for bad in [
            "",
            "javascript:alert(1)//x",
            "mailto:a@b.c",
            "file:///etc/passwd",
            "a b.com",
            "-x",
        ] {
            assert_eq!(site_url(bad), None, "{bad}");
        }
        assert_eq!(
            site_url("localhost:8080/x").as_deref(),
            Some("https://localhost:8080/x")
        );
        assert_eq!(
            host("https://user@github.com:443/login?x"),
            "github.com:443"
        );
    }

    #[test]
    fn new_password_asks_length_and_symbols_and_generates() {
        let bin = yoink("yoink-gen", false);
        let mut s = source(&bin);
        loaded(&mut s);
        let top = s.rows_at(&[], 0, "");
        assert_eq!(s.activate(&top[0]), Action::Descend(0));
        let rows = s.rows_at(&[0], 0, "");
        assert_eq!(
            texts(&rows),
            [
                "Copy a new password",
                "Copy one without symbols",
                "Save as login…"
            ]
        );
        assert_eq!(
            s.activate(&rows[0]),
            Action::Passwords(Op::Generate(GEN_DEFAULT))
        );
        let rows = s.rows_at(&[0], 0, "12 no symbols");
        let want = Gen {
            length: 12,
            symbols: false,
        };
        assert_eq!(s.activate(&rows[0]), Action::Passwords(Op::Generate(want)));
        let pw = generate(s.runner().as_ref(), want).unwrap();
        assert_eq!(pw, "Ab3xAb3xAb3x");
        let pw = generate(
            s.runner().as_ref(),
            Gen {
                length: 9,
                ..GEN_DEFAULT
            },
        )
        .unwrap();
        assert_eq!(pw, "Ab3$Ab3$A");
        assert!(argv_log(&bin).contains("gen --length 12 --no-symbols"));
        // A bad length is said, and nothing can be picked.
        let rows = s.rows_at(&[0], 0, "4");
        assert!(matches!(&rows[..], [Row::Node { dim: true, .. }]));
        assert!(parse_gen("words").unwrap_err().contains("length"));
        assert_eq!(parse_gen("32 nosym").unwrap().length, 32);
        let _ = std::fs::remove_dir_all(bin.parent().unwrap());
    }

    #[test]
    fn save_as_login_runs_gen_save_with_the_typed_fields() {
        let bin = yoink("yoink-save", false);
        let mut s = source(&bin);
        loaded(&mut s);
        // The generator's choice carries into Save as login.
        let _ = s.rows_at(&[0], 0, "16");
        let rows = s.rows_at(&[0, 0], 0, "");
        assert!(matches!(&rows[..], [Row::Node { dim: true, .. }]));
        let rows = s.rows_at(&[0, 0], 0, "Grafana, vgupta, grafana.work");
        assert_eq!(texts(&rows), ["Save “Grafana” and copy its password"]);
        let Action::Passwords(Op::Save(g, l)) = s.activate(&rows[0]) else {
            panic!("Enter saves");
        };
        assert_eq!(g.length, 16);
        assert_eq!(
            l,
            NewLogin {
                title: "Grafana".into(),
                username: Some("vgupta".into()),
                url: Some("grafana.work".into())
            }
        );
        let pw = save(s.runner().as_ref(), g, &l).unwrap();
        assert_eq!(pw.len(), 16);
        let saved = std::fs::read_to_string(bin.parent().unwrap().join("saved.log")).unwrap();
        assert_eq!(saved, "title=Grafana username=vgupta url=grafana.work\n");
        assert!(
            !argv_log(&bin).contains(&pw),
            "the new password is not in argv"
        );
        // A title alone; a field starting with - is refused.
        assert_eq!(parse_login("Only").unwrap().username, None);
        assert!(parse_login("-rf, x").is_err());
        assert!(parse_login("a, b, c, d").is_err());
        assert!(parse_login("a, b, file:///x").is_err());
        let _ = std::fs::remove_dir_all(bin.parent().unwrap());
    }

    #[test]
    fn a_locked_vault_is_one_row_whose_enter_unlocks_in_a_terminal() {
        let bin = yoink("yoink-locked", true);
        let mut s = source(&bin);
        loaded(&mut s);
        assert!(s.locked());
        let rows = s.rows_at(&[], 0, "");
        assert_eq!(texts(&rows), [LOCKED_LINE, "New password…"]);
        let Row::Node { hint, .. } = &rows[0] else {
            unreachable!()
        };
        assert!(hint.contains("yoink store unlock"), "{hint}");
        assert_eq!(s.activate(&rows[0]), Action::Passwords(Op::Unlock));
        assert_eq!(s.keys(Some(&rows[0])), ["Enter unlock in a terminal"]);
        assert_eq!(
            s.unlock_argv(),
            [bin.to_string_lossy().as_ref(), "store", "unlock"]
        );
        // No logins to search at the root.
        assert!(s.rows(0, "git").is_empty());
        // A reveal now: the locked line, not a value.
        let e = reveal(s.runner().as_ref(), GH_ID, "password").unwrap_err();
        assert!(e.contains("store unlock"), "{e}");
        // Unlocked (as `store unlock` in the terminal does), the next show
        // lists them.
        std::fs::remove_file(bin.parent().unwrap().join("locked")).unwrap();
        s.on_show();
        loaded(&mut s);
        assert!(!s.locked());
        assert_eq!(s.rows_at(&[], 0, "").len(), 5);
        let _ = std::fs::remove_dir_all(bin.parent().unwrap());
    }

    #[test]
    fn categories_read_as_a_word() {
        let l = |c: Value| Login {
            id: "x".into(),
            title: "t".into(),
            username: None,
            url: None,
            category: c,
            tags: vec![],
            updated_at: None,
        };
        // Yoink 2.0.0 writes login, card, note or a custom name.
        assert_eq!(l(Value::String("login".into())).kind(), "login");
        assert_eq!(l(Value::String("card".into())).kind(), "card");
        assert_eq!(l(Value::String("note".into())).kind(), "note");
        assert_eq!(l(Value::String("Wifi".into())).kind(), "Wifi");
        assert_eq!(l(Value::String("Login".into())).kind(), "login");
        assert_eq!(l(Value::String("CreditCard".into())).kind(), "card");
        assert_eq!(l(Value::String("credit_card".into())).kind(), "card");
        assert_eq!(l(Value::String("SecureNote".into())).kind(), "note");
        assert_eq!(l(serde_json::json!({"Custom": "Wifi"})).kind(), "Wifi");
        assert_eq!(l(Value::Null).kind(), "");
    }
}
