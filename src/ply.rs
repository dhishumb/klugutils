//! Ply 2.7.0 (3.16.0, plan `docs/plans/pluck-ply.md`): "where should this
//! run?" A run (an Issei launch, Open Kludge, a code hit opened at its
//! line) goes to a new tab of a Ply session the user picks, never typed
//! into a pane that is there: `ply run <session> --tab [--new] --cwd
//! <root> --title <t> [--keep] --json -- <argv…>`, which execs the argv
//! (no shell) with the caller's PATH, focuses the new pane and raises its
//! windows (or opens one), and prints `{"pane","session","tab"}`.
//!
//! The picker's options, in order (`choices`): the live sessions with a
//! pane inside the project's root (realpath'd: Ply's `cwd` is macOS's
//! `/private/…`), the other live sessions, most recently used first, the
//! sessions on disk, a new session named after the project (made unique,
//! or the name typed), and, for an Issei launch, Pluck's own run view.
//! Pluck's own `pluck-*` sessions (`terminal::open`) are left out.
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
    #[serde(default)]
    pub tabs: Vec<Tab>,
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
    /// What `ply run --title` named it.
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub focused: bool,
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
    /// A new tab of this session (live or on disk).
    Tab(String),
    /// A new session of this name (`--new`).
    New(String),
    /// Pluck's own run view (an Issei launch only).
    Here,
}

impl Place {
    /// What config `run_places` keeps (a new session is that session the
    /// next time).
    pub fn key(&self) -> String {
        match self {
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
}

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

/// What the picker offers, in order (module docs). `root`: the project's
/// (None: no project, Open Kludge); `base`: the new session's name;
/// `here`: offer Pluck's own run view; `now`: unix seconds.
pub fn choices(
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
    let mut out = Vec::new();
    let mut listed: Vec<&str> = Vec::new();
    if let Some(root) = &root {
        for s in theirs.iter().filter(|s| s.live) {
            if let Some((t, p)) = pane_in(s, root) {
                let what = if p.idle {
                    "idle".to_string()
                } else if p.process.is_empty() {
                    "busy".to_string()
                } else {
                    p.process.clone()
                };
                out.push(Choice {
                    text: format!(
                        "{} · tab {} · {} · {what}",
                        s.name,
                        t.index + 1,
                        tilde(&p.cwd, home)
                    ),
                    hint: "in the project: a new tab there".into(),
                    place: Place::Tab(s.name.clone()),
                });
                listed.push(&s.name);
            }
        }
    }
    let mut live: Vec<&&Session> = theirs
        .iter()
        .filter(|s| s.live && !listed.contains(&s.name.as_str()))
        .collect();
    // Most recently used first; never-known last, by name.
    live.sort_by(|a, b| {
        b.last_used
            .cmp(&a.last_used)
            .then_with(|| a.name.cmp(&b.name))
    });
    for s in live {
        let mut hint = vec![if s.windows_open > 0 {
            "a new tab · window open".to_string()
        } else {
            "a new tab · no window (Ply opens one)".to_string()
        }];
        if s.last_used > 0 {
            hint.push(format!("used {}", ago(now.saturating_sub(s.last_used))));
        }
        out.push(Choice {
            text: s.name.clone(),
            hint: hint.join(" · "),
            place: Place::Tab(s.name.clone()),
        });
    }
    for s in theirs.iter().filter(|s| !s.live) {
        out.push(Choice {
            text: s.name.clone(),
            hint: "on disk: Ply brings it back, then a new tab".into(),
            place: Place::Tab(s.name.clone()),
        });
    }
    let name = unique_name(base, sessions);
    let at = root
        .as_ref()
        .map_or_else(|| "~".to_string(), |r| tilde(&r.to_string_lossy(), home));
    out.push(Choice {
        text: format!("New Ply session {name} in {at}"),
        hint: "or type a name".into(),
        place: Place::New(name),
    });
    if here {
        out.push(Choice {
            text: "Here in Pluck".into(),
            hint: "the run view in the panel".into(),
            place: Place::Here,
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
    if sessions.iter().any(|s| s.name == name) {
        return Some(Choice {
            text: format!("{name}: a new tab"),
            hint: "the session typed".into(),
            place: Place::Tab(name),
        });
    }
    Some(Choice {
        text: format!("New Ply session {name} in {at}"),
        hint: "the name typed".into(),
        place: Place::New(name),
    })
}

/// The row of `choices` to highlight: the one config `run_places` keeps
/// for this project (`remembered`, `Place::key`), a new session when the
/// one kept is gone, else the first.
pub fn preselect(choices: &[Choice], remembered: Option<&str>) -> usize {
    let Some(r) = remembered else {
        return 0;
    };
    if let Some(i) = choices.iter().position(|c| c.place.key() == r) {
        return i;
    }
    if r.starts_with("ply:")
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
fn no_window() -> bool {
    ["PLUCK_ISOLATED", "PLUCK_PLY_NO_WINDOW"]
        .iter()
        .any(|k| std::env::var(k).is_ok_and(|v| v == "1"))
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

/// `ply run`'s arguments for `job` (None for `Place::Here`): always a
/// new tab, `--new` for a new session.
pub fn run_args(job: &Job) -> Option<Vec<String>> {
    let (session, new) = match &job.place {
        Place::Tab(s) => (s, false),
        Place::New(s) => (s, true),
        Place::Here => return None,
    };
    let mut a: Vec<String> = vec!["run".into(), session.clone(), "--tab".into()];
    if new {
        a.push("--new".into());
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

/// Start `job` (module docs). Logged as the session, how and the pane,
/// never the command. Blocking (tens of ms); run it on a thread.
pub fn start(ply: &dyn Runner, log: &str, job: &Job) -> Result<Started, String> {
    let args = run_args(job).ok_or("not a Ply place")?;
    let how = if matches!(job.place, Place::New(_)) {
        "a new session"
    } else {
        "a new tab"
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
        Ok(o) => started(&o.text),
        Err(Failure::Exit(e)) => Err(said(&e)),
        Err(f) => Err(format!("ply run: {f}")),
    };
    match &got {
        Ok(s) => say!(
            "{log}: ply run {session} ({how}) in {ms} ms: pane {} tab {}",
            s.pane,
            s.tab + 1
        ),
        Err(e) => say!(
            "{log}: ply run {session} ({how}) exit {} in {ms} ms: {}",
            code.map_or("-".into(), |c| c.to_string()),
            log_line(e)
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

/// The sessions, and whether Ply's saved state is locked.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Listed {
    pub sessions: Vec<Session>,
    pub locked: bool,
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
    Ok(Listed { sessions, locked })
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
        pub close_err: Option<&'static str>,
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
                close_err: None,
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
                    let text = if args.get(1).is_some_and(|a| a == "--json") {
                        &self.ls
                    } else {
                        &self.plain
                    };
                    (
                        Some(0),
                        Ok(Output {
                            text: text.clone(),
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
                Some("run") => match self.run_err {
                    Some(e) => (Some(1), Err(Failure::Exit(e.into()))),
                    None => ok(RUN),
                },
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
    /// fallback (`$HOME/.ply/run/sock`) can be the user's daemon's. Made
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

        /// The socket `ply daemon stop` will stop under this env.
        pub fn socket(&self) -> PathBuf {
            self.runtime.join("ply").join("sock")
        }

        /// Ply's fallback socket, were `XDG_RUNTIME_DIR` ever not set.
        fn fallback(&self) -> PathBuf {
            self.home.join(".ply").join("run").join("sock")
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
            for (what, p) in [
                ("XDG_RUNTIME_DIR", &self.runtime),
                ("PLY_STATE_DIR", &self.state),
                ("HOME", &self.home),
                ("the socket", &self.socket()),
                ("the fallback socket", &self.fallback()),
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
    fn the_picker_lists_the_projects_sessions_then_the_live_then_on_disk_then_new_and_here() {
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
                // Its idle shell names it, not the run in tab 2.
                "demo · tab 1 · ~/src/demo · idle",
                "work",
                "notes",
                "old",
                "New Ply session demo-2 in ~/src/demo",
                "Here in Pluck",
            ]
        );
        // `demo-other` is not inside `demo`.
        assert!(c[1].hint.contains("used 5 m ago"), "{}", c[1].hint);
        assert!(c[2].hint.contains("used 1 h ago"), "{}", c[2].hint);
        assert!(c[3].hint.starts_with("on disk"));
        assert_eq!(c[4].place, Place::New("demo-2".into()), "made unique");
        assert_eq!(c[5].place, Place::Here);
        // No project (Open Kludge): no first group, no Here.
        let c = choices(&all, None, "kludge", false, Some(home), now);
        assert_eq!(c[0].text, "work");
        assert_eq!(c.last().unwrap().text, "New Ply session kludge in ~");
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
        assert_eq!(preselect(&c, None), 0);
        assert_eq!(preselect(&c, Some("ply:notes")), 2);
        assert_eq!(preselect(&c, Some("here")), 5);
        // A session kept that is gone: the new one.
        assert_eq!(preselect(&c, Some("ply:deleted")), 4);
        assert_eq!(Place::New("x".into()).key(), "ply:x");
        let t = typed_choice("my proj!", &all, "~/src/demo").unwrap();
        assert_eq!(t.place, Place::New("my-proj".into()));
        assert_eq!(
            typed_choice("work", &all, "~").unwrap().place,
            Place::Tab("work".into())
        );
        assert!(typed_choice(" !! ", &all, "~").is_none());
        assert_eq!(unique_name("a b", &[]), "a-b");
        assert_eq!(unique_name("", &[]), "run");
    }

    #[test]
    fn run_arguments_always_take_a_new_tab() {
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
}
