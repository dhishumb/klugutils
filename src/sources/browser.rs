//! Browser (3.22.0, plan `docs/plans/pluck-menu-browser.md`): "can i also
//! get an entry for ermine browser, with submenu to create tab, pane, maybe
//! search something in google. if possibe searching something on work
//! confluence, maybe have shortcuts for tools, extensions we have built"
//! (the user).
//!
//! ```text
//! Browser
//!   Search Google…          type, Enter: new tab · Shift+Enter: new pane
//!   Search Confluence…      once its address is set (Settings › Browser)
//!   Open URL or search…     Ermine's own: a URL, or its default engine
//!   New tab, New pane, New window, Private window
//!   Tabs                    every tab and pane; Enter focuses it
//!   Bookmarks               Ermine's, by folder; Enter opens a new tab
//!   Extensions              :jump, :prs, :term (Ermine's bundled extras)
//!   Help
//! ```
//!
//! Ermine is found like Tatami, the bundle first
//! (`/Applications/Ermine.app/Contents/MacOS`: `~/.local/bin`'s `ermine`
//! and `ermine-cli` are `/bin/sh` wrappers that exec it, and no shell runs
//! for Ermine), once per run, so the root opens without a process. Every
//! call is `ermine-cli` with each value its own argument: a URL is one
//! argument of `open` or `pane-open`, and the only `:command`s are fixed
//! strings (`:open -w`, `:open -p`, `:jump`, `:prs`, `:term`), so typed
//! text never reaches Ermine's command line (where `;;` chains commands).
//! The log has the verb, the exit code and the time, never a URL.
//!
//! Pluck builds a search's URL itself (`search_url`: the engine's template,
//! `{}` the query percent-encoded), so "Search Google" does not depend on
//! Ermine's default engine (DuckDuckGo). Pluck never calls Confluence:
//! Ermine opens the page, its SSO is Ermine's.
//!
//! Ermine not running (`ermine-cli` cannot connect: exit 2): a search or
//! a URL starts it with `ermine <url>`; the other rows say so and start it
//! bare. Ermine not installed: searches and URLs go to the default browser
//! (`/usr/bin/open <url>`) and the Ermine-only rows are a dim note.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use serde::Deserialize;

use super::cli::Runner;
use super::{Action, Body, Detail, Source, SourceId, Waker};
use crate::app::Row;
use crate::command::{self, Failure, Output};
use crate::config::Engine;

/// The entry's name and the breadcrumb's first crumb.
pub const NAME: &str = "Browser";
/// The dim row while Ermine is not running.
pub const NOT_RUNNING: &str = "Ermine isn't running · Enter starts it";
/// The dim row without Ermine.
pub const NOT_INSTALLED: &str = "Ermine adds tabs, panes, bookmarks and extensions here";
/// The extensions' rows: label, what it does, the fixed command.
pub const EXTRAS: [(&str, &str, &str); 3] = [
    (
        "Jump to a tab or bookmark",
        "one picker over every tab, pane and bookmark (:jump)",
        ":jump",
    ),
    (
        "Pull requests",
        "your open pull requests, through gh (:prs)",
        ":prs",
    ),
    (
        "Terminal for this repo",
        "a terminal in the clone of the page's repository (:term)",
        ":term",
    ),
];
/// A listing (tabs, bookmarks, a setting).
const LIST_TIMEOUT: Duration = Duration::from_secs(3);
/// An action (open, focus).
const ACT_TIMEOUT: Duration = Duration::from_secs(5);

// Row ids: a kind in the top bits, an index below.
const TOP_ID: u64 = 1 << 56;
const ENGINE_ID: u64 = 1 << 57;
const OPEN_ID: u64 = 1 << 58;
const TAB_ID: u64 = 1 << 59;
const PANE_ID: u64 = 1 << 60;
const MARK_ID: u64 = 1 << 61;
const EXTRA_ID: u64 = 1 << 62;
/// A dim note: nothing to do.
pub const INFO_ID: u64 = u64::MAX;
/// The Help row's detail.
const HELP_ID: u64 = TOP_ID | 0xFFFF;
const KINDS: u64 = TOP_ID | ENGINE_ID | OPEN_ID | TAB_ID | PANE_ID | MARK_ID | EXTRA_ID;

/// What the Browser's Help row says.
pub const HELP: &str = "\
Browser (3.22.0): Ermine from the panel, through ermine-cli.

  Search <engine>…   type, then Enter: the results in a new tab
                     Shift+Enter: in a new pane beside the page
                     At the main menu, 2 or more characters typed add a
                     Search <engine>: <what you typed> row at the end
  Open URL or search type a URL (or words: Ermine's default engine), Enter
  New tab, New pane  the default page (url.default_page)
  New window, Private window
  Tabs               every tab, its panes under it; Enter goes to it
  Bookmarks          by folder; Enter opens one in a new tab,
                     Shift+Enter in a new pane
  Extensions         Ermine's bundled extras: :jump, :prs, :term
  Engines            Settings › Browser: Google, Confluence (its address;
                     Pluck picks the search path for Cloud or Server),
                     any https:// template with {} for the query
  Not running        a search starts Ermine on its page; the rest start it
  Not installed      searches open in the default browser
";

// ───────────────────────── finding Ermine ─────────────────────────

/// Where Ermine is: its `ermine-cli` (and `ermine`, which starts it), and
/// whether its bundle has `ermine-extras` (the Extensions rows).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub cli: PathBuf,
    pub app: Option<PathBuf>,
    pub extras: bool,
}

/// The bundle's binaries, looked at first.
pub const BUNDLE: &str = "/Applications/Ermine.app/Contents/MacOS";

/// The places looked in, in order: the bundle, `$PATH`, `~/.local/bin`,
/// `/opt/homebrew/bin`, `/usr/local/bin`.
fn dirs(path_var: Option<&std::ffi::OsStr>, home: Option<&Path>) -> Vec<PathBuf> {
    let mut v = vec![PathBuf::from(BUNDLE)];
    if let Some(h) = home {
        v.push(h.join("Applications/Ermine.app/Contents/MacOS"));
    }
    v.extend(
        path_var
            .map(|p| std::env::split_paths(p).collect::<Vec<_>>())
            .unwrap_or_default(),
    );
    if let Some(h) = home {
        v.push(h.join(".local/bin"));
    }
    v.push(PathBuf::from("/opt/homebrew/bin"));
    v.push(PathBuf::from("/usr/local/bin"));
    v
}

/// Ermine's `ermine-cli` and `ermine` among `dirs`, as `is_exe` sees them.
/// None without an `ermine-cli`.
pub fn find(
    path_var: Option<&std::ffi::OsStr>,
    home: Option<&Path>,
    is_exe: impl Fn(&Path) -> bool,
) -> Option<Found> {
    let dirs = dirs(path_var, home);
    let first = |name: &str| dirs.iter().map(|d| d.join(name)).find(|p| is_exe(p));
    let cli = first("ermine-cli")?;
    let app = first("ermine");
    let extras = dirs
        .iter()
        .take(2)
        .chain(cli.parent().map(Path::to_path_buf).iter())
        .any(|d| is_exe(&d.join("ermine-extras")));
    Some(Found { cli, app, extras })
}

/// Ermine, looked up once per run. None off macOS.
pub fn detect() -> Option<Found> {
    static FOUND: std::sync::OnceLock<Option<Found>> = std::sync::OnceLock::new();
    FOUND
        .get_or_init(|| {
            if !cfg!(target_os = "macos") {
                return None;
            }
            let home = directories::BaseDirs::new().map(|d| d.home_dir().to_path_buf());
            let found = find(
                std::env::var_os("PATH").as_deref(),
                home.as_deref(),
                command::is_executable,
            );
            match &found {
                Some(f) => say!(
                    "ermine: found {}{}",
                    f.cli.display(),
                    if f.extras {
                        " (with ermine-extras)"
                    } else {
                        ""
                    }
                ),
                None => say!(
                    "ermine: no ermine-cli in the Ermine bundle, PATH, ~/.local/bin, \
                     /opt/homebrew/bin or /usr/local/bin; Browser opens the default browser"
                ),
            }
            found
        })
        .clone()
}

/// Ermine's socket, as `ermine-cli` finds it (Ermine's docs/RPC.md):
/// `$ERMINE_RPC_SOCKET`, else `<runtime>/ermine-<uid>/<fnv1a64(home)>.sock`
/// with the runtime `$XDG_RUNTIME_DIR`, `$TMPDIR`, else the user's temp
/// directory (launchd may give the daemon no `$TMPDIR`), and the home
/// `$ERMINE_DIR`, else `~/.ermine`.
pub fn socket_path() -> Option<PathBuf> {
    let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty());
    if let Some(s) = var("ERMINE_RPC_SOCKET") {
        return Some(PathBuf::from(s));
    }
    let runtime = var("XDG_RUNTIME_DIR")
        .or_else(|| var("TMPDIR"))
        .map(PathBuf::from)
        .or_else(user_temp_dir)
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    let home = match var("ERMINE_DIR") {
        Some(d) => PathBuf::from(d),
        None => directories::BaseDirs::new()?.home_dir().join(".ermine"),
    };
    let uid = user_id();
    Some(runtime.join(format!("ermine-{uid}")).join(format!(
        "{:016x}.sock",
        fnv1a64(home.to_string_lossy().as_bytes())
    )))
}

#[cfg(unix)]
fn user_id() -> u32 {
    // SAFETY: getuid has no preconditions and cannot fail.
    unsafe { libc::getuid() }
}

#[cfg(not(unix))]
fn user_id() -> u32 {
    0
}

#[cfg(target_os = "macos")]
fn user_temp_dir() -> Option<PathBuf> {
    let mut buf = vec![0u8; 1024];
    // SAFETY: confstr writes at most `buf.len()` bytes, NUL-terminated.
    let n = unsafe {
        libc::confstr(
            libc::_CS_DARWIN_USER_TEMP_DIR,
            buf.as_mut_ptr().cast(),
            buf.len(),
        )
    };
    if n == 0 || n > buf.len() {
        return None;
    }
    buf.truncate(n - 1);
    String::from_utf8(buf).ok().map(PathBuf::from)
}

#[cfg(not(target_os = "macos"))]
fn user_temp_dir() -> Option<PathBuf> {
    None
}

/// FNV-1a, 64 bits: the socket's name.
pub fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// Whether something listens on Ermine's socket: a connect, no process
/// (`on_open`). Unknown (no socket path): true, and the call says.
fn listening() -> bool {
    #[cfg(unix)]
    {
        match socket_path() {
            Some(p) => std::os::unix::net::UnixStream::connect(p).is_ok(),
            None => true,
        }
    }
    #[cfg(not(unix))]
    {
        false
    }
}

// ───────────────────────── URLs and engines ─────────────────────────

/// `q` percent-encoded for a query: RFC 3986's unreserved characters
/// (`A–Z a–z 0–9 - . _ ~`) as they are, every other byte of its UTF-8 as
/// `%XX` (a space is `%20`; `; & # + ?` are encoded).
pub fn encode(q: &str) -> String {
    let mut out = String::with_capacity(q.len() * 3);
    for b in q.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Whether `t` is a template Pluck can search with: `https://` and `{}`
/// exactly once. Err: what is wrong, for Settings.
pub fn check_template(t: &str) -> Result<(), String> {
    let t = t.trim();
    if !t.to_ascii_lowercase().starts_with("https://") {
        return Err("a search address must start with https://".into());
    }
    match t.matches("{}").count() {
        1 => Ok(()),
        0 => Err("put {} where the search words go".into()),
        _ => Err("{} must appear once".into()),
    }
}

/// The search URL for `q` with `template`; None for an empty query (or a
/// template Pluck would not use).
pub fn search_url(template: &str, q: &str) -> Option<String> {
    let q = q.trim();
    if q.is_empty() || check_template(template).is_err() {
        return None;
    }
    Some(template.trim().replacen("{}", &encode(q), 1))
}

/// Which search path a Confluence address takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfluenceForm {
    /// `*.atlassian.net`: `/wiki/search?text={}`.
    Cloud,
    /// Server or Data Center (self-hosted): `/dosearchsite.action?queryString={}`.
    Server,
}

impl ConfluenceForm {
    pub fn words(self) -> &'static str {
        match self {
            ConfluenceForm::Cloud => "Confluence Cloud (atlassian.net): /wiki/search",
            ConfluenceForm::Server => "Confluence Server or Data Center: /dosearchsite.action",
        }
    }
}

/// The search template for a Confluence address (Settings › Browser's
/// helper): Cloud's path for a host ending in `atlassian.net`, Server's
/// otherwise. Err: why the address is refused (`http://`, no host, a `{}`).
pub fn confluence_template(base: &str) -> Result<(String, ConfluenceForm), String> {
    let base = base.trim().trim_end_matches('/');
    let lower = base.to_ascii_lowercase();
    if lower.starts_with("http://") {
        return Err("Confluence must be https://".into());
    }
    let Some(rest) = lower.strip_prefix("https://") else {
        return Err("type the address with https:// (https://wiki.work.example)".into());
    };
    let host = rest.split(['/', ':', '?', '#']).next().unwrap_or("");
    if host.is_empty() || base.contains("{}") || base.contains(char::is_whitespace) {
        return Err("type the address you open Confluence at (https://wiki.work.example)".into());
    }
    let form = if host == "atlassian.net" || host.ends_with(".atlassian.net") {
        ConfluenceForm::Cloud
    } else {
        ConfluenceForm::Server
    };
    let t = match form {
        ConfluenceForm::Cloud => format!("{base}/wiki/search?text={{}}"),
        ConfluenceForm::Server => format!("{base}/dosearchsite.action?queryString={{}}"),
    };
    Ok((t, form))
}

/// The engines with the Confluence one set to `template` (added, or
/// replaced in its place).
pub fn with_confluence(engines: &[Engine], template: &str) -> Vec<Engine> {
    let mut v = engines.to_vec();
    match v.iter_mut().find(|e| e.name == "Confluence") {
        Some(e) => e.url = template.to_string(),
        None => v.push(Engine {
            name: "Confluence".into(),
            url: template.to_string(),
        }),
    }
    v
}

/// `https://a.example:8080/x` → `a.example`.
pub fn host_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
    host.split(':').next().unwrap_or(host)
}

/// Whether typed text is a URL (a scheme, or a dotted word with no space)
/// rather than words to search for.
fn looks_url(t: &str) -> bool {
    let t = t.trim();
    t.contains("://") || (!t.contains(char::is_whitespace) && t.contains('.') && !t.ends_with('.'))
}

/// Typed text that would read as an option or a command to Ermine.
fn refused(t: &str) -> bool {
    let t = t.trim_start();
    t.starts_with(':') || t.starts_with('-')
}

// ───────────────────────── Ermine's JSON ─────────────────────────

/// A tab of `ermine-cli --json tabs` (`tab.list`).
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Tab {
    pub id: i64,
    #[serde(default)]
    pub index: i64,
    #[serde(default)]
    pub window: i64,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub current: bool,
    #[serde(default)]
    pub private: bool,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub panes: Vec<Pane>,
}

/// A pane (`pane.list`, and a tab's `panes`).
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Pane {
    pub id: i64,
    #[serde(default)]
    pub tab: i64,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub focused: bool,
    #[serde(default)]
    pub name: Option<String>,
}

/// A bookmark (`bookmark.list`): `folder` `""` is the top level.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Bookmark {
    pub url: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub folder: String,
}

pub fn parse_tabs(s: &str) -> Result<Vec<Tab>, String> {
    serde_json::from_str(s).map_err(|e| format!("couldn't read Ermine's tabs ({e})"))
}

#[cfg(test)]
pub fn parse_panes(s: &str) -> Result<Vec<Pane>, String> {
    serde_json::from_str(s).map_err(|e| format!("couldn't read Ermine's panes ({e})"))
}

pub fn parse_bookmarks(s: &str) -> Result<Vec<Bookmark>, String> {
    serde_json::from_str(s).map_err(|e| format!("couldn't read Ermine's bookmarks ({e})"))
}

/// `title · host`, the title (or the name it was given) falling back to
/// the URL.
fn place(name: &Option<String>, title: &str, url: &str) -> String {
    let t = name
        .as_deref()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or(title)
        .trim();
    let host = host_of(url);
    match (t.is_empty(), host.is_empty()) {
        (true, true) => url.to_string(),
        (true, false) => host.to_string(),
        (false, true) => t.to_string(),
        (false, false) => format!("{t} · {host}"),
    }
}

// ───────────────────────── running ermine-cli ─────────────────────────

/// Starts a program without waiting for it (`ermine <url>`, the default
/// browser's `/usr/bin/open <url>`): the real spawn, or a fake in tests.
pub trait Starter: Send + Sync {
    fn start(&self, program: &Path, args: &[String]) -> Result<(), String>;
}

/// The real one: stdin, stdout and stderr null; a thread reaps it.
pub struct Spawn;

impl Starter for Spawn {
    fn start(&self, program: &Path, args: &[String]) -> Result<(), String> {
        let mut cmd = std::process::Command::new(program);
        cmd.args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        // Ermine's socket is where ermine-cli finds it, also under a
        // launchd that gave the daemon no $TMPDIR.
        if std::env::var_os("TMPDIR").is_none()
            && let Some(t) = user_temp_dir()
        {
            cmd.env("TMPDIR", t);
        }
        let mut child = cmd.spawn().map_err(|e| e.to_string())?;
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    }
}

/// The real `ermine-cli`, with the socket Pluck found in its environment
/// (launchd may give the daemon no `$TMPDIR`).
pub struct Cli {
    pub bin: PathBuf,
    pub socket: Option<PathBuf>,
}

impl Runner for Cli {
    fn run(
        &self,
        args: &[String],
        timeout: Duration,
        _cancel: Option<&AtomicBool>,
    ) -> (Option<i32>, Result<Output, Failure>) {
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        let env: Vec<(String, String)> = self
            .socket
            .iter()
            .map(|s| {
                (
                    "ERMINE_RPC_SOCKET".to_string(),
                    s.to_string_lossy().into_owned(),
                )
            })
            .collect();
        command::run_env(&self.bin, &a, &env, timeout)
    }
}

/// How a call went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Called {
    Ok(String),
    /// `ermine-cli` could not connect: Ermine is not running.
    Down,
    Failed(String),
}

/// Run `ermine-cli args…`, logged as its verb, exit code and time (never
/// a URL or what it printed).
pub fn call(r: &dyn Runner, args: &[String], timeout: Duration) -> Called {
    let t = Instant::now();
    let (code, out) = r.run(args, timeout, None);
    let verb = args.first().map_or("", String::as_str);
    let ms = t.elapsed().as_millis();
    match out {
        Ok(o) => {
            say!("ermine: {verb} exit 0 in {ms} ms");
            Called::Ok(o.text)
        }
        Err(Failure::Exit(e)) if code == Some(2) && e.contains("cannot connect") => {
            say!("ermine: {verb} exit 2 in {ms} ms: not running");
            Called::Down
        }
        Err(f) => {
            say!(
                "ermine: {verb} exit {} in {ms} ms",
                code.map_or("-".to_string(), |c| c.to_string())
            );
            let line = f.to_string();
            Called::Failed(
                line.strip_prefix("ermine-cli: ")
                    .unwrap_or(&line)
                    .to_string(),
            )
        }
    }
}

/// What Enter (or Shift+Enter) on a Browser row does, after the panel hid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    /// A search's URL (Pluck built it), in a new tab or a pane.
    Search {
        url: String,
        pane: bool,
    },
    /// Open URL or search: typed text Ermine opens (a URL, or its own
    /// default engine).
    Open {
        text: String,
        pane: bool,
    },
    NewTab,
    NewPane,
    NewWindow,
    PrivateWindow,
    FocusTab(i64),
    FocusPane(i64),
    /// A bookmark's URL.
    Bookmark {
        url: String,
        pane: bool,
    },
    /// One of the extras' fixed commands.
    Extra(&'static str),
    /// Ermine is not running: start it.
    Start,
    /// Set up Confluence search: Settings.
    Settings,
    /// Nothing to run: this footer line.
    Say(String),
}

/// What runs Ermine's side: `ermine-cli`, and starting `ermine` or the
/// default browser.
#[derive(Clone)]
pub struct Driver {
    pub cli: Option<Arc<dyn Runner>>,
    pub app: Option<PathBuf>,
    pub start: Arc<dyn Starter>,
    /// The first engine (`Open URL or search` without Ermine).
    pub fallback: Option<String>,
}

impl Driver {
    fn cli(&self, args: &[&str]) -> Called {
        let Some(r) = &self.cli else {
            return Called::Down;
        };
        let a: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        call(r.as_ref(), &a, ACT_TIMEOUT)
    }

    /// Start Ermine, on `url` when given.
    fn start_ermine(&self, url: Option<&str>) -> Result<String, String> {
        let Some(app) = &self.app else {
            return Err("Ermine isn't running, and its app was not found".into());
        };
        let args: Vec<String> = url.into_iter().map(str::to_string).collect();
        self.start.start(app, &args)?;
        say!(
            "ermine: started{}",
            if url.is_some() { " on a page" } else { "" }
        );
        Ok("starting Ermine…".into())
    }

    /// The default browser on `url` (no Ermine).
    fn open_default(&self, url: &str) -> Result<String, String> {
        self.start
            .start(Path::new("/usr/bin/open"), &[url.to_string()])?;
        say!("browser: opened in the default browser");
        Ok("opened in the default browser".into())
    }

    /// `ermine-cli call window.raise` after an open that may not raise it.
    fn raise(&self) {
        let _ = self.cli(&["call", "window.raise"]);
    }

    /// Run `op`: Ok with a line for the log, or why it failed.
    pub fn run(&self, op: &Op) -> Result<String, String> {
        let installed = self.cli.is_some();
        // An open: `ermine-cli <verb> <url>`; not running, `ermine <url>`.
        let open = |verb: &str, url: &str| -> Result<String, String> {
            match self.cli(&[verb, url]) {
                Called::Ok(_) => {
                    self.raise();
                    Ok("opened".into())
                }
                Called::Down => self.start_ermine(Some(url)),
                Called::Failed(e) => Err(e),
            }
        };
        // A row that needs a running Ermine; not running, start it bare.
        let live = |args: &[&str], raise: bool| -> Result<String, String> {
            match self.cli(args) {
                Called::Ok(_) => {
                    if raise {
                        self.raise();
                    }
                    Ok("done".into())
                }
                Called::Down => self.start_ermine(None),
                Called::Failed(e) => Err(e),
            }
        };
        match op {
            Op::Search { url, pane } | Op::Bookmark { url, pane } => {
                if !installed {
                    return self.open_default(url);
                }
                open(if *pane { "pane-open" } else { "open" }, url)
            }
            Op::Open { text, pane } => {
                let text = text.trim();
                if text.is_empty() {
                    return Err("type a URL or what to search for".into());
                }
                if refused(text) {
                    return Err("type a URL or words (not a :command or -option)".into());
                }
                if !installed {
                    let url = if looks_url(text) {
                        if text.contains("://") {
                            text.to_string()
                        } else {
                            format!("https://{text}")
                        }
                    } else {
                        match self.fallback.as_deref().and_then(|t| search_url(t, text)) {
                            Some(u) => u,
                            None => return Err("no search engine set (Settings › Browser)".into()),
                        }
                    };
                    return self.open_default(&url);
                }
                open(if *pane { "pane-open" } else { "open" }, text)
            }
            Op::NewTab => {
                // `open` with Ermine's default page: no `:command`.
                match self.cli(&["--json", "get", "url.default_page"]) {
                    Called::Ok(out) => {
                        let page = serde_json::from_str::<serde_json::Value>(&out)
                            .ok()
                            .and_then(|v| v.get("value")?.as_str().map(str::to_string))
                            .filter(|p| !p.is_empty() && !refused(p))
                            .unwrap_or_else(|| "ermine://start".into());
                        open("open", &page)
                    }
                    Called::Down => self.start_ermine(None),
                    Called::Failed(e) => Err(e),
                }
            }
            Op::NewPane => live(&["pane-open"], true),
            Op::NewWindow => live(&[":open", "-w"], true),
            Op::PrivateWindow => live(&[":open", "-p"], true),
            Op::FocusTab(id) => live(&["focus", &format!("id:{id}")], false),
            Op::FocusPane(id) => live(&["pane-focus", &id.to_string()], false),
            Op::Extra(cmd) => live(&[cmd], true),
            Op::Start => self.start_ermine(None),
            Op::Settings | Op::Say(_) => Ok(String::new()),
        }
    }
}

// ───────────────────────── the source ─────────────────────────

#[derive(Clone, Debug, PartialEq, Eq)]
enum Load<T> {
    Idle,
    Loading,
    Ready(T),
    Failed(String),
}

/// A finished listing, from its thread.
enum Done {
    Tabs(Result<Vec<Tab>, Called>),
    Bookmarks(Result<Vec<Bookmark>, Called>),
    Extras(Result<bool, Called>),
}

/// A row of the top level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Top {
    Engine(usize),
    SetUpConfluence,
    Open,
    NewTab,
    NewPane,
    NewWindow,
    Private,
    Tabs,
    Bookmarks,
    Extensions,
    NoErmine,
    Help,
}

pub struct BrowserSource {
    found: Option<Found>,
    cli: Option<Arc<dyn Runner>>,
    start: Arc<dyn Starter>,
    engines: Vec<Engine>,
    /// Whether Ermine answers: None until a probe or a call said.
    running: Option<bool>,
    /// Asked on `on_open` (a socket connect, never a process).
    probe: Arc<dyn Fn() -> bool + Send + Sync>,
    tabs: Load<Vec<Tab>>,
    bookmarks: Load<Vec<Bookmark>>,
    extras_on: Load<bool>,
    status: Vec<String>,
    tx: Sender<Done>,
    rx: Receiver<Done>,
}

impl BrowserSource {
    /// The Browser with what `detect` found (None: no Ermine).
    pub fn new(found: Option<Found>) -> BrowserSource {
        let cli = found.as_ref().map(|f| {
            Arc::new(Cli {
                bin: f.cli.clone(),
                socket: socket_path(),
            }) as Arc<dyn Runner>
        });
        BrowserSource::with(found, cli, Arc::new(Spawn), Arc::new(listening))
    }

    /// The Browser over `cli` and `start` (fakes in tests), `probe` saying
    /// whether Ermine listens.
    pub fn with(
        found: Option<Found>,
        cli: Option<Arc<dyn Runner>>,
        start: Arc<dyn Starter>,
        probe: Arc<dyn Fn() -> bool + Send + Sync>,
    ) -> BrowserSource {
        let (tx, rx) = mpsc::channel();
        BrowserSource {
            cli: found.as_ref().and(cli),
            found,
            start,
            engines: vec![Engine::google()],
            running: None,
            probe,
            tabs: Load::Idle,
            bookmarks: Load::Idle,
            extras_on: Load::Idle,
            status: Vec::new(),
            tx,
            rx,
        }
    }

    /// Config `browser_engines` changed.
    pub fn set_engines(&mut self, e: &[Engine]) {
        self.engines = e.to_vec();
    }

    pub fn installed(&self) -> bool {
        self.found.is_some()
    }

    /// What runs the ops (on the panel's worker thread).
    pub fn driver(&self) -> Driver {
        Driver {
            cli: self.cli.clone(),
            app: self.found.as_ref().and_then(|f| f.app.clone()),
            start: self.start.clone(),
            fallback: self.engines.first().map(|e| e.url.clone()),
        }
    }

    fn down(&self) -> bool {
        self.running == Some(false)
    }

    fn top(&self) -> Vec<Top> {
        let mut v: Vec<Top> = (0..self.engines.len()).map(Top::Engine).collect();
        if !self.engines.iter().any(|e| e.name == "Confluence") {
            v.push(Top::SetUpConfluence);
        }
        v.push(Top::Open);
        if self.installed() {
            v.extend([
                Top::NewTab,
                Top::NewPane,
                Top::NewWindow,
                Top::Private,
                Top::Tabs,
                Top::Bookmarks,
            ]);
            if self.found.as_ref().is_some_and(|f| f.extras) {
                v.push(Top::Extensions);
            }
        } else {
            v.push(Top::NoErmine);
        }
        v.push(Top::Help);
        v
    }

    /// A search row for engine `i` and the typed `q` (also the root's).
    pub fn engine_row(&self, i: usize, q: &str) -> Option<Row> {
        let e = self.engines.get(i)?;
        Some(Row::Node {
            source: SourceId::Browser,
            text: format!("Search {}: {}", e.name, q.trim()),
            hint: "Enter: new tab · Shift+Enter: new pane".into(),
            tag: String::new(),
            id: ENGINE_ID | i as u64,
            child: None,
            dim: false,
        })
    }

    /// The root's search rows (decision 4c): one per engine for a query of
    /// 2 characters or more, after every other match.
    pub fn root_rows(&self, q: &str) -> Vec<Row> {
        let q = q.trim();
        if q.chars().count() < 2 {
            return Vec::new();
        }
        (0..self.engines.len())
            .filter_map(|i| self.engine_row(i, q))
            .collect()
    }

    fn node(&self, text: &str, hint: &str, id: u64, child: Option<usize>) -> Row {
        Row::Node {
            source: SourceId::Browser,
            text: text.into(),
            hint: hint.into(),
            tag: String::new(),
            id,
            child,
            dim: false,
        }
    }

    fn info(&self, hint: &str) -> Row {
        Row::Node {
            source: SourceId::Browser,
            text: String::new(),
            hint: hint.into(),
            tag: String::new(),
            id: INFO_ID,
            child: None,
            dim: true,
        }
    }

    fn top_row(&self, i: usize, t: Top) -> Row {
        let id = TOP_ID | i as u64;
        let down = self.down();
        let needs = |hint: &str| {
            if down {
                NOT_RUNNING.to_string()
            } else {
                hint.to_string()
            }
        };
        let group = |hint: &str| {
            if down {
                self.node_owned(NOT_RUNNING, id, None)
            } else {
                self.node_owned(hint, id, Some(i))
            }
        };
        match t {
            Top::Engine(e) => self.node(
                &format!("Search {}…", self.engines[e].name),
                "type, Enter: new tab · Shift+Enter: new pane",
                id,
                None,
            ),
            Top::SetUpConfluence => self.node(
                "Set up Confluence search",
                "its address in Settings › Browser",
                id,
                None,
            ),
            Top::Open => self.node(
                "Open URL or search…",
                if self.installed() {
                    "type a URL, or words for Ermine's default engine"
                } else {
                    "type a URL or words: the default browser opens it"
                },
                id,
                None,
            ),
            Top::NewTab => self.node("New tab", &needs("the default page, via Ermine"), id, None),
            Top::NewPane => self.node(
                "New pane",
                &needs("beside the page in the current tab"),
                id,
                None,
            ),
            Top::NewWindow => self.node("New window", &needs(""), id, None),
            Top::Private => self.node("Private window", &needs(""), id, None),
            Top::Tabs => self.with_text(group("every tab and pane; Enter goes to it"), "Tabs"),
            Top::Bookmarks => self.with_text(
                group("Ermine's bookmarks, by folder; Enter opens a new tab"),
                "Bookmarks",
            ),
            Top::Extensions => {
                self.with_text(group("Ermine's extras: :jump, :prs, :term"), "Extensions")
            }
            Top::NoErmine => self.info(NOT_INSTALLED),
            Top::Help => self.node("Help", "the Browser's keys", HELP_ID, None),
        }
    }

    fn node_owned(&self, hint: &str, id: u64, child: Option<usize>) -> Row {
        self.node("", hint, id, child)
    }

    fn with_text(&self, mut r: Row, t: &str) -> Row {
        if let Row::Node { text, .. } = &mut r {
            *text = t.into();
        }
        r
    }

    /// The top level for `q`: with text typed, a search row per engine and
    /// `Open: <q>` first, then the rows it matches.
    fn top_rows(&self, q: &str) -> Vec<Row> {
        let mut out = Vec::new();
        let q = q.trim();
        if !q.is_empty() {
            for i in 0..self.engines.len() {
                out.extend(self.engine_row(i, q));
            }
            out.push(self.node(
                &format!("Open: {q}"),
                "a URL, or words for the default engine",
                OPEN_ID,
                None,
            ));
        }
        let low = q.to_lowercase();
        for (i, t) in self.top().into_iter().enumerate() {
            let r = self.top_row(i, t);
            let text = match &r {
                Row::Node { text, .. } => text.to_lowercase(),
                _ => String::new(),
            };
            if q.is_empty() || (!text.is_empty() && text.contains(&low)) {
                out.push(r);
            }
        }
        out
    }

    fn tab_rows(&self, q: &str) -> Vec<Row> {
        let tabs = match &self.tabs {
            Load::Idle | Load::Loading => return vec![self.info("loading…")],
            Load::Failed(e) => return vec![self.info(e)],
            Load::Ready(t) => t,
        };
        let low = q.trim().to_lowercase();
        let hit = |t: &str, u: &str| {
            low.is_empty() || t.to_lowercase().contains(&low) || u.to_lowercase().contains(&low)
        };
        let mut out = Vec::new();
        for t in tabs {
            let panes: Vec<&Pane> = if t.panes.len() > 1 {
                t.panes.iter().collect()
            } else {
                Vec::new()
            };
            let any_pane = panes.iter().any(|p| hit(&p.title, &p.url));
            if !hit(&t.title, &t.url) && !any_pane {
                continue;
            }
            let mut tags = Vec::new();
            if t.current {
                tags.push("current".to_string());
            }
            if t.private {
                tags.push("private".to_string());
            }
            if panes.len() > 1 {
                tags.push(format!("{} panes", panes.len()));
            }
            out.push(Row::Node {
                source: SourceId::Browser,
                text: place(&t.name, &t.title, &t.url),
                hint: String::new(),
                tag: tags.join(" · "),
                id: TAB_ID | (t.id as u64 & 0xFFFF_FFFF),
                child: None,
                dim: false,
            });
            for p in panes {
                out.push(Row::Node {
                    source: SourceId::Browser,
                    text: format!("    {}", place(&p.name, &p.title, &p.url)),
                    hint: String::new(),
                    tag: if p.focused {
                        "focused".into()
                    } else {
                        String::new()
                    },
                    id: PANE_ID | (p.id as u64 & 0xFFFF_FFFF),
                    child: None,
                    dim: false,
                });
            }
        }
        if out.is_empty() {
            out.push(self.info(if tabs.is_empty() {
                "No tabs."
            } else {
                "No matches."
            }));
        }
        out
    }

    /// The folders right under `folder` (`""`: the top level), sorted.
    fn subfolders(marks: &[Bookmark], folder: &str) -> Vec<String> {
        let mut v: Vec<String> = marks
            .iter()
            .filter_map(|b| {
                let rest = if folder.is_empty() {
                    b.folder.as_str()
                } else {
                    b.folder.strip_prefix(folder)?.strip_prefix('/')?
                };
                (!rest.is_empty()).then(|| rest.split('/').next().unwrap_or(rest).to_string())
            })
            .collect();
        v.sort_by_key(|s| s.to_lowercase());
        v.dedup();
        v
    }

    /// The folder `path` names below Bookmarks.
    fn folder_at(&self, path: &[usize]) -> Option<String> {
        let Load::Ready(marks) = &self.bookmarks else {
            return None;
        };
        let mut folder = String::new();
        for &i in path {
            let sub = Self::subfolders(marks, &folder).into_iter().nth(i)?;
            folder = if folder.is_empty() {
                sub
            } else {
                format!("{folder}/{sub}")
            };
        }
        Some(folder)
    }

    fn bookmark_rows(&self, path: &[usize], q: &str) -> Vec<Row> {
        let marks = match &self.bookmarks {
            Load::Idle | Load::Loading => return vec![self.info("loading…")],
            Load::Failed(e) => return vec![self.info(e)],
            Load::Ready(m) => m,
        };
        let low = q.trim().to_lowercase();
        let mut out = Vec::new();
        let mark_row = |i: usize, b: &Bookmark, tag: String| Row::Node {
            source: SourceId::Browser,
            text: place(&None, &b.title, &b.url),
            hint: String::new(),
            tag,
            id: MARK_ID | i as u64,
            child: None,
            dim: false,
        };
        // Typed text: every bookmark it matches, its folder as the tag.
        if !low.is_empty() {
            for (i, b) in marks.iter().enumerate() {
                if [&b.title, &b.url, &b.folder]
                    .iter()
                    .any(|t| t.to_lowercase().contains(&low))
                {
                    out.push(mark_row(i, b, b.folder.clone()));
                }
            }
            if out.is_empty() {
                out.push(self.info("No matches."));
            }
            return out;
        }
        let Some(folder) = self.folder_at(path) else {
            return Vec::new();
        };
        for (i, sub) in Self::subfolders(marks, &folder).into_iter().enumerate() {
            let inside = if folder.is_empty() {
                sub.clone()
            } else {
                format!("{folder}/{sub}")
            };
            let n = marks
                .iter()
                .filter(|b| b.folder == inside || b.folder.starts_with(&format!("{inside}/")))
                .count();
            out.push(Row::Node {
                source: SourceId::Browser,
                text: sub,
                hint: String::new(),
                tag: n.to_string(),
                id: INFO_ID - 1,
                child: Some(i),
                dim: false,
            });
        }
        for (i, b) in marks.iter().enumerate() {
            if b.folder == folder {
                out.push(mark_row(i, b, String::new()));
            }
        }
        if out.is_empty() {
            out.push(self.info("No bookmarks."));
        }
        out
    }

    fn extra_rows(&self, q: &str) -> Vec<Row> {
        match &self.extras_on {
            Load::Idle | Load::Loading => return vec![self.info("loading…")],
            Load::Failed(e) => return vec![self.info(e)],
            Load::Ready(false) => {
                return vec![
                    self.info("Ermine's extras are off: extras.enabled = false in its config.toml"),
                ];
            }
            Load::Ready(true) => {}
        }
        let low = q.trim().to_lowercase();
        EXTRAS
            .iter()
            .enumerate()
            .filter(|(_, (t, h, _))| {
                low.is_empty() || t.to_lowercase().contains(&low) || h.to_lowercase().contains(&low)
            })
            .map(|(i, (t, h, _))| self.node(t, h, EXTRA_ID | i as u64, None))
            .collect()
    }

    /// The top row a path's first index names.
    fn top_at(&self, i: usize) -> Option<Top> {
        self.top().get(i).copied()
    }

    fn spawn(&self, wake: &Waker, args: Vec<String>, done: fn(Called) -> Done) {
        let Some(r) = self.cli.clone() else {
            return;
        };
        let tx = self.tx.clone();
        let wake = wake.clone();
        std::thread::spawn(move || {
            let c = call(r.as_ref(), &args, LIST_TIMEOUT);
            let _ = tx.send(done(c));
            wake();
        });
    }

    fn receive(&mut self) {
        while let Ok(d) = self.rx.try_recv() {
            let failed = |c: Called| match c {
                Called::Down => NOT_RUNNING.to_string(),
                Called::Failed(e) => e,
                Called::Ok(_) => String::new(),
            };
            match d {
                Done::Tabs(r) => {
                    self.note_running(&r);
                    self.tabs = match r {
                        Ok(t) => Load::Ready(t),
                        Err(c) => Load::Failed(failed(c)),
                    };
                }
                Done::Bookmarks(r) => {
                    self.note_running(&r);
                    self.bookmarks = match r {
                        Ok(b) => Load::Ready(b),
                        Err(c) => Load::Failed(failed(c)),
                    };
                }
                Done::Extras(r) => {
                    self.note_running(&r);
                    self.extras_on = match r {
                        Ok(b) => Load::Ready(b),
                        Err(c) => Load::Failed(failed(c)),
                    };
                }
            }
        }
    }

    fn note_running<T>(&mut self, r: &Result<T, Called>) {
        match r {
            Ok(_) => self.running = Some(true),
            Err(Called::Down) => self.running = Some(false),
            Err(_) => {}
        }
    }

    /// Enter (`pane`: Shift+Enter) on `row`: what to run.
    pub fn op(&self, row: &Row, pane: bool) -> Option<Op> {
        let Row::Node {
            source: SourceId::Browser,
            id,
            text,
            child,
            ..
        } = row
        else {
            return None;
        };
        let id = *id;
        if id == INFO_ID || (child.is_some() && !self.down()) {
            return None;
        }
        let low = id & !KINDS;
        if id & ENGINE_ID != 0 {
            let e = self.engines.get(low as usize)?;
            let q = text.strip_prefix(&format!("Search {}: ", e.name))?;
            return Some(match search_url(&e.url, q) {
                Some(url) => Op::Search { url, pane },
                None => Op::Say(format!("type what to search {} for", e.name)),
            });
        }
        if id == OPEN_ID {
            let t = text.strip_prefix("Open: ")?;
            return Some(Op::Open {
                text: t.to_string(),
                pane,
            });
        }
        if id & TAB_ID != 0 {
            return Some(Op::FocusTab(low as i64));
        }
        if id & PANE_ID != 0 {
            return Some(Op::FocusPane(low as i64));
        }
        if id & MARK_ID != 0 {
            let Load::Ready(m) = &self.bookmarks else {
                return None;
            };
            return Some(Op::Bookmark {
                url: m.get(low as usize)?.url.clone(),
                pane,
            });
        }
        if id & EXTRA_ID != 0 {
            return EXTRAS.get(low as usize).map(|e| Op::Extra(e.2));
        }
        if id & TOP_ID != 0 && id != HELP_ID {
            let down = self.down();
            return Some(match self.top_at(low as usize)? {
                Top::Engine(e) => Op::Say(format!(
                    "type what to search {} for, then Enter",
                    self.engines[e].name
                )),
                Top::Open => Op::Say("type a URL or words, then Enter".into()),
                Top::SetUpConfluence => Op::Settings,
                _ if down => Op::Start,
                Top::NewTab => Op::NewTab,
                Top::NewPane => Op::NewPane,
                Top::NewWindow => Op::NewWindow,
                Top::Private => Op::PrivateWindow,
                Top::Tabs | Top::Bookmarks | Top::Extensions | Top::NoErmine | Top::Help => {
                    return None;
                }
            });
        }
        None
    }

    /// The footer's keys for `row`.
    pub fn keys(&self, row: Option<&Row>) -> Vec<String> {
        match row {
            Some(Row::Node {
                id, child: None, ..
            }) if *id & (ENGINE_ID | MARK_ID) != 0 || *id == OPEN_ID => {
                vec!["Enter new tab".into(), "Shift+Enter new pane".into()]
            }
            Some(Row::Node {
                id, child: None, ..
            }) if *id & (TAB_ID | PANE_ID) != 0 => {
                vec!["Enter go to it".into()]
            }
            Some(Row::Node { child: Some(_), .. }) => vec!["Enter open".into()],
            Some(Row::Node { id, .. }) if *id != INFO_ID => vec!["Enter".into()],
            _ => Vec::new(),
        }
    }
}

impl Source for BrowserSource {
    fn id(&self) -> SourceId {
        SourceId::Browser
    }

    fn name(&self) -> &str {
        NAME
    }

    fn sections(&self) -> &[&str] {
        &[]
    }

    /// Root search: none here (the engine rows come last, `root_rows`).
    fn rows(&self, _section: usize, _query: &str) -> Vec<Row> {
        Vec::new()
    }

    fn activate(&self, row: &Row) -> Action {
        match row {
            Row::Node {
                source: SourceId::Browser,
                child: Some(c),
                ..
            } if !self.down() => Action::Descend(*c),
            Row::Node {
                source: SourceId::Browser,
                id: HELP_ID,
                ..
            } => Action::Detail(HELP_ID),
            _ => self.op(row, false).map_or(Action::Nothing, Action::Browser),
        }
    }

    fn is_tree(&self) -> bool {
        true
    }

    fn rows_at(&self, path: &[usize], _section: usize, query: &str) -> Vec<Row> {
        let Some((&first, below)) = path.split_first() else {
            return self.top_rows(query);
        };
        match self.top_at(first) {
            Some(Top::Tabs) => self.tab_rows(query),
            Some(Top::Bookmarks) => self.bookmark_rows(below, query),
            Some(Top::Extensions) => self.extra_rows(query),
            _ => Vec::new(),
        }
    }

    fn crumbs(&self, path: &[usize]) -> Vec<String> {
        let mut v = vec![NAME.to_string()];
        if let Some((&first, below)) = path.split_first() {
            match self.top_at(first) {
                Some(Top::Tabs) => v.push("Tabs".into()),
                Some(Top::Extensions) => v.push("Extensions".into()),
                Some(Top::Bookmarks) => {
                    v.push("Bookmarks".into());
                    if let Some(f) = self.folder_at(below) {
                        v.extend(f.split('/').filter(|s| !s.is_empty()).map(str::to_string));
                    }
                }
                _ => {}
            }
        }
        v
    }

    fn detail(&self, id: u64) -> Option<Detail> {
        (id == HELP_ID).then(|| Detail {
            title: "Browser: help".into(),
            body: Body::Text {
                text: HELP.into(),
                truncated: false,
            },
        })
    }

    /// Entered: the levels are listed afresh, and whether Ermine listens is
    /// asked (a connect to its socket: no process).
    fn on_open(&mut self) {
        self.receive();
        self.tabs = Load::Idle;
        self.bookmarks = Load::Idle;
        self.extras_on = Load::Idle;
        if self.installed() {
            self.running = Some((self.probe)());
        }
    }

    /// One call per level when it is first shown, never per keystroke.
    fn visit(&mut self, path: &[usize], _query: &str, wake: &Waker) {
        self.receive();
        let Some(&first) = path.first() else {
            return;
        };
        match self.top_at(first) {
            Some(Top::Tabs) if self.tabs == Load::Idle => {
                self.tabs = Load::Loading;
                self.spawn(wake, args(&["--json", "tabs"]), |c| {
                    Done::Tabs(match c {
                        Called::Ok(out) => parse_tabs(&out).map_err(Called::Failed),
                        e => Err(e),
                    })
                });
            }
            Some(Top::Bookmarks) if self.bookmarks == Load::Idle => {
                self.bookmarks = Load::Loading;
                self.spawn(wake, args(&["--json", "bookmarks"]), |c| {
                    Done::Bookmarks(match c {
                        Called::Ok(out) => parse_bookmarks(&out).map_err(Called::Failed),
                        e => Err(e),
                    })
                });
            }
            // Whether the running Ermine offers them: `extras.enabled`.
            Some(Top::Extensions) if self.extras_on == Load::Idle => {
                self.extras_on = Load::Loading;
                self.spawn(wake, args(&["--json", "get", "extras.enabled"]), |c| {
                    Done::Extras(match c {
                        Called::Ok(out) => Ok(serde_json::from_str::<serde_json::Value>(&out)
                            .ok()
                            .and_then(|v| v.get("value")?.as_bool())
                            .unwrap_or(true)),
                        e => Err(e),
                    })
                });
            }
            _ => {}
        }
    }

    fn reload(&mut self, path: &[usize]) {
        match path.first().and_then(|&i| self.top_at(i)) {
            Some(Top::Tabs) => self.tabs = Load::Idle,
            Some(Top::Bookmarks) => self.bookmarks = Load::Idle,
            Some(Top::Extensions) => self.extras_on = Load::Idle,
            _ => {}
        }
    }

    fn take_status(&mut self) -> Option<String> {
        (!self.status.is_empty()).then(|| self.status.remove(0))
    }
}

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Mutex;

    const TABS: &str = include_str!("testdata/ermine-2.0-tabs.json");
    const PANES: &str = include_str!("testdata/ermine-2.0-panes.json");
    const BOOKMARKS: &str = include_str!("testdata/ermine-2.0-bookmarks.json");

    /// A fake `ermine-cli`: answers from the fixtures, or as a missing
    /// socket does (exit 2); every call recorded.
    pub struct FakeCli {
        pub calls: Mutex<Vec<Vec<String>>>,
        pub down: AtomicBool,
        pub extras: bool,
    }

    impl Runner for FakeCli {
        fn run(
            &self,
            args: &[String],
            _timeout: Duration,
            _cancel: Option<&AtomicBool>,
        ) -> (Option<i32>, Result<Output, Failure>) {
            self.calls.lock().unwrap().push(args.to_vec());
            if self.down.load(std::sync::atomic::Ordering::Relaxed) {
                return (
                    Some(2),
                    Err(Failure::Exit(
                        "ermine-cli: cannot connect to /tmp/x.sock: No such file or directory \
                         (os error 2)\nermine-cli: is Ermine running with this ERMINE_DIR?\n"
                            .into(),
                    )),
                );
            }
            let a: Vec<&str> = args.iter().map(String::as_str).collect();
            let text = match a.as_slice() {
                ["--json", "tabs"] => TABS.to_string(),
                ["--json", "bookmarks"] => BOOKMARKS.to_string(),
                ["--json", "get", "extras.enabled"] => {
                    format!(r#"{{"name":"extras.enabled","value":{}}}"#, self.extras)
                }
                ["--json", "get", "url.default_page"] => {
                    r#"{"name":"url.default_page","value":"ermine://start"}"#.to_string()
                }
                _ => String::new(),
            };
            (
                Some(0),
                Ok(Output {
                    text,
                    truncated: false,
                    stderr: String::new(),
                }),
            )
        }
    }

    #[derive(Default)]
    pub struct FakeStart {
        pub started: Mutex<Vec<(PathBuf, Vec<String>)>>,
    }

    impl Starter for FakeStart {
        fn start(&self, program: &Path, args: &[String]) -> Result<(), String> {
            self.started
                .lock()
                .unwrap()
                .push((program.to_path_buf(), args.to_vec()));
            Ok(())
        }
    }

    pub fn found() -> Found {
        Found {
            cli: PathBuf::from("/x/Ermine.app/Contents/MacOS/ermine-cli"),
            app: Some(PathBuf::from("/x/Ermine.app/Contents/MacOS/ermine")),
            extras: true,
        }
    }

    /// The Browser on a fake Ermine (`down`: not running).
    pub fn fake(down: bool) -> (BrowserSource, Arc<FakeCli>, Arc<FakeStart>) {
        let cli = Arc::new(FakeCli {
            calls: Mutex::new(Vec::new()),
            down: AtomicBool::new(down),
            extras: true,
        });
        let start = Arc::new(FakeStart::default());
        let b = BrowserSource::with(
            Some(found()),
            Some(cli.clone() as Arc<dyn Runner>),
            start.clone(),
            Arc::new(move || !down),
        );
        (b, cli, start)
    }

    /// No Ermine at all.
    pub fn absent() -> (BrowserSource, Arc<FakeStart>) {
        let start = Arc::new(FakeStart::default());
        let b = BrowserSource::with(None, None, start.clone(), Arc::new(|| false));
        (b, start)
    }

    fn texts(rows: &[Row]) -> Vec<String> {
        rows.iter()
            .map(|r| match r {
                Row::Node {
                    text, hint, dim, ..
                } if *dim => format!("({hint})"),
                Row::Node { text, .. } => text.clone(),
                _ => String::new(),
            })
            .collect()
    }

    pub fn settle(b: &mut BrowserSource, path: &[usize]) {
        let wake: Waker = Arc::new(|| {});
        let t = Instant::now();
        b.visit(path, "", &wake);
        while t.elapsed() < Duration::from_secs(2) {
            b.visit(path, "", &wake);
            let r = b.rows_at(path, 0, "");
            if !matches!(r.first(), Some(Row::Node { hint, dim: true, .. }) if hint == "loading…")
            {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn position(b: &BrowserSource, t: &str) -> usize {
        texts(&b.rows_at(&[], 0, ""))
            .iter()
            .position(|x| x == t)
            .unwrap_or_else(|| panic!("no {t} row"))
    }

    #[test]
    fn a_search_url_encodes_every_reserved_character_and_unicode() {
        let g = "https://www.google.com/search?q={}";
        assert_eq!(
            search_url(g, "rust lifetimes").as_deref(),
            Some("https://www.google.com/search?q=rust%20lifetimes")
        );
        let u = search_url(g, "a;;b&c#d+e?f").unwrap();
        assert_eq!(
            u,
            "https://www.google.com/search?q=a%3B%3Bb%26c%23d%2Be%3Ff"
        );
        let q = u.split_once("q=").unwrap().1;
        for c in [';', '&', '#', '+', '?'] {
            assert!(!q.contains(c), "{c} in {q}");
        }
        assert_eq!(
            search_url(g, "café 日本").as_deref(),
            Some("https://www.google.com/search?q=caf%C3%A9%20%E6%97%A5%E6%9C%AC")
        );
        assert_eq!(encode("A-z_0.9~"), "A-z_0.9~", "unreserved kept");
        assert_eq!(search_url(g, "   "), None, "an empty query opens nothing");
        assert_eq!(search_url("http://x.example/?q={}", "a"), None);
    }

    #[test]
    fn the_confluence_helper_picks_clouds_or_servers_search_path() {
        assert_eq!(
            confluence_template("https://work.atlassian.net/").unwrap(),
            (
                "https://work.atlassian.net/wiki/search?text={}".to_string(),
                ConfluenceForm::Cloud
            )
        );
        // Self-hosted (the user's work Confluence): Server's path.
        assert_eq!(
            confluence_template(" https://wiki.work.example ").unwrap(),
            (
                "https://wiki.work.example/dosearchsite.action?queryString={}".to_string(),
                ConfluenceForm::Server
            )
        );
        let e = confluence_template("http://wiki.work.example").unwrap_err();
        assert!(e.contains("https://"), "{e}");
        assert!(confluence_template("wiki.work.example").is_err());
        assert!(confluence_template("https://wiki.work.example/{}").is_err());
        // A template by hand: {} once, https only.
        assert!(
            check_template("https://wiki.work.example/search")
                .unwrap_err()
                .contains("{}")
        );
        assert!(
            check_template("https://x.example/{}/{}")
                .unwrap_err()
                .contains("once")
        );
        assert!(check_template("http://x.example/?q={}").is_err());
        assert!(check_template("https://x.example/?q={}").is_ok());
        // Saving the address adds the engine, or replaces it in its place.
        let one = with_confluence(&[Engine::google()], "https://wiki.work.example/a?q={}");
        assert_eq!(one.len(), 2);
        let two = with_confluence(&one, "https://wiki.work.example/b?q={}");
        assert_eq!(two.len(), 2);
        assert_eq!(two[1].url, "https://wiki.work.example/b?q={}");
    }

    #[test]
    fn enter_opens_a_tab_and_shift_enter_a_pane_with_the_url_one_argument() {
        let (mut b, cli, start) = fake(false);
        b.set_engines(&[Engine::google()]);
        let rows = b.rows_at(&[], 0, "rust lifetimes; :quit");
        assert_eq!(texts(&rows)[0], "Search Google: rust lifetimes; :quit");
        let tab = b.op(&rows[0], false).unwrap();
        let pane = b.op(&rows[0], true).unwrap();
        let d = b.driver();
        d.run(&tab).unwrap();
        d.run(&pane).unwrap();
        let url = "https://www.google.com/search?q=rust%20lifetimes%3B%20%3Aquit";
        let calls = cli.calls.lock().unwrap().clone();
        assert_eq!(
            calls,
            [
                vec!["open".to_string(), url.to_string()],
                vec!["call".into(), "window.raise".into()],
                vec!["pane-open".to_string(), url.to_string()],
                vec!["call".into(), "window.raise".into()],
            ]
        );
        assert!(start.started.lock().unwrap().is_empty());
    }

    #[test]
    fn no_call_puts_typed_text_in_a_colon_command() {
        let (mut b, cli, _) = fake(false);
        b.set_engines(&[
            Engine::google(),
            Engine {
                name: "Confluence".into(),
                url: "https://wiki.work.example/dosearchsite.action?queryString={}".into(),
            },
        ]);
        let d = b.driver();
        let typed = ":open -w ;; :quit";
        for row in b.rows_at(&[], 0, typed) {
            for pane in [false, true] {
                if let Some(op) = b.op(&row, pane) {
                    let _ = d.run(&op);
                }
            }
        }
        // Every row of every level, both keys.
        let (tabs, marks, extras) = (
            position(&b, "Tabs"),
            position(&b, "Bookmarks"),
            position(&b, "Extensions"),
        );
        settle(&mut b, &[tabs]);
        settle(&mut b, &[marks]);
        settle(&mut b, &[extras]);
        let levels = [vec![], vec![tabs], vec![marks], vec![extras]];
        for p in &levels {
            for row in b.rows_at(p, 0, "") {
                for pane in [false, true] {
                    if let Some(op) = b.op(&row, pane) {
                        let _ = d.run(&op);
                    }
                }
            }
        }
        let calls = cli.calls.lock().unwrap().clone();
        let allowed = [
            vec![":open", "-w"],
            vec![":open", "-p"],
            vec![":jump"],
            vec![":prs"],
            vec![":term"],
        ];
        for c in &calls {
            if c.iter().any(|a| a.starts_with(':')) {
                let c: Vec<&str> = c.iter().map(String::as_str).collect();
                assert!(
                    allowed.contains(&c),
                    "a : argument outside the fixed ones: {c:?}"
                );
            }
            assert!(
                !c.iter().any(|a| a.contains(";;")),
                "typed text reached Ermine raw: {c:?}"
            );
        }
        // The typed text went as one argument of `open`, percent-encoded
        // in a search, as it is in Open.
        assert!(
            calls
                .iter()
                .any(|c| c[0] == "open" && c[1].contains("%3Aopen%20-w"))
        );
        assert!(calls.iter().any(|c| c == &[":open", "-w"]));
        assert!(calls.iter().any(|c| c == &[":jump"]));
        // Open with text that reads as a command is refused, not sent.
        let open = b
            .rows_at(&[], 0, typed)
            .into_iter()
            .find(|r| matches!(r, Row::Node { text, .. } if text.starts_with("Open: ")));
        let op = b.op(&open.unwrap(), false).unwrap();
        assert!(d.run(&op).unwrap_err().contains(":command"));
    }

    #[test]
    fn not_running_a_search_starts_ermine_on_it_and_the_rest_say_so() {
        let (mut b, cli, start) = fake(true);
        let rows = b.rows_at(&[], 0, "ab");
        let op = b.op(&rows[0], false).unwrap();
        let said = b.driver().run(&op).unwrap();
        assert_eq!(said, "starting Ermine…");
        assert_eq!(cli.calls.lock().unwrap()[0][0], "open");
        assert_eq!(
            start.started.lock().unwrap().clone(),
            [(
                PathBuf::from("/x/Ermine.app/Contents/MacOS/ermine"),
                vec!["https://www.google.com/search?q=ab".to_string()]
            )]
        );
        // The probe on entering (a connect, no process) says so too.
        b.on_open();
        let rows = b.rows_at(&[], 0, "");
        let pane = rows
            .iter()
            .find(|r| matches!(r, Row::Node { text, .. } if text == "New pane"))
            .unwrap();
        assert!(matches!(pane, Row::Node { hint, .. } if hint == NOT_RUNNING));
        assert_eq!(b.op(pane, false), Some(Op::Start));
        let tabs = &rows[position(&b, "Tabs")];
        assert!(matches!(tabs, Row::Node { hint, child: None, .. } if hint == NOT_RUNNING));
        assert_eq!(b.activate(tabs), Action::Browser(Op::Start));
        b.driver().run(&Op::Start).unwrap();
        assert_eq!(
            start.started.lock().unwrap()[1].1,
            Vec::<String>::new(),
            "bare"
        );
    }

    #[test]
    fn without_ermine_a_search_opens_the_default_browser_and_ermines_rows_are_gone() {
        let (b, start) = absent();
        let all = texts(&b.rows_at(&[], 0, ""));
        for gone in [
            "New tab",
            "New pane",
            "New window",
            "Private window",
            "Tabs",
            "Bookmarks",
            "Extensions",
        ] {
            assert!(!all.contains(&gone.to_string()), "{gone} in {all:?}");
        }
        assert!(all.contains(&format!("({NOT_INSTALLED})")), "{all:?}");
        let rows = b.rows_at(&[], 0, "rust");
        b.driver().run(&b.op(&rows[0], false).unwrap()).unwrap();
        let open = rows
            .iter()
            .find(|r| matches!(r, Row::Node { text, .. } if text == "Open: rust"))
            .unwrap();
        b.driver().run(&b.op(open, false).unwrap()).unwrap();
        assert_eq!(
            start.started.lock().unwrap().clone(),
            [
                (
                    PathBuf::from("/usr/bin/open"),
                    vec!["https://www.google.com/search?q=rust".to_string()]
                ),
                (
                    PathBuf::from("/usr/bin/open"),
                    vec!["https://www.google.com/search?q=rust".to_string()]
                ),
            ]
        );
    }

    #[test]
    fn tabs_and_bookmarks_come_from_the_fixtures_one_call_each() {
        let (mut b, cli, _) = fake(false);
        b.on_open();
        assert!(
            cli.calls.lock().unwrap().is_empty(),
            "entering runs nothing"
        );
        let tabs = position(&b, "Tabs");
        settle(&mut b, &[tabs]);
        // Typing at the level filters what was listed: no new call.
        let wake: Waker = Arc::new(|| {});
        for q in ["d", "do", "doc"] {
            b.visit(&[tabs], q, &wake);
        }
        let rows = b.rows_at(&[tabs], 0, "");
        assert_eq!(
            texts(&rows),
            [
                "Example Docs · docs.example.com",
                "Issue 42 · tracker.example.org",
                "    Issue 42 · tracker.example.org",
                "    Build log · ci.example.org",
                "Start page · start.example.net",
            ]
        );
        assert_eq!(b.op(&rows[0], false), Some(Op::FocusTab(3)));
        assert_eq!(b.op(&rows[3], false), Some(Op::FocusPane(9)));
        b.driver().run(&Op::FocusTab(3)).unwrap();
        b.driver().run(&Op::FocusPane(9)).unwrap();
        let marks = position(&b, "Bookmarks");
        settle(&mut b, &[marks]);
        let top = b.rows_at(&[marks], 0, "");
        assert_eq!(
            texts(&top),
            ["Tools", "Work", "Example home · www.example.com"]
        );
        assert_eq!(b.activate(&top[1]), Action::Descend(1));
        let work = b.rows_at(&[marks, 1], 0, "");
        assert_eq!(texts(&work), ["Wiki", "Tracker · tracker.example.org"]);
        assert_eq!(
            b.crumbs(&[marks, 1, 0]),
            ["Browser", "Bookmarks", "Work", "Wiki"]
        );
        let wiki = b.rows_at(&[marks, 1, 0], 0, "");
        assert_eq!(texts(&wiki), ["Team space · wiki.work.example"]);
        let op = b.op(&wiki[0], false).unwrap();
        assert_eq!(
            op,
            Op::Bookmark {
                url: "https://wiki.work.example/display/TEAM".into(),
                pane: false
            }
        );
        b.driver().run(&op).unwrap();
        let calls = cli.calls.lock().unwrap().clone();
        let lists = |w: &str| {
            calls
                .iter()
                .filter(|c| c.get(1).map(String::as_str) == Some(w))
                .count()
        };
        assert_eq!((lists("tabs"), lists("bookmarks")), (1, 1), "{calls:?}");
        assert!(calls.contains(&vec!["focus".to_string(), "id:3".to_string()]));
        assert!(calls.contains(&vec!["pane-focus".to_string(), "9".to_string()]));
        assert!(calls.contains(&vec![
            "open".to_string(),
            "https://wiki.work.example/display/TEAM".to_string()
        ]));
        // pane.list's shape is a tab's `panes`.
        let panes = parse_panes(PANES).unwrap();
        assert_eq!(panes.len(), 2);
        assert!(panes[0].focused);
    }

    #[test]
    fn root_search_rows_need_two_characters_and_one_per_engine() {
        let (mut b, _, _) = fake(false);
        assert!(b.root_rows("a").is_empty());
        assert_eq!(texts(&b.root_rows("ab")), ["Search Google: ab"]);
        b.set_engines(&with_confluence(
            &[Engine::google()],
            "https://wiki.work.example/dosearchsite.action?queryString={}",
        ));
        assert_eq!(
            texts(&b.root_rows("Ab Cd")),
            ["Search Google: Ab Cd", "Search Confluence: Ab Cd"]
        );
        let rows = b.root_rows("Ab Cd");
        assert_eq!(
            b.op(&rows[1], false),
            Some(Op::Search {
                url: "https://wiki.work.example/dosearchsite.action?queryString=Ab%20Cd".into(),
                pane: false
            })
        );
        // With Confluence set, the set-up row goes.
        assert!(!texts(&b.rows_at(&[], 0, "")).contains(&"Set up Confluence search".to_string()));
    }

    #[test]
    fn ermine_is_found_in_its_bundle_before_the_shell_wrappers() {
        let home = Path::new("/h");
        let exe = |p: &Path| {
            [
                "/h/.local/bin/ermine-cli",
                "/h/.local/bin/ermine",
                "/Applications/Ermine.app/Contents/MacOS/ermine-cli",
                "/Applications/Ermine.app/Contents/MacOS/ermine",
                "/Applications/Ermine.app/Contents/MacOS/ermine-extras",
            ]
            .contains(&p.to_str().unwrap())
        };
        let f = find(None, Some(home), exe).unwrap();
        assert_eq!(
            f.cli,
            Path::new("/Applications/Ermine.app/Contents/MacOS/ermine-cli")
        );
        assert!(f.extras);
        let only_wrappers = |p: &Path| {
            ["/h/.local/bin/ermine-cli", "/h/.local/bin/ermine"].contains(&p.to_str().unwrap())
        };
        let f = find(None, Some(home), only_wrappers).unwrap();
        assert_eq!(f.cli, Path::new("/h/.local/bin/ermine-cli"));
        assert!(!f.extras, "no extras without the bundle");
        assert!(find(None, Some(home), |_| false).is_none());
        assert_eq!(
            fnv1a64(b"/Users/someone/.ermine"),
            fnv1a64(b"/Users/someone/.ermine")
        );
        assert_eq!(fnv1a64(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(host_of("https://u@a.example:8080/x?y"), "a.example");
    }
}
