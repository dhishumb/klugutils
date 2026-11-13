//! Browser (3.22.0, plan `docs/plans/pluck-menu-browser.md`): "can i also
//! get an entry for ermine browser, with submenu to create tab, pane, maybe
//! search something in google. if possibe searching something on work
//! confluence, maybe have shortcuts for tools, extensions we have built"
//! (the user).
//!
//! 3.23.0: "the browser has too many entries for blank opening. i think
//! maybe they can be oraganized a little better. maybe we keep a key bind
//! for new tab/pane and it is just tied to each entry where its opened"
//! (the user). Eleven rows became at most five, and one set of keys says
//! where a page opens, on every row that opens one.
//!
//! ```text
//! Browser                   the field: "type to search Google / Confluence, or a URL"
//!   New tab                 Enter: new tab · Shift+Enter: new pane · Ctrl+Enter: private
//!   Tabs                    every tab and pane; Enter goes to it
//!   Bookmarks               Ermine's, by folder
//!   Extensions              :jump, :prs, :term (Ermine's bundled extras)
//!   Help                    the keys; setting up Confluence search
//!
//! typed "rust lifetimes"    Search Google: rust lifetimes
//!                           Search Confluence: rust lifetimes
//!                           then the rows above that it matches
//! typed "docs.rs/serde"     Open: docs.rs/serde       (an address: first)
//!                           Search Google: docs.rs/serde …
//! typed "proj-2134"         Open PROJ-2134 in Jira    (a Jira key: first)
//! typed "@vgupta"           Jira: assigned to vgupta  (a person: first)
//! ```
//!
//! A row that opens a page (New tab, a search, Open, a bookmark, and the
//! root's search rows): Enter a new tab, Shift+Enter a new pane in the
//! current tab, Ctrl+Enter private (`Where`). Tabs rows go to the tab and
//! Extensions run; Shift+Enter and Ctrl+Enter there only say so. Words
//! go to the engines' rows: `Open: <q>` is there only for an address (a
//! scheme, or no space and a dot, `localhost` or a `:port`), never for
//! Ermine's own default engine. New window and Private window are gone
//! (Ermine is asked for a single window), Open URL or search and the
//! `Search <engine>…` rows are what typing does, and setting up
//! Confluence is in Help and Settings › Browser.
//!
//! Private (`Features`): Ermine's session is asked for `open [URL]
//! --private` (a private tab), `"private"` in `--json tabs` and
//! `"features"` in `--json version` with `"private-tabs"`. The features
//! are read once per run (the first time Browser shows with Ermine up,
//! or by the worker on a Ctrl+Enter before that), never per keypress; a
//! missing field is none. With `private-tabs`, Ctrl+Enter is `open [URL]
//! --private`, the URL its own argument. Without, New tab opens Ermine's
//! private window (the fixed `:open -p`) and a page says "private tabs
//! need a newer Ermine" and runs nothing: typed text never goes through
//! a `:command`.
//!
//! 3.26.0 (plan `docs/plans/pluck-flows-export-jira.md`): "jira needs a
//! little more help our tickets have format like PR....-21... the text
//! and number with a - in the middle. i also want to pull up stories by
//! userid." (the user). A Jira key typed whole (`jira_key`: any case,
//! written upper case) is `Open PROJ-2134 in Jira`, the first row,
//! opening `<jira>/browse/PROJ-2134`; `@userid` (`@me`) is `Jira:
//! assigned to userid`, opening `<jira>/issues/?jql=` and the encoded
//! `assignee = "userid" ORDER BY updated DESC` (`assignee =
//! currentUser()`). Both open a page, so Enter, Shift+Enter and
//! Ctrl+Enter work as on a search, the URL its own argument; the engine
//! rows follow. The Jira address is Settings › Browser's
//! (`browser_jira`), else Issei's `jira-url` (`issei settings get
//! jira-url --json`, Issei 3.1.0), read once per run on a thread the
//! first time Browser's top shows, never per keypress. Neither: no Jira
//! rows.
//!
//! 3.27.0: "lastly for ermine. can we also get bookmarks to show" (the
//! user), and, asked what that meant: "Typing finds bookmarks: in Pluck's
//! Browser (and the main-menu search), typed text also lists matching
//! bookmarks, with the usual Enter, Shift+Enter and Ctrl+Enter."
//!
//! ```text
//! typed "wiki"              (Jira rows, Open: …)
//!                           Team space · wiki.work.example      Work/Wiki
//!                           … five at most, then
//!                           (3 more in Bookmarks)    Enter: Bookmarks, "wiki" typed
//!                           Search Google: wiki
//! main menu, typed "wiki"   … Search Google: wiki
//!                           Team space · wiki.work.example      bookmark
//!                           (three at most)
//! ```
//!
//! A bookmark matches as in Browser › Bookmarks' own search (`mark_hit`:
//! the name, the URL or the folder, ignoring case), and its row is the
//! same row (`mark_row`, `MARK_ID`), so it opens as any bookmark. The
//! list is Bookmarks' (`bookmarks`), read once per panel show
//! (`on_show`): when Browser's top shows (`visit`) or the main menu does
//! (`visit_root`, after the socket probe, no process), with Ermine
//! running; every keystroke filters it. Not running, loading or failed:
//! no bookmark rows and no error row (Bookmarks says its own).
//!
//! Ermine is found like Tatami, the bundle first
//! (`/Applications/Ermine.app/Contents/MacOS`: `~/.local/bin`'s `ermine`
//! and `ermine-cli` are `/bin/sh` wrappers that exec it, and no shell runs
//! for Ermine), once per run, so the root opens without a process. Every
//! call is `ermine-cli` with each value its own argument: a URL is one
//! argument of `open` or `pane-open`, and the only `:command`s are fixed
//! strings (`:open -p`, `:jump`, `:prs`, `:term`), so typed text never
//! reaches Ermine's command line (where `;;` chains commands). The log
//! has the verb, the exit code and the time, never a URL.
//!
//! Pluck builds a search's URL itself (`search_url`: the engine's template,
//! `{}` the query percent-encoded), so "Search Google" does not depend on
//! Ermine's default engine (DuckDuckGo). Pluck never calls Confluence:
//! Ermine opens the page, its SSO is Ermine's.
//!
//! Ermine not running (`ermine-cli` cannot connect: exit 2): a search or
//! a URL starts it with `ermine <url>`; the other rows say so and start it
//! bare, and Ctrl+Enter on a page says to start it first (a private page
//! is never opened as a normal one). Ermine not installed: searches and
//! URLs go to the default browser (`/usr/bin/open <url>`) and the
//! Ermine-only rows are a dim note.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;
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
/// The hint of a row that opens a page (3.23.0).
pub const OPEN_KEYS: &str = "Enter: new tab · Shift+Enter: new pane · Ctrl+Enter: private";
/// The same without Ermine.
const DEFAULT_BROWSER: &str = "Enter: in the default browser";
/// Ctrl+Enter on a page when Ermine has no private tabs: nothing runs.
pub const NEEDS_NEWER: &str = "private tabs need a newer Ermine";
/// Ctrl+Enter on a page while Ermine is not running.
pub const PRIVATE_DOWN: &str =
    "Ermine isn't running · Enter on New tab starts it, then Ctrl+Enter opens this private";
/// Ctrl+Enter on a page without Ermine.
pub const PRIVATE_NO_ERMINE: &str = "private needs Ermine · Enter opens it in the default browser";
/// The feature `--json version` names for `open --private`.
pub const PRIVATE_TABS: &str = "private-tabs";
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
/// 3.26.0: `Open KEY in Jira` (low bit 0) and `Jira: assigned to …` (1).
const JIRA_ID: u64 = 1 << 55;
/// 3.27.0: `N more in Bookmarks`, under the typed bookmarks at the top.
const MORE_ID: u64 = 1 << 54;
/// Typed text lists this many bookmarks at Browser's top (3.27.0) …
const TOP_MARKS: usize = 5;
/// … and this many in the main menu's search.
const ROOT_MARKS: usize = 3;
/// A bookmark's tag in the main menu's search.
pub const MARK_TAG: &str = "bookmark";
/// A dim note: nothing to do.
pub const INFO_ID: u64 = u64::MAX;
/// The Help row's detail.
const HELP_ID: u64 = TOP_ID | 0xFFFF;
const KINDS: u64 = TOP_ID | ENGINE_ID | OPEN_ID | TAB_ID | PANE_ID | MARK_ID | EXTRA_ID | JIRA_ID;
/// `issei settings get jira-url --json`: the store opens without the
/// Keychain asking.
const JIRA_TIMEOUT: Duration = Duration::from_secs(10);

/// What the Browser's Help row says.
pub const HELP: &str = "\
Browser (3.23.0; Jira 3.26.0; bookmarks 3.27.0): Ermine from the panel,
through ermine-cli.

  Type               a Search <engine>: <what you typed> row per engine;
                     an address (https://…, docs.rs/serde, localhost:3000)
                     adds Open: <it>, first. At the main menu, 2 or more
                     characters typed add the Search rows at the end
  A Jira key         proj-2134 or PROJ-2134 (3.26.0): Open PROJ-2134 in
                     Jira, first (<jira>/browse/PROJ-2134)
  @userid, @me       Jira: assigned to userid: their issues, newest first
                     (<jira>/issues/?jql=assignee = \"userid\" …)
  Bookmarks typed    (3.27.0) the bookmarks whose name, address or folder
                     holds what you typed, before the Search rows: 5 at
                     most, then N more in Bookmarks (Enter: Bookmarks,
                     searched for it). At the main menu, 3 at most, tagged
                     bookmark, after the Search rows. Listed once each
                     time the panel shows, with Ermine running; never on
                     a key
  On a row that opens a page (New tab, a search, Open, a bookmark, Jira):
    Enter            a new tab
    Shift+Enter      a new pane beside the page, in the current tab
    Ctrl+Enter       private: a private tab with an Ermine that has them;
                     with an older one New tab opens a private window and
                     a page says \"private tabs need a newer Ermine\"
  New tab            the default page (url.default_page)
  Tabs               every tab, its panes under it; Enter goes to it;
                     a private tab says private
  Bookmarks          by folder
  Extensions         Ermine's bundled extras: :jump, :prs, :term
  Confluence search  set it up in Settings › Browser: type the address
                     you open Confluence at (Pluck picks the search path
                     for Cloud or Server); any https:// template with {}
                     for the query can be an engine too
  Jira address       Settings › Browser; empty is Issei's jira-url (read
                     once). Without either, no Jira rows
  Not running        a search starts Ermine on its page; the rest start it
  Not installed      searches and addresses open in the default browser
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

/// Whether `t` starts with a scheme (`https://`, `ermine://`).
fn has_scheme(t: &str) -> bool {
    t.split_once("://").is_some_and(|(s, _)| {
        s.starts_with(|c: char| c.is_ascii_alphabetic())
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
    })
}

/// Whether typed text is an address (3.23.0: `Open: <q>` is offered only
/// then) rather than words to search for: a scheme, or no space and a
/// host with a dot (`docs.rs/serde`), `localhost` or a `:port`.
pub fn looks_url(t: &str) -> bool {
    let t = t.trim();
    if t.is_empty() || refused(t) {
        return false;
    }
    if has_scheme(t) {
        return true;
    }
    if t.contains(char::is_whitespace) {
        return false;
    }
    let host = t.split(['/', '?', '#']).next().unwrap_or("");
    let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
    let (name, port) = match host.rsplit_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (host, None),
    };
    let port_ok = port.is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    if name.is_empty() || (port.is_some() && !port_ok) {
        return false;
    }
    port_ok
        || name.eq_ignore_ascii_case("localhost")
        || (name.contains('.') && !name.starts_with('.') && !name.ends_with('.'))
}

/// Typed text that would read as an option or a command to Ermine.
fn refused(t: &str) -> bool {
    let t = t.trim_start();
    t.starts_with(':') || t.starts_with('-')
}

// ───────────────────────── Jira (3.26.0) ─────────────────────────

/// A Jira key typed whole (`[A-Za-z][A-Za-z0-9_]*-[0-9]+`, the query
/// trimmed), written upper case: `proj-2134` is `PROJ-2134`. "our tickets
/// have format like PR....-21... the text and number with a - in the
/// middle" (the user). Also Run › Stories' (`issei`).
pub fn jira_key(q: &str) -> Option<String> {
    let (project, number) = q.trim().split_once('-')?;
    let mut p = project.chars();
    let ok = p.next().is_some_and(|c| c.is_ascii_alphabetic())
        && p.all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !number.is_empty()
        && number.bytes().all(|b| b.is_ascii_digit());
    ok.then(|| q.trim().to_ascii_uppercase())
}

/// A person typed as `@<userid>` (`@me`: the signed-in user): the userid
/// (`me` for `@me`). One word, nothing after it.
pub fn jira_person(q: &str) -> Option<String> {
    let who = q.trim().strip_prefix('@')?;
    (!who.is_empty() && !who.contains(char::is_whitespace) && !who.starts_with('@'))
        .then(|| who.to_string())
}

/// Whether `who` (what `jira_person` gave) is the signed-in user.
pub fn is_me(who: &str) -> bool {
    who.eq_ignore_ascii_case("me")
}

/// A Jira address as Pluck keeps it: `https://` (or `http://`) and a
/// host, no `/` at the end; "" stays "" (Issei's is used). Err: why it
/// is refused, for Settings.
pub fn jira_address(a: &str) -> Result<String, String> {
    let a = a.trim().trim_end_matches('/');
    if a.is_empty() {
        return Ok(String::new());
    }
    let lower = a.to_ascii_lowercase();
    let Some(rest) = lower
        .strip_prefix("https://")
        .or(lower.strip_prefix("http://"))
    else {
        return Err("type the address with https:// (https://jira.work.example)".into());
    };
    let host = rest.split(['/', ':', '?', '#']).next().unwrap_or("");
    if host.is_empty() || a.contains(char::is_whitespace) || a.contains(['?', '#']) {
        return Err("type the address you open Jira at (https://jira.work.example)".into());
    }
    Ok(a.to_string())
}

/// `<jira>/browse/KEY`.
pub fn jira_issue_url(base: &str, key: &str) -> String {
    format!("{base}/browse/{key}")
}

/// The JQL of `who`'s issues: `assignee = currentUser()` for `@me`, else
/// `assignee = "<who>" ORDER BY updated DESC` (a `"` or `\` in it
/// escaped).
pub fn jira_jql(who: &str) -> String {
    if is_me(who) {
        return "assignee = currentUser()".into();
    }
    let quoted = who.replace('\\', "\\\\").replace('"', "\\\"");
    format!("assignee = \"{quoted}\" ORDER BY updated DESC")
}

/// `<jira>/issues/?jql=` and `who`'s JQL, percent-encoded.
pub fn jira_person_url(base: &str, who: &str) -> String {
    format!("{base}/issues/?jql={}", encode(&jira_jql(who)))
}

/// `issei settings get jira-url --json`'s `value` (Issei 3.1.0): the
/// address, None when it is "" or unreadable.
pub fn parse_jira_url(s: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(s).ok()?;
    let a = jira_address(v.get("value")?.as_str()?).ok()?;
    (!a.is_empty()).then_some(a)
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

/// What the running Ermine says it can do (3.23.0): `features` in
/// `ermine-cli --json version`, asked of Ermine's session (`private-tabs`,
/// `single-window`). A missing field is none.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Features(pub Vec<String>);

impl Features {
    /// `open [URL] --private` opens a private tab.
    pub fn private_tabs(&self) -> bool {
        self.0.iter().any(|f| f == PRIVATE_TABS)
    }
}

/// The features of `--json version`'s answer. Unreadable: none, so
/// nothing private is ever opened as a normal page.
pub fn parse_features(s: &str) -> Features {
    #[derive(Deserialize)]
    struct Version {
        #[serde(default)]
        features: Option<Vec<String>>,
    }
    match serde_json::from_str::<Version>(s) {
        Ok(v) => Features(v.features.unwrap_or_default()),
        Err(e) => {
            say!("ermine: couldn't read its version ({e}); no private tabs");
            Features::default()
        }
    }
}

/// What Ermine said it can do, kept for the run (shared by the source
/// and the worker's `Driver`). None until it answered.
type Known = Arc<Mutex<Option<Features>>>;

fn known(k: &Known) -> Option<Features> {
    k.lock().ok().and_then(|g| g.clone())
}

fn remember(k: &Known, f: Features) {
    say!(
        "ermine: features {}",
        if f.0.is_empty() {
            "none".to_string()
        } else {
            f.0.join(", ")
        }
    );
    if let Ok(mut g) = k.lock() {
        *g = Some(f);
    }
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

/// Whether bookmark `b` matches `low` (typed, lower case): its name, its
/// URL or its folder holds it. Bookmarks' search, and since 3.27.0 the
/// typed bookmarks at the top and in the main menu.
fn mark_hit(b: &Bookmark, low: &str) -> bool {
    [&b.title, &b.url, &b.folder]
        .iter()
        .any(|t| t.to_lowercase().contains(low))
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

/// Where a page opens: the key pressed on its row (3.23.0), the same on
/// every row that opens one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Where {
    /// Enter: a new tab.
    Tab,
    /// Shift+Enter: a new pane beside the page, in the current tab.
    Pane,
    /// Ctrl+Enter: private.
    Private,
}

impl Where {
    pub const ALL: [Where; 3] = [Where::Tab, Where::Pane, Where::Private];

    /// The key, spelled out.
    pub fn key(self) -> &'static str {
        match self {
            Where::Tab => "Enter",
            Where::Pane => "Shift+Enter",
            Where::Private => "Ctrl+Enter",
        }
    }
}

/// What Enter, Shift+Enter or Ctrl+Enter on a Browser row does, after
/// the panel hid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    /// A search's URL (Pluck built it).
    Search {
        url: String,
        to: Where,
    },
    /// Open: a typed address, as typed (Ermine reads `docs.rs/serde`).
    Open {
        text: String,
        to: Where,
    },
    NewTab,
    NewPane,
    /// Ctrl+Enter on New tab: a private tab (`open --private`) with an
    /// Ermine that has them, else its private window (`:open -p`).
    NewPrivate,
    FocusTab(i64),
    FocusPane(i64),
    /// A bookmark's URL.
    Bookmark {
        url: String,
        to: Where,
    },
    /// A Jira issue or a person's issues (3.26.0): the URL Pluck built.
    Jira {
        url: String,
        to: Where,
    },
    /// One of the extras' fixed commands.
    Extra(&'static str),
    /// Ermine is not running: start it.
    Start,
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
    /// What Ermine said it can do, shared with the source.
    features: Known,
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

    /// An open: `ermine-cli <verb> <url>`; not running, `ermine <url>`.
    fn open(&self, verb: &str, url: &str) -> Result<String, String> {
        match self.cli(&[verb, url]) {
            Called::Ok(_) => {
                self.raise();
                Ok("opened".into())
            }
            Called::Down => self.start_ermine(Some(url)),
            Called::Failed(e) => Err(e),
        }
    }

    /// A row that needs a running Ermine; not running, start it bare.
    fn live(&self, args: &[&str], raise: bool) -> Result<String, String> {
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
    }

    /// `url` where `to` says.
    fn open_at(&self, url: &str, to: Where) -> Result<String, String> {
        match to {
            Where::Tab => self.open("open", url),
            Where::Pane => self.open("pane-open", url),
            Where::Private => self.private(Some(url)),
        }
    }

    /// Whether Ermine opens private tabs: what it said (on entering
    /// Browser), else asked now, on this worker thread, and kept for the
    /// run. Err: the call's answer (not running, or why it failed).
    fn private_tabs(&self) -> Result<bool, Called> {
        if let Some(f) = known(&self.features) {
            return Ok(f.private_tabs());
        }
        match self.cli(&["--json", "version"]) {
            Called::Ok(out) => {
                let f = parse_features(&out);
                let p = f.private_tabs();
                remember(&self.features, f);
                Ok(p)
            }
            c => Err(c),
        }
    }

    /// Ctrl+Enter: `open [url] --private` (the URL its own argument) with
    /// an Ermine that has private tabs. Without: New tab (no `url`) is
    /// the fixed `:open -p`, a page is refused and nothing runs. Not
    /// running: Ermine starts bare, never on the page.
    fn private(&self, url: Option<&str>) -> Result<String, String> {
        match self.private_tabs() {
            Ok(true) => {
                let mut a = vec!["open"];
                a.extend(url);
                a.push("--private");
                match self.cli(&a) {
                    Called::Ok(_) => {
                        self.raise();
                        Ok("opened private".into())
                    }
                    Called::Down => self.start_ermine(None),
                    Called::Failed(e) => Err(e),
                }
            }
            Ok(false) if url.is_some() => Err(NEEDS_NEWER.into()),
            Ok(false) => self.live(&[":open", "-p"], true),
            Err(Called::Down) => self.start_ermine(None),
            Err(Called::Failed(e)) => Err(e),
            Err(Called::Ok(_)) => Err(String::new()),
        }
    }

    /// Run `op`: Ok with a line for the log, or why it failed.
    pub fn run(&self, op: &Op) -> Result<String, String> {
        let installed = self.cli.is_some();
        match op {
            Op::Search { url, to } | Op::Bookmark { url, to } | Op::Jira { url, to } => {
                if !installed {
                    return match to {
                        Where::Private => Err(PRIVATE_NO_ERMINE.into()),
                        _ => self.open_default(url),
                    };
                }
                self.open_at(url, *to)
            }
            Op::Open { text, to } => {
                let text = text.trim();
                if refused(text) {
                    return Err("type an address (not a :command or -option)".into());
                }
                if !looks_url(text) {
                    return Err("type an address; words go to the Search rows".into());
                }
                if !installed {
                    if *to == Where::Private {
                        return Err(PRIVATE_NO_ERMINE.into());
                    }
                    let url = if has_scheme(text) {
                        text.to_string()
                    } else if host_of(text).eq_ignore_ascii_case("localhost") {
                        format!("http://{text}")
                    } else {
                        format!("https://{text}")
                    };
                    return self.open_default(&url);
                }
                self.open_at(text, *to)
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
                        self.open("open", &page)
                    }
                    Called::Down => self.start_ermine(None),
                    Called::Failed(e) => Err(e),
                }
            }
            Op::NewPane => self.live(&["pane-open"], true),
            Op::NewPrivate => self.private(None),
            Op::FocusTab(id) => self.live(&["focus", &format!("id:{id}")], false),
            Op::FocusPane(id) => self.live(&["pane-focus", &id.to_string()], false),
            Op::Extra(cmd) => self.live(&[cmd], true),
            Op::Start => self.start_ermine(None),
            Op::Say(_) => Ok(String::new()),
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
    Features(Result<Features, Called>),
    /// Issei's `jira-url` (3.26.0): None, no default.
    JiraDefault(Option<String>),
}

/// A row of the top level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Top {
    NewTab,
    Tabs,
    Bookmarks,
    Extensions,
    NoErmine,
    Help,
}

/// The top level's rows (3.23.0: at most five) for what `find` found.
fn tops(found: Option<&Found>) -> Vec<Top> {
    let mut v = Vec::new();
    match found {
        Some(f) => {
            v.extend([Top::NewTab, Top::Tabs, Top::Bookmarks]);
            if f.extras {
                v.push(Top::Extensions);
            }
        }
        None => v.push(Top::NoErmine),
    }
    v.push(Top::Help);
    v
}

/// How many rows the top level has, from `detect` (no process): the
/// native show path sizes the panel with it. Safe from any thread.
pub fn top_len_on_show() -> usize {
    tops(detect().as_ref()).len()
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
    /// Whether `probe` was asked since the panel showed (3.27.0: the
    /// main menu asks it once per show, for the typed bookmarks).
    probed: bool,
    tabs: Load<Vec<Tab>>,
    bookmarks: Load<Vec<Bookmark>>,
    extras_on: Load<bool>,
    /// What Ermine can do (`--json version`), once per run.
    features: Known,
    /// The read of `features` this source started; a failed one is tried
    /// again on the next entry.
    asked: Load<()>,
    /// Config `browser_jira` (3.26.0): "" means Issei's `jira-url`.
    jira: String,
    /// `issei`, which says its `jira-url` (None: not installed).
    issei: Option<Arc<dyn Runner>>,
    /// Issei's `jira-url`, read once per run off the UI thread: Ready(None)
    /// when it has none (empty, exit 1, no answer).
    jira_default: Load<Option<String>>,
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
        let mut b = BrowserSource::with(found, cli, Arc::new(Spawn), Arc::new(listening));
        b.issei = super::issei::detect().map(|p| Arc::new(super::cli::Bin(p)) as Arc<dyn Runner>);
        b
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
            probed: false,
            tabs: Load::Idle,
            bookmarks: Load::Idle,
            extras_on: Load::Idle,
            features: Arc::new(Mutex::new(None)),
            asked: Load::Idle,
            jira: String::new(),
            issei: None,
            jira_default: Load::Idle,
            status: Vec::new(),
            tx,
            rx,
        }
    }

    /// The panel showed (3.27.0): the bookmarks are listed again, once
    /// for this show (by Browser's top or the main menu, whichever shows
    /// first, `ask_marks`), and whether Ermine listens is asked again.
    pub fn on_show(&mut self) {
        self.receive();
        self.bookmarks = Load::Idle;
        self.probed = false;
    }

    /// Config `browser_engines` changed.
    pub fn set_engines(&mut self, e: &[Engine]) {
        self.engines = e.to_vec();
    }

    /// Config `browser_jira` changed ("": Issei's `jira-url`).
    pub fn set_jira(&mut self, a: &str) {
        self.jira = jira_address(a).unwrap_or_default();
    }

    /// The `issei` that says its `jira-url` (a fake in tests).
    #[cfg(test)]
    pub fn set_issei(&mut self, r: Option<Arc<dyn Runner>>) {
        self.issei = r;
    }

    /// The Jira address the Jira rows open at: config's, else Issei's
    /// once it said; None, no Jira rows.
    pub fn jira_base(&self) -> Option<&str> {
        if !self.jira.is_empty() {
            return Some(&self.jira);
        }
        match &self.jira_default {
            Load::Ready(Some(a)) => Some(a),
            _ => None,
        }
    }

    /// The Jira rows for `q` (3.26.0), first in the top level: `Open KEY
    /// in Jira` for a key, `Jira: assigned to <who>` for `@who`.
    fn jira_rows(&self, q: &str) -> Vec<Row> {
        if self.jira_base().is_none() {
            return Vec::new();
        }
        let hint = self.open_hint();
        if let Some(key) = jira_key(q) {
            return vec![self.node(&format!("Open {key} in Jira"), hint, JIRA_ID, None)];
        }
        if let Some(who) = jira_person(q) {
            return vec![self.node(&format!("Jira: assigned to {who}"), hint, JIRA_ID | 1, None)];
        }
        Vec::new()
    }

    /// A Jira row's URL, from its text.
    fn jira_url(&self, id: u64, text: &str) -> Option<String> {
        let base = self.jira_base()?;
        if id & 1 == 0 {
            let key = text.strip_prefix("Open ")?.strip_suffix(" in Jira")?;
            Some(jira_issue_url(base, &jira_key(key)?))
        } else {
            let who = text.strip_prefix("Jira: assigned to ")?;
            Some(jira_person_url(base, who))
        }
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
            features: self.features.clone(),
        }
    }

    fn down(&self) -> bool {
        self.running == Some(false)
    }

    fn top(&self) -> Vec<Top> {
        tops(self.found.as_ref())
    }

    /// The search field's hint at the top (3.23.0): what typing does.
    pub fn search_hint(&self) -> String {
        let names: Vec<&str> = self.engines.iter().map(|e| e.name.as_str()).collect();
        if names.is_empty() {
            "type a URL".into()
        } else {
            format!("type to search {}, or a URL", names.join(" / "))
        }
    }

    /// The hint of a row that opens a page.
    fn open_hint(&self) -> &'static str {
        if self.installed() {
            OPEN_KEYS
        } else {
            DEFAULT_BROWSER
        }
    }

    /// A search row for engine `i` and the typed `q` (also the root's).
    pub fn engine_row(&self, i: usize, q: &str) -> Option<Row> {
        let e = self.engines.get(i)?;
        Some(Row::Node {
            source: SourceId::Browser,
            text: format!("Search {}: {}", e.name, q.trim()),
            hint: self.open_hint().into(),
            tag: String::new(),
            id: ENGINE_ID | i as u64,
            child: None,
            dim: false,
        })
    }

    /// The root's search rows (decision 4c): one per engine for a query of
    /// 2 characters or more, after every other match; then (3.27.0) the
    /// bookmarks it matches, `ROOT_MARKS` at most, tagged `bookmark`.
    pub fn root_rows(&self, q: &str) -> Vec<Row> {
        let q = q.trim();
        if q.chars().count() < 2 {
            return Vec::new();
        }
        let mut out: Vec<Row> = (0..self.engines.len())
            .filter_map(|i| self.engine_row(i, q))
            .collect();
        out.extend(
            self.marks_for(q)
                .into_iter()
                .take(ROOT_MARKS)
                .map(|(i, b)| self.mark_row(i, b, MARK_TAG.into())),
        );
        out
    }

    /// The bookmarks typed text matches (3.27.0), from the list read for
    /// this show: none while it is not in (loading, failed, never asked)
    /// or Ermine is not running.
    fn marks_for(&self, q: &str) -> Vec<(usize, &Bookmark)> {
        let low = q.trim().to_lowercase();
        match &self.bookmarks {
            Load::Ready(m) if !low.is_empty() && self.running == Some(true) => m
                .iter()
                .enumerate()
                .filter(|(_, b)| mark_hit(b, &low))
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Bookmark `i`'s row: `title · host`, `tag` dim at the right. The
    /// same at Bookmarks, the top and the main menu (3.27.0).
    fn mark_row(&self, i: usize, b: &Bookmark, tag: String) -> Row {
        Row::Node {
            source: SourceId::Browser,
            text: place(&None, &b.title, &b.url),
            hint: String::new(),
            tag,
            id: MARK_ID | i as u64,
            child: None,
            dim: false,
        }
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
        let group = |text: &str, hint: &str| {
            if down {
                self.node(text, NOT_RUNNING, id, None)
            } else {
                self.node(text, hint, id, Some(i))
            }
        };
        match t {
            Top::NewTab => self.node(
                "New tab",
                if down { NOT_RUNNING } else { OPEN_KEYS },
                id,
                None,
            ),
            Top::Tabs => group("Tabs", "every tab and pane; Enter goes to it"),
            Top::Bookmarks => group("Bookmarks", "Ermine's bookmarks, by folder"),
            Top::Extensions => group("Extensions", "Ermine's extras: :jump, :prs, :term"),
            Top::NoErmine => self.info(NOT_INSTALLED),
            Top::Help => self.node(
                "Help",
                "the keys; setting up Confluence search",
                HELP_ID,
                None,
            ),
        }
    }

    /// The top level for `q`: with text typed, `Open: <q>` first for an
    /// address, a search row per engine, then the rows it matches.
    fn top_rows(&self, q: &str) -> Vec<Row> {
        let mut out = Vec::new();
        let q = q.trim();
        if !q.is_empty() {
            // 3.26.0: a Jira key or `@person` first.
            out.extend(self.jira_rows(q));
            if looks_url(q) {
                out.push(self.node(&format!("Open: {q}"), self.open_hint(), OPEN_ID, None));
            }
            // 3.27.0: the bookmarks it matches, their folder the tag, then
            // how many more Bookmarks has for it.
            let marks = self.marks_for(q);
            for &(i, b) in marks.iter().take(TOP_MARKS) {
                out.push(self.mark_row(i, b, b.folder.clone()));
            }
            if marks.len() > TOP_MARKS {
                let more = format!("{} more in Bookmarks", marks.len() - TOP_MARKS);
                out.push(Row::Node {
                    source: SourceId::Browser,
                    text: more.clone(),
                    hint: more,
                    tag: String::new(),
                    id: MORE_ID,
                    child: None,
                    dim: true,
                });
            }
            for i in 0..self.engines.len() {
                out.extend(self.engine_row(i, q));
            }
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
        // Typed text: every bookmark it matches, its folder as the tag.
        if !low.is_empty() {
            for (i, b) in marks.iter().enumerate() {
                if mark_hit(b, &low) {
                    out.push(self.mark_row(i, b, b.folder.clone()));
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
                out.push(self.mark_row(i, b, String::new()));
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
                Done::JiraDefault(a) => {
                    say!(
                        "browser: Issei's jira-url {}",
                        if a.is_some() { "read" } else { "unset" }
                    );
                    self.jira_default = Load::Ready(a);
                }
                Done::Features(r) => {
                    self.note_running(&r);
                    self.asked = match r {
                        Ok(f) => {
                            remember(&self.features, f);
                            Load::Ready(())
                        }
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

    /// Why Ctrl+Enter on a page runs nothing, said before any process: no
    /// Ermine, Ermine not running, or an Ermine that said it has no
    /// private tabs. None: it goes to the worker.
    fn private_refused(&self) -> Option<&'static str> {
        if !self.installed() {
            return Some(PRIVATE_NO_ERMINE);
        }
        if self.down() {
            return Some(PRIVATE_DOWN);
        }
        match known(&self.features) {
            Some(f) if !f.private_tabs() => Some(NEEDS_NEWER),
            _ => None,
        }
    }

    /// A page's op, `to` where the key says (Ctrl+Enter refused first
    /// when it can be told without a process).
    fn page(&self, to: Where, op: Op) -> Op {
        match self.private_refused() {
            Some(why) if to == Where::Private => Op::Say(why.into()),
            _ => op,
        }
    }

    /// Whether `id` is a row that opens a page.
    fn opens(&self, id: u64) -> bool {
        id & (ENGINE_ID | MARK_ID | JIRA_ID) != 0
            || id == OPEN_ID
            || (id & TOP_ID != 0
                && !self.down()
                && self.top_at((id & !KINDS) as usize) == Some(Top::NewTab))
    }

    /// Enter, Shift+Enter or Ctrl+Enter (`to`) on `row`: what to run.
    pub fn op(&self, row: &Row, to: Where) -> Option<Op> {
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
                Some(url) => self.page(to, Op::Search { url, to }),
                None => Op::Say(format!("type what to search {} for", e.name)),
            });
        }
        if id & JIRA_ID != 0 {
            let url = self.jira_url(id, text)?;
            return Some(self.page(to, Op::Jira { url, to }));
        }
        if id == OPEN_ID {
            let t = text.strip_prefix("Open: ")?;
            return Some(self.page(
                to,
                Op::Open {
                    text: t.to_string(),
                    to,
                },
            ));
        }
        // Tabs and Extensions: Enter only.
        let enter_only = |what: &str, op: Op| match to {
            Where::Tab => op,
            _ => Op::Say(format!("{} does nothing here: Enter {what}", to.key())),
        };
        if id & TAB_ID != 0 {
            return Some(enter_only("goes to it", Op::FocusTab(low as i64)));
        }
        if id & PANE_ID != 0 {
            return Some(enter_only("goes to it", Op::FocusPane(low as i64)));
        }
        if id & MARK_ID != 0 {
            let Load::Ready(m) = &self.bookmarks else {
                return None;
            };
            let url = m.get(low as usize)?.url.clone();
            return Some(self.page(to, Op::Bookmark { url, to }));
        }
        if id & EXTRA_ID != 0 {
            let e = EXTRAS.get(low as usize)?;
            return Some(enter_only("runs it", Op::Extra(e.2)));
        }
        if id & TOP_ID != 0 && id != HELP_ID {
            let down = self.down();
            return Some(match self.top_at(low as usize)? {
                _ if down => Op::Start,
                Top::NewTab => match to {
                    Where::Tab => Op::NewTab,
                    Where::Pane => Op::NewPane,
                    Where::Private => Op::NewPrivate,
                },
                Top::Tabs | Top::Bookmarks | Top::Extensions | Top::NoErmine | Top::Help => {
                    return None;
                }
            });
        }
        None
    }

    /// The footer's keys for `row`: the three on a row that opens a page.
    pub fn keys(&self, row: Option<&Row>) -> Vec<String> {
        match row {
            Some(Row::Node {
                id, child: None, ..
            }) if self.opens(*id) => {
                if self.installed() {
                    Where::ALL
                        .iter()
                        .zip(["new tab", "new pane", "private"])
                        .map(|(w, what)| format!("{} {what}", w.key()))
                        .collect()
                } else {
                    vec!["Enter open in the default browser".into()]
                }
            }
            Some(Row::Node {
                id, child: None, ..
            }) if *id & (TAB_ID | PANE_ID) != 0 => {
                vec!["Enter go to it".into()]
            }
            Some(Row::Node {
                id, child: None, ..
            }) if *id & EXTRA_ID != 0 => vec!["Enter run it".into()],
            Some(Row::Node { child: Some(_), .. }) | Some(Row::Node { id: MORE_ID, .. }) => {
                vec!["Enter open".into()]
            }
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
            // 3.27.0: `N more in Bookmarks`: Bookmarks, searched for the
            // same text.
            Row::Node {
                source: SourceId::Browser,
                id: MORE_ID,
                ..
            } => self
                .top()
                .iter()
                .position(|t| *t == Top::Bookmarks)
                .map_or(Action::Nothing, Action::DescendSearching),
            _ => self
                .op(row, Where::Tab)
                .map_or(Action::Nothing, Action::Browser),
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
    /// asked (a connect to its socket: no process). A read of the features
    /// that failed is tried again; one that answered is kept for the run.
    /// 3.27.0: the bookmarks are kept for the show (`on_show` drops them):
    /// what the main menu read is what Bookmarks lists.
    fn on_open(&mut self) {
        self.receive();
        self.tabs = Load::Idle;
        self.extras_on = Load::Idle;
        if matches!(self.asked, Load::Failed(_)) {
            self.asked = Load::Idle;
        }
        if self.installed() {
            self.running = Some((self.probe)());
            self.probed = true;
        }
    }

    /// One call per level when it is first shown, never per keystroke.
    /// The top (3.23.0): what the running Ermine can do, once per run
    /// (`--json version`), so Ctrl+Enter is told without a process.
    fn visit(&mut self, path: &[usize], _query: &str, wake: &Waker) {
        self.receive();
        let Some(&first) = path.first() else {
            self.ask_jira(wake);
            // 3.27.0: the bookmarks typed text lists, once per show.
            if self.bookmarks == Load::Idle && self.running == Some(true) {
                self.ask_marks(wake);
            }
            if self.asked == Load::Idle
                && self.running == Some(true)
                && known(&self.features).is_none()
            {
                self.asked = Load::Loading;
                self.spawn(wake, args(&["--json", "version"]), |c| {
                    Done::Features(match c {
                        Called::Ok(out) => Ok(parse_features(&out)),
                        e => Err(e),
                    })
                });
            }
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
            Some(Top::Bookmarks) if self.bookmarks == Load::Idle => self.ask_marks(wake),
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

    /// 3.27.0: the main menu's search lists bookmarks too. Once per show,
    /// whether Ermine listens (a connect, no process); running, its
    /// bookmarks, once (`ask_marks`). Never per keystroke.
    fn visit_root(&mut self, _query: &str, wake: &Waker) {
        self.receive();
        if !self.probed && self.installed() {
            self.running = Some((self.probe)());
            self.probed = true;
        }
        if self.bookmarks == Load::Idle && self.running == Some(true) {
            self.ask_marks(wake);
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

impl BrowserSource {
    /// `ermine-cli --json bookmarks` on a thread: Bookmarks' list, and
    /// (3.27.0) the typed bookmarks'. Without `ermine-cli` nothing runs and
    /// none are listed.
    fn ask_marks(&mut self, wake: &Waker) {
        if self.cli.is_none() {
            return;
        }
        self.bookmarks = Load::Loading;
        self.spawn(wake, args(&["--json", "bookmarks"]), |c| {
            Done::Bookmarks(match c {
                Called::Ok(out) => parse_bookmarks(&out).map_err(Called::Failed),
                e => Err(e),
            })
        });
    }

    /// Issei's `jira-url`, once per run on a thread (3.26.0): only when
    /// config has no Jira address. Never per keypress.
    fn ask_jira(&mut self, wake: &Waker) {
        if !self.jira.is_empty() || self.jira_default != Load::Idle {
            return;
        }
        let Some(r) = self.issei.clone() else {
            self.jira_default = Load::Ready(None);
            return;
        };
        self.jira_default = Load::Loading;
        let tx = self.tx.clone();
        let wake = wake.clone();
        std::thread::spawn(move || {
            let a = args(&["settings", "get", "jira-url", "--json"]);
            let t = Instant::now();
            let (code, out) = r.run(&a, JIRA_TIMEOUT, None);
            say!(
                "issei: settings get jira-url exit {} in {} ms",
                code.map_or("-".to_string(), |c| c.to_string()),
                t.elapsed().as_millis()
            );
            let got = out.ok().and_then(|o| parse_jira_url(&o.text));
            let _ = tx.send(Done::JiraDefault(got));
            wake();
        });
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
    /// `--json version` with `features`, and a tab with `private`: the
    /// spec asked of Ermine's session (3.23.0), not a live read.
    const VERSION_FEATURES: &str = include_str!("testdata/ermine-spec-version-features.json");
    const TABS_PRIVATE: &str = include_str!("testdata/ermine-spec-tabs-private.json");
    /// An Ermine from before `features`: the documented fields of
    /// `version` (Ermine's docs/RPC.md), not a live read.
    const VERSION_OLD: &str = r#"{"ermine":"2.0.3","chromium":"156.0.8078.80","cef":"156.0.0","protocol":1,"socket":"/tmp/ermine-501/0000000000000000.sock","store":{"state":"open","error":null}}"#;

    /// A fake `ermine-cli`: answers from the fixtures, or as a missing
    /// socket does (exit 2); every call recorded.
    pub struct FakeCli {
        pub calls: Mutex<Vec<Vec<String>>>,
        pub down: AtomicBool,
        pub extras: bool,
        /// `--json version` names `private-tabs` (3.23.0's spec).
        pub private_tabs: AtomicBool,
        /// `--json bookmarks`' answer (3.27.0): Ok the JSON (the fixture
        /// by default), Err exit 1 with this line.
        pub bookmarks: Mutex<Result<String, String>>,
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
                ["--json", "bookmarks"] => match self.bookmarks.lock().unwrap().clone() {
                    Ok(t) => t,
                    Err(e) => return (Some(1), Err(Failure::Exit(e))),
                },
                ["--json", "get", "extras.enabled"] => {
                    format!(r#"{{"name":"extras.enabled","value":{}}}"#, self.extras)
                }
                ["--json", "get", "url.default_page"] => {
                    r#"{"name":"url.default_page","value":"ermine://start"}"#.to_string()
                }
                ["--json", "version"] => {
                    if self.private_tabs.load(std::sync::atomic::Ordering::Relaxed) {
                        VERSION_FEATURES.to_string()
                    } else {
                        VERSION_OLD.to_string()
                    }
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
            private_tabs: AtomicBool::new(false),
            bookmarks: Mutex::new(Ok(BOOKMARKS.to_string())),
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
        let tab = b.op(&rows[0], Where::Tab).unwrap();
        let pane = b.op(&rows[0], Where::Pane).unwrap();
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
        // Every key on every row, with and without private tabs.
        for private_tabs in [false, true] {
            cli.private_tabs
                .store(private_tabs, std::sync::atomic::Ordering::Relaxed);
            *b.features.lock().unwrap() = None;
            for row in [b.rows_at(&[], 0, typed), b.rows_at(&[], 0, "")].concat() {
                for to in Where::ALL {
                    if let Some(op) = b.op(&row, to) {
                        let _ = d.run(&op);
                    }
                }
            }
        }
        // Every row of every level, every key.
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
                for to in Where::ALL {
                    if let Some(op) = b.op(&row, to) {
                        let _ = d.run(&op);
                    }
                }
            }
        }
        let calls = cli.calls.lock().unwrap().clone();
        let allowed = [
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
        // in a search, in a new tab, a pane and a private tab.
        for verb in [&["open"][..], &["pane-open"], &["open", "--private"]] {
            assert!(
                calls.iter().any(|c| c[0] == verb[0]
                    && c[1].contains("%3Aopen%20-w")
                    && c[2..] == verb[1..]),
                "{verb:?} in {calls:?}"
            );
        }
        assert!(calls.iter().any(|c| c == &[":open", "-p"]));
        assert!(calls.iter().any(|c| c == &[":jump"]));
        // Text that reads as a command is no address: no Open row, and
        // Open refuses it if asked.
        assert!(
            !texts(&b.rows_at(&[], 0, typed))
                .iter()
                .any(|t| t.starts_with("Open: ")),
        );
        for text in [":open -w", "-x.example", ":jump"] {
            let op = Op::Open {
                text: text.into(),
                to: Where::Tab,
            };
            assert!(d.run(&op).unwrap_err().contains(":command"), "{text}");
        }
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
        assert_eq!(b.op(&rows[0], Where::Tab), Some(Op::FocusTab(3)));
        assert_eq!(b.op(&rows[3], Where::Tab), Some(Op::FocusPane(9)));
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
        let op = b.op(&wiki[0], Where::Tab).unwrap();
        assert_eq!(
            op,
            Op::Bookmark {
                url: "https://wiki.work.example/display/TEAM".into(),
                to: Where::Tab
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
        let url = "https://wiki.work.example/dosearchsite.action?queryString=Ab%20Cd";
        for to in Where::ALL {
            assert_eq!(
                b.op(&rows[1], to),
                Some(Op::Search {
                    url: url.into(),
                    to
                }),
                "{to:?}: Ermine's features not read yet, the worker asks"
            );
        }
        // A root row has the three keys too.
        assert_eq!(
            b.keys(Some(&rows[0])),
            [
                "Enter new tab",
                "Shift+Enter new pane",
                "Ctrl+Enter private"
            ]
        );
        // Set up or not, Confluence has no row of its own: Help says how.
        for engines in [vec![Engine::google()], b.engines.clone()] {
            b.set_engines(&engines);
            assert!(
                !texts(&b.rows_at(&[], 0, ""))
                    .iter()
                    .any(|t| t.contains("Confluence"))
            );
        }
        assert!(HELP.contains("Settings › Browser"));
    }

    /// `rows` as (text, hint).
    fn hints(rows: &[Row]) -> Vec<(String, String)> {
        rows.iter()
            .map(|r| match r {
                Row::Node { text, hint, .. } => (text.clone(), hint.clone()),
                _ => Default::default(),
            })
            .collect()
    }

    fn row(b: &BrowserSource, path: &[usize], q: &str, t: &str) -> Row {
        b.rows_at(path, 0, q)
            .into_iter()
            .find(|r| matches!(r, Row::Node { text, .. } if text == t))
            .unwrap_or_else(|| panic!("no {t} row for {q:?}"))
    }

    #[test]
    fn the_blank_top_is_five_rows_at_most() {
        let (mut b, _, _) = fake(false);
        b.set_engines(&with_confluence(
            &[Engine::google()],
            "https://wiki.work.example/dosearchsite.action?queryString={}",
        ));
        b.on_open();
        let rows = b.rows_at(&[], 0, "");
        assert_eq!(
            hints(&rows),
            [
                ("New tab".to_string(), OPEN_KEYS.to_string()),
                ("Tabs".into(), "every tab and pane; Enter goes to it".into()),
                ("Bookmarks".into(), "Ermine's bookmarks, by folder".into()),
                (
                    "Extensions".into(),
                    "Ermine's extras: :jump, :prs, :term".into()
                ),
                (
                    "Help".into(),
                    "the keys; setting up Confluence search".into()
                ),
            ]
        );
        assert_eq!(rows.len(), tops(Some(&found())).len());
        assert_eq!(
            b.search_hint(),
            "type to search Google / Confluence, or a URL"
        );
        b.set_engines(&[Engine::google()]);
        assert_eq!(b.search_hint(), "type to search Google, or a URL");
        // Without Ermine's extras: four.
        let no_extras = Found {
            extras: false,
            ..found()
        };
        assert_eq!(tops(Some(&no_extras)).len(), 4);
        let b = BrowserSource::with(
            Some(no_extras),
            None,
            Arc::new(FakeStart::default()),
            Arc::new(|| true),
        );
        assert_eq!(
            texts(&b.rows_at(&[], 0, "")),
            ["New tab", "Tabs", "Bookmarks", "Help"]
        );
        // Every gone row stays gone.
        let (b, _, _) = fake(false);
        let all = texts(&b.rows_at(&[], 0, ""));
        for gone in [
            "Search Google…",
            "Search Confluence…",
            "Set up Confluence search",
            "Open URL or search…",
            "New pane",
            "New window",
            "Private window",
        ] {
            assert!(!all.contains(&gone.to_string()), "{gone} in {all:?}");
        }
    }

    #[test]
    fn typed_words_go_to_the_engines_and_an_address_is_opened_first() {
        let (mut b, _, _) = fake(false);
        b.set_engines(&with_confluence(
            &[Engine::google()],
            "https://wiki.work.example/dosearchsite.action?queryString={}",
        ));
        assert_eq!(
            texts(&b.rows_at(&[], 0, "rust lifetimes")),
            [
                "Search Google: rust lifetimes",
                "Search Confluence: rust lifetimes"
            ]
        );
        // The rows it matches come after.
        assert_eq!(
            texts(&b.rows_at(&[], 0, "tab")),
            [
                "Search Google: tab",
                "Search Confluence: tab",
                "New tab",
                "Tabs"
            ]
        );
        for url in [
            "docs.rs/serde",
            "https://x.example/a b",
            "ermine://start",
            "localhost",
            "localhost:3000/api",
            "devbox:8080",
            "user@wiki.work.example/x",
        ] {
            assert_eq!(
                texts(&b.rows_at(&[], 0, url)),
                [
                    format!("Open: {url}"),
                    format!("Search Google: {url}"),
                    format!("Search Confluence: {url}"),
                ],
                "{url}"
            );
        }
        for words in [
            "rust lifetimes",
            "what is docs.rs",
            "serde",
            "e.g.",
            "foo:bar",
            ":open -w",
            "-x.example",
            ".hidden",
            "a.b c",
        ] {
            assert!(!looks_url(words), "{words}");
            assert!(
                !texts(&b.rows_at(&[], 0, words))
                    .iter()
                    .any(|t| t.starts_with("Open: ")),
                "{words}"
            );
        }
        // Words are searched by Pluck's engine, never Ermine's default.
        let op = b
            .op(
                &row(&b, &[], "rust lifetimes", "Search Google: rust lifetimes"),
                Where::Tab,
            )
            .unwrap();
        assert_eq!(
            op,
            Op::Search {
                url: "https://www.google.com/search?q=rust%20lifetimes".into(),
                to: Where::Tab
            }
        );
    }

    /// Every key on `row`, each run on a fresh fake: the argv each ran.
    fn argv_per_key(q: &str, text: &str, private_tabs: bool) -> Vec<Vec<Vec<String>>> {
        Where::ALL
            .iter()
            .map(|&to| {
                let (mut b, cli, start) = fake(false);
                cli.private_tabs
                    .store(private_tabs, std::sync::atomic::Ordering::Relaxed);
                b.on_open();
                let path = if text.contains(" · ") {
                    let marks = position(&b, "Bookmarks");
                    settle(&mut b, &[marks]);
                    vec![marks, 1, 0]
                } else {
                    vec![]
                };
                let op = b.op(&row(&b, &path, q, text), to).unwrap();
                cli.calls.lock().unwrap().clear();
                b.driver().run(&op).unwrap();
                assert!(start.started.lock().unwrap().is_empty());
                cli.calls.lock().unwrap().clone()
            })
            .collect()
    }

    fn argv(v: &[&[&str]]) -> Vec<Vec<String>> {
        v.iter()
            .map(|c| c.iter().map(|a| a.to_string()).collect())
            .collect()
    }

    #[test]
    fn each_key_on_each_opening_row_runs_its_argv_the_url_one_argument() {
        let raise: &[&str] = &["call", "window.raise"];
        let version: &[&str] = &["--json", "version"];
        // New tab: the default page; a pane; a private tab.
        assert_eq!(
            argv_per_key("", "New tab", true),
            [
                argv(&[
                    &["--json", "get", "url.default_page"],
                    &["open", "ermine://start"],
                    raise
                ]),
                argv(&[&["pane-open"], raise]),
                argv(&[version, &["open", "--private"], raise]),
            ]
        );
        // A search, Open and a bookmark: the URL its own argument.
        let g = "https://www.google.com/search?q=a%20b%3B%3B%20c";
        let team = "https://wiki.work.example/display/TEAM";
        for (q, text, url) in [
            ("a b;; c", "Search Google: a b;; c", g),
            ("docs.rs/serde", "Open: docs.rs/serde", "docs.rs/serde"),
            ("", "Team space · wiki.work.example", team),
        ] {
            assert_eq!(
                argv_per_key(q, text, true),
                [
                    argv(&[&["open", url], raise]),
                    argv(&[&["pane-open", url], raise]),
                    argv(&[version, &["open", url, "--private"], raise]),
                ],
                "{text}"
            );
        }
    }

    #[test]
    fn ctrl_enter_without_private_tabs_runs_nothing_on_a_page() {
        // Ermine said it has no private tabs (on entering Browser): a
        // page's Ctrl+Enter is a footer line, and no process runs.
        let (mut b, cli, start) = fake(false);
        b.on_open();
        let wake: Waker = Arc::new(|| {});
        let t = Instant::now();
        while known(&b.features).is_none() && t.elapsed() < Duration::from_secs(2) {
            b.visit(&[], "", &wake);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(known(&b.features), Some(Features::default()));
        cli.calls.lock().unwrap().clear();
        let marks = position(&b, "Bookmarks");
        settle(&mut b, &[marks]);
        cli.calls.lock().unwrap().clear();
        let pages = [
            row(&b, &[], "rust", "Search Google: rust"),
            row(&b, &[], "docs.rs", "Open: docs.rs"),
            row(&b, &[marks, 1, 0], "", "Team space · wiki.work.example"),
        ];
        for r in &pages {
            let op = b.op(r, Where::Private).unwrap();
            assert_eq!(op, Op::Say(NEEDS_NEWER.into()));
            b.driver().run(&op).unwrap();
        }
        assert!(cli.calls.lock().unwrap().is_empty(), "no process");
        // New tab: Ermine's private window, the fixed :open -p.
        let op = b.op(&row(&b, &[], "", "New tab"), Where::Private).unwrap();
        assert_eq!(op, Op::NewPrivate);
        b.driver().run(&op).unwrap();
        assert_eq!(
            cli.calls.lock().unwrap().clone(),
            argv(&[&[":open", "-p"], &["call", "window.raise"]])
        );
        // Not read yet (a root row before Browser was entered): the
        // worker asks once, then refuses the page without opening it.
        let (b, cli, start2) = fake(false);
        let r = &b.root_rows("rust")[0];
        let op = b.op(r, Where::Private).unwrap();
        assert_eq!(
            b.driver().run(&op).unwrap_err(),
            NEEDS_NEWER,
            "never opened as a normal page"
        );
        assert_eq!(
            cli.calls.lock().unwrap().clone(),
            argv(&[&["--json", "version"]])
        );
        // Kept for the run: the next one asks nothing.
        assert_eq!(b.op(r, Where::Private), Some(Op::Say(NEEDS_NEWER.into())));
        let _ = b.driver().run(&op);
        assert_eq!(cli.calls.lock().unwrap().len(), 1);
        assert!(start.started.lock().unwrap().is_empty());
        assert!(start2.started.lock().unwrap().is_empty());
    }

    #[test]
    fn ctrl_enter_with_private_tabs_opens_a_private_tab() {
        let (mut b, cli, _) = fake(false);
        cli.private_tabs
            .store(true, std::sync::atomic::Ordering::Relaxed);
        b.on_open();
        settle_top(&mut b);
        assert!(known(&b.features).unwrap().private_tabs());
        let feats = parse_features(VERSION_FEATURES);
        assert_eq!(feats.0, ["private-tabs", "single-window"]);
        assert_eq!(
            parse_features(VERSION_OLD),
            Features::default(),
            "missing: none"
        );
        assert_eq!(parse_features("not json"), Features::default());
        cli.calls.lock().unwrap().clear();
        let r = row(&b, &[], "rust", "Search Google: rust");
        let op = b.op(&r, Where::Private).unwrap();
        b.driver().run(&op).unwrap();
        assert_eq!(
            cli.calls.lock().unwrap()[0],
            ["open", "https://www.google.com/search?q=rust", "--private"]
        );
        // The footer has the three keys on every row that opens a page,
        // Enter alone elsewhere.
        let open3 = [
            "Enter new tab",
            "Shift+Enter new pane",
            "Ctrl+Enter private",
        ];
        for (q, t) in [
            ("", "New tab"),
            ("rust", "Search Google: rust"),
            ("x.example", "Open: x.example"),
        ] {
            assert_eq!(b.keys(Some(&row(&b, &[], q, t))), open3, "{t}");
        }
        assert_eq!(b.keys(Some(&row(&b, &[], "", "Tabs"))), ["Enter open"]);
        assert_eq!(b.keys(Some(&row(&b, &[], "", "Help"))), ["Enter"]);
    }

    /// Visit the top until the features are read.
    fn settle_top(b: &mut BrowserSource) {
        let wake: Waker = Arc::new(|| {});
        let t = Instant::now();
        while known(&b.features).is_none() && t.elapsed() < Duration::from_secs(2) {
            b.visit(&[], "", &wake);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn tabs_and_extensions_take_enter_only_and_a_private_tab_says_so() {
        let (mut b, cli, _) = fake(false);
        b.on_open();
        let tabs = position(&b, "Tabs");
        b.tabs = Load::Ready(parse_tabs(TABS_PRIVATE).unwrap());
        let rows = b.rows_at(&[tabs], 0, "");
        let tags: Vec<String> = rows
            .iter()
            .map(|r| match r {
                Row::Node { tag, .. } => tag.clone(),
                _ => String::new(),
            })
            .collect();
        assert_eq!(
            texts(&rows),
            ["Example Docs · docs.example.com", "Bank · bank.example.com"]
        );
        assert_eq!(tags, ["current", "private"]);
        assert_eq!(b.op(&rows[1], Where::Tab), Some(Op::FocusTab(11)));
        for to in [Where::Pane, Where::Private] {
            let Some(Op::Say(said)) = b.op(&rows[1], to) else {
                panic!("{to:?}");
            };
            assert_eq!(
                said,
                format!("{} does nothing here: Enter goes to it", to.key())
            );
        }
        assert_eq!(b.keys(Some(&rows[1])), ["Enter go to it"]);
        let extras = position(&b, "Extensions");
        settle(&mut b, &[extras]);
        let jump = &b.rows_at(&[extras], 0, "")[0];
        assert_eq!(b.op(jump, Where::Tab), Some(Op::Extra(":jump")));
        assert!(
            matches!(b.op(jump, Where::Private), Some(Op::Say(s)) if s.contains("Enter runs it"))
        );
        assert_eq!(b.keys(Some(jump)), ["Enter run it"]);
        // Saying so ran nothing.
        assert!(
            !cli.calls
                .lock()
                .unwrap()
                .iter()
                .any(|c| c[0] == "focus" || c[0] == ":jump")
        );
    }

    #[test]
    fn no_process_per_keypress_or_query_change() {
        let (mut b, cli, _) = fake(false);
        cli.private_tabs
            .store(true, std::sync::atomic::Ordering::Relaxed);
        b.set_engines(&with_confluence(
            &[Engine::google()],
            "https://wiki.work.example/dosearchsite.action?queryString={}",
        ));
        b.on_open();
        settle_top(&mut b);
        let wake: Waker = Arc::new(|| {});
        let mut q = String::new();
        for c in "docs.rs/serde lifetimes".chars() {
            q.push(c);
            b.visit(&[], &q, &wake);
            for r in b.rows_at(&[], 0, &q) {
                let _ = b.keys(Some(&r));
                for to in Where::ALL {
                    let _ = b.op(&r, to);
                }
            }
            let _ = b.root_rows(&q);
        }
        // Entering again keeps what Ermine said, and (3.27.0) the
        // bookmarks read for this show.
        b.on_open();
        settle_top(&mut b);
        b.visit(&[], "", &wake);
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(
            sorted(&cli),
            argv(&[&["--json", "bookmarks"], &["--json", "version"]]),
            "the features once, the bookmarks once, nothing per key"
        );
    }

    /// The calls so far, sorted (two listings on threads end in any order).
    fn sorted(cli: &FakeCli) -> Vec<Vec<String>> {
        let mut v = cli.calls.lock().unwrap().clone();
        v.sort();
        v
    }

    #[test]
    fn not_running_a_search_starts_ermine_on_it_and_the_rest_say_so() {
        let (mut b, cli, start) = fake(true);
        let rows = b.rows_at(&[], 0, "ab");
        let op = b.op(&rows[0], Where::Tab).unwrap();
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
        // The probe on entering (a connect, no process) says so too, and
        // the top is the same five rows.
        b.on_open();
        let rows = b.rows_at(&[], 0, "");
        assert_eq!(
            texts(&rows),
            ["New tab", "Tabs", "Bookmarks", "Extensions", "Help"]
        );
        let new_tab = &rows[0];
        assert!(matches!(new_tab, Row::Node { hint, .. } if hint == NOT_RUNNING));
        for to in Where::ALL {
            assert_eq!(b.op(new_tab, to), Some(Op::Start), "{to:?}");
        }
        let tabs = &rows[position(&b, "Tabs")];
        assert!(matches!(tabs, Row::Node { hint, child: None, .. } if hint == NOT_RUNNING));
        assert_eq!(b.activate(tabs), Action::Browser(Op::Start));
        b.driver().run(&Op::Start).unwrap();
        assert_eq!(
            start.started.lock().unwrap()[1].1,
            Vec::<String>::new(),
            "bare"
        );
        // No features read while it is down; Ctrl+Enter on a page says to
        // start it first, and nothing runs.
        let wake: Waker = Arc::new(|| {});
        for _ in 0..3 {
            b.visit(&[], "", &wake);
        }
        let n = cli.calls.lock().unwrap().len();
        let r = row(&b, &[], "ab", "Search Google: ab");
        assert_eq!(b.op(&r, Where::Private), Some(Op::Say(PRIVATE_DOWN.into())));
        assert_eq!(cli.calls.lock().unwrap().len(), n);
        // A root row (no probe there) reaches the worker: Ermine starts
        // bare, never on the page.
        let (b, _, start) = fake(true);
        let op = b.op(&b.root_rows("ab")[0], Where::Private).unwrap();
        b.driver().run(&op).unwrap();
        assert_eq!(
            start.started.lock().unwrap()[0].1,
            Vec::<String>::new(),
            "bare"
        );
    }

    #[test]
    fn without_ermine_a_search_opens_the_default_browser_and_ermines_rows_are_gone() {
        let (b, start) = absent();
        let all = texts(&b.rows_at(&[], 0, ""));
        assert_eq!(all, [format!("({NOT_INSTALLED})"), "Help".into()]);
        assert_eq!(tops(None).len(), 2);
        let rows = b.rows_at(&[], 0, "rust");
        assert_eq!(texts(&rows)[..1], ["Search Google: rust"]);
        assert!(!texts(&rows).iter().any(|t| t.starts_with("Open: ")));
        b.driver()
            .run(&b.op(&rows[0], Where::Tab).unwrap())
            .unwrap();
        b.driver()
            .run(&b.op(&rows[0], Where::Pane).unwrap())
            .unwrap();
        for q in ["docs.rs/serde", "localhost:3000"] {
            let open = row(&b, &[], q, &format!("Open: {q}"));
            b.driver().run(&b.op(&open, Where::Tab).unwrap()).unwrap();
            assert_eq!(
                b.op(&open, Where::Private),
                Some(Op::Say(PRIVATE_NO_ERMINE.into()))
            );
        }
        assert_eq!(
            b.op(&rows[0], Where::Private),
            Some(Op::Say(PRIVATE_NO_ERMINE.into()))
        );
        assert_eq!(
            b.keys(Some(&rows[0])),
            ["Enter open in the default browser"]
        );
        let opened: Vec<String> = start
            .started
            .lock()
            .unwrap()
            .iter()
            .map(|(p, a)| {
                assert_eq!(p, Path::new("/usr/bin/open"));
                a[0].clone()
            })
            .collect();
        assert_eq!(
            opened,
            [
                "https://www.google.com/search?q=rust",
                "https://www.google.com/search?q=rust",
                "https://docs.rs/serde",
                "http://localhost:3000",
            ]
        );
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

    // ───────── 3.26.0: Jira keys and people ─────────

    /// Issei 3.1.0's `settings get jira-url --json` as shipped (spec
    /// fixtures, not a live read).
    const JIRA_URL: &str = include_str!("testdata/issei-3.1-spec-settings-get-jira-url.json");
    const JIRA_URL_UNSET: &str =
        include_str!("testdata/issei-3.1-spec-settings-get-jira-url-unset.json");

    /// A fake `issei` for the Jira default: `settings get jira-url --json`
    /// answers `answer` (None: exit 1, the store did not open); every call
    /// recorded.
    pub struct FakeIssei {
        pub calls: Mutex<Vec<Vec<String>>>,
        pub answer: Option<&'static str>,
    }

    impl Runner for FakeIssei {
        fn run(
            &self,
            args: &[String],
            _timeout: Duration,
            _cancel: Option<&AtomicBool>,
        ) -> (Option<i32>, Result<Output, Failure>) {
            self.calls.lock().unwrap().push(args.to_vec());
            match self.answer {
                Some(t) => (
                    Some(0),
                    Ok(Output {
                        text: t.to_string(),
                        truncated: false,
                        stderr: String::new(),
                    }),
                ),
                None => (
                    Some(1),
                    Err(Failure::Exit("issei: the store is locked\n".into())),
                ),
            }
        }
    }

    fn with_issei(b: &mut BrowserSource, answer: Option<&'static str>) -> Arc<FakeIssei> {
        let f = Arc::new(FakeIssei {
            calls: Mutex::new(Vec::new()),
            answer,
        });
        b.set_issei(Some(f.clone() as Arc<dyn Runner>));
        f
    }

    /// Visit the top until Issei's default is in (2 s at most).
    fn settle_jira(b: &mut BrowserSource) {
        let wake: Waker = Arc::new(|| {});
        let t = Instant::now();
        b.visit(&[], "", &wake);
        while !matches!(b.jira_default, Load::Ready(_)) && t.elapsed() < Duration::from_secs(2) {
            b.visit(&[], "", &wake);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_jira_key_is_letters_then_a_dash_then_digits_in_any_case() {
        for (q, key) in [
            ("proj-2134", "PROJ-2134"),
            ("PROJ-2134", "PROJ-2134"),
            ("  Pr_9x-21 ", "PR_9X-21"),
            ("a-1", "A-1"),
        ] {
            assert_eq!(jira_key(q).as_deref(), Some(key), "{q}");
        }
        for q in [
            "PROJ-",
            "-12",
            "2134-PROJ",
            "a b-1",
            "PROJ-12a",
            "PROJ-1-2",
            "_A-1",
            "PROJ 12",
            "",
        ] {
            assert_eq!(jira_key(q), None, "{q}");
        }
        assert_eq!(jira_person("@vgupta").as_deref(), Some("vgupta"));
        assert_eq!(
            jira_person(" @fake.user@example.test ").as_deref(),
            Some("fake.user@example.test")
        );
        assert_eq!(jira_person("@me").as_deref(), Some("me"));
        for q in ["@", "vgupta", "@a b", "@@x"] {
            assert_eq!(jira_person(q), None, "{q}");
        }
        assert_eq!(
            jira_address(" https://jira.work.example/ ").as_deref(),
            Ok("https://jira.work.example")
        );
        assert_eq!(jira_address("").as_deref(), Ok(""));
        assert!(jira_address("jira.work.example").is_err());
        assert!(jira_address("https://").is_err());
    }

    #[test]
    fn a_typed_key_puts_open_in_jira_first_and_a_person_builds_the_encoded_jql() {
        let (mut b, _, _) = fake(false);
        b.set_jira("https://jira.work.example/");
        b.on_open();
        for q in ["proj-2134", "PROJ-2134", " Proj-2134 "] {
            let rows = b.rows_at(&[], 0, q);
            assert_eq!(texts(&rows)[0], "Open PROJ-2134 in Jira", "{q}");
            // The engine rows still follow.
            assert!(texts(&rows).contains(&format!("Search Google: {}", q.trim())));
            assert_eq!(
                b.op(&rows[0], Where::Tab),
                Some(Op::Jira {
                    url: "https://jira.work.example/browse/PROJ-2134".into(),
                    to: Where::Tab
                })
            );
            assert_eq!(b.keys(Some(&rows[0])).len(), 3, "the three keys");
        }
        let rows = b.rows_at(&[], 0, "@vgupta");
        assert_eq!(texts(&rows)[0], "Jira: assigned to vgupta");
        let Some(Op::Jira { url, .. }) = b.op(&rows[0], Where::Tab) else {
            panic!("a page")
        };
        assert_eq!(
            url,
            "https://jira.work.example/issues/?jql=assignee%20%3D%20%22vgupta%22%20ORDER%20BY%20updated%20DESC"
        );
        let rows = b.rows_at(&[], 0, "@me");
        assert_eq!(texts(&rows)[0], "Jira: assigned to me");
        let Some(Op::Jira { url, .. }) = b.op(&rows[0], Where::Tab) else {
            panic!("a page")
        };
        assert_eq!(
            url,
            "https://jira.work.example/issues/?jql=assignee%20%3D%20currentUser%28%29"
        );
        // Words, an address: no Jira row.
        for q in ["rust lifetimes", "docs.rs/serde", "PROJ-"] {
            assert!(
                !texts(&b.rows_at(&[], 0, q))
                    .iter()
                    .any(|t| t.contains("Jira")),
                "{q}"
            );
        }
    }

    #[test]
    fn each_key_on_a_jira_row_runs_its_argv_the_url_one_argument() {
        let raise: &[&str] = &["call", "window.raise"];
        let version: &[&str] = &["--json", "version"];
        let issue = "https://jira.work.example/browse/PROJ-2134";
        let person = "https://jira.work.example/issues/?jql=assignee%20%3D%20%22a%3Bb%22%20ORDER%20BY%20updated%20DESC";
        for (q, text, url) in [
            ("proj-2134", "Open PROJ-2134 in Jira", issue),
            ("@a;b", "Jira: assigned to a;b", person),
        ] {
            let got: Vec<Vec<Vec<String>>> = Where::ALL
                .iter()
                .map(|&to| {
                    let (mut b, cli, start) = fake(false);
                    cli.private_tabs
                        .store(true, std::sync::atomic::Ordering::Relaxed);
                    b.set_jira("https://jira.work.example");
                    b.on_open();
                    let op = b.op(&row(&b, &[], q, text), to).unwrap();
                    cli.calls.lock().unwrap().clear();
                    b.driver().run(&op).unwrap();
                    assert!(start.started.lock().unwrap().is_empty());
                    cli.calls.lock().unwrap().clone()
                })
                .collect();
            assert_eq!(
                got,
                [
                    argv(&[&["open", url], raise]),
                    argv(&[&["pane-open", url], raise]),
                    argv(&[version, &["open", url, "--private"], raise]),
                ],
                "{text}"
            );
        }
        // Without Ermine: the default browser, the URL its own argument.
        let (mut b, start) = absent();
        b.set_jira("https://jira.work.example");
        let op = b
            .op(
                &row(&b, &[], "proj-2134", "Open PROJ-2134 in Jira"),
                Where::Tab,
            )
            .unwrap();
        b.driver().run(&op).unwrap();
        assert_eq!(
            start.started.lock().unwrap().clone(),
            [(PathBuf::from("/usr/bin/open"), vec![issue.to_string()])]
        );
    }

    #[test]
    fn without_a_jira_address_neither_row_shows_and_issei_is_asked_once() {
        // No config, no Issei: nothing to open at.
        let (mut b, _, _) = fake(false);
        b.on_open();
        settle_jira(&mut b);
        for q in ["proj-2134", "@vgupta"] {
            let t = texts(&b.rows_at(&[], 0, q));
            assert!(!t.iter().any(|x| x.contains("Jira")), "{q}: {t:?}");
            assert!(t[0].starts_with("Search Google"), "{t:?}");
        }
        // Issei says "" or exit 1: no default either.
        for answer in [Some(JIRA_URL_UNSET), None] {
            let (mut b, _, _) = fake(false);
            let f = with_issei(&mut b, answer);
            b.on_open();
            settle_jira(&mut b);
            assert_eq!(b.jira_base(), None);
            assert!(!texts(&b.rows_at(&[], 0, "proj-2134"))[0].contains("Jira"));
            assert_eq!(f.calls.lock().unwrap().len(), 1);
        }
        // Issei's jira-url: the default, read once on a thread, never per
        // keypress; a Jira address in config wins and asks nothing.
        let (mut b, cli, _) = fake(false);
        let f = with_issei(&mut b, Some(JIRA_URL));
        b.on_open();
        settle_jira(&mut b);
        settle_top(&mut b);
        let wake: Waker = Arc::new(|| {});
        let mut q = String::new();
        for c in "@vgupta proj-2134".chars() {
            q.push(c);
            b.visit(&[], &q, &wake);
            for r in b.rows_at(&[], 0, &q) {
                let _ = b.keys(Some(&r));
                for to in Where::ALL {
                    let _ = b.op(&r, to);
                }
            }
        }
        b.on_open();
        settle_jira(&mut b);
        assert_eq!(
            texts(&b.rows_at(&[], 0, "proj-2134"))[0],
            "Open PROJ-2134 in Jira"
        );
        assert_eq!(b.jira_base(), Some("https://jira.work.example"));
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(
            f.calls.lock().unwrap().clone(),
            argv(&[&["settings", "get", "jira-url", "--json"]]),
            "once"
        );
        assert_eq!(
            sorted(&cli),
            argv(&[&["--json", "bookmarks"], &["--json", "version"]]),
            "Ermine: the features once, the bookmarks once, nothing per key"
        );
        let (mut b, _, _) = fake(false);
        let f = with_issei(&mut b, Some(JIRA_URL));
        b.set_jira("https://other.example");
        b.on_open();
        settle_jira(&mut b);
        b.visit(&[], "proj-2134", &wake);
        assert_eq!(b.jira_base(), Some("https://other.example"));
        assert!(f.calls.lock().unwrap().is_empty());
    }

    // ───────── 3.27.0: typing finds bookmarks ─────────

    /// The fixture's four bookmarks, seven more under docs.example.com
    /// (in Docs and Docs/API) and a Jira issue's.
    pub fn many_marks() -> String {
        let mut v: Vec<serde_json::Value> = serde_json::from_str(BOOKMARKS).unwrap();
        for i in 1..=7 {
            v.push(serde_json::json!({
                "url": format!("https://docs.example.com/{i}"),
                "title": format!("Docs {i}"),
                "folder": if i % 2 == 0 { "Docs" } else { "Docs/API" },
                "added": "",
                "key": null
            }));
        }
        v.push(serde_json::json!({
            "url": "https://jira.work.example/browse/PROJ-2134",
            "title": "PROJ-2134 login bug",
            "folder": "Work",
            "added": "",
            "key": null
        }));
        serde_json::Value::Array(v).to_string()
    }

    /// Visit the top (or the root) until the bookmarks are in or failed
    /// (2 s at most).
    fn settle_marks(b: &mut BrowserSource, root: bool) {
        let wake: Waker = Arc::new(|| {});
        let t = Instant::now();
        loop {
            if root {
                b.visit_root("", &wake);
            } else {
                b.visit(&[], "", &wake);
            }
            if !matches!(b.bookmarks, Load::Idle | Load::Loading)
                || t.elapsed() > Duration::from_secs(2)
            {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// `rows`' tags.
    fn tags(rows: &[Row]) -> Vec<String> {
        rows.iter()
            .map(|r| match r {
                Row::Node { tag, .. } => tag.clone(),
                _ => String::new(),
            })
            .collect()
    }

    /// How many `--json bookmarks` ran.
    fn mark_calls(cli: &FakeCli) -> usize {
        cli.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c[..] == ["--json", "bookmarks"])
            .count()
    }

    #[test]
    fn typed_text_at_the_top_lists_five_bookmarks_then_how_many_more() {
        let (mut b, cli, _) = fake(false);
        *cli.bookmarks.lock().unwrap() = Ok(many_marks());
        b.set_jira("https://jira.work.example");
        b.on_show();
        b.on_open();
        settle_marks(&mut b, false);
        // After Open: and before the Search rows; five, then the rest.
        let rows = b.rows_at(&[], 0, "docs.example.com");
        assert_eq!(
            texts(&rows),
            [
                "Open: docs.example.com",
                "Docs 1 · docs.example.com",
                "Docs 2 · docs.example.com",
                "Docs 3 · docs.example.com",
                "Docs 4 · docs.example.com",
                "Docs 5 · docs.example.com",
                "(2 more in Bookmarks)",
                "Search Google: docs.example.com",
            ]
        );
        // Its folder the tag, as at Bookmarks; the three keys.
        assert_eq!(
            tags(&rows)[1..6],
            ["Docs/API", "Docs", "Docs/API", "Docs", "Docs/API"]
        );
        assert_eq!(
            b.keys(Some(&rows[1])),
            [
                "Enter new tab",
                "Shift+Enter new pane",
                "Ctrl+Enter private"
            ]
        );
        // `2 more in Bookmarks`: Bookmarks, searched for the same text,
        // lists all seven.
        let more = &rows[6];
        let marks = position(&b, "Bookmarks");
        assert_eq!(b.activate(more), Action::DescendSearching(marks));
        assert_eq!(b.keys(Some(more)), ["Enter open"]);
        for to in Where::ALL {
            assert_eq!(b.op(more, to), None, "{to:?}");
        }
        assert_eq!(b.rows_at(&[marks], 0, "docs.example.com").len(), 7);
        // Ignoring case, the name or the URL; after a Jira row.
        let rows = b.rows_at(&[], 0, "proj-2134");
        assert_eq!(
            texts(&rows),
            [
                "Open PROJ-2134 in Jira",
                "PROJ-2134 login bug · jira.work.example",
                "Search Google: proj-2134",
            ]
        );
        assert_eq!(
            texts(&b.rows_at(&[], 0, "TEAM SPACE")),
            [
                "Team space · wiki.work.example",
                "Search Google: TEAM SPACE"
            ]
        );
        // Five or fewer: no `more` row. Nothing typed: the five rows.
        let t = texts(&b.rows_at(&[], 0, "docs 7"));
        assert_eq!(t, ["Docs 7 · docs.example.com", "Search Google: docs 7"]);
        assert_eq!(
            texts(&b.rows_at(&[], 0, "")),
            ["New tab", "Tabs", "Bookmarks", "Extensions", "Help"]
        );
        assert_eq!(mark_calls(&cli), 1);
    }

    #[test]
    fn the_root_search_lists_three_bookmarks_at_most_after_the_engines() {
        let (mut b, cli, _) = fake(false);
        *cli.bookmarks.lock().unwrap() = Ok(many_marks());
        b.set_engines(&with_confluence(
            &[Engine::google()],
            "https://wiki.work.example/dosearchsite.action?queryString={}",
        ));
        b.on_show();
        settle_marks(&mut b, true);
        let rows = b.root_rows("Docs");
        assert_eq!(
            texts(&rows),
            [
                "Search Google: Docs",
                "Search Confluence: Docs",
                "Docs 1 · docs.example.com",
                "Docs 2 · docs.example.com",
                "Docs 3 · docs.example.com",
            ]
        );
        assert_eq!(tags(&rows)[2..], [MARK_TAG, MARK_TAG, MARK_TAG]);
        assert_eq!(MARK_TAG, "bookmark");
        // No `more` row there; one character lists nothing.
        assert!(!texts(&rows).iter().any(|t| t.contains("more")));
        assert!(b.root_rows("d").is_empty());
        assert_eq!(b.keys(Some(&rows[2])).len(), 3, "the three keys");
        for to in Where::ALL {
            assert_eq!(
                b.op(&rows[2], to),
                Some(Op::Bookmark {
                    url: "https://docs.example.com/1".into(),
                    to
                }),
                "{to:?}"
            );
        }
        // The root's row opens as a bookmark does, Enter a new tab.
        assert!(matches!(
            b.activate(&rows[2]),
            Action::Browser(Op::Bookmark { to: Where::Tab, .. })
        ));
        assert_eq!(
            texts(&b.root_rows("tracker")),
            [
                "Search Google: tracker",
                "Search Confluence: tracker",
                "Tracker · tracker.example.org"
            ]
        );
        assert_eq!(mark_calls(&cli), 1);
    }

    #[test]
    fn each_key_on_a_typed_bookmark_row_runs_its_argv_the_url_one_argument() {
        let raise: &[&str] = &["call", "window.raise"];
        let version: &[&str] = &["--json", "version"];
        let team = "https://wiki.work.example/display/TEAM";
        let text = "Team space · wiki.work.example";
        for root in [false, true] {
            let got: Vec<Vec<Vec<String>>> = Where::ALL
                .iter()
                .map(|&to| {
                    let (mut b, cli, start) = fake(false);
                    cli.private_tabs
                        .store(true, std::sync::atomic::Ordering::Relaxed);
                    b.on_show();
                    let r = if root {
                        settle_marks(&mut b, true);
                        b.root_rows("team")
                            .into_iter()
                            .find(|r| matches!(r, Row::Node { text: t, .. } if t == text))
                            .unwrap()
                    } else {
                        b.on_open();
                        settle_marks(&mut b, false);
                        settle_top(&mut b);
                        row(&b, &[], "team", text)
                    };
                    let op = b.op(&r, to).unwrap();
                    cli.calls.lock().unwrap().clear();
                    b.driver().run(&op).unwrap();
                    assert!(start.started.lock().unwrap().is_empty());
                    cli.calls.lock().unwrap().clone()
                })
                .collect();
            // Browser's top read Ermine's features on showing; the root
            // did not, so its Ctrl+Enter asks first.
            let private = if root {
                argv(&[version, &["open", team, "--private"], raise])
            } else {
                argv(&[&["open", team, "--private"], raise])
            };
            assert_eq!(
                got,
                [
                    argv(&[&["open", team], raise]),
                    argv(&[&["pane-open", team], raise]),
                    private,
                ],
                "root: {root}"
            );
        }
    }

    #[test]
    fn typed_bookmarks_run_no_ermine_cli_per_keypress() {
        let (mut b, cli, _) = fake(false);
        *cli.bookmarks.lock().unwrap() = Ok(many_marks());
        let wake: Waker = Arc::new(|| {});
        // The root shows, then Browser, in one show: one listing.
        b.on_show();
        settle_marks(&mut b, true);
        let mut q = String::new();
        for c in "docs.example.com/3 team".chars() {
            q.push(c);
            b.visit_root(&q, &wake);
            for r in b.root_rows(&q) {
                let _ = b.keys(Some(&r));
                for to in Where::ALL {
                    let _ = b.op(&r, to);
                }
            }
        }
        b.on_open();
        q.clear();
        for c in "wiki docs proj-2134".chars() {
            q.push(c);
            b.visit(&[], &q, &wake);
            for r in b.rows_at(&[], 0, &q) {
                let _ = b.keys(Some(&r));
                let _ = b.activate(&r);
                for to in Where::ALL {
                    let _ = b.op(&r, to);
                }
            }
        }
        // Bookmarks lists what was read.
        let marks = position(&b, "Bookmarks");
        b.visit(&[marks], "", &wake);
        assert_eq!(texts(&b.rows_at(&[marks], 0, ""))[0], "Docs");
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(mark_calls(&cli), 1, "{:?}", cli.calls.lock().unwrap());
        // The next show reads them again, once.
        b.on_show();
        for _ in 0..5 {
            b.visit_root("do", &wake);
        }
        settle_marks(&mut b, true);
        b.on_open();
        for q in ["d", "do", "doc"] {
            b.visit(&[], q, &wake);
        }
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(mark_calls(&cli), 2);
    }

    #[test]
    fn ermine_down_or_a_failed_listing_gives_no_bookmark_rows_and_no_error_row() {
        let no_marks = |rows: &[Row]| {
            rows.iter().all(|r| match r {
                Row::Node { id, dim, .. } => id & MARK_ID == 0 && *id != MORE_ID && !dim,
                _ => true,
            })
        };
        // Not running: the probe (a connect) says so, nothing is listed.
        let (mut b, cli, _) = fake(true);
        let wake: Waker = Arc::new(|| {});
        b.on_show();
        for _ in 0..3 {
            b.visit_root("", &wake);
        }
        assert!(no_marks(&b.root_rows("team")));
        assert_eq!(texts(&b.root_rows("team")), ["Search Google: team"]);
        b.on_open();
        for _ in 0..3 {
            b.visit(&[], "team", &wake);
        }
        assert!(no_marks(&b.rows_at(&[], 0, "team")));
        assert!(cli.calls.lock().unwrap().is_empty(), "nothing ran");
        // A failed listing: no rows, no error row; Bookmarks says why.
        for root in [true, false] {
            let (mut b, cli, _) = fake(false);
            *cli.bookmarks.lock().unwrap() =
                Err("ermine-cli: bookmarks: the store is locked\n".into());
            b.on_show();
            if !root {
                b.on_open();
            }
            settle_marks(&mut b, root);
            assert!(matches!(b.bookmarks, Load::Failed(_)), "root: {root}");
            assert!(no_marks(&b.root_rows("team")));
            assert_eq!(texts(&b.root_rows("team")), ["Search Google: team"]);
            let top = b.rows_at(&[], 0, "team");
            assert!(no_marks(&top));
            assert_eq!(texts(&top), ["Search Google: team"]);
            let marks = position(&b, "Bookmarks");
            let level = texts(&b.rows_at(&[marks], 0, ""));
            assert_eq!(level.len(), 1);
            assert!(level[0].contains("the store is locked"), "{level:?}");
            assert_eq!(mark_calls(&cli), 1);
        }
        // No Ermine: nothing to list.
        let (mut b, _) = absent();
        b.on_show();
        b.visit_root("", &wake);
        assert_eq!(texts(&b.root_rows("team")), ["Search Google: team"]);
        assert_eq!(texts(&b.rows_at(&[], 0, "team"))[0], "Search Google: team");
    }
}
