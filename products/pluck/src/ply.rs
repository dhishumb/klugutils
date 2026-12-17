//! Ply 2.7.0 (3.16.0, plan `docs/plans/pluck-ply.md`): "where should this
//! run?" A run (an Issei launch, Open Kludge, a code hit opened at its
//! line) goes to a new pane or a new tab of a Ply session the user picks,
//! never typed into a pane that is there: `ply run <session> --split right
//! | --tab [--new] --cwd <root> --title <t> [--keep] --json -- <argv…>`,
//! which execs the argv (no shell) with the caller's PATH, focuses the new
//! pane and raises its windows (or opens one), and prints
//! `{"pane","session","tab"}`. `--split right` splits the session's
//! focused pane, inside its tab (3.17.4); Ply refuses it when that pane is
//! floating, and then the run goes to a new tab of the same session
//! instead (`start`, logged). `--split` came with `run` itself (2.7.0), so
//! `RUNS` gates both.
//!
//! The picker's options, in order (`choices`, 3.17.4: "it should be
//! opening a new pane or attaching to a pane already there", the user):
//! the live sessions with a window open (`windows_open`), most recently
//! used first, each twice, "<session> · new pane here" (`Place::Split`)
//! then "<session> · new tab"; then the live sessions without one with a
//! pane inside the project's root (realpath'd: Ply's `cwd` is macOS's
//! `/private/…`), the other live sessions, most recently used first, the
//! sessions on disk, a new session named after the project (made unique,
//! or the name typed), and, for an Issei launch, Pluck's own run view.
//! Every choice that will open a window says so in its hint. The first
//! "new pane here" is highlighted (`preselect`), so a run lands in the
//! window already open rather than a second one. Pluck's own `pluck-*`
//! sessions (`terminal::open`) are left out.
//!
//! `ply ls --json` is read with 2.7.0's quirk: a `ply` that starts its
//! daemon first prints that on stdout (`… INFO ply::client: spawning
//! daemon …`), so the JSON is taken from the first line that starts one
//! (2.8.0 logs to stderr; the skip stays for 2.7.0). On-disk sessions
//! (`live: false`) have their pane ids remapped when Ply brings them back
//! (and every id restarts when the daemon starts cold), so a pane is only
//! ever matched in a live session, by id and by the title Pluck gave it,
//! which `ls --json` calls `name` (`pane_state`; a pane's `title` is the
//! terminal's own). `ply close-pane <id>` sends the pane SIGHUP (SIGKILL
//! 5 s later); Pluck sends it only to a pane it started (Issei's "Running
//! in Ply" rows), and from 2.8.0 (`CHECKS`, 3.16.1) names the session and
//! title it expects (`--session S --title T`), so Ply itself refuses a
//! pane that changed hands between the `ls` and the close.
//!
//! From Ply 3.2.0 (`FOCUS`, 3.17.4) `ply focus-pane <id> --session S
//! --title T --json` goes to a pane Pluck started: its tab made active,
//! the pane focused in every window on the session and those raised (one
//! opened when none is), `{"session","pane","tab"}` printed. It refuses
//! (exit 1, nothing changed) a pane that is gone (`no such pane: 7`) or
//! not the one named (`pane 7 is in session …, not …`, `… is named "…",
//! not "…"`); `focus` says which (`FocusRefused`).
//!
//! From Ply 3.3.0 (`SPLIT_AT`, 3.18.0: "can it look for where the
//! project is running or maybe ask the session where i want to open the
//! pane not just the current one", the user) `ply run <s> --split right
//! --at <pane> [--at-title T]` splits beside a pane named by id, in
//! whichever tab holds it. The picker (`choices_for`) then starts with a
//! "new pane next to" row for each pane of a live session inside the
//! project's root (`Place::SplitAt`), the sessions with a window open
//! first; then each open window's "new pane here", then its "new tab",
//! then the rest as in 3.17.4. `--at-title` is passed only for a pane
//! whose `name` is a title Pluck gives (`pluck_named`): a label the user
//! gave may be changed at any time, and Pluck's own are what it checks
//! elsewhere. Ply refuses, and makes nothing, when the pane changed
//! (`pane 7 changed; try again`: `ls` again and, the pane still there,
//! once more), is floating or is gone (a new tab of that session
//! instead, said in the footer); any other refusal (another session,
//! another name) is said and nothing else is tried. Ply 3.3.0's `ls
//! --json` lists a tab's floating panes with its tiled ones and does not
//! mark them, so a floating pane is offered and refused then; a
//! `floating` Ply may add is read and such a pane left out.
//!
//! Below 2.7.0 (or without `ply`) nothing here runs: Issei launches in
//! the panel and the Open … levels type into a session as before, with
//! `OLDER` said.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::command::Failure;
use crate::sources::Waker;
use crate::sources::cli::{Runner, log_line};

/// The first Ply with `run`, `ls --json` and `close-pane`.
pub const RUNS: (u32, u32, u32) = (2, 7, 0);
/// The first Ply whose `close-pane` takes `--session` and `--title` and
/// closes nothing when the pane is not that.
pub const CHECKS: (u32, u32, u32) = (2, 8, 0);
/// The first Ply with `focus-pane` (go to a pane: its tab, its windows).
pub const FOCUS: (u32, u32, u32) = (3, 2, 0);
/// The first Ply whose `run --split` takes `--at <pane>` (split beside
/// that pane, in its tab) and `--at-title`.
pub const SPLIT_AT: (u32, u32, u32) = (3, 3, 0);
/// The first Ply with `run --split left|up`, `--size N%` and `--tab
/// --tiling manual` (3.25.0: the debug tab, Issei on the right, Kludge
/// on the left).
pub const DEBUG_TABS: (u32, u32, u32) = (3, 5, 0);
/// The first Ply whose `run --tab` takes `--tab-title` (3.48.0: a debug
/// tab is named for what it debugs; an older Ply shows `Tab N`).
pub const TAB_TITLE: (u32, u32, u32) = (3, 23, 0);
/// The first Ply whose `ls --json` says when each session's window last
/// had the focus (`focused_at`): Run, Debug, Sync and make tabs open in
/// the window the user was in (`issei::debug::tab_session`, 3.54.0),
/// and a tab `ply run` opened gives each window back the tab it was on
/// when it closes.
pub const FRONT: (u32, u32, u32) = (3, 29, 0);
/// What a Ply before `FOCUS` gets said when asked to go to a pane.
pub const FOCUS_OLDER: &str = "going to a running launch needs Ply 3.2.0 or later";
/// What an older Ply (or none) gets said.
pub const OLDER: &str = "Ply 2.7.0 or later runs this in a Ply tab";
/// `ply --version`, `ls`, `run`, `close-pane`: all answer at once.
pub const TIMEOUT: Duration = Duration::from_secs(10);

/// `ply --version`: `ply 2.7.0`.
pub fn version(text: &str) -> Option<(u32, u32, u32)> {
    let v = text.split_whitespace().nth(1)?;
    let mut parts = v.split(['.', '-', '+']).map(|p| p.parse::<u32>().ok());
    Some((parts.next()??, parts.next()??, parts.next()??))
}

/// One session of `ply ls --json`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Session {
    pub name: String,
    /// False: on disk only (no process; its pane ids are remapped when
    /// Ply brings it back).
    #[serde(default)]
    pub live: bool,
    #[serde(default)]
    pub windows_open: u32,
    /// Unix seconds; 0 when Ply does not know.
    #[serde(default)]
    pub last_used: u64,
    /// Unix ms of the last time a window showing it gained the keyboard
    /// focus (Ply 3.29.0, `FRONT`); 0 with no window on it, none focused
    /// since plyd started, or an older Ply.
    #[serde(default)]
    pub focused_at: u64,
    #[serde(default)]
    pub tabs: Vec<Tab>,
}

/// The live session `ls` lists pane `pane` in (Ply's pane ids are its
/// daemon's, so at most one).
pub fn session_of(sessions: &[Session], pane: u64) -> Option<&str> {
    sessions
        .iter()
        .filter(|s| s.live)
        .find(|s| s.tabs.iter().flat_map(|t| &t.panes).any(|p| p.id == pane))
        .map(|s| s.name.as_str())
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Tab {
    /// From 0; the tab bar shows it plus one.
    pub index: u32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub panes: Vec<Pane>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Pane {
    pub id: u64,
    #[serde(default)]
    pub cwd: String,
    /// The foreground process (`zsh`, `bash`; `ply` while `--keep` holds
    /// a pane whose command ended; empty on disk).
    #[serde(default)]
    pub process: String,
    /// Its own shell owns the terminal (nothing runs in it).
    #[serde(default)]
    pub idle: bool,
    /// What `ply run --title` named it (or the user, `rename pane`).
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub focused: bool,
    /// In its tab's floating layer. Ply 3.3.0 does not say (a tab's
    /// `panes` holds its floating panes too, unmarked): false until a Ply
    /// does.
    #[serde(default)]
    pub floating: bool,
}

/// `ply ls --json` (or `run --json`): the JSON from the first line that
/// starts it, past a daemon's start-up line (Ply 2.7.0 printed it on
/// stdout; 2.8.0 prints only the JSON there).
fn json_part(out: &str) -> &str {
    let mut at = 0;
    for line in out.split_inclusive('\n') {
        if line.trim_start().starts_with(['[', '{']) {
            return &out[at..];
        }
        at += line.len();
    }
    out
}

pub fn sessions(out: &str) -> Result<Vec<Session>, String> {
    serde_json::from_str(json_part(out)).map_err(|e| format!("ply ls: {e}"))
}

/// `ply run --json`: where the command went.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Started {
    pub pane: u64,
    pub session: String,
    /// From 0, at the time it started (closing a tab shifts the others).
    pub tab: u32,
}

/// What `ply` said on stderr, without its `Error: `.
fn said(stderr: &str) -> String {
    let t = crate::sources::cli::error_text(stderr);
    t.strip_prefix("Error: ").map_or(t.clone(), str::to_string)
}

pub fn started(out: &str) -> Result<Started, String> {
    serde_json::from_str(json_part(out).trim()).map_err(|e| format!("ply run: {e}"))
}

/// Where a run goes.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Place {
    /// A new pane beside this session's focused pane, in its tab
    /// (`--split right`; 3.17.4). Only offered for a session with a
    /// window open.
    Split(String),
    /// A new pane beside pane `pane` of this session, in whichever tab
    /// holds it (`--split right --at`, Ply 3.3.0; 3.18.0); `at_title`
    /// is the `name` Ply must find on it (`--at-title`), only a title
    /// Pluck gave.
    SplitAt {
        session: String,
        pane: u64,
        at_title: Option<String>,
    },
    /// A new tab of this session (live or on disk).
    Tab(String),
    /// A new session of this name (`--new`).
    New(String),
    /// Pluck's own run view (an Issei launch only).
    Here,
}

impl Place {
    /// What config `run_places` keeps (a new session is that session the
    /// next time). A new pane is `ply-pane:<session>` (3.17.4); one beside
    /// a pane `ply-at:<session>` (3.18.0), never the pane's id, which Ply
    /// gives again to another pane once the daemon starts over; the keys
    /// before them (`ply:<session>`, `here`) read as they always did.
    pub fn key(&self) -> String {
        match self {
            Place::Split(s) => format!("ply-pane:{s}"),
            Place::SplitAt { session, .. } => format!("ply-at:{session}"),
            Place::Tab(s) | Place::New(s) => format!("ply:{s}"),
            Place::Here => "here".into(),
        }
    }
}

/// One row of the picker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub text: String,
    pub hint: String,
    pub place: Place,
    /// Its session has a window open now (the run lands in it).
    pub window_open: bool,
}

/// What a hint says of a choice that will open a window.
pub const OPENS_WINDOW: &str = "opens a new window";

/// `p` with symlinks resolved (`/tmp` → `/private/tmp`); as it is when
/// it cannot be (gone).
pub fn real(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

/// `path` with `home` as `~`.
fn tilde(path: &str, home: Option<&Path>) -> String {
    match home.map(real) {
        Some(h) => match Path::new(path).strip_prefix(&h) {
            Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
            Ok(rest) => format!("~/{}", rest.display()),
            Err(_) => match home.and_then(|h| Path::new(path).strip_prefix(h).ok()) {
                Some(rest) if rest.as_os_str().is_empty() => "~".into(),
                Some(rest) => format!("~/{}", rest.display()),
                None => path.to_string(),
            },
        },
        None => path.to_string(),
    }
}

/// A session name from `s`: letters, digits, `-`, `_` and `.`; anything
/// else one `-`. Empty when nothing is left.
pub fn clean_name(s: &str) -> String {
    let mut out = String::new();
    for c in s.trim().chars() {
        if c.is_ascii_alphanumeric() || "-_.".contains(c) {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let out: String = out.chars().take(40).collect();
    out.trim_matches('-').to_string()
}

/// `base`, or `base-2`, `base-3` … : a name no session has.
pub fn unique_name(base: &str, sessions: &[Session]) -> String {
    let base = match clean_name(base) {
        b if b.is_empty() => "run".to_string(),
        b => b,
    };
    let taken = |n: &str| sessions.iter().any(|s| s.name == n);
    if !taken(&base) {
        return base;
    }
    (2..)
        .map(|i| format!("{base}-{i}"))
        .find(|n| !taken(n))
        .unwrap_or(base)
}

/// `5 m ago`, `3 h ago`, `2 d ago`.
fn ago(secs: u64) -> String {
    match secs {
        0..60 => "just now".into(),
        60..3600 => format!("{} m ago", secs / 60),
        3600..86400 => format!("{} h ago", secs / 3600),
        _ => format!("{} d ago", secs / 86400),
    }
}

/// The pane of `s` inside `root` to name it by: an idle one first, then
/// the focused one, then the first.
fn pane_in<'a>(s: &'a Session, root: &Path) -> Option<(&'a Tab, &'a Pane)> {
    let inside: Vec<(&Tab, &Pane)> = s
        .tabs
        .iter()
        .flat_map(|t| t.panes.iter().map(move |p| (t, p)))
        .filter(|(_, p)| !p.cwd.is_empty() && real(Path::new(&p.cwd)).starts_with(root))
        .collect();
    inside
        .iter()
        .find(|(_, p)| p.idle)
        .or_else(|| inside.iter().find(|(_, p)| p.focused))
        .or_else(|| inside.first())
        .copied()
}

/// What a pane is doing, as a row says it: `idle` (its shell at a
/// prompt), its foreground process, or `busy` when Ply does not know.
fn doing(p: &Pane) -> String {
    if p.idle {
        "idle".to_string()
    } else if p.process.is_empty() {
        "busy".to_string()
    } else {
        p.process.clone()
    }
}

/// Whether `name` is a title Pluck gives a pane it starts: Issei's
/// `<project> · <env> · <mode>` and `<profile> · <env> · profile`, Open
/// Issei's `issei`, Kludge's `kludge` and `kludge · <file>:<line>`; 3.49.0
/// the tabs of session `issei`: `run - <name>`, `test - <name>`, `debug -
/// <name>`, `sync - <name>`; 3.50.0 `make - <project>: <target>` and the
/// debug's own tabs `kludge - <name>`, `editor - <name>`. Only such a pane
/// is split beside with `--at-title` (module docs).
pub fn pluck_named(name: &str) -> bool {
    let parts: Vec<&str> = name.split(" · ").collect();
    let kind_tab = name.split_once(" - ").is_some_and(|(k, rest)| {
        matches!(
            k,
            "run" | "test" | "debug" | "sync" | "make" | "kludge" | "editor"
        ) && !rest.trim().is_empty()
    });
    kind_tab
        || matches!(name, "issei" | "kludge")
        || (parts.len() == 2 && parts[0] == "kludge" && !parts[1].trim().is_empty())
        || (parts.len() == 3 && parts.iter().all(|p| !p.trim().is_empty()))
}

/// Ply 3.3.0's rows (3.18.0): a new pane beside each tiled pane of a
/// live session inside `root`, the sessions with a window open first,
/// each by last use; within one, by tab, then as its tab lists them.
fn beside_rows(theirs: &[&Session], root: &Path, home: Option<&Path>) -> Vec<Choice> {
    let mut live: Vec<&Session> = theirs.iter().copied().filter(|s| s.live).collect();
    live.sort_by(|a, b| {
        (b.windows_open > 0)
            .cmp(&(a.windows_open > 0))
            .then_with(|| b.last_used.cmp(&a.last_used))
            .then_with(|| a.name.cmp(&b.name))
    });
    let mut out = Vec::new();
    for s in live {
        let open = s.windows_open > 0;
        for t in &s.tabs {
            for p in &t.panes {
                if p.floating || p.cwd.is_empty() || !real(Path::new(&p.cwd)).starts_with(root) {
                    continue;
                }
                let mut hint = vec![if open {
                    "beside that pane, in the window open".to_string()
                } else {
                    format!("beside that pane · {OPENS_WINDOW}")
                }];
                if !p.name.is_empty() {
                    hint.push(format!("\"{}\"", p.name));
                }
                out.push(Choice {
                    text: format!(
                        "new pane next to {} · tab {} · {} · {}",
                        s.name,
                        t.index + 1,
                        tilde(&p.cwd, home),
                        doing(p)
                    ),
                    hint: hint.join(" · "),
                    place: Place::SplitAt {
                        session: s.name.clone(),
                        pane: p.id,
                        at_title: pluck_named(&p.name).then(|| p.name.clone()),
                    },
                    window_open: open,
                });
            }
        }
    }
    out
}

/// What the picker offers, in order, for a Ply before 3.3.0 (module
/// docs, 3.17.4): `choices_for` without `split_at`, as the tests ask it.
#[cfg(test)]
pub fn choices(
    sessions: &[Session],
    root: Option<&Path>,
    base: &str,
    here: bool,
    home: Option<&Path>,
    now: u64,
) -> Vec<Choice> {
    choices_for(false, sessions, root, base, here, home, now)
}

/// What the picker offers, in order (module docs). `root`: the project's
/// (None: no project, Open Kludge); `base`: the new session's name;
/// `here`: offer Pluck's own run view; `now`: unix seconds. With
/// `split_at` (Ply 3.3.0, `Listed::split_at`), a new pane beside each of
/// the project's panes first, then each open window's new pane, then its
/// new tab; without, the rows of 3.17.4.
pub fn choices_for(
    split_at: bool,
    sessions: &[Session],
    root: Option<&Path>,
    base: &str,
    here: bool,
    home: Option<&Path>,
    now: u64,
) -> Vec<Choice> {
    let root = root.map(real);
    let theirs: Vec<&Session> = sessions
        .iter()
        .filter(|s| !crate::terminal::is_pluck_session(&s.name))
        .collect();
    let mut out = match &root {
        Some(r) if split_at => beside_rows(&theirs, r, home),
        _ => Vec::new(),
    };
    let mut listed: Vec<&str> = Vec::new();
    let used = |s: &Session| {
        (s.last_used > 0).then(|| format!("used {}", ago(now.saturating_sub(s.last_used))))
    };
    // Most recently used first; never-known last, by name.
    let by_use = |a: &&&Session, b: &&&Session| {
        b.last_used
            .cmp(&a.last_used)
            .then_with(|| a.name.cmp(&b.name))
    };
    let mut open: Vec<&&Session> = theirs
        .iter()
        .filter(|s| s.live && s.windows_open > 0)
        .collect();
    open.sort_by(by_use);
    // 3.17.4: each open window's new pane then its new tab; with Ply
    // 3.3.0 every new pane (beside the focused one), then every new tab.
    let mut tabs = Vec::new();
    for s in open {
        let mut facts = Vec::new();
        if let Some((t, p)) = root.as_ref().and_then(|r| pane_in(s, r)) {
            facts.push(format!(
                "in the project (tab {}, {})",
                t.index + 1,
                tilde(&p.cwd, home)
            ));
        }
        facts.extend(used(s));
        let tail = facts.iter().map(|f| format!(" · {f}")).collect::<String>();
        out.push(Choice {
            text: format!("{} · new pane here", s.name),
            hint: format!("beside its focused pane, in the window open{tail}"),
            place: Place::Split(s.name.clone()),
            window_open: true,
        });
        let tab = Choice {
            text: format!("{} · new tab", s.name),
            hint: format!("a new tab, in the window open{tail}"),
            place: Place::Tab(s.name.clone()),
            window_open: true,
        };
        if split_at {
            tabs.push(tab);
        } else {
            out.push(tab);
        }
        listed.push(&s.name);
    }
    out.extend(tabs);
    if let Some(root) = &root {
        let rest: Vec<&&Session> = theirs
            .iter()
            .filter(|s| s.live && !listed.contains(&s.name.as_str()))
            .collect();
        for s in rest {
            if let Some((t, p)) = pane_in(s, root) {
                let what = doing(p);
                out.push(Choice {
                    text: format!(
                        "{} · tab {} · {} · {what}",
                        s.name,
                        t.index + 1,
                        tilde(&p.cwd, home)
                    ),
                    hint: format!("in the project: a new tab there · {OPENS_WINDOW}"),
                    place: Place::Tab(s.name.clone()),
                    window_open: false,
                });
                listed.push(&s.name);
            }
        }
    }
    let mut live: Vec<&&Session> = theirs
        .iter()
        .filter(|s| s.live && !listed.contains(&s.name.as_str()))
        .collect();
    live.sort_by(by_use);
    for s in live {
        let mut hint = vec![format!("a new tab · {OPENS_WINDOW}")];
        hint.extend(used(s));
        out.push(Choice {
            text: s.name.clone(),
            hint: hint.join(" · "),
            place: Place::Tab(s.name.clone()),
            window_open: false,
        });
    }
    for s in theirs.iter().filter(|s| !s.live) {
        out.push(Choice {
            text: s.name.clone(),
            hint: format!("on disk: Ply brings it back, then a new tab · {OPENS_WINDOW}"),
            place: Place::Tab(s.name.clone()),
            window_open: false,
        });
    }
    let name = unique_name(base, sessions);
    let at = root
        .as_ref()
        .map_or_else(|| "~".to_string(), |r| tilde(&r.to_string_lossy(), home));
    out.push(Choice {
        text: format!("New terminal session {name} in {at}"),
        hint: format!("or type a name · {OPENS_WINDOW}"),
        place: Place::New(name),
        window_open: false,
    });
    if here {
        out.push(Choice {
            text: "Here in Pluck".into(),
            hint: "the run view in the panel".into(),
            place: Place::Here,
            window_open: false,
        });
    }
    out
}

/// The row for a name typed at the picker: that session when there is
/// one, else a new session of that name. None for nothing usable.
pub fn typed_choice(typed: &str, sessions: &[Session], at: &str) -> Option<Choice> {
    let name = clean_name(typed);
    if name.is_empty() {
        return None;
    }
    if let Some(s) = sessions.iter().find(|s| s.name == name) {
        let open = s.live && s.windows_open > 0;
        return Some(Choice {
            text: format!("{name}: a new tab"),
            hint: if open {
                "the session typed".into()
            } else {
                format!("the session typed · {OPENS_WINDOW}")
            },
            place: Place::Tab(name),
            window_open: open,
        });
    }
    Some(Choice {
        text: format!("New terminal session {name} in {at}"),
        hint: format!("the name typed · {OPENS_WINDOW}"),
        place: Place::New(name),
        window_open: false,
    })
}

/// The row of `choices` to highlight (3.17.4): the one config
/// `run_places` keeps for this project (`remembered`, `Place::key`) when
/// its session still has a window open (or it is Pluck's own run view);
/// else the first session with a window open, its new pane; with no
/// window open anywhere, the one kept when it is listed, a new session
/// when the one kept is gone, else the first.
///
/// With Ply 3.3.0's rows (3.18.0) a new pane kept (`ply-at:<s>`, or
/// 3.17.4's `ply-pane:<s>`) is its session's first pane of the project
/// (pane ids change), else, for `ply-at:`, that session's new pane here;
/// the default is the first pane of the project in a window open, before
/// any focused pane's; and, with no window open anywhere, the first pane
/// of the project before a new session. A row that would open a second
/// window is never the default while one is open (3.17.4).
pub fn preselect(choices: &[Choice], remembered: Option<&str>) -> usize {
    let beside = |c: &Choice| matches!(c.place, Place::SplitAt { .. });
    let kept = remembered.and_then(|r| {
        let pane = r
            .strip_prefix("ply-at:")
            .or_else(|| r.strip_prefix("ply-pane:"));
        pane.and_then(|s| {
            choices
                .iter()
                .position(|c| matches!(&c.place, Place::SplitAt { session, .. } if session == s))
        })
        .or_else(|| choices.iter().position(|c| c.place.key() == r))
        .or_else(|| {
            let s = r.strip_prefix("ply-at:")?;
            choices
                .iter()
                .position(|c| c.place == Place::Split(s.to_string()))
        })
    });
    if let Some(i) = kept.filter(|&i| choices[i].window_open || choices[i].place == Place::Here) {
        return i;
    }
    if let Some(i) = choices.iter().position(|c| c.window_open && beside(c)) {
        return i;
    }
    if let Some(i) = choices
        .iter()
        .position(|c| c.window_open && matches!(c.place, Place::Split(_)))
    {
        return i;
    }
    if let Some(i) = kept.or_else(|| choices.iter().position(beside)) {
        return i;
    }
    if ["ply:", "ply-pane:", "ply-at:"]
        .iter()
        .any(|k| remembered.is_some_and(|r| r.starts_with(k)))
        && let Some(i) = choices
            .iter()
            .position(|c| matches!(c.place, Place::New(_)))
    {
        return i;
    }
    0
}

/// Whether `ply run` should leave windows alone (`--no-window`): a
/// scratch Pluck (`PLUCK_ISOLATED=1`) or a test (`PLUCK_PLY_NO_WINDOW=1`).
/// A window opened from either would attach to the user's own daemon.
pub(crate) fn no_window() -> bool {
    ["PLUCK_ISOLATED", "PLUCK_PLY_NO_WINDOW"]
        .iter()
        .any(|k| std::env::var(k).is_ok_and(|v| v == "1"))
}

/// What a pane needs that Ply doesn't pass on (3.25.1): `ply run`
/// forwards the caller's PATH and nothing else; the pane gets plyd's
/// environment. Issei reads `UV_PROJECT_ENVIRONMENT` to find a uv venv
/// outside the project, so it goes as `env K=V` in front of the command
/// (Ply execs argv with no shell: exact, no quoting; `env` execs the
/// command in place, so the pane's process is still the command).
pub const PANE_VARS: [&str; 1] = ["UV_PROJECT_ENVIRONMENT"];

/// `PANE_VARS` that Pluck's own environment has.
pub fn pane_vars() -> Vec<(String, String)> {
    PANE_VARS
        .iter()
        .filter_map(|k| std::env::var(k).ok().map(|v| (k.to_string(), v)))
        .collect()
}

/// `argv` with `env K=V …` in front when there is anything to pass.
pub fn with_pane_env(argv: Vec<String>, vars: &[(String, String)]) -> Vec<String> {
    if vars.is_empty() {
        return argv;
    }
    let mut a = vec!["env".to_string()];
    a.extend(vars.iter().map(|(k, v)| format!("{k}={v}")));
    a.extend(argv);
    a
}

/// A run to start in Ply: where, from which directory, the tab's title,
/// whether `--keep` holds the pane when it ends, the command (argv, no
/// shell) and the PATH it gets (Ply hands the caller's on).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Job {
    pub place: Place,
    pub cwd: PathBuf,
    pub title: String,
    pub keep: bool,
    pub argv: Vec<String>,
    pub path: Option<String>,
}

/// `ply run`'s arguments for `job` (None for `Place::Here`): a new pane
/// beside the focused one (`--split right`) or beside a pane named by id
/// (`--at`, 3.3.0), or a new tab, `--new` for a new session.
pub fn run_args(job: &Job) -> Option<Vec<String>> {
    let mut a: Vec<String> = vec!["run".into()];
    match &job.place {
        Place::Split(s) => a.extend([s.clone(), "--split".into(), "right".into()]),
        Place::SplitAt {
            session,
            pane,
            at_title,
        } => {
            a.extend([
                session.clone(),
                "--split".into(),
                "right".into(),
                "--at".into(),
                pane.to_string(),
            ]);
            if let Some(t) = at_title {
                a.extend(["--at-title".into(), t.clone()]);
            }
        }
        Place::Tab(s) => a.extend([s.clone(), "--tab".into()]),
        Place::New(s) => a.extend([s.clone(), "--tab".into(), "--new".into()]),
        Place::Here => return None,
    }
    a.extend([
        "--cwd".into(),
        job.cwd.to_string_lossy().into_owned(),
        "--title".into(),
        job.title.clone(),
    ]);
    if job.keep {
        a.push("--keep".into());
    }
    if no_window() {
        a.push("--no-window".into());
    }
    a.push("--json".into());
    a.push("--".into());
    a.extend(job.argv.iter().cloned());
    Some(a)
}

/// Start `job` (module docs): `start_noted`, where it went, as the
/// tests ask it.
#[cfg(test)]
pub fn start(ply: &dyn Runner, log: &str, job: &Job) -> Result<Started, String> {
    start_noted(ply, log, job).map(|w| w.started)
}

/// Where a run went, and, when it is not where it was asked to go, what
/// Pluck did instead (`pane 7 is floating, so a new tab`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Went {
    pub started: Started,
    pub instead: Option<String>,
}

impl Went {
    /// What a footer line adds: ` (<instead>)`, or nothing.
    pub fn aside(&self) -> String {
        self.instead
            .as_ref()
            .map_or_else(String::new, |i| format!(" ({i})"))
    }
}

/// Ply 3.3.0's refusals of `--at` (module docs), in what `said` leaves.
fn at_changed(said: &str) -> bool {
    said.ends_with(" changed; try again")
}

fn at_gone(said: &str) -> bool {
    said.contains("no such pane: ")
}

fn at_floating(said: &str) -> bool {
    said.contains(" is floating; ")
}

/// Pane `pane` of live session `session`, tiled, carrying `name` when
/// one is given, as `ls` lists it now.
fn still_there(sessions: &[Session], session: &str, pane: u64, name: Option<&str>) -> bool {
    sessions
        .iter()
        .filter(|s| s.live && s.name == session)
        .flat_map(|s| s.tabs.iter().flat_map(|t| &t.panes))
        .any(|p| p.id == pane && !p.floating && name.is_none_or(|n| p.name == n))
}

/// Start `job` (module docs). A new pane beside the focused one that Ply
/// refuses (it is floating, say) goes to a new tab of the same session
/// instead, once. One beside pane N (Ply 3.3.0) that Ply says changed is
/// tried once more if `ls` still lists that pane; one that is floating
/// or gone (or changed twice) goes to a new tab of the same session;
/// any other refusal (another session's pane, another name) is what
/// Ply said, and nothing else is tried. Each step is logged; what was
/// done instead is in `Went::instead`. A call that timed out is not
/// tried again (it may have started). Blocking (tens of ms); run it on a
/// thread.
pub fn start_noted(ply: &dyn Runner, log: &str, job: &Job) -> Result<Went, String> {
    let tab = |s: &str, instead: String| {
        let tab = Job {
            place: Place::Tab(s.to_string()),
            ..job.clone()
        };
        start_once(ply, log, &tab)
            .map(|started| Went {
                started,
                instead: Some(instead),
            })
            .map_err(Refused::text)
    };
    let went = |r: Result<Started, Refused>| {
        r.map(|started| Went {
            started,
            instead: None,
        })
    };
    match (&job.place, start_once(ply, log, job)) {
        (Place::Split(s), Err(Refused::Said(e))) => {
            say!(
                "{log}: ply run {s} refused a new pane ({}); trying a new tab of {s}",
                log_line(&e)
            );
            tab(s, "no new pane beside the focused one, so a new tab".into())
        }
        (
            Place::SplitAt {
                session,
                pane,
                at_title,
            },
            Err(Refused::Said(mut e)),
        ) => {
            if at_changed(&e) {
                let there = list(ply, log)
                    .is_ok_and(|all| still_there(&all, session, *pane, at_title.as_deref()));
                if !there {
                    say!(
                        "{log}: ply run {session}: pane {pane} changed and is gone; trying a new tab of {session}"
                    );
                    return tab(session, format!("pane {pane} is gone, so a new tab"));
                }
                say!("{log}: ply run {session}: pane {pane} changed; trying it once more");
                match start_once(ply, log, job) {
                    Err(Refused::Said(again)) => e = again,
                    r => return went(r).map_err(Refused::text),
                }
            }
            let why = if at_changed(&e) {
                format!("pane {pane} changed")
            } else if at_floating(&e) {
                format!("pane {pane} is floating")
            } else if at_gone(&e) {
                format!("pane {pane} is gone")
            } else {
                return Err(e);
            };
            say!(
                "{log}: ply run {session} refused a new pane beside pane {pane} ({}); trying a new tab of {session}",
                log_line(&e)
            );
            tab(session, format!("{why}, so a new tab"))
        }
        (_, r) => went(r).map_err(Refused::text),
    }
}

/// Why a `ply run` did not start: what Ply said (it exited non-zero, so
/// nothing started), or anything else (a timeout, not started).
enum Refused {
    Said(String),
    Other(String),
}

impl Refused {
    fn text(self) -> String {
        match self {
            Refused::Said(e) | Refused::Other(e) => e,
        }
    }
}

/// One `ply run` for `job`, logged as the session, how and the pane,
/// never the command.
fn start_once(ply: &dyn Runner, log: &str, job: &Job) -> Result<Started, Refused> {
    let args = run_args(job).ok_or(Refused::Other("not a Ply place".into()))?;
    let how = match &job.place {
        Place::New(_) => "a new session".to_string(),
        Place::Split(_) => "a new pane".to_string(),
        Place::SplitAt { pane, .. } => format!("a new pane beside pane {pane}"),
        _ => "a new tab".to_string(),
    };
    let env: Vec<(String, String)> = job
        .path
        .iter()
        .map(|p| ("PATH".to_string(), p.clone()))
        .collect();
    let t = Instant::now();
    let (code, r) = ply.run_env(&args, &env, TIMEOUT);
    let ms = t.elapsed().as_millis();
    let session = &args[1];
    let got = match r {
        Ok(o) => started(&o.text).map_err(Refused::Other),
        Err(Failure::Exit(e)) => Err(Refused::Said(said(&e))),
        Err(f) => Err(Refused::Other(format!("ply run: {f}"))),
    };
    match &got {
        Ok(s) => say!(
            "{log}: ply run {session} ({how}) in {ms} ms: pane {} tab {}",
            s.pane,
            s.tab + 1
        ),
        Err(Refused::Said(e) | Refused::Other(e)) => say!(
            "{log}: ply run {session} ({how}) exit {} in {ms} ms: {}",
            code.map_or("-".into(), |c| c.to_string()),
            log_line(e)
        ),
    }
    got
}

/// `ply run <args>` as given (3.25.0: the debug tab and the Kludge pane
/// beside it, `issei::debug`), with `env` set on `ply` (it hands PATH
/// on). Logged as the session, `how` and the pane, never the command.
/// Blocking; run it on a thread.
pub fn run_given(
    ply: &dyn Runner,
    log: &str,
    args: &[String],
    env: &[(String, String)],
    how: &str,
) -> Result<Started, String> {
    run_given_or_refused(ply, log, args, env, how).map_err(|(_, e)| e)
}

/// `run_given`, a refusal told apart (3.52.0: Kludge split beside Issei
/// falls back to a tab of its own only when Ply refused the split):
/// `Err((true, what Ply said))` when it exited non-zero, so nothing
/// started; `Err((false, why))` for anything else (a timeout, an answer
/// it could not read), which may have started, and is not tried again.
pub fn run_given_or_refused(
    ply: &dyn Runner,
    log: &str,
    args: &[String],
    env: &[(String, String)],
    how: &str,
) -> Result<Started, (bool, String)> {
    let t = Instant::now();
    let (code, r) = ply.run_env(args, env, TIMEOUT);
    let ms = t.elapsed().as_millis();
    let session = args.get(1).map_or("", String::as_str);
    let got = match r {
        Ok(o) => started(&o.text).map_err(|e| (false, e)),
        Err(Failure::Exit(e)) => Err((true, said(&e))),
        Err(f) => Err((false, format!("ply run: {f}"))),
    };
    match &got {
        Ok(s) => say!(
            "{log}: ply run {session} ({how}) in {ms} ms: pane {} tab {}",
            s.pane,
            s.tab + 1
        ),
        Err((_, e)) => say!(
            "{log}: ply run {session} ({how}) exit {} in {ms} ms: {}",
            code.map_or("-".into(), |c| c.to_string()),
            log_line(e)
        ),
    }
    got
}

/// Whether a pane's `process` is an interactive shell, by Ply's own rule
/// (`ply-daemon`'s `is_shell`): `$SHELL`'s name or one of the usual
/// ones; a login shell's `-zsh` counts. Empty is not.
pub fn is_shell(process: &str) -> bool {
    let name = process.trim_start_matches('-');
    if name.is_empty() {
        return false;
    }
    let own = std::env::var("SHELL").ok();
    let own = own
        .as_deref()
        .and_then(|s| Path::new(s).file_name())
        .and_then(|n| n.to_str());
    own == Some(name)
        || matches!(
            name,
            "sh" | "bash" | "zsh" | "fish" | "dash" | "ksh" | "mksh" | "tcsh" | "csh" | "nu"
        )
}

/// `ply focus-pane`'s arguments: the pane, and the session and title it
/// must have (Ply refuses one that changed hands).
pub fn focus_args(session: &str, pane: u64, title: &str) -> Vec<String> {
    let mut a = vec![
        "focus-pane".to_string(),
        pane.to_string(),
        "--session".into(),
        session.to_string(),
        "--title".into(),
        title.to_string(),
    ];
    if no_window() {
        a.push("--no-window".into());
    }
    a.push("--json".into());
    a
}

/// Why `ply focus-pane` did not go there: what Ply said, and whether the
/// pane is gone (`no such pane`), not just someone else's now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FocusRefused {
    pub said: String,
    pub gone: bool,
}

/// Go to pane `pane` of `session`, titled `title` (module docs): where it
/// is now (`Started`'s session, pane and tab). Logged as the session, the
/// pane and the outcome; never a command. Blocking; run it on a thread.
pub fn focus(
    ply: &dyn Runner,
    log: &str,
    session: &str,
    pane: u64,
    title: &str,
) -> Result<Started, FocusRefused> {
    let t = Instant::now();
    let (code, r) = ply.run(&focus_args(session, pane, title), TIMEOUT, None);
    let ms = t.elapsed().as_millis();
    let got = match r {
        Ok(o) => started(&o.text).map_err(|e| FocusRefused {
            said: e.replace("ply run", "ply focus-pane"),
            gone: false,
        }),
        Err(Failure::Exit(e)) => {
            let said = said(&e);
            Err(FocusRefused {
                gone: said.starts_with("no such pane"),
                said,
            })
        }
        Err(f) => Err(FocusRefused {
            said: format!("ply focus-pane: {f}"),
            gone: false,
        }),
    };
    match &got {
        Ok(s) => say!(
            "{log}: ply focus-pane {pane} ({session}) in {ms} ms: tab {}",
            s.tab + 1
        ),
        Err(e) => say!(
            "{log}: ply focus-pane {pane} ({session}) exit {} in {ms} ms: {}",
            code.map_or("-".into(), |c| c.to_string()),
            log_line(&e.said)
        ),
    }
    got
}

/// What a pane Pluck started is doing now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaneState {
    /// Its command runs, in tab `tab` (from 0) of a live session.
    Running { tab: u32 },
    /// The command ended and `--keep` holds the pane (`process` is `ply`).
    Held { tab: u32 },
    /// No such pane in a live session of that name with that title.
    Gone,
}

/// Pane `pane` titled `title` in live session `session`, as `ls` says.
pub fn pane_state(sessions: &[Session], session: &str, pane: u64, title: &str) -> PaneState {
    let Some(s) = sessions.iter().find(|s| s.live && s.name == session) else {
        return PaneState::Gone;
    };
    for t in &s.tabs {
        if let Some(p) = t.panes.iter().find(|p| p.id == pane && p.name == title) {
            return if p.process == "ply" {
                PaneState::Held { tab: t.index }
            } else {
                PaneState::Running { tab: t.index }
            };
        }
    }
    PaneState::Gone
}

/// What `ply ls` prints on stderr while its saved state is locked (Ply
/// 3.0.x: the daemon runs with persistence off until `ply store unlock`).
pub const LOCKED_SAID: &str = "state: locked";
/// What Pluck shows wherever it lists Ply sessions then (the listing
/// itself still works). Pluck never runs `ply store unlock` itself.
pub const LOCKED: &str = "Ply's saved state is locked: run `ply store unlock`";
/// The first Ply with `store status --json` (its `state`).
pub const STORE: (u32, u32, u32) = (3, 0, 0);

/// Whether `ply`'s stderr says its saved state is locked.
pub fn says_locked(stderr: &str) -> bool {
    crate::sources::cli::strip_ansi(stderr)
        .lines()
        .any(|l| l.trim().starts_with(LOCKED_SAID))
}

/// A row's hint with `LOCKED` in front when the state is locked.
pub fn noted_hint(hint: &str, locked: bool) -> String {
    match (locked, hint.is_empty()) {
        (false, _) => hint.to_string(),
        (true, true) => LOCKED.to_string(),
        (true, false) => format!("{LOCKED} · {hint}"),
    }
}

/// The sessions, whether Ply's saved state is locked, and whether it
/// splits beside a pane named by id.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Listed {
    pub sessions: Vec<Session>,
    pub locked: bool,
    /// The Ply listed takes `run --split --at` (3.3.0, `SPLIT_AT`).
    pub split_at: bool,
}

/// `ply ls --json`, and whether Ply's saved state is locked: its stderr
/// says so (`LOCKED_SAID`), or, from 3.0.0 (`version`), `ply store status
/// --json`'s `state` is not `open` (3.0.4's `ls --json` keeps stderr
/// quiet). Only `state` is read from it.
pub fn list_noted(
    ply: &dyn Runner,
    log: &str,
    version: Option<(u32, u32, u32)>,
) -> Result<Listed, String> {
    let (_, r) = ply.run(&["ls".into(), "--json".into()], TIMEOUT, None);
    let o = r.map_err(|f| {
        say!("{log}: ply ls --json: {f}");
        format!("ply ls: {f}")
    })?;
    let sessions = sessions(&o.text).inspect_err(|e| say!("{log}: {e}"))?;
    let mut locked = says_locked(&o.stderr);
    if !locked && version.is_some_and(|v| v >= STORE) {
        let (_, st) = ply.run(
            &["store".into(), "status".into(), "--json".into()],
            TIMEOUT,
            None,
        );
        locked = st
            .ok()
            .and_then(|o| serde_json::from_str::<serde_json::Value>(o.text.trim()).ok())
            .and_then(|v| v.get("state")?.as_str().map(|s| s != "open"))
            .unwrap_or(false);
    }
    if locked {
        say!("{log}: ply: saved state locked (ply store unlock)");
    }
    Ok(Listed {
        sessions,
        locked,
        split_at: version.is_some_and(|v| v >= SPLIT_AT),
    })
}

/// `ply ls --json` through `ply`.
pub fn list(ply: &dyn Runner, log: &str) -> Result<Vec<Session>, String> {
    let (_, r) = ply.run(&["ls".into(), "--json".into()], TIMEOUT, None);
    match r {
        Ok(o) => sessions(&o.text).inspect_err(|e| say!("{log}: {e}")),
        Err(f) => {
            say!("{log}: ply ls --json: {f}");
            Err(format!("ply ls: {f}"))
        }
    }
}

/// `close-pane`'s arguments: with `checked` (Ply 2.8.0, `CHECKS`) the
/// session and title it must have, else the bare id (2.7.0).
pub fn close_args(session: &str, pane: u64, title: &str, checked: bool) -> Vec<String> {
    let mut a = vec!["close-pane".to_string(), pane.to_string()];
    if checked {
        a.extend([
            "--session".into(),
            session.into(),
            "--title".into(),
            title.into(),
        ]);
    }
    a
}

/// Ply 2.8.0's refusal of a checked `close-pane` (without `Error: `):
/// `pane 7 is in session X, not S`, `pane 7 is named "X", not "T"`.
fn mismatch(said: &str) -> bool {
    said.starts_with("pane ")
        && said.contains(", not ")
        && (said.contains(" is in session ") || said.contains(" is named "))
}

/// `ply close-pane <pane>`, only after `ls` shows that pane, titled
/// `title`, in live session `session` (a pane Pluck started; never any
/// other); with `checked` (Ply 2.8.0) Ply checks the session and title
/// again as it closes. The footer line.
pub fn close(
    ply: &dyn Runner,
    log: &str,
    session: &str,
    pane: u64,
    title: &str,
    checked: bool,
) -> String {
    let state = match list(ply, log) {
        Ok(s) => pane_state(&s, session, pane, title),
        Err(e) => return e,
    };
    if state == PaneState::Gone {
        return format!("{title}: it has ended (its tab is gone)");
    }
    let t = Instant::now();
    let how = if checked { ", checked" } else { "" };
    let (code, r) = ply.run(&close_args(session, pane, title, checked), TIMEOUT, None);
    let ms = t.elapsed().as_millis();
    match r {
        Ok(_) => {
            say!("{log}: ply close-pane {pane} ({session}{how}) in {ms} ms: SIGHUP sent");
            match state {
                PaneState::Held { .. } => format!("{title}: its tab closed"),
                _ => format!("{title}: stopping… (SIGHUP sent through Ply)"),
            }
        }
        Err(f) => {
            let e = match f {
                Failure::Exit(e) => said(&e),
                f => f.to_string(),
            };
            say!(
                "{log}: ply close-pane {pane} ({session}{how}) exit {} in {ms} ms: {}",
                code.map_or("-".into(), |c| c.to_string()),
                log_line(&e)
            );
            if checked && mismatch(&e) {
                format!("{title}: that tab is no longer Pluck's launch; nothing closed")
            } else {
                format!("{title}: {e}")
            }
        }
    }
}

/// Unix seconds now.
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// What `ply --version` said, asked once per open of a source (a Ply
/// upgraded while the daemon runs is seen at the next open).
#[derive(Clone, Default)]
pub struct Probe(Arc<Mutex<ProbeState>>);

#[derive(Clone, Debug, Default)]
enum ProbeState {
    #[default]
    Unknown,
    Asking,
    /// None: no `ply`, or a version line it could not read.
    Known(Option<(u32, u32, u32)>, Instant),
}

impl Probe {
    fn lock(&self) -> std::sync::MutexGuard<'_, ProbeState> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Ask `ply --version` on a thread unless it is known or being asked.
    pub fn ask(&self, ply: Option<Arc<dyn Runner>>, log: &'static str, wake: &Waker) {
        {
            let mut st = self.lock();
            if !matches!(*st, ProbeState::Unknown) {
                return;
            }
            let Some(ply) = ply.clone() else {
                *st = ProbeState::Known(None, Instant::now());
                return;
            };
            *st = ProbeState::Asking;
            let me = self.clone();
            let wake = wake.clone();
            std::thread::spawn(move || {
                let v = ask_version(&*ply, log);
                *me.lock() = ProbeState::Known(v, Instant::now());
                wake();
            });
        }
    }

    /// Some(true): 2.7.0 or later; Some(false): older or none; None: not
    /// known yet.
    pub fn runs(&self) -> Option<bool> {
        match &*self.lock() {
            ProbeState::Known(v, _) => Some(v.is_some_and(|v| v >= RUNS)),
            _ => None,
        }
    }

    /// The version `ply --version` said: None while not known yet,
    /// Some(None) for no `ply` or no version line.
    pub fn version(&self) -> Option<Option<(u32, u32, u32)>> {
        match &*self.lock() {
            ProbeState::Known(v, _) => Some(*v),
            _ => None,
        }
    }

    /// Forget an answer older than `older` (asked again next time).
    pub fn age(&self, older: Duration) {
        let mut st = self.lock();
        if let ProbeState::Known(_, at) = &*st
            && at.elapsed() > older
        {
            *st = ProbeState::Unknown;
        }
    }
}

/// `ply --version`, logged.
pub fn ask_version(ply: &dyn Runner, log: &str) -> Option<(u32, u32, u32)> {
    let (_, r) = ply.run(&["--version".into()], TIMEOUT, None);
    let v = r.ok().and_then(|o| version(&o.text));
    match v {
        Some(v) => say!("{log}: ply {}.{}.{}", v.0, v.1, v.2),
        None => say!("{log}: ply --version: no version line"),
    }
    v
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::command::Output;
    use std::sync::atomic::AtomicBool;

    pub const LS: &str = include_str!("sources/testdata/ply-ls.json");
    pub const LS_SPAWNING: &str = include_str!("sources/testdata/ply-ls-spawning.txt");
    pub const RUN: &str = include_str!("sources/testdata/ply-run.json");
    pub const RUN_NO_SESSION: &str = include_str!("sources/testdata/ply-run-no-session.txt");
    /// Ply 3.2.0's `focus-pane --json` (its contract), and its refusals.
    pub const FOCUSED: &str = include_str!("sources/testdata/ply-3.2-focus-pane.json");
    pub const FOCUS_GONE: &str = "Error: no such pane: 1\n";

    /// Ply hands a pane PATH only: `UV_PROJECT_ENVIRONMENT` goes as
    /// `env K=V` in front (a value with spaces stays one argument), and
    /// nothing is added when there is nothing to pass.
    #[test]
    fn a_pane_gets_the_venv_variable_through_env() {
        let argv = vec!["issei".to_string(), "launch".into(), "shop".into()];
        assert_eq!(with_pane_env(argv.clone(), &[]), argv);
        let vars = [(
            "UV_PROJECT_ENVIRONMENT".to_string(),
            "/Users/me/my venvs/shop".to_string(),
        )];
        assert_eq!(
            with_pane_env(argv, &vars),
            [
                "env",
                "UV_PROJECT_ENVIRONMENT=/Users/me/my venvs/shop",
                "issei",
                "launch",
                "shop"
            ]
        );
    }
    pub const FOCUS_OTHER_SESSION: &str = "Error: pane 1 is in session work, not demo\n";
    pub const FOCUS_OTHER_TITLE: &str =
        "Error: pane 1 is named \"job\", not \"demo-shop · local · run\"\n";
    /// Ply 3.3.0's `ls --json` (its shape: a session with a window open
    /// whose tab 2 holds three of the project's panes, one Pluck's, one
    /// the user labelled; another with a window and none; one with none;
    /// Pluck's own; on disk), and `run --split --at`'s refusals, as its
    /// `check_split_target` and `run_in` word them.
    pub const LS_AT: &str = include_str!("sources/testdata/ply-3.3-ls.json");
    pub const AT_CHANGED: &str = "Error: run: pane 6 changed; try again\n";
    pub const AT_FLOATING: &str = "Error: run: pane 6 is floating; split a tiled pane\n";
    pub const AT_GONE: &str = "Error: run: no such pane: 6\n";
    pub const AT_OTHER_SESSION: &str = "Error: run: pane 6 is in session side, not work\n";
    pub const AT_OTHER_NAME: &str =
        "Error: run: pane 6 is named \"\", not \"demo · local · run\"\n";

    /// A fake `ply`: `--version` says `version`, `ls --json` prints `ls`,
    /// `run` answers `RUN` (or exits 1 with `run_err`), `close-pane`
    /// succeeds (or exits 1 with `close_err`); every call and its
    /// environment are recorded. `ls` (the plain listing, Ply before
    /// 2.7.0) prints `plain`.
    pub struct FakePly {
        pub version: &'static str,
        pub ls: String,
        pub plain: String,
        /// What `ls` (either form) prints on stderr.
        pub ls_stderr: String,
        /// `store status --json` (None: an unknown command, Ply before 3.0).
        pub store_status: Option<&'static str>,
        pub run_err: Option<&'static str>,
        /// What a `run --split` says on stderr (a refusal) instead of
        /// starting.
        pub split_err: Option<&'static str>,
        pub close_err: Option<&'static str>,
        /// What `focus-pane` says on stderr (a refusal) instead of going
        /// there.
        pub focus_err: Option<&'static str>,
        /// What each `run --split --at` says on stderr (a refusal), the
        /// first first, each once; then it starts. Below 3.3.0 `--at` is
        /// a usage error (exit 2), as it is to such a Ply.
        pub at_errs: Mutex<Vec<&'static str>>,
        /// What `ls --json` prints once a `run` has gone (None: `ls`
        /// throughout): a session Ply brought back from disk for it.
        pub ls_after_run: Mutex<Option<String>>,
        pub calls: Mutex<Vec<Vec<String>>>,
        pub envs: Mutex<Vec<Vec<(String, String)>>>,
    }

    impl FakePly {
        pub fn new(version: &'static str, ls: &str) -> FakePly {
            FakePly {
                version,
                ls: ls.into(),
                plain: String::new(),
                ls_stderr: String::new(),
                store_status: None,
                run_err: None,
                split_err: None,
                close_err: None,
                focus_err: None,
                at_errs: Mutex::new(Vec::new()),
                ls_after_run: Mutex::new(None),
                calls: Mutex::new(Vec::new()),
                envs: Mutex::new(Vec::new()),
            }
        }

        pub fn calls(&self) -> Vec<Vec<String>> {
            self.calls.lock().unwrap().clone()
        }
    }

    fn ok(text: &str) -> (Option<i32>, Result<Output, Failure>) {
        (
            Some(0),
            Ok(Output {
                text: text.into(),
                truncated: false,
                stderr: String::new(),
            }),
        )
    }

    impl Runner for FakePly {
        fn run(
            &self,
            args: &[String],
            _timeout: Duration,
            _cancel: Option<&AtomicBool>,
        ) -> (Option<i32>, Result<Output, Failure>) {
            self.calls.lock().unwrap().push(args.to_vec());
            match args.first().map(String::as_str) {
                Some("--version") => ok(self.version),
                Some("ls") => {
                    let ran = self.calls.lock().unwrap().iter().any(|c| c[0] == "run");
                    let after = self.ls_after_run.lock().unwrap().clone().filter(|_| ran);
                    let text = if args.get(1).is_some_and(|a| a == "--json") {
                        after.unwrap_or_else(|| self.ls.clone())
                    } else {
                        self.plain.clone()
                    };
                    (
                        Some(0),
                        Ok(Output {
                            text,
                            truncated: false,
                            stderr: self.ls_stderr.clone(),
                        }),
                    )
                }
                Some("store") if args.get(1).is_some_and(|a| a == "status") => {
                    match self.store_status {
                        Some(j) => ok(j),
                        None => (Some(1), Err(Failure::Exit("Error: unknown command".into()))),
                    }
                }
                Some("run") if args.iter().any(|a| a == "--at") => {
                    if !version(self.version).is_some_and(|v| v >= SPLIT_AT) {
                        return (
                            Some(2),
                            Err(Failure::Exit("error: unexpected argument '--at'".into())),
                        );
                    }
                    let mut errs = self.at_errs.lock().unwrap();
                    match self
                        .run_err
                        .or_else(|| (!errs.is_empty()).then(|| errs.remove(0)))
                    {
                        Some(e) => (Some(1), Err(Failure::Exit(e.into()))),
                        None => ok(RUN),
                    }
                }
                Some("run") => match (self.run_err, self.split_err) {
                    (Some(e), _) => (Some(1), Err(Failure::Exit(e.into()))),
                    (None, Some(e)) if args.iter().any(|a| a == "--split") => {
                        (Some(1), Err(Failure::Exit(e.into())))
                    }
                    _ => ok(RUN),
                },
                // As Ply 3.2.0: below it, an unknown command.
                Some("focus-pane") if version(self.version).is_some_and(|v| v >= FOCUS) => {
                    match self.focus_err {
                        Some(e) => (Some(1), Err(Failure::Exit(e.into()))),
                        None => ok(FOCUSED),
                    }
                }
                Some("close-pane") => match self.close_err {
                    Some(e) => (Some(1), Err(Failure::Exit(e.into()))),
                    None => ok(""),
                },
                _ => (Some(1), Err(Failure::Exit("Error: unknown command".into()))),
            }
        }

        fn run_env(
            &self,
            args: &[String],
            env: &[(String, String)],
            timeout: Duration,
        ) -> (Option<i32>, Result<Output, Failure>) {
            self.envs.lock().unwrap().push(env.to_vec());
            self.run(args, timeout, None)
        }
    }

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    /// A scratch plyd's environment, for a live test: `XDG_RUNTIME_DIR`,
    /// `PLY_STATE_DIR` and `HOME` all under `root`, itself under the temp
    /// dir, so neither the socket (`$XDG_RUNTIME_DIR/ply/sock`) nor Ply's
    /// fallbacks (`$HOME/.ply/run/sock`, and since klugutils
    /// `$HOME/.klugutils/data/ply/run/sock`, as `klug_paths` finds them;
    /// `KLUG_HOME` is removed from the stop's environment) can be the
    /// user's daemon's. Made
    /// before the test's first `ply` call (which may start the daemon);
    /// dropped, even when the test fails, it runs `ply daemon stop
    /// --force` under exactly that environment, once it has checked the
    /// socket is under `root` (it refuses, and runs nothing, otherwise).
    /// Never a signal: `daemon stop` saves as SIGTERM does and returns
    /// once the socket is gone, and says `plyd isn't running` (exit 0)
    /// when there is none.
    pub struct ScratchPly {
        pub ply: PathBuf,
        pub root: PathBuf,
        pub runtime: PathBuf,
        pub state: PathBuf,
        pub home: PathBuf,
    }

    impl ScratchPly {
        /// From this process's environment (the test runs under the
        /// scratch env, as the panes inherit the daemon's): refused
        /// (panics, before any `ply` runs) unless all three are under
        /// `root` and `root` is a scratch dir.
        pub fn from_env(ply: PathBuf, root: &Path) -> ScratchPly {
            let var = |k: &str| PathBuf::from(std::env::var_os(k).unwrap_or_default());
            let g = ScratchPly {
                ply,
                root: root.to_path_buf(),
                runtime: var("XDG_RUNTIME_DIR"),
                state: var("PLY_STATE_DIR"),
                home: var("HOME"),
            };
            if let Err(e) = g.check() {
                panic!("{e}");
            }
            g
        }

        /// The socket `ply daemon stop` will stop under this env
        /// (`klug_paths::socket_path`: `$XDG_RUNTIME_DIR/ply/sock`).
        pub fn socket(&self) -> PathBuf {
            let env = klug_paths::MapEnv::new()
                .with_var("HOME", &self.home)
                .with_var("XDG_RUNTIME_DIR", &self.runtime);
            klug_paths::socket_path_in(&env, klug_paths::Product::Ply)
                .unwrap_or_else(|| self.runtime.join("ply").join("sock"))
        }

        /// Ply's fallback sockets, were `XDG_RUNTIME_DIR` ever not set:
        /// the old folder's and the migrated one's (`KLUG_HOME` unset).
        fn fallbacks(&self) -> [PathBuf; 2] {
            use klug_paths::Product::Ply;
            let env = klug_paths::MapEnv::new().with_var("HOME", &self.home);
            [
                klug_paths::legacy_run_dir_in(&env, Ply)
                    .unwrap_or_default()
                    .join("sock"),
                klug_paths::new_dir_in(&env, Ply)
                    .unwrap_or_default()
                    .join("run")
                    .join("sock"),
            ]
        }

        /// `root` is under the temp dir (and is not it); each var and both
        /// sockets are under `root`. Paths are compared realpath'd (the
        /// temp dir is `/var/…`, which is `/private/var/…`).
        pub fn check(&self) -> Result<(), String> {
            // A path's nearest existing ancestor, realpath'd, then the rest.
            fn resolved(p: &Path) -> PathBuf {
                let mut head = p.to_path_buf();
                let mut tail = Vec::new();
                while !head.exists() {
                    match (head.file_name().map(|n| n.to_os_string()), head.parent()) {
                        (Some(n), Some(up)) => {
                            tail.push(n);
                            head = up.to_path_buf();
                        }
                        _ => break,
                    }
                }
                let mut out = real(&head);
                out.extend(tail.iter().rev());
                out
            }
            let under = |p: &Path, dir: &Path| {
                p.is_absolute()
                    && !p.components().any(|c| c == std::path::Component::ParentDir)
                    && resolved(p).starts_with(resolved(dir))
                    && resolved(p) != resolved(dir)
            };
            if !under(&self.root, &std::env::temp_dir()) {
                return Err(format!(
                    "refused: {} is not a scratch dir under the temp dir",
                    self.root.display()
                ));
            }
            let [fallback, migrated] = self.fallbacks();
            for (what, p) in [
                ("XDG_RUNTIME_DIR", &self.runtime),
                ("PLY_STATE_DIR", &self.state),
                ("HOME", &self.home),
                ("the socket", &self.socket()),
                ("the fallback socket", &fallback),
                ("the migrated fallback socket", &migrated),
            ] {
                if !under(p, &self.root) {
                    return Err(format!(
                        "refused: {what} ({}) is not under {}",
                        p.display(),
                        self.root.display()
                    ));
                }
            }
            Ok(())
        }

        /// `ply daemon stop --force` under exactly this env; what it said.
        pub fn stop(&self) -> Result<String, String> {
            self.check()?;
            let out = std::process::Command::new(&self.ply)
                .args(["daemon", "stop", "--force"])
                .env("XDG_RUNTIME_DIR", &self.runtime)
                .env("PLY_STATE_DIR", &self.state)
                .env("HOME", &self.home)
                .env_remove("KLUG_HOME")
                .stdin(std::process::Stdio::null())
                .output()
                .map_err(|e| format!("ply daemon stop: {e}"))?;
            let said = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            )
            .trim()
            .to_string();
            if out.status.success() {
                Ok(said)
            } else {
                Err(format!(
                    "ply daemon stop --force: {:?}: {said}",
                    out.status.code()
                ))
            }
        }
    }

    impl Drop for ScratchPly {
        fn drop(&mut self) {
            // Never a second panic while one unwinds: say it instead.
            match self.stop() {
                Ok(said) => eprintln!(
                    "scratch plyd ({}): {}",
                    self.socket().display(),
                    if said.is_empty() { "stopped" } else { &said }
                ),
                Err(e) => eprintln!("scratch plyd NOT stopped: {e}"),
            }
        }
    }

    /// The guard refuses anything outside its scratch dir, and stops
    /// with `daemon stop --force` under exactly the scratch env (a fake
    /// `ply` records what it got; no daemon is involved).
    #[cfg(unix)]
    #[test]
    fn the_scratch_guard_stops_only_a_daemon_under_its_scratch_dir() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("pluck-test-guard-{}", std::process::id()));
        std::fs::create_dir_all(root.join("home")).unwrap();
        let log = root.join("log");
        let ply = root.join("ply");
        std::fs::write(
            &ply,
            format!(
                "#!/bin/sh\necho \"$* | $XDG_RUNTIME_DIR | $PLY_STATE_DIR | $HOME\" >> '{}'\n\
                 echo \"plyd isn't running ($XDG_RUNTIME_DIR/ply/sock)\"\n",
                log.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&ply, std::fs::Permissions::from_mode(0o755)).unwrap();
        let guard = |runtime: PathBuf, home: PathBuf, root: &Path| ScratchPly {
            ply: ply.clone(),
            root: root.to_path_buf(),
            runtime,
            state: root.join("state"),
            home,
        };
        let g = guard(root.join("run"), root.join("home"), &root);
        assert_eq!(g.socket(), root.join("run/ply/sock"));
        assert_eq!(
            g.fallbacks(),
            [
                root.join("home/.ply/run/sock"),
                root.join("home/.klugutils/data/ply/run/sock")
            ]
        );
        assert!(g.stop().unwrap().starts_with("plyd isn't running"));
        drop(g);
        let r = root.display();
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            format!(
                "daemon stop --force | {r}/run | {r}/state | {r}/home\n\
                 daemon stop --force | {r}/run | {r}/state | {r}/home\n"
            ),
            "once by hand, once on drop, under exactly the scratch env"
        );
        // Refused, and nothing run: a runtime dir or a HOME outside the
        // scratch dir, a scratch dir that is the temp dir itself or is
        // not under it, or one climbed out of with `..`.
        let real_home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
        for (g, why) in [
            (
                guard("/tmp/elsewhere".into(), root.join("home"), &root),
                "XDG_RUNTIME_DIR",
            ),
            (guard(root.join("run"), real_home.clone(), &root), "HOME"),
            (
                guard(root.join("run"), root.join("home"), &std::env::temp_dir()),
                "scratch",
            ),
            (
                guard(real_home.join("r"), real_home.join("h"), &real_home),
                "scratch",
            ),
            (
                guard(root.join("../../x"), root.join("home"), &root),
                "XDG_RUNTIME_DIR",
            ),
        ] {
            let e = g.stop().unwrap_err();
            assert!(e.starts_with("refused") && e.contains(why), "{e}");
            drop(g); // refused again on drop: nothing runs
        }
        assert_eq!(std::fs::read_to_string(&log).unwrap().lines().count(), 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn versions_and_the_listing_past_a_daemons_start_up_line() {
        assert_eq!(version("ply 2.7.0\n"), Some((2, 7, 0)));
        assert_eq!(version("ply 2.10.1-dev"), Some((2, 10, 1)));
        assert_eq!(version("nonsense"), None);
        let all = sessions(LS).unwrap();
        assert_eq!(
            all.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
            ["demo", "notes", "work", "old"]
        );
        assert!(!all[3].live, "on disk");
        assert_eq!(all[0].tabs[1].panes[0].name, "demo · local · run");
        // What a `ply` that spawned its daemon printed, as measured.
        let spawned = sessions(LS_SPAWNING).unwrap();
        assert_eq!(spawned[0].name, "proj");
        assert!(!spawned[0].live);
        assert_eq!(
            started(RUN).unwrap(),
            Started {
                pane: 1,
                session: "demo".into(),
                tab: 1
            }
        );
        assert!(sessions("Error: no daemon").is_err());
    }

    #[test]
    fn the_picker_lists_the_open_windows_then_the_projects_sessions_then_the_live_then_on_disk_then_new_and_here()
     {
        let all = sessions(LS).unwrap();
        let home = Path::new("/Users/me");
        let now = 1762365600 + 300;
        let c = choices(
            &all,
            Some(Path::new("/Users/me/src/demo")),
            "demo",
            true,
            Some(home),
            now,
        );
        let texts: Vec<&str> = c.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                // A window open: most recently used first, each twice.
                "work · new pane here",
                "work · new tab",
                "demo · new pane here",
                "demo · new tab",
                "notes",
                "old",
                "New terminal session demo-2 in ~/src/demo",
                "Here in Pluck",
            ]
        );
        assert_eq!(c[0].place, Place::Split("work".into()));
        assert_eq!(c[1].place, Place::Tab("work".into()));
        assert!(c[..4].iter().all(|c| c.window_open));
        assert!(c[4..].iter().all(|c| !c.window_open));
        // `demo-other` is not inside `demo`; demo's idle shell names it.
        assert_eq!(
            c[0].hint,
            "beside its focused pane, in the window open · used 5 m ago"
        );
        assert_eq!(
            c[2].hint,
            "beside its focused pane, in the window open · in the project (tab 1, ~/src/demo)"
        );
        assert_eq!(
            c[3].hint,
            "a new tab, in the window open · in the project (tab 1, ~/src/demo)"
        );
        // Every choice that will open a window says so; none that will not.
        assert_eq!(c[4].hint, "a new tab · opens a new window · used 1 h ago");
        assert!(c[5].hint.starts_with("on disk") && c[5].hint.ends_with(OPENS_WINDOW));
        assert_eq!(c[6].hint, "or type a name · opens a new window");
        assert!(c[..4].iter().all(|c| !c.hint.contains(OPENS_WINDOW)));
        assert!(!c[7].hint.contains(OPENS_WINDOW));
        assert_eq!(c[6].place, Place::New("demo-2".into()), "made unique");
        assert_eq!(c[7].place, Place::Here);
        // A project session with no window: after the open windows, before
        // the other live sessions, and it opens one.
        let mut shut = all.clone();
        shut[0].windows_open = 0;
        let c = choices(
            &shut,
            Some(Path::new("/Users/me/src/demo")),
            "demo",
            false,
            Some(home),
            now,
        );
        let texts: Vec<&str> = c.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(
            texts[..4],
            [
                "work · new pane here",
                "work · new tab",
                // Its idle shell names it, not the run in tab 2.
                "demo · tab 1 · ~/src/demo · idle",
                "notes",
            ]
        );
        assert_eq!(
            c[2].hint,
            "in the project: a new tab there · opens a new window"
        );
        // No project (Open Kludge): no project group, no Here.
        let c = choices(&all, None, "kludge", false, Some(home), now);
        assert_eq!(c[0].text, "work · new pane here");
        assert_eq!(c[2].hint, "beside its focused pane, in the window open");
        assert_eq!(c.last().unwrap().text, "New terminal session kludge in ~");
        assert!(c.iter().all(|c| c.place != Place::Here));
        // Pluck's own sessions are never offered.
        let mut mine = all.clone();
        mine[1].name = "pluck-searxng".into();
        let c = choices(&mine, None, "x", false, None, now);
        assert!(c.iter().all(|c| !c.text.contains("pluck-")));
    }

    #[test]
    fn a_remembered_place_is_highlighted_and_a_typed_name_offered() {
        let all = sessions(LS).unwrap();
        let c = choices(
            &all,
            Some(Path::new("/Users/me/src/demo")),
            "demo",
            true,
            None,
            0,
        );
        // Nothing kept: the first open window's new pane.
        assert_eq!(preselect(&c, None), 0);
        assert_eq!(c[0].place, Place::Split("work".into()));
        // Kept and its window still open: it wins, a new pane or a tab
        // (a 3.16 `ply:` key reads as the tab it always was).
        assert_eq!(preselect(&c, Some("ply-pane:demo")), 2);
        assert_eq!(preselect(&c, Some("ply:demo")), 3);
        assert_eq!(preselect(&c, Some("ply:work")), 1);
        assert_eq!(preselect(&c, Some("here")), 7);
        // Kept but with no window open (or gone): the open-window default,
        // never a new session.
        assert_eq!(preselect(&c, Some("ply:notes")), 0);
        assert_eq!(preselect(&c, Some("ply:old")), 0);
        assert_eq!(preselect(&c, Some("ply:deleted")), 0);
        assert_eq!(preselect(&c, Some("ply-pane:deleted")), 0);
        // No window open anywhere: as before, the one kept or a new one.
        let mut shut = all.clone();
        for s in &mut shut {
            s.windows_open = 0;
        }
        let d = choices(
            &shut,
            Some(Path::new("/Users/me/src/demo")),
            "demo",
            true,
            None,
            0,
        );
        assert!(d.iter().all(|c| !matches!(c.place, Place::Split(_))));
        let at = |k: &str| d.iter().position(|c| c.place.key() == k).unwrap();
        assert_eq!(preselect(&d, Some("ply:notes")), at("ply:notes"));
        assert!(matches!(
            d[preselect(&d, Some("ply:deleted"))].place,
            Place::New(_)
        ));
        assert_eq!(preselect(&d, None), 0);
        // The keys round-trip, each its own.
        assert_eq!(Place::New("x".into()).key(), "ply:x");
        assert_eq!(Place::Tab("x".into()).key(), "ply:x");
        assert_eq!(Place::Split("x".into()).key(), "ply-pane:x");
        assert_eq!(Place::Here.key(), "here");
        let t = typed_choice("my proj!", &all, "~/src/demo").unwrap();
        assert_eq!(t.place, Place::New("my-proj".into()));
        assert!(t.hint.ends_with(OPENS_WINDOW));
        let w = typed_choice("work", &all, "~").unwrap();
        assert_eq!(w.place, Place::Tab("work".into()));
        assert!(w.window_open && !w.hint.contains(OPENS_WINDOW));
        assert!(
            typed_choice("notes", &all, "~")
                .unwrap()
                .hint
                .ends_with(OPENS_WINDOW)
        );
        assert!(typed_choice(" !! ", &all, "~").is_none());
        assert_eq!(unique_name("a b", &[]), "a-b");
        assert_eq!(unique_name("", &[]), "run");
    }

    #[test]
    fn run_arguments_take_a_new_pane_beside_the_focused_one_or_a_new_tab() {
        let argv = s(&[
            "/u/bin/issei",
            "launch",
            "demo",
            "--env",
            "local",
            "--mode",
            "run",
        ]);
        let job = |place: Place, keep: bool| Job {
            place,
            cwd: "/src/demo".into(),
            title: "demo · local · run".into(),
            keep,
            argv: argv.clone(),
            path: None,
        };
        let a = run_args(&job(Place::Tab("demo".into()), true)).unwrap();
        let tail = a.iter().position(|x| x == "--").unwrap();
        assert_eq!(&a[..3], ["run", "demo", "--tab"]);
        assert!(!a.contains(&"--new".to_string()));
        assert!(a.contains(&"--keep".to_string()) && a.contains(&"--json".to_string()));
        assert_eq!(a[tail + 1..], argv);
        let a = run_args(&job(Place::New("demo-2".into()), false)).unwrap();
        assert_eq!(&a[..4], ["run", "demo-2", "--tab", "--new"]);
        assert!(!a.contains(&"--keep".to_string()));
        assert!(run_args(&job(Place::Here, false)).is_none());
        // A new pane: the session's focused pane split right, no --tab.
        let a = run_args(&job(Place::Split("work".into()), true)).unwrap();
        let tail = a.iter().position(|x| x == "--").unwrap();
        assert_eq!(&a[..4], ["run", "work", "--split", "right"]);
        assert!(!a.contains(&"--tab".to_string()) && !a.contains(&"--new".to_string()));
        assert!(a.contains(&"--keep".to_string()) && a.contains(&"--json".to_string()));
        assert_eq!(a[tail + 1..], argv);
    }

    #[test]
    fn focus_pane_names_the_session_and_title_and_says_why_it_refused() {
        let a = focus_args("demo", 1, "demo-shop · local · run");
        assert_eq!(
            a[..6],
            [
                "focus-pane",
                "1",
                "--session",
                "demo",
                "--title",
                "demo-shop · local · run"
            ]
        );
        assert_eq!(a.last().map(String::as_str), Some("--json"));
        let ply = FakePly::new("ply 3.2.0\n", LS);
        assert_eq!(
            focus(&ply, "test", "demo", 1, "demo-shop · local · run").unwrap(),
            Started {
                session: "demo".into(),
                pane: 1,
                tab: 1
            }
        );
        assert_eq!(ply.calls(), [a]);
        for (err, said, gone) in [
            (FOCUS_GONE, "no such pane: 1", true),
            (
                FOCUS_OTHER_SESSION,
                "pane 1 is in session work, not demo",
                false,
            ),
            (
                FOCUS_OTHER_TITLE,
                "pane 1 is named \"job\", not \"demo-shop · local · run\"",
                false,
            ),
        ] {
            let mut f = FakePly::new("ply 3.2.0\n", LS);
            f.focus_err = Some(err);
            assert_eq!(
                focus(&f, "test", "demo", 1, "demo-shop · local · run"),
                Err(FocusRefused {
                    said: said.into(),
                    gone
                })
            );
        }
        assert!(version("ply 3.1.9").is_some_and(|v| v < FOCUS));
        assert!(version("ply 3.2.0").is_some_and(|v| v >= FOCUS));
    }

    #[test]
    fn a_refused_new_pane_goes_to_a_new_tab_of_the_same_session_once() {
        let job = Job {
            place: Place::Split("work".into()),
            cwd: "/src/demo".into(),
            title: "demo · local · run".into(),
            keep: false,
            argv: s(&["/u/bin/issei", "launch", "demo"]),
            path: None,
        };
        let ply = FakePly::new("ply 3.0.4\n", LS);
        assert_eq!(start(&ply, "test", &job).unwrap().pane, 1);
        assert_eq!(ply.calls().len(), 1, "split as asked");
        assert_eq!(&ply.calls()[0][..4], ["run", "work", "--split", "right"]);
        // A floating focused pane: Ply says no to the split.
        let mut floating = FakePly::new("ply 3.0.4\n", LS);
        floating.split_err = Some("Error: split failed: the focused pane is floating\n");
        assert_eq!(start(&floating, "test", &job).unwrap().pane, 1);
        let calls = floating.calls();
        assert_eq!(calls.len(), 2);
        assert_eq!(&calls[0][..3], ["run", "work", "--split"]);
        assert_eq!(&calls[1][..3], ["run", "work", "--tab"]);
        assert!(!calls[1].contains(&"--new".to_string()), "the same session");
        // Refused both ways: what Ply said the second time, no third try.
        let mut neither = FakePly::new("ply 3.0.4\n", LS);
        neither.run_err = Some(RUN_NO_SESSION);
        let e = start(&neither, "test", &job).unwrap_err();
        assert!(e.contains("no such session"), "{e}");
        assert_eq!(neither.calls().len(), 2);
        // A tab that is refused is not tried again.
        let mut tab = FakePly::new("ply 3.0.4\n", LS);
        tab.run_err = Some(RUN_NO_SESSION);
        let t = Job {
            place: Place::Tab("work".into()),
            ..job.clone()
        };
        assert!(start(&tab, "test", &t).is_err());
        assert_eq!(tab.calls().len(), 1);
    }

    #[test]
    fn a_pane_is_matched_only_live_by_id_and_title() {
        let all = sessions(LS).unwrap();
        assert_eq!(
            pane_state(&all, "demo", 1, "demo · local · run"),
            PaneState::Running { tab: 1 }
        );
        assert_eq!(
            pane_state(&all, "demo", 2, "quick"),
            PaneState::Held { tab: 2 }
        );
        assert_eq!(
            pane_state(&all, "demo", 1, "another title"),
            PaneState::Gone
        );
        assert_eq!(
            pane_state(&all, "demo", 9, "demo · local · run"),
            PaneState::Gone
        );
        // On disk: its ids are remapped, never matched.
        assert_eq!(pane_state(&all, "old", 0, ""), PaneState::Gone);
        // The label is `name` (what `ply run --title` set), never the
        // terminal's own `title`.
        let titled = LS.replace(
            r#""name":"demo · local · run","process":"bash","title":"""#,
            r#""name":"","process":"bash","title":"demo · local · run""#,
        );
        assert_ne!(titled, LS);
        assert_eq!(
            pane_state(&sessions(&titled).unwrap(), "demo", 1, "demo · local · run"),
            PaneState::Gone
        );
    }

    #[test]
    fn start_passes_the_path_and_close_only_touches_a_pane_it_finds() {
        let ply = FakePly::new("ply 2.7.0\n", LS);
        let argv = s(&["/u/bin/issei", "launch", "demo"]);
        let mut job = Job {
            place: Place::Tab("demo".into()),
            cwd: "/src/demo".into(),
            title: "demo · local · run".into(),
            keep: true,
            argv,
            path: Some("/a/bin:/usr/bin".into()),
        };
        let got = start(&ply, "test", &job).unwrap();
        assert_eq!(got.pane, 1);
        assert_eq!(
            ply.envs.lock().unwrap()[0],
            [("PATH".to_string(), "/a/bin:/usr/bin".to_string())]
        );
        let msg = close(&ply, "test", "demo", 1, "demo · local · run", false);
        assert!(msg.contains("SIGHUP"), "{msg}");
        assert_eq!(ply.calls().last().unwrap(), &s(&["close-pane", "1"]));
        // Not ours (another title), or gone: nothing is closed.
        let n = ply.calls().len();
        let msg = close(&ply, "test", "demo", 1, "someone else's", true);
        assert!(msg.contains("ended"), "{msg}");
        assert_eq!(
            close(&ply, "test", "demo", 77, "x", true),
            "x: it has ended (its tab is gone)"
        );
        assert!(ply.calls()[n..].iter().all(|c| c[0] == "ls"), "only listed");
        let mut bad = FakePly::new("ply 2.7.0\n", LS);
        bad.run_err = Some(RUN_NO_SESSION);
        job.path = None;
        let e = start(&bad, "test", &job).unwrap_err();
        assert_eq!(e, "run: no such session: demo");
    }

    /// Ply 2.8.0: `close-pane` names the session and the title (`ls
    /// --json`'s `name`), and its refusal reads as nothing closed.
    #[test]
    fn a_checked_close_names_the_session_and_title_and_says_a_mismatch_plainly() {
        assert_eq!(
            close_args("demo", 7, "demo · local · run", true),
            s(&[
                "close-pane",
                "7",
                "--session",
                "demo",
                "--title",
                "demo · local · run"
            ])
        );
        assert_eq!(close_args("demo", 7, "t", false), s(&["close-pane", "7"]));
        assert!(version("ply 2.8.0\n").is_some_and(|v| v >= CHECKS));
        assert!(version("ply 2.7.0\n").is_some_and(|v| v < CHECKS && v >= RUNS));
        let ply = FakePly::new("ply 2.8.0\n", LS);
        let msg = close(&ply, "test", "demo", 1, "demo · local · run", true);
        assert!(msg.contains("SIGHUP"), "{msg}");
        assert_eq!(
            ply.calls().last().unwrap(),
            &close_args("demo", 1, "demo · local · run", true)
        );
        // As measured on 2.8.0 (exit 1, nothing closed).
        for refusal in [
            "Error: pane 1 is in session demo-2, not demo",
            "Error: pane 1 is named \"demo · local · debug\", not \"demo · local · run\"",
        ] {
            let mut moved = FakePly::new("ply 2.8.0\n", LS);
            moved.close_err = Some(refusal);
            assert_eq!(
                close(&moved, "test", "demo", 1, "demo · local · run", true),
                "demo · local · run: that tab is no longer Pluck's launch; nothing closed"
            );
        }
        // Any other failure is said as Ply said it.
        let mut gone = FakePly::new("ply 2.8.0\n", LS);
        gone.close_err = Some("Error: no such pane: 1");
        assert_eq!(
            close(&gone, "test", "demo", 1, "demo · local · run", true),
            "demo · local · run: no such pane: 1"
        );
        assert!(!mismatch("no such pane: 1"));
    }

    /// 3.17.1: a locked Ply (3.0.x, persistence off until `ply store
    /// unlock`) still lists its sessions, and Pluck says it is locked:
    /// from `ls`'s stderr line, or 3.0.0+'s `store status --json` state.
    #[test]
    fn a_locked_ply_lists_its_sessions_and_says_so() {
        let said = include_str!("sources/testdata/ply-3.0-ls-locked-stderr.txt");
        assert!(says_locked(said));
        assert!(says_locked(&format!("\u{1b}[33m{}\u{1b}[0m", said.trim())));
        assert!(!says_locked("") && !says_locked("spawning daemon"));
        let open = include_str!("sources/testdata/ply-3.0-store-status.json");
        let locked = include_str!("sources/testdata/ply-3.0-store-status-locked.json");
        let want = sessions(LS).unwrap();
        // stderr says it (any version): no store status asked.
        let mut p = FakePly::new("ply 3.0.4", LS);
        p.ls_stderr = said.into();
        let l = list_noted(&p, "test", Some((3, 0, 4))).unwrap();
        assert_eq!((l.sessions.clone(), l.locked), (want.clone(), true));
        assert!(!p.calls().iter().any(|c| c[0] == "store"));
        // Quiet stderr, 3.0.0+: its state.
        for (status, is_locked) in [(open, false), (locked, true)] {
            let mut p = FakePly::new("ply 3.0.2", LS);
            p.store_status = Some(status);
            let l = list_noted(&p, "test", Some((3, 0, 2))).unwrap();
            assert_eq!((l.sessions, l.locked), (want.clone(), is_locked));
            assert!(p.calls().contains(&s(&["store", "status", "--json"])));
            // Read-only: never unlock, seal, recover or import.
            assert!(
                p.calls()
                    .iter()
                    .all(|c| c[0] != "store" || c[1] == "status")
            );
        }
        // Below 3.0.0: never asked.
        let p = FakePly::new("ply 2.8.0", LS);
        assert!(!list_noted(&p, "test", Some((2, 8, 0))).unwrap().locked);
        assert!(!p.calls().iter().any(|c| c[0] == "store"));
        assert_eq!(
            noted_hint("new tab · ~/src", true),
            "Ply's saved state is locked: run `ply store unlock` · new tab · ~/src"
        );
        assert_eq!(noted_hint("new tab", false), "new tab");
        assert_eq!(noted_hint("", true), LOCKED);
    }

    /// Ply 3.3.0 (3.18.0): a new pane beside each of the project's live
    /// panes first, the windows open first, `--at-title` only for a pane
    /// Pluck named; then each open window's new pane, then its new tab,
    /// then as in 3.17.4. Below 3.3.0, exactly 3.17.4's rows.
    #[test]
    fn with_ply_3_3_the_picker_offers_a_new_pane_beside_each_of_the_projects_panes_first() {
        let all = sessions(LS_AT).unwrap();
        let home = Path::new("/Users/me");
        let root = Path::new("/Users/me/src/demo");
        let now = 1762365600 + 300;
        let c = choices_for(true, &all, Some(root), "demo", true, Some(home), now);
        let texts: Vec<&str> = c.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "new pane next to work · tab 2 · ~/src/demo · cargo",
                "new pane next to work · tab 2 · ~/src/demo/api · bash",
                "new pane next to work · tab 2 · ~/src/demo · idle",
                // No window: after the windows open, and it opens one.
                "new pane next to notes · tab 1 · ~/src/demo/docs · idle",
                "work · new pane here",
                "side · new pane here",
                "work · new tab",
                "side · new tab",
                "notes · tab 1 · ~/src/demo/docs · idle",
                "old",
                "New terminal session demo in ~/src/demo",
                "Here in Pluck",
            ]
        );
        let at = |session: &str, pane, t: Option<&str>| Place::SplitAt {
            session: session.into(),
            pane,
            at_title: t.map(String::from),
        };
        // `build` is the user's label, `demo · local · run` Pluck's.
        assert_eq!(c[0].place, at("work", 5, None));
        assert_eq!(c[1].place, at("work", 6, Some("demo · local · run")));
        assert_eq!(c[2].place, at("work", 7, None));
        assert_eq!(c[3].place, at("notes", 3, None));
        assert_eq!(
            c[0].hint,
            "beside that pane, in the window open · \"build\""
        );
        assert_eq!(c[2].hint, "beside that pane, in the window open");
        assert_eq!(c[3].hint, "beside that pane · opens a new window");
        assert!(c[..3].iter().all(|c| c.window_open) && !c[3].window_open);
        assert_eq!(
            c[4].hint,
            "beside its focused pane, in the window open · in the project (tab 2, ~/src/demo) · used 5 m ago"
        );
        assert_eq!(c[4].place, Place::Split("work".into()));
        assert_eq!(c[6].place, Place::Tab("work".into()));
        // Pluck's own session and the one on disk give no pane rows.
        assert!(c.iter().all(|c| !c.text.contains("pluck-")));
        assert_eq!(
            c.iter()
                .filter(|c| matches!(c.place, Place::SplitAt { .. }))
                .count(),
            4
        );
        // A floating pane is left out once `ls` says so (Ply 3.3.0 does
        // not: pane 7 above may be one, and Ply refuses it then).
        let floating = LS_AT.replace(
            r#""id":7,"idle":true"#,
            r#""floating":true,"id":7,"idle":true"#,
        );
        assert_ne!(floating, LS_AT);
        let f = choices_for(
            true,
            &sessions(&floating).unwrap(),
            Some(root),
            "demo",
            true,
            Some(home),
            now,
        );
        assert!(f.iter().all(|c| c.place != at("work", 7, None)));
        assert_eq!(f.len(), c.len() - 1);
        // No project (Open Kludge): no pane rows.
        let k = choices_for(true, &all, None, "kludge", false, Some(home), now);
        assert_eq!(k[0].text, "work · new pane here");
        assert_eq!(k[1].text, "side · new pane here");
        // Below 3.3.0: 3.17.4's rows, pairs and all, and no `--at`.
        let old = choices_for(false, &all, Some(root), "demo", true, Some(home), now);
        assert_eq!(
            old,
            choices(&all, Some(root), "demo", true, Some(home), now)
        );
        assert_eq!(
            old.iter().map(|c| c.text.as_str()).collect::<Vec<_>>(),
            [
                "work · new pane here",
                "work · new tab",
                "side · new pane here",
                "side · new tab",
                "notes · tab 1 · ~/src/demo/docs · idle",
                "old",
                "New terminal session demo in ~/src/demo",
                "Here in Pluck",
            ]
        );
        assert!(
            old.iter()
                .all(|c| !matches!(c.place, Place::SplitAt { .. }))
        );
        assert!(
            sessions(LS)
                .unwrap()
                .iter()
                .flat_map(|s| s.tabs.iter().flat_map(|t| &t.panes))
                .all(|p| !p.floating),
            "no `floating`: none is"
        );
    }

    /// 3.18.0: the default is the first pane of the project in a window
    /// open; a new pane kept is its session (pane ids change), so that
    /// session's first pane of the project.
    #[test]
    fn with_ply_3_3_the_projects_pane_is_highlighted_and_its_session_remembered() {
        let all = sessions(LS_AT).unwrap();
        let root = Some(Path::new("/Users/me/src/demo"));
        let c = choices_for(true, &all, root, "demo", true, None, 0);
        assert_eq!(preselect(&c, None), 0);
        assert_eq!(
            c[1].place.key(),
            "ply-at:work",
            "a session, never a pane id"
        );
        assert_eq!(preselect(&c, Some("ply-at:work")), 0);
        // 3.17.4's new pane kept: that session's pane of the project.
        assert_eq!(preselect(&c, Some("ply-pane:work")), 0);
        // A session with no pane of the project: its new pane here.
        assert_eq!(c[5].text, "side · new pane here");
        assert_eq!(preselect(&c, Some("ply-pane:side")), 5);
        assert_eq!(preselect(&c, Some("ply-at:side")), 5);
        // A new tab kept is a new tab; Here is Here.
        assert_eq!(preselect(&c, Some("ply:work")), 6);
        assert_eq!(preselect(&c, Some("here")), 11);
        // Kept, with no window open: the window open's pane, not a
        // second window.
        assert_eq!(preselect(&c, Some("ply-at:notes")), 0);
        assert_eq!(preselect(&c, Some("ply-at:deleted")), 0);
        let mut opened = all.clone();
        opened
            .iter_mut()
            .find(|s| s.name == "notes")
            .unwrap()
            .windows_open = 1;
        let o = choices_for(true, &opened, root, "demo", true, None, 0);
        assert_eq!(o[3].place.key(), "ply-at:notes");
        assert_eq!(preselect(&o, Some("ply-at:notes")), 3);
        // No window open anywhere: the one kept, else the first pane of
        // the project before a new session.
        let mut shut = all.clone();
        for s in &mut shut {
            s.windows_open = 0;
        }
        let d = choices_for(true, &shut, root, "demo", true, None, 0);
        assert!(d.iter().all(|c| !c.window_open));
        assert!(matches!(d[0].place, Place::SplitAt { .. }));
        assert_eq!(preselect(&d, None), 0);
        assert_eq!(preselect(&d, Some("ply:deleted")), 0);
        let at = d.iter().position(|c| c.place.key() == "ply:old").unwrap();
        assert_eq!(preselect(&d, Some("ply:old")), at);
        assert_eq!(preselect(&d, Some("ply-at:notes")), 3);
    }

    #[test]
    fn a_new_pane_beside_a_pane_names_it_and_its_title_only_when_pluck_gave_it() {
        let job = |at_title: Option<&str>| Job {
            place: Place::SplitAt {
                session: "work".into(),
                pane: 6,
                at_title: at_title.map(String::from),
            },
            cwd: "/src/demo".into(),
            title: "demo · local · run".into(),
            keep: true,
            argv: s(&["/u/bin/issei", "launch", "demo"]),
            path: None,
        };
        let a = run_args(&job(Some("demo · local · run"))).unwrap();
        assert_eq!(
            a[..8],
            [
                "run",
                "work",
                "--split",
                "right",
                "--at",
                "6",
                "--at-title",
                "demo · local · run"
            ]
        );
        assert!(!a.contains(&"--tab".to_string()) && !a.contains(&"--new".to_string()));
        assert_eq!(a[a.len() - 3..], ["/u/bin/issei", "launch", "demo"]);
        let a = run_args(&job(None)).unwrap();
        assert_eq!(a[..6], ["run", "work", "--split", "right", "--at", "6"]);
        assert!(!a.contains(&"--at-title".to_string()));
        for ours in [
            "demo-shop · local · run",
            "shop · prod · profile",
            "issei",
            "kludge",
            "kludge · main.py:20",
            "run - demo-shop",
            "test - demo-shop",
            "debug - shop (profile)",
            "sync - demo-shop/api",
            // 3.50.0: a make target's tab, and the debug's own tabs.
            "make - demo-shop: test",
            "kludge - shop",
            "editor - shop",
        ] {
            assert!(pluck_named(ours), "{ours}");
        }
        for theirs in [
            "",
            "build",
            "a · b",
            "kludge · ",
            "a ·  · c",
            "zsh",
            "run - ",
            "make - ",
            "build - x",
        ] {
            assert!(!pluck_named(theirs), "{theirs}");
        }
        assert!(version("ply 3.2.2").is_some_and(|v| v < SPLIT_AT));
        assert!(version("ply 3.3.0").is_some_and(|v| v >= SPLIT_AT));
    }

    /// 3.18.0: what Pluck does when Ply refuses a new pane beside pane N.
    #[test]
    fn a_refused_new_pane_beside_a_pane_retries_once_goes_to_a_tab_or_says_why() {
        let job = Job {
            place: Place::SplitAt {
                session: "work".into(),
                pane: 6,
                at_title: Some("demo · local · run".into()),
            },
            cwd: "/src/demo".into(),
            title: "kludge · a.py:3".into(),
            keep: false,
            argv: s(&["/x/kludge", "a.py:3"]),
            path: None,
        };
        let fake = |ls: &str, errs: &[&'static str]| {
            let f = FakePly::new("ply 3.3.0\n", ls);
            *f.at_errs.lock().unwrap() = errs.to_vec();
            f
        };
        let how = |f: &FakePly| {
            f.calls()
                .iter()
                .map(|c| {
                    match c[0].as_str() {
                        "run" if c.contains(&"--at".to_string()) => "at",
                        "run" if c.contains(&"--tab".to_string()) => "tab",
                        other => other,
                    }
                    .to_string()
                })
                .collect::<Vec<_>>()
        };
        let want = run_args(&job).unwrap();
        // Taken: one call, nothing instead.
        let f = fake(LS_AT, &[]);
        let w = start_noted(&f, "test", &job).unwrap();
        assert_eq!(
            (w.started.pane, w.instead.clone(), w.aside()),
            (1, None, String::new())
        );
        assert_eq!(f.calls(), std::slice::from_ref(&want));
        // Changed, and `ls` still lists that pane with that name: once more.
        let f = fake(LS_AT, &[AT_CHANGED]);
        assert_eq!(start_noted(&f, "test", &job).unwrap().instead, None);
        assert_eq!(how(&f), ["at", "ls", "at"]);
        assert_eq!(f.calls()[2], want);
        // Changed, and that pane is gone (another id, or another name): a
        // new tab of the same session, said.
        for ls in [
            LS_AT.replace(r#""id":6"#, r#""id":16"#),
            LS_AT.replace(
                r#""name":"demo · local · run""#,
                r#""name":"demo · local · debug""#,
            ),
        ] {
            assert_ne!(ls, LS_AT);
            let f = fake(&ls, &[AT_CHANGED]);
            let w = start_noted(&f, "test", &job).unwrap();
            assert_eq!(w.instead.as_deref(), Some("pane 6 is gone, so a new tab"));
            assert_eq!(how(&f), ["at", "ls", "tab"]);
            let tab = &f.calls()[2];
            assert_eq!(&tab[..3], ["run", "work", "--tab"]);
            assert!(!tab.contains(&"--new".to_string()), "the same session");
        }
        // Changed twice: no third try at it, a new tab.
        let f = fake(LS_AT, &[AT_CHANGED, AT_CHANGED]);
        let w = start_noted(&f, "test", &job).unwrap();
        assert_eq!(w.instead.as_deref(), Some("pane 6 changed, so a new tab"));
        assert_eq!(how(&f), ["at", "ls", "at", "tab"]);
        // Floating, or gone: a new tab of the same session, said.
        for (err, why) in [
            (AT_FLOATING, "pane 6 is floating, so a new tab"),
            (AT_GONE, "pane 6 is gone, so a new tab"),
        ] {
            let f = fake(LS_AT, &[err]);
            let w = start_noted(&f, "test", &job).unwrap();
            assert_eq!(w.instead.as_deref(), Some(why));
            assert_eq!(w.aside(), format!(" ({why})"));
            assert_eq!(how(&f), ["at", "tab"]);
            assert_eq!(&f.calls()[1][..3], ["run", "work", "--tab"]);
        }
        // Another session's pane, or another name: what Ply said, and
        // nothing else is tried.
        for (err, said) in [
            (AT_OTHER_SESSION, "run: pane 6 is in session side, not work"),
            (
                AT_OTHER_NAME,
                "run: pane 6 is named \"\", not \"demo · local · run\"",
            ),
        ] {
            let f = fake(LS_AT, &[err]);
            assert_eq!(start_noted(&f, "test", &job).unwrap_err(), said);
            assert_eq!(how(&f), ["at"]);
        }
        // `start` is where it went.
        let f = fake(LS_AT, &[AT_FLOATING]);
        assert_eq!(start(&f, "test", &job).unwrap().pane, 1);
        // A new pane beside the focused one refused: a tab, said now too.
        let mut f = FakePly::new("ply 3.3.0\n", LS_AT);
        f.split_err = Some("Error: run: the focused pane is floating; run it in a tab instead\n");
        let split = Job {
            place: Place::Split("work".into()),
            ..job.clone()
        };
        assert_eq!(
            start_noted(&f, "test", &split).unwrap().instead.as_deref(),
            Some("no new pane beside the focused one, so a new tab")
        );
    }
}
