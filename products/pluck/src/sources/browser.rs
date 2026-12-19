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
//! current tab, Ctrl+Enter private (`Where`). Tabs rows go to the tab;
//! Shift+Enter and Ctrl+Enter there only say so. Words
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
//! 3.28.0 (plan `docs/plans/pluck-browser-jump-prs.md`): "seconding the
//! browser stuff is just not helpful right now ... the idea is to use
//! ermine and broser in pluck for easy access ... the :jump is good but i
//! want to that and search in pluck and not use ermines if it makes sense.
//! also can pluck have its own search to get to where i want to go" (the
//! user). Browser's top is a jump list; Tabs, Extensions (`:jump`, `:prs`,
//! `:term`) and Help are gone, and setting up Confluence is Settings ›
//! Browser's.
//!
//! ```text
//! Browser          type: tabs, bookmarks, PRs, PROJ-12, @user, words
//!   t1   Jira board · work.atlassian.net
//!   t2   PR #812 fix retry · github.com
//!   t2.2 Grafana · grafana.work
//!   ──
//!   Pull requests  ›   mine · review · my repos · orgs
//!   Bookmarks      ›
//!   New tab
//! ```
//!
//! The jump rows are every tab and pane of every Ermine window (`ermine-cli
//! --json tabs`, `jumps`), labelled as Ermine's `:jump` labels them: `t3`
//! a tab of the active window (the first tab's), `t3.2` a pane (listed only
//! for a tab with several), `w2:t1` a tab of window 2. Enter focuses it
//! (`focus id:N`, `pane-focus N`), as the old Tabs rows did. The tabs are
//! read once per panel show while Ermine runs, as the bookmarks are; not
//! running, the tab section is one row, `Ermine isn't running · Enter
//! starts it`, and nothing typed ever starts Ermine.
//!
//! Typed text lists, in order: the Jira rows and `Open: <address>`; every
//! tab and pane it matches; the bookmarks it matches (5, then `N more in
//! Bookmarks`); the pull requests it matches (5, then `N more in Pull
//! requests`, the text carried in); the engines' rows. Matching (`fuzzy`)
//! is Ermine's: each typed word appears, in order and ignoring case, in
//! the label, title or URL (a bookmark's folder too; a PR's `owner/repo#N`,
//! title and author), and rows whose label starts with the text come
//! first, so `work board` finds `Work/Jira/Board`. A leading `pr` word
//! (`pr`, `prs`, `PR retry`; `pr` then a space or the end, so `prab-21`
//! stays a Jira key and `print` is words) lists only pull requests, the
//! rest filtering them; `#812` is PR 812. The main menu's search lists 3
//! tabs, 3 bookmarks and 3 pull requests at most after the engines' rows,
//! the same rows with the same keys.
//!
//! Pull requests (`github.rs`) are `gh search prs` lists cached for 5
//! minutes (`Slot`): Browser's top and Pull requests show the cache at
//! once and refresh what is stale on a thread; Ctrl+r there refreshes now
//! (and scans the clones again); the main menu refreshes Mine and Review
//! when they are 15 minutes old. Typing runs no process. A pull request
//! opens as any page (Enter a tab, Shift+Enter a pane, Ctrl+Enter
//! private), and starts Ermine when it is not running.
//!
//! 3.32.0 (plan `docs/plans/pluck-big-lists.md`): "use search to
//! effectively show data" (the user). A list holds GitHub's 100 at most;
//! a full one (100 or more) with text typed ends in `Search GitHub for
//! "<text>"`: Enter runs that list's `gh search prs` with the words added
//! (after `--`), on a thread, and its pull requests the list did not
//! hold follow the ones it did (`GhSearch`).
//!
//! Ermine is found like Tatami, the bundle first
//! (`/Applications/Ermine.app/Contents/MacOS`: `~/.local/bin`'s `ermine`
//! and `ermine-cli` are `/bin/sh` wrappers that exec it, and no shell runs
//! for Ermine), once per run, so the root opens without a process. Every
//! call is `ermine-cli` with each value its own argument: a URL is one
//! argument of `open` or `pane-open`, and the only `:command` is a fixed
//! string (`:open -p`), so typed text never reaches Ermine's command line
//! (where `;;` chains commands). The log has the verb, the exit code and
//! the time, never a URL.
//!
//! Pluck builds a search's URL itself (`search_url`: the engine's template,
//! `{}` the query percent-encoded), so "Search Google" does not depend on
//! Ermine's default engine (DuckDuckGo). Pluck never calls Confluence:
//! Ermine opens the page, its SSO is Ermine's.
//!
//! Ermine not running (`ermine-cli` cannot connect: exit 2): a search or
//! a URL starts it with `ermine <url>` (Enter on a Google search with
//! text results starts it bare and waits for it: `text.rs`); the other
//! rows say so and start it bare, and Ctrl+Enter on a page says to start
//! it first (a private page is never opened as a normal one). Ermine not
//! installed: searches and
//! URLs go to the default browser (`/usr/bin/open <url>`) and the
//! Ermine-only rows are a dim note.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use serde::Deserialize;

mod pane;
mod text;
pub use text::{Answer, TOP_RESULTS};

use super::cli::Runner;
use super::github::{self, GhError, List, Pr};
use super::{Action, Source, SourceId, Waker};
use crate::app::Row;
use crate::command::{self, Failure, Output};
use crate::config::Engine;

/// The entry's name and the breadcrumb's first crumb.
pub const NAME: &str = "Browser";
/// The tab section while Ermine is not running (3.28.0: Enter starts it).
pub const NOT_RUNNING: &str = "Ermine isn't running · Enter starts it";
/// The dim row without Ermine.
pub const NOT_INSTALLED: &str = "Ermine adds its tabs, panes and bookmarks here";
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
/// The search field's hint at the top (3.28.0).
pub const TOP_HINT: &str = "type: tabs, bookmarks, PRs, PROJ-12, @user, words";
/// The same without Ermine.
const TOP_HINT_NO_ERMINE: &str = "type: PRs, PROJ-12, @user, words";
/// The line between the jump rows and the rest of the top (3.28.0).
pub const SEPARATOR: &str = "──";
/// Pull requests' hint at the top.
pub const PRS_HINT: &str = "mine · review · my repos · orgs";
/// Orgs, with none in Settings.
pub const NO_ORGS: &str = "none set · add them in Settings › Browser › Pull request orgs";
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
/// 3.28.0: a pull request (its number below; its row's text names it).
const PR_ID: u64 = 1 << 62;
/// 3.26.0: `Open KEY in Jira` (low bit 0) and `Jira: assigned to …` (1).
const JIRA_ID: u64 = 1 << 55;
/// 3.27.0: `N more in Bookmarks`, under the typed bookmarks at the top.
const MORE_ID: u64 = 1 << 54;
/// 3.28.0: `N more in Pull requests`.
const MORE_PRS_ID: u64 = 1 << 53;
/// 3.28.0: one of Pull requests' lists (its index below).
const LIST_ID: u64 = 1 << 52;
/// 3.29.0: `Browse owner/repo/path in Repos` (a GitHub link typed).
const REPO_ID: u64 = 1 << 51;
/// `Search GitHub for "<text>"` in a full list (3.32.0): this bit plus the
/// list's index.
const GH_SEARCH_ID: u64 = 1 << 50;
/// The top's own rows (3.28.0).
const NEW_TAB_ID: u64 = TOP_ID | 1;
const MARKS_ROW_ID: u64 = TOP_ID | 2;
const PRS_ROW_ID: u64 = TOP_ID | 3;
/// `Ermine isn't running · Enter starts it`.
const START_ID: u64 = TOP_ID | 4;
/// The top's children (a path's first index): Pull requests, Bookmarks.
const TOP_PRS: usize = 0;
const TOP_MARKS: usize = 1;
/// Typed text lists this many bookmarks and pull requests at Browser's
/// top (3.27.0, 3.28.0) …
const TOP_MARKS_MAX: usize = 5;
const TOP_PRS_MAX: usize = 5;
/// … and this many tabs, bookmarks and pull requests in the main menu's
/// search.
const ROOT_MAX: usize = 3;
/// A bookmark's tag in the main menu's search.
pub const MARK_TAG: &str = "bookmark";
/// A tab's and a pane's (3.28.0).
pub const TAB_TAG: &str = "tab";
pub const PANE_TAG: &str = "pane";
/// A pull request's, before its author and age.
pub const PR_TAG: &str = "PR";
/// A dim note: nothing to do.
pub const INFO_ID: u64 = u64::MAX;
const KINDS: u64 = TOP_ID
    | ENGINE_ID
    | OPEN_ID
    | TAB_ID
    | PANE_ID
    | MARK_ID
    | PR_ID
    | JIRA_ID
    | MORE_ID
    | MORE_PRS_ID
    | LIST_ID
    | REPO_ID
    | GH_SEARCH_ID
    | text::RESULT_ID
    | text::BLOCK_ID
    | text::SOURCE_ID;
/// `issei settings get jira-url --json`: the store opens without the
/// Keychain asking.
const JIRA_TIMEOUT: Duration = Duration::from_secs(10);

// ───────────────────────── finding Ermine ─────────────────────────

/// Where Ermine is: its `ermine-cli` (and `ermine`, which starts it), and
/// whether its bundle has `ermine-extras` (said in the log; 3.28.0 has no
/// Extensions rows).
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

/// Ermine, looked up once per run. None off macOS and Linux (3.38.0:
/// Linux too; `ermine-cli` and `ermine` in `$PATH` or `~/.local/bin`).
pub fn detect() -> Option<Found> {
    static FOUND: std::sync::OnceLock<Option<Found>> = std::sync::OnceLock::new();
    FOUND
        .get_or_init(|| {
            if !cfg!(any(target_os = "macos", target_os = "linux")) {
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

/// Ermine's folder, as Ermine resolves it: `$ERMINE_DIR` (not empty),
/// else `~/.klugutils/data/ermine`, whether or not it exists
/// (`klug_paths::data_dir`). Its socket's name and `extras.toml` come
/// from it.
pub fn ermine_dir() -> Option<PathBuf> {
    ermine_dir_in(&klug_paths::System)
}

/// `ermine_dir` with the environment given.
pub fn ermine_dir_in(env: &dyn klug_paths::Env) -> Option<PathBuf> {
    match env.var_os("ERMINE_DIR").filter(|v| !v.is_empty()) {
        Some(d) => Some(PathBuf::from(d)),
        None => klug_paths::data_dir_in(env, klug_paths::Product::Ermine),
    }
}

/// Ermine's socket, as `ermine-cli` finds it (Ermine's docs/RPC.md):
/// `$ERMINE_RPC_SOCKET`, else `<runtime>/ermine-<uid>/<fnv1a64(dir)>.sock`
/// with the runtime `$XDG_RUNTIME_DIR`, `$TMPDIR`, else the user's temp
/// directory (launchd may give the daemon no `$TMPDIR`), and the dir
/// Ermine's folder (`ermine_dir`).
pub fn socket_path() -> Option<PathBuf> {
    socket_path_in(&klug_paths::System, user_temp_dir)
}

/// `socket_path` with the environment and the user's temp dir given.
fn socket_path_in(
    env: &dyn klug_paths::Env,
    temp_dir: impl FnOnce() -> Option<PathBuf>,
) -> Option<PathBuf> {
    let var = |k: &str| env.var_os(k).filter(|v| !v.is_empty());
    if let Some(s) = var("ERMINE_RPC_SOCKET") {
        return Some(PathBuf::from(s));
    }
    let runtime = var("XDG_RUNTIME_DIR")
        .or_else(|| var("TMPDIR"))
        .map(PathBuf::from)
        .or_else(temp_dir)
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    let home = ermine_dir_in(env)?;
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

    /// 3.41.0: RPC `search.results` and `search.summary` (Ermine 3.9).
    pub fn search_results(&self) -> bool {
        self.0.iter().any(|f| f == text::SEARCH_RESULTS)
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

// ───────────────────────── matching (3.28.0) ─────────────────────────

/// What typed text matches: its words, lower case, and the whole of it
/// (a label starting with it ranks first). `#812` words are pull request
/// numbers: a PR matches only with that number; other rows take them as
/// words.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Typed {
    pub whole: String,
    pub words: Vec<String>,
    pub numbers: Vec<u64>,
}

impl Typed {
    pub fn new(q: &str) -> Typed {
        let whole = q.trim().to_lowercase();
        let words: Vec<String> = whole.split_whitespace().map(str::to_string).collect();
        let numbers = words
            .iter()
            .filter_map(|w| w.strip_prefix('#')?.parse().ok())
            .collect();
        Typed {
            whole,
            words,
            numbers,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    /// Whether every word appears in `hay` (lower case), in order: Ermine's
    /// fuzzy rule, so `work board` is in `work/jira/board` but not in
    /// `board/work`.
    pub fn hits(&self, hay: &str) -> bool {
        fuzzy(self.words.iter().map(String::as_str), hay)
    }

    /// The same for pull request `p`: its `owner/repo#N`, title and
    /// author; a `#N` word is its number.
    pub fn hits_pr(&self, p: &Pr) -> bool {
        if self.numbers.iter().any(|n| *n != p.number) {
            return false;
        }
        let hay = format!("{} {} {}", p.label(), p.title, p.author).to_lowercase();
        fuzzy(
            self.words.iter().map(String::as_str).filter(|w| {
                !w.strip_prefix('#')
                    .is_some_and(|n| n.parse::<u64>().is_ok())
            }),
            &hay,
        )
    }
}

/// Each of `words` found in `hay` after the one before it.
pub fn fuzzy<'a>(words: impl IntoIterator<Item = &'a str>, hay: &str) -> bool {
    let mut from = 0;
    for w in words {
        match hay[from..].find(w) {
            Some(i) => from += i + w.len(),
            None => return false,
        }
    }
    true
}

/// `hits` (each with its label, lower case) with those whose label starts
/// with `t.whole` first; otherwise in order.
fn ranked<T>(t: &Typed, hits: Vec<(String, T)>) -> Vec<T> {
    let (mut first, rest): (Vec<_>, Vec<_>) =
        hits.into_iter().partition(|(l, _)| l.starts_with(&t.whole));
    first.extend(rest);
    first.into_iter().map(|(_, x)| x).collect()
}

/// A leading `pr` word (`pr`, `prs`, any case, then a space or the end):
/// the rest, trimmed. `prab-21` and `print` are not one.
pub fn pr_word(q: &str) -> Option<&str> {
    let q = q.trim_start();
    let end = q.find(char::is_whitespace).unwrap_or(q.len());
    let (w, rest) = q.split_at(end);
    (w.eq_ignore_ascii_case("pr") || w.eq_ignore_ascii_case("prs")).then(|| rest.trim())
}

/// Whether `q` is a jump label (`t3`, `t3.2`, `w2:t1`): typed, it goes
/// to the tab, never to `Open: t3.2`.
pub fn is_jump_label(q: &str) -> bool {
    let q = q.trim().to_ascii_lowercase();
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let rest = match q.split_once(':') {
        Some((w, r)) if w.strip_prefix('w').is_some_and(digits) => r,
        Some(_) => return false,
        None => &q,
    };
    let Some(t) = rest.strip_prefix('t') else {
        return false;
    };
    match t.split_once('.') {
        Some((a, b)) => digits(a) && digits(b),
        None => digits(t),
    }
}

/// Bookmark `b`'s haystack: `Folder/Sub/Title` (as `:jump` shows it) and
/// its URL, lower case.
fn mark_hay(b: &Bookmark) -> String {
    let name = if b.folder.is_empty() {
        b.title.clone()
    } else {
        format!("{}/{}", b.folder, b.title)
    };
    format!("{name} {}", b.url).to_lowercase()
}

/// A jump row: a tab, or a pane of a tab with several, labelled as
/// Ermine's `:jump` labels it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Jump<'a> {
    pub label: String,
    pub tab: &'a Tab,
    pub pane: Option<&'a Pane>,
}

impl Jump<'_> {
    /// The row's id: `focus id:N` or `pane-focus N`.
    fn id(&self) -> u64 {
        match self.pane {
            Some(p) => PANE_ID | (p.id as u64 & 0xFFFF_FFFF),
            None => TAB_ID | (self.tab.id as u64 & 0xFFFF_FFFF),
        }
    }

    /// `title · host`.
    fn place(&self) -> String {
        match self.pane {
            Some(p) => place(&p.name, &p.title, &p.url),
            None => place(&self.tab.name, &self.tab.title, &self.tab.url),
        }
    }

    /// Its label, name or title and URL, lower case.
    fn hay(&self) -> String {
        let (name, title, url) = match self.pane {
            Some(p) => (&p.name, &p.title, &p.url),
            None => (&self.tab.name, &self.tab.title, &self.tab.url),
        };
        let t = name
            .as_deref()
            .filter(|n| !n.trim().is_empty())
            .unwrap_or(title);
        format!("{} {t} {url}", self.label).to_lowercase()
    }
}

/// Every tab of every window, and the panes of a tab with several: `t3`
/// a tab of the active window (the first tab's, as `tab.list` puts it
/// first), `t3.2` its second pane, `w2:t1` the first tab of window 2.
pub fn jumps(tabs: &[Tab]) -> Vec<Jump<'_>> {
    let active = tabs.first().map(|t| t.window);
    let mut out = Vec::new();
    for t in tabs {
        let label = if Some(t.window) == active {
            format!("t{}", t.index)
        } else {
            format!("w{}:t{}", t.window, t.index)
        };
        if t.panes.len() > 1 {
            out.push(Jump {
                label: label.clone(),
                tab: t,
                pane: None,
            });
            for (i, p) in t.panes.iter().enumerate() {
                out.push(Jump {
                    label: format!("{label}.{}", i + 1),
                    tab: t,
                    pane: Some(p),
                });
            }
        } else {
            out.push(Jump {
                label,
                tab: t,
                pane: None,
            });
        }
    }
    out
}

// ───────────────────────── running ermine-cli ─────────────────────────

/// Starts a program without waiting for it (`ermine <url>`, the default
/// browser's `/usr/bin/open <url>`, `xdg-open` on Linux): the real spawn,
/// or a fake in tests.
pub trait Starter: Send + Sync {
    fn start(&self, program: &Path, args: &[String]) -> Result<(), String>;
}

/// The real one: stdin, stdout and stderr null; a thread reaps it.
pub struct Spawn;

impl Starter for Spawn {
    fn start(&self, program: &Path, args: &[String]) -> Result<(), String> {
        // A browser window is about to open (Ermine started with the URL, or the default
        // browser): a fullscreen window must not hide it. Not for Ermine started hidden
        // for a text search: no window opens, and the one in front stays as it is.
        if !args.iter().any(|a| a == text::HIDDEN_FLAG) {
            crate::fullscreen::before_launch(&program.display().to_string());
        }
        let mut cmd = std::process::Command::new(crate::command::guarded(program, args).as_ref());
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
        cancel: Option<&AtomicBool>,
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
        command::run_env_with(&self.bin, &a, &env, timeout, cancel)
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
    call_with(r, args, timeout, None)
}

/// `call` that `cancel` stops (3.41.0). A raw `call METHOD {params}` is
/// logged as `call METHOD`: the params (a search's URL) never.
fn call_with(
    r: &dyn Runner,
    args: &[String],
    timeout: Duration,
    cancel: Option<&AtomicBool>,
) -> Called {
    let t = Instant::now();
    let (code, out) = r.run(args, timeout, cancel);
    let verb = match args {
        [c, m, ..] if c == "call" => format!("call {m}"),
        _ => args.first().cloned().unwrap_or_default(),
    };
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
    /// A pull request's URL (3.28.0).
    Pr {
        url: String,
        to: Where,
    },
    /// A full list's search on GitHub for typed `words` (3.32.0): the
    /// panel hands it to the source (`search_github`).
    SearchGithub {
        list: List,
        words: String,
    },
    /// A GitHub page Repos built (3.29.0: Shift+Enter on a file or
    /// folder).
    Page {
        url: String,
        to: Where,
    },
    /// Ermine is not running: start it.
    Start,
    /// Nothing to run: this footer line.
    Say(String),
    /// 3.41.0: Enter on a Google search row with text results on: the
    /// panel opens the results level (`TOP_RESULTS`) with `typed` in the
    /// field (`?` first asks), and engine `engine` searches it.
    Results {
        engine: usize,
        typed: String,
    },
    /// 3.41.0: a text search that came back without results (`why`):
    /// the results page opens in a new tab as Enter did before, and
    /// Ermine's statusbar says why. `started`: Pluck started Ermine for
    /// this search, so one that still does not answer is not started a
    /// second time (its profile is the first one's).
    Fallback {
        url: String,
        why: String,
        started: bool,
    },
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

    /// Start Ermine without its window (`ermine --hidden`) for a text search: it serves
    /// the search, and shows itself only when a page is opened in it. An Ermine without
    /// the hidden start takes the flag for no URL and starts as `start_ermine` does,
    /// window and all.
    fn start_hidden(&self) -> Result<String, String> {
        let Some(app) = &self.app else {
            return Err("Ermine isn't running, and its app was not found".into());
        };
        self.start.start(app, &[text::HIDDEN_FLAG.to_string()])?;
        say!("ermine: started hidden, for a text search");
        Ok("starting Ermine…".into())
    }

    /// The default browser on `url` (no Ermine).
    fn open_default(&self, url: &str) -> Result<String, String> {
        self.start
            .start(Path::new(crate::command::OPENER), &[url.to_string()])?;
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
            Op::Search { url, to }
            | Op::Bookmark { url, to }
            | Op::Jira { url, to }
            | Op::Pr { url, to }
            | Op::Page { url, to } => {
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
            Op::Start => self.start_ermine(None),
            Op::Fallback { url, why, started } => {
                if !installed {
                    return self.open_default(url);
                }
                let opened = if *started {
                    match self.cli(&["open", url]) {
                        Called::Ok(_) => {
                            self.raise();
                            "opened".to_string()
                        }
                        Called::Down => {
                            return Err(format!(
                                "{why}; Ermine is still starting, so the results page was not opened"
                            ));
                        }
                        Called::Failed(e) => return Err(e),
                    }
                } else {
                    self.open_at(url, Where::Tab)?
                };
                // Said where the user now looks; a fixed line, never the words.
                let _ = self.cli(&["message", &format!("Pluck: {why}; opened the results page")]);
                Ok(opened)
            }
            Op::Say(_) | Op::SearchGithub { .. } | Op::Results { .. } => Ok(String::new()),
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
    Features(Result<Features, Called>),
    /// Issei's `jira-url` (3.26.0): None, no default.
    JiraDefault(Option<String>),
    /// A pull request list (3.28.0), and the clones My repos scanned.
    Prs(List, Result<Vec<Pr>, GhError>, Option<Vec<String>>),
    /// A list's search on GitHub for typed words (3.32.0).
    Searched(List, String, Result<Vec<Pr>, GhError>),
    /// 3.41.0: a text search's results (for the field text), or why there
    /// are none.
    Text(String, Result<Vec<text::Hit>, String>),
    /// Its AI Overview (None: none).
    Overview(String, Option<Answer>),
    /// 3.44.0: its answer blocks (a table, facts, a list, text), as the
    /// results brought them and again with the overview.
    Answers(String, Vec<text::Block>),
    /// Its thread ended (the next search may start).
    TextEnded(String),
    /// Ermine, started for a search row's Enter, answered with its
    /// features and whether it is hidden, or why it did not (the wait's
    /// number).
    Started(u64, Result<(Features, bool), String>),
}

/// A full list's search on GitHub (3.32.0): the list, the words, and its
/// answer (None while it runs).
#[derive(Clone, Debug)]
struct GhSearch {
    list: List,
    words: String,
    got: Option<Result<Vec<Pr>, GhError>>,
}

/// The words a full list's `Search GitHub` row searches for.
const GH_SEARCH_PRE: &str = "Search GitHub for \"";

/// One of Pull requests' lists, cached by the daemon (3.28.0).
#[derive(Clone, Debug, Default)]
struct Slot {
    prs: Vec<Pr>,
    /// When it last answered.
    at: Option<Instant>,
    /// When the last call ended, answered or not: a failed one is not
    /// tried again until it is as stale as an answer would be.
    tried: Option<Instant>,
    /// Why the last call had no answer.
    error: Option<GhError>,
    /// A call is on its way.
    busy: bool,
    /// Ctrl+r asked for it.
    want: bool,
}

impl Slot {
    /// Whether to call again: asked for, or last tried `max` ago or more.
    fn due(&self, now: Instant, max: Duration) -> bool {
        !self.busy
            && (self.want
                || self
                    .tried
                    .is_none_or(|t| now.saturating_duration_since(t) >= max))
    }
}

/// A child of the top (a path's first index).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Top {
    Prs,
    Bookmarks,
    Results,
}

/// How many rows the top level has on showing (3.28.0: the tab section's
/// one `loading…` row, the separator, Pull requests, Bookmarks, New tab;
/// without Ermine its note, the separator, Pull requests), from `detect`
/// (no process): the native show path sizes the panel with it, and the
/// panel grows when the tabs are in. Safe from any thread.
pub fn top_len_on_show() -> usize {
    if detect().is_some() { 5 } else { 3 }
}

pub struct BrowserSource {
    found: Option<Found>,
    cli: Option<Arc<dyn Runner>>,
    start: Arc<dyn Starter>,
    engines: Vec<Engine>,
    /// The jump keys' engine (3.35.0, `prefer_engine`), by index.
    prefer: Option<usize>,
    /// Whether Ermine answers: None until a probe or a call said.
    running: Option<bool>,
    /// Asked on `on_open` (a socket connect, never a process).
    probe: Arc<dyn Fn() -> bool + Send + Sync>,
    /// Whether `probe` was asked since the panel showed (3.27.0: the
    /// main menu asks it once per show, for the typed bookmarks).
    probed: bool,
    /// The jump rows' tabs (3.28.0: once per show, as the bookmarks).
    tabs: Load<Vec<Tab>>,
    bookmarks: Load<Vec<Bookmark>>,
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
    /// 3.28.0: `gh` (None: not found).
    gh_bin: Option<PathBuf>,
    /// Ermine's extras.toml, read once per run (None: not there).
    extras: Option<github::Extras>,
    /// Where `~` is.
    home: PathBuf,
    /// Settings › Browser's GitHub host and clone roots (empty: extras'),
    /// and its orgs.
    host_cfg: String,
    roots_cfg: Vec<String>,
    orgs: Vec<String>,
    /// The host and roots in use.
    place: github::Place,
    /// Mine, Review, My repos, Orgs.
    slots: [Slot; 4],
    /// The clones My repos scanned (None: scan on its next call).
    clones: Option<Vec<String>>,
    /// The last full list's search on GitHub (3.32.0).
    gh_search: Option<GhSearch>,
    /// 3.41.0: text results (`text.rs`).
    text: text::State,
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
        b.gh_bin = github::detect_gh();
        if let Some(home) = directories::BaseDirs::new().map(|d| d.home_dir().to_path_buf()) {
            b.extras = ermine_dir().and_then(|d| github::read_extras(&github::extras_path(&d)));
            say!(
                "github: Ermine's extras.toml {}",
                if b.extras.is_some() {
                    "read"
                } else {
                    "not there"
                }
            );
            b.home = home;
            b.place = b.resolve();
        }
        b
    }

    /// The scenarios: what opens a page or starts Ermine (a recorder:
    /// nothing reaches the desktop).
    #[cfg(test)]
    pub fn set_starter(&mut self, start: Arc<dyn Starter>) {
        self.start = start;
    }

    /// The Browser over `cli` and `start` (fakes in tests), `probe` saying
    /// whether Ermine listens. No `gh` and no extras.toml.
    pub fn with(
        found: Option<Found>,
        cli: Option<Arc<dyn Runner>>,
        start: Arc<dyn Starter>,
        probe: Arc<dyn Fn() -> bool + Send + Sync>,
    ) -> BrowserSource {
        let (tx, rx) = mpsc::channel();
        let home = PathBuf::from("/nonexistent-home");
        BrowserSource {
            cli: found.as_ref().and(cli),
            found,
            start,
            engines: vec![Engine::google()],
            running: None,
            probe,
            probed: false,
            prefer: None,
            tabs: Load::Idle,
            bookmarks: Load::Idle,
            features: Arc::new(Mutex::new(None)),
            asked: Load::Idle,
            jira: String::new(),
            issei: None,
            jira_default: Load::Idle,
            gh_bin: None,
            extras: None,
            place: github::resolve("", &[], None, &home),
            home,
            host_cfg: String::new(),
            roots_cfg: Vec::new(),
            orgs: Vec::new(),
            slots: Default::default(),
            gh_search: None,
            clones: None,
            text: text::State::default(),
            status: Vec::new(),
            tx,
            rx,
        }
    }

    /// The panel showed (3.27.0): the bookmarks and (3.28.0) the tabs are
    /// listed again, once for this show (by Browser's top or the main
    /// menu, whichever shows first), and whether Ermine listens is asked
    /// again.
    pub fn on_show(&mut self) {
        self.receive();
        self.bookmarks = Load::Idle;
        self.tabs = Load::Idle;
        self.probed = false;
        self.prefer = None;
    }

    /// Whether an engine of this name is set up (3.35.0: the jump keys'
    /// Google and Confluence).
    pub fn has_engine(&self, name: &str) -> bool {
        self.engines
            .iter()
            .any(|e| e.name.eq_ignore_ascii_case(name))
    }

    /// The jump keys' engine (3.35.0): its search row first at the top,
    /// and the field says so. None: as before. Dropped on the next show.
    pub fn prefer_engine(&mut self, name: Option<&str>) {
        self.prefer = name.and_then(|n| {
            self.engines
                .iter()
                .position(|e| e.name.eq_ignore_ascii_case(n))
        });
    }

    /// Config `browser_engines` changed.
    pub fn set_engines(&mut self, e: &[Engine]) {
        self.engines = e.to_vec();
    }

    /// Config `browser_jira` changed ("": Issei's `jira-url`).
    pub fn set_jira(&mut self, a: &str) {
        self.jira = jira_address(a).unwrap_or_default();
    }

    /// Config `browser_github_host`, `browser_repo_roots` and
    /// `browser_pr_orgs` (3.28.0). A change of host, roots or orgs drops
    /// the lists and the clones.
    pub fn set_github(&mut self, host: &str, roots: &[String], orgs: &[String]) {
        self.host_cfg = host.to_string();
        self.roots_cfg = roots.to_vec();
        let place = self.resolve();
        if place != self.place || orgs != self.orgs {
            say!("github: host, roots or orgs changed; the lists are read again");
            self.place = place;
            self.orgs = orgs.to_vec();
            self.slots = Default::default();
            self.clones = None;
        }
    }

    fn resolve(&self) -> github::Place {
        github::resolve(
            &self.host_cfg,
            &self.roots_cfg,
            self.extras.as_ref(),
            &self.home,
        )
    }

    /// The `issei` that says its `jira-url` (a fake in tests).
    #[cfg(test)]
    pub fn set_issei(&mut self, r: Option<Arc<dyn Runner>>) {
        self.issei = r;
    }

    /// The `gh` Pull requests runs (a fake in tests).
    #[cfg(test)]
    pub fn set_gh(&mut self, bin: Option<PathBuf>) {
        self.gh_bin = bin;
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

    /// The top's child `i`: Pull requests always, Bookmarks with Ermine,
    /// (3.41.0) a search's text results with Ermine.
    fn top_at(&self, i: usize) -> Option<Top> {
        match i {
            TOP_PRS => Some(Top::Prs),
            TOP_MARKS if self.installed() => Some(Top::Bookmarks),
            TOP_RESULTS if self.installed() => Some(Top::Results),
            _ => None,
        }
    }

    /// The search field's hint at the top (3.28.0): what typing finds.
    pub fn search_hint(&self) -> String {
        if let Some(e) = self.prefer.and_then(|i| self.engines.get(i)) {
            return format!("Search {}: type, then Enter", e.name);
        }
        if self.installed() {
            TOP_HINT.into()
        } else {
            TOP_HINT_NO_ERMINE.into()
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
    /// 3.41.0: with text results, a question (`?` first) is `Ask <name>:
    /// <question>` and Enter shows text; the hint says when it cannot.
    pub fn engine_row(&self, i: usize, q: &str) -> Option<Row> {
        let e = self.engines.get(i)?;
        let q = q.trim();
        let text = match text::question(q) {
            Some(rest) if self.text_ready(i) => format!("{} {}: {rest}", text::ASK, e.name),
            _ => format!("Search {}: {q}", e.name),
        };
        Some(Row::Node {
            source: SourceId::Browser,
            text,
            hint: self.engine_hint(i).into(),
            tag: String::new(),
            id: ENGINE_ID | i as u64,
            child: None,
            dim: false,
        })
    }

    /// The root's search rows (decision 4c): one per engine for a query of
    /// 2 characters or more, after every other match; then the tabs and
    /// panes (3.28.0), the bookmarks (3.27.0) and the pull requests
    /// (3.28.0) it matches, `ROOT_MAX` of each at most, tagged. A leading
    /// `pr` word: the pull requests alone.
    pub fn root_rows(&self, q: &str) -> Vec<Row> {
        let q = q.trim();
        if q.chars().count() < 2 {
            return Vec::new();
        }
        let now = github::now_secs();
        if let Some(rest) = pr_word(q) {
            return self
                .prs_for(&Typed::new(rest))
                .iter()
                .take(ROOT_MAX)
                .map(|p| self.pr_row(p, now, true))
                .collect();
        }
        let t = Typed::new(q);
        // 3.29.0: a GitHub link, browsed in Repos.
        let mut out: Vec<Row> = self.repo_row(q).into_iter().collect();
        out.extend((0..self.engines.len()).filter_map(|i| self.engine_row(i, q)));
        if let Load::Ready(tabs) = &self.tabs
            && self.running == Some(true)
        {
            out.extend(
                self.jumps_for(tabs, &t)
                    .iter()
                    .take(ROOT_MAX)
                    .map(|j| self.jump_row(j, true)),
            );
        }
        out.extend(
            self.marks_for(&t)
                .into_iter()
                .take(ROOT_MAX)
                .map(|(i, b)| self.mark_row(i, b, MARK_TAG.into())),
        );
        out.extend(
            self.prs_for(&t)
                .iter()
                .take(ROOT_MAX)
                .map(|p| self.pr_row(p, now, true)),
        );
        out
    }

    /// The bookmarks typed text matches (3.27.0; 3.28.0 by `fuzzy`), from
    /// the list read for this show: none while it is not in (loading,
    /// failed, never asked) or Ermine is not running.
    fn marks_for(&self, t: &Typed) -> Vec<(usize, &Bookmark)> {
        match &self.bookmarks {
            Load::Ready(m) if !t.is_empty() && self.running == Some(true) => ranked(
                t,
                m.iter()
                    .enumerate()
                    .filter(|(_, b)| t.hits(&mark_hay(b)))
                    .map(|(i, b)| (b.title.to_lowercase(), (i, b)))
                    .collect(),
            ),
            _ => Vec::new(),
        }
    }

    /// The jump rows `t` matches (all of them when nothing is typed).
    fn jumps_for<'a>(&self, tabs: &'a [Tab], t: &Typed) -> Vec<Jump<'a>> {
        let all = jumps(tabs);
        if t.is_empty() {
            return all;
        }
        ranked(
            t,
            all.into_iter()
                .filter(|j| t.hits(&j.hay()))
                .map(|j| (j.label.to_lowercase(), j))
                .collect(),
        )
    }

    /// Every cached pull request (each URL once, newest first) that `t`
    /// matches; nothing typed, all of them.
    fn prs_for(&self, t: &Typed) -> Vec<Pr> {
        let all = github::merge(self.slots.iter().map(|s| s.prs.as_slice()));
        ranked(
            t,
            all.into_iter()
                .filter(|p| t.hits_pr(p))
                .map(|p| (p.label().to_lowercase(), p))
                .collect(),
        )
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

    /// A jump row: `t2.2 Grafana · grafana.work`; at the right whether
    /// it is current, private, focused or has panes (at the main menu:
    /// `tab` or `pane`).
    fn jump_row(&self, j: &Jump, root: bool) -> Row {
        let tag = if root {
            if j.pane.is_some() { PANE_TAG } else { TAB_TAG }.to_string()
        } else {
            let mut tags = Vec::new();
            match j.pane {
                Some(p) if p.focused => tags.push("focused".to_string()),
                Some(_) => {}
                None => {
                    if j.tab.current {
                        tags.push("current".to_string());
                    }
                    if j.tab.private {
                        tags.push("private".to_string());
                    }
                    if j.tab.panes.len() > 1 {
                        tags.push(format!("{} panes", j.tab.panes.len()));
                    }
                }
            }
            tags.join(" · ")
        };
        Row::Node {
            source: SourceId::Browser,
            text: format!("{:<4} {}", j.label, j.place()),
            hint: String::new(),
            tag,
            id: j.id(),
            child: None,
            dim: false,
        }
    }

    /// A pull request's row: `owner/repo#812  title`, `author · 3h ·
    /// draft` at the right (`PR · …` at the main menu).
    fn pr_row(&self, p: &Pr, now: i64, root: bool) -> Row {
        let tag = github::tag(p, now);
        Row::Node {
            source: SourceId::Browser,
            text: format!("{}  {}", p.label(), p.title),
            hint: String::new(),
            tag: if root {
                format!("{PR_TAG} · {tag}")
            } else {
                tag
            },
            id: PR_ID | (p.number & 0xFFFF_FFFF),
            child: None,
            dim: false,
        }
    }

    /// `Browse owner/repo/path in Repos` for a GitHub link on the host
    /// typed (3.29.0): Enter opens Repos there (the panel reads the link
    /// from the field).
    fn repo_row(&self, q: &str) -> Option<Row> {
        let l = github::parse_link(q, &self.place.host)?;
        Some(self.node(
            &format!("Browse {} in Repos", l.label()),
            "Enter: see its files without cloning",
            REPO_ID,
            None,
        ))
    }

    /// A pull request row's repository and number (3.29.0: Ctrl+g opens
    /// its code in Repos).
    pub fn pr_of(&self, row: &Row) -> Option<(String, u64)> {
        let Row::Node {
            source: SourceId::Browser,
            id,
            text,
            child: None,
            ..
        } = row
        else {
            return None;
        };
        if *id == INFO_ID || id & PR_ID == 0 {
            return None;
        }
        let label = text.split("  ").next()?;
        let (repo, n) = label.rsplit_once('#')?;
        Some((repo.to_string(), n.parse().ok()?))
    }

    /// A pull request row's URL: the cached one, else built from the host.
    fn pr_url(&self, id: u64, text: &str) -> Option<String> {
        let label = text.split("  ").next()?;
        let (repo, n) = label.rsplit_once('#')?;
        let n: u64 = n.parse().ok()?;
        if n & 0xFFFF_FFFF != id & 0xFFFF_FFFF {
            return None;
        }
        let cached = self
            .slots
            .iter()
            .flat_map(|s| s.prs.iter())
            .find(|p| p.number == n && p.repo == repo)
            .map(|p| p.url.clone());
        Some(cached.unwrap_or_else(|| format!("https://{}/{repo}/pull/{n}", self.place.host)))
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
        self.dim(hint, INFO_ID)
    }

    /// A dim row (a note, `N more in …`, the start row).
    fn dim(&self, hint: &str, id: u64) -> Row {
        Row::Node {
            source: SourceId::Browser,
            text: String::new(),
            hint: hint.into(),
            tag: String::new(),
            id,
            child: None,
            dim: true,
        }
    }

    /// The tab section of the blank top: the jump rows, or why there are
    /// none.
    fn jump_section(&self) -> Vec<Row> {
        if !self.installed() {
            return vec![self.info(NOT_INSTALLED)];
        }
        if self.down() {
            return vec![self.dim(NOT_RUNNING, START_ID)];
        }
        match &self.tabs {
            Load::Idle | Load::Loading => vec![self.info("loading…")],
            Load::Failed(e) => vec![self.info(e)],
            Load::Ready(t) if t.is_empty() => vec![self.info("No tabs.")],
            Load::Ready(t) => jumps(t).iter().map(|j| self.jump_row(j, false)).collect(),
        }
    }

    /// The top with nothing typed (3.28.0): the jump rows, a separator,
    /// Pull requests, Bookmarks and New tab.
    fn blank_top(&self) -> Vec<Row> {
        let mut out = self.jump_section();
        out.push(self.info(SEPARATOR));
        let mut prs = self.node("Pull requests", PRS_HINT, PRS_ROW_ID, Some(TOP_PRS));
        if let Row::Node { tag, .. } = &mut prs {
            *tag = self.updated().unwrap_or_default();
        }
        out.push(prs);
        if self.installed() {
            let down = self.down();
            out.push(if down {
                self.node("Bookmarks", NOT_RUNNING, MARKS_ROW_ID, None)
            } else {
                self.node(
                    "Bookmarks",
                    "Ermine's bookmarks, by folder",
                    MARKS_ROW_ID,
                    Some(TOP_MARKS),
                )
            });
            out.push(self.node(
                "New tab",
                if down { NOT_RUNNING } else { OPEN_KEYS },
                NEW_TAB_ID,
                None,
            ));
        }
        out
    }

    /// `updated N min ago` for the newest answered list.
    fn updated(&self) -> Option<String> {
        let at = self.slots.iter().filter_map(|s| s.at).max()?;
        Some(github::updated_ago(at, Instant::now()))
    }

    /// The top level for `q`: nothing typed, `blank_top`. Typed, in order
    /// (3.28.0): the Jira rows and `Open: <q>` for an address, the tabs and
    /// panes it matches, the bookmarks (5, then how many more), the pull
    /// requests (5, then how many more), the engines' rows. A leading `pr`
    /// word: only the pull requests, every one the rest matches.
    fn top_rows(&self, q: &str) -> Vec<Row> {
        let q = q.trim();
        if q.is_empty() {
            return self.blank_top();
        }
        let now = github::now_secs();
        if let Some(rest) = pr_word(q) {
            let prs = self.prs_for(&Typed::new(rest));
            if prs.is_empty() {
                return vec![self.info(&self.no_prs())];
            }
            return prs.iter().map(|p| self.pr_row(p, now, false)).collect();
        }
        let t = Typed::new(q);
        // 3.35.0: a jump key's engine, before anything else.
        let prefer = self.prefer.filter(|&i| i < self.engines.len());
        let mut out: Vec<Row> = prefer
            .map(|i| self.engine_row(i, q).into_iter().collect())
            .unwrap_or_default();
        // 3.26.0: a Jira key or `@person` first.
        out.extend(self.jira_rows(q));
        if looks_url(q) && !is_jump_label(q) {
            out.push(self.node(&format!("Open: {q}"), self.open_hint(), OPEN_ID, None));
        }
        out.extend(self.repo_row(q));
        if let Load::Ready(tabs) = &self.tabs
            && !self.down()
        {
            out.extend(
                self.jumps_for(tabs, &t)
                    .iter()
                    .map(|j| self.jump_row(j, false)),
            );
        }
        // 3.27.0: the bookmarks it matches, their folder the tag, then
        // how many more Bookmarks has for it.
        let marks = self.marks_for(&t);
        for &(i, b) in marks.iter().take(TOP_MARKS_MAX) {
            out.push(self.mark_row(i, b, b.folder.clone()));
        }
        if marks.len() > TOP_MARKS_MAX {
            let more = format!("{} more in Bookmarks", marks.len() - TOP_MARKS_MAX);
            out.push(self.dim(&more, MORE_ID));
        }
        let prs = self.prs_for(&t);
        out.extend(
            prs.iter()
                .take(TOP_PRS_MAX)
                .map(|p| self.pr_row(p, now, false)),
        );
        if prs.len() > TOP_PRS_MAX {
            let more = format!("{} more in Pull requests", prs.len() - TOP_PRS_MAX);
            out.push(self.dim(&more, MORE_PRS_ID));
        }
        for i in (0..self.engines.len()).filter(|&i| Some(i) != prefer) {
            out.extend(self.engine_row(i, q));
        }
        out
    }

    /// Why typed text lists no pull requests.
    fn no_prs(&self) -> String {
        if self.slots.iter().any(|s| s.at.is_some()) {
            return "No matching pull requests.".into();
        }
        if self.gh_bin.is_none() {
            return GhError::Missing.row(&self.place.host);
        }
        match self.slots.iter().find_map(|s| s.error.as_ref()) {
            Some(e) => e.row(&self.place.host),
            None => "loading pull requests…".into(),
        }
    }

    /// Pull requests (3.28.0): its four lists; typed text, every cached
    /// pull request it matches.
    fn prs_rows(&self, q: &str) -> Vec<Row> {
        let q = pr_word(q).unwrap_or(q).trim();
        if !q.is_empty() {
            let now = github::now_secs();
            let prs = self.prs_for(&Typed::new(q));
            if prs.is_empty() {
                return vec![self.info(&self.no_prs())];
            }
            return prs.iter().map(|p| self.pr_row(p, now, false)).collect();
        }
        List::ALL
            .iter()
            .map(|&l| {
                let s = &self.slots[l.index()];
                if l == List::Orgs && self.orgs.is_empty() {
                    return self.node(l.label(), NO_ORGS, LIST_ID | l.index() as u64, None);
                }
                let mut r = self.node(
                    l.label(),
                    l.about(),
                    LIST_ID | l.index() as u64,
                    Some(l.index()),
                );
                if let Row::Node { tag, .. } = &mut r {
                    *tag = match (&s.at, s.busy, &s.error) {
                        (Some(_), _, _) => s.prs.len().to_string(),
                        (None, true, _) => "loading…".into(),
                        (None, false, Some(_)) => "!".into(),
                        (None, false, None) => String::new(),
                    };
                }
                r
            })
            .collect()
    }

    /// List `l`: its pull requests (typed text filters them), newest
    /// first, then when it was read; or why it has none.
    fn list_rows(&self, l: List, q: &str) -> Vec<Row> {
        let host = &self.place.host;
        if l == List::Orgs && self.orgs.is_empty() {
            return vec![self.info(&format!("No orgs: {NO_ORGS}"))];
        }
        let s = &self.slots[l.index()];
        let Some(at) = s.at else {
            return vec![match &s.error {
                Some(e) if !s.busy => self.info(&e.row(host)),
                _ => self.info("loading…"),
            }];
        };
        let now = github::now_secs();
        let t = Typed::new(pr_word(q).unwrap_or(q));
        let mut out: Vec<Row> = ranked(
            &t,
            s.prs
                .iter()
                .filter(|p| t.hits_pr(p))
                .map(|p| (p.label().to_lowercase(), p))
                .collect(),
        )
        .into_iter()
        .map(|p| self.pr_row(p, now, false))
        .collect();
        if out.is_empty() {
            let none = if !t.is_empty() {
                "No matches.".to_string()
            } else if l == List::Repos && self.clones.as_ref().is_some_and(Vec::is_empty) {
                let roots: Vec<String> = self
                    .place
                    .roots
                    .iter()
                    .map(|r| r.display().to_string())
                    .collect();
                format!(
                    "No clones of {host} repositories under {}",
                    roots.join(", ")
                )
            } else {
                "No open pull requests.".to_string()
            };
            out.push(self.info(&none));
        }
        // 3.32.0: a full list's search on GitHub, its pull requests the
        // list did not hold after the ones it did.
        let words = pr_word(q).unwrap_or(q).trim().to_string();
        let full = !words.is_empty() && s.prs.len() >= github::LIMIT.parse().unwrap_or(100);
        let searched = self
            .gh_search
            .as_ref()
            .filter(|g| full && g.list == l && g.words == words);
        if let Some(GhSearch {
            got: Some(Ok(found)),
            ..
        }) = searched
        {
            let held: std::collections::HashSet<&str> = s
                .prs
                .iter()
                .filter(|p| t.hits_pr(p))
                .map(|p| p.url.as_str())
                .collect();
            let more: Vec<&Pr> = found
                .iter()
                .filter(|p| !held.contains(p.url.as_str()))
                .collect();
            // What the list held matched nothing: GitHub's take its place.
            let none =
                |r: &Row| matches!(r, Row::Node { dim: true, hint, .. } if hint == "No matches.");
            if !more.is_empty() && out.iter().all(none) {
                out.clear();
            }
            out.extend(more.iter().map(|p| self.pr_row(p, now, false)));
            out.push(self.info(&match more.len() {
                0 => format!("GitHub found no more for \"{words}\""),
                n => format!("GitHub found {n} more for \"{words}\""),
            }));
        }
        let mut said = github::updated_ago(at, Instant::now());
        if s.busy {
            said.push_str(" · refreshing…");
        } else {
            said.push_str(" · Ctrl+r refreshes");
        }
        out.push(self.info(&said));
        if let Some(e) = &s.error {
            out.push(self.info(&format!("couldn't refresh: {}", e.row(host))));
        }
        match searched {
            Some(GhSearch { got: None, .. }) => {
                out.push(self.info(&format!("searching GitHub for \"{words}\"…")));
            }
            Some(GhSearch {
                got: Some(Err(e)), ..
            }) => out.push(self.info(&format!("couldn't search GitHub: {}", e.row(host)))),
            Some(_) => {}
            None if full => out.push(self.node(
                &format!("{GH_SEARCH_PRE}{words}\""),
                "",
                GH_SEARCH_ID | l.index() as u64,
                None,
            )),
            None => {}
        }
        out
    }

    /// Enter on `Search GitHub for "<words>"` in list `l` (3.32.0): that
    /// list's search on GitHub with the words, on a thread. Some(footer
    /// line) when nothing runs.
    pub fn search_github(&mut self, l: List, words: &str, wake: &Waker) -> Option<String> {
        let words = words.trim().to_string();
        if words.is_empty() {
            return None;
        }
        let Some(bin) = self.gh_bin.clone() else {
            return Some(GhError::Missing.row(&self.place.host));
        };
        let ask = github::Ask {
            gh: Some(github::Gh {
                bin,
                host: self.place.host.clone(),
            }),
            roots: self.place.roots.clone(),
            orgs: self.orgs.clone(),
        };
        let clones = self.clones.clone().unwrap_or_default();
        self.gh_search = Some(GhSearch {
            list: l,
            words: words.clone(),
            got: None,
        });
        let (tx, wake) = (self.tx.clone(), wake.clone());
        std::thread::spawn(move || {
            let r = github::search_list(&ask, l, &words, &clones);
            let _ = tx.send(Done::Searched(l, words, r));
            wake();
        });
        None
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
        let t = Typed::new(q);
        let mut out = Vec::new();
        // Typed text: every bookmark it matches, its folder as the tag.
        if !t.is_empty() {
            let hits: Vec<(String, usize)> = marks
                .iter()
                .enumerate()
                .filter(|(_, b)| t.hits(&mark_hay(b)))
                .map(|(i, b)| (b.title.to_lowercase(), i))
                .collect();
            for i in ranked(&t, hits) {
                out.push(self.mark_row(i, &marks[i], marks[i].folder.clone()));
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
                Done::Prs(l, r, clones) => {
                    let now = Instant::now();
                    let s = &mut self.slots[l.index()];
                    s.busy = false;
                    s.tried = Some(now);
                    match r {
                        Ok(prs) => {
                            s.prs = prs;
                            s.at = Some(now);
                            s.error = None;
                        }
                        Err(e) => s.error = Some(e),
                    }
                    if clones.is_some() {
                        self.clones = clones;
                    }
                }
                Done::Searched(l, words, r) => {
                    if let Some(g) = &mut self.gh_search
                        && g.list == l
                        && g.words == words
                    {
                        g.got = Some(r);
                    }
                }
                Done::Text(typed, r) => self.text_got(&typed, r),
                Done::Overview(typed, a) => self.text_overview(&typed, a),
                Done::Answers(typed, b) => self.text_answers(&typed, b),
                Done::TextEnded(typed) => self.text_ended(&typed),
                Done::Started(wait, r) => self.text_started(wait, r),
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

    /// Refresh `lists` that are `max` old or asked for (Ctrl+r), one after
    /// another on one thread, never per keystroke (3.28.0). Without `gh`
    /// each says so at once and nothing runs; Orgs without orgs is not
    /// asked.
    fn refresh(&mut self, lists: &[List], max: Duration, wake: &Waker) {
        let now = Instant::now();
        let due: Vec<List> = lists
            .iter()
            .copied()
            .filter(|l| *l != List::Orgs || !self.orgs.is_empty())
            .filter(|l| self.slots[l.index()].due(now, max))
            .collect();
        if due.is_empty() {
            return;
        }
        let Some(bin) = self.gh_bin.clone() else {
            for l in due {
                let s = &mut self.slots[l.index()];
                s.want = false;
                s.tried = Some(now);
                s.error = Some(GhError::Missing);
            }
            return;
        };
        for l in &due {
            let s = &mut self.slots[l.index()];
            s.busy = true;
            s.want = false;
        }
        let ask = github::Ask {
            gh: Some(github::Gh {
                bin,
                host: self.place.host.clone(),
            }),
            roots: self.place.roots.clone(),
            orgs: self.orgs.clone(),
        };
        let mut clones = self.clones.clone();
        let tx = self.tx.clone();
        let wake = wake.clone();
        std::thread::spawn(move || {
            for l in due {
                let r = github::fetch(&ask, l, &mut clones);
                let scanned = (l == List::Repos).then(|| clones.clone()).flatten();
                let _ = tx.send(Done::Prs(l, r, scanned));
                wake();
            }
        });
    }

    /// Ctrl+r in Pull requests (`list`: one list, None: all of them): now,
    /// and My repos scans the clones again.
    fn want(&mut self, list: Option<List>) {
        for l in List::ALL {
            if list.is_none_or(|x| x == l) {
                self.slots[l.index()].want = true;
                if l == List::Repos {
                    self.clones = None;
                }
            }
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
        id != INFO_ID
            && (id
                & (ENGINE_ID
                    | MARK_ID
                    | JIRA_ID
                    | PR_ID
                    | text::RESULT_ID
                    | text::SOURCE_ID
                    | text::BLOCK_ID)
                != 0
                || id == OPEN_ID
                || id == text::PAGE_ID
                || (id == NEW_TAB_ID && !self.down()))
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
        if id == INFO_ID || child.is_some() || id == MORE_ID || id == MORE_PRS_ID {
            return None;
        }
        let low = id & !KINDS;
        // 3.41.0: a search's text results, their overview and its sources.
        if let Some(op) = self.text_op(id, text, to) {
            return Some(op);
        }
        if id & ENGINE_ID != 0 {
            let i = low as usize;
            let e = self.engines.get(i)?;
            let (q, ask) = match text.strip_prefix(&format!("Search {}: ", e.name)) {
                Some(q) => (q, false),
                None => (
                    text.strip_prefix(&format!("{} {}: ", text::ASK, e.name))?,
                    true,
                ),
            };
            // Enter with text results on: the results level (`Ask`: the
            // question, `?` first again in the field).
            if to == Where::Tab && self.text_ready(i) && !q.trim().is_empty() {
                let typed = if ask {
                    format!("?{}", q.trim())
                } else {
                    q.trim().to_string()
                };
                return Some(Op::Results { engine: i, typed });
            }
            return Some(match search_url(&e.url, q) {
                Some(url) => self.page(to, Op::Search { url, to }),
                None => Op::Say(format!("type what to search {} for", e.name)),
            });
        }
        if id & JIRA_ID != 0 {
            let url = self.jira_url(id, text)?;
            return Some(self.page(to, Op::Jira { url, to }));
        }
        if id & PR_ID != 0 {
            let url = self.pr_url(id, text)?;
            return Some(self.page(to, Op::Pr { url, to }));
        }
        if id & GH_SEARCH_ID != 0 {
            let words = text.strip_prefix(GH_SEARCH_PRE)?.strip_suffix('"')?;
            return Some(Op::SearchGithub {
                list: List::at(low as usize)?,
                words: words.to_string(),
            });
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
        // Tabs and panes: Enter only.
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
        match id {
            START_ID => Some(Op::Start),
            NEW_TAB_ID | MARKS_ROW_ID if self.down() => Some(Op::Start),
            NEW_TAB_ID => Some(match to {
                Where::Tab => Op::NewTab,
                Where::Pane => Op::NewPane,
                Where::Private => Op::NewPrivate,
            }),
            _ => None,
        }
    }

    /// The footer's keys for `row`: the three on a row that opens a page.
    pub fn keys(&self, row: Option<&Row>) -> Vec<String> {
        // 3.29.0: a pull request's code, in Repos.
        let code = row
            .and_then(|r| self.pr_of(r))
            .map(|_| format!("{}g browse its code", crate::platform::MOD_LABEL));
        let mut v = self.row_keys(row);
        v.extend(code);
        v
    }

    fn row_keys(&self, row: Option<&Row>) -> Vec<String> {
        if let Some(keys) = row.and_then(|r| self.text_keys(r)) {
            return keys;
        }
        match row {
            Some(Row::Node { id: REPO_ID, .. }) => vec!["Enter browse in Repos".into()],
            Some(Row::Node { id, .. }) if *id != INFO_ID && *id & GH_SEARCH_ID != 0 => {
                vec!["Enter search GitHub".into()]
            }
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
            }) if *id != INFO_ID && *id & (TAB_ID | PANE_ID) != 0 => {
                vec!["Enter go to it".into()]
            }
            Some(Row::Node { id: START_ID, .. }) => vec!["Enter start Ermine".into()],
            Some(Row::Node { child: Some(_), .. })
            | Some(Row::Node { id: MORE_ID, .. })
            | Some(Row::Node {
                id: MORE_PRS_ID, ..
            }) => {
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
            } => Action::Descend(*c),
            // 3.27.0: `N more in Bookmarks`: Bookmarks, searched for the
            // same text; 3.28.0 the same for Pull requests.
            Row::Node {
                source: SourceId::Browser,
                id: MORE_ID,
                ..
            } if self.top_at(TOP_MARKS).is_some() => Action::DescendSearching(TOP_MARKS),
            Row::Node {
                source: SourceId::Browser,
                id: MORE_PRS_ID,
                ..
            } => Action::DescendSearching(TOP_PRS),
            Row::Node {
                source: SourceId::Browser,
                id: REPO_ID,
                ..
            } => Action::Repos(super::repos::Op::OpenTyped),
            // 3.41.0: the overview's card: the whole answer.
            Row::Node {
                source: SourceId::Browser,
                id,
                ..
            } if text::is_answer_row(*id) => Action::Detail(text::ANSWER_ID),
            _ => self
                .op(row, Where::Tab)
                .map_or(Action::Nothing, Action::Browser),
        }
    }

    fn detail(&self, id: u64) -> Option<super::Detail> {
        if id == text::ANSWER_ID {
            self.answer_detail()
        } else {
            None
        }
    }

    fn search_tip(&self, path: &[usize]) -> Option<&'static str> {
        (path.first().and_then(|&i| self.top_at(i)) == Some(Top::Results)).then_some(text::TIP)
    }

    fn on_hide(&mut self) {
        self.text_drop();
    }

    fn is_tree(&self) -> bool {
        true
    }

    fn rows_at(&self, path: &[usize], _section: usize, query: &str) -> Vec<Row> {
        let Some((&first, below)) = path.split_first() else {
            return self.top_rows(query);
        };
        match self.top_at(first) {
            Some(Top::Prs) => match below.first().and_then(|&k| List::at(k)) {
                Some(l) => self.list_rows(l, query),
                None => self.prs_rows(query),
            },
            Some(Top::Bookmarks) => self.bookmark_rows(below, query),
            Some(Top::Results) => self.text_rows(query),
            None => Vec::new(),
        }
    }

    fn crumbs(&self, path: &[usize]) -> Vec<String> {
        let mut v = vec![NAME.to_string()];
        if let Some((&first, below)) = path.split_first() {
            match self.top_at(first) {
                Some(Top::Prs) => {
                    v.push("Pull requests".into());
                    if let Some(l) = below.first().and_then(|&k| List::at(k)) {
                        v.push(l.label().into());
                    }
                }
                Some(Top::Bookmarks) => {
                    v.push("Bookmarks".into());
                    if let Some(f) = self.folder_at(below) {
                        v.extend(f.split('/').filter(|s| !s.is_empty()).map(str::to_string));
                    }
                }
                Some(Top::Results) => v.push(self.text_crumb()),
                None => {}
            }
        }
        v
    }

    /// Entered: whether Ermine listens is asked (a connect to its socket:
    /// no process). A read of the features that failed is tried again;
    /// one that answered is kept for the run. 3.27.0: the bookmarks, and
    /// 3.28.0 the tabs, are kept for the show (`on_show` drops them): what
    /// the main menu read is what Browser lists.
    fn on_open(&mut self) {
        self.receive();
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
    /// (`--json version`); 3.28.0 its tabs and bookmarks once per show,
    /// and the pull request lists that are stale, on a thread.
    fn visit(&mut self, path: &[usize], query: &str, wake: &Waker) {
        self.receive();
        // 3.41.0: the results level searches what the field holds.
        if path.first().and_then(|&i| self.top_at(i)) == Some(Top::Results) {
            self.drive_text(query, wake);
            return;
        }
        let Some(&first) = path.first() else {
            self.ask_jira(wake);
            if self.running == Some(true) {
                if self.tabs == Load::Idle {
                    self.ask_tabs(wake);
                }
                // 3.27.0: the bookmarks typed text lists, once per show.
                if self.bookmarks == Load::Idle {
                    self.ask_marks(wake);
                }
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
            self.refresh(&List::ALL, github::FRESH, wake);
            return;
        };
        match self.top_at(first) {
            Some(Top::Prs) => match path.get(1).and_then(|&k| List::at(k)) {
                Some(l) => self.refresh(&[l], github::FRESH, wake),
                None => self.refresh(&List::ALL, github::FRESH, wake),
            },
            Some(Top::Bookmarks) if self.bookmarks == Load::Idle => self.ask_marks(wake),
            _ => {}
        }
    }

    /// 3.27.0: the main menu's search lists bookmarks too; 3.28.0 tabs and
    /// pull requests. Once per show, whether Ermine listens (a connect, no
    /// process); running, its tabs and bookmarks, once. Mine and Review
    /// are refreshed when they are 15 minutes old. Never per keystroke.
    fn visit_root(&mut self, _query: &str, wake: &Waker) {
        self.receive();
        if !self.probed && self.installed() {
            self.running = Some((self.probe)());
            self.probed = true;
        }
        if self.running == Some(true) {
            if self.tabs == Load::Idle {
                self.ask_tabs(wake);
            }
            if self.bookmarks == Load::Idle {
                self.ask_marks(wake);
            }
        }
        self.refresh(&[List::Mine, List::Review], github::ROOT_STALE, wake);
    }

    fn reload(&mut self, path: &[usize]) {
        match path.split_first() {
            None => {
                self.tabs = Load::Idle;
                self.bookmarks = Load::Idle;
            }
            Some((&first, below)) => match self.top_at(first) {
                Some(Top::Prs) => self.want(below.first().and_then(|&k| List::at(k))),
                Some(Top::Bookmarks) => self.bookmarks = Load::Idle,
                Some(Top::Results) => self.text_again(),
                None => {}
            },
        }
    }

    fn take_status(&mut self) -> Option<String> {
        (!self.status.is_empty()).then(|| self.status.remove(0))
    }
}

impl BrowserSource {
    /// `ermine-cli --json tabs` on a thread (3.28.0: the jump rows).
    fn ask_tabs(&mut self, wake: &Waker) {
        if self.cli.is_none() {
            return;
        }
        self.tabs = Load::Loading;
        self.spawn(wake, args(&["--json", "tabs"]), |c| {
            Done::Tabs(match c {
                Called::Ok(out) => parse_tabs(&out).map_err(Called::Failed),
                e => Err(e),
            })
        });
    }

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
        /// `--json tabs`' answer (3.28.0; the 2.0 fixture by default).
        pub tabs: Mutex<String>,
        /// 3.41.0: `call search.results` and `call search.summary`'s
        /// answers; Some also adds `search-results` to `--json version`'s
        /// features. None: an Ermine without them.
        pub search: Mutex<Option<(String, String)>>,
        /// Ermine's hidden start: `--json version` names `hidden-start` and
        /// says `"hidden": true` (the Ermine Pluck started for a search).
        pub hidden_start: AtomicBool,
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
                ["--json", "tabs"] => self.tabs.lock().unwrap().clone(),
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
                ["--json", "version"]
                    if self
                        .hidden_start
                        .load(std::sync::atomic::Ordering::Relaxed) =>
                {
                    r#"{"ermine":"3.10.0","features":["private-tabs","single-window","search-results","hidden-start"],"hidden":true}"#
                        .to_string()
                }
                ["--json", "version"] if self.search.lock().unwrap().is_some() => {
                    r#"{"ermine":"3.9.0","features":["private-tabs","single-window","search-results"]}"#
                        .to_string()
                }
                ["--json", "version"] => {
                    if self.private_tabs.load(std::sync::atomic::Ordering::Relaxed) {
                        VERSION_FEATURES.to_string()
                    } else {
                        VERSION_OLD.to_string()
                    }
                }
                ["call", "search.results", _] => match self.search.lock().unwrap().clone() {
                    Some((r, _)) => r,
                    None => {
                        return (
                            Some(1),
                            Err(Failure::Exit("ermine-cli: unknown method search.results".into())),
                        );
                    }
                },
                ["call", "search.summary", _] => {
                    self.search.lock().unwrap().clone().map(|s| s.1).unwrap_or_default()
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
        /// Run on each start (the fake Ermine comes up).
        pub then: Mutex<Option<Box<dyn Fn() + Send>>>,
    }

    impl Starter for FakeStart {
        fn start(&self, program: &Path, args: &[String]) -> Result<(), String> {
            self.started
                .lock()
                .unwrap()
                .push((program.to_path_buf(), args.to_vec()));
            if let Some(f) = self.then.lock().unwrap().as_ref() {
                f();
            }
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
            tabs: Mutex::new(TABS.to_string()),
            search: Mutex::new(None),
            hidden_start: AtomicBool::new(false),
        });
        let start = Arc::new(FakeStart::default());
        // The probe (a connect) follows the fake's `down`.
        let c = cli.clone();
        let b = BrowserSource::with(
            Some(found()),
            Some(cli.clone() as Arc<dyn Runner>),
            start.clone(),
            Arc::new(move || !c.down.load(std::sync::atomic::Ordering::Relaxed)),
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

    /// Bookmarks' place below the top (3.28.0: a child index, not its
    /// row's).
    const MARKS: usize = TOP_MARKS;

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
        // Every row of every level, every key (3.28.0: the jump rows at the
        // top, Pull requests and its lists, Bookmarks).
        b.on_open();
        settle(&mut b, &[]);
        settle(&mut b, &[MARKS]);
        let levels = [
            vec![],
            vec![MARKS],
            vec![TOP_PRS],
            vec![TOP_PRS, 0],
            vec![TOP_PRS, 3],
        ];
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
        let allowed = [vec![":open", "-p"]];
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
        assert!(
            calls.iter().any(|c| c == &["focus", "id:3"]),
            "a jump row ran"
        );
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
        settle(&mut b, &[]);
        // Typing at the top filters what was listed: no new call.
        let wake: Waker = Arc::new(|| {});
        for q in ["d", "do", "doc"] {
            b.visit(&[], q, &wake);
        }
        // 3.28.0: the jump rows, labelled as Ermine's :jump labels them.
        let rows = b.rows_at(&[], 0, "");
        assert_eq!(
            texts(&rows)[..5],
            [
                "t1   Example Docs · docs.example.com",
                "t2   Issue 42 · tracker.example.org",
                "t2.1 Issue 42 · tracker.example.org",
                "t2.2 Build log · ci.example.org",
                "t3   Start page · start.example.net",
            ]
        );
        assert_eq!(b.op(&rows[0], Where::Tab), Some(Op::FocusTab(3)));
        assert_eq!(b.op(&rows[3], Where::Tab), Some(Op::FocusPane(9)));
        b.driver().run(&Op::FocusTab(3)).unwrap();
        b.driver().run(&Op::FocusPane(9)).unwrap();
        let marks = MARKS;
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
        // Set up or not, Confluence has no row of its own: Settings ›
        // Browser says how.
        for engines in [vec![Engine::google()], b.engines.clone()] {
            b.set_engines(&engines);
            assert!(
                !texts(&b.rows_at(&[], 0, ""))
                    .iter()
                    .any(|t| t.contains("Confluence"))
            );
        }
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
    fn the_blank_top_is_the_jump_list_then_pull_requests_bookmarks_and_new_tab() {
        let (mut b, _, _) = fake(false);
        b.set_engines(&with_confluence(
            &[Engine::google()],
            "https://wiki.work.example/dosearchsite.action?queryString={}",
        ));
        b.on_show();
        b.on_open();
        // Before the tabs are in: one loading row, so the panel opens at
        // once (sized by `top_len_on_show`).
        let rows = b.rows_at(&[], 0, "");
        assert_eq!(
            hints(&rows),
            [
                (String::new(), "loading…".to_string()),
                (String::new(), SEPARATOR.into()),
                ("Pull requests".into(), PRS_HINT.into()),
                ("Bookmarks".into(), "Ermine's bookmarks, by folder".into()),
                ("New tab".into(), OPEN_KEYS.into()),
            ]
        );
        assert_eq!(b.search_hint(), TOP_HINT);
        assert_eq!(
            TOP_HINT,
            "type: tabs, bookmarks, PRs, PROJ-12, @user, words"
        );
        settle(&mut b, &[]);
        let t = texts(&b.rows_at(&[], 0, ""));
        assert_eq!(
            t[5..],
            [
                format!("({SEPARATOR})"),
                "Pull requests".into(),
                "Bookmarks".into(),
                "New tab".into()
            ]
        );
        // Pull requests and Bookmarks open their levels.
        let prs = row(&b, &[], "", "Pull requests");
        assert_eq!(b.activate(&prs), Action::Descend(TOP_PRS));
        assert_eq!(b.crumbs(&[TOP_PRS]), ["Browser", "Pull requests"]);
        assert_eq!(
            b.crumbs(&[TOP_PRS, 1]),
            ["Browser", "Pull requests", "Waiting on my review"]
        );
        let marks = row(&b, &[], "", "Bookmarks");
        assert_eq!(b.activate(&marks), Action::Descend(MARKS));
        // Gone (3.28.0): Tabs (the top is the tabs now), Extensions and
        // Help; and every row 3.23.0 dropped stays gone.
        for gone in [
            "Tabs",
            "Extensions",
            "Help",
            "Search Google…",
            "Search Confluence…",
            "Set up Confluence search",
            "Open URL or search…",
            "New pane",
            "New window",
            "Private window",
        ] {
            assert!(!t.contains(&gone.to_string()), "{gone} in {t:?}");
        }
        // Without Ermine: its note, the separator, Pull requests.
        let (b, _) = absent();
        assert_eq!(
            texts(&b.rows_at(&[], 0, "")),
            [
                format!("({NOT_INSTALLED})"),
                format!("({SEPARATOR})"),
                "Pull requests".into()
            ]
        );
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
        // 3.28.0: the top's own rows are not searched.
        assert_eq!(
            texts(&b.rows_at(&[], 0, "tab")),
            ["Search Google: tab", "Search Confluence: tab"]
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
                    let marks = MARKS;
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
        let marks = MARKS;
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
        assert_eq!(
            b.keys(Some(&row(&b, &[], "", "Pull requests"))),
            ["Enter open"]
        );
        assert_eq!(b.keys(Some(&row(&b, &[], "", "Bookmarks"))), ["Enter open"]);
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
    fn jump_rows_take_enter_only_and_a_private_tab_says_so() {
        let (mut b, cli, _) = fake(false);
        b.on_open();
        b.tabs = Load::Ready(parse_tabs(TABS_PRIVATE).unwrap());
        let rows: Vec<Row> = b.rows_at(&[], 0, "").into_iter().take(2).collect();
        assert_eq!(
            texts(&rows),
            [
                "t1   Example Docs · docs.example.com",
                "t2   Bank · bank.example.com"
            ]
        );
        assert_eq!(tags(&rows), ["current", "private"]);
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
        // Saying so ran nothing.
        assert!(!cli.calls.lock().unwrap().iter().any(|c| c[0] == "focus"));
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
            argv(&[
                &["--json", "bookmarks"],
                &["--json", "tabs"],
                &["--json", "version"]
            ]),
            "the features once, the tabs and bookmarks once, nothing per key"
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
        // The probe on entering (a connect, no process) says so too: the
        // tab section is one row that starts it (3.28.0), and Pull
        // requests still opens (it needs no Ermine).
        b.on_open();
        let rows = b.rows_at(&[], 0, "");
        assert_eq!(
            texts(&rows),
            [
                format!("({NOT_RUNNING})"),
                format!("({SEPARATOR})"),
                "Pull requests".into(),
                "Bookmarks".into(),
                "New tab".into()
            ]
        );
        assert_eq!(NOT_RUNNING, "Ermine isn't running · Enter starts it");
        for to in Where::ALL {
            assert_eq!(b.op(&rows[0], to), Some(Op::Start), "{to:?}");
        }
        assert_eq!(b.activate(&rows[0]), Action::Browser(Op::Start));
        assert_eq!(b.keys(Some(&rows[0])), ["Enter start Ermine"]);
        assert_eq!(b.activate(&rows[2]), Action::Descend(TOP_PRS));
        let new_tab = &rows[4];
        assert!(matches!(new_tab, Row::Node { hint, .. } if hint == NOT_RUNNING));
        for to in Where::ALL {
            assert_eq!(b.op(new_tab, to), Some(Op::Start), "{to:?}");
        }
        let marks = &rows[3];
        assert!(matches!(marks, Row::Node { hint, child: None, .. } if hint == NOT_RUNNING));
        assert_eq!(b.activate(marks), Action::Browser(Op::Start));
        b.driver().run(&Op::Start).unwrap();
        assert_eq!(
            start.started.lock().unwrap()[1].1,
            Vec::<String>::new(),
            "bare"
        );
        // No features, tabs or bookmarks read while it is down, and typing
        // never starts it; Ctrl+Enter on a page says to start it first, and
        // nothing runs.
        let wake: Waker = Arc::new(|| {});
        let n = cli.calls.lock().unwrap().len();
        for q in ["", "a", "ab", "t1"] {
            b.visit(&[], q, &wake);
            let _ = b.rows_at(&[], 0, q);
        }
        assert_eq!(cli.calls.lock().unwrap().len(), n);
        assert_eq!(start.started.lock().unwrap().len(), 2);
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
        assert_eq!(
            all,
            [
                format!("({NOT_INSTALLED})"),
                format!("({SEPARATOR})"),
                "Pull requests".into()
            ]
        );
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
                assert_eq!(p, Path::new(crate::command::OPENER));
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

    /// Ermine's folder, socket and extras.toml are in
    /// `~/.klugutils/data/ermine` whether or not it exists, never in
    /// `~/.ermine`; `ERMINE_DIR` and `ERMINE_RPC_SOCKET` still win.
    #[test]
    fn ermine_is_found_in_data_ermine_never_in_dot_ermine() {
        use klug_paths::MapEnv;
        let t = std::env::temp_dir().join(format!("pluck-test-{}-ermine-dir", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        let home = t.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let env = MapEnv::new()
            .with_var("HOME", &home)
            .with_var("XDG_RUNTIME_DIR", t.join("run"));
        let sock = |dir: &Path| {
            t.join("run")
                .join(format!("ermine-{}", user_id()))
                .join(format!(
                    "{:016x}.sock",
                    fnv1a64(dir.to_string_lossy().as_bytes())
                ))
        };
        let no_temp = || None;
        let new = home.join(".klugutils/data/ermine");
        // Only the old folder there: still the new one.
        std::fs::create_dir_all(home.join(".ermine")).unwrap();
        assert_eq!(ermine_dir_in(&env), Some(new.clone()));
        assert_eq!(socket_path_in(&env, no_temp), Some(sock(&new)));
        std::fs::create_dir_all(&new).unwrap();
        assert_eq!(ermine_dir_in(&env), Some(new.clone()));
        assert_eq!(socket_path_in(&env, no_temp), Some(sock(&new)));
        assert_eq!(
            github::extras_path(&ermine_dir_in(&env).unwrap()),
            new.join("extras.toml")
        );
        // Ermine's own overrides win; an empty ERMINE_DIR is unset.
        let mine = env.clone().with_var("ERMINE_DIR", "/x/e");
        assert_eq!(
            socket_path_in(&mine, no_temp),
            Some(sock(Path::new("/x/e")))
        );
        let empty = env.clone().with_var("ERMINE_DIR", "");
        assert_eq!(ermine_dir_in(&empty), Some(new));
        let fixed = env.clone().with_var("ERMINE_RPC_SOCKET", "/x/s.sock");
        assert_eq!(socket_path_in(&fixed, no_temp), Some("/x/s.sock".into()));
        let _ = std::fs::remove_dir_all(&t);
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
            [(
                PathBuf::from(crate::command::OPENER),
                vec![issue.to_string()]
            )]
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
            argv(&[
                &["--json", "bookmarks"],
                &["--json", "tabs"],
                &["--json", "version"]
            ]),
            "Ermine: the features once, the tabs and bookmarks once, nothing per key"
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
        // No tabs: the bookmarks alone (the jump rows have their tests).
        *cli.tabs.lock().unwrap() = "[]".into();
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
        let marks = MARKS;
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
            [
                "(No tabs.)".to_string(),
                format!("({SEPARATOR})"),
                "Pull requests".into(),
                "Bookmarks".into(),
                "New tab".into()
            ]
        );
        assert_eq!(mark_calls(&cli), 1);
    }

    #[test]
    fn the_root_search_lists_three_bookmarks_at_most_after_the_engines() {
        let (mut b, cli, _) = fake(false);
        *cli.bookmarks.lock().unwrap() = Ok(many_marks());
        *cli.tabs.lock().unwrap() = "[]".into();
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
        let marks = MARKS;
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
            let marks = MARKS;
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

    // ───────── 3.28.0: the jump list, fuzzy, pull requests ─────────

    /// Two windows, a tab of three panes (spec, not a live read).
    const TWO_WINDOWS: &str = include_str!("testdata/ermine-spec-tabs-two-windows.json");
    /// gh 2.92.0's `search prs --json` shape (`github.rs`).
    const PRS: &str = include_str!("testdata/gh-2.92-search-prs.json");

    /// The top once the tabs (`--json tabs`' answer) and bookmarks are in.
    fn jump_top(tabs: &str) -> (BrowserSource, Arc<FakeCli>) {
        let (mut b, cli, _) = fake(false);
        *cli.tabs.lock().unwrap() = tabs.into();
        b.on_show();
        b.on_open();
        settle(&mut b, &[]);
        settle_marks(&mut b, false);
        (b, cli)
    }

    /// `n` pull requests titled `docs page <i>`, newest first, as gh's
    /// JSON.
    fn many_prs(n: u64) -> String {
        let v: Vec<serde_json::Value> = (1..=n)
            .map(|i| {
                serde_json::json!({
                    "author": {"login": "dana"},
                    "isDraft": false,
                    "number": 900 + i,
                    "repository": {"name": "site", "nameWithOwner": "acme/site"},
                    "title": format!("docs page {i}"),
                    // (3.32.0: a list of 100 shares the 1st past the 29th.)
                    "updatedAt": format!("2026-11-{:02}T10:00:00Z", 30u64.saturating_sub(i).max(1)),
                    "url": format!("https://github.com/acme/site/pull/{}", 900 + i),
                })
            })
            .collect();
        serde_json::Value::Array(v).to_string()
    }

    /// Mine answered with `json`, just now.
    fn with_prs(b: &mut BrowserSource, json: &str) {
        let s = &mut b.slots[List::Mine.index()];
        s.prs = github::parse_prs(json).unwrap();
        s.at = Some(Instant::now());
        s.tried = s.at;
    }

    #[test]
    fn jump_labels_are_ermines_and_enter_on_a_pane_focuses_it() {
        let (b, cli) = jump_top(TWO_WINDOWS);
        let rows = b.rows_at(&[], 0, "");
        assert_eq!(
            texts(&rows)[..6],
            [
                "t1   Jira board · work.atlassian.net",
                "t2   PR #812 fix retry · github.com",
                "t2.1 PR #812 fix retry · github.com",
                "t2.2 Grafana · grafana.work.example",
                "t2.3 CI · ci.example.org",
                "w4:t1 Example Docs · docs.example.com",
            ]
        );
        assert_eq!(tags(&rows)[..3], ["current", "3 panes", "focused"]);
        let labels: Vec<String> = jumps(&parse_tabs(TWO_WINDOWS).unwrap())
            .into_iter()
            .map(|j| j.label)
            .collect();
        assert_eq!(labels, ["t1", "t2", "t2.1", "t2.2", "t2.3", "w4:t1"]);
        // Enter on a pane: the old Tabs rows' focus (`pane-focus N`); on a
        // tab of the other window, `focus id:N` (Ermine raises it).
        assert_eq!(b.op(&rows[3], Where::Tab), Some(Op::FocusPane(9)));
        assert_eq!(b.op(&rows[5], Where::Tab), Some(Op::FocusTab(12)));
        assert_eq!(b.keys(Some(&rows[3])), ["Enter go to it"]);
        b.driver()
            .run(&b.op(&rows[3], Where::Tab).unwrap())
            .unwrap();
        b.driver()
            .run(&b.op(&rows[5], Where::Tab).unwrap())
            .unwrap();
        let calls = cli.calls.lock().unwrap().clone();
        assert!(
            calls.contains(&argv(&[&["pane-focus", "9"]])[0]),
            "{calls:?}"
        );
        assert!(
            calls.contains(&argv(&[&["focus", "id:12"]])[0]),
            "{calls:?}"
        );
        // Typed: every tab and pane it matches, before the engines; a label
        // typed is no address.
        assert_eq!(
            texts(&b.rows_at(&[], 0, "grafana")),
            [
                "t2.2 Grafana · grafana.work.example",
                "Search Google: grafana"
            ]
        );
        assert_eq!(
            texts(&b.rows_at(&[], 0, "t2.3")),
            ["t2.3 CI · ci.example.org", "Search Google: t2.3"]
        );
        assert_eq!(
            texts(&b.rows_at(&[], 0, "w4")),
            ["w4:t1 Example Docs · docs.example.com", "Search Google: w4"]
        );
    }

    #[test]
    fn the_main_menu_lists_three_tabs_three_bookmarks_and_three_prs_at_most() {
        let (mut b, cli, _) = fake(false);
        *cli.tabs.lock().unwrap() = TWO_WINDOWS.into();
        b.on_show();
        settle_marks(&mut b, true);
        let t = Instant::now();
        let wake: Waker = Arc::new(|| {});
        while !matches!(b.tabs, Load::Ready(_)) && t.elapsed() < Duration::from_secs(2) {
            b.visit_root("", &wake);
            std::thread::sleep(Duration::from_millis(5));
        }
        let rows = b.root_rows("example");
        assert_eq!(
            texts(&rows),
            [
                "Search Google: example",
                "t2.2 Grafana · grafana.work.example",
                "t2.3 CI · ci.example.org",
                "w4:t1 Example Docs · docs.example.com",
                "Example home · www.example.com",
                "Tracker · tracker.example.org",
                "Team space · wiki.work.example",
            ]
        );
        assert_eq!(
            tags(&rows)[1..],
            [PANE_TAG, PANE_TAG, TAB_TAG, MARK_TAG, MARK_TAG, MARK_TAG]
        );
        // Every tab matches `https`: three.
        assert_eq!(
            tags(&b.root_rows("https"))
                .iter()
                .filter(|t| *t == TAB_TAG || *t == PANE_TAG)
                .count(),
            3
        );
        // Pull requests: three, tagged PR; the `pr` word lists them alone.
        with_prs(&mut b, &many_prs(8));
        let rows = b.root_rows("docs page");
        let pr_rows: Vec<String> = texts(&rows)
            .into_iter()
            .filter(|t| t.starts_with("acme/site#"))
            .collect();
        assert_eq!(
            pr_rows,
            [
                "acme/site#901  docs page 1",
                "acme/site#902  docs page 2",
                "acme/site#903  docs page 3"
            ]
        );
        assert!(tags(&rows).last().unwrap().starts_with("PR · dana · "));
        assert_eq!(
            texts(&b.root_rows("pr page 8")),
            ["acme/site#908  docs page 8"]
        );
        // Enter on one opens it; the three keys.
        let r = &b.root_rows("pr page 8")[0];
        assert_eq!(
            b.activate(r),
            Action::Browser(Op::Pr {
                url: "https://github.com/acme/site/pull/908".into(),
                to: Where::Tab
            })
        );
        assert_eq!(b.keys(Some(r)).len(), 4, "and 3.29.0's Ctrl+g");
    }

    #[test]
    fn fuzzy_takes_each_word_in_order_and_ranks_a_label_prefix_first() {
        let t = Typed::new("work board");
        assert!(t.hits(&mark_hay(&Bookmark {
            url: "https://jira.work.example/secure/board".into(),
            title: "Board".into(),
            folder: "Work/Jira".into(),
        })));
        assert!(!t.hits(&mark_hay(&Bookmark {
            url: "https://x.example/w".into(),
            title: "Work".into(),
            folder: "Board".into(),
        })));
        // At the top: Bookmarks' search too.
        let (mut b, cli, _) = fake(false);
        *cli.tabs.lock().unwrap() = "[]".into();
        *cli.bookmarks.lock().unwrap() = Ok(r#"[
            {"url": "https://x.example/w", "title": "Work", "folder": "Board"},
            {"url": "https://jira.work.example/secure/board", "title": "Board", "folder": "Work/Jira"},
            {"url": "https://wiki.work.example/retry", "title": "API retry rules", "folder": ""},
            {"url": "https://wiki.work.example/r", "title": "Retry budget", "folder": ""}
        ]"#
        .into());
        b.on_show();
        b.on_open();
        settle_marks(&mut b, false);
        assert_eq!(
            texts(&b.rows_at(&[], 0, "work board")),
            ["Board · jira.work.example", "Search Google: work board"]
        );
        assert_eq!(
            texts(&b.rows_at(&[MARKS], 0, "work board")),
            ["Board · jira.work.example"]
        );
        // `retry` starts `Retry budget`'s name: first, though listed after.
        assert_eq!(
            texts(&b.rows_at(&[], 0, "retry"))[..2],
            [
                "Retry budget · wiki.work.example",
                "API retry rules · wiki.work.example"
            ]
        );
        // `#812` is pull request 812, not 8120 or a title holding 812.
        let mut prs: Vec<Pr> = github::parse_prs(PRS).unwrap();
        prs.push(Pr {
            number: 8120,
            title: "after 812".into(),
            url: "https://github.com/acme/api/pull/8120".into(),
            ..prs[0].clone()
        });
        let t = Typed::new("#812");
        let hit: Vec<u64> = prs
            .iter()
            .filter(|p| t.hits_pr(p))
            .map(|p| p.number)
            .collect();
        assert_eq!(hit, [812]);
        let t = Typed::new("acme retry");
        let hit: Vec<u64> = prs
            .iter()
            .filter(|p| t.hits_pr(p))
            .map(|p| p.number)
            .collect();
        assert_eq!(hit, [812, 790]);
        assert!(Typed::new("dana").hits_pr(&prs[0]), "the author");
        with_prs(&mut b, PRS);
        assert_eq!(
            texts(&b.rows_at(&[], 0, "#812")),
            ["acme/api#812  fix retry on 502", "Search Google: #812"]
        );
    }

    #[test]
    fn a_leading_pr_word_lists_only_pull_requests_and_a_jira_key_is_not_one() {
        assert_eq!(pr_word("pr"), Some(""));
        assert_eq!(pr_word("PRS"), Some(""));
        assert_eq!(pr_word(" PR  retry "), Some("retry"));
        for q in ["prab-21", "PRAB-21", "print", "prs-1", "p r", ""] {
            assert_eq!(pr_word(q), None, "{q}");
        }
        let (mut b, _, _) = fake(false);
        b.set_jira("https://jira.work.example");
        with_prs(&mut b, PRS);
        assert_eq!(
            texts(&b.rows_at(&[], 0, "pr")),
            [
                "acme/api#812  fix retry on 502",
                "acme/web#77  draft: new login page",
                "octo/tools#3  chore(deps): bump serde",
                "acme/api#790  bump the retry budget",
            ]
        );
        assert_eq!(
            texts(&b.rows_at(&[], 0, "PR retry")),
            [
                "acme/api#812  fix retry on 502",
                "acme/api#790  bump the retry budget"
            ]
        );
        assert_eq!(
            texts(&b.rows_at(&[], 0, "pr nothing-like-it")),
            ["(No matching pull requests.)"]
        );
        // A Jira key that starts with pr: Jira's.
        let rows = texts(&b.rows_at(&[], 0, "prab-21"));
        assert_eq!(rows[0], "Open PRAB-21 in Jira");
        assert!(!rows.iter().any(|t| t.contains('#')), "{rows:?}");
        // `print`: words.
        assert_eq!(texts(&b.rows_at(&[], 0, "print")), ["Search Google: print"]);
        // The main menu: the same word.
        assert_eq!(
            texts(&b.root_rows("pr 790")),
            ["acme/api#790  bump the retry budget"]
        );
    }

    #[test]
    fn the_top_lists_five_bookmarks_and_five_prs_then_how_many_more() {
        let (mut b, cli, _) = fake(false);
        *cli.tabs.lock().unwrap() = "[]".into();
        *cli.bookmarks.lock().unwrap() = Ok(many_marks());
        b.on_show();
        b.on_open();
        settle_marks(&mut b, false);
        with_prs(&mut b, &many_prs(8));
        // The same pull request in two lists: once.
        let review = &mut b.slots[List::Review.index()];
        review.prs = github::parse_prs(&many_prs(2)).unwrap();
        review.at = Some(Instant::now());
        let rows = b.rows_at(&[], 0, "docs");
        assert_eq!(
            texts(&rows),
            [
                "Docs 1 · docs.example.com",
                "Docs 2 · docs.example.com",
                "Docs 3 · docs.example.com",
                "Docs 4 · docs.example.com",
                "Docs 5 · docs.example.com",
                "(2 more in Bookmarks)",
                "acme/site#901  docs page 1",
                "acme/site#902  docs page 2",
                "acme/site#903  docs page 3",
                "acme/site#904  docs page 4",
                "acme/site#905  docs page 5",
                "(3 more in Pull requests)",
                "Search Google: docs",
            ]
        );
        assert!(tags(&rows)[6].starts_with("dana · "), "{:?}", tags(&rows));
        // `3 more in Pull requests`: Pull requests, searched for it.
        let more = &rows[11];
        assert_eq!(b.activate(more), Action::DescendSearching(TOP_PRS));
        assert_eq!(b.keys(Some(more)), ["Enter open"]);
        for to in Where::ALL {
            assert_eq!(b.op(more, to), None, "{to:?}");
        }
        assert_eq!(b.rows_at(&[TOP_PRS], 0, "docs").len(), 8);
        // A pull request opens as a page: Enter, Shift+Enter, Ctrl+Enter.
        let url = "https://github.com/acme/site/pull/901";
        assert_eq!(
            b.op(&rows[6], Where::Pane),
            Some(Op::Pr {
                url: url.into(),
                to: Where::Pane
            })
        );
        assert_eq!(
            b.keys(Some(&rows[6])),
            [
                "Enter new tab",
                "Shift+Enter new pane",
                "Ctrl+Enter private",
                "Ctrl+g browse its code"
            ]
        );
        cli.calls.lock().unwrap().clear();
        b.driver()
            .run(&b.op(&rows[6], Where::Tab).unwrap())
            .unwrap();
        assert_eq!(
            cli.calls.lock().unwrap().clone(),
            argv(&[&["open", url], &["call", "window.raise"]])
        );
        // Ermine not running: a pull request starts it on the page.
        let (mut b, _, start) = fake(true);
        with_prs(&mut b, PRS);
        let r = row(&b, &[], "#812", "acme/api#812  fix retry on 502");
        b.driver().run(&b.op(&r, Where::Tab).unwrap()).unwrap();
        assert_eq!(
            start.started.lock().unwrap()[0].1,
            ["https://github.com/acme/api/pull/812"]
        );
        // No Ermine: the default browser.
        let (mut b, start) = absent();
        with_prs(&mut b, PRS);
        let r = row(&b, &[], "#812", "acme/api#812  fix retry on 502");
        b.driver().run(&b.op(&r, Where::Tab).unwrap()).unwrap();
        assert_eq!(
            start.started.lock().unwrap()[0],
            (
                PathBuf::from(crate::command::OPENER),
                vec!["https://github.com/acme/api/pull/812".to_string()]
            )
        );
    }

    /// A fake `gh`: a `/bin/sh` script in a temp dir that appends each
    /// call's `GH_HOST` and arguments to `calls.log` and prints
    /// `prs.json`, or with `stderr.txt` there, prints that and exits with
    /// `code.txt`.
    #[cfg(unix)]
    struct FakeGh {
        dir: PathBuf,
    }

    #[cfg(unix)]
    impl FakeGh {
        fn new(name: &str, prs: &str) -> FakeGh {
            use std::os::unix::fs::PermissionsExt;
            let dir = crate::paths::test_dir(name);
            std::fs::write(dir.join("prs.json"), prs).unwrap();
            let gh = dir.join("gh");
            std::fs::write(
                &gh,
                format!(
                    "#!/bin/sh\nd='{}'\nprintf '%s|%s\\n' \"$GH_HOST\" \"$*\" >> \"$d/calls.log\"\n\
                     if [ -f \"$d/stderr.txt\" ]; then cat \"$d/stderr.txt\" >&2; \
                     exit \"$(cat \"$d/code.txt\")\"; fi\ncat \"$d/prs.json\"\n",
                    dir.display()
                ),
            )
            .unwrap();
            std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
            FakeGh { dir }
        }

        fn bin(&self) -> PathBuf {
            self.dir.join("gh")
        }

        fn calls(&self) -> Vec<String> {
            std::fs::read_to_string(self.dir.join("calls.log"))
                .unwrap_or_default()
                .lines()
                .map(str::to_string)
                .collect()
        }

        fn fail(&self, code: i32, stderr: &str) {
            std::fs::write(self.dir.join("stderr.txt"), stderr).unwrap();
            std::fs::write(self.dir.join("code.txt"), code.to_string()).unwrap();
        }
    }

    #[cfg(unix)]
    impl Drop for FakeGh {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// Visit `path` until no list is on its way (5 s at most).
    fn settle_prs(b: &mut BrowserSource, path: &[usize]) {
        let wake: Waker = Arc::new(|| {});
        let t = Instant::now();
        b.visit(path, "", &wake);
        while b.slots.iter().any(|s| s.busy) && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(5));
            b.visit(path, "", &wake);
        }
    }

    /// A clone of `owner/repo` on `host` under `root`.
    fn clone_at(root: &Path, rel: &str, remote: &str) {
        let git = root.join(rel).join(".git");
        std::fs::create_dir_all(&git).unwrap();
        std::fs::write(
            git.join("config"),
            format!("[remote \"origin\"]\n\turl = {remote}\n"),
        )
        .unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn every_gh_call_has_gh_host_and_each_list_its_qualifiers() {
        let gh = FakeGh::new("browser-gh-host", PRS);
        let roots = crate::paths::test_dir("browser-gh-roots");
        clone_at(&roots, "a/svc", "git@github.work.example:corp/svc.git");
        clone_at(&roots, "b/web", "https://github.work.example/corp/web");
        clone_at(&roots, "c/other", "git@github.com:o/other.git");
        let (mut b, _, _) = fake(false);
        b.set_gh(Some(gh.bin()));
        b.set_github(
            "github.work.example",
            &[roots.display().to_string()],
            &["acme".into(), "octo".into()],
        );
        settle_prs(&mut b, &[TOP_PRS]);
        let mut calls = gh.calls();
        calls.sort();
        let base = "github.work.example|search prs --state=open --json \
                    number,title,repository,url,author,updatedAt,isDraft --limit 100";
        let mut want = vec![
            format!("{base} --author=@me"),
            format!("{base} --review-requested=@me"),
            format!("{base} --repo corp/svc --repo corp/web"),
            format!("{base} --owner acme --owner octo"),
        ];
        want.sort();
        assert_eq!(calls, want);
        // The lists, newest first, with when they were read.
        assert_eq!(
            texts(&b.rows_at(&[TOP_PRS], 0, "")),
            ["Mine", "Waiting on my review", "My repos", "Orgs"]
        );
        assert_eq!(tags(&b.rows_at(&[TOP_PRS], 0, ""))[0], "4");
        let mine = texts(&b.rows_at(&[TOP_PRS, 0], 0, ""));
        assert_eq!(mine[0], "acme/api#812  fix retry on 502");
        assert_eq!(
            mine.last().unwrap(),
            "(updated just now · Ctrl+r refreshes)"
        );
        assert_eq!(
            tags(&b.rows_at(&[], 0, ""))
                .iter()
                .find(|t| t.starts_with("updated"))
                .unwrap(),
            "updated just now"
        );
        std::fs::remove_dir_all(&roots).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn no_gh_or_no_login_is_one_dim_row_saying_what_to_run() {
        // No gh: each list says how to install it; nothing runs.
        let (mut b, _, _) = fake(false);
        settle_prs(&mut b, &[TOP_PRS]);
        for k in 0..3 {
            assert_eq!(
                texts(&b.rows_at(&[TOP_PRS, k], 0, "")),
                [format!("({})", GhError::Missing.row("github.com"))],
                "{k}"
            );
        }
        assert!(
            GhError::Missing
                .row("github.com")
                .contains("brew install gh")
        );
        // Orgs, none set: the row says to set them.
        let orgs = &b.rows_at(&[TOP_PRS], 0, "")[3];
        assert!(matches!(orgs, Row::Node { hint, child: None, .. } if hint == NO_ORGS));
        // Typing at the top: the same row for `pr`.
        assert_eq!(
            texts(&b.rows_at(&[], 0, "pr")),
            [format!("({})", GhError::Missing.row("github.com"))]
        );
        // No login (gh's exit 4 and its words).
        let gh = FakeGh::new("browser-gh-logged-out", PRS);
        gh.fail(4, include_str!("testdata/gh-spec-not-logged-in-stderr.txt"));
        let (mut b, _, _) = fake(false);
        b.set_gh(Some(gh.bin()));
        settle_prs(&mut b, &[TOP_PRS]);
        for k in 0..2 {
            assert_eq!(
                texts(&b.rows_at(&[TOP_PRS, k], 0, "")),
                ["(gh isn't logged in to github.com · run gh auth login --hostname github.com)"],
                "{k}"
            );
        }
        // My repos with no clones asks nothing, and says so.
        assert_eq!(
            texts(&b.rows_at(&[TOP_PRS, 2], 0, ""))[0],
            "(No clones of github.com repositories under /nonexistent-home/source)"
        );
        assert_eq!(gh.calls().len(), 2);
        assert!(
            gh.calls().iter().all(|c| c
                .split('|')
                .nth(1)
                .is_some_and(|a| a.starts_with("search prs "))),
            "Pluck never runs gh auth: {:?}",
            gh.calls()
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_cache_serves_five_minutes_then_shows_old_rows_and_refreshes() {
        let gh = FakeGh::new("browser-gh-cache", PRS);
        let (mut b, cli, _) = fake(false);
        b.set_gh(Some(gh.bin()));
        b.on_show();
        b.on_open();
        settle_prs(&mut b, &[]);
        settle(&mut b, &[]);
        settle_marks(&mut b, false);
        // The top refreshed Mine, Review and My repos (no clones under the
        // test's roots: no batch, no call); Orgs has no orgs.
        assert_eq!(gh.calls().len(), 2, "{:?}", gh.calls());
        // Opening again within five minutes, and typing: no gh, no process.
        let ermine = cli.calls.lock().unwrap().len();
        let wake: Waker = Arc::new(|| {});
        for _ in 0..2 {
            b.on_show();
            b.on_open();
            let mut q = String::new();
            for c in "pr retry #812".chars() {
                q.push(c);
                for p in [&[][..], &[TOP_PRS], &[TOP_PRS, 0]] {
                    b.visit(p, &q, &wake);
                    for r in b.rows_at(p, 0, &q) {
                        let _ = b.keys(Some(&r));
                        for to in Where::ALL {
                            let _ = b.op(&r, to);
                        }
                    }
                }
                b.visit_root(&q, &wake);
                let _ = b.root_rows(&q);
            }
        }
        std::thread::sleep(Duration::from_millis(50));
        b.visit(&[], "", &wake);
        assert_eq!(gh.calls().len(), 2, "within five minutes: the cache");
        // Ermine: only the per-show tabs and bookmarks (on_show twice).
        assert_eq!(cli.calls.lock().unwrap().len() - ermine, 4);
        assert_eq!(b.rows_at(&[TOP_PRS], 0, "").len(), 4, "the four lists");
        // Stale: the old rows at once, refreshing; then the new answer.
        std::fs::write(gh.dir.join("prs.json"), many_prs(1)).unwrap();
        let old = Instant::now() - Duration::from_secs(6 * 60);
        let s = &mut b.slots[List::Mine.index()];
        s.at = Some(old);
        s.tried = Some(old);
        b.visit(&[TOP_PRS, 0], "", &wake);
        let rows = texts(&b.rows_at(&[TOP_PRS, 0], 0, ""));
        assert_eq!(rows[0], "acme/api#812  fix retry on 502");
        assert_eq!(rows.last().unwrap(), "(updated 6 min ago · refreshing…)");
        settle_prs(&mut b, &[TOP_PRS, 0]);
        assert_eq!(
            texts(&b.rows_at(&[TOP_PRS, 0], 0, "")),
            [
                "acme/site#901  docs page 1",
                "(updated just now · Ctrl+r refreshes)"
            ]
        );
        assert_eq!(gh.calls().len(), 3, "Mine alone");
        // Ctrl+r in Pull requests: every list now.
        b.reload(&[TOP_PRS]);
        settle_prs(&mut b, &[TOP_PRS]);
        assert_eq!(gh.calls().len(), 5);
        // The main menu: Mine and Review once they are 15 minutes old.
        for s in &mut b.slots {
            s.tried = Some(Instant::now() - Duration::from_secs(10 * 60));
        }
        b.visit_root("", &wake);
        assert!(b.slots.iter().all(|s| !s.busy), "10 minutes: not yet");
        for s in &mut b.slots {
            s.tried = Some(Instant::now() - Duration::from_secs(16 * 60));
        }
        b.visit_root("", &wake);
        let busy: Vec<bool> = b.slots.iter().map(|s| s.busy).collect();
        assert_eq!(busy, [true, true, false, false]);
        let t = Instant::now();
        while b.slots.iter().any(|s| s.busy) && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(5));
            b.visit_root("", &wake);
        }
        assert_eq!(gh.calls().len(), 7);
    }

    #[test]
    fn settings_name_the_host_roots_and_orgs_and_a_change_drops_the_lists() {
        let (mut b, _, _) = fake(false);
        assert_eq!(b.place.host, "github.com");
        assert_eq!(b.place.roots, [PathBuf::from("/nonexistent-home/source")]);
        with_prs(&mut b, PRS);
        b.set_github("", &[], &[]);
        assert!(b.slots[0].at.is_some(), "nothing changed: kept");
        b.set_github("GitHub.Work.Example", &["/srv/src".into()], &[]);
        assert_eq!(b.place.host, "github.work.example");
        assert_eq!(b.place.roots, [PathBuf::from("/srv/src")]);
        assert!(b.slots[0].at.is_none(), "another host: read again");
        // A pull request's URL without a cached row: built on the host.
        assert_eq!(
            b.pr_url(PR_ID | 7, "corp/api#7  x").as_deref(),
            Some("https://github.work.example/corp/api/pull/7")
        );
    }

    /// 3.32.0: "use search to effectively show data" (the user). A full
    /// list (100) with text typed ends in `Search GitHub for "<text>"`;
    /// Enter runs that list's `gh search prs` once, the list's qualifiers
    /// and the words after `--`, and the pull requests the list did not
    /// hold follow its own. A list of 99 has no such row.
    #[cfg(unix)]
    #[test]
    fn a_full_list_with_text_typed_offers_a_search_on_github() {
        let gh = FakeGh::new("browser-gh-search", &many_prs(100));
        let (mut b, _, _) = fake(false);
        b.set_gh(Some(gh.bin()));
        let mine = [TOP_PRS, List::Mine.index()];
        settle_prs(&mut b, &mine);
        assert_eq!(b.slots[List::Mine.index()].prs.len(), 100);
        let rows = b.rows_at(&mine, 0, "page 7");
        let last = rows.last().unwrap();
        assert_eq!(texts(&rows)[0], "acme/site#907  docs page 7");
        assert_eq!(texts(&rows).last().unwrap(), "Search GitHub for \"page 7\"");
        assert_eq!(b.keys(Some(last)), ["Enter search GitHub"]);
        assert!(
            !texts(&b.rows_at(&mine, 0, ""))
                .iter()
                .any(|t| t.starts_with("Search GitHub")),
            "nothing typed: no such row"
        );
        let Action::Browser(Op::SearchGithub { list, words }) = b.activate(last) else {
            panic!("Enter searches GitHub")
        };
        assert_eq!((list, words.as_str()), (List::Mine, "page 7"));
        // GitHub has one the list held and one it did not.
        let found = serde_json::to_string(&serde_json::json!([
            serde_json::from_str::<serde_json::Value>(&many_prs(7)).unwrap()[6],
            {
                "author": {"login": "dana"}, "isDraft": false, "number": 1207,
                "repository": {"name": "site", "nameWithOwner": "acme/site"},
                "title": "page 7 again", "updatedAt": "2026-01-02T10:00:00Z",
                "url": "https://github.com/acme/site/pull/1207"
            }
        ]))
        .unwrap();
        std::fs::write(gh.dir.join("prs.json"), found).unwrap();
        let n = gh.calls().len();
        let wake: Waker = Arc::new(|| {});
        assert_eq!(b.search_github(list, &words, &wake), None);
        assert_eq!(
            texts(&b.rows_at(&mine, 0, "page 7")).last().unwrap(),
            "(searching GitHub for \"page 7\"…)"
        );
        let t = Instant::now();
        while b.gh_search.as_ref().is_some_and(|g| g.got.is_none())
            && t.elapsed() < Duration::from_secs(5)
        {
            std::thread::sleep(Duration::from_millis(5));
            b.visit(&mine, "page 7", &wake);
        }
        let calls = gh.calls();
        assert_eq!(calls.len(), n + 1, "one search");
        assert_eq!(
            calls[n],
            "github.com|search prs --state=open --json \
             number,title,repository,url,author,updatedAt,isDraft --limit 100 \
             --author=@me -- page 7"
        );
        let t = texts(&b.rows_at(&mine, 0, "page 7"));
        assert_eq!(t[0], "acme/site#907  docs page 7");
        let i = t
            .iter()
            .position(|x| x == "acme/site#1207  page 7 again")
            .expect("GitHub's own");
        assert!(
            t[..i].iter().all(|x| x.starts_with("acme/site#9")),
            "the list's first"
        );
        assert_eq!(t[i + 1], "(GitHub found 1 more for \"page 7\")");
        assert!(!t.iter().any(|x| x.starts_with("Search GitHub")));
        // Other text: the row again.
        assert_eq!(
            texts(&b.rows_at(&mine, 0, "page 8")).last().unwrap(),
            "Search GitHub for \"page 8\""
        );
        // A list of 99 is all there is: no row.
        let s = &mut b.slots[List::Mine.index()];
        s.prs = github::parse_prs(&many_prs(99)).unwrap();
        assert!(
            !texts(&b.rows_at(&mine, 0, "page 7"))
                .iter()
                .any(|t| t.starts_with("Search GitHub"))
        );
    }
}
