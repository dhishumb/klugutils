//! Kludge (3.7.0, plan `docs/plans/pluck-kludge.md`): Kludge's command-line
//! quick access as nested menus. "i dont mean to replace commandline but
//! sometimes it is useful to have a menu driven thing."
//!
//! ```text
//! Kludge (3.22.0: no longer a screen; each row is an entry of the main
//! menu, `sources::root`, opened here with `enter_at`)
//!   Search code         the verbs of `kg --help`: Search … Index, Help
//!                       (Code › Search code)
//!   Ask                 notes and code, by meaning and text (Code › Ask)
//!   Knowledge notes     text / related search, the category tree, Help
//!   Open editor         the Ply sessions to type `kludge` into
//!   Cloud               S3, DynamoDB, Valkey, Vault, Account (Profile:
//!                       the profile Cloud verbs use, and each profile's
//!                       keys; Login, Logout), Help (Data & cloud › Cloud)
//!   Databases           `db list`; each table its rows (`db rows`)
//!   Check tools         Kludge's calls as Pluck makes them (System)
//!   Help
//! ```
//!
//! Every call runs `kludge` (found like Tatami) on a thread, never through
//! a shell, with a timeout, and is logged as verb, exit code and time;
//! its output (which can hold secrets) never is. Levels load when first
//! shown and are kept for this open of the source (`Ctrl+r` reloads).
//! Query levels (Code search, note search) run their verb on the typed
//! text, debounced, killing the call they replace. Everything is
//! read-only except what the user asks for explicitly: `Ctrl+Enter` sends
//! or indexes; Login, Logout and token fetches; typing `kludge` into a Ply
//! session.
//!
//! Since 3.8.0 nothing opens a terminal: a send, a token fetch, Login,
//! Logout and an index run captured (stdin null, no TTY) and stream into a
//! run view in the panel (`Run`), which outlives the view; tokens and
//! credentials in it are masked until `Ctrl+e` (`Span::secret`) and the
//! token is dropped when its view closes.
//!
//! 3.9.0 does some of Kludge's busy work: `Import curl` (the newest curl
//! command on the clipboard, on stdin) and `Import file…` (`http import`,
//! candidates from `~/Downloads` and `~/Desktop`, `files.rs`), then HTTP
//! loads again; `Ctrl+Enter` on a collection or folder runs it (`http
//! run`); a run or send in a `REAL AWS` collection needs a second press.
//! A profile's keys (`<name> env`, `profile show/set/unset`) are listed
//! masked, revealed with `Ctrl+e`, edited with the value on stdin; their
//! values sit in `env`, beside the tree, never in its nodes.
//!
//! 3.10.0 shows the store's data: a DB table is a level of its rows
//! (`db rows`, 200 at a time, the typed text a key prefix Kludge
//! filters by), `Enter` on one its value (`db get`), masked by Kludge
//! until `Ctrl+e` fetches it with `--reveal`. Nothing in the store is
//! changed from here.
//!
//! 3.11.0: `Import curl` opens a form (`form.rs`): the command, a
//! preview from a dry run, the collection, folder and request name, then
//! the panel opens at the new request (`jump_to`). The HTTP tree is built
//! from `http ls`'s `collection` / `folder` / `name` when Kludge gives
//! them: a request name can hold `/`, so `path` is not split.
//!
//! 3.11.1: "i should be able to ask questions about data, code, whatever
//! it has in its vector db. nothing shows any results." Typed text at
//! the top filtered the menu's rows and no search ran; the searches sat
//! two levels down. `Ask Kludge…` runs `kg search`, `notes search
//! --related` and `notes search` side by side on the typed text and lists
//! them grouped Code, then Notes, each row tagged with its kind and
//! score; the top level's search shows the same below the menu rows it
//! matches, and the root offers a row that opens it. Above them an
//! `Ask:` row runs `kludge ask` (3.14.0, below). Kludge's stderr note (`nothing matches …`,
//! `vectors unavailable: …`) is a dim row, never a blank; an embedder's
//! failure offers `kludge embeddings check` in a run view.
//!
//! 3.14.0: Kludge 6.10.0's `kludge ask`. Ask Kludge… (and the top's
//! search) puts an `Ask: <question>` row first; only Enter on it runs
//! `kludge ask - --json` (the question on stdin, never in argv: `ps`
//! would show it), one model call per question asked, never per
//! keystroke. The answer streams into its run view (`Ctrl+k` stops it,
//! Esc leaves it running, `Ctrl+c` copies it out of the history), Kludge's
//! notes dim above it, its sources dim below and as rows under the `Ask:`
//! row: a note by its title, code as a code hit (its root from `kg
//! roots`), an HTTP source its history entry (`http history show`, its
//! secrets hidden). The log has the exit code, the time, the sources per
//! kind and the agent, never the question, the answer or a source.
//! Kludge 6.11.0 is read too: `server status --json` (the text from an
//! older one), the check's `reembedding` verdict as healthy and in
//! progress, a vector search's fallback rows (`"vectors": false`) tagged
//! `text` in place of a score.
//!
//! 3.14.3: Kludge 6.12.0. `http history show` masks secrets itself
//! (headers keep their scheme, JSON fields their place): an HTTP source's
//! entry shows Kludge's masks hidden, `Ctrl+e` fetches it again with
//! `--reveal` (masked again on leaving or hiding) and `Ctrl+c` copies the
//! revealed entry, kept out of the clipboard history; Pluck masks the
//! entry itself only for an older Kludge. The `Ask:` row's hint names the
//! agent (`kludge ask --dry-run --json`, once a minute at most, off the UI
//! thread; no retrieval, no model call) or says up front that there is
//! none. A code source's own `root` opens it, with `kg roots` the
//! fallback.
//!
//! 3.16.0 (plan `docs/plans/pluck-ply.md`): with Ply 2.7.0, Open Kludge
//! and a code hit's `Ctrl+Enter` (a search's, an answer's source) ask
//! where to open Kludge instead of typing into a session: the Ply
//! sessions in the hit's root, the other live ones, those on disk, or a
//! new session (named after the root, or as typed); the one picked last
//! for the root is highlighted (config `run_places`). It opens in a new
//! tab (`ply run … --tab -- kludge <file:line>`, `crate::ply`); there is
//! no in-Pluck choice for an edit. An older Ply types into a session as
//! before, and the level says what 2.7.0 would do.
//!
//! 3.18.0 (plan `docs/plans/pluck-http.md`): HTTP is its own entry on the
//! main menu (`sources::http`): the same tree over the same CLI, built
//! with HTTP's menu (`Menu::Http`), its profile its own (config
//! `http_profile`). Kludge's menu no longer lists HTTP; for one release
//! its old place is a dim `HTTP moved to the main menu` row that opens it.
//!
//! 3.21.0: "some of the json formatting is missing on the cloud and other
//! tabs that show json results" and "for kg search i get the results of
//! the line. can i get function preview or something" (the user). An S3
//! object, a Valkey value, a DynamoDB item, a DB value and a note that are
//! JSON are formatted as a send's body is (`http::json_text`: pretty,
//! coloured, a JSON string in them formatted below it, masks kept; a DB
//! value revealed is a secret in every piece). Vault values are still
//! never read. A code hit keeps `kg search`'s `symbol_lines` (the symbol
//! a chunk holds) and gives its preview (`hit_preview`, from its snippet,
//! no call; `wants_lines`: one `kg show` for a symbol's hit at rest).
//!
//! 3.22.0 (plan `docs/plans/pluck-menu-browser.md`): "we should also maybe
//! rename the items to more generic terms rather than products that i
//! have" (the user). Kludge's top level, a grab bag of ten rows, is split
//! into the main menu's entries: the panel opens the tree at one node
//! (`start_at`, `base`) and its paths start there, so Code, Cloud,
//! Databases and Check tools share one tree, its loads, runs and profile.
//! The 3.18.0 "HTTP moved" row is gone. Labels are generic (`Open
//! editor`, `Check tools`, `Ask`); hints and errors keep the product.
//!
//! 3.31.1 (plan `docs/plans/pluck-s3-glob-preview-scroll.md`): "the s3
//! bucket view is good. can it have wildcard search within a folder?"
//! (the user). At an S3 folder (a bucket or a prefix) typed text with a
//! `*` or a `?` is a wildcard over that folder's names (`parse::glob`:
//! anchored, any case, never across a `/`); other text filters as
//! before. A plain listing is one page, so the first wildcard at a folder
//! lists it whole (`cloud s3 ls <bucket/prefix> --all --json`, once, on a
//! thread; `searching all keys…` meanwhile), and that listing becomes
//! the folder's rows: later wildcards there reuse it (`S3All`). The
//! search field's hint there says so (`S3_TIP`).
//!
//! 3.32.0 (plan `docs/plans/pluck-big-lists.md`): "can you try it with s3
//! and other github loading a lot of data? i think we should so lazy
//! laods if possible and use search to effectively show data" (the
//! user). A folder still shows one page; when Kludge says more pages
//! follow (its stderr note `one page of …`), or the page is S3's whole
//! page (`S3_PAGE`, for a Kludge that says nothing), its last row is
//! `S3_MORE`: Enter lists the whole folder (the 3.31.1 listing). A
//! wildcard that starts with text (`report-2026*`) lists only the keys
//! that start with it (`cloud s3 ls <bucket>/<prefix>report-2026 --all
//! --json`: S3 compares that start as typed, case and all; when nothing
//! starts with it, the whole folder is listed once and matched in any
//! case, and the footer says so), and the folder's rows stay as they were (`S3Some`; its subfolders are reached
//! as child `NARROW | node`); one that starts with `*` or `?`, or has a
//! `/` before its first wildcard, lists the whole folder as before. An S3
//! level's rows are kept between frames (`rows_gen`, from `stamp`), and
//! typed text over a folder of more than the panel's big level is
//! filtered on a worker (`filter_job`).
//!
//! The tree is an arena of nodes; a row's `id` is its node's index, so a
//! detail view, a copy or a key can find what the row stands for.

pub mod code;
pub mod doctor;
mod keep;
pub(crate) mod parse;
mod run;

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub use super::cli::Runner;
use super::cli::{self, Armed, Bin, Tool, log_line, looks_secret, verb_of};
use super::env::{EnvEntry, Envs, KeyEdit, KeyEditor};
use super::http::{files, form};
use super::root::Start;
use super::sweep::{Arena, InUse};
use super::{Action, Body, CodeView, Detail, RunState, Source, SourceId, Span, Waker};
use crate::app::Row;
use crate::command::{self, Failure, Output};
use crate::platform::MOD_LABEL;
use crate::ply;
pub use parse::{About, CurlPreview, Imported, NEEDS_NEWER, Pair, curl_command};
pub(in crate::sources) use run::lock;
use run::{AskOut, Run, RunKind, RunOut, run_tag, run_thread};

/// The root entry, the breadcrumb's first crumb, the root-search prefix.
pub const NAME: &str = "Code";

/// Which menu a tree carries (3.18.0): Kludge's own, or HTTP's
/// (`sources::http`). Each is its own `KludgeSource` over the same CLI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Menu {
    Kludge,
    Http,
}
/// Rows of the top level (`top()`; tests: 3.22.0's panel never shows it).
#[cfg(test)]
pub const TOP_ROWS: usize = 8;
/// Listings and shows.
pub(in crate::sources) const LIST_TIMEOUT: Duration = Duration::from_secs(5);
/// A verb that embeds the query loads the bundled model on its first
/// call in this process run.
const EMBED_FIRST: Duration = Duration::from_secs(30);
const EMBED_LATER: Duration = Duration::from_secs(10);
/// Most output kept from one call; past it the detail says `… truncated`.
pub const CAP: usize = cli::CAP;
/// What the root search loaded (HTTP requests, note titles) is reused
/// this long; a level loaded longer ago is loaded again on the next open.
const FRESH: Duration = Duration::from_secs(60);
pub const NOTES_DEBOUNCE: Duration = Duration::from_millis(300);
/// A DB table's key prefix (`db rows` reads the store, no server).
pub const DB_DEBOUNCE: Duration = Duration::from_millis(300);
/// Most of a `db get` answer kept: its JSON has to be whole to parse;
/// the detail shows the first `CAP` of the value.
const GET_CAP: usize = 16 * 1024 * 1024;
pub const KG_DEBOUNCE: Duration = Duration::from_millis(400);
/// An error row's id: this bit plus the failed group's node.
pub(in crate::sources) const ERROR_ID: u64 = 1 << 63;
/// A dim note (loading…, what to type): nothing to open.
pub const INFO_ID: u64 = u64::MAX;
/// The search field's hint at an S3 folder (3.31.1), after the crumbs.
pub const S3_TIP: &str = "* and ? match names in this folder";
/// An S3 folder's rows while its whole listing is on its way.
pub const S3_SEARCHING: &str = "searching all keys…";
/// S3's page: `cloud s3 ls` without `--all` lists at most this many
/// keys and prefixes (`max-keys`).
pub const S3_PAGE: usize = 1000;
/// An S3 folder's last row when more pages may follow (3.32.0).
pub const S3_MORE: &str = "More keys may follow: Enter lists the whole folder";
/// That row while the whole folder is being listed.
pub const S3_LISTING: &str = "listing the whole folder…";
/// A subfolder of an S3 folder's narrowed listing (3.32.0) is child
/// `NARROW | node` of the folder (not one of its rows).
pub const NARROW: usize = 1 << 40;
/// A run view's detail id: this bit plus the row's node.
pub const RUN_ID: u64 = 1 << 62;
/// Where a revealed `http show` is kept (`details`): this bit plus the node.
pub(in crate::sources) const REVEAL_ID: u64 = 1 << 61;
/// The root's `Ask Kludge` row (it opens Ask Kludge… with the root's text).
pub const ASK_ID: u64 = 1 << 60;
/// A searching part of Ask Kludge… (no node of its own).
const ASK_ROW: &str = "Ask";
/// The child index of the Ply session level a code hit opens (`Op::Pick`).
pub const PICK: usize = usize::MAX;
/// The Ply session level with nothing to pick.
pub const NO_SESSION: &str = "no Ply session open: start one in Plyterm first";
/// The picker's row for a typed session name: this bit plus the level's
/// node.
const TYPED_ID: u64 = 1 << 59;
/// Run limits: an HTTP send and a token fetch (OAuth can be slow), a
/// login (its login command gives up at 60 s), a logout (a file), an index.
pub(in crate::sources) const SEND_TIMEOUT: Duration = Duration::from_secs(120);
const TOKEN_TIMEOUT: Duration = Duration::from_secs(120);
const LOGIN_TIMEOUT: Duration = Duration::from_secs(90);
const LOGOUT_TIMEOUT: Duration = Duration::from_secs(10);
const INDEX_TIMEOUT: Duration = Duration::from_secs(600);
/// An import (it parses a file; a big OpenAPI document takes a while) and
/// a collection run (every request in it, in turn).
pub(in crate::sources) const IMPORT_TIMEOUT: Duration = Duration::from_secs(120);
const COLLECTION_TIMEOUT: Duration = Duration::from_secs(600);
/// `kludge ask`: retrieval, then a model writing the answer.
const ASK_TIMEOUT: Duration = Duration::from_secs(180);
/// `kludge embeddings check` reads each vector table.
const CHECK_TIMEOUT: Duration = Duration::from_secs(60);
/// A search's own `embeddings check` (it embeds a probe) is reused this
/// long.
const CHECK_FRESH: Duration = Duration::from_secs(60);
pub const COSTS_MONEY: &str = "costs money: Ctrl+Enter again within 3 s to run";

/// What the code index's Help row says before `kludge kg --help` (3.20.0,
/// 3.21.0's preview): Pluck's keys for it, spelled out.
pub const KG_HELP: &str = "\
The code index in Pluck (3.20.0): Kludge's kg verbs, the same kludge CLI.

  Search, Symbol   type, and the hits come back: the symbol, [its kind],
                   the file's name and lines, then repo › its directories
                   (the middle ones cut short when narrow), the score
                   Enter: its lines   Ctrl+Enter: open Kludge at the line
                   Ctrl+c: copy path:line   Ctrl+p: copy repo/path:line
                   hover a hit: its whole repo/path:line
  The preview      the hit under the cursor, below the list (to its right
                   when the panel is 960 points wide or more): the symbol
                   and its kind, where it is, then its code, numbered and
                   coloured; the lines of the symbol a chunk holds lit;
                   what does not fit is counted (... 12 more lines).
                   A search's hit shows the code the search found; a
                   symbol's hit, its signature until the cursor rests on
                   it, then its lines (one kg show, kept)
  A hit's lines    a line number each, coloured by the file's language
                   (Rust, Python, JS and TS, Go, Java, Kotlin, C#, shell,
                   TOML, YAML, JSON); the hit's line lit and gone to
                   Up Down PageUp PageDown Home End: the cursor line,
                     kept on screen (3.31.1); the mouse scrolls freely
                   Shift with them: select lines
                   Left: fold the block, or up to the one it is in
                     (nothing to do: back)
                   Right: unfold, or into the block   Enter: fold or unfold
                   Ctrl+- fold all   Ctrl+= or Ctrl+0 unfold all
                   Ctrl+1 .. Ctrl+4: fold below that depth
                   Ctrl+f: find (Enter or Ctrl+g next, Shift+Enter or
                     Ctrl+Shift+g previous, Esc closes it)
                   Ctrl+y: copy the line (or the lines selected)
                   Ctrl+p: copy repo/path:line   Ctrl+c: copy all the lines
                   Ctrl+Shift+e: open Kludge at the cursor's line
                   Ctrl+Enter: open Kludge at the hit's line
                   Alt+Down, Alt+Up: the next or the previous hit
  Hub, Deps        a root's hub, the dependencies between roots
";
/// What Cloud's Help row says before `kludge cloud --help` (3.31.1, the
/// S3 wildcard): Pluck's keys for it, spelled out.
pub const CLOUD_HELP: &str = "\
Cloud in Pluck: Kludge's cloud verbs, the same kludge CLI, read-only.

  S3               the buckets, then a level per /
                   Enter on a key: its text (under 1 MiB; JSON formatted)
                   type to filter what is listed
                   a folder lists one page; when more keys may follow
                     its last row says so (3.32.0): Enter there lists
                     the whole folder (cloud s3 ls --all)
                   * and ? (3.31.1): a wildcard over this folder's names,
                     its keys and its subfolders: *.json, report-2026*,
                     a?c; any case, the whole name, never across a /
                   a wildcard that starts with text (3.32.0) lists only
                     the keys that start with it (report-2026*: cloud s3
                     ls <folder>report-2026 --all); S3 compares that
                     start as typed, so when nothing starts with it the
                     whole folder is listed once and matched in any case
                     (the footer says so)
                   one that starts with * or ? lists all of the folder
                     (cloud s3 ls --all), and later ones there reuse
                     that; Ctrl+r: one page
";
/// What a secret value of a profile is until revealed (Kludge's own mask).
pub(in crate::sources) const KLUDGE_MASK: &str = "********";

/// Kludge's calls in the log and in what a failure says (`sources::cli`).
pub const TOOL: Tool = Tool {
    log: "kludge",
    name: "Kludge",
    newer: NEEDS_NEWER,
};

/// The first `kludge` that `is_exe` accepts among `$PATH`, `~/.local/bin`,
/// `/opt/homebrew/bin` and `/usr/local/bin` (launchd's PATH is minimal).
pub fn find_binary(
    path_var: Option<&OsStr>,
    home: Option<&Path>,
    is_exe: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    cli::find_binary("kludge", path_var, home, is_exe)
}

/// The `kludge` CLI, looked up once per run. None off macOS and Linux
/// (3.38.0: Linux too, behind the same version checks).
pub fn detect() -> Option<PathBuf> {
    static BIN: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    BIN.get_or_init(|| {
        if !cfg!(any(target_os = "macos", target_os = "linux")) {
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
    /// `Import file…` (3.9.0): a typed path, then what `files::scan`
    /// found; nothing runs until Enter.
    ImportFile,
    /// `Ask Kludge…` (3.11.1): the `AskPart`s on the typed text, side by
    /// side, and the Answer row.
    Ask,
    /// HTTP's `Import from a link…` (3.24.0, `http::link`): a typed link,
    /// imported on Enter only.
    ImportLink,
}

/// What Ask Kludge… runs on the typed text, in parallel, in the order its
/// rows are listed: Code (`kg search`), then Notes (`notes search
/// --related`, then the text search's notes the related one missed). The
/// Answer (`kludge ask`) is not a part: it runs on Enter, in a run view.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AskPart {
    Code,
    Related,
    Text,
}

impl AskPart {
    const ALL: [AskPart; 3] = [AskPart::Code, AskPart::Related, AskPart::Text];

    /// The query level that runs the same call.
    fn kind(self) -> QueryKind {
        match self {
            AskPart::Code => QueryKind::KgSearch,
            AskPart::Related => QueryKind::NotesRelated,
            AskPart::Text => QueryKind::NotesText,
        }
    }

    /// The group its rows are listed under.
    fn group(self) -> &'static str {
        match self {
            AskPart::Code => "Code",
            AskPart::Related | AskPart::Text => "Notes",
        }
    }
}

impl QueryKind {
    fn prompt(self) -> &'static str {
        match self {
            QueryKind::NotesText => "type to search notes (their text)",
            QueryKind::NotesRelated => "type to search notes (by meaning)",
            QueryKind::KgSearch => "type to search code",
            QueryKind::KgSymbol => "type to search code (a symbol name)",
            QueryKind::Ask => {
                "type a question: notes and code as you type, Enter on Ask: for an answer"
            }
            QueryKind::Run(RunVerb::Show) => "type a symbol or repo:path#symbol, then Enter",
            QueryKind::Run(RunVerb::Why) => "type a symbol or repo:path#symbol, then Enter",
            QueryKind::Run(RunVerb::Neighbourhood) => "type a question, then Enter",
            QueryKind::Run(RunVerb::Links) => "type repo:path#symbol or repo:path, then Enter",
            QueryKind::ImportFile => {
                "type a path (~ works), or copy a collection to ~/Downloads or ~/Desktop"
            }
            QueryKind::ImportLink => super::http::link::PROMPT,
        }
    }

    fn debounce(self) -> Duration {
        match self {
            QueryKind::NotesText | QueryKind::NotesRelated => NOTES_DEBOUNCE,
            _ => KG_DEBOUNCE,
        }
    }

    /// The call for `q` and what goes to its stdin: with `stdin` (Kludge
    /// 7.1.0, `QUERY_STDIN`) the verbs that take `-` get it in place of
    /// the typed text, which then goes on stdin, never in argv (where
    /// `ps` and EDR argv logging see it). The other verbs keep argv.
    fn call(self, q: &str, stdin: bool) -> (Vec<String>, Option<String>) {
        let args = self.args(if stdin && self.takes_stdin() { "-" } else { q });
        let input = (stdin && self.takes_stdin()).then(|| q.to_string());
        (args, input)
    }

    /// Kludge 7.1.0 reads its query from stdin for `-`: `notes search`,
    /// `kg search`, `kg symbol`, `kg show` (not `why`, `neighbourhood` or
    /// `links`, nor a path for `http import`).
    fn takes_stdin(self) -> bool {
        matches!(
            self,
            QueryKind::NotesText
                | QueryKind::NotesRelated
                | QueryKind::KgSearch
                | QueryKind::KgSymbol
                | QueryKind::Run(RunVerb::Show)
        )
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
            QueryKind::ImportFile => v(&["http", "import", q]),
            // Its parts' calls, each its own; a link's runs on Enter.
            QueryKind::Ask | QueryKind::ImportLink => Vec::new(),
        }
    }

    /// Its answer's rows, from the call's stdout.
    fn parse(self) -> fn(&str) -> Result<Vec<parse::Scored>, String> {
        match self {
            QueryKind::NotesText | QueryKind::NotesRelated => parse::note_scored,
            QueryKind::KgSearch => parse::kg_scored,
            _ => parse::kg_symbols_scored,
        }
    }

    /// It searches the code index (an empty answer may mean nothing is
    /// indexed: `kg roots` says).
    fn code(self) -> bool {
        matches!(self, QueryKind::KgSearch | QueryKind::KgSymbol)
    }

    /// The vector table it reads (what `server status` and `embeddings
    /// check` say about it is what its empty or partial answer means).
    fn table(self) -> &'static str {
        if self.code() {
            parse::CODE_TABLE
        } else {
            parse::NOTES_TABLE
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

/// What a node stands for (also what a run is kept under, so a level
/// loaded again finds its rows' runs).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Item {
    /// What a freed node's id reads as (Unreleased, `Node::gone`).
    Gone,
    Top,
    ProfileMenu,
    /// Use Kludge's own `[profiles] active` (config `kludge_profile` empty).
    ProfileFollow,
    Profile(String),
    /// HTTP's collections (`http ls`): in HTTP's menu, its Collections
    /// level (3.18.0).
    Http,
    /// Cloud's account (3.22.0): Profile, Login, Logout.
    Account,
    /// HTTP's History level (3.18.0): `http history --json`, newest
    /// first; each row an `Item::History`.
    HttpHistory,
    /// HTTP's Providers level (3.18.0): `http providers --json`, typed
    /// text filtering the names.
    Providers,
    /// One provider: Enter shows its body (`providers show`), the send
    /// key sends the runprovider request with it (`--provider`).
    Provider {
        name: String,
        saved: bool,
    },
    /// The runprovider requests to choose from (more than one).
    RunproviderMenu,
    /// One of them: Enter makes it the one Providers sends (per profile).
    Runprovider {
        path: String,
    },
    /// A collection or a folder: `collection[/folder…]`, what `http run`
    /// takes.
    Folder {
        path: String,
    },
    Request {
        path: String,
    },
    /// `Import curl`: opens the form (3.11.0), the newest curl command on
    /// the clipboard in it.
    ImportCurl,
    /// A file or folder `http import` is given (`bruno`: a Bruno folder,
    /// which `--link` can keep linked).
    ImportPath {
        path: String,
        bruno: bool,
    },
    /// A profile's keys (`profile show`): `HTTP` and `Env` below.
    ProfileEnv {
        name: String,
    },
    /// The `HTTP` (`http`) or `Env` (`env`) part of a profile.
    EnvPart {
        profile: String,
        part: String,
    },
    /// One key of a profile (its value is in `KludgeSource::env`).
    EnvKey {
        profile: String,
        part: String,
        key: String,
        secret: bool,
    },
    Tokens,
    FetchAll,
    /// A token preset (`http presets`).
    Preset {
        prefix: String,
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
        /// The root it is under (`kg search`'s `repo`, an answer's root).
        root: String,
        line: u32,
        show: Option<String>,
        snippet: String,
        /// The lines of the symbol a chunk holds (`kg search`'s
        /// `symbol_lines`, 3.21.0): lit in its preview.
        lit: Option<(u32, u32)>,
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
    /// A table of the store: its level is its rows (`db rows`), a page at
    /// a time, for the typed key prefix (3.10.0).
    DbTable {
        name: String,
    },
    /// One row of a table; `masked`: Kludge masked its preview.
    DbRow {
        table: String,
        key: String,
        masked: bool,
    },
    /// A table level's last row while there are more: the next page of
    /// the table at node `table`.
    DbMore {
        table: usize,
    },
    /// An S3 folder's last row when more pages may follow (3.32.0):
    /// Enter lists the folder at node `folder` whole.
    S3More {
        folder: usize,
    },
    Help {
        group: Option<&'static str>,
    },
    /// Check Kludge (3.11.1): `doctor::report` in a detail view.
    Doctor,
    /// `kludge embeddings check` (3.11.1), offered by a search the
    /// embedder failed or left empty; one node, outside the tree.
    EmbedCheck,
    /// Ask Kludge…'s `Ask: <q>` row for question `q`: `kludge ask` in a
    /// run view (a run per question), its sources rows under it.
    Answer {
        q: String,
    },
    /// An answer's HTTP source (3.14.0): its history entry (`http history
    /// show <id>`), secrets drawn hidden.
    History {
        id: String,
    },
    /// An answer's source Pluck cannot open (a code ref under no known
    /// root): its detail says so.
    AskSource {
        text: String,
    },
    /// The Ply sessions to type `argv` into (Open Kludge, a code hit);
    /// with Ply 2.7.0 the places to open it in. `root`: a hit's root.
    Sessions {
        argv: Vec<String>,
        root: Option<String>,
    },
    Session {
        name: String,
        attached: bool,
        argv: Vec<String>,
    },
    /// One place (Ply 2.7.0): Enter opens the `Sessions` level `of`'s
    /// command there.
    Place {
        of: usize,
        place: ply::Place,
    },
    /// Import from a link… (3.24.0, `http::link`): Enter imports `url`.
    LinkUrl {
        url: String,
    },
    /// After a 401 or 403: import `url` again with this token preset.
    LinkPreset {
        url: String,
        prefix: String,
    },
    /// After a 401 or 403: paste a token for `url` (hidden, on stdin).
    LinkPaste {
        url: String,
    },
    /// What the import made: Enter opens the collection.
    LinkDone {
        collection: String,
    },
    /// Export a collection… (3.26.0, `http::export`): the collections.
    Export,
    /// One collection there: its formats below.
    ExportCollection {
        collection: String,
    },
    /// Postman, curl or Hurl (3.27.0): Enter exports `collection` so.
    ExportAs {
        collection: String,
        format: &'static str,
    },
    /// A flow (3.26.0): an entry of `collection` applying to request
    /// `path` (`http entries <path>`); Enter sends with it (`--entry`).
    Entry {
        collection: String,
        path: String,
        name: String,
    },
    /// A request's flows' first row: send request node `of` as saved.
    AsSaved {
        of: usize,
    },
    /// 3.37.0 (Kludge 8.9.0): HTTP's Flows level, `http flows --json`:
    /// every collection's flows, a row each (`Item::Entry` when it fills
    /// one request, else `Item::FlowTargets`).
    Flows,
    /// A flow that fills several requests: its level asks which (`http
    /// flows targets <collection> <name> --json`), an `Item::Entry` each.
    FlowTargets {
        collection: String,
        name: String,
    },
}

impl Item {
    /// Counted in a group's dim count (the things listed, not the menu's
    /// own rows).
    fn counts(&self) -> bool {
        matches!(
            self,
            Item::Request { .. }
                | Item::Entry { .. }
                | Item::Note { .. }
                | Item::Hub { .. }
                | Item::Dep { .. }
                | Item::Root { .. }
                | Item::S3Key { .. }
                | Item::DynamoRow { .. }
                | Item::ValkeyKey { .. }
                | Item::VaultPath { .. }
                | Item::DbTable { .. }
                | Item::EnvKey { .. }
        )
    }

    /// A subtree the count and the search skip (it repeats other rows).
    fn aside(&self) -> bool {
        matches!(
            self,
            Item::Tokens
                | Item::IndexMenu
                | Item::ProfileMenu
                | Item::Sessions { .. }
                | Item::HttpHistory
                | Item::Providers
                | Item::RunproviderMenu
                | Item::Export
                | Item::Flows
        )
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
    pub(in crate::sources) fn query(text: &str, kind: QueryKind) -> Built {
        Built {
            text: text.into(),
            hint: String::new(),
            item: Item::Query(kind),
            kids: BuiltKids::Query,
        }
    }
    pub(in crate::sources) fn help(group: Option<&'static str>) -> Built {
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
pub(in crate::sources) enum Load {
    Idle,
    Loading,
    Ready { kids: Vec<usize>, at: Instant },
    Failed(String),
}

#[derive(Clone, Debug)]
pub(in crate::sources) enum Kids {
    Leaf,
    Static(Vec<usize>),
    Lazy(Load),
    Query,
}

#[derive(Clone, Debug)]
pub(in crate::sources) struct Node {
    pub(in crate::sources) text: String,
    pub(in crate::sources) hint: String,
    pub(in crate::sources) item: Item,
    pub(in crate::sources) kids: Kids,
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

/// A query level's state.
pub(in crate::sources) struct QueryState {
    /// What was typed, and when it last changed (the debounce).
    typed: String,
    changed: Instant,
    /// The query of the call running or done; its cancel flag (one for
    /// all of Ask Kludge…'s parts).
    ran: Option<String>,
    cancel: Option<Arc<AtomicBool>>,
    /// The latest answer (a Run level: its one row).
    results: Option<Hits>,
    /// Ask Kludge…'s answers, by part.
    parts: HashMap<AskPart, Hits>,
}

/// One search's answer: its query, its rows (or the error) and the note
/// Kludge wrote on stderr (`nothing matches …`, `vectors unavailable`);
/// `why`, for a vector search: the server's re-embed of its table, or
/// what `embeddings check` says of it (3.12.1).
pub(in crate::sources) struct Hits {
    q: String,
    rows: Result<Vec<Found>, String>,
    note: Option<String>,
    why: Option<String>,
}

/// A row of a search's answer: its node, its kind and score.
pub(in crate::sources) struct Found {
    node: usize,
    kind: String,
    score: Option<f64>,
    /// A text match the vector search fell back to (`Scored::text_only`).
    text_only: bool,
}

pub(in crate::sources) enum DetailState {
    Loading,
    Ready(String, bool),
    /// Text in pieces (a `kg` verb's stderr dim below its stdout).
    Spans(Vec<Span>, bool),
    /// `http history show` as Kludge 6.12.0 masked it (its masks secret
    /// spans): `Ctrl+e` fetches it with `--reveal`.
    Masked(Vec<Span>, bool),
    Failed(String),
    /// A `db get` answer (the whole value; the view shows `CAP` of it),
    /// and it formatted when it is JSON and not masked (3.21.0).
    Value(parse::DbValue, Option<super::http::Formatted>),
    /// A body shown formatted (a provider's, 3.18.0).
    Formatted(super::http::Formatted),
    /// A code hit's lines (`kg show --json`, 3.20.0): the pieces, cut,
    /// the first line's number and how many lines are code.
    Code {
        spans: Vec<Span>,
        truncated: bool,
        first: u32,
        lines: usize,
    },
}

/// A table's level (3.10.0): `db rows` for the typed key prefix, a page
/// at a time. The rows' nodes, never their values.
pub(in crate::sources) struct DbRows {
    /// What was typed, and when it last changed (the debounce).
    typed: String,
    changed: Instant,
    /// The prefix of the listing shown or on its way; `seq` names that
    /// listing (a page of an older one is dropped).
    prefix: Option<String>,
    seq: u64,
    cancel: Option<Arc<AtomicBool>>,
    rows: Vec<usize>,
    /// The key the next page starts after, and its `more…` row.
    next: Option<String>,
    more: Option<usize>,
    loading: bool,
    error: Option<String>,
}

/// An S3 folder's whole listing (3.31.1, `cloud s3 ls … --all`), asked
/// for by the first wildcard typed there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::sources) enum S3All {
    /// On its way; `seq` names the call (an older one is dropped).
    Loading(u64),
    /// The folder's rows since; `at` is their level's load time, so a
    /// reload (`Ctrl+r`, a profile change, a fresh open) makes it stale.
    Ready(Instant),
    /// Why it failed: shown, and not asked again, until `Ctrl+r` there,
    /// a login or logout, or a profile change.
    Failed(String),
}

/// An S3 folder's keys that start with a wildcard's text (3.32.0, `cloud
/// s3 ls <bucket>/<prefix><text> --all`), kept beside its rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::sources) enum S3Some {
    Loading(u64),
    /// Their nodes (not the folder's rows).
    Ready(Vec<usize>),
    Failed(String),
}

/// An S3 folder's rows as a worker filters them (3.32.0, `filter_job`):
/// each row as the level shows it, whether it is a key, its text and
/// hint in lower case, and its name for a wildcard.
pub(in crate::sources) struct S3Snap {
    rows: Vec<Row>,
    leaf: Vec<bool>,
    lower: Vec<(String, String)>,
    names: Vec<String>,
}

/// Something the panel does for a Kludge row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    /// Use this profile ("" = Kludge's active one); saved as config.
    SetProfile(String),
    /// Providers sends this runprovider request (HTTP, 3.18.0); kept per
    /// profile in config `http_runprovider`.
    SetRunprovider(String),
    /// Open the Edit and send form on request node `n` (HTTP, 3.18.0).
    EditSend(usize),
    /// Start node `n`'s run (unless it is running) and show its view.
    Run(usize),
    /// The same, with `--link` (a Bruno folder's import).
    Link(usize),
    /// Edit node `n`'s value (a profile key): fetched, then the field.
    EditKey(usize),
    /// Show node `n`'s last run.
    LastRun(usize),
    /// Load the next page of the DB table at node `n` (`more…`).
    More(usize),
    /// List the S3 folder at node `n` whole (3.32.0, `S3_MORE`).
    S3Whole(usize),
    /// Open the Import curl form (3.11.0).
    ImportForm,
    /// Open Ask Kludge… on the panel's typed text (the root's row).
    Ask,
    FetchAll,
    /// Open the Ply session level for `argv` (a code hit under `root`).
    Pick {
        argv: Vec<String>,
        root: Option<String>,
    },
    /// Open place row `n`'s command there (Ply 2.7.0).
    RunIn(usize),
    /// The same, in a session typed at the picker of node `of`.
    RunTyped {
        of: usize,
        place: ply::Place,
    },
    /// Type `argv` into Ply session `session`, then bring Plyterm forward.
    TypeInto {
        session: String,
        attached: bool,
        argv: Vec<String>,
    },
    /// Import from a link (3.24.0): node `n`'s link (or a preset's retry).
    ImportLink(usize),
    /// Paste a token for the link of node `n`: the value field, hidden.
    LinkToken(usize),
    /// Open HTTP's collection of this name (an import from a link's).
    OpenCollection(String),
    /// Export a collection (3.26.0): node `n`'s format.
    Export(usize),
}

pub(in crate::sources) enum Target {
    Kids(usize),
    Detail(u64),
    /// A query level's call (`part`: one of Ask Kludge…'s).
    Query {
        node: usize,
        q: String,
        part: Option<AskPart>,
    },
    /// Whether this Kludge has `ask` (asked once per run).
    AskVerb,
    Status,
    Run(Item),
    /// `Import file…`'s candidates.
    Scan,
    /// A profile's values fetched again (`Ctrl+e`).
    EnvValues,
    /// The value an edit starts from (`EnvEdit::seq`).
    Edit(u64),
    /// An S3 folder's whole listing (3.31.1, `S3All::Loading`).
    S3All {
        node: usize,
        seq: u64,
    },
    /// The keys of an S3 folder that start with `lit` (3.32.0).
    S3Some {
        node: usize,
        seq: u64,
        lit: String,
    },
    /// A page of a DB table's rows (`DbRows::seq`).
    DbPage {
        node: usize,
        seq: u64,
    },
    /// The Import curl form's preview or import (`ImportForm::seq`), and
    /// what `http import --help` says.
    Form(u64),
    Support,
    /// `kludge --version` (HTTP's Edit and send, 3.18.0).
    Version,
    /// `http show --json` for the Edit and send form `seq`.
    EditShown(u64),
    /// An import from a link (`LinkState::seq`), and the presets its 401
    /// offers (3.24.0).
    Link(u64),
    LinkPresets(u64),
    /// `http presets --json` for the Edit and send form `seq`'s Auth row.
    EditPresets(u64),
    /// 3.31.0: `http providers save` from the provider form `seq`.
    ProviderSave(u64),
    /// 3.26.0: `http entries <collection> --json` (which requests have
    /// flows), an export, a flow deleted.
    Flows(String),
    Export,
}

/// `profile list`: (name, hint) per profile, and Kludge's active one.
type ProfileList = (Vec<(String, String)>, Option<String>);

pub(in crate::sources) enum Payload {
    Kids(Result<Vec<Built>, String>),
    /// A Ply 2.7.0 session level: what `ply ls --json` lists.
    Places(Result<ply::Listed, String>),
    Profiles(Result<ProfileList, String>),
    Presets(Result<Vec<parse::Preset>, String>),
    Text(Result<(String, bool), String>),
    /// A detail in pieces (a `kg` verb's stdout, then its stderr dim).
    Spans(Result<(Vec<Span>, bool), String>),
    /// A code hit's `kg show --json` (3.20.0): pieces, cut, the first
    /// line's number, the code's lines.
    Code(Result<(Vec<Span>, bool, u32, usize), String>),
    /// `http history show`: its pieces, truncated, and whether Kludge
    /// masked it (6.12.0).
    History(Result<(Vec<Span>, bool, bool), String>),
    /// A search's hits and its stderr note; why a vector search's answer
    /// is empty or partial (`Hits::why`).
    Hits(
        Result<(Vec<parse::Scored>, Option<String>), String>,
        Option<String>,
    ),
    /// Whether this Kludge has `ask`, and its dry run's plan (6.12.0).
    AskVerb(bool, Option<Result<parse::AskPlan, String>>),
    Status(String),
    /// A `ply run`'s footer line, and whether it started (3.22.1: Ply
    /// raised its window, so the panel hides). Kept across an epoch.
    InPly {
        line: String,
        went: bool,
    },
    /// Tokens fetched (by preset prefix); `copied`: one, for `Ctrl+c`.
    Tokens {
        list: Vec<(String, Result<TokenInfo, String>)>,
        copied: bool,
    },
    /// A run ended: the footer line, and a fetched token's expiry.
    Ran {
        ok: bool,
        status: String,
        token: Option<TokenInfo>,
    },
    Scan(Vec<files::Candidate>),
    /// `profile show`: the level (`Target::Kids`) or only the values
    /// (`Target::EnvValues`), `revealed` with `--reveal`.
    Env {
        profile: String,
        revealed: bool,
        entries: Result<Vec<parse::EnvEntry>, String>,
    },
    EditValue(Result<String, String>),
    /// `db rows`: the rows, and the key the next page starts after.
    DbPage(Result<(Vec<Built>, Option<String>), String>),
    /// `db get` (into `details`).
    DbValue(Result<parse::DbValue, String>),
    /// A `profile set` or `unset` ended: the footer line; the profile's
    /// level loads again.
    Saved {
        profile: String,
        status: String,
    },
    /// What `http import` takes (`--help`).
    Support(form::Support),
    /// The form's dry run, its import.
    Preview(Result<CurlPreview, String>),
    Import(Result<Imported, String>),
    /// `kludge --version`'s version (None: no version line, or no answer).
    Version(Option<(u32, u32, u32)>),
    /// A body to show formatted (a provider's, 3.18.0).
    Formatted(Result<super::http::Formatted, String>),
    /// What the Edit and send form starts from.
    EditShown(Result<super::http::edit::Original, String>),
    /// What a provider's form starts from (3.31.0): the runprovider
    /// request, the provider's body, and where that came from.
    EditProvider(Result<(super::http::edit::Original, String, String), String>),
    /// How saving provider `name`'s body went (3.31.0).
    ProviderSaved {
        name: String,
        got: Result<super::http::edit::ProviderSaved, String>,
    },
    /// How an import from a link ended (3.24.0).
    LinkDone(super::http::link::Outcome),
    /// `http presets --json` as choices (a 401's, the Auth row's).
    Choices(super::http::link::Choices),
    /// How many flows a collection has (3.26.0), or (3.37.0, Kludge
    /// 8.9.0) which of its requests they fill.
    Flows(Result<super::http::FlowsOf, String>),
    /// What exporting node `node`'s format said.
    Exported {
        node: usize,
        got: Result<super::http::export::Exported, String>,
    },
    /// `http entries delete` ended: the footer line; request `path` and
    /// `collection` list their flows again.
    FlowDeleted {
        collection: String,
        path: String,
        status: String,
    },
}

/// Where a profile key being added or edited goes.
pub struct ProfilePart {
    pub profile: String,
    /// `http` or `env`: always passed (`--http` / `--env`).
    pub part: String,
}

/// A profile key being added or edited (`sources::env`).
pub type EnvEdit = KeyEdit<ProfilePart>;

/// The candidates of `Import file…` (node ids), and whether a scan runs.
#[derive(Default)]
pub(in crate::sources) struct Scan {
    running: bool,
    ids: Option<Vec<usize>>,
}

pub(in crate::sources) struct Done {
    epoch: u64,
    target: Target,
    payload: Payload,
}

/// What copies a value (`KludgeSource::copier`).
pub(crate) type Copier = Arc<dyn Fn(&str) -> Result<(), String> + Send + Sync>;

pub struct KludgeSource {
    pub(in crate::sources) runner: Arc<dyn Runner>,
    pub(in crate::sources) bin: PathBuf,
    /// Kludge's menu or HTTP's (3.18.0).
    pub(in crate::sources) menu: Menu,
    /// Unreleased: freed once nothing reaches them (`compact`); an id is
    /// never handed out twice (`sweep::Arena`).
    pub(in crate::sources) nodes: Arena<Node>,
    /// The node the panel's paths start from (3.22.0): the top (0), or
    /// where the main menu's entry opened Kludge (`enter_at`).
    pub(in crate::sources) base: usize,
    pub(in crate::sources) start: Option<Start>,
    /// Config `kludge_profile`, or `http_profile` for HTTP's menu ("" =
    /// Kludge's active one).
    pub(in crate::sources) profile: String,
    /// Kludge's `[profiles] active` profile, once `profile list` ran.
    pub(in crate::sources) active: Option<String>,
    pub(in crate::sources) details: HashMap<u64, DetailState>,
    pub(in crate::sources) queries: HashMap<usize, QueryState>,
    /// DB tables' levels, by node.
    pub(in crate::sources) db: HashMap<usize, DbRows>,
    pub(in crate::sources) db_seq: u64,
    /// S3 folders' whole listings (3.31.1), by node.
    pub(in crate::sources) s3_all: HashMap<usize, S3All>,
    pub(in crate::sources) s3_seq: u64,
    /// S3 folders' narrowed listings (3.32.0), by node and the text they
    /// start with; each of their nodes' folder.
    pub(in crate::sources) s3_some: HashMap<(usize, String), S3Some>,
    pub(in crate::sources) s3_narrowed: HashMap<usize, usize>,
    /// Bumped by whatever changes an S3 folder's rows (3.32.0,
    /// `rows_gen`): any work taken in, a node made, a level dropped or
    /// asked again, a listing started.
    pub(in crate::sources) stamp: u64,
    /// The S3 folder a worker filters last (3.32.0): its `rows_gen`.
    pub(in crate::sources) s3_snap: std::cell::RefCell<Option<(u64, Arc<S3Snap>)>>,
    /// Fetched in this open, by preset prefix (never the token).
    pub(in crate::sources) tokens: HashMap<String, TokenInfo>,
    /// `http presets`, by prefix (the rows' hints).
    pub(in crate::sources) presets: HashMap<String, parse::Preset>,
    pub(in crate::sources) runs: HashMap<Item, Run>,
    /// `ply`, when found: the Ply session level lists `ply ls`.
    pub(crate) ply: Option<Arc<dyn Runner>>,
    /// The Ply session level a code hit opened (child `PICK`).
    pub(in crate::sources) picker: Option<usize>,
    /// A JSON detail's temp file the picker's run opens (3.19.0): deleted
    /// `outside::GRACE` after Kludge started on it, or when another takes
    /// its place (else at the next start).
    pub(in crate::sources) scratch: Option<PathBuf>,
    /// A picker's row to highlight once it loaded: (its node, the row).
    pub(in crate::sources) preselect: Option<(usize, usize)>,
    /// Each picker level's sessions and where a new one would open.
    pub(in crate::sources) picked: HashMap<usize, (Vec<ply::Session>, String)>,
    /// The row for the name typed at a picker: (its node, the row).
    pub(in crate::sources) typed: Option<(usize, ply::Choice)>,
    /// Config `run_places`: the place picked last, by root.
    pub(in crate::sources) places: std::collections::BTreeMap<String, String>,
    /// The `http show` detail shown revealed.
    pub(in crate::sources) revealed: Option<u64>,
    /// The level `visit` saw last (a Ply session level lists again when
    /// it is entered).
    pub(in crate::sources) last_level: Option<usize>,
    /// The newest curl command on the clipboard (the panel keeps it
    /// current): what the Import curl form starts with.
    pub(in crate::sources) clip_curl: Option<String>,
    /// The newest token-like clip (3.24.0): what a token field starts
    /// with, hidden.
    pub(in crate::sources) clip_token: Option<super::http::link::ClipToken>,
    /// Import from a link…: the link imported last and how it went, its
    /// rows' nodes, a token being pasted for it (3.24.0).
    pub(in crate::sources) link: Option<super::http::link::LinkState>,
    pub(in crate::sources) link_nodes: HashMap<Item, usize>,
    pub(in crate::sources) link_token: Option<super::http::link::TokenEdit>,
    pub(in crate::sources) link_seq: u64,
    /// The 401's presets were asked for (its `LinkState::seq`).
    pub(in crate::sources) link_presets_asked: u64,
    /// The link typed before the token field took the search text.
    pub(in crate::sources) link_query: Option<String>,
    /// The Import curl form while it is open, and what `http import`
    /// takes (asked once per run).
    pub(in crate::sources) form: Option<form::ImportForm>,
    pub(in crate::sources) support: Option<form::Support>,
    pub(in crate::sources) form_seq: u64,
    /// The `http ls` path of a request just imported: the panel opens
    /// there once HTTP is listed again.
    pub(in crate::sources) jump: Option<String>,
    /// 3.37.0: the flow (collection, name) a curl import just made: the
    /// panel opens at it in Flows once Flows is listed again.
    pub(in crate::sources) jump_flow: Option<(String, String)>,
    /// Lazy levels whose load on its way began before something changed
    /// them (an import): its answer is dropped and they load again.
    pub(in crate::sources) stale: HashSet<usize>,
    pub(in crate::sources) scan: Scan,
    /// `~`: where `Import file…` looks (`Downloads`, `Desktop`) and what
    /// `~/` in a typed path means.
    pub(crate) home: Option<PathBuf>,
    /// A first press waiting for its second (`CONFIRM`).
    pub(in crate::sources) armed: Armed,
    /// Profile values by profile name (`profile show`), masked unless
    /// revealed (`sources::env`).
    pub(in crate::sources) env: Envs,
    pub(in crate::sources) edit: Option<EnvEdit>,
    pub(in crate::sources) edit_seq: u64,
    pub(in crate::sources) status: Vec<String>,
    /// A run (or a go-to) reached Ply's window (3.22.1, `take_handoff`).
    pub(in crate::sources) handed_off: bool,
    /// Bumped when the profile changes or the tree resets: work started
    /// before is dropped when it comes back.
    pub(in crate::sources) epoch: u64,
    pub(in crate::sources) tx: Sender<Done>,
    pub(in crate::sources) rx: Receiver<Done>,
    /// A verb that embeds has run once (later calls get the short timeout).
    pub(in crate::sources) warm: Arc<AtomicBool>,
    /// Whether this Kludge reads queries from stdin (7.1.0; None: not
    /// asked yet; `reads_stdin`).
    pub(in crate::sources) query_stdin: Arc<Mutex<Option<bool>>>,
    /// The last `server status` showed a re-embed (3.12.1): each vector
    /// search asks again, so its note follows the progress.
    pub(in crate::sources) reembedding: Arc<AtomicBool>,
    /// The last `embeddings check` an empty or failed search ran, and
    /// when (one per `CHECK_FRESH`: it embeds a probe).
    pub(in crate::sources) checked: Checked,
    /// The `kludge embeddings check` node (`Item::EmbedCheck`).
    pub(in crate::sources) check: usize,
    /// Whether this Kludge has `ask` (None: not known yet), and when it
    /// was asked (again once `FRESH` is over: the config may change).
    pub(in crate::sources) ask_verb: Option<bool>,
    pub(in crate::sources) ask_asked: Option<Instant>,
    /// What `ask --dry-run --json` said (6.12.0): the agent an ask would
    /// use, or why there is none. None: not known, or an older Kludge.
    pub(in crate::sources) ask_plan: Option<Result<parse::AskPlan, String>>,
    /// This Kludge answered a dry run, so it is 6.12.0 or newer: it masks
    /// `http history show` itself, and Pluck does not.
    pub(in crate::sources) masks_history: bool,
    /// An answer's sources (by question), once its run ended.
    pub(in crate::sources) answers: HashMap<String, Vec<Found>>,
    /// Each question's `Ask: <q>` row (one node per question, made as it
    /// is typed), and the one asked last (`Last answer`, `Ctrl+o`).
    pub(in crate::sources) ask_nodes: HashMap<String, usize>,
    pub(in crate::sources) last_answer: Option<usize>,
    /// `kludge --version` (3.18.0, asked once by HTTP's menu: what the
    /// edit before a send needs); None until it answered.
    pub(in crate::sources) version: Option<(u32, u32, u32)>,
    pub(in crate::sources) version_asked: bool,
    /// Asked and not answered yet (3.33.1): the Import curl form waits
    /// for it, since flows need Kludge 8.1.0.
    pub(in crate::sources) version_wait: bool,
    /// Config `http_runprovider`: the runprovider request picked, by
    /// profile (3.18.0, Providers).
    pub(in crate::sources) runprovider: std::collections::BTreeMap<String, String>,
    /// The Edit and send form while it is open (3.18.0).
    pub(in crate::sources) edit_send: Option<super::http::edit::EditSend>,
    pub(in crate::sources) edit_send_seq: u64,
    /// 3.26.0: how many flows each collection has (`http entries <c>`,
    /// once per `http ls`; None while it is asked).
    pub(in crate::sources) flows: HashMap<String, Option<usize>>,
    /// Copies a value Pluck shows (an export's path): `paste::copy_text`,
    /// a fake in tests.
    pub(crate) copier: Copier,
    pub debounce_scale: f32,
    /// Unreleased (`sweep`): when the source was last opened or shown,
    /// and the arena's size after its last compaction.
    pub(in crate::sources) used: Instant,
    pub(in crate::sources) compacted: usize,
}

fn top(bin: &str) -> Built {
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
        Built::lazy(
            "Index",
            "Ctrl+Enter runs kludge kg index here",
            Item::IndexMenu,
        ),
        Built::help(Some("kg")),
    ];
    // 3.22.0: the account (the profile, login, logout) under Cloud, after
    // the services.
    let account = vec![
        Built::lazy("Profile", "", Item::ProfileMenu),
        Built::leaf(
            "Login",
            "kludge cloud login: stores credentials, no AWS calls",
            Item::Login,
        ),
        Built::leaf("Logout", "kludge cloud logout", Item::Logout),
    ];
    let cloud = vec![
        Built::lazy("S3", "", Item::S3),
        Built::lazy("DynamoDB", "", Item::Ddb),
        Built::lazy("Valkey", "", Item::Valkey),
        Built::lazy("Vault", "", Item::Vault),
        Built::group("Account", "profile, login, logout", Item::Account, account),
        Built::help(Some("cloud")),
    ];
    // 3.22.0: no longer a screen. Each child is where an entry of the main
    // menu opens Kludge (`Start`, `enter_at`); the order is `TOP`'s.
    Built::group(
        NAME,
        "",
        Item::Top,
        vec![
            Built::group("Search code", "", Item::Kg, kg),
            Built {
                hint: "notes and code, by meaning and text".into(),
                ..Built::query(ASK_ROW, QueryKind::Ask)
            },
            Built::lazy("Knowledge notes", "", Item::Notes),
            Built::lazy(
                "Open editor",
                "in one of your Ply sessions",
                Item::Sessions {
                    argv: vec![bin.to_string()],
                    root: None,
                },
            ),
            Built::group("Cloud", "", Item::Cloud, cloud),
            Built::lazy("Databases", "", Item::Db),
            Built::leaf(
                "Check tools",
                "Kludge's calls as Pluck makes them: exit codes, times (Ctrl+c copies)",
                Item::Doctor,
            ),
            Built::help(None),
        ],
    )
}

/// Where each `Start` is among the top's children (`top()`'s order).
fn start_child(start: Start) -> usize {
    match start {
        Start::KgTop => 0,
        Start::Ask => 1,
        Start::KludgeNotes => 2,
        Start::OpenEditor => 3,
        Start::Cloud => 4,
        Start::Db => 5,
        Start::Check => 6,
    }
}

/// An ask's run view (3.14.0): Kludge's notes dim on top (`vectors
/// unavailable: …`, `ask: nothing in the store matched; …`), the answer as
/// it streams, then why it failed, or its sources dim (they are rows
/// under its `Ask:` row, to open).
fn ask_spans(a: &AskOut, lines: &[(bool, String)], over: bool, spans: &mut Vec<Span>) {
    let error = a.error.as_deref().map(str::trim);
    for (err, line) in lines {
        let l = line.trim();
        // The failure's own stderr line repeats the error event.
        if l.is_empty() || error.is_some_and(|e| l.strip_prefix("ask: ") == Some(e)) {
            continue;
        }
        if *err || !l.starts_with('{') {
            spans.push(Span::dim(format!("{l}\n")));
        }
    }
    if !a.text.is_empty() {
        spans.push(Span::plain(a.text.trim_end().to_string()));
        spans.push(Span::plain("\n"));
    }
    if let Some(e) = error {
        spans.push(Span::plain(format!(
            "\nKludge could not answer: {}\n",
            parse::ask_failure(e)
        )));
        return;
    }
    if !a.done {
        if a.text.is_empty() && !over {
            spans.push(Span::dim(
                "asking… (Kludge finds the context, then the agent writes)\n",
            ));
        }
        return;
    }
    if a.sources.is_empty() {
        spans.push(Span::dim("\nsources: none\n"));
        return;
    }
    spans.push(Span::dim(format!(
        "\nsources ({}; Esc: open them under the Ask: row)\n",
        a.counts()
    )));
    for src in &a.sources {
        let score = src
            .shown_score()
            .map_or(String::new(), |s| format!("  {s:.2}"));
        spans.push(Span::dim(format!(
            "  {:<4}  {}{score}\n",
            src.kind, src.reference
        )));
    }
}

pub(in crate::sources) fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Run one call: logged as verb, exit code and time (never its output).
pub(in crate::sources) fn call(
    runner: &dyn Runner,
    args: &[String],
    timeout: Duration,
    cancel: Option<&AtomicBool>,
) -> Result<Output, String> {
    closed_hint(runner, |w| cli::call(&TOOL, w, args, timeout, cancel))
}

/// The first Kludge whose searches take `-` and read the query from
/// stdin (`notes search`, `kg search | symbol | show`).
pub const QUERY_STDIN: (u32, u32, u32) = (7, 1, 0);

/// Whether this Kludge reads a query from stdin (`QUERY_STDIN`), from
/// `kludge --version`, asked once per source (`known`). A `--version`
/// that did not run is asked again next time; one without a version is
/// an older Kludge.
fn reads_stdin(r: &dyn Runner, known: &Mutex<Option<bool>>) -> bool {
    if let Some(k) = *known.lock().unwrap_or_else(|e| e.into_inner()) {
        return k;
    }
    let (_, out) = r.run(&["--version".to_string()], LIST_TIMEOUT, None);
    let Ok(o) = out else {
        return false;
    };
    let v = parse::version(&o.text);
    let yes = v.is_some_and(|v| v >= QUERY_STDIN);
    say!(
        "kludge: {}; queries go {}",
        v.map_or("no version line".to_string(), |(a, b, c)| format!(
            "kludge {a}.{b}.{c}"
        )),
        if yes { "on stdin" } else { "in argv" }
    );
    *known.lock().unwrap_or_else(|e| e.into_inner()) = Some(yes);
    yes
}

/// `call` with `input` on stdin when there is one (a query, Kludge 7.1.0).
fn call_query(
    runner: &dyn Runner,
    args: &[String],
    input: Option<&str>,
    timeout: Duration,
    cancel: Option<&AtomicBool>,
) -> Result<Output, String> {
    match input {
        None => call(runner, args, timeout, cancel),
        Some(q) => closed_hint(runner, |w| {
            cli::call_input(&TOOL, w, args, Some(q.as_bytes()), timeout, cancel)
        }),
    }
}

/// The runner a call goes through, noting whether a failed call's stderr
/// says the store did not open (Kludge 7.0.0; `parse::store_closed`).
struct Watched<'a> {
    inner: &'a dyn Runner,
    closed: Mutex<Option<String>>,
}

impl Watched<'_> {
    fn note(
        &self,
        r: (Option<i32>, Result<Output, Failure>),
    ) -> (Option<i32>, Result<Output, Failure>) {
        if let Err(Failure::Exit(e)) = &r.1
            && let Some(hint) = parse::store_closed(e)
        {
            *self.closed.lock().unwrap_or_else(|e| e.into_inner()) = Some(hint);
        }
        r
    }
}

impl Runner for Watched<'_> {
    fn run(
        &self,
        args: &[String],
        timeout: Duration,
        cancel: Option<&AtomicBool>,
    ) -> (Option<i32>, Result<Output, Failure>) {
        self.note(self.inner.run(args, timeout, cancel))
    }

    fn run_in(
        &self,
        args: &[String],
        input: Option<&[u8]>,
        timeout: Duration,
        cancel: Option<&AtomicBool>,
    ) -> (Option<i32>, Result<Output, Failure>) {
        self.note(self.inner.run_in(args, input, timeout, cancel))
    }

    fn run_cap(
        &self,
        args: &[String],
        timeout: Duration,
        cap: usize,
    ) -> (Option<i32>, Result<Output, Failure>) {
        self.note(self.inner.run_cap(args, timeout, cap))
    }
}

/// `f`'s call through `runner`, logged as `cli` logs it; its failure is
/// the hint when the store did not open (no exit code after it), else
/// as `cli` words it.
fn closed_hint(
    runner: &dyn Runner,
    f: impl FnOnce(&dyn Runner) -> Result<Output, String>,
) -> Result<Output, String> {
    let w = Watched {
        inner: runner,
        closed: Mutex::new(None),
    };
    let res = f(&w);
    match w.closed.into_inner().unwrap_or_else(|e| e.into_inner()) {
        Some(hint) => res.map_err(|_| hint),
        None => res,
    }
}

/// A parser's answer for the call `args`: its error says Kludge's answer
/// could not be read (another Kludge's shape).
/// A name of an S3 folder matches the wildcard `q` (3.31.1): a
/// subfolder's with its `/` and without.
fn s3_name_hits(q: &str, t: &str) -> bool {
    parse::glob(q, t) || t.strip_suffix('/').is_some_and(|b| parse::glob(q, b))
}

/// A plain S3 listing (one page) of the folder at node `folder`, and,
/// when more may follow (3.32.0: Kludge's note says so, or the page is
/// S3's whole page), `S3_MORE` last.
fn s3_one_page(
    o: &Output,
    bucket: &str,
    prefix: &str,
    folder: usize,
) -> Result<Vec<Built>, String> {
    let mut v = parse::s3_page(&o.text, bucket, prefix)?;
    if parse::s3_more(&o.stderr, v.len()) {
        v.push(Built::leaf(S3_MORE, "", Item::S3More { folder }));
    }
    Ok(v)
}

pub(in crate::sources) fn read<T>(args: &[String], r: Result<T, String>) -> Result<T, String> {
    cli::read(&TOOL, args, r)
}

/// `call` keeping up to `cap` bytes of stdout (`db get`).
pub(in crate::sources) fn call_cap(
    runner: &dyn Runner,
    args: &[String],
    timeout: Duration,
    cap: usize,
) -> Result<Output, String> {
    closed_hint(runner, |w| cli::call_cap(&TOOL, w, args, timeout, cap))
}

/// `db get <table> <key> [--reveal] --json`: the value, whole (a cut
/// answer would not parse).
fn get_value(
    r: &dyn Runner,
    table: &str,
    key: &str,
    reveal: bool,
) -> Result<parse::DbValue, String> {
    let args = parse::db_get_args(table, key, reveal);
    let o = call_cap(r, &args, LIST_TIMEOUT, GET_CAP)?;
    if o.truncated {
        return Err("over 16 MiB: `kludge db get` in a terminal shows it".into());
    }
    read(&args, parse::db_value(&o.text))
}

/// The real value of a `db get --reveal` answer; never Kludge's mask.
fn real_db_value(v: parse::DbValue) -> Result<String, String> {
    if v.masked {
        Err("Kludge gave its mask, not the value".into())
    } else {
        Ok(v.value)
    }
}

/// A `db get` answer in the detail view: a masked one hidden (what
/// Kludge masked is not here; `Ctrl+e` fetches it), a revealed one as a
/// secret span (the panel shows it revealed), past `CAP` cut.
fn value_body(v: &parse::DbValue, json: Option<&super::http::Formatted>, revealed: bool) -> Body {
    // JSON (3.21.0): pretty and coloured; revealed, every piece secret.
    if let Some(f) = json.filter(|_| !v.masked) {
        return Body::Rich {
            spans: f.spans.clone(),
            truncated: f.truncated,
            run: None,
        };
    }
    let mut end = v.value.len().min(CAP);
    while !v.value.is_char_boundary(end) {
        end -= 1;
    }
    let text = v.value[..end].to_string();
    let truncated = end < v.value.len();
    if v.masked {
        Body::Rich {
            spans: vec![Span::secret(text), Span::dim("\n\nmasked by Kludge")],
            truncated,
            run: None,
        }
    } else if revealed {
        Body::Rich {
            spans: vec![Span::secret(text)],
            truncated,
            run: None,
        }
    } else {
        Body::Text { text, truncated }
    }
}

/// `call` with `input` on stdin (a value for `profile set`; it never goes
/// on the command line or into the log).
pub(in crate::sources) fn call_in(
    runner: &dyn Runner,
    args: &[String],
    input: Option<&[u8]>,
    timeout: Duration,
) -> Result<Output, String> {
    closed_hint(runner, |w| cli::call_in(&TOOL, w, args, input, timeout))
}

/// A `kg` verb's detail: its stdout, then what it said on stderr, dim
/// (stderr alone when stdout is empty).
fn run_spans(o: Output) -> (Vec<Span>, bool) {
    let out = parse::strip_ansi(&o.text);
    let err = parse::strip_ansi(&o.stderr);
    let err = err.trim_end();
    let mut spans = Vec::new();
    if out.trim().is_empty() {
        spans.push(Span::plain(format!("{err}\n")));
    } else {
        let nl = if out.ends_with('\n') { "" } else { "\n" };
        spans.push(Span::plain(format!("{out}{nl}")));
        if !err.is_empty() {
            spans.push(Span::dim(format!("\n{err}\n")));
        }
    }
    (spans, o.truncated)
}

/// `http history show <id>` (an answer's HTTP source, 3.14.0): its
/// pieces, truncated, and whether Kludge masked it. Kludge 6.12.0 masks
/// it itself (`masks`, or its stderr says so): each of its masks a secret
/// span, `masked by Kludge` dim below, nothing hidden by Pluck. An older
/// Kludge as a send's run view draws it (`history_spans`).
pub(in crate::sources) fn history_view(o: Output, masks: bool) -> (Vec<Span>, bool, bool) {
    if parse::history_masked(&o.stderr) {
        let mut spans = Vec::new();
        for (i, piece) in parse::strip_ansi(&o.text).split(KLUDGE_MASK).enumerate() {
            if i > 0 {
                spans.push(Span::secret(KLUDGE_MASK));
            }
            spans.push(Span::plain(piece));
        }
        spans.push(Span::dim("\nmasked by Kludge\n"));
        return (spans, o.truncated, true);
    }
    if masks {
        let (text, truncated) = text_of(o);
        return (vec![Span::plain(text)], truncated, false);
    }
    let (spans, truncated) = history_spans(o);
    (spans, truncated, false)
}

/// `http history show <id>` from a Kludge before 6.12.0 as a send's run
/// view draws it: a header or JSON field that holds a secret hidden until
/// `Ctrl+e` (that history keeps responses as they came).
fn history_spans(o: Output) -> (Vec<Span>, bool) {
    let mut spans = Vec::new();
    for line in parse::strip_ansi(&o.text).lines() {
        match parse::secret_span(line) {
            Some(r) => {
                spans.push(Span::plain(&line[..r.start]));
                spans.push(Span::secret(&line[r.clone()]));
                spans.push(Span::plain(format!("{}\n", &line[r.end..])));
            }
            None => spans.push(Span::plain(format!("{line}\n"))),
        }
    }
    (spans, o.truncated)
}

/// A detail's text: stdout, or stderr when stdout is empty (Kludge prints
/// its `--help` on stderr).
pub(in crate::sources) fn text_of(o: Output) -> (String, bool) {
    let text = if o.text.trim().is_empty() {
        &o.stderr
    } else {
        &o.text
    };
    (parse::strip_ansi(text), o.truncated)
}

/// A code hit's `kg show --json` (3.20.0): its lines as code; output
/// that is not its JSON (cut, or from a Kludge that does not say it)
/// shown as text, as before.
fn code_payload(o: Output) -> Payload {
    if !o.truncated
        && let Ok(shown) = parse::kg_show(&o.text)
    {
        let spans = shown.spans(&o.stderr);
        return Payload::Code(Ok((spans, false, shown.start, shown.code_lines())));
    }
    Payload::Text(Ok(text_of(o)))
}

/// A hit's `repo/path`: its root's last part, then the file under it.
fn hit_label(root: &str, file: &str) -> String {
    let root = root.trim_end_matches('/');
    let path = file
        .strip_prefix(root)
        .and_then(|p| p.strip_prefix('/'))
        .unwrap_or(file);
    format!("{}/{path}", parse::repo_name(root))
}

impl KludgeSource {
    pub fn new(bin: PathBuf) -> KludgeSource {
        let mut k = KludgeSource::with_runner(Arc::new(Bin(bin.clone())), bin);
        k.ply = crate::terminal::Installed::detect()
            .ply
            .map(|p| Arc::new(Bin(p)) as Arc<dyn Runner>);
        k
    }

    /// The `kludge` binary (Open in Kludge runs it in a Ply pane).
    pub fn bin(&self) -> &Path {
        &self.bin
    }

    pub fn with_runner(runner: Arc<dyn Runner>, bin: PathBuf) -> KludgeSource {
        KludgeSource::with_menu(runner, bin, Menu::Kludge)
    }

    /// The source id this tree answers as.
    pub(in crate::sources) fn sid(&self) -> SourceId {
        match self.menu {
            Menu::Kludge => SourceId::Kludge,
            Menu::Http => SourceId::Http,
        }
    }

    /// What the panel does for `op` on this tree's rows.
    pub(in crate::sources) fn act(&self, op: Op) -> Action {
        match self.menu {
            Menu::Kludge => Action::Kludge(op),
            Menu::Http => Action::Http(op),
        }
    }

    /// The root entry's name and the breadcrumb's first crumb.
    pub fn label(&self) -> &'static str {
        match self.menu {
            Menu::Kludge => NAME,
            Menu::Http => super::http::NAME,
        }
    }

    /// The config key this tree's profile is kept under.
    pub(in crate::sources) fn profile_key(&self) -> &'static str {
        match self.menu {
            Menu::Kludge => "kludge_profile",
            Menu::Http => "http_profile",
        }
    }

    /// A tree over `runner` carrying `menu` (Kludge's own, or HTTP's).
    pub fn with_menu(runner: Arc<dyn Runner>, bin: PathBuf, menu: Menu) -> KludgeSource {
        let (tx, rx) = mpsc::channel();
        let mut k = KludgeSource {
            runner,
            bin,
            menu,
            nodes: Arena::new(Node::gone()),
            base: 0,
            start: None,
            profile: String::new(),
            active: None,
            details: HashMap::new(),
            queries: HashMap::new(),
            db: HashMap::new(),
            db_seq: 0,
            s3_all: HashMap::new(),
            s3_seq: 0,
            s3_some: HashMap::new(),
            s3_narrowed: HashMap::new(),
            stamp: 0,
            s3_snap: std::cell::RefCell::new(None),
            tokens: HashMap::new(),
            presets: HashMap::new(),
            runs: HashMap::new(),
            ply: None,
            picker: None,
            scratch: None,
            preselect: None,
            picked: HashMap::new(),
            typed: None,
            places: std::collections::BTreeMap::new(),
            revealed: None,
            last_level: None,
            clip_curl: None,
            clip_token: None,
            link: None,
            link_nodes: HashMap::new(),
            link_token: None,
            link_seq: 0,
            link_presets_asked: 0,
            link_query: None,
            form: None,
            support: None,
            form_seq: 0,
            jump: None,
            jump_flow: None,
            stale: HashSet::new(),
            scan: Scan::default(),
            home: home_dir(),
            armed: Armed::default(),
            env: Envs::default(),
            edit: None,
            edit_seq: 0,
            status: Vec::new(),
            handed_off: false,
            epoch: 0,
            tx,
            rx,
            warm: Arc::new(AtomicBool::new(false)),
            query_stdin: Arc::new(Mutex::new(None)),
            reembedding: Arc::new(AtomicBool::new(false)),
            checked: Arc::new(Mutex::new(None)),
            check: 0,
            ask_verb: None,
            ask_asked: None,
            ask_plan: None,
            masks_history: false,
            answers: HashMap::new(),
            ask_nodes: HashMap::new(),
            last_answer: None,
            version: None,
            version_asked: false,
            version_wait: false,
            runprovider: std::collections::BTreeMap::new(),
            edit_send: None,
            edit_send_seq: 0,
            flows: HashMap::new(),
            copier: Arc::new(|t: &str| crate::paste::copy_text(t, true)),
            debounce_scale: 1.0,
            used: Instant::now(),
            compacted: 0,
        };
        let top = match menu {
            Menu::Kludge => top(&k.bin.to_string_lossy()),
            Menu::Http => super::http::top(),
        };
        k.insert(top);
        k.check = k.insert(Built::leaf(
            "kludge embeddings check",
            "each vector table against the embedder",
            Item::EmbedCheck,
        ));
        k
    }

    pub(in crate::sources) fn insert(&mut self, b: Built) -> usize {
        self.stamp += 1;
        let id = self.nodes.push(Node {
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

    pub(in crate::sources) fn insert_all(&mut self, v: Vec<Built>) -> Vec<usize> {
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

    pub(in crate::sources) fn pflag(&self) -> Vec<String> {
        if self.profile.is_empty() {
            Vec::new()
        } else {
            vec!["--profile".into(), self.profile.clone()]
        }
    }

    /// The node at `path` (child indices from the top; `PICK` is the Ply
    /// session level a code hit opened).
    pub(in crate::sources) fn resolve(&self, path: &[usize]) -> Option<usize> {
        let mut at = self.base;
        for &i in path {
            at = self.child(at, i)?;
        }
        Some(at)
    }

    /// Whether `path` stops resolving at a level that is (about to be)
    /// loading.
    pub(in crate::sources) fn reloading(&self, path: &[usize]) -> bool {
        let mut at = self.base;
        for &i in path {
            match self.child(at, i) {
                Some(c) => at = c,
                None => {
                    return matches!(self.nodes[at].kids, Kids::Lazy(Load::Idle | Load::Loading));
                }
            }
        }
        false
    }

    pub(in crate::sources) fn child(&self, at: usize, i: usize) -> Option<usize> {
        if i == PICK {
            self.picker
        } else if i & NARROW != 0 {
            // 3.32.0: a subfolder of `at`'s narrowed S3 listing.
            let c = i & !NARROW;
            (self.s3_narrowed.get(&c) == Some(&at)).then_some(c)
        } else {
            self.kids_of(at)?.get(i).copied()
        }
    }

    /// Ask's child index in the top level (tests).
    #[cfg(test)]
    pub fn ask_child(&self) -> Option<usize> {
        self.kids_of(0)?
            .iter()
            .position(|&c| self.nodes[c].item == Item::Query(QueryKind::Ask))
    }

    /// The temp file the next picked run opens (module docs of
    /// `crate::outside`); one left by an earlier pick goes now.
    pub fn set_scratch(&mut self, file: Option<PathBuf>) {
        if let Some(old) = std::mem::replace(&mut self.scratch, file) {
            crate::outside::remove(&old);
        }
    }

    /// A code hit's `Ctrl+Enter`: the Ply session level for typing `argv`,
    /// reached as child `PICK` of the level the panel shows.
    /// The command the place picker opens (tests).
    #[cfg(test)]
    pub fn picker_argv(&self) -> Option<&[String]> {
        match &self.nodes.get(self.picker?)?.item {
            Item::Sessions { argv, .. } => Some(argv),
            _ => None,
        }
    }

    pub fn set_picker(&mut self, argv: Vec<String>, root: Option<String>) {
        let n = self.insert(Built::lazy(
            "Open in editor",
            "",
            Item::Sessions { argv, root },
        ));
        self.picker = Some(n);
    }

    pub(in crate::sources) fn kids_of(&self, n: usize) -> Option<&Vec<usize>> {
        match &self.nodes.get(n)?.kids {
            Kids::Static(k) | Kids::Lazy(Load::Ready { kids: k, .. }) => Some(k),
            _ => None,
        }
    }

    /// The levels the root's search lists the loaded rows of: Kludge's
    /// notes, HTTP's requests.
    pub(in crate::sources) fn root_searched(&self) -> Vec<Item> {
        match self.menu {
            Menu::Kludge => vec![Item::Notes],
            Menu::Http => vec![Item::Http],
        }
    }

    /// The node of `want` in the tree as it is now (four levels deep:
    /// 3.22.0's Cloud › Account › Profile › a profile's keys). The arena
    /// keeps nodes of earlier loads, so a plain scan could find an old
    /// one.
    pub(in crate::sources) fn find(&self, want: &Item) -> Option<usize> {
        let mut level: Vec<usize> = self.kids_of(0)?.clone();
        for _ in 0..4 {
            if let Some(&c) = level.iter().find(|&&c| &self.nodes[c].item == want) {
                return Some(c);
            }
            level = level
                .iter()
                .filter_map(|&c| self.kids_of(c))
                .flatten()
                .copied()
                .collect();
        }
        None
    }

    /// Start at `start` (the main menu's entries, 3.22.0): the panel's paths
    /// start from that node. False for HTTP's tree.
    pub fn start_at(&mut self, start: Start) -> bool {
        if self.menu != Menu::Kludge {
            return false;
        }
        let Some(n) = self
            .kids_of(0)
            .and_then(|k| k.get(start_child(start)).copied())
        else {
            return false;
        };
        self.base = n;
        self.start = Some(start);
        true
    }

    /// Where `start_at` put the paths' start.
    pub fn start(&self) -> Option<Start> {
        self.start
    }

    /// The detail a leaf start shows at once (Check tools): its id.
    pub fn start_detail(&self) -> Option<u64> {
        (self.base != 0 && matches!(self.nodes[self.base].kids, Kids::Leaf))
            .then_some(self.base as u64)
    }

    /// Drop loaded levels: all of them (`None`), or those loaded longer
    /// ago than `older` (an open of the source). Details and query
    /// answers go too.
    pub(in crate::sources) fn reset(&mut self, older: Option<Duration>) {
        self.stamp += 1;
        for (_, n) in self.nodes.iter_mut() {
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
            self.presets.clear();
            // Runs of another profile that are over; a running one stays
            // (its end is still reported).
            self.runs.retain(|_, r| r.running());
            self.revealed = None;
            self.env.clear();
            self.edit = None;
            self.armed.clear();
            // Everything loads again; answers on their way are dropped.
            self.stale.clear();
            self.answers.clear();
            // Another profile may pick another agent.
            self.ask_asked = None;
            // And other keys: S3 folders are listed whole again.
            self.drop_s3();
        }
        self.details.clear();
        for q in self.queries.values() {
            if let Some(c) = &q.cancel {
                c.store(true, Ordering::Relaxed);
            }
        }
        self.queries.clear();
        self.drop_db(None);
    }

    /// Drop the listing of the DB table at node `n` (None: of every
    /// table), killing a page on its way; it lists again when next shown.
    pub(in crate::sources) fn drop_db(&mut self, n: Option<usize>) {
        let gone: Vec<usize> = match n {
            Some(n) => vec![n],
            None => self.db.keys().copied().collect(),
        };
        for n in gone {
            if let Some(c) = self.db.remove(&n).and_then(|st| st.cancel) {
                c.store(true, Ordering::Relaxed);
            }
        }
    }

    /// Drop the Cloud levels (after a login or logout).
    pub fn reset_cloud(&mut self) {
        let Some(cloud) = self.find(&Item::Cloud) else {
            return;
        };
        self.idle_below(cloud);
        self.details.clear();
        self.drop_s3();
    }

    /// Every S3 folder's whole and narrowed listings go (another profile,
    /// a login or logout).
    pub(in crate::sources) fn drop_s3(&mut self) {
        self.stamp += 1;
        self.s3_all.clear();
        self.s3_some.clear();
        self.s3_narrowed.clear();
    }

    pub(in crate::sources) fn idle_below(&mut self, n: usize) {
        self.stamp += 1;
        let kids: Vec<usize> = self.kids_of(n).cloned().unwrap_or_default();
        if let Kids::Lazy(load) = &mut self.nodes[n].kids {
            *load = Load::Idle;
        }
        for k in kids {
            self.idle_below(k);
        }
    }

    pub(in crate::sources) fn spawn(
        &self,
        target: Target,
        wake: &Waker,
        f: impl FnOnce(&dyn Runner) -> Payload + Send + 'static,
    ) {
        self.spawn_with(self.runner.clone(), target, wake, f);
    }

    pub(in crate::sources) fn spawn_with(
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
    pub(in crate::sources) fn receive(&mut self) {
        while let Ok(d) = self.rx.try_recv() {
            // 3.32.0: whatever came in, kept S3 rows are built again.
            self.stamp += 1;
            // A run's end is reported whatever happened since it started.
            if let (Target::Run(item), Payload::Ran { ok, status, token }) = (&d.target, &d.payload)
            {
                self.ran(item, *ok, status.clone(), token.clone());
                continue;
            }
            // So is the form's (a profile change does not touch it).
            if matches!(d.target, Target::Form(_) | Target::Support) {
                self.form_done(d.target, d.payload);
                continue;
            }
            // And what this Kludge is, and the Edit and send form's start.
            if let (Target::Version, Payload::Version(v)) = (&d.target, &d.payload) {
                self.version = *v;
                self.version_wait = false;
                continue;
            }
            if let (Target::EditShown(seq), Payload::EditShown(_)) = (&d.target, &d.payload) {
                let seq = *seq;
                if let Payload::EditShown(r) = d.payload {
                    self.edit_shown(seq, r);
                }
                continue;
            }
            if let (Target::EditShown(seq), Payload::EditProvider(_)) = (&d.target, &d.payload) {
                let seq = *seq;
                if let Payload::EditProvider(r) = d.payload {
                    self.edit_provider_shown(seq, r);
                }
                continue;
            }
            // 3.31.0: a provider's entry saved (or refused), whatever
            // happened since.
            if let (Target::ProviderSave(seq), Payload::ProviderSaved { .. }) =
                (&d.target, &d.payload)
            {
                let seq = *seq;
                if let Payload::ProviderSaved { name, got } = d.payload {
                    self.provider_saved(seq, name, got);
                }
                continue;
            }
            // An import from a link, and the presets a 401 offers (3.24.0).
            if let Target::Link(seq) | Target::LinkPresets(seq) | Target::EditPresets(seq) =
                d.target
            {
                match d.payload {
                    Payload::LinkDone(out) => self.link_done(seq, out),
                    Payload::Choices(got) if matches!(d.target, Target::LinkPresets(_)) => {
                        self.link_presets(seq, got)
                    }
                    Payload::Choices(got) => self.edit_presets(seq, got),
                    _ => {}
                }
                continue;
            }
            if let Payload::InPly { line, went } = d.payload {
                self.status.push(line);
                self.handed_off |= went;
                continue;
            }
            // 3.26.0: an export, a flow deleted, whatever happened since.
            if let Payload::Exported { node, got } = d.payload {
                self.exported(node, got);
                continue;
            }
            if let Payload::FlowDeleted {
                collection,
                path,
                status,
            } = d.payload
            {
                self.flow_deleted(collection, path, status);
                continue;
            }
            if d.epoch != self.epoch {
                continue;
            }
            match (d.target, d.payload) {
                (Target::Kids(n), Payload::Kids(r)) => self.loaded(n, r),
                (Target::S3All { node, seq }, Payload::Kids(r)) => self.s3_listed(node, seq, r),
                (Target::S3Some { node, seq, lit }, Payload::Kids(r)) => {
                    self.s3_some_listed(node, seq, lit, r)
                }
                (Target::Kids(n), Payload::Places(r)) => {
                    let kids = r.map(|sessions| self.picker_rows(n, sessions));
                    self.loaded(n, kids);
                }
                (Target::Kids(n), Payload::Profiles(r)) => {
                    let r = r.map(|(list, active)| {
                        self.active = active.clone();
                        // 3.22.0: the label generic, the product in the hint.
                        let follow = match &active {
                            Some(a) => format!("Active profile ({a})"),
                            None => "Active profile".into(),
                        };
                        let mut v = vec![Built::leaf(
                            &follow,
                            "Kludge's [profiles] active",
                            Item::ProfileFollow,
                        )];
                        let names: Vec<String> = list.iter().map(|(n, _)| n.clone()).collect();
                        v.extend(list.into_iter().map(|(name, hint)| {
                            Built::leaf(&name, &hint, Item::Profile(name.clone()))
                        }));
                        // Then each profile's keys, to look at and edit.
                        v.extend(names.into_iter().map(|name| {
                            Built::lazy(
                                &format!("{name} env"),
                                "its HTTP and Env keys",
                                Item::ProfileEnv { name },
                            )
                        }));
                        v
                    });
                    self.loaded(n, r);
                }
                (Target::Kids(n), Payload::Presets(r)) => {
                    let r = r.map(|list| {
                        let mut rows = Vec::new();
                        if !list.is_empty() {
                            rows.push(Built::leaf(
                                "Fetch all",
                                "fetch each preset's token (Kludge caches them)",
                                Item::FetchAll,
                            ));
                        }
                        for p in list {
                            let name = if p.name.trim().is_empty() {
                                p.prefix.clone()
                            } else {
                                p.name.trim().to_string()
                            };
                            rows.push(Built::leaf(
                                &name,
                                "",
                                Item::Preset {
                                    prefix: p.prefix.clone(),
                                },
                            ));
                            self.presets.insert(p.prefix.clone(), p);
                        }
                        rows
                    });
                    self.loaded(n, r);
                }
                (Target::Detail(id), Payload::Text(r)) => {
                    let st = match r {
                        Ok((t, trunc)) => DetailState::Ready(t, trunc),
                        Err(e) => DetailState::Failed(e),
                    };
                    self.details.insert(id, st);
                }
                (Target::Query { node, q, part }, Payload::Hits(r, why)) => {
                    let current = self
                        .queries
                        .get(&node)
                        .is_some_and(|s| s.ran.as_deref() == Some(q.as_str()));
                    if !current {
                        continue; // a newer query replaced it
                    }
                    let (rows, note) = match r {
                        Ok((v, note)) => {
                            let found = v
                                .into_iter()
                                .map(|h| Found {
                                    node: self.insert(h.row),
                                    kind: h.kind,
                                    score: h.score,
                                    text_only: h.text_only,
                                })
                                .collect();
                            (Ok(found), note)
                        }
                        Err(e) => (Err(e), None),
                    };
                    let hits = Hits { q, rows, note, why };
                    if let Some(s) = self.queries.get_mut(&node) {
                        match part {
                            Some(p) => {
                                s.parts.insert(p, hits);
                                if s.parts.len() == AskPart::ALL.len() {
                                    s.cancel = None;
                                }
                            }
                            None => {
                                s.results = Some(hits);
                                s.cancel = None;
                            }
                        }
                    }
                }
                (Target::AskVerb, Payload::AskVerb(known, plan)) => {
                    self.ask_verb = Some(known);
                    self.masks_history |= plan.is_some();
                    self.ask_plan = plan;
                }
                (Target::Detail(id), Payload::History(r)) => {
                    let st = match r {
                        Ok((spans, trunc, true)) => DetailState::Masked(spans, trunc),
                        Ok((spans, trunc, false)) => DetailState::Spans(spans, trunc),
                        Err(e) => DetailState::Failed(e),
                    };
                    self.details.insert(id, st);
                }
                (Target::Detail(id), Payload::Spans(r)) => {
                    let st = match r {
                        Ok((spans, trunc)) => DetailState::Spans(spans, trunc),
                        Err(e) => DetailState::Failed(e),
                    };
                    self.details.insert(id, st);
                }
                (Target::Detail(id), Payload::Code(r)) => {
                    let st = match r {
                        Ok((spans, truncated, first, lines)) => DetailState::Code {
                            spans,
                            truncated,
                            first,
                            lines,
                        },
                        Err(e) => DetailState::Failed(e),
                    };
                    self.details.insert(id, st);
                }
                (
                    Target::Kids(n),
                    Payload::Env {
                        profile,
                        revealed,
                        entries,
                    },
                ) => {
                    let r = entries.map(|list| {
                        let groups = env_groups(&profile, &list);
                        self.env.put(profile, revealed, list);
                        groups
                    });
                    self.loaded(n, r);
                }
                (
                    Target::EnvValues,
                    Payload::Env {
                        profile, entries, ..
                    },
                ) => match entries {
                    // Kept while still wanted (the reveal was not undone).
                    Ok(list) => {
                        self.env.put_revealed(profile, list);
                    }
                    Err(e) => {
                        self.env.reveal_failed();
                        self.status.push(e.lines().next().unwrap_or("").to_string());
                    }
                },
                (Target::Edit(seq), Payload::EditValue(r)) => {
                    if let Some(e) = self.edit.as_mut().filter(|e| e.seq == seq) {
                        e.value = Some(r);
                    }
                }
                (_, Payload::Saved { profile, status }) => {
                    self.status.push(status);
                    if let Some(n) = self.find(&Item::ProfileEnv { name: profile }) {
                        self.idle_below(n);
                    }
                }
                (Target::Scan, Payload::Scan(found)) => {
                    let home = self.home.clone();
                    let now = SystemTime::now();
                    let ids = found
                        .into_iter()
                        .map(|c| self.insert(candidate_row(&c, home.as_deref(), now)))
                        .collect();
                    self.scan = Scan {
                        running: false,
                        ids: Some(ids),
                    };
                }
                (Target::DbPage { node, seq }, Payload::DbPage(r)) => {
                    if self.db.get(&node).is_none_or(|st| st.seq != seq) {
                        continue; // a newer prefix replaced it
                    }
                    let page = r.map(|(rows, next)| {
                        let ids = self.insert_all(rows);
                        let more = next.as_ref().map(|_| {
                            self.insert(Built::leaf(
                                "more…",
                                &format!("the next {} rows", parse::DB_PAGE),
                                Item::DbMore { table: node },
                            ))
                        });
                        (ids, next, more)
                    });
                    if let Some(st) = self.db.get_mut(&node) {
                        st.loading = false;
                        st.cancel = None;
                        match page {
                            Ok((ids, next, more)) => {
                                st.rows.extend(ids);
                                st.next = next;
                                st.more = more;
                            }
                            Err(e) => st.error = Some(e),
                        }
                    }
                }
                (Target::Detail(id), Payload::Formatted(r)) => {
                    let st = match r {
                        Ok(f) => DetailState::Formatted(f),
                        Err(e) => DetailState::Failed(e),
                    };
                    self.details.insert(id, st);
                }
                (Target::Detail(id), Payload::DbValue(r)) => {
                    let st = match r {
                        Ok(v) => {
                            // Revealed (`--reveal`): the whole value is a
                            // secret, its pieces too.
                            let f = (!v.masked && v.value.len() <= CAP)
                                .then(|| super::http::json_text(&v.value, id & REVEAL_ID != 0))
                                .flatten();
                            DetailState::Value(v, f)
                        }
                        Err(e) => DetailState::Failed(e),
                    };
                    self.details.insert(id, st);
                }
                (_, Payload::Status(msg)) => self.status.push(msg),
                (Target::Flows(c), Payload::Flows(r)) => self.flows_known(c, r),
                (_, Payload::Tokens { list, copied }) => {
                    let (mut ok, mut bad, mut newer) = (0, 0, false);
                    let mut closed = None;
                    for (prefix, r) in list {
                        match r {
                            Ok(info) => {
                                ok += 1;
                                self.tokens.insert(prefix, info);
                            }
                            Err(e) => {
                                newer |= e == NEEDS_NEWER;
                                if parse::store_is_closed(&e) {
                                    closed = Some(e);
                                }
                                bad += 1;
                            }
                        }
                    }
                    self.status.push(if newer {
                        NEEDS_NEWER.to_string()
                    } else if let Some(hint) = closed {
                        hint
                    } else if copied {
                        "copied the token".to_string()
                    } else {
                        format!("{ok} fetched, {bad} failed")
                    });
                }
                _ => {}
            }
        }
    }

    /// A run ended: the footer says so; a login or logout reloads Cloud, a
    /// token's expiry goes into its row's hint.
    pub(in crate::sources) fn ran(
        &mut self,
        item: &Item,
        ok: bool,
        status: String,
        token: Option<TokenInfo>,
    ) {
        self.status.push(status);
        let kind = self.runs.get(item).map(|r| r.kind);
        if ok && matches!(kind, Some(RunKind::Login | RunKind::Logout)) {
            self.reset_cloud();
        }
        // An import adds a collection.
        if ok && kind == Some(RunKind::Import) {
            self.reload_http();
        }
        if let (Item::Preset { prefix }, Some(info)) = (item, token) {
            self.tokens.insert(prefix.clone(), info);
        }
        // An answer's sources become rows under its Answer row.
        if let Item::Answer { q } = item {
            let found = self.answer_sources(item);
            self.answers.insert(q.clone(), found);
        }
    }

    /// The sources `kludge ask --json` named in the run of `item`, as
    /// nodes (a source named twice once).
    pub(in crate::sources) fn answer_sources(&mut self, item: &Item) -> Vec<Found> {
        let Some(run) = self.runs.get(item) else {
            return Vec::new();
        };
        let mut seen = HashSet::new();
        let sources: Vec<parse::Scored> = {
            let o = lock(&run.out);
            let Some(a) = o.ask.as_ref() else {
                return Vec::new();
            };
            a.sources
                .iter()
                .filter(|s| seen.insert((s.kind.clone(), s.reference.clone())))
                .map(|s| parse::ask_source(s, &a.roots))
                .collect()
        };
        sources
            .into_iter()
            .map(|h| Found {
                node: self.insert(h.row),
                kind: h.kind,
                score: h.score,
                text_only: h.text_only,
            })
            .collect()
    }

    pub(in crate::sources) fn loaded(&mut self, n: usize, r: Result<Vec<Built>, String>) {
        // A level freed while it loaded (`compact`) takes nothing.
        if !matches!(
            self.nodes.get(n).map(|n| &n.kids),
            Some(Kids::Lazy(Load::Loading))
        ) {
            return;
        }
        // Asked for before the change that made it stale: once more.
        if self.stale.remove(&n) {
            self.nodes[n].kids = Kids::Lazy(Load::Idle);
            return;
        }
        let item = self.nodes[n].item.clone();
        // A new `http ls`: which requests have flows is asked again.
        if item == Item::Http {
            self.flows.clear();
        }
        let load = match r {
            Ok(mut v) => {
                // The menu's own rows around what was listed (HTTP's,
                // Tokens … Help, are its top level since 3.18.0).
                match item {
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
    pub(in crate::sources) fn ensure(&mut self, n: usize, wake: &Waker) {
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
                Payload::Kids(
                    call(r, &args, LIST_TIMEOUT, None).and_then(|o| read(&args, f(&o.text))),
                )
            }
        };
        let target = Target::Kids(n);
        self.nodes[n].kids = Kids::Lazy(Load::Loading);
        match item {
            Item::ProfileMenu => {
                let args = a(&["profile", "list"]);
                self.spawn(target, wake, move |r| {
                    Payload::Profiles(call(r, &args, LIST_TIMEOUT, None).and_then(|o| {
                        let got = parse::profiles(&o.text);
                        if got.0.is_empty() && !o.text.trim().is_empty() {
                            return read(&args, Err("no profile lines in `profile list`".into()));
                        }
                        Ok(got)
                    }))
                });
            }
            Item::Http => self.spawn(
                target,
                wake,
                list(with_p(a(&["http", "ls", "--json"])), parse::http_tree),
            ),
            // 3.26.0: a request with flows lists them (Kludge's rule for
            // which apply), `As saved` first; Export its collections.
            Item::Request { path } => {
                let args = a(&["http", "entries", &path, "--json"]);
                self.spawn(target, wake, move |r| {
                    Payload::Kids(
                        call(r, &args, LIST_TIMEOUT, None)
                            .and_then(|o| read(&args, super::http::flow_rows(n, &path, &o.text))),
                    )
                })
            }
            Item::Export => self.export_kids(n, wake),
            // 3.37.0: Flows, a section of its own (Kludge 8.9.0).
            Item::Flows => self.flows_kids(n, wake),
            Item::FlowTargets { collection, name } => {
                let args = a(&["http", "flows", "targets", &collection, &name, "--json"]);
                self.spawn(target, wake, move |r| {
                    Payload::Kids(call(r, &args, LIST_TIMEOUT, None).and_then(|o| {
                        read(
                            &args,
                            super::http::flow_target_rows(&collection, &name, &o.text),
                        )
                    }))
                })
            }
            // HTTP's History and Providers (3.18.0, `sources::http`).
            Item::HttpHistory => self.spawn(
                target,
                wake,
                list(
                    a(&["http", "history", "-n", super::http::HISTORY_N, "--json"]),
                    super::http::history_rows,
                ),
            ),
            Item::Providers => self.spawn(
                target,
                wake,
                list(
                    with_p(a(&["http", "providers", "--json"])),
                    super::http::provider_rows,
                ),
            ),
            Item::ProfileEnv { name } => {
                let revealed = self.env.revealing() == Some(name.as_str());
                let args = env_show_args(&name, None, revealed);
                self.spawn(target, wake, move |r| Payload::Env {
                    entries: call(r, &args, LIST_TIMEOUT, None)
                        .and_then(|o| read(&args, parse::env_entries(&o.text))),
                    profile: name,
                    revealed,
                })
            }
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
                    let roots = call(r, &args, LIST_TIMEOUT, None)
                        .and_then(|o| read(&args, parse::kg_roots(&o.text)));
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
            Item::RunproviderMenu => self.runprovider_kids(n, wake),
            Item::Tokens => {
                let args = with_p(a(&["http", "presets", "--json"]));
                self.spawn(target, wake, move |r| {
                    Payload::Presets(
                        call(r, &args, LIST_TIMEOUT, None)
                            .and_then(|o| read(&args, parse::presets(&o.text))),
                    )
                });
            }
            Item::Sessions { argv, .. } => {
                let Some(ply) = self.ply.clone() else {
                    self.nodes[n].kids = Kids::Lazy(Load::Ready {
                        kids: Vec::new(),
                        at: Instant::now(),
                    });
                    return;
                };
                self.spawn_with(ply, target, wake, move |r| {
                    // Ply 2.7.0: the places to open it in, never typed.
                    if let Some(v) = ply::ask_version(r, TOOL.log).filter(|v| *v >= ply::RUNS) {
                        return Payload::Places(ply::list_noted(r, TOOL.log, Some(v)));
                    }
                    let found = cli::ply_sessions(r, &argv, TOOL.log, LIST_TIMEOUT);
                    Payload::Kids(Ok(found
                        .into_iter()
                        .map(|(name, attached, hint)| {
                            let item = Item::Session {
                                name: name.clone(),
                                attached,
                                argv: argv.clone(),
                            };
                            Built::leaf(&name, &hint, item)
                        })
                        .collect()))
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
                            .and_then(|o| read(&args, s3_one_page(&o, &name, "", n))),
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
                            .and_then(|o| read(&args, s3_one_page(&o, &bucket, &prefix, n))),
                    )
                });
            }
            Item::Ddb => {
                let args = with_p(a(&["cloud", "ddb", "ls", "--json"]));
                self.spawn(target, wake, move |r| {
                    Payload::Kids(call(r, &args, LIST_TIMEOUT, None).and_then(|o| {
                        Ok(read(&args, parse::strings(&o.text, "ddb ls"))?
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
                        Ok(read(&args, parse::strings(&o.text, "valkey keys"))?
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
                        Ok(read(&args, parse::strings(&o.text, "vault ls"))?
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
                    Payload::Kids(call(r, &args, LIST_TIMEOUT, None).and_then(|o| {
                        let tables = parse::db_tables(&o.text);
                        // Text it has no table line in is not "no tables".
                        if tables.is_empty() && !o.text.trim().is_empty() {
                            return read(&args, Err("no table lines in `db list`".into()));
                        }
                        Ok(tables)
                    }))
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

    pub(in crate::sources) fn query_state(&mut self, node: usize) -> &mut QueryState {
        self.queries.entry(node).or_insert_with(|| QueryState {
            typed: String::new(),
            changed: Instant::now(),
            ran: None,
            cancel: None,
            results: None,
            parts: HashMap::new(),
        })
    }

    /// A query level: debounce what is typed, then run the verb on it
    /// (Ask Kludge…: its parts side by side), killing the calls it
    /// replaces.
    pub(in crate::sources) fn drive_query(
        &mut self,
        node: usize,
        kind: QueryKind,
        q: &str,
        wake: &Waker,
    ) {
        if kind == QueryKind::ImportFile {
            self.drive_import(node, q);
            return;
        }
        if kind == QueryKind::ImportLink {
            self.drive_link(q, wake);
            return;
        }
        if let QueryKind::Run(verb) = kind {
            let have = self
                .queries
                .get(&node)
                .and_then(|s| s.results.as_ref())
                .is_some_and(|h| h.q == q);
            if !q.is_empty() && !have {
                let id = self.insert(Built::leaf(
                    &format!("kludge kg {} {q}", verb.word()),
                    "Enter runs it",
                    Item::Run {
                        verb,
                        arg: q.to_string(),
                    },
                ));
                self.query_state(node).results = Some(Hits {
                    q: q.to_string(),
                    rows: Ok(vec![Found {
                        node: id,
                        kind: String::new(),
                        score: None,
                        text_only: false,
                    }]),
                    note: None,
                    why: None,
                });
            }
            return;
        }
        if kind == QueryKind::Ask && !q.is_empty() {
            self.ask_verb_known(wake);
            // The row to ask on, at once (the searches wait for the
            // debounce).
            self.answer_node(q);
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
        st.parts.clear();
        if kind != QueryKind::Ask {
            self.search_call(node, kind, None, q, &flag, wake);
            return;
        }
        for part in AskPart::ALL {
            self.search_call(node, part.kind(), Some(part), q, &flag, wake);
        }
    }

    /// The `Ask: <q>` row's node for question `q` (made once per
    /// question). Nothing runs until Enter on it: one model call per
    /// question asked, never per keystroke.
    pub(in crate::sources) fn answer_node(&mut self, q: &str) -> usize {
        if let Some(&n) = self.ask_nodes.get(q) {
            return n;
        }
        let n = self.insert(Built::leaf(
            &format!("Ask: {q}"),
            "Enter: Kludge's agent answers from your notes, code and HTTP history",
            Item::Answer { q: q.to_string() },
        ));
        self.ask_nodes.insert(q.to_string(), n);
        n
    }

    /// One search on a thread: `kind`'s verb on `q` (for `part` of Ask
    /// Kludge…), its hits and stderr note. A code search that found
    /// nothing says so when nothing is indexed (`kg roots`).
    pub(in crate::sources) fn search_call(
        &self,
        node: usize,
        kind: QueryKind,
        part: Option<AskPart>,
        q: &str,
        flag: &Arc<AtomicBool>,
        wake: &Waker,
    ) {
        let query = q.to_string();
        let stdin_known = self.query_stdin.clone();
        let warm = self.warm.clone();
        let reembedding = self.reembedding.clone();
        let checked = self.checked.clone();
        let embeds = kind.embeds();
        let parse = kind.parse();
        let flag = flag.clone();
        let target = Target::Query {
            node,
            q: q.to_string(),
            part,
        };
        self.spawn(target, wake, move |r| {
            let timeout = if embeds && !warm.load(Ordering::Relaxed) {
                EMBED_FIRST
            } else if embeds {
                EMBED_LATER
            } else {
                LIST_TIMEOUT
            };
            let stdin = kind.takes_stdin() && reads_stdin(r, &stdin_known);
            let (args, input) = kind.call(&query, stdin);
            let out = call_query(r, &args, input.as_deref(), timeout, Some(&flag));
            if embeds && out.is_ok() {
                warm.store(true, Ordering::Relaxed);
            }
            let res = out.and_then(|o| {
                let hits = read(&args, parse(&o.text))?;
                let mut note = parse::stderr_note(&o.stderr);
                if hits.is_empty() && note.is_none() && kind.code() {
                    note = nothing_indexed(r);
                }
                Ok((hits, note))
            });
            let why = if embeds {
                vector_why(r, &res, kind.table(), &reembedding, &checked)
            } else {
                None
            };
            Payload::Hits(res, why)
        });
    }

    /// Ask whether this Kludge has `ask`, and which agent would answer
    /// (once a minute at most, on a thread). `ask --dry-run --json`
    /// (6.12.0) names the agent, or says there is none, with no retrieval
    /// and no model call; a Kludge that refuses the flag is asked `ask
    /// --help` (6.10.0 prints its usage, an older one says `unknown
    /// argument "ask"`).
    pub(in crate::sources) fn ask_verb_known(&mut self, wake: &Waker) {
        if self.ask_asked.is_some_and(|t| t.elapsed() < FRESH) {
            return;
        }
        self.ask_asked = Some(Instant::now());
        let mut dry: Vec<String> = ["ask", "--dry-run", "--json"].map(String::from).to_vec();
        dry.extend(self.pflag());
        self.spawn(Target::AskVerb, wake, move |r| {
            // Exit 1 with no agent: its `error` line is the answer.
            let (_, out) = cli::answer(&TOOL, r, &dry, LIST_TIMEOUT, None);
            // A store that did not open (7.0.0): an ask would fail the
            // same way, so the row says why.
            if let Some(hint) = out
                .as_ref()
                .ok()
                .and_then(|o| parse::store_closed(&o.stderr))
            {
                return Payload::AskVerb(true, Some(Err(hint)));
            }
            if let Some(plan) = out.ok().and_then(|o| parse::ask_plan(&o.text)) {
                return Payload::AskVerb(true, Some(plan));
            }
            let args = vec!["ask".to_string(), "--help".to_string()];
            let t = Instant::now();
            let (code, out) = r.run(&args, LIST_TIMEOUT, None);
            say!(
                "kludge: ask --help exit {} in {} ms",
                code.map_or("none".into(), |c| c.to_string()),
                t.elapsed().as_millis()
            );
            let said = match out {
                Ok(o) => format!("{}{}", o.text, o.stderr),
                Err(Failure::Exit(e)) => e,
                Err(_) => return Payload::AskVerb(false, None),
            };
            Payload::AskVerb(parse::ask_known(&said), None)
        });
    }

    /// The `Ask:` row's hint: the agent the dry run named, or why there
    /// is none (an ask would fail the same way), else what it does.
    pub(in crate::sources) fn ask_hint(&self) -> String {
        match &self.ask_plan {
            Some(Ok(p)) => format!(
                "Enter: ask {} from your notes, code and HTTP history",
                p.agent
            ),
            Some(Err(m)) if m.starts_with("no agent configured") => {
                "no agent configured: set [search] ask_agent (kludge config edit)".into()
            }
            Some(Err(m)) => parse::ask_failure(m),
            None => "Enter: Kludge's agent answers from your notes, code and HTTP history".into(),
        }
    }

    /// A DB table's level: its first page at once, then a page for the
    /// typed key prefix once typing pauses (the call it replaces killed).
    pub(in crate::sources) fn drive_db(&mut self, node: usize, q: &str, wake: &Waker) {
        let debounce = DB_DEBOUNCE.mul_f32(self.debounce_scale);
        let st = self.db.entry(node).or_insert_with(|| DbRows {
            typed: String::new(),
            changed: Instant::now(),
            prefix: None,
            seq: 0,
            cancel: None,
            rows: Vec::new(),
            next: None,
            more: None,
            loading: false,
            error: None,
        });
        if st.typed != q {
            st.typed = q.to_string();
            st.changed = Instant::now();
            if !q.is_empty() {
                let w = wake.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(debounce + Duration::from_millis(10));
                    w();
                });
            }
        }
        if st.prefix.as_deref() == Some(q) || (!q.is_empty() && st.changed.elapsed() < debounce) {
            return;
        }
        if let Some(c) = st.cancel.take() {
            c.store(true, Ordering::Relaxed);
        }
        st.prefix = Some(q.to_string());
        st.rows.clear();
        st.next = None;
        st.more = None;
        st.error = None;
        self.db_seq += 1;
        let seq = self.db_seq;
        if let Some(st) = self.db.get_mut(&node) {
            st.seq = seq;
        }
        self.db_page(node, None, wake);
    }

    /// `Enter` on `more…`: the next page of the table at node `n`.
    pub fn more_rows(&mut self, n: usize, wake: &Waker) {
        let Some(after) = self
            .db
            .get(&n)
            .filter(|st| !st.loading)
            .and_then(|st| st.next.clone())
        else {
            return;
        };
        self.db_page(n, Some(after), wake);
    }

    /// Start a page of `db rows` for the table at node `n`, in its
    /// current listing.
    pub(in crate::sources) fn db_page(&mut self, n: usize, after: Option<String>, wake: &Waker) {
        let Item::DbTable { name } = &self.nodes[n].item else {
            return;
        };
        let name = name.clone();
        let Some(st) = self.db.get_mut(&n) else {
            return;
        };
        let flag = Arc::new(AtomicBool::new(false));
        st.cancel = Some(flag.clone());
        st.loading = true;
        let seq = st.seq;
        let prefix = parse::db_prefix(st.prefix.as_deref().unwrap_or(""));
        let args = parse::db_rows_args(&name, prefix, after.as_deref());
        self.spawn(Target::DbPage { node: n, seq }, wake, move |r| {
            Payload::DbPage(
                call(r, &args, LIST_TIMEOUT, Some(&flag))
                    .and_then(|o| read(&args, parse::db_page(&o.text, &name))),
            )
        });
    }

    /// A DB table's rows for `q`: what is loaded, then `loading…`,
    /// `more…` or why it stopped.
    pub(in crate::sources) fn table_rows(&self, n: usize, q: &str) -> Vec<Row> {
        let Some(st) = self.db.get(&n) else {
            return vec![self.info("loading…", INFO_ID)];
        };
        if st.prefix.as_deref() != Some(q) {
            return vec![self.info("searching…", INFO_ID)];
        }
        // Kludge filtered by the prefix sent (`db_prefix`); the typed text
        // can be half a byte longer.
        let mut out: Vec<Row> = st
            .rows
            .iter()
            .filter(
                |&&i| matches!(&self.nodes[i].item, Item::DbRow { key, .. } if key.starts_with(q)),
            )
            .map(|&i| self.row(i, None, String::new()))
            .collect();
        match (&st.error, st.more) {
            // An older Kludge: that row alone.
            (Some(e), _) if e == NEEDS_NEWER => return vec![self.info(NEEDS_NEWER, INFO_ID)],
            (Some(e), _) => out.push(self.info(e.lines().next().unwrap_or("failed"), INFO_ID)),
            _ if st.loading => out.push(self.info("loading…", INFO_ID)),
            (None, Some(m)) => out.push(self.row(m, None, String::new())),
            (None, None) if out.is_empty() && q.is_empty() => {
                out.push(self.info("no rows", INFO_ID))
            }
            (None, None) if out.is_empty() => {
                out.push(self.info(&format!("no key starts with {q}"), INFO_ID))
            }
            (None, None) => {}
        }
        out
    }

    /// Node `n`'s bucket and prefix (empty for a bucket) when it is an S3
    /// folder; None for anything else.
    pub(in crate::sources) fn s3_folder(&self, n: usize) -> Option<(String, String)> {
        match &self.nodes.get(n)?.item {
            Item::Bucket { name } => Some((name.clone(), String::new())),
            Item::S3Prefix { bucket, prefix } => Some((bucket.clone(), prefix.clone())),
            _ => None,
        }
    }

    /// Whether the S3 folder at `n` shows its whole listing (`S3All`):
    /// not when its level was loaded again since.
    fn s3_whole(&self, n: usize) -> bool {
        match (self.s3_all.get(&n), &self.nodes[n].kids) {
            (Some(S3All::Ready(at)), Kids::Lazy(Load::Ready { at: now, .. })) => at == now,
            _ => false,
        }
    }

    /// A wildcard typed at the S3 folder `n` (3.31.1): list it whole,
    /// once, unless that is on its way, done or failed. 3.32.0: one that
    /// starts with text lists only the keys starting with it
    /// (`drive_s3_some`), unless the whole folder is listed, on its way
    /// or failed.
    pub(in crate::sources) fn drive_s3_all(&mut self, n: usize, q: &str, wake: &Waker) {
        match self.s3_all.get(&n) {
            Some(S3All::Loading(_) | S3All::Failed(_)) => return,
            Some(S3All::Ready(_)) if self.s3_whole(n) => return,
            _ => {}
        }
        match parse::glob_literal(q) {
            // S3 compares the start as typed: a start that lists nothing
            // (other case, say) searches the whole folder, any case, once.
            Some(lit) if self.s3_none_start(n, lit) => self.list_s3_whole(n, wake),
            Some(lit) => self.drive_s3_some(n, lit, wake),
            None => self.list_s3_whole(n, wake),
        }
    }

    /// List the S3 folder `n` whole (3.31.1's listing; 3.32.0: Enter on
    /// `S3_MORE` too), unless that is on its way, done or failed.
    pub fn list_s3_whole(&mut self, n: usize, wake: &Waker) {
        let Some((bucket, prefix)) = self.s3_folder(n) else {
            return;
        };
        match self.s3_all.get(&n) {
            Some(S3All::Loading(_) | S3All::Failed(_)) => return,
            Some(S3All::Ready(_)) if self.s3_whole(n) => return,
            _ => {}
        }
        let at = if prefix.is_empty() {
            bucket.clone()
        } else {
            format!("{bucket}/{prefix}")
        };
        self.stamp += 1;
        self.s3_seq += 1;
        let seq = self.s3_seq;
        self.s3_all.insert(n, S3All::Loading(seq));
        let mut args: Vec<String> = ["cloud", "s3", "ls", &at, "--all", "--json"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        args.extend(self.pflag());
        self.spawn(Target::S3All { node: n, seq }, wake, move |r| {
            Payload::Kids(
                call(r, &args, LIST_TIMEOUT, None)
                    .and_then(|o| read(&args, parse::s3_page(&o.text, &bucket, &prefix))),
            )
        });
    }

    /// The narrowed listing of the S3 folder `n` that a wildcard starting
    /// with `lit` reads (3.32.0): the one of the longest text `lit` starts
    /// with.
    fn s3_some_for(&self, n: usize, lit: &str) -> Option<&S3Some> {
        self.s3_some
            .iter()
            .filter(|((f, l), _)| *f == n && lit.starts_with(l.as_str()))
            .max_by_key(|((_, l), _)| l.len())
            .map(|(_, s)| s)
    }

    /// Whether the narrowed listing a wildcard starting with `lit` reads
    /// came back empty: no key or subfolder starts with it as typed.
    pub(in crate::sources) fn s3_none_start(&self, n: usize, lit: &str) -> bool {
        matches!(self.s3_some_for(n, lit), Some(S3Some::Ready(v)) if v.is_empty())
    }

    /// List the keys of the S3 folder `n` that start with `lit` (3.32.0:
    /// `cloud s3 ls <bucket>/<prefix><lit> --all --json`), once, unless
    /// one that covers them is on its way, done or failed.
    fn drive_s3_some(&mut self, n: usize, lit: &str, wake: &Waker) {
        let Some((bucket, prefix)) = self.s3_folder(n) else {
            return;
        };
        if self.s3_some_for(n, lit).is_some() {
            return;
        }
        self.stamp += 1;
        self.s3_seq += 1;
        let seq = self.s3_seq;
        self.s3_some
            .insert((n, lit.to_string()), S3Some::Loading(seq));
        let at = format!("{bucket}/{prefix}{lit}");
        let mut args: Vec<String> = ["cloud", "s3", "ls", &at, "--all", "--json"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        args.extend(self.pflag());
        let lit = lit.to_string();
        self.spawn(Target::S3Some { node: n, seq, lit }, wake, move |r| {
            // Named below the folder, as its own rows are.
            Payload::Kids(
                call(r, &args, LIST_TIMEOUT, None)
                    .and_then(|o| read(&args, parse::s3_page(&o.text, &bucket, &prefix))),
            )
        });
    }

    /// A narrowed listing came back: its nodes, kept beside the folder's
    /// rows (a subfolder is reached as child `NARROW | node`).
    pub(in crate::sources) fn s3_some_listed(
        &mut self,
        n: usize,
        seq: u64,
        lit: String,
        r: Result<Vec<Built>, String>,
    ) {
        let key = (n, lit);
        if self.s3_some.get(&key) != Some(&S3Some::Loading(seq)) {
            return;
        }
        let got = match r {
            Ok(v) => {
                let ids = self.insert_all(v);
                for &c in &ids {
                    self.s3_narrowed.insert(c, n);
                }
                S3Some::Ready(ids)
            }
            Err(e) => S3Some::Failed(e),
        };
        self.s3_some.insert(key, got);
    }

    /// The whole listing of the S3 folder `n` came back: it becomes the
    /// folder's rows (a plain load on its way is then dropped).
    pub(in crate::sources) fn s3_listed(
        &mut self,
        n: usize,
        seq: u64,
        r: Result<Vec<Built>, String>,
    ) {
        if self.s3_all.get(&n) != Some(&S3All::Loading(seq)) {
            return;
        }
        match r {
            Ok(v) => {
                let at = Instant::now();
                let kids = self.insert_all(v);
                self.nodes[n].kids = Kids::Lazy(Load::Ready { kids, at });
                self.s3_all.insert(n, S3All::Ready(at));
            }
            Err(e) => {
                self.s3_all.insert(n, S3All::Failed(e));
            }
        }
    }

    /// What a wildcard `q` at the S3 folder `n` is matched over (3.32.0):
    /// the folder's whole listing when it is in, else the keys starting
    /// with its text; each with its child index. Err: the row to show
    /// instead (still listing, or why it failed).
    fn s3_glob_over(&self, n: usize, q: &str) -> Result<Vec<(usize, usize)>, Row> {
        if self.s3_whole(n)
            && let Some(kids) = self.kids_of(n)
        {
            return Ok(kids.iter().copied().enumerate().collect());
        }
        let failed = |e: &str| self.info(e.lines().next().unwrap_or("failed"), INFO_ID);
        match (self.s3_all.get(&n), parse::glob_literal(q)) {
            (Some(S3All::Failed(e)), _) => Err(failed(e)),
            (Some(S3All::Loading(_)), _) | (_, None) => Err(self.info(S3_SEARCHING, INFO_ID)),
            (_, Some(lit)) => match self.s3_some_for(n, lit) {
                // Nothing starts with it: the whole folder is listed next.
                Some(S3Some::Ready(ids)) if ids.is_empty() => Err(self.info(S3_SEARCHING, INFO_ID)),
                Some(S3Some::Ready(ids)) => Ok(ids.iter().map(|&c| (NARROW | c, c)).collect()),
                Some(S3Some::Failed(e)) => Err(failed(e)),
                _ => Err(self.info(S3_SEARCHING, INFO_ID)),
            },
        }
    }

    /// The S3 folder `n`'s names matching the wildcard `q` (3.31.1), from
    /// its whole listing (3.32.0: or the keys starting with its text);
    /// `searching all keys…` until that is in.
    pub(in crate::sources) fn s3_glob_rows(&self, n: usize, q: &str) -> Vec<Row> {
        let over = match self.s3_glob_over(n, q) {
            Ok(v) => v,
            Err(row) => return vec![row],
        };
        let rows: Vec<Row> = over
            .into_iter()
            .filter(|&(_, c)| s3_name_hits(q, &self.nodes[c].text))
            .map(|(i, c)| self.kid_row(i, c))
            .collect();
        if rows.is_empty() {
            return vec![self.info(&format!("no name in this folder matches {q}"), INFO_ID)];
        }
        rows
    }

    /// 3.32.0: how many entries typed text at the S3 folder `n` is matched
    /// against (its rows, or a narrowed listing's keys).
    fn s3_size(&self, n: usize) -> usize {
        let own = self.kids_of(n).map_or(0, Vec::len);
        let some = self
            .s3_some
            .iter()
            .filter(|((f, _), _)| *f == n)
            .map(|(_, s)| match s {
                S3Some::Ready(v) => v.len(),
                _ => 0,
            })
            .max()
            .unwrap_or(0);
        own.max(some)
    }

    /// 3.32.0: `rows_at` for typed text `q` at the S3 folder `n`, as a
    /// worker's job: over a copy of the folder's rows made once per change
    /// (`s3_snap`), the hits of subfolders already opened found now.
    fn s3_filter_job(&self, n: usize, q: &str) -> Option<super::FilterJob> {
        let glob = parse::is_glob(q);
        let (over, subs) = if glob {
            (self.s3_glob_over(n, q).ok()?, Vec::new())
        } else {
            let kids = self.kids_of(n)?;
            let lower = q.to_lowercase();
            // A subfolder opened already: its hits, in its place.
            let mut subs = Vec::new();
            for (i, &c) in kids.iter().enumerate() {
                if !matches!(self.nodes[c].kids, Kids::Leaf) && self.kids_of(c).is_some() {
                    let mut hits = Vec::new();
                    self.search(c, &lower, &mut vec![self.nodes[c].text.clone()], &mut hits);
                    subs.push((i, hits));
                }
            }
            (kids.iter().copied().enumerate().collect(), subs)
        };
        let path_stamp = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            (self.stamp, n, glob, over.len(), over.first(), over.last()).hash(&mut h);
            h.finish()
        };
        let snap = {
            let mut memo = self.s3_snap.borrow_mut();
            match &*memo {
                Some((k, s)) if *k == path_stamp => s.clone(),
                _ => {
                    let s = Arc::new(S3Snap {
                        rows: over.iter().map(|&(i, c)| self.kid_row(i, c)).collect(),
                        // A key (`S3_MORE` is no hit).
                        leaf: over
                            .iter()
                            .map(|&(_, c)| {
                                matches!(self.nodes[c].kids, Kids::Leaf)
                                    && !matches!(self.nodes[c].item, Item::S3More { .. })
                            })
                            .collect(),
                        lower: over
                            .iter()
                            .map(|&(_, c)| {
                                (
                                    self.nodes[c].text.to_lowercase(),
                                    self.nodes[c].hint.to_lowercase(),
                                )
                            })
                            .collect(),
                        names: over
                            .iter()
                            .map(|&(_, c)| self.nodes[c].text.clone())
                            .collect(),
                    });
                    *memo = Some((path_stamp, s.clone()));
                    s
                }
            }
        };
        let q = q.to_string();
        let none = glob.then(|| self.info(&format!("no name in this folder matches {q}"), INFO_ID));
        Some(Box::new(move |stop: &AtomicBool| {
            let mut out = Vec::new();
            let lower = q.to_lowercase();
            let mut subs = subs.into_iter().peekable();
            for i in 0..snap.rows.len() {
                if i.is_multiple_of(4096) && stop.load(Ordering::Relaxed) {
                    return Vec::new();
                }
                if glob {
                    if s3_name_hits(&q, &snap.names[i]) {
                        out.push(snap.rows[i].clone());
                    }
                    continue;
                }
                if subs.peek().is_some_and(|(at, _)| *at == i) {
                    if let Some((_, hits)) = subs.next() {
                        out.extend(hits);
                    }
                    continue;
                }
                let (t, h) = &snap.lower[i];
                if snap.leaf[i] && (t.contains(&lower) || h.contains(&lower)) {
                    out.push(snap.rows[i].clone());
                }
            }
            if out.is_empty()
                && let Some(r) = none
            {
                out.push(r);
            }
            out
        }))
    }

    /// The dim count of what is listed under `n`, when it is loaded.
    pub(in crate::sources) fn count(&self, n: usize) -> Option<usize> {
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

    pub(in crate::sources) fn row(&self, n: usize, child: Option<usize>, tag: String) -> Row {
        let node = &self.nodes[n];
        let text = match &node.item {
            Item::ProfileMenu => match self.effective_profile() {
                Some(p) => format!("Profile: {p}"),
                None => "Profile".into(),
            },
            Item::RunproviderMenu => self.runprovider_row().0,
            // 3.32.0: while the whole folder is listed.
            Item::S3More { folder }
                if matches!(self.s3_all.get(folder), Some(S3All::Loading(_))) =>
            {
                S3_LISTING.into()
            }
            _ => node.text.clone(),
        };
        let hint = match &node.item {
            Item::S3More { folder } => match self.s3_all.get(folder) {
                Some(S3All::Failed(e)) => e.lines().next().unwrap_or("failed").to_string(),
                _ => node.hint.clone(),
            },
            Item::ProfileMenu if self.profile.is_empty() => "Kludge's active profile".into(),
            Item::ProfileMenu => format!("chosen here (config {})", self.profile_key()),
            Item::Runprovider { path } if self.runprovider_path().as_deref() == Some(path) => {
                format!("{}  · in use", node.hint)
            }
            Item::Provider { saved: true, .. } => "saved entry".into(),
            Item::RunproviderMenu => self.runprovider_row().1,
            Item::Profile(p) if *p == self.profile => format!("{}  · in use", node.hint),
            Item::ProfileFollow if self.profile.is_empty() => "in use".into(),
            Item::Preset { prefix } => match self.presets.get(prefix) {
                Some(p) => parse::preset_hint(p, self.tokens.get(prefix), now_secs()),
                None => node.hint.clone(),
            },
            Item::ImportCurl => match &self.clip_curl {
                Some(c) => format!("from the clipboard: {}", parse::curl_target(c)),
                None => "paste a curl command, name its collection and request".into(),
            },
            Item::EnvKey {
                profile, part, key, ..
            } => self.env_hint(profile, part, key),
            Item::Answer { .. } => self.ask_hint(),
            Item::Query(QueryKind::ImportLink) => match self.link_ok() {
                Some(false) => super::http::link::LINK_OLDER.into(),
                _ => "an OpenAPI or Swagger link: kludge http import <url>".into(),
            },
            Item::Export => match self.export_ok() {
                Some(false) => super::http::export::older(self.version),
                _ => "Postman, curl or Hurl, into ~/Downloads".into(),
            },
            Item::Flows => match self.flows_ok() {
                Some(false) => super::http::flows_older(self.version),
                _ => node.hint.clone(),
            },
            _ => node.hint.clone(),
        };
        // A leaf (or a collection) with a run says how it is going.
        let tag = match self.runs.get(&node.item) {
            Some(r) if tag.is_empty() && matches!(node.kids, Kids::Leaf) => run_tag(r),
            Some(r) if matches!(node.item, Item::Folder { .. }) => run_tag(r),
            _ => tag,
        };
        // 3.27.0: a format this Kludge cannot write (Hurl before 8.2.0) is
        // dim and says what it needs.
        let (hint, dim) = match self.export_gate(&node.item) {
            Some(why) => (why, true),
            None => (hint, false),
        };
        Row::Node {
            source: self.sid(),
            text,
            hint,
            tag,
            id: n as u64,
            child,
            dim,
        }
    }

    pub(in crate::sources) fn info(&self, text: &str, id: u64) -> Row {
        Row::Node {
            source: self.sid(),
            text: String::new(),
            hint: text.to_string(),
            tag: String::new(),
            id,
            child: None,
            dim: true,
        }
    }

    /// Child `i` (node `c`) as its level lists it: a group with its count.
    fn kid_row(&self, i: usize, c: usize) -> Row {
        let group = !matches!(self.nodes[c].kids, Kids::Leaf);
        let tag = if group && !self.nodes[c].item.aside() {
            match self.count(c) {
                Some(n) => n.to_string(),
                // A request with flows, before they are listed.
                None if self.has_flows(c) => "flows".into(),
                None => String::new(),
            }
        } else {
            String::new()
        };
        self.row(c, group.then_some(i), tag)
    }

    /// A level's own rows (no search).
    pub(in crate::sources) fn level_rows(&self, n: usize) -> Vec<Row> {
        let kids = match &self.nodes[n].kids {
            Kids::Leaf => return Vec::new(),
            Kids::Query => return Vec::new(),
            Kids::Lazy(Load::Idle | Load::Loading) => return vec![self.info("loading…", INFO_ID)],
            Kids::Lazy(Load::Failed(e)) if e == NEEDS_NEWER => {
                return vec![self.info(NEEDS_NEWER, INFO_ID)];
            }
            Kids::Lazy(Load::Failed(e)) => {
                let first = e.lines().next().unwrap_or("failed");
                return vec![self.info(first, ERROR_ID | n as u64)];
            }
            Kids::Static(k) | Kids::Lazy(Load::Ready { kids: k, .. }) => k,
        };
        if kids.is_empty() {
            return vec![self.info(empty_line(&self.nodes[n].item), INFO_ID)];
        }
        let mut rows: Vec<Row> = kids
            .iter()
            .enumerate()
            .map(|(i, &c)| self.kid_row(i, c))
            .collect();
        // The sessions a Ply before 2.7.0 lists: typed into, as before.
        if kids
            .iter()
            .any(|&c| matches!(self.nodes[c].item, Item::Session { .. }))
        {
            rows.push(self.info(ply::OLDER, INFO_ID));
        }
        rows
    }

    /// The loaded leaves under `n` matching `q`, each tagged with the
    /// groups between `n` and it.
    pub(in crate::sources) fn search(
        &self,
        n: usize,
        q: &str,
        path: &mut Vec<String>,
        out: &mut Vec<Row>,
    ) {
        let Some(kids) = self.kids_of(n) else {
            return;
        };
        for (i, &c) in kids.iter().enumerate() {
            let node = &self.nodes[c];
            let hit = super::matches(&node.text, q) || super::matches(&node.hint, q);
            match node.kids {
                // 3.32.0: S3's `More keys…` row is no hit.
                Kids::Leaf if matches!(node.item, Item::S3More { .. }) => {}
                Kids::Leaf => {
                    if hit {
                        out.push(self.row(c, None, path.join(" › ")));
                    }
                }
                // A request with flows (3.26.0) is a hit itself.
                _ if matches!(node.item, Item::Request { .. }) => {
                    if hit {
                        out.push(self.row(c, None, path.join(" › ")));
                    }
                }
                // A DB table is a level of its own: found by its name in
                // the DB level.
                Kids::Query
                    if hit && path.is_empty() && matches!(node.item, Item::DbTable { .. }) =>
                {
                    out.push(self.row(c, Some(i), String::new()));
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

    pub(in crate::sources) fn query_rows(&self, n: usize, kind: QueryKind, q: &str) -> Vec<Row> {
        if kind == QueryKind::ImportFile {
            return self.import_rows(n, q);
        }
        if kind == QueryKind::ImportLink {
            return self.link_rows(q);
        }
        if q.is_empty() {
            let mut out = vec![self.info(kind.prompt(), INFO_ID)];
            // The answer asked last, to read again (`Ctrl+o` too).
            if kind == QueryKind::Ask
                && let Some(a) = self.last_answer.filter(|&a| self.has_run(a))
                && let Item::Answer { q } = &self.nodes[a].item
            {
                let mut r = self.row(a, None, String::new());
                if let Row::Node { text, .. } = &mut r {
                    *text = format!("Last answer: {q}");
                }
                out.push(r);
            }
            return out;
        }
        if kind == QueryKind::Ask {
            return self.ask_rows(n, q);
        }
        let hits = self
            .queries
            .get(&n)
            .and_then(|s| s.results.as_ref())
            .filter(|h| h.q == q);
        match hits {
            Some(h) => {
                let mut out = Vec::new();
                self.hits_rows(h, kind.embeds(), None, &mut out, |_| String::new());
                out
            }
            None => vec![self.info("searching…", INFO_ID)],
        }
    }

    /// A dim row saying why a search shows nothing (or what it fell back
    /// from); one of an embedding search offers `kludge embeddings
    /// check` (Enter runs it).
    pub(in crate::sources) fn why_row(&self, text: &str, check: bool) -> Row {
        if !check {
            return self.info(text, INFO_ID);
        }
        Row::Node {
            source: self.sid(),
            text: String::new(),
            hint: format!("{text}   Enter: check embeddings"),
            tag: String::new(),
            id: self.check as u64,
            child: None,
            dim: true,
        }
    }

    /// A search's rows into `out`: Kludge's note first (dim), then the
    /// hits tagged by `tag`; an error, or nothing, says so. `group`
    /// names the rows' group in those lines (Ask Kludge…).
    pub(in crate::sources) fn hits_rows(
        &self,
        h: &Hits,
        embeds: bool,
        group: Option<&str>,
        out: &mut Vec<Row>,
        tag: impl Fn(&Found) -> String,
    ) {
        let label = |t: &str| match group {
            Some(g) => format!("{g}: {t}"),
            None => t.to_string(),
        };
        match &h.rows {
            Err(e) => {
                let first = e.lines().next().unwrap_or("failed");
                // A store that did not open is no embedder's trouble.
                let check =
                    embeds && e != NEEDS_NEWER && e != "cancelled" && !parse::store_is_closed(e);
                out.push(self.why_row(&label(first), check));
                if let Some(w) = &h.why {
                    out.push(self.why_row(&label(w), true));
                }
            }
            Ok(rows) => {
                if let Some(note) = &h.note {
                    let check = embeds && parse::embed_trouble(note);
                    out.push(self.why_row(&label(note), check));
                } else if rows.is_empty() && h.why.is_none() {
                    out.push(self.why_row(&label("no hits"), embeds));
                }
                if let Some(w) = &h.why {
                    out.push(self.why_row(&label(w), true));
                }
                out.extend(rows.iter().map(|f| self.row(f.node, None, tag(f))));
            }
        }
    }

    /// Ask Kludge…'s rows for `q`: the `Ask: <q>` row (`kludge ask` on
    /// Enter) on top, its answer's sources under it once it ran (`Source
    /// · code 0.71`; a note's or an HTTP row's score is not a cosine and
    /// is left out), then Code (`kg search`), then Notes (the related
    /// search's, then the text search's it missed, a note both found
    /// once), each tagged `Group · kind score`. With a Kludge that has no
    /// `ask` the Ask row is a dim line at the bottom, so the first hit
    /// stays the first row.
    pub(in crate::sources) fn ask_rows(&self, n: usize, q: &str) -> Vec<Row> {
        // A text match the vector search fell back to says `text`, not 0.
        let score = |f: &Found| match f.score {
            _ if f.text_only => " text".to_string(),
            Some(s) => format!(" {s:.2}"),
            None => String::new(),
        };
        let mut out = Vec::new();
        if self.ask_verb != Some(false)
            && let Some(&a) = self.ask_nodes.get(q)
        {
            out.push(self.row(a, None, String::new()));
            for f in self.answers.get(q).into_iter().flatten() {
                let tag = format!("Source · {}{}", f.kind, score(f));
                out.push(self.row(f.node, None, tag));
            }
        }
        let Some(st) = self.queries.get(&n).filter(|s| s.ran.as_deref() == Some(q)) else {
            out.push(self.info("searching notes and code…", INFO_ID));
            return out;
        };
        let part = |p: AskPart| st.parts.get(&p).filter(|h| h.q == q);
        let (code, notes) = (AskPart::Code.group(), AskPart::Related.group());
        // Code.
        match part(AskPart::Code) {
            Some(h) => self.hits_rows(h, true, Some(code), &mut out, |f| {
                format!("{code} · {}{}", f.kind, score(f))
            }),
            None => out.push(self.info(&format!("{code}: searching…"), INFO_ID)),
        }
        // Notes: related first, then what only the text search found.
        let note_id = |f: &Found| match &self.nodes[f.node].item {
            Item::Note { id } => Some(id.clone()),
            _ => None,
        };
        let (related, text) = (part(AskPart::Related), part(AskPart::Text));
        let text_ids: HashSet<String> = text
            .and_then(|h| h.rows.as_ref().ok())
            .into_iter()
            .flatten()
            .filter_map(note_id)
            .collect();
        let mut listed = HashSet::new();
        match related {
            // Nothing related and nothing to say, but the text search
            // found some: those alone.
            Some(Hits {
                rows: Ok(rows),
                note: None,
                ..
            }) if rows.is_empty() && !text_ids.is_empty() => {}
            Some(h) => {
                self.hits_rows(h, true, Some(notes), &mut out, |f| {
                    // A text match the related search fell back to is a
                    // text hit, whoever else found it.
                    if f.text_only {
                        return format!("{notes} · text");
                    }
                    let both = note_id(f).is_some_and(|id| text_ids.contains(&id));
                    let also = if both { " · text" } else { "" };
                    format!("{notes} · related{}{also}", score(f))
                });
                for f in h.rows.iter().flatten() {
                    listed.extend(note_id(f));
                }
            }
            None => out.push(self.info(&format!("{notes}: searching…"), INFO_ID)),
        }
        match text {
            Some(Hits { rows: Ok(rows), .. }) => {
                let only: Vec<&Found> = rows
                    .iter()
                    .filter(|f| note_id(f).is_none_or(|id| !listed.contains(&id)))
                    .collect();
                out.extend(
                    only.iter()
                        .map(|f| self.row(f.node, None, format!("{notes} · text"))),
                );
            }
            Some(h) => self.hits_rows(h, false, Some(notes), &mut out, |_| String::new()),
            None if related.is_some() => {
                out.push(self.info(&format!("{notes}: searching…"), INFO_ID))
            }
            None => {}
        }
        if self.ask_verb == Some(false) {
            out.push(self.info(&format!("Ask: {NEEDS_NEWER}"), INFO_ID));
        }
        out
    }

    /// The node a row (or its run view) stands for (None for dim notes
    /// and error rows).
    pub(in crate::sources) fn node_index(&self, id: u64) -> Option<usize> {
        if id & ERROR_ID != 0 {
            return None;
        }
        let n = (id & !RUN_ID) as usize;
        self.nodes.contains(n).then_some(n)
    }

    pub(in crate::sources) fn node_of(&self, id: u64) -> Option<&Node> {
        self.node_index(id).map(|n| &self.nodes[n])
    }

    /// Whether node `n` has a run (going or done) in this open.
    pub fn has_run(&self, n: usize) -> bool {
        self.nodes
            .get(n)
            .is_some_and(|node| self.runs.contains_key(&node.item))
    }

    /// Footer words for the highlighted row.
    pub fn keys(&self, row: &Row) -> Vec<String> {
        let m = MOD_LABEL;
        let Row::Node { id, child, dim, .. } = row else {
            return Vec::new();
        };
        // 3.26.0: a request with flows, a flow, `As saved`, an export.
        if !*dim
            && let Some(n) = self.node_index(*id)
            && let Some(v) = self.flow_keys(n)
        {
            return v;
        }
        if child.is_some() {
            let mut v = vec!["Enter open".to_string()];
            match self.node_of(*id).map(|n| &n.item) {
                Some(item @ Item::Folder { path }) => {
                    v.push(if costs_money(path) {
                        format!("{m}Enter run (twice: costs money)")
                    } else {
                        format!("{m}Enter run")
                    });
                    if self.runs.contains_key(item) {
                        v.push(format!("{m}o last run"));
                    }
                }
                Some(Item::EnvPart { .. }) => v.push(format!("{m}n new key")),
                Some(Item::ProfileEnv { name }) => v.push(self.reveal_key(name)),
                _ => {}
            }
            v.push(format!("{m}r reload"));
            return v;
        }
        if *id == ASK_ID {
            return vec!["Enter ask Kludge".into()];
        }
        if *dim && *id == self.check as u64 {
            return vec!["Enter check embeddings".into()];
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
        let last = |what: &str| {
            self.runs
                .contains_key(&node.item)
                .then(|| format!("{m}o last {what}"))
        };
        let mut v: Vec<String> = match &node.item {
            // 3.30.0: Enter opens the request editable (Edit and send);
            // before Kludge 7.3.0 it is the request as sent, as before.
            Item::Request { path } => {
                let editable = self.opens_editable();
                let mut v = vec![if editable {
                    super::http::ENTER_OPEN.to_string()
                } else {
                    "Enter details".to_string()
                }];
                v.push(if costs_money(path) {
                    format!("{m}Enter send (twice: costs money)")
                } else {
                    format!("{m}Enter send")
                });
                if !editable {
                    v.push(format!("{m}Shift+Enter edit and send"));
                }
                v.extend([
                    format!("{m}c copy curl"),
                    format!("{m}t copy token"),
                    format!("{m}Shift+e open in Kludge"),
                ]);
                v
            }
            // 3.31.0: Enter opens it editable; before 7.3.0, its body.
            Item::Provider { .. } if self.opens_editable() => vec![
                super::http::ENTER_OPEN.to_string(),
                format!("{m}Enter send"),
            ],
            Item::Provider { .. } => vec!["Enter body".into(), format!("{m}Enter send")],
            Item::Runprovider { .. } => vec!["Enter use it".into()],
            Item::Preset { .. } => vec!["Enter fetch and show".into(), format!("{m}c copy token")],
            Item::FetchAll => vec!["Enter fetch every token".into()],
            Item::Note { .. } => vec!["Enter details".into(), format!("{m}c copy text")],
            Item::Hit { .. } => vec![
                "Enter source".into(),
                format!("{m}Enter open in Kludge"),
                format!("{m}c copy path:line"),
                format!("{m}p copy repo/path"),
            ],
            Item::IndexAll | Item::IndexRoot { .. } if self.runs.contains_key(&node.item) => {
                vec!["Enter last run".into(), format!("{m}Enter index again")]
            }
            Item::IndexAll | Item::IndexRoot { .. } => {
                vec!["Enter details".into(), format!("{m}Enter index")]
            }
            Item::Login => vec!["Enter log in".into()],
            Item::Logout => vec!["Enter log out".into()],
            Item::Profile(_) | Item::ProfileFollow => vec!["Enter use it".into()],
            Item::Session { .. } => vec!["Enter type it there".into()],
            Item::Place { .. } => vec!["Enter open it there".into()],
            Item::Run { .. } => vec!["Enter run".into()],
            Item::Answer { .. } if self.runs.contains_key(&node.item) => vec![
                "Enter the answer".into(),
                format!("{m}Enter ask again"),
                format!("{m}c copy answer"),
            ],
            Item::Answer { .. } => vec!["Enter ask".into()],
            Item::History { .. } => vec!["Enter the history entry".into()],
            Item::EmbedCheck => vec!["Enter check embeddings".into()],
            Item::ImportCurl => vec!["Enter fill in and import".into()],
            Item::ImportPath { bruno: true, .. } => vec![
                "Enter import".into(),
                format!("{m}Enter import linked (--link)"),
            ],
            Item::ImportPath { .. } => vec!["Enter import".into()],
            Item::LinkUrl { .. } => vec!["Enter import".into()],
            Item::LinkPreset { .. } => vec!["Enter import with this preset".into()],
            Item::LinkPaste { .. } => vec!["Enter paste a token (hidden, on stdin)".into()],
            Item::LinkDone { .. } => vec!["Enter open the collection".into()],
            Item::DbRow { .. } => vec!["Enter value".into(), format!("{m}c copy key")],
            Item::DbMore { .. } => vec!["Enter load more".into()],
            Item::S3More { .. } => vec!["Enter list the whole folder".into()],
            Item::EnvKey { profile, .. } => vec![
                "Enter edit".into(),
                format!("{m}c copy value"),
                self.reveal_key(profile),
                format!("{m}n new key"),
                format!("{m}Backspace delete"),
            ],
            _ => vec!["Enter details".into()],
        };
        let what = match &node.item {
            Item::Request { .. } | Item::Provider { .. } => "send",
            Item::Preset { .. } => "fetch",
            Item::Login | Item::Logout => "run",
            Item::ImportPath { .. } => "import",
            _ => "",
        };
        if !what.is_empty() {
            v.extend(last(what));
        }
        v
    }

    /// `Ctrl+Enter` on a row (or in its detail or run view): send, index,
    /// run again, or pick a Ply session for a code hit.
    pub fn ctrl_enter(&self, id: u64) -> Option<Op> {
        let n = self.node_index(id)?;
        match &self.nodes[n].item {
            Item::Request { .. }
            | Item::Provider { .. }
            | Item::IndexAll
            | Item::IndexRoot { .. }
            | Item::Login
            | Item::Logout
            | Item::Preset { .. }
            | Item::Folder { .. }
            | Item::Answer { .. }
            | Item::EmbedCheck
            | Item::ImportPath { bruno: false, .. }
            | Item::Entry { .. } => Some(Op::Run(n)),
            Item::AsSaved { of } => Some(Op::Run(*of)),
            Item::ImportCurl => Some(Op::ImportForm),
            Item::ImportPath { bruno: true, .. } => Some(Op::Link(n)),
            Item::Hit {
                file, line, root, ..
            } => Some(Op::Pick {
                argv: vec![
                    self.bin.to_string_lossy().into_owned(),
                    format!("{file}:{line}"),
                ],
                root: Some(root.clone()),
            }),
            _ => None,
        }
    }

    /// Whether the detail `id` is an answer's run view (Ask's `Ask:` row,
    /// 3.22.0: it opens expanded as its own kind).
    pub fn is_answer(&self, id: u64) -> bool {
        id & RUN_ID != 0
            && id & ERROR_ID == 0
            && matches!(self.node_of(id).map(|n| &n.item), Some(Item::Answer { .. }))
    }

    /// Whether row `id` is a code hit (a search's, a symbol, an answer's
    /// code source): `Alt+Down` and `Alt+Up` in a code view go between
    /// them (3.20.0).
    pub fn is_hit(&self, id: u64) -> bool {
        matches!(self.node_of(id).map(|n| &n.item), Some(Item::Hit { .. }))
    }

    /// A code hit's `repo/path:line` (3.21.0): what `Ctrl+p` copies on
    /// its row and the row's tooltip says (a chunk holding the symbol
    /// asked for: the symbol's first line).
    pub fn hit_place(&self, id: u64) -> Option<String> {
        if id & (ERROR_ID | RUN_ID) != 0 {
            return None;
        }
        let Some(Item::Hit {
            file,
            root,
            line,
            lit,
            ..
        }) = self.node_of(id).map(|n| &n.item)
        else {
            return None;
        };
        let at = lit.map_or(*line, |(a, _)| a);
        Some(format!("{}:{at}", hit_label(root, file)))
    }

    /// A code hit's preview (3.21.0, `code::Preview`): its symbol, kind
    /// and place, and its lines: `kg show`'s once they are here (Enter
    /// fetched them, or `wants_lines` at rest), else the snippet the
    /// search gave. Never a call of its own.
    pub fn hit_preview(&self, id: u64) -> Option<code::Preview> {
        if id & (ERROR_ID | RUN_ID) != 0 {
            return None;
        }
        let node = self.node_of(id)?;
        let Item::Hit {
            file,
            root,
            line,
            show,
            snippet,
            lit,
        } = &node.item
        else {
            return None;
        };
        let label = hit_label(root, file);
        // The hint of a search's or a symbol's row: `kind  repo/path:a-b`.
        let mut parts = node.hint.split("  ");
        let kind = parts.next().filter(|k| !k.is_empty() && !k.contains(' '));
        let at = match (kind, parts.next()) {
            (Some(_), Some(at)) if at.starts_with(&label) => at.to_string(),
            _ => format!("{label}:{line}"),
        };
        let symbol = show
            .as_deref()
            .and_then(|s| s.rsplit_once('#'))
            .map(|(_, s)| s.to_string())
            .unwrap_or_default();
        let ((lines, total), first) = match self.details.get(&id) {
            Some(DetailState::Code {
                spans,
                first,
                lines,
                ..
            }) => {
                let text: String = spans.iter().map(|s| s.text.as_str()).collect();
                let code: Vec<&str> = text.lines().take(*lines).collect();
                (code::Preview::code(file, &code.join("\n")), *first)
            }
            _ => (code::Preview::code(file, snippet), *line),
        };
        Some(code::Preview {
            symbol,
            kind: kind.unwrap_or_default().to_string(),
            at,
            place: self.hit_place(id)?,
            first,
            lines,
            total,
            lit: *lit,
            bare: false,
        })
    }

    /// Whether `kg show`'s lines are here for hit `id` (its preview shows
    /// them in place of the snippet).
    pub fn has_lines(&self, id: u64) -> bool {
        matches!(self.details.get(&id), Some(DetailState::Code { .. }))
    }

    /// Whether hit `id`, at rest under the cursor, is worth one `kg show`
    /// (3.21.0): it names a symbol, it has a line of snippet at most (a
    /// symbol's signature, an answer's source), and its lines were never
    /// asked for. The panel asks once (`open_detail`), and they are kept.
    pub fn wants_lines(&self, id: u64) -> bool {
        if id & (ERROR_ID | RUN_ID) != 0 || self.details.contains_key(&id) {
            return false;
        }
        matches!(
            self.node_of(id).map(|n| &n.item),
            Some(Item::Hit { show: Some(_), snippet, .. }) if snippet.lines().count() <= 1
        )
    }

    /// `Ctrl+Shift+e` in a code view (3.20.0): `kludge <file>:<line>` in
    /// the place picker, as `Ctrl+Enter` does, at `line`.
    pub fn open_at(&self, id: u64, line: u32) -> Option<Op> {
        let Some(Item::Hit { file, root, .. }) = self.node_of(id).map(|n| &n.item) else {
            return None;
        };
        Some(Op::Pick {
            argv: vec![
                self.bin.to_string_lossy().into_owned(),
                format!("{file}:{line}"),
            ],
            root: Some(root.clone()),
        })
    }

    /// `Ctrl+o` on a row: its last run.
    pub fn ctrl_o(&self, id: u64) -> Option<Op> {
        let n = self.node_index(id)?;
        self.has_run(n).then_some(Op::LastRun(n))
    }

    pub(in crate::sources) fn activate_node(&self, n: usize) -> Action {
        let item = &self.nodes[n].item;
        match item {
            Item::Runprovider { path } => self.act(Op::SetRunprovider(path.clone())),

            Item::Profile(p) => self.act(Op::SetProfile(p.clone())),
            Item::ProfileFollow => self.act(Op::SetProfile(String::new())),
            Item::Login | Item::Logout | Item::Preset { .. } | Item::ImportPath { .. } => {
                self.act(Op::Run(n))
            }
            Item::ImportCurl => self.act(Op::ImportForm),
            Item::LinkUrl { .. } | Item::LinkPreset { .. } => self.act(Op::ImportLink(n)),
            Item::LinkPaste { .. } => self.act(Op::LinkToken(n)),
            Item::LinkDone { collection } => self.act(Op::OpenCollection(collection.clone())),
            // 3.30.0: Enter on a request, a flow or `As saved` opens it
            // editable (Edit and send; Ctrl+Enter sends from there).
            Item::Request { .. } | Item::Entry { .. } if self.opens_editable() => {
                self.act(Op::EditSend(n))
            }
            Item::AsSaved { of } if self.opens_editable() => self.act(Op::EditSend(*of)),
            // 3.31.0: a provider too (the runprovider request, its body).
            Item::Provider { .. } if self.opens_editable() => self.act(Op::EditSend(n)),
            // Before Kludge 7.3.0 (never with flows, 8.1.0): a flow sends
            // with it, `As saved` without; an export.
            Item::Entry { .. } => self.act(Op::Run(n)),
            Item::AsSaved { of } => self.act(Op::Run(*of)),
            Item::ExportAs { .. } => self.act(Op::Export(n)),
            Item::EnvKey { .. } => self.act(Op::EditKey(n)),
            Item::FetchAll => self.act(Op::FetchAll),
            Item::DbMore { table } => self.act(Op::More(*table)),
            Item::S3More { folder } => self.act(Op::S3Whole(*folder)),
            Item::IndexAll | Item::IndexRoot { .. } | Item::Answer { .. }
                if self.runs.contains_key(item) =>
            {
                self.act(Op::LastRun(n))
            }
            Item::Answer { .. } | Item::EmbedCheck => self.act(Op::Run(n)),
            Item::Session {
                name,
                attached,
                argv,
            } => self.act(Op::TypeInto {
                session: name.clone(),
                attached: *attached,
                argv: argv.clone(),
            }),
            Item::Place { .. } => self.act(Op::RunIn(n)),
            _ => Action::Detail(n as u64),
        }
    }

    /// Start node `n`'s run unless it is running; the id of its run view.
    /// The output streams into the run while it goes; leaving the view
    /// does not stop it (`stop` does).
    pub fn start_run(&mut self, n: usize, wake: &Waker) -> Option<u64> {
        self.launch(n, false, wake)
    }

    /// `start_run` with `--link` (a Bruno folder's import).
    pub fn start_linked(&mut self, n: usize, wake: &Waker) -> Option<u64> {
        self.launch(n, true, wake)
    }

    /// The newest curl command on the clipboard (None: there is none).
    pub fn set_clipboard_curl(&mut self, cmd: Option<String>) {
        self.clip_curl = cmd;
    }

    /// Something was imported: HTTP lists again, also when a listing is
    /// on its way (it began before the import; its answer is dropped).
    pub fn reload_http(&mut self) {
        // 3.37.0: an import can make a flow; Flows lists again too.
        self.reload_flows();
        let Some(http) = self.find(&Item::Http) else {
            return;
        };
        match self.nodes[http].kids {
            Kids::Lazy(Load::Ready { .. } | Load::Failed(_)) => {
                self.nodes[http].kids = Kids::Lazy(Load::Idle);
            }
            Kids::Lazy(Load::Loading) => {
                self.stale.insert(http);
            }
            _ => {}
        }
        self.details.clear();
    }

    /// HTTP's index in the top level.
    pub fn http_index(&self) -> Option<usize> {
        self.kids_of(0)?
            .iter()
            .position(|&c| self.nodes[c].item == Item::Http)
    }

    /// Open the panel at the request with `http ls` path `path` once HTTP
    /// is listed (`take_jump`).
    pub fn jump_to(&mut self, path: String) {
        self.jump = Some(path);
    }

    /// Where `jump_to` asked to go, once HTTP is listed: the levels to
    /// open from the top (HTTP's index first) and the row to highlight
    /// there. HTTP alone when the request is not in the listing. None
    /// while HTTP loads (or nothing was asked).
    pub fn take_jump(&mut self) -> Option<(Vec<usize>, usize)> {
        self.receive();
        if self.jump_flow.is_some() {
            return self.take_flow_jump();
        }
        let want = self.jump.clone()?;
        let top = self.kids_of(0)?;
        let h = top.iter().position(|&c| self.nodes[c].item == Item::Http)?;
        let http = top[h];
        let found = match &self.nodes[http].kids {
            Kids::Lazy(Load::Ready { .. }) if !self.stale.contains(&http) => {
                self.request_at(http, &want)
            }
            Kids::Lazy(Load::Failed(_)) => None,
            _ => return None,
        };
        self.jump = None;
        Some(match found {
            Some((mut path, row)) => {
                path.insert(0, h);
                (path, row)
            }
            None => (vec![h], 0),
        })
    }

    /// The levels below `n` down to request `want` (child indices) and
    /// its row there.
    pub(in crate::sources) fn request_at(
        &self,
        n: usize,
        want: &str,
    ) -> Option<(Vec<usize>, usize)> {
        let kids = self.kids_of(n)?;
        for (i, &c) in kids.iter().enumerate() {
            match &self.nodes[c].item {
                Item::Request { path } if path == want => return Some((Vec::new(), i)),
                // A collection (an import from a link's, 3.24.0): opened.
                Item::Folder { path } if path == want => return Some((vec![i], 0)),
                Item::Folder { .. } => {
                    if let Some((mut p, row)) = self.request_at(c, want) {
                        p.insert(0, i);
                        return Some((p, row));
                    }
                }
                _ => {}
            }
        }
        None
    }

    /// Whether a second press within `CONFIRM` of a first one for `what`
    /// confirms it; a first press arms it.
    pub(in crate::sources) fn confirm(&mut self, what: String) -> bool {
        self.armed.confirm(what)
    }

    pub(in crate::sources) fn launch(
        &mut self,
        n: usize,
        linked: bool,
        wake: &Waker,
    ) -> Option<u64> {
        self.launch_with(n, linked, None, wake)
    }

    /// Send request node `n` once with the Edit and send form's `patch`
    /// (`--edit -`, the patch on stdin; `{}`: as saved).
    pub(in crate::sources) fn launch_edit(
        &mut self,
        n: usize,
        patch: String,
        wake: &Waker,
    ) -> Option<u64> {
        self.launch_with(n, false, Some(patch), wake)
    }

    /// `launch`; `edit`: an Edit and send (its patch).
    fn launch_with(
        &mut self,
        n: usize,
        linked: bool,
        edit: Option<String>,
        wake: &Waker,
    ) -> Option<u64> {
        // The runprovider request a provider's send goes to (3.18.0).
        let runprovider = match self.nodes.get(n).map(|x| &x.item) {
            Some(Item::Provider { .. }) => match self.runprovider_path() {
                Some(p) => Some(p),
                None => {
                    let why = self.runprovider_why();
                    self.status.push(why);
                    return None;
                }
            },
            _ => None,
        };
        let node = self.nodes.get(n)?;
        let item = node.item.clone();
        let id = RUN_ID | n as u64;
        if let Some(r) = self.runs.get(&item)
            && r.running()
        {
            lock(&r.out).viewing = true;
            return Some(id);
        }
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let p = self.pflag();
        let profile: Vec<String> = self
            .effective_profile()
            .map(str::to_string)
            .into_iter()
            .collect();
        let (kind, title, mut args, timeout) = match &item {
            // `--json` (3.18.0): the response formatted in the view.
            Item::Request { path } => {
                let mut a = s(&["http", "send", path, "-i", "--json"]);
                if edit.is_some() {
                    a.extend(s(&["--edit", "-"]));
                }
                let edited = match edit.as_deref() {
                    Some("{}") => " (as saved: nothing changed)",
                    Some(_) => " (edited)",
                    None => "",
                };
                (
                    RunKind::Send,
                    format!("kludge http send {}{edited}", node.text),
                    a,
                    SEND_TIMEOUT,
                )
            }
            // 3.26.0: with a flow (`--entry`; the edit after it).
            Item::Entry { path, name, .. } => {
                let mut a = s(&["http", "send", path, "-i", "--json", "--entry", name]);
                if edit.is_some() {
                    a.extend(s(&["--edit", "-"]));
                }
                let edited = match edit.as_deref() {
                    Some("{}") => " (as the flow has it: nothing changed)",
                    Some(_) => " (edited)",
                    None => "",
                };
                (
                    RunKind::Send,
                    format!("kludge http send {path} --entry {name}{edited}"),
                    a,
                    SEND_TIMEOUT,
                )
            }
            // 3.31.0: with the provider form's edit (after the fill).
            Item::Provider { name, .. } => {
                let path = runprovider.clone().unwrap_or_default();
                let mut a = s(&["http", "send", &path, "-i", "--json", "--provider", name]);
                if edit.is_some() {
                    a.extend(s(&["--edit", "-"]));
                }
                let edited = match edit.as_deref() {
                    Some("{}") => " (as filled: nothing changed)",
                    Some(_) => " (edited)",
                    None => "",
                };
                (
                    RunKind::Send,
                    format!("provider {name}: kludge http send {path}{edited}"),
                    a,
                    SEND_TIMEOUT,
                )
            }
            Item::Preset { prefix } => (
                RunKind::Token,
                format!("token: {}", node.text),
                s(&["http", "token", "--preset", prefix, "--json"]),
                TOKEN_TIMEOUT,
            ),
            Item::Login => {
                let mut a = s(&["cloud", "login"]);
                a.extend(profile);
                a.push("--json".into());
                (
                    RunKind::Login,
                    "kludge cloud login".into(),
                    a,
                    LOGIN_TIMEOUT,
                )
            }
            Item::Logout => {
                let mut a = s(&["cloud", "logout"]);
                a.extend(profile);
                (
                    RunKind::Logout,
                    "kludge cloud logout".into(),
                    a,
                    LOGOUT_TIMEOUT,
                )
            }
            Item::IndexAll => (
                RunKind::Index,
                "kludge kg index --all".into(),
                s(&["kg", "index", "--all"]),
                INDEX_TIMEOUT,
            ),
            Item::IndexRoot { root } => (
                RunKind::Index,
                format!("kludge kg index {root}"),
                s(&["kg", "index", root]),
                INDEX_TIMEOUT,
            ),
            Item::Folder { path } => {
                let mut a = s(&["http", "run", path]);
                // `http run` names the profile `--env`.
                if !self.profile.is_empty() {
                    a.extend(s(&["--env", &self.profile]));
                }
                (
                    RunKind::Collection,
                    format!("kludge http run {path}"),
                    a,
                    COLLECTION_TIMEOUT,
                )
            }
            Item::ImportPath { path, bruno } => {
                let mut a = s(&["http", "import", path]);
                let link = linked && *bruno;
                if link {
                    a.push("--link".into());
                }
                let short = files::shorten(Path::new(path), self.home.as_deref());
                (
                    RunKind::Import,
                    format!(
                        "kludge http import {short}{}",
                        if link { " --link" } else { "" }
                    ),
                    a,
                    IMPORT_TIMEOUT,
                )
            }
            // `--json` (6.8.0); `run_thread` asks again without it when
            // this Kludge does not know the flag.
            Item::EmbedCheck => (
                RunKind::Check,
                "kludge embeddings check".into(),
                s(&["embeddings", "check", "--json"]),
                CHECK_TIMEOUT,
            ),
            // The question on stdin (`-`): never on a command line `ps`
            // shows.
            Item::Answer { q } => (
                RunKind::Ask,
                format!("Ask: {q}"),
                s(&["ask", "-", "--json"]),
                ASK_TIMEOUT,
            ),
            _ => return None,
        };
        let input = match (&item, edit) {
            (Item::Answer { q }, _) => Some(q.clone().into_bytes()),
            // The patch on stdin, never in argv (`ps`) or the log.
            (Item::Request { .. } | Item::Entry { .. } | Item::Provider { .. }, Some(p)) => {
                Some(p.into_bytes())
            }
            _ => None,
        };
        if matches!(kind, RunKind::Send | RunKind::Token | RunKind::Ask) {
            args.extend(p);
        }
        // Asked again: the sources come from the new answer.
        if let Item::Answer { q } = &item {
            self.answers.remove(q);
            self.last_answer = Some(n);
        }
        // A REAL AWS collection: the first press only arms it.
        let money = match &item {
            Item::Request { path } | Item::Folder { path } | Item::Entry { path, .. } => {
                costs_money(path)
            }
            Item::Provider { .. } => runprovider.as_deref().is_some_and(costs_money),
            _ => false,
        };
        if money && !self.confirm(format!("run {item:?}")) {
            self.status.push(COSTS_MONEY.into());
            return None;
        }
        if !money {
            // Something else ran: a first press waiting is forgotten.
            self.armed.clear();
        }
        let out = Arc::new(Mutex::new(RunOut {
            viewing: true,
            ask: (kind == RunKind::Ask).then(AskOut::default),
            json_cap: if kind == RunKind::Send {
                super::http::SEND_JSON_CAP
            } else {
                0
            },
            ..RunOut::default()
        }));
        let cancel = Arc::new(AtomicBool::new(false));
        let run = Run {
            title: title.clone(),
            kind,
            since: Instant::now(),
            cancel: cancel.clone(),
            out: out.clone(),
        };
        self.runs.insert(item.clone(), run);
        let runner = self.runner.clone();
        let tx = self.tx.clone();
        let wake = wake.clone();
        let epoch = self.epoch;
        std::thread::spawn(move || {
            let payload = run_thread(
                &*runner,
                &args,
                input.as_deref(),
                timeout,
                &cancel,
                &out,
                kind,
                &title,
            );
            let _ = tx.send(Done {
                epoch,
                target: Target::Run(item),
                payload,
            });
            wake();
        });
        Some(id)
    }

    /// `Ctrl+k` in a run view: stop it. False when nothing runs.
    pub fn stop(&mut self, id: u64) -> bool {
        let Some(node) = self.node_of(id) else {
            return false;
        };
        match self.runs.get(&node.item) {
            Some(r) if id & RUN_ID != 0 && r.running() => {
                r.cancel.store(true, Ordering::Relaxed);
                true
            }
            _ => false,
        }
    }

    /// Whether `id` is a run view that is still going.
    pub fn running(&self, id: u64) -> bool {
        id & RUN_ID != 0
            && id != INFO_ID
            && self
                .node_of(id)
                .and_then(|n| self.runs.get(&n.item))
                .is_some_and(Run::running)
    }

    /// The run view of node `n`.
    pub(in crate::sources) fn run_detail(&self, n: usize) -> Option<Detail> {
        let node = self.nodes.get(n)?;
        let run = self.runs.get(&node.item)?;
        let o = lock(&run.out);
        let mut spans = Vec::new();
        if o.newer {
            spans.push(Span::plain(format!("{NEEDS_NEWER}\n")));
        } else {
            if o.ok {
                if run.kind == RunKind::Token {
                    spans.push(Span::dim("token    "));
                    match &o.token {
                        Some(t) => {
                            spans.push(Span::secret(t.clone()));
                            spans.push(Span::plain("\n"));
                        }
                        None => spans.push(Span::dim(
                            "dropped when its view closed; Enter fetches it again\n",
                        )),
                    }
                }
                for l in &o.summary {
                    spans.push(Span::plain(format!("{l}\n")));
                }
            }
            if let Some(a) = &o.ask {
                ask_spans(a, &o.lines, o.end.is_some(), &mut spans);
            }
            // A send's response, formatted (3.18.0).
            if let Some(f) = &o.send {
                spans.extend(f.spans.iter().cloned());
            }
            for (err, line) in o.lines.iter().filter(|_| o.ask.is_none()) {
                let secret = if run.kind == RunKind::Send {
                    parse::secret_span(line)
                } else {
                    None
                };
                let piece = |t: &str| if *err { Span::dim(t) } else { Span::plain(t) };
                match secret {
                    Some(r) => {
                        spans.push(piece(&line[..r.start]));
                        spans.push(Span::secret(&line[r.clone()]));
                        spans.push(piece(&format!("{}\n", &line[r.end..])));
                    }
                    None => spans.push(piece(&format!("{line}\n"))),
                }
            }
        }
        let state = match &o.end {
            None => RunState::Running { since: run.since },
            Some(e) => RunState::Done(e.clone()),
        };
        let truncated = o.truncated || o.send.as_ref().is_some_and(|f| f.truncated);
        Some(Detail {
            title: run.title.clone(),
            body: Body::Rich {
                spans,
                truncated,
                run: Some(state),
            },
        })
    }

    /// `Ctrl+c` (or `Ctrl+t`, `token`) on a row: copy what it stands for.
    /// Some(line) when it was copied at once; the slow ones report through
    /// `take_status`.
    pub fn copy(&mut self, id: u64, token: bool, wake: &Waker) -> Option<String> {
        let node = self.node_of(id)?.clone();
        let p = self.pflag();
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        match (&node.item, token) {
            (Item::Answer { .. }, false) => Some(self.copy_answer(self.node_index(id)?)),
            (Item::Request { path }, true) | (Item::Preset { prefix: path }, _) => {
                let preset = matches!(node.item, Item::Preset { .. });
                let mut args = if preset {
                    s(&["http", "token", "--preset", path, "--json"])
                } else {
                    s(&["http", "token", path, "--json"])
                };
                args.extend(p);
                let path = path.clone();
                self.spawn(Target::Status, wake, move |r| {
                    let got =
                        call(r, &args, TOKEN_TIMEOUT, None).and_then(|o| parse::token(&o.text));
                    match got {
                        // The token goes to the clipboard (history skips
                        // it) and is dropped here.
                        Ok((tok, info)) => match crate::paste::copy_text(&tok, false) {
                            Ok(()) if preset => Payload::Tokens {
                                list: vec![(path, Ok(info))],
                                copied: true,
                            },
                            Ok(()) => Payload::Status("copied the token".into()),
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
            // A DB row: its key (the value is in its detail).
            (Item::DbRow { key, .. }, false) => Some(match crate::paste::copy_text(key, true) {
                Ok(()) => format!("copied {key}"),
                Err(e) => e,
            }),
            (Item::Hit { file, line, .. }, false) => {
                let at = format!("{file}:{line}");
                Some(match crate::paste::copy_text(&at, true) {
                    Ok(()) => format!("copied {at}"),
                    Err(e) => e,
                })
            }
            // A profile's value: the real one, through the copy history
            // skips; fetched revealed when only the mask is here.
            (
                Item::EnvKey {
                    profile, part, key, ..
                },
                false,
            ) => {
                if let Some(v) = self.real_value(profile, part, key) {
                    return Some(match crate::paste::copy_text(&v, false) {
                        Ok(()) => format!("copied {key}"),
                        Err(e) => e,
                    });
                }
                let args = env_show_args(profile, Some(part), true);
                let (part, key) = (part.clone(), key.clone());
                self.spawn(Target::Status, wake, move |r| {
                    let got = call(r, &args, LIST_TIMEOUT, None)
                        .and_then(|o| read(&args, parse::env_entries(&o.text)))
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

    // ───────── Import file… (3.9.0) ─────────

    /// The typed text's row (a path), and a scan when the level is new.
    pub(in crate::sources) fn drive_import(&mut self, node: usize, q: &str) {
        let have = self
            .queries
            .get(&node)
            .and_then(|s| s.results.as_ref())
            .is_some_and(|h| h.q == q);
        if have {
            return;
        }
        let ids = if q.starts_with('/') || q.starts_with('~') {
            let path = files::expand(q, self.home.as_deref());
            let bruno = files::kind_of(&path, path.is_dir()) == Some(files::Kind::Bruno);
            let hint = if bruno {
                "Bruno folder · Ctrl+Enter keeps it linked"
            } else if path.exists() {
                "Enter imports it"
            } else {
                "not found (yet)"
            };
            let item = Item::ImportPath {
                path: path.to_string_lossy().into_owned(),
                bruno,
            };
            vec![self.insert(Built::leaf(&format!("Import {q}"), hint, item))]
        } else {
            Vec::new()
        };
        let rows = ids
            .into_iter()
            .map(|node| Found {
                node,
                kind: String::new(),
                score: None,
                text_only: false,
            })
            .collect();
        self.query_state(node).results = Some(Hits {
            q: q.to_string(),
            rows: Ok(rows),
            note: None,
            why: None,
        });
    }

    /// Look in `~/Downloads` and `~/Desktop` on a thread (each time the
    /// level is entered; what was found before shows meanwhile).
    pub(in crate::sources) fn start_scan(&mut self, wake: &Waker) {
        if self.scan.running {
            return;
        }
        let Some(home) = self.home.clone() else {
            self.scan.ids = Some(Vec::new());
            return;
        };
        self.scan.running = true;
        let roots = vec![home.join("Downloads"), home.join("Desktop")];
        self.spawn(Target::Scan, wake, move |_| {
            let t = Instant::now();
            let found = files::scan(&roots, SystemTime::now());
            say!(
                "kludge: {} import candidates in {} ms",
                found.len(),
                t.elapsed().as_millis()
            );
            Payload::Scan(found)
        });
    }

    pub(in crate::sources) fn import_rows(&self, n: usize, q: &str) -> Vec<Row> {
        let mut out: Vec<Row> = match self.queries.get(&n).and_then(|s| s.results.as_ref()) {
            Some(Hits {
                q: rq,
                rows: Ok(rows),
                ..
            }) if rq == q => rows
                .iter()
                .map(|f| self.row(f.node, None, String::new()))
                .collect(),
            _ => Vec::new(),
        };
        let ql = q.to_lowercase();
        let home = self.home.clone();
        match &self.scan.ids {
            None => out.push(self.info("looking in ~/Downloads and ~/Desktop…", INFO_ID)),
            Some(ids) => {
                for &i in ids {
                    let Item::ImportPath { path, .. } = &self.nodes[i].item else {
                        continue;
                    };
                    let short = files::shorten(Path::new(path), home.as_deref());
                    if super::matches(&short, &ql) || super::matches(path, &ql) {
                        out.push(self.row(i, None, String::new()));
                    }
                }
            }
        }
        if out.is_empty() {
            out.push(self.info(QueryKind::ImportFile.prompt(), INFO_ID));
        }
        out
    }

    // ───────── profile env (3.9.0; `sources::env` since 3.12.0) ─────────

    /// A key row's hint: its value, a secret one masked unless revealed.
    pub(in crate::sources) fn env_hint(&self, profile: &str, part: &str, key: &str) -> String {
        self.env.hint(profile, part, key)
    }

    #[cfg(test)]
    pub(in crate::sources) fn shows_secrets(&self, profile: &str) -> bool {
        self.env.shows_secrets(profile)
    }

    /// The real value when it is here (not secret, or revealed).
    pub(in crate::sources) fn real_value(
        &self,
        profile: &str,
        part: &str,
        key: &str,
    ) -> Option<String> {
        self.env.real_value(profile, part, key)
    }

    pub(in crate::sources) fn reveal_key(&self, profile: &str) -> String {
        self.env.reveal_key(profile)
    }

    /// The profile whose keys `path` is in (its `<name> env` level or
    /// below).
    pub fn env_scope(&self, path: &[usize]) -> Option<String> {
        let mut at = self.base;
        let mut found = None;
        for &i in path {
            at = self.child(at, i)?;
            if let Item::ProfileEnv { name } = &self.nodes[at].item {
                found = Some(name.clone());
            }
        }
        found
    }

    /// Mask the revealed profile again (`Envs::unreveal`): its level
    /// loads masked again.
    pub(in crate::sources) fn unreveal(&mut self) {
        let Some(p) = self.env.unreveal(KLUDGE_MASK) else {
            return;
        };
        if let Some(n) = self.find(&Item::ProfileEnv { name: p }) {
            self.idle_below(n);
        }
    }

    /// `Enter` on a key: fetch its real value for the edit field.
    pub fn begin_edit(&mut self, n: usize, wake: &Waker) -> Option<String> {
        let Item::EnvKey {
            profile,
            part,
            key,
            secret,
        } = self.nodes.get(n)?.item.clone()
        else {
            return None;
        };
        self.edit_seq += 1;
        let seq = self.edit_seq;
        let args = env_show_args(&profile, Some(&part), true);
        let (p2, k2) = (part.clone(), key.clone());
        self.spawn(Target::Edit(seq), wake, move |r| {
            Payload::EditValue(
                call(r, &args, LIST_TIMEOUT, None)
                    .and_then(|o| read(&args, parse::env_entries(&o.text)))
                    .and_then(|list| find_value(list, &p2, &k2)),
            )
        });
        let msg = format!("fetching {key}…");
        self.edit = Some(KeyEdit::existing(
            ProfilePart { profile, part },
            key,
            secret,
            seq,
        ));
        Some(msg)
    }

    #[cfg(test)]
    pub fn editing(&self) -> Option<&EnvEdit> {
        self.edit.as_ref()
    }

    /// `Fetch all`: each preset's token in turn, in the background; the
    /// tokens are dropped (Kludge caches them), the expiries kept.
    pub fn fetch_all(&mut self, wake: &Waker) {
        let p = self.pflag();
        let prefixes: Vec<String> = self
            .find(&Item::Tokens)
            .and_then(|t| self.kids_of(t))
            .map(|k| {
                k.iter()
                    .filter_map(|&c| match &self.nodes[c].item {
                        Item::Preset { prefix } => Some(prefix.clone()),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default();
        self.spawn(Target::Status, wake, move |r| Payload::Tokens {
            list: fetch_tokens(r, &prefixes, &p),
            copied: false,
        });
        self.status.push("fetching every token…".into());
    }

    #[cfg(test)]
    pub(in crate::sources) fn node_text(&self, id: u64) -> &str {
        &self.nodes[id as usize].text
    }
}

/// A profile's keys, edited in the panel's search field (3.9.0).
impl KeyEditor for KludgeSource {
    fn edit_hint(&self, naming: bool) -> Option<String> {
        // A token pasted for an import from a link (3.24.0).
        if let Some(h) = self.link_token_hint() {
            return Some(h);
        }
        let e = self.edit.as_ref()?;
        let part = if e.at.part == "http" { "HTTP" } else { "Env" };
        let new = if e.new { "new " } else { "" };
        Some(if naming {
            format!("Name the new {part} key of {}, then Enter", e.at.profile)
        } else {
            format!(
                "Value of {new}{} ({} {part}), then Enter",
                e.key, e.at.profile
            )
        })
    }

    fn edit_secret(&self) -> Option<bool> {
        if self.link_token.is_some() {
            return Some(true);
        }
        self.edit.as_ref().map(|e| e.secret)
    }

    /// A pasted token is always a secret.
    fn secret_fixed(&self) -> bool {
        self.link_token.is_some()
    }

    fn save_words(&self) -> &'static str {
        if self.link_token.is_some() {
            "Enter import with it"
        } else {
            "Enter save"
        }
    }

    /// The link typed at Import from a link…: back in the field after the
    /// token (its level shows that link's rows again).
    fn keep_query(&mut self, typed: String) {
        if self.link_token.is_some() {
            self.link_query = Some(typed);
        }
    }

    fn take_query_back(&mut self) -> Option<String> {
        if self.link_token.is_some() {
            return None;
        }
        self.link_query.take()
    }

    /// The fetched value an edit starts from, once (the panel puts it in
    /// its field); an error ends the edit. A token's: the clip, hidden.
    fn take_edit_value(&mut self) -> Option<Result<String, String>> {
        self.receive();
        if let Some(t) = self.link_token.as_mut() {
            return t.prefill.take().map(|v| Ok(v.to_string()));
        }
        super::env::take_value(&mut self.edit)
    }

    /// The new key's name, typed: checked, kept. Err: why not.
    fn name_edit(&mut self, name: &str) -> Result<(), String> {
        self.edit.as_mut().ok_or("nothing being added")?.name(name)
    }

    fn toggle_edit_secret(&mut self) {
        if let Some(e) = self.edit.as_mut() {
            e.secret = !e.secret;
        }
    }

    fn cancel_edit(&mut self) {
        self.edit = None;
        self.link_token = None;
    }

    /// Enter in the value field: `profile set` with the value on stdin
    /// and the part always named (a token for a link: its import, the
    /// token on stdin). The footer line.
    fn save_edit(&mut self, value: &str, wake: &Waker) -> Option<String> {
        if self.link_token.is_some() {
            return Some(self.save_link_token(value, wake));
        }
        let e = self.edit.take()?;
        if e.key.is_empty() {
            return None;
        }
        let args: Vec<String> = [
            "profile",
            "set",
            &e.at.profile,
            &e.key,
            part_flag(&e.at.part),
            if e.secret { "--secret" } else { "--plain" },
            "--json",
        ]
        .iter()
        .map(|x| x.to_string())
        .collect();
        let input = value.as_bytes().to_vec();
        let (profile, key) = (e.at.profile.clone(), e.key.clone());
        self.spawn(Target::Status, wake, move |r| {
            let got = call_in(r, &args, Some(&input), LIST_TIMEOUT)
                .and_then(|o| parse::set_answer(&o.text));
            Payload::Saved {
                profile,
                status: match got {
                    Ok(line) => line,
                    Err(e) => format!("{key}: {}", e.lines().next().unwrap_or("")),
                },
            }
        });
        Some(format!("saving {}…", e.key))
    }

    /// `Ctrl+n` at `path` with `row` highlighted: a new key in the part
    /// the level (or the highlighted group) is. False when it is not one.
    fn begin_new(&mut self, path: &[usize], row: Option<u64>) -> bool {
        let level = self.resolve(path).map(|n| self.nodes[n].item.clone());
        let at_row = row.and_then(|id| self.node_of(id)).map(|n| n.item.clone());
        let target = match (level, at_row) {
            (Some(Item::EnvPart { profile, part }), _) => Some((profile, part)),
            (
                Some(Item::ProfileEnv { .. }),
                Some(Item::EnvPart { profile, part } | Item::EnvKey { profile, part, .. }),
            ) => Some((profile, part)),
            _ => None,
        };
        let Some((profile, part)) = target else {
            return false;
        };
        self.edit_seq += 1;
        self.edit = Some(KeyEdit::fresh(ProfilePart { profile, part }, self.edit_seq));
        true
    }

    /// `Ctrl+e` in a profile's keys: fetch them revealed, or mask them
    /// again (the real values are dropped). The footer line.
    fn toggle_env_reveal(&mut self, path: &[usize], wake: &Waker) -> Option<String> {
        let profile = self.env_scope(path)?;
        // Nothing listed (an older Kludge, a failed load): nothing to show.
        if !self.env.has(&profile) {
            return None;
        }
        if self.env.revealing() == Some(profile.as_str()) {
            self.unreveal();
            return Some("values hidden".into());
        }
        self.unreveal();
        self.env.start_reveal(&profile, KLUDGE_MASK);
        let args = env_show_args(&profile, None, true);
        self.spawn(Target::EnvValues, wake, move |r| Payload::Env {
            entries: call(r, &args, LIST_TIMEOUT, None)
                .and_then(|o| read(&args, parse::env_entries(&o.text))),
            profile,
            revealed: true,
        });
        Some("revealing…".into())
    }

    /// `Ctrl+Backspace` on a key: a second press within `CONFIRM`
    /// deletes it (`profile unset`, the part named). The footer line.
    fn delete_key(&mut self, id: u64, wake: &Waker) -> Option<String> {
        // 3.26.0: a flow, the same way.
        if matches!(
            self.node_of(id)?.item,
            Item::Entry { .. } | Item::FlowTargets { .. }
        ) {
            return self.delete_flow(id, wake);
        }
        let Item::EnvKey {
            profile, part, key, ..
        } = self.node_of(id)?.item.clone()
        else {
            return None;
        };
        if !self.confirm(format!("unset {profile} {part} {key}")) {
            return Some(format!("Ctrl+Backspace again within 3 s to delete {key}"));
        }
        let args: Vec<String> = [
            "profile",
            "unset",
            &profile,
            &key,
            part_flag(&part),
            "--json",
        ]
        .iter()
        .map(|x| x.to_string())
        .collect();
        self.spawn(Target::Status, wake, move |r| {
            let got = call(r, &args, LIST_TIMEOUT, None).and_then(|o| parse::unset_answer(&o.text));
            Payload::Saved {
                profile,
                status: match got {
                    Ok(line) => line,
                    Err(e) => format!("{key}: {}", e.lines().next().unwrap_or("")),
                },
            }
        });
        Some("deleting…".into())
    }
}

/// `http token --preset <prefix> --json` for each prefix, in turn; the
/// tokens are dropped at once (Kludge caches them; that is what makes
/// later sends fast).
fn fetch_tokens(
    r: &dyn Runner,
    prefixes: &[String],
    p: &[String],
) -> Vec<(String, Result<TokenInfo, String>)> {
    prefixes
        .iter()
        .map(|prefix| {
            let mut args: Vec<String> = ["http", "token", "--preset", prefix, "--json"]
                .iter()
                .map(|x| x.to_string())
                .collect();
            args.extend(p.iter().cloned());
            let got =
                call(r, &args, Duration::from_secs(30), None).and_then(|o| parse::token(&o.text));
            (prefix.clone(), got.map(|(_, info)| info))
        })
        .collect()
}

fn empty_line(item: &Item) -> &'static str {
    match item {
        Item::Http => "no requests",
        Item::HttpHistory => "no sends yet",
        Item::RunproviderMenu => super::http::NO_RUNPROVIDER,
        Item::Providers => "no providers under [http.providers] prefix",
        Item::Flows => "no flows yet: Import curl of an executeFlow or previewWorkflow makes one",
        Item::FlowTargets { .. } => "this flow fills no request of its collection",
        Item::Tokens => "no token presets in this profile",
        Item::Sessions { .. } => NO_SESSION,
        Item::Notes | Item::Category => "no notes",
        Item::Hubs | Item::Roots | Item::IndexMenu => "nothing indexed yet",
        Item::Deps => "no dependencies between indexed repos",
        Item::S3 => "no buckets",
        Item::Bucket { .. } | Item::S3Prefix { .. } => "nothing under this prefix",
        Item::Ddb => "no tables",
        Item::Table { .. } => "no items",
        Item::Valkey => "no keys",
        Item::Vault | Item::VaultPath { .. } => "nothing here",
        Item::ProfileEnv { .. } | Item::EnvPart { .. } => "no keys (Ctrl+n adds one)",
        _ => "nothing here",
    }
}

// ───────── where Kludge opens (`crate::ply`) ─────────

impl KludgeSource {
    /// Config `run_places` (the place picked last, by root).
    pub fn set_places(&mut self, p: &std::collections::BTreeMap<String, String>) {
        self.places.clone_from(p);
    }

    /// The `Sessions` level `n`'s command and root.
    pub(in crate::sources) fn sessions_of(
        &self,
        n: usize,
    ) -> Option<(Vec<String>, Option<PathBuf>)> {
        match &self.nodes.get(n)?.item {
            Item::Sessions { argv, root } => Some((argv.clone(), root.as_ref().map(PathBuf::from))),
            _ => None,
        }
    }

    /// The key config `run_places` keeps a root's place under.
    pub(in crate::sources) fn place_key(root: Option<&Path>) -> String {
        format!(
            "kludge:{}",
            root.map_or(String::new(), |r| r.to_string_lossy().into_owned())
        )
    }

    /// A Ply 2.7.0 session level's rows: the places to open it in, the
    /// one picked last for the root highlighted.
    pub(in crate::sources) fn picker_rows(&mut self, n: usize, listed: ply::Listed) -> Vec<Built> {
        let ply::Listed {
            sessions,
            locked,
            split_at,
        } = listed;
        let Some((_, root)) = self.sessions_of(n) else {
            return Vec::new();
        };
        let base = root.as_deref().map_or("kludge".to_string(), |r| {
            parse::repo_name(&r.to_string_lossy()).to_string()
        });
        let home = self.home.clone();
        let choices = ply::choices_for(
            split_at,
            &sessions,
            root.as_deref(),
            &base,
            false,
            home.as_deref(),
            ply::now(),
        );
        let key = Self::place_key(root.as_deref());
        self.preselect = Some((
            n,
            ply::preselect(&choices, self.places.get(&key).map(String::as_str)),
        ));
        let at = root.as_ref().map_or_else(
            || "~".to_string(),
            |r| tilde_path(&r.to_string_lossy(), home.as_deref()),
        );
        self.picked.insert(n, (sessions, at));
        choices
            .into_iter()
            .map(|c| {
                Built::leaf(
                    &c.text,
                    &ply::noted_hint(&c.hint, locked),
                    Item::Place {
                        of: n,
                        place: c.place,
                    },
                )
            })
            .collect()
    }

    /// Enter on place row `n`: true when `ply run` is on its way.
    pub fn run_in(&mut self, n: usize, wake: &Waker) -> bool {
        match self.nodes.get(n).map(|x| x.item.clone()) {
            Some(Item::Place { of, place }) => self.run_at(of, place, wake),
            _ => false,
        }
    }

    /// Open the `Sessions` level `of`'s command in `place`, in a new tab
    /// from the root (home for Open Kludge), and remember the place for
    /// the root. True when `ply run` is on its way.
    pub fn run_at(&mut self, of: usize, place: ply::Place, wake: &Waker) -> bool {
        let (Some((argv, root)), Some(ply)) = (self.sessions_of(of), self.ply.clone()) else {
            return false;
        };
        if place == ply::Place::Here {
            return false;
        }
        let key = Self::place_key(root.as_deref());
        let v = place.key();
        if self.places.get(&key) != Some(&v) {
            self.places.insert(key.clone(), v.clone());
            crate::config::try_update(|c| {
                c.run_places.insert(key, v);
            });
        }
        // `kludge · main.py:20`, `kludge · login` (a request, 3.19.0),
        // `kludge · http`, or `kludge`.
        let last = |s: &str| s.rsplit('/').next().unwrap_or(s).to_string();
        let request = argv.iter().position(|a| a == "--request");
        let title = match (request.and_then(|i| argv.get(i + 1)), argv.get(1)) {
            (Some(path), _) => format!("kludge · {}", last(path)),
            (None, Some(at)) => format!("kludge · {}", last(at)),
            (None, None) => "kludge".to_string(),
        };
        let scratch = self.scratch.take();
        let job = ply::Job {
            place,
            // `ply run --cwd` must exist.
            cwd: root
                .filter(|r| r.is_dir())
                .or_else(|| self.home.clone())
                .unwrap_or_else(|| PathBuf::from("/")),
            title: title.clone(),
            keep: false,
            argv,
            path: None,
        };
        self.status.push(format!("{title}: opening in Ply…"));
        self.spawn_with(ply, Target::Status, wake, move |r| {
            let went = ply::start_noted(r, TOOL.log, &job);
            if let Some(f) = scratch {
                // Kludge reads it as it starts; it goes a little later.
                if went.is_ok() {
                    crate::outside::remove_later(f);
                } else {
                    crate::outside::remove(&f);
                }
            }
            Payload::InPly {
                went: went.is_ok(),
                line: match went {
                    Ok(w) => format!(
                        "{title}: open in Ply {} · tab {}{}",
                        w.started.session,
                        w.started.tab + 1,
                        w.aside()
                    ),
                    Err(e) => format!("Ply: {e}"),
                },
            }
        });
        true
    }
}

/// `path` with `home` as `~`.
fn tilde_path(path: &str, home: Option<&Path>) -> String {
    match home.map(|h| h.to_string_lossy().into_owned()) {
        Some(h) if !h.is_empty() && (path == h || path.starts_with(&format!("{h}/"))) => {
            format!("~{}", &path[h.len()..])
        }
        _ => path.to_string(),
    }
}

impl Source for KludgeSource {
    fn id(&self) -> SourceId {
        self.sid()
    }

    fn name(&self) -> &str {
        self.label()
    }

    fn sections(&self) -> &[&str] {
        &[]
    }

    /// Root search: Kludge's a row that asks Kludge (Ask Kludge… on the
    /// typed text), then the note titles loaded so far; HTTP's the
    /// requests (3.18.0: HTTP is its own entry).
    fn rows(&self, _section: usize, query: &str) -> Vec<Row> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        if self.menu == Menu::Kludge {
            out.push(Row::Node {
                source: self.sid(),
                text: "Ask".into(),
                hint: "search notes and code for this; Enter on Ask: there for an answer".into(),
                tag: String::new(),
                id: ASK_ID,
                child: None,
                dim: false,
            });
        }
        for item in self.root_searched() {
            if let Some(n) = self.find(&item) {
                // HTTP's hits are tagged from their collection (the
                // entry's name is drawn before them already).
                let mut path = match self.menu {
                    Menu::Kludge => vec![self.nodes[n].text.clone()],
                    Menu::Http => Vec::new(),
                };
                self.search(n, &q, &mut path, &mut out);
            }
        }
        out
    }

    fn activate(&self, row: &Row) -> Action {
        let Row::Node {
            source, child, id, ..
        } = row
        else {
            return Action::Nothing;
        };
        if *source != self.sid() {
            return Action::Nothing;
        }
        let id = *id;
        match child {
            Some(i) => Action::Descend(*i),
            None if id == INFO_ID => Action::Nothing,
            None if id == ASK_ID => self.act(Op::Ask),
            None if id & TYPED_ID != 0 && id & (ERROR_ID | RUN_ID | REVEAL_ID | ASK_ID) == 0 => {
                match &self.typed {
                    Some((n, c)) if *n as u64 == id & !TYPED_ID => self.act(Op::RunTyped {
                        of: *n,
                        place: c.place.clone(),
                    }),
                    _ => Action::Nothing,
                }
            }
            None if id & ERROR_ID != 0 => Action::Detail(id),
            None if self.nodes.contains(id as usize) => self.activate_node(id as usize),
            None => Action::Nothing,
        }
    }

    fn is_tree(&self) -> bool {
        true
    }

    fn rows_at(&self, path: &[usize], _section: usize, query: &str) -> Vec<Row> {
        let Some(n) = self.resolve(path) else {
            // A level above is loading again (HTTP after an import).
            return if self.reloading(path) {
                vec![self.info("loading…", INFO_ID)]
            } else {
                Vec::new()
            };
        };
        let q = query.trim();
        if let Item::Query(kind) = self.nodes[n].item {
            return self.query_rows(n, kind, q);
        }
        if matches!(self.nodes[n].item, Item::DbTable { .. }) {
            return self.table_rows(n, q);
        }
        // Export a collection… before Kludge 8.1.0 (3.26.0).
        if let Some(rows) = self.export_rows(n) {
            return rows;
        }
        // Flows before Kludge 8.9.0 (3.37.0).
        if let Some(rows) = self.flows_rows(n) {
            return rows;
        }
        // 3.31.1: a wildcard at an S3 folder, over its whole listing.
        if parse::is_glob(q) && self.s3_folder(n).is_some() {
            return self.s3_glob_rows(n, q);
        }
        if q.is_empty() {
            return self.level_rows(n);
        }
        let mut out = Vec::new();
        self.search(n, &q.to_lowercase(), &mut Vec::new(), &mut out);
        // A picker: the session named as typed (a new one when no session
        // has that name).
        if let Some((at, c)) = &self.typed
            && *at == n
        {
            out.push(Row::Node {
                source: self.sid(),
                text: c.text.clone(),
                hint: c.hint.clone(),
                tag: String::new(),
                id: TYPED_ID | n as u64,
                child: None,
                dim: false,
            });
        }
        // At the top the typed text is a question too: below the menu
        // rows it matches, what Ask Kludge… finds for it.
        if n == 0
            && let Some(a) = self.find(&Item::Query(QueryKind::Ask))
        {
            out.extend(self.ask_rows(a, q));
        }
        out
    }

    fn enter_at(&mut self, start: Start) -> bool {
        self.start_at(start)
    }

    /// 3.32.0: an S3 level's rows are kept until `stamp` or the level's
    /// own load changes; other levels are built on each call.
    fn rows_gen(&self, path: &[usize], _section: usize) -> Option<u64> {
        use std::hash::{Hash, Hasher};
        let n = self.resolve(path)?;
        if !matches!(
            self.nodes[n].item,
            Item::S3 | Item::Bucket { .. } | Item::S3Prefix { .. }
        ) {
            return None;
        }
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (self.stamp, n, self.base).hash(&mut h);
        match &self.nodes[n].kids {
            Kids::Lazy(Load::Ready { kids, at }) => (1u8, kids.len(), at).hash(&mut h),
            Kids::Lazy(Load::Failed(e)) => (2u8, e).hash(&mut h),
            Kids::Lazy(Load::Loading) => 3u8.hash(&mut h),
            _ => 4u8.hash(&mut h),
        }
        Some(h.finish())
    }

    /// 3.32.0: an S3 folder's rows (or a narrowed listing's keys).
    fn search_size(&self, path: &[usize], _section: usize) -> usize {
        self.resolve(path)
            .filter(|&n| self.s3_folder(n).is_some())
            .map_or(0, |n| self.s3_size(n))
    }

    /// 3.32.0: a wildcard whose start listed nothing searched the whole
    /// folder instead: the footer says why it took longer.
    fn busy_note(&self, path: &[usize], query: &str) -> Option<String> {
        let n = self.resolve(path)?;
        self.s3_folder(n)?;
        let lit = parse::glob_literal(query.trim())?;
        self.s3_none_start(n, lit)
            .then(|| format!("no keys start with \"{lit}\"; searched the whole folder"))
    }

    /// 3.32.0: typed text at a big S3 folder, on a worker.
    fn filter_job(&self, path: &[usize], _section: usize, query: &str) -> Option<super::FilterJob> {
        let n = self.resolve(path)?;
        self.s3_folder(n)?;
        let q = query.trim();
        (!q.is_empty()).then(|| self.s3_filter_job(n, q)).flatten()
    }

    /// 3.31.1: at an S3 folder, what a wildcard does.
    fn search_tip(&self, path: &[usize]) -> Option<&'static str> {
        let n = self.resolve(path)?;
        self.s3_folder(n).map(|_| S3_TIP)
    }

    fn crumbs(&self, path: &[usize]) -> Vec<String> {
        // 3.22.0: the entry's name (`Search code`, `Cloud`); the profile
        // where its verbs use one (HTTP's top, Cloud).
        let name = if self.base == 0 {
            self.label()
        } else {
            self.nodes[self.base].text.as_str()
        };
        let profiled = self.base == 0 || self.start == Some(Start::Cloud);
        let mut v = vec![match self.effective_profile() {
            Some(p) if profiled => format!("{name} ({p})"),
            _ => name.to_string(),
        }];
        let mut at = self.base;
        for &i in path {
            let Some(c) = self.child(at, i) else {
                break;
            };
            let node = &self.nodes[c];
            // A table's crumb says how big it is (`db list`'s line).
            v.push(match node.item {
                Item::DbTable { .. } => format!("{} · {}", node.text, node.hint),
                _ => node.text.clone(),
            });
            at = c;
        }
        v
    }

    fn detail(&self, id: u64) -> Option<Detail> {
        if id == INFO_ID {
            return None;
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
            // A dependency coloured as its row is (3.20.0).
            Item::Dep { text } => Body::Rich {
                spans: code::dep_detail(text),
                truncated: false,
                run: None,
            },
            Item::AskSource { text } => local(text.clone()),
            // Formatted when it opened (3.21.0); as it came until then.
            Item::DynamoRow { json } if !self.details.contains_key(&id) => local(json.clone()),
            Item::VaultPath { path } => local(format!(
                "{path}\n\nVault values are never read here (Kludge's Vault view is read-only too)."
            )),
            Item::IndexAll => local(
                "Ctrl+Enter runs `kludge kg index --all` here: it indexes every root \
                 `kludge kg roots` lists (long; it writes the index). Its output streams in; \
                 Esc leaves it running."
                    .into(),
            ),
            Item::IndexRoot { root } => local(format!(
                "Ctrl+Enter runs `kludge kg index {root}` here (long; it writes the index). \
                 Its output streams in; Esc leaves it running."
            )),
            // An answer's source with no symbol (3.20.0: no snippet).
            Item::Hit {
                show: None,
                snippet,
                file,
                root,
                line,
                ..
            } if snippet.is_empty() => local(format!(
                "{}:{line}\n\nCtrl+Enter opens it in Kludge.",
                hit_label(root, file).replacen('/', ":", 1)
            )),
            Item::Hit {
                show: None,
                snippet,
                ..
            } => local(snippet.clone()),
            _ => match self.details.get(&match self.revealed {
                Some(r) if r == id => REVEAL_ID | id,
                _ => id,
            }) {
                None | Some(DetailState::Loading) => Body::Loading,
                Some(DetailState::Ready(t, trunc)) => Body::Text {
                    text: t.clone(),
                    truncated: *trunc,
                },
                Some(DetailState::Spans(spans, trunc) | DetailState::Masked(spans, trunc)) => {
                    Body::Rich {
                        spans: spans.clone(),
                        truncated: *trunc,
                        run: None,
                    }
                }
                Some(DetailState::Failed(e)) => Body::Failed(e.clone()),
                Some(DetailState::Value(v, f)) => {
                    value_body(v, f.as_ref(), self.revealed == Some(id))
                }
                Some(DetailState::Formatted(f)) => Body::Rich {
                    spans: f.spans.clone(),
                    truncated: f.truncated,
                    run: None,
                },
                Some(DetailState::Code {
                    spans, truncated, ..
                }) => Body::Rich {
                    spans: spans.clone(),
                    truncated: *truncated,
                    run: None,
                },
            },
        };
        let title = if self.revealed == Some(id) {
            format!("{} (revealed)", node.text)
        } else {
            node.text.clone()
        };
        Some(Detail { title, body })
    }

    fn on_open(&mut self) {
        self.receive();
        self.used = Instant::now();
        self.reset(Some(FRESH));
    }

    fn visit(&mut self, path: &[usize], query: &str, wake: &Waker) {
        self.receive();
        self.used = Instant::now();
        // The top level (and Cloud, 3.22.0) names the profile: list them
        // once.
        if (self.base == 0 || self.start == Some(Start::Cloud))
            && let Some(pm) = self.find(&Item::ProfileMenu)
        {
            self.ensure(pm, wake);
        }
        // HTTP asks what this Kludge is once (Edit and send needs 7.3.0).
        if self.menu == Menu::Http {
            self.ask_version(wake);
        }
        // Every level along the path loads (one above the shown level can
        // be loading again: HTTP after an import, a profile after a save).
        let mut n = self.base;
        for &i in path {
            self.ensure(n, wake);
            let Some(c) = self.child(n, i) else {
                return;
            };
            n = c;
        }
        // Leaving a profile's keys masks them again.
        if let Some(p) = self.env.revealing().map(str::to_string)
            && self.env_scope(path).as_ref() != Some(&p)
        {
            self.unreveal();
        }
        // 3.26.0: in a collection, which of its requests have flows.
        self.ask_flows(path, wake);
        // The Ply sessions are listed afresh each time the level is
        // entered; `Import file…` looks for files again.
        if self.last_level != Some(n) {
            self.last_level = Some(n);
            if matches!(self.nodes[n].item, Item::Sessions { .. })
                && !matches!(self.nodes[n].kids, Kids::Lazy(Load::Loading))
            {
                self.nodes[n].kids = Kids::Lazy(Load::Idle);
            }
            if self.nodes[n].item == Item::Query(QueryKind::ImportFile) {
                self.start_scan(wake);
            }
            // The runprovider requests are listed afresh from the
            // collections each time.
            if self.nodes[n].item == Item::RunproviderMenu {
                self.nodes[n].kids = Kids::Lazy(Load::Idle);
            }
        }
        // Providers names the runprovider request: the collections list.
        if matches!(self.nodes[n].item, Item::Providers | Item::RunproviderMenu)
            && let Some(h) = self.find(&Item::Http)
        {
            self.ensure(h, wake);
        }
        // A name typed at a picker: its row.
        let q = query.trim();
        self.typed = match self.picked.get(&n) {
            Some((sessions, at)) if !q.is_empty() => {
                ply::typed_choice(q, sessions, at).map(|c| (n, c))
            }
            _ => None,
        };
        if let Item::Query(kind) = self.nodes[n].item {
            self.drive_query(n, kind, query.trim(), wake);
        } else if matches!(self.nodes[n].item, Item::DbTable { .. }) {
            self.drive_db(n, query.trim(), wake);
        } else {
            self.ensure(n, wake);
            // 3.31.1: a wildcard at an S3 folder lists it whole, once
            // (3.32.0: or the keys starting with its text).
            if parse::is_glob(query.trim()) {
                self.drive_s3_all(n, query.trim(), wake);
            }
        }
        // The top's search asks Kludge too (`rows_at`).
        if n == 0
            && let Some(a) = self.find(&Item::Query(QueryKind::Ask))
        {
            self.drive_query(a, QueryKind::Ask, query.trim(), wake);
        }
    }

    fn visit_root(&mut self, _query: &str, wake: &Waker) {
        self.receive();
        for item in self.root_searched() {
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
            Kids::Query if matches!(self.nodes[n].item, Item::DbTable { .. }) => {
                self.drop_db(Some(n));
            }
            Kids::Query => {
                if let Some(s) = self.queries.get_mut(&n) {
                    s.ran = None;
                    s.results = None;
                    s.parts.clear();
                }
            }
            _ => {
                self.idle_below(n);
                // An S3 folder's whole listing is asked for again, and
                // its narrowed ones (3.32.0).
                self.s3_all.remove(&n);
                self.s3_some.retain(|(f, _), _| *f != n);
                self.s3_narrowed.retain(|_, f| *f != n);
            }
        }
        self.details.clear();
        self.status.push("reloading…".into());
    }

    fn open_detail(&mut self, id: u64, wake: &Waker) {
        if id & ERROR_ID == 0 && id & RUN_ID != 0 {
            if let Some(r) = self.node_of(id).and_then(|n| self.runs.get(&n.item)) {
                lock(&r.out).viewing = true;
            }
            return;
        }
        if id & ERROR_ID != 0 || self.details.contains_key(&id) {
            return;
        }
        let Some(node) = self.nodes.get(id as usize) else {
            return;
        };
        // A DB row's value, masked by Kludge.
        if let Item::DbRow { table, key, .. } = &node.item {
            let (table, key) = (table.clone(), key.clone());
            self.details.insert(id, DetailState::Loading);
            self.spawn(Target::Detail(id), wake, move |r| {
                Payload::DbValue(get_value(r, &table, &key, false))
            });
            return;
        }
        // A DynamoDB item (3.21.0): formatted here, nothing to fetch.
        if let Item::DynamoRow { json } = &node.item {
            if let Some(f) = super::http::json_text(json, false) {
                self.details.insert(id, DetailState::Formatted(f));
            }
            return;
        }
        // A provider's body (3.18.0), formatted.
        if let Item::Provider { name, .. } = &node.item {
            let name = name.clone();
            self.open_provider(id, name, wake);
            return;
        }
        // Check Kludge: the report, through the panel's runner.
        if node.item == Item::Doctor {
            let bin = self.bin.clone();
            self.details.insert(id, DetailState::Loading);
            self.spawn(Target::Detail(id), wake, move |r| {
                let t = doctor::report_with(Some(r), Some(&bin), "in the panel");
                Payload::Text(Ok((t, false)))
            });
            return;
        }
        let p = self.pflag();
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let mut timeout = LIST_TIMEOUT;
        let mut s3 = false;
        let kg_verb = matches!(node.item, Item::Run { .. });
        let history = matches!(node.item, Item::History { .. });
        // A code hit's lines as JSON (3.20.0): where they start.
        let code_hit = matches!(node.item, Item::Hit { show: Some(_), .. });
        let hub = matches!(node.item, Item::Hub { .. } | Item::Root { .. });
        // An S3 object, a Valkey value, a note that is JSON: formatted
        // as a send's body is (3.21.0).
        let json = matches!(
            node.item,
            Item::S3Key { .. } | Item::ValkeyKey { .. } | Item::Note { .. }
        );
        // `kg show`'s symbol (typed, or a hit's): on stdin for 7.1.0.
        let show_arg = match &node.item {
            Item::Hit { show: Some(t), .. } => Some(t.clone()),
            Item::Run {
                verb: RunVerb::Show,
                arg,
            } => Some(arg.clone()),
            _ => None,
        };
        let masks = self.masks_history;
        // HTTP's Help (3.18.0): Pluck's keys for it, then Kludge's own.
        let about = match (self.menu, &node.item) {
            (
                Menu::Http,
                Item::Help {
                    group: Some("http"),
                },
            ) => Some(super::http::HELP),
            // The code index's Help (3.20.0): Pluck's keys for it first.
            (Menu::Kludge, Item::Help { group: Some("kg") }) => Some(KG_HELP),
            // Cloud's (3.31.1): the S3 wildcard.
            (
                Menu::Kludge,
                Item::Help {
                    group: Some("cloud"),
                },
            ) => Some(CLOUD_HELP),
            _ => None,
        };
        let args = match &node.item {
            Item::Request { path } => {
                let mut a = s(&["http", "show", path]);
                a.extend(p);
                a
            }
            // 3.30.0: a flow's request as sent (Edit and send's Ctrl+d).
            Item::Entry { path, name, .. } => {
                let mut a = s(&["http", "show", path, "--entry", name]);
                a.extend(p);
                a
            }
            Item::Note { id } => s(&["notes", "show", id, "--raw"]),
            Item::Hit { show: Some(t), .. } => s(&["kg", "show", t, "--json"]),
            Item::History { id } => s(&["http", "history", "show", id]),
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
        let stdin_known = self.query_stdin.clone();
        self.spawn(Target::Detail(id), wake, move |r| {
            let (args, input) = match show_arg {
                Some(q) if reads_stdin(r, &stdin_known) => {
                    let mut a = parse::run_args(RunVerb::Show, "-");
                    if code_hit {
                        a.push("--json".into());
                    }
                    (a, Some(q))
                }
                _ => (args, None),
            };
            let out = call_query(r, &args, input.as_deref(), timeout, None);
            if timeout == EMBED_FIRST && out.is_ok() {
                warm.store(true, Ordering::Relaxed);
            }
            // A `kg` verb's stderr says why it shows little (`nothing
            // found - index a root first`): dim below its output.
            if kg_verb {
                return Payload::Spans(out.map(run_spans));
            }
            if history {
                return Payload::History(out.map(|o| history_view(o, masks)));
            }
            if code_hit {
                return match out {
                    Ok(o) => code_payload(o),
                    Err(e) => Payload::Code(Err(e)),
                };
            }
            if hub {
                return Payload::Spans(out.map(|o| {
                    let said = !o.text.trim().is_empty();
                    let (text, cut) = text_of(o);
                    let spans = if said {
                        code::hub_detail(&text)
                    } else {
                        vec![Span::plain(text)]
                    };
                    (spans, cut)
                }));
            }
            let text = out.and_then(|o| {
                if s3 {
                    if o.truncated {
                        return Err("over 1 MiB; use `kludge cloud s3 get -o`".into());
                    }
                    parse::s3_body(&o.text).map(|b| (b, false))
                } else {
                    let (text, cut) = text_of(o);
                    Ok(match about {
                        Some(a) => (format!("{a}\n{text}"), cut),
                        None => (text, cut),
                    })
                }
            });
            match text {
                Ok((t, false)) if json => match super::http::json_text(&t, false) {
                    Some(f) => Payload::Formatted(Ok(f)),
                    None => Payload::Text(Ok((t, false))),
                },
                r => Payload::Text(r),
            }
        });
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

    fn sweep(&mut self, now: Instant, held: &InUse) {
        self.sweep_at(now, held);
    }

    fn compact(&mut self, held: &InUse) {
        self.compact_if_grown(held);
    }

    fn forget_values(&mut self) {
        self.forget_env();
    }

    /// Revealed profile values and an edit do not outlive the panel.
    fn on_hide(&mut self) {
        self.unreveal();
        self.edit = None;
    }

    fn on_tuck(&mut self) {
        self.unreveal();
    }

    fn take_handoff(&mut self) -> bool {
        std::mem::take(&mut self.handed_off)
    }

    /// A token view drops its token; a revealed `http show` or DB value
    /// goes, and a DB value or a Check Kludge report at all (Enter fetches
    /// it again).
    fn close_detail(&mut self, id: u64) {
        if self.revealed == Some(id) {
            self.revealed = None;
        }
        self.details.remove(&(REVEAL_ID | id));
        if self.node_of(id).is_some_and(|n| {
            matches!(
                n.item,
                Item::DbRow { .. } | Item::Doctor | Item::Provider { .. }
            )
        }) && id & (ERROR_ID | RUN_ID) == 0
        {
            self.details.remove(&id);
        }
        if id & ERROR_ID == 0
            && id & RUN_ID != 0
            && let Some(r) = self.node_of(id).and_then(|n| self.runs.get(&n.item))
        {
            let mut o = lock(&r.out);
            o.viewing = false;
            o.token = None;
        }
    }

    /// A request (`http show` masks it), a history entry or a DB value
    /// Kludge masked.
    fn can_reveal(&self, id: u64) -> bool {
        if id & (ERROR_ID | RUN_ID) != 0 {
            return false;
        }
        match self.node_of(id).map(|n| &n.item) {
            Some(Item::Request { .. } | Item::Entry { .. }) => true,
            Some(Item::History { .. }) => {
                self.revealed == Some(id)
                    || matches!(self.details.get(&id), Some(DetailState::Masked(..)))
            }
            Some(Item::DbRow { .. }) => {
                self.revealed == Some(id)
                    || matches!(self.details.get(&id), Some(DetailState::Value(v, _)) if v.masked)
            }
            _ => false,
        }
    }

    /// `http show` and 6.12.0's `http history show` mask secrets
    /// themselves: revealed, they run again with `--reveal` (kept until the
    /// view closes or is hidden again).
    fn reveal(&mut self, id: u64, on: bool, wake: &Waker) {
        if !self.can_reveal(id) {
            return;
        }
        if !on {
            self.revealed = None;
            self.details.remove(&(REVEAL_ID | id));
            return;
        }
        self.revealed = Some(id);
        let key = REVEAL_ID | id;
        if self.details.contains_key(&key) {
            return;
        }
        if let Some(Item::DbRow { table, key: k, .. }) = self.node_of(id).map(|n| &n.item) {
            let (table, k) = (table.clone(), k.clone());
            self.details.insert(key, DetailState::Loading);
            self.spawn(Target::Detail(key), wake, move |r| {
                Payload::DbValue(get_value(r, &table, &k, true))
            });
            return;
        }
        let Some((args, _)) = self.reveal_args(id) else {
            return;
        };
        self.details.insert(key, DetailState::Loading);
        self.spawn(Target::Detail(key), wake, move |r| {
            Payload::Text(call(r, &args, LIST_TIMEOUT, None).map(text_of))
        });
    }

    /// The token view copies the token; `http show` copies the request
    /// revealed, a history entry Kludge masked the entry revealed (fetched
    /// when it is not here). Through the copy that history skips.
    fn copy_detail(&mut self, id: u64, wake: &Waker) -> Option<String> {
        let n = self.node_index(id)?;
        if let Item::DbRow { table, key, .. } = &self.nodes[n].item
            && id & RUN_ID == 0
        {
            return Some(self.copy_value(id, table.clone(), key.clone(), wake));
        }
        // A formatted body (a send's, a provider's): the body as it came.
        if let Some(f) = self.formatted(id) {
            return Some(super::http::copy_body(&f, false));
        }
        if id & RUN_ID != 0 {
            let run = self.runs.get(&self.nodes[n].item)?;
            if run.kind == RunKind::Ask {
                return Some(self.copy_answer(n));
            }
            if run.kind != RunKind::Token {
                return None;
            }
            let tok = lock(&run.out).token.clone();
            return Some(match tok {
                Some(t) => match crate::paste::copy_text(&t, false) {
                    Ok(()) => "copied the token".into(),
                    Err(e) => e,
                },
                None => {
                    self.copy(n as u64, true, wake);
                    "fetching the token…".into()
                }
            });
        }
        if !self.can_reveal(id) {
            return None;
        }
        let (args, what) = self.reveal_args(id)?;
        if let Some(DetailState::Ready(t, _)) = self.details.get(&(REVEAL_ID | id)) {
            return Some(match crate::paste::copy_text(t, false) {
                Ok(()) => format!("copied the {what} (revealed)"),
                Err(e) => e,
            });
        }
        self.spawn(Target::Status, wake, move |r| {
            Payload::Status(
                match call(r, &args, LIST_TIMEOUT, None)
                    .and_then(|o| crate::paste::copy_text(&text_of(o).0, false))
                {
                    Ok(()) => format!("copied the {what} (revealed)"),
                    Err(e) => e.lines().next().unwrap_or("").to_string(),
                },
            )
        });
        Some(format!("fetching the {what}…"))
    }

    fn copy_pretty(&mut self, id: u64) -> Option<String> {
        self.formatted(id).map(|f| super::http::copy_body(&f, true))
    }

    /// A code hit's lines (3.20.0): `kg show`'s, from where they start;
    /// a hit with no symbol its snippet, from its line.
    fn code_view(&self, id: u64) -> Option<CodeView> {
        if id & (ERROR_ID | RUN_ID) != 0 {
            return None;
        }
        let Some(Item::Hit {
            file,
            root,
            line,
            show,
            snippet,
            ..
        }) = self.node_of(id).map(|n| &n.item)
        else {
            return None;
        };
        let (first, lines) = match (show, self.details.get(&id)) {
            (Some(_), Some(DetailState::Code { first, lines, .. })) => (*first, *lines),
            (None, _) if !snippet.is_empty() => (*line, snippet.lines().count()),
            _ => return None,
        };
        let last = first + (lines as u32).saturating_sub(1);
        Some(CodeView {
            file: file.clone(),
            label: hit_label(root, file),
            first,
            lines,
            hit: if (first..=last).contains(line) {
                *line
            } else {
                first
            },
            link: None,
        })
    }

    /// A code hit's row (and a symbol's, a hub's, a dependency's) in
    /// 3.18.0's tones (3.20.0).
    fn row_spans(
        &self,
        id: u64,
        text: &str,
        hint: &str,
        room: usize,
    ) -> Option<(Vec<Span>, Vec<Span>)> {
        match &self.node_of(id)?.item {
            Item::Hit { .. } => code::hit_row(text, hint, room),
            Item::Hub { .. } => code::hub_row(text, hint),
            Item::Dep { .. } => code::dep_row(text, hint),
            _ => None,
        }
    }

    fn detail_keys(&self, id: u64) -> Vec<String> {
        let m = MOD_LABEL;
        let mut pretty: Vec<String> = self
            .has_pretty(id)
            .then(|| format!("{m}j copy pretty"))
            .into_iter()
            .collect();
        let request = self
            .node_of(id)
            .is_some_and(|n| matches!(n.item, Item::Request { .. }))
            && id & ERROR_ID == 0;
        if request && !self.running(id) {
            pretty.push(format!("{m}Shift+Enter edit and send"));
        }
        if id & ERROR_ID == 0
            && id & RUN_ID != 0
            && self.node_of(id).is_some_and(|n| {
                matches!(
                    n.item,
                    Item::Request { .. } | Item::Provider { .. } | Item::Entry { .. }
                )
            })
        {
            let mut v = if self.running(id) {
                vec![format!("{m}k stop")]
            } else {
                vec![format!("{m}Enter send again")]
            };
            v.extend(pretty);
            return v;
        }
        if let Some(Item::Provider { .. }) = self.node_of(id).map(|n| &n.item) {
            let mut v = vec![format!("{m}Enter send")];
            v.extend(pretty);
            return v;
        }
        if request {
            let mut v = vec![format!("{m}Enter send")];
            v.extend(pretty);
            return v;
        }
        if id & ERROR_ID == 0 && id & RUN_ID != 0 {
            let ask = self
                .node_of(id)
                .is_some_and(|n| matches!(n.item, Item::Answer { .. }));
            // An answer to copy once some of it is here.
            let answered = self
                .node_of(id)
                .and_then(|n| self.runs.get(&n.item))
                .is_some_and(|r| {
                    lock(&r.out)
                        .ask
                        .as_ref()
                        .is_some_and(|a| !a.text.is_empty())
                });
            let copy = answered.then(|| format!("{m}c copy answer"));
            return match (self.running(id), ask) {
                (true, true) => [
                    Some(format!("{m}k stop")),
                    copy,
                    Some("Esc leave it running".into()),
                ]
                .into_iter()
                .flatten()
                .collect(),
                (true, false) => vec![format!("{m}k stop")],
                (false, true) => copy
                    .into_iter()
                    .chain([format!("{m}Enter ask again")])
                    .collect(),
                (false, false) => vec![format!("{m}Enter run again")],
            };
        }
        match self.node_of(id).map(|n| &n.item) {
            Some(Item::IndexAll | Item::IndexRoot { .. }) => vec![format!("{m}Enter index")],
            Some(Item::Hit { .. }) => vec![format!("{m}Enter open in Kludge")],
            // A Cloud value, a note, a DynamoDB item that is JSON (3.21.0).
            _ => pretty,
        }
    }
}

impl KludgeSource {
    /// `Ctrl+c` on an `Ask:` row or in its run view: the answer's text so
    /// far, kept out of the clipboard history. The footer line.
    pub(in crate::sources) fn copy_answer(&self, n: usize) -> String {
        let text = self
            .runs
            .get(&self.nodes[n].item)
            .and_then(|r| lock(&r.out).ask.as_ref().map(|a| a.text.trim().to_string()))
            .unwrap_or_default();
        if text.is_empty() {
            return "no answer to copy yet".into();
        }
        match crate::paste::copy_text(&text, false) {
            Ok(()) => "copied the answer".into(),
            Err(e) => e,
        }
    }

    /// `Ctrl+c` in a DB value: the real value, through the copy history
    /// skips; the one here unless Kludge masked it, else fetched with
    /// `--reveal`. Never the mask. The footer line.
    pub(in crate::sources) fn copy_value(
        &mut self,
        id: u64,
        table: String,
        key: String,
        wake: &Waker,
    ) -> String {
        if let Some(v) = self.db_value_here(id) {
            return match crate::paste::copy_text(&v, false) {
                Ok(()) => "copied the value".into(),
                Err(e) => e,
            };
        }
        self.spawn(Target::Status, wake, move |r| {
            let got = get_value(r, &table, &key, true).and_then(real_db_value);
            Payload::Status(match got.and_then(|v| crate::paste::copy_text(&v, false)) {
                Ok(()) => "copied the value".into(),
                Err(e) => e.lines().next().unwrap_or("").to_string(),
            })
        });
        "fetching the value…".into()
    }

    /// DB row `id`'s real value when it is here: revealed, or not masked
    /// to begin with.
    pub(in crate::sources) fn db_value_here(&self, id: u64) -> Option<String> {
        [REVEAL_ID | id, id]
            .iter()
            .find_map(|k| match self.details.get(k) {
                Some(DetailState::Value(v, _)) if !v.masked => Some(v.value.clone()),
                _ => None,
            })
    }

    /// `http show <path> --reveal` for request row `id`, `http history
    /// show <id> --reveal` for a history entry; and what it is, for the
    /// footer.
    pub(in crate::sources) fn reveal_args(&self, id: u64) -> Option<(Vec<String>, &'static str)> {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        match &self.node_of(id)?.item {
            Item::Request { path } => {
                let mut a = s(&["http", "show", path, "--reveal"]);
                a.extend(self.pflag());
                Some((a, "request"))
            }
            Item::Entry { path, name, .. } => {
                let mut a = s(&["http", "show", path, "--entry", name, "--reveal"]);
                a.extend(self.pflag());
                Some((a, "request"))
            }
            Item::History { id } => Some((
                s(&["http", "history", "show", id, "--reveal"]),
                "history entry",
            )),
            _ => None,
        }
    }
}

/// A collection whose name says it costs money (`… (REAL AWS - costs
/// money …)`): its runs and sends need a second press.
pub fn costs_money(path: &str) -> bool {
    path.split('/')
        .next()
        .is_some_and(|c| c.to_ascii_uppercase().contains("REAL AWS"))
}

fn home_dir() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|d| d.home_dir().to_path_buf())
}

/// An `Import file…` candidate's row: its name, then what it looks like,
/// where it is and how old.
fn candidate_row(c: &files::Candidate, home: Option<&Path>, now: SystemTime) -> Built {
    let name = c.path.file_name().map_or_else(
        || c.path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    let bruno = c.kind == files::Kind::Bruno;
    let text = if bruno { format!("{name}/") } else { name };
    let dir = c
        .path
        .parent()
        .map_or(String::new(), |d| files::shorten(d, home));
    let hint = format!(
        "{} · {dir} · {}",
        c.kind.label(),
        files::age_words(c.modified, now)
    );
    Built::leaf(
        &text,
        &hint,
        Item::ImportPath {
            path: c.path.to_string_lossy().into_owned(),
            bruno,
        },
    )
}

fn part_flag(part: &str) -> &'static str {
    if part == "http" { "--http" } else { "--env" }
}

/// `profile show <name> [--http|--env | --all] [--reveal] --json`.
fn env_show_args(name: &str, part: Option<&str>, reveal: bool) -> Vec<String> {
    let mut a: Vec<String> = ["profile", "show", name]
        .iter()
        .map(|x| x.to_string())
        .collect();
    a.push(part.map_or("--all", part_flag).to_string());
    if reveal {
        a.push("--reveal".into());
    }
    a.push("--json".into());
    a
}

/// A profile's level: `HTTP`, then `Env`, each with its keys in
/// Kludge's order.
fn env_groups(profile: &str, list: &[EnvEntry]) -> Vec<Built> {
    [("HTTP", "http"), ("Env", "env")]
        .into_iter()
        .map(|(label, part)| {
            let keys = list
                .iter()
                .filter(|e| e.part == part)
                .map(|e| {
                    Built::leaf(
                        &e.key,
                        "",
                        Item::EnvKey {
                            profile: profile.to_string(),
                            part: part.to_string(),
                            key: e.key.clone(),
                            secret: e.secret,
                        },
                    )
                })
                .collect();
            let hint = if part == "http" {
                "the HTTP tab's {{KEY}}"
            } else {
                "the environment of what a session spawns"
            };
            Built::group(
                label,
                hint,
                Item::EnvPart {
                    profile: profile.to_string(),
                    part: part.to_string(),
                },
                keys,
            )
        })
        .collect()
}

/// The value of `part`/`key` in a `profile show --reveal` answer; never
/// Kludge's mask (`masked`), which must not be copied or edited.
fn find_value(list: Vec<EnvEntry>, part: &str, key: &str) -> Result<String, String> {
    super::env::find_value(list, part, key, "Kludge", "the profile")
}

/// The last `embeddings check` a search ran and when; None inside: this
/// Kludge could not run it (too old, or it did not answer).
type Checked = Arc<Mutex<Option<(Instant, Option<parse::EmbedCheck>)>>>;

/// `kludge server status`'s embeddings parts (no server: not running).
fn server_status(r: &dyn Runner) -> Option<parse::ServerStatus> {
    read_server_status(r).2.ok()
}

/// `kludge server status --json` (6.11.0; `{"server":null}` and exit 1
/// with no server), else its text: 6.8.0 ignores the flag and prints the
/// text, a Kludge that refuses it (exit 2) is asked without it. The call
/// made, its exit code, and what it says.
pub(super) fn read_server_status(
    r: &dyn Runner,
) -> (
    Vec<String>,
    Option<i32>,
    Result<parse::ServerStatus, Failure>,
) {
    let mut args: Vec<String> = ["server", "status", "--json"].map(String::from).to_vec();
    let (code, res) = cli::answer(&TOOL, r, &args, LIST_TIMEOUT, None);
    let o = match res {
        Ok(o) => o,
        Err(f) => return (args, code, Err(f)),
    };
    if let Ok(st) = parse::server_status_json(&o.text) {
        return (args, code, Ok(st));
    }
    let refused = code == Some(2) || cli::needs_newer(&o.stderr);
    if !refused && !o.text.trim().is_empty() {
        return (args, code, Ok(parse::server_status(&o.text)));
    }
    args.pop();
    let (code, res) = cli::answer(&TOOL, r, &args, LIST_TIMEOUT, None);
    let st = res.map(|o| parse::server_status(&o.text));
    (args, code, st)
}

/// `kludge embeddings check --json`, its answer whether it exits 0 or 1;
/// None from a Kludge without `--json` or one that did not answer.
fn embed_check(r: &dyn Runner, timeout: Duration) -> Option<parse::EmbedCheck> {
    let args: Vec<String> = ["embeddings", "check", "--json"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let (_, out) = cli::answer(&TOOL, r, &args, timeout, None);
    parse::embed_check(&out.ok()?.text).ok()
}

/// Why a vector search's answer (`res`, on `table`) is empty, failed or
/// partial, beyond what Kludge said: the server re-embedding the table
/// (asked after every vector search while a re-embed runs, so the line
/// follows it), else, for an empty or failed answer, `embeddings check`
/// finding the table written by another model (with its fix). None when
/// neither says anything.
fn vector_why(
    r: &dyn Runner,
    res: &Result<(Vec<parse::Scored>, Option<String>), String>,
    table: &str,
    reembedding: &AtomicBool,
    checked: &Checked,
) -> Option<String> {
    // A store that did not open: the server and the check would say so
    // again.
    if matches!(res, Err(e) if parse::store_is_closed(e)) {
        return None;
    }
    let empty = match res {
        Err(e) => e != NEEDS_NEWER && e != "cancelled",
        Ok((hits, _)) => hits.is_empty(),
    };
    let fell_back = matches!(res, Ok((_, Some(n))) if parse::embed_trouble(n));
    if !(empty || fell_back || reembedding.load(Ordering::Relaxed)) {
        return None;
    }
    if let Some(st) = server_status(r) {
        reembedding.store(st.reembedding(), Ordering::Relaxed);
        if let Some(line) = st.reembed_line(Some(table), false) {
            return Some(format!("{line} results may be partial until it ends"));
        }
    }
    if !empty {
        return None;
    }
    let mut last = lock_checked(checked);
    let fresh = last
        .as_ref()
        .is_some_and(|(at, _)| at.elapsed() < CHECK_FRESH);
    if !fresh {
        *last = Some((Instant::now(), embed_check(r, EMBED_LATER)));
    }
    let c = last.as_ref()?.1.as_ref()?;
    let t = c
        .tables
        .iter()
        .find(|t| t.table == table && t.verdict == "mismatch")?;
    // A failed probe's fix is the search's own line already; the table's
    // finding is what this adds.
    let fix = match c.fix.as_deref() {
        Some(f) if c.verdict == "mismatch" => format!("; {f}"),
        _ => String::new(),
    };
    Some(format!("embeddings check: {table} {}{fix}", t.detail))
}

fn lock_checked(
    c: &Checked,
) -> std::sync::MutexGuard<'_, Option<(Instant, Option<parse::EmbedCheck>)>> {
    c.lock().unwrap_or_else(|e| e.into_inner())
}

/// Why a code search found nothing when Kludge said nothing: no root is
/// indexed (`kg roots`). None when one is, or the listing failed.
fn nothing_indexed(r: &dyn Runner) -> Option<String> {
    let args = vec!["kg".to_string(), "roots".to_string(), "--json".to_string()];
    let roots = call(r, &args, LIST_TIMEOUT, None)
        .and_then(|o| read(&args, parse::kg_roots(&o.text)))
        .ok()?;
    (!roots.iter().any(|(_, indexed)| *indexed))
        .then(|| "nothing indexed yet: Search code › Index".to_string())
}

fn at_elapsed(k: &Kids) -> Duration {
    match k {
        Kids::Lazy(Load::Ready { at, .. }) => at.elapsed(),
        _ => Duration::ZERO,
    }
}

#[cfg(test)]
pub(crate) mod tests;
