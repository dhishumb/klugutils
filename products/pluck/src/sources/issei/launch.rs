//! An Issei run (3.12.0): `issei launch … --json`, `story prep`, `restore`
//! (3.13.0, Issei 1.6.0: `restore --json [--run ID …]`, drawn run by run),
//! streaming into a run view the source keeps, so leaving the view or
//! hiding the panel does not stop it; the child is the daemon's.
//!
//! A launch is stopped with SIGTERM only, once (`Runner::stream_term`):
//! Issei then stops every app's process group and puts every `.env`
//! back, and says `down`. Pluck never sends SIGKILL, also not after
//! `STILL_STOPPING` (Issei's own teardown kills what does not stop).
//!
//! The live launches' pids are kept in `LIVE`, a fixed table a signal
//! handler can read: `pluck quit` (`stop_all`) and the daemon's SIGTERM
//! (`install_term_handler`, launchd at logout, `pluck daemon restart`)
//! SIGTERM them and wait a little, so a launch does not outlive Pluck by
//! accident. A SIGKILLed Pluck still leaves them: Run › Restore after a
//! crash (`issei restore`).
//!
//! 3.52.0, the user's "on pluck when i run make commands seem like they
//! spin up a new terminal session. they should be done on plucks own ui":
//! a make target runs here too (`RunKind::Make`): `make <target>` itself
//! (no shell) in the Makefile's dir, the launch PATH, stdin closed, as the
//! leader of a process group of its own (`Runner::stream_group`), so its
//! one SIGTERM reaches every recipe make started. Its group is in `LIVE`
//! too (`GROUP`), so `pluck quit` and the daemon's SIGTERM stop it as
//! they stop a launch; `live()` counts launches only (Restore waits for
//! those).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::NEEDS_NEWER;
use super::parse::{self, Event};
use crate::command::{Failure, Pipe};
use crate::sources::cli::{CAP, Runner, log_line, needs_newer, took, verb_of};

/// After this long without an end since the SIGTERM, the view says
/// `still stopping…` (and still sends nothing more).
pub const STILL_STOPPING: Duration = Duration::from_secs(20);
/// How long `pluck quit` and the daemon's SIGTERM wait for live launches
/// to tear down (launchd SIGKILLs the job 5 s after its SIGTERM).
pub const EXIT_GRACE: Duration = Duration::from_secs(4);

/// What a run is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunKind {
    /// `issei launch … --json`: JSONL, drawn as it comes.
    Launch,
    /// `issei story prep <key>`: plain lines.
    Prep,
    /// `issei restore` (Issei 1.4–1.5): its one line.
    Restore,
    /// `issei restore --json [--run ID …]` (1.6.0): one object, drawn as a
    /// line per run, the summary, each error, once it ends (1.6.2: exit 1
    /// when there are errors, the object still printed).
    RestoreJson,
    /// 3.52.0: `make <target>` in the project's root: plain lines, its
    /// group stopped with one SIGTERM.
    Make,
}

impl RunKind {
    pub fn restore(self) -> bool {
        matches!(self, RunKind::Restore | RunKind::RestoreJson)
    }
}

/// A command running (or done) for a row.
pub struct Run {
    pub title: String,
    /// A dim line above its output (3.16.0: a launch run here because
    /// Ply is older than 2.7.0, or missing; 3.52.0: a make target's dir
    /// and that its stdin is closed).
    pub note: Option<String>,
    pub kind: RunKind,
    pub since: Instant,
    pub stop: Arc<AtomicBool>,
    pub out: Arc<Mutex<RunOut>>,
}

impl Run {
    pub fn running(&self) -> bool {
        lock(&self.out).end.is_none()
    }
}

pub fn lock(m: &Mutex<RunOut>) -> std::sync::MutexGuard<'_, RunOut> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// One line of a run view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub text: String,
    pub dim: bool,
    /// An app's output (`output` events, a plain run's stdout): what the
    /// cap drops, oldest first.
    output: bool,
    /// Issei's stderr (its messages: `issei: pre-flight failed`).
    err: bool,
}

/// A run's output so far, and what the events said.
#[derive(Default)]
pub struct RunOut {
    pub lines: Vec<Line>,
    /// The unfinished line of stdout, of stderr.
    partial: [Vec<u8>; 2],
    /// Bytes of output lines kept; past `CAP` the oldest go.
    output_bytes: usize,
    /// Output was dropped (the view says so at the top).
    pub dropped: bool,
    /// The app column's width (from `planned`).
    width: usize,
    /// Apps up now (`up` until `exited` or `fail`), and how many came up.
    pub up: BTreeSet<String>,
    pub ever_up: usize,
    /// Some app failed (`fail`).
    pub failed: bool,
    /// The plan came (the launch got past pre-flight).
    pub planned: bool,
    /// Pre-flight warnings and errors seen.
    pub warns: usize,
    pub errors: usize,
    pub all_up: bool,
    /// `down`: how many `.env` files were put back.
    pub restored: Option<u64>,
    /// When `stop` asked for the end (the SIGTERM).
    pub stop_at: Option<Instant>,
    /// The end line (`stopped · 3 m 2 s`); None while it runs.
    pub end: Option<String>,
    pub ok: bool,
    /// It failed with an older Issei's usage error.
    pub newer: bool,
    /// Pre-flight warnings refused it: `--force` would start it.
    pub needs_force: bool,
    /// The home dir, shown as `~` in Issei 2.1.0's venv lines.
    pub home: Option<PathBuf>,
    /// The apps 2.1.0's no-venv warning named: Python apps, so the plan
    /// says `venv none` for them.
    python: BTreeSet<String>,
    /// A JSON restore's stdout until it ends, then what it said.
    json: String,
    pub restore: Option<parse::RestorePlan>,
}

impl RunOut {
    pub fn take(&mut self, pipe: Pipe, b: &[u8], kind: RunKind) {
        let i = usize::from(pipe == Pipe::Err);
        self.partial[i].extend_from_slice(b);
        while let Some(nl) = self.partial[i].iter().position(|&c| c == b'\n') {
            let line: Vec<u8> = self.partial[i].drain(..=nl).collect();
            self.line(i == 1, &line[..line.len() - 1], kind);
        }
    }

    /// The unfinished lines, once the run is over (a JSON restore's
    /// answer is drawn now; one it cannot read is shown as it came).
    pub fn flush(&mut self, kind: RunKind) {
        for i in 0..2 {
            if !self.partial[i].is_empty() {
                let line = std::mem::take(&mut self.partial[i]);
                self.line(i == 1, &line, kind);
            }
        }
        let json = std::mem::take(&mut self.json);
        if json.trim().is_empty() {
            return;
        }
        match parse::restore_plan(&json) {
            Ok(plan) => {
                for (text, dim) in plan.lines() {
                    self.push(text, dim, true, false);
                }
                self.restore = Some(plan);
            }
            Err(_) => {
                for l in json.lines() {
                    self.push(l.to_string(), false, true, false);
                }
            }
        }
    }

    fn line(&mut self, err: bool, raw: &[u8], kind: RunKind) {
        let text = String::from_utf8_lossy(raw);
        let text = crate::sources::cli::strip_ansi(text.trim_end_matches('\r'));
        if err {
            // Issei's messages (`issei: pre-flight failed`).
            self.push(text, true, false, true);
            return;
        }
        if kind == RunKind::RestoreJson {
            self.json.push_str(&text);
            self.json.push('\n');
            return;
        }
        if kind != RunKind::Launch {
            self.push(text, false, true, false);
            return;
        }
        match parse::event(&text) {
            Some(ev) => self.event(ev),
            None => self.push(text, false, true, false),
        }
    }

    fn event(&mut self, ev: Event) {
        // 2.1.0's venv lines and import-error explanations name paths:
        // the home dir as `~`. Nothing an older Issei says is changed.
        let home_dir = self.home.clone();
        let home = home_dir.as_deref();
        let ev = match ev {
            Event::Preflight { level, app, text } if text.starts_with("venv: ") => {
                Event::Preflight {
                    level,
                    app,
                    text: parse::tilde_all(&text, home),
                }
            }
            Event::Fail { app, reason } if reason.contains(parse::IMPORT_HINT) => Event::Fail {
                app,
                reason: parse::tilde_all(&reason, home),
            },
            ev => ev,
        };
        let mut more = Vec::new();
        match &ev {
            Event::Planned { apps, venvs } => {
                self.planned = true;
                self.width = apps.iter().map(|(a, _)| a.len()).max().unwrap_or(0);
                more = parse::venv_lines(venvs, &self.python, self.width.max(3), home);
            }
            Event::Preflight { level, .. } if level == "error" => self.errors += 1,
            Event::Preflight { level, app, text } if level == "warn" => {
                self.warns += 1;
                if let Some(app) = app.as_ref().filter(|_| text.starts_with(parse::NO_VENV)) {
                    self.python.insert(app.clone());
                }
            }
            // `info` (2.1.0), or a level this Pluck does not know: shown
            // dim, never a warning (it never needs `--force`).
            Event::Preflight { .. } => {}
            Event::Up { app } => {
                if self.up.insert(app.clone()) {
                    self.ever_up += 1;
                }
            }
            Event::Exited { app, .. } => {
                self.up.remove(app);
            }
            Event::Fail { app, .. } => {
                self.up.remove(app);
                self.failed = true;
            }
            Event::AllUp => self.all_up = true,
            Event::Down { restored, .. } => {
                self.restored = Some(*restored);
                self.up.clear();
            }
            _ => {}
        }
        let output = matches!(ev, Event::Output { .. });
        let (text, dim) = parse::event_line(&ev, self.width.max(3));
        self.push(text, dim, output, false);
        for l in more {
            self.push(l, true, false, false);
        }
    }

    /// One line; an output line counts against `CAP`, and past it the
    /// oldest output lines go (a long-running app's latest lines matter
    /// most), never an event's.
    fn push(&mut self, text: String, dim: bool, output: bool, err: bool) {
        if output {
            self.output_bytes += text.len() + 1;
        }
        self.lines.push(Line {
            text,
            dim,
            output,
            err,
        });
        if self.output_bytes > CAP {
            let mut over = self.output_bytes - CAP * 3 / 4;
            let mut gone = 0;
            self.lines.retain(|l| {
                if over > 0 && l.output {
                    let n = l.text.len() + 1;
                    over = over.saturating_sub(n);
                    gone += n;
                    false
                } else {
                    true
                }
            });
            self.output_bytes -= gone;
            self.dropped = true;
        }
    }

    pub fn stderr(&self) -> String {
        self.lines
            .iter()
            .filter(|l| l.err)
            .map(|l| l.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The first `fail` line (`fail api: service exited (code 3)`), on
    /// one line for the footer (2.1.0's import-error explanation is drawn
    /// a part a line in the view).
    fn first_fail(&self) -> Option<String> {
        self.lines
            .iter()
            .map(|l| l.text.as_str())
            .find(|t| t.starts_with("fail "))
            .map(|t| t.replace(parse::FAIL_MORE, "; "))
    }

    /// The last stdout line of a plain run (`restored 1 file(s), …`).
    fn last_said(&self) -> Option<&str> {
        self.lines
            .iter()
            .rev()
            .find(|l| l.output && !l.text.trim().is_empty())
            .map(|l| l.text.trim())
    }
}

/// `12 s`, `3 m`, `2 h`: a row's tag.
fn short(d: Duration) -> String {
    let s = d.as_secs();
    if s < 60 {
        format!("{s} s")
    } else if s < 3600 {
        format!("{} m", s / 60)
    } else {
        format!("{} h", s / 3600)
    }
}

/// A row's tag for its run: `running 3 m · 3 up`, `stopping…`, then
/// `stopped` or `failed` (a launch), the end line (the others).
pub fn run_tag(r: &Run) -> String {
    let o = lock(&r.out);
    match (&o.end, r.kind) {
        (None, _) if o.stop_at.is_some() => "stopping…".into(),
        (None, RunKind::Launch) => {
            format!("running {} · {} up", short(r.since.elapsed()), o.up.len())
        }
        (None, _) => format!("running {}", short(r.since.elapsed())),
        (Some(_), RunKind::Launch) if o.ok && !o.failed => "stopped".into(),
        (Some(_), RunKind::Launch) => "failed".into(),
        (Some(e), _) => e.clone(),
    }
}

/// A run's thread: stream the call into `out` (a launch's pid in `LIVE`
/// while it runs, a make's group), log it as verb, exit code and time
/// (never its output), then the end line and what the footer says. `cwd`
/// (3.52.0, a make target): run there, in a process group of its own
/// (`Runner::stream_group`).
#[allow(clippy::too_many_arguments)]
pub(super) fn run_thread(
    r: &dyn Runner,
    args: &[String],
    env: &[(String, String)],
    cwd: Option<&Path>,
    stop: &AtomicBool,
    out: &Mutex<RunOut>,
    kind: RunKind,
    title: &str,
) -> super::Payload {
    // SIGTERM is never blocked here: std's spawn hands the child this
    // thread's signal mask, and an `issei` started with SIGTERM blocked
    // never sees the one Ctrl+k sends (measured 2026-11-04).
    let t = Instant::now();
    let verb = if kind == RunKind::Make {
        format!("make {}", verb_of(args))
    } else {
        verb_of(args)
    };
    let mut pid = 0;
    let mut started = |p: u32| {
        pid = p;
        match kind {
            RunKind::Launch => register(p),
            RunKind::Make => register(p | GROUP),
            _ => {}
        }
        say!("issei: {verb} started (pid {p})");
    };
    let mut sink = |pipe, b: &[u8]| lock(out).take(pipe, b, kind);
    let (code, res) = match cwd {
        Some(dir) => r.stream_group(args, env, dir, stop, &mut started, &mut sink),
        None => r.stream_term(args, env, stop, &mut started, &mut sink),
    };
    if pid != 0 {
        unregister(pid);
        unregister(pid | GROUP);
    }
    let took_ = took(t.elapsed());
    let ms = t.elapsed().as_millis();
    let mut o = lock(out);
    o.flush(kind);
    let stopped = o.stop_at.is_some();
    // Issei 1.6.2 exits 1 when a restore had errors, its JSON still on
    // stdout: a result (what it did, what it could not), not a failure.
    let answered = kind == RunKind::RestoreJson && o.restore.is_some() && code == Some(1);
    let counts = if kind == RunKind::Launch {
        format!(
            " · {} up · {}",
            o.ever_up,
            match o.restored {
                Some(n) => parse::restored_words(n),
                None => "no down".into(),
            }
        )
    } else {
        String::new()
    };
    match (&res, code) {
        (Err(Failure::Spawn(e)), _) => say!("issei: {verb} did not start ({ms} ms): {e}"),
        (Err(_), Some(c)) if answered => say!("issei: {verb} exit {c} in {ms} ms: with errors"),
        // 3.52.0: a make's stderr is its recipes' output: never logged.
        (Err(_), Some(c)) if kind == RunKind::Make => say!("issei: {verb} exit {c} in {ms} ms"),
        (Err(_), Some(c)) => say!(
            "issei: {verb} exit {c} in {ms} ms{counts}: {}",
            log_line(&o.stderr())
        ),
        (_, Some(c)) if stopped => {
            say!("issei: {verb} stopped (SIGTERM), exit {c} in {ms} ms{counts}")
        }
        (_, None) if stopped && kind == RunKind::Make => {
            say!("issei: {verb} stopped (SIGTERM) after {ms} ms")
        }
        (_, Some(c)) => say!("issei: {verb} exit {c} in {ms} ms{counts}"),
        (_, None) => say!("issei: {verb} ended by a signal after {ms} ms{counts}"),
    }
    // `issei restore`'s counts go to the log too; never its errors (they
    // name paths).
    let counts = match (&o.restore, o.last_said()) {
        (Some(p), _) => Some(p.summary()),
        (None, Some(l)) if kind == RunKind::Restore => Some(match l.split_once("; errors:") {
            Some((head, _)) => format!("{head}, with errors"),
            None => l.chars().take(200).collect(),
        }),
        _ => None,
    };
    if let Some(c) = counts {
        say!("issei: restore: {c}");
    }
    // A run named that closed after the dry run (1.6.1's `no open run`):
    // nothing left to do there, not a failure.
    let closed = kind == RunKind::RestoreJson
        && res.is_err()
        && super::restore::closed_meanwhile(&o.stderr());
    if closed {
        say!("issei: restore: the run(s) named had closed already");
    }
    o.ok = res.is_ok() || closed || answered;
    // Issei's words only: make's stderr is its recipes'.
    let issei = kind != RunKind::Make;
    o.newer = issei && !o.ok && needs_newer(&o.stderr());
    o.needs_force = kind == RunKind::Launch
        && !o.ok
        && !o.planned
        && o.errors == 0
        && (o.warns > 0 || o.stderr().contains("--force"));
    let end = match (&res, code) {
        (Err(Failure::Spawn(e)), _) => format!("did not start: {e}"),
        _ if o.needs_force => "pre-flight warnings · not started".into(),
        _ if closed => "closed meanwhile · nothing to do".into(),
        (_, Some(c)) if answered => format!(
            "{} · exit {c} · {took_}",
            parse::count(o.restore.as_ref().map_or(0, |p| p.errors.len()), "error")
        ),
        (_, Some(0)) if stopped => format!("stopped · {took_}"),
        // 3.52.0: make dies of the SIGTERM it was sent (it passes it on
        // by ending itself with it): stopped, not "ended by a signal".
        (_, None) if stopped && kind == RunKind::Make => format!("stopped · {took_}"),
        (_, Some(c)) if kind == RunKind::Launch && (c != 0 || o.failed) => {
            format!("failed · exit {c} · {took_}")
        }
        (_, Some(c)) => format!("exit {c} · {took_}"),
        (_, None) => format!("ended by a signal · {took_}"),
    };
    let first_err = o
        .stderr()
        .lines()
        .map(|l| l.trim().trim_start_matches("issei:").trim().to_string())
        .find(|l| !l.is_empty());
    // A store this Mac cannot open (2.0.0): its line, verbatim (it names
    // `issei store recover` / `import`).
    let store = if o.ok || !issei {
        None
    } else {
        parse::store_closed(&o.stderr())
    };
    let status = if o.newer && kind == RunKind::RestoreJson {
        parse::RESTORE_NEWER.to_string()
    } else if o.newer {
        NEEDS_NEWER.to_string()
    } else if let Some(line) = store {
        line
    } else if closed {
        format!("{title}: those runs had closed already; the list is read again")
    } else if let (true, Some(p)) = (o.ok, &o.restore) {
        format!("{title}: {}", p.summary())
    } else if o.needs_force {
        format!("{title}: pre-flight warnings; Ctrl+Enter launches with --force")
    } else {
        match kind {
            RunKind::Launch => match (o.first_fail(), o.restored) {
                (Some(f), _) => format!("{title}: {f}"),
                (None, Some(n)) => format!("{title}: torn down · {}", parse::restored_words(n)),
                (None, None) => match first_err {
                    Some(e) if !o.ok => format!("{title}: {e}"),
                    _ => format!("{title}: {end}"),
                },
            },
            // 3.52.0: make's own last word on stderr (`make: *** [test]
            // Error 2`), not its first (a warning a recipe printed).
            RunKind::Make if o.ok && stopped => format!("{title}: {end}"),
            RunKind::Make if o.ok => format!("{title}: done · {end}"),
            RunKind::Make => match o.stderr().lines().map(str::trim).rfind(|l| !l.is_empty()) {
                Some(e) => format!("{title}: {end} · {e}"),
                None => format!("{title}: {end}"),
            },
            RunKind::Restore | RunKind::RestoreJson | RunKind::Prep if o.ok => {
                match o.last_said() {
                    Some(l) => format!("{title}: {l}"),
                    None => format!("{title}: {end}"),
                }
            }
            _ => match first_err {
                Some(e) => format!("{title}: {e}"),
                None => format!("{title}: {end}"),
            },
        }
    };
    o.end = Some(end);
    // What a restore could not put back, for the Restore level's rows
    // (its next dry run does not say).
    let failed = match &o.restore {
        Some(p) if kind == RunKind::RestoreJson && !p.dry_run => Some(p.not_put_back()),
        _ => None,
    };
    super::Payload::Ran {
        status,
        restore: kind.restore(),
        failed,
    }
}

// ───────── live launches, for Pluck's own end ─────────

/// The pids of launches running now (0: a free slot). Fixed, so a signal
/// handler can read it. 3.52.0: a make's pid with `GROUP` set, its whole
/// process group stopped.
static LIVE: [AtomicU32; 16] = [const { AtomicU32::new(0) }; 16];

/// In `LIVE`: the pid leads a process group (a make target), and the
/// SIGTERM goes to the group. Pids are below 2^31.
const GROUP: u32 = 1 << 31;

/// SIGTERM to a `LIVE` entry: its group (`GROUP`), else its pid.
/// Async-signal-safe (kill only).
fn term_entry(e: u32) {
    if e & GROUP != 0 {
        crate::command::terminate_group(e & !GROUP);
    } else {
        crate::command::terminate(e);
    }
}

fn register(pid: u32) {
    for slot in &LIVE {
        if slot
            .compare_exchange(0, pid, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            return;
        }
    }
    say!(
        "issei: more than {} launches; pid {pid} is not stopped with Pluck",
        LIVE.len()
    );
}

fn unregister(pid: u32) {
    for slot in &LIVE {
        let _ = slot.compare_exchange(pid, 0, Ordering::SeqCst, Ordering::SeqCst);
    }
}

/// How many launches run now (a make target's group is not one: Restore
/// waits for launches only).
pub fn live() -> usize {
    LIVE.iter()
        .map(|s| s.load(Ordering::SeqCst))
        .filter(|&e| e != 0 && e & GROUP == 0)
        .count()
}

/// How many launches and make groups run now (`stop_all` waits for both).
fn any_live() -> usize {
    LIVE.iter()
        .filter(|s| s.load(Ordering::SeqCst) != 0)
        .count()
}

/// `pluck quit`: SIGTERM every live launch (3.52.0: and make target's
/// group) and wait up to `grace` for them to end (their threads reap
/// them).
pub fn stop_all(grace: Duration) {
    let pids: Vec<u32> = LIVE
        .iter()
        .map(|s| s.load(Ordering::SeqCst))
        .filter(|&p| p != 0)
        .collect();
    if pids.is_empty() {
        return;
    }
    say!(
        "issei: quitting: SIGTERM to {} launch(es) or make(s)",
        pids.len()
    );
    for &p in &pids {
        term_entry(p);
    }
    let t = Instant::now();
    while any_live() > 0 && t.elapsed() < grace {
        std::thread::sleep(Duration::from_millis(20));
    }
    match any_live() {
        0 => say!(
            "issei: every launch ended in {} ms",
            t.elapsed().as_millis()
        ),
        n => say!(
            "issei: {n} launch(es) still tearing down after {} ms; Run › Restore after a crash \
             puts back what they leave",
            t.elapsed().as_millis()
        ),
    }
}

/// The daemon's SIGTERM (launchd at logout, `pluck daemon restart`):
/// before the default action, SIGTERM each live launch and wait up to
/// `EXIT_GRACE` for it. Installed only when Issei was found.
pub fn install_term_handler() {
    #[cfg(target_os = "macos")]
    // SAFETY: the handler does only async-signal-safe things (atomics,
    // kill, waitpid, usleep, signal, raise).
    unsafe {
        libc::signal(
            libc::SIGTERM,
            on_sigterm as extern "C" fn(libc::c_int) as libc::sighandler_t,
        );
    }
}

#[cfg(target_os = "macos")]
extern "C" fn on_sigterm(_: libc::c_int) {
    // Static lines on stderr (the log's pipe; `write` is safe here). Only
    // with launches to wait for, so the log has time to take them in.
    const STOPPING: &[u8] = b"pluck: issei: SIGTERM: stopping the running launches first\n";
    const ENDED: &[u8] = b"pluck: issei: SIGTERM: the launches ended\n";
    const LEFT: &[u8] =
        b"pluck: issei: SIGTERM: a launch is still tearing down (Restore after a crash)\n";
    // SAFETY: async-signal-safe calls only; the pids are our children.
    unsafe {
        let mut any = false;
        for slot in &LIVE {
            let p = slot.load(Ordering::SeqCst);
            if p != 0 {
                term_entry(p);
                any = true;
            }
        }
        let had = any;
        if had {
            libc::write(2, STOPPING.as_ptr().cast(), STOPPING.len());
        }
        let steps = (EXIT_GRACE.as_millis() / 50) as usize;
        for _ in 0..steps {
            if !any {
                break;
            }
            any = false;
            for slot in &LIVE {
                let e = slot.load(Ordering::SeqCst);
                if e == 0 {
                    continue;
                }
                let p = e & !GROUP;
                let mut st = 0;
                let r = libc::waitpid(p as libc::pid_t, &mut st, libc::WNOHANG);
                // Ended (reaped here), or reaped by its thread already.
                if r == p as libc::pid_t || r == -1 {
                    slot.store(0, Ordering::SeqCst);
                } else {
                    any = true;
                }
            }
            if any {
                libc::usleep(50_000);
            }
        }
        if had {
            let line = if any { LEFT } else { ENDED };
            libc::write(2, line.as_ptr().cast(), line.len());
            // The log thread's turn to write them out.
            libc::usleep(100_000);
        }
        libc::signal(libc::SIGTERM, libc::SIG_DFL);
        libc::raise(libc::SIGTERM);
    }
}

// ───────── PATH for a launch ─────────

/// The PATH a launch gets: `configured` (config `issei_path`) when set,
/// else the usual tool directories that exist under `home` and the
/// system's, then `inherited` (the daemon's own, launchd's minimal one).
/// Never the login shell's: asking it would run the user's dotfiles
/// from the daemon.
pub fn launch_path(configured: &str, home: Option<&Path>, inherited: &str) -> String {
    if !configured.trim().is_empty() {
        return configured.trim().to_string();
    }
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(h) = home {
        dirs.push(h.join(".local/bin"));
        dirs.push(h.join(".cargo/bin"));
        if let Some(node) = nvm_bin(h) {
            dirs.push(node);
        }
        dirs.push(h.join(".bun/bin"));
        dirs.push(h.join(".deno/bin"));
        dirs.push(h.join("go/bin"));
    }
    for d in ["/opt/homebrew/bin", "/opt/homebrew/sbin", "/usr/local/bin"] {
        dirs.push(PathBuf::from(d));
    }
    let mut out: Vec<String> = Vec::new();
    for d in dirs.into_iter().filter(|d| d.is_dir()) {
        let s = d.to_string_lossy().into_owned();
        if !out.contains(&s) {
            out.push(s);
        }
    }
    for d in inherited.split(':').filter(|d| !d.is_empty()) {
        if !out.iter().any(|o| o == d) {
            out.push(d.to_string());
        }
    }
    out.join(":")
}

/// nvm's node: the version `~/.nvm/alias/default` names, else the newest
/// installed.
fn nvm_bin(home: &Path) -> Option<PathBuf> {
    let versions = home.join(".nvm/versions/node");
    let installed: Vec<(Vec<u32>, PathBuf)> = std::fs::read_dir(&versions)
        .ok()?
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let v: Vec<u32> = name
                .trim_start_matches('v')
                .split('.')
                .map(|p| p.parse().ok())
                .collect::<Option<_>>()?;
            Some((v, e.path().join("bin")))
        })
        .filter(|(_, bin)| bin.is_dir())
        .collect();
    let alias = std::fs::read_to_string(home.join(".nvm/alias/default")).unwrap_or_default();
    let want: Vec<u32> = alias
        .trim()
        .trim_start_matches('v')
        .split('.')
        .filter_map(|p| p.parse().ok())
        .collect();
    // `24` or `24.15.0`: the newest installed that starts so.
    let matching = installed
        .iter()
        .filter(|(v, _)| !want.is_empty() && v.starts_with(&want))
        .max_by(|a, b| a.0.cmp(&b.0));
    matching
        .or_else(|| installed.iter().max_by(|a, b| a.0.cmp(&b.0)))
        .map(|(_, bin)| bin.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAUNCH: &str = include_str!("../testdata/issei-launch.jsonl");
    const FAIL: &str = include_str!("../testdata/issei-launch-fail.jsonl");

    fn texts(o: &RunOut) -> Vec<&str> {
        o.lines.iter().map(|l| l.text.as_str()).collect()
    }

    #[test]
    fn a_launch_is_drawn_line_by_line_and_counts_its_apps() {
        let mut o = RunOut::default();
        // In pieces, as a pipe hands them over.
        for chunk in LAUNCH.as_bytes().chunks(37) {
            o.take(Pipe::Out, chunk, RunKind::Launch);
        }
        o.flush(RunKind::Launch);
        let t = texts(&o);
        assert_eq!(t[0], "starting  demo-api:4517");
        assert!(t.contains(&"demo-api  up"));
        assert!(t.contains(&"all up"));
        assert_eq!(*t.last().unwrap(), "torn down · 1 file restored");
        assert_eq!((o.ever_up, o.up.len(), o.restored), (1, 0, Some(1)));
        assert!(o.all_up && !o.failed && o.planned);
        let mut f = RunOut::default();
        f.take(Pipe::Out, FAIL.as_bytes(), RunKind::Launch);
        assert!(f.failed);
        assert!(texts(&f).contains(&"fail demo-api: service exited (code 3)"));
        assert!(texts(&f).contains(&"tearing down: service exited (demo-api)"));
    }

    /// `out` fed `jsonl` as a launch's stdout, with `/Users/me` as home.
    fn fed(jsonl: &str) -> RunOut {
        let mut o = RunOut {
            home: Some(PathBuf::from("/Users/me")),
            ..RunOut::default()
        };
        o.take(Pipe::Out, jsonl.as_bytes(), RunKind::Launch);
        o.flush(RunKind::Launch);
        o
    }

    fn dim_of<'a>(o: &'a RunOut, start: &str) -> Option<(&'a str, bool)> {
        o.lines
            .iter()
            .find(|l| l.text.starts_with(start))
            .map(|l| (l.text.as_str(), l.dim))
    }

    /// Issei 2.1.0: `info` (and a level this Pluck does not know) is dim
    /// and never counts as a warning or an error; the plan gives a venv
    /// line per app; an import error's reason is drawn whole, a part a
    /// line, and is one line again for the footer.
    #[test]
    fn issei_2_1_info_is_dim_the_plan_names_each_venv_and_an_import_error_reads_whole() {
        let o = fed(include_str!(
            "../testdata/issei-2.1-preflight-unknown-level.jsonl"
        ));
        assert_eq!((o.warns, o.errors), (0, 0));
        assert_eq!(
            texts(&o),
            [
                "info   api  venv: ~/src/demo-py/.venv (found in ~/src/demo-py)",
                "debug  api  a level this Pluck does not know yet",
                "note        no app named, and a level of its own",
            ]
        );
        assert!(o.lines.iter().all(|l| l.dim), "none of them is a warning");

        let o = fed(include_str!(
            "../testdata/issei-2.1-launch-import-fail.jsonl"
        ));
        assert_eq!((o.warns, o.errors), (0, 0));
        assert_eq!(
            dim_of(&o, "info   worker"),
            Some((
                "info   worker  venv: ~/src/demo-py/venvs/worker (set), via bin/activate",
                true
            ))
        );
        let t = texts(&o);
        let at = t.iter().position(|l| l.starts_with("starting")).unwrap();
        assert_eq!(
            &t[at..at + 3],
            [
                "starting  api:4518  worker  web:4519",
                "api     venv ~/src/demo-py/.venv (found in ~/src/demo-py)",
                "worker  venv ~/src/demo-py/venvs/worker (set) · via activate",
            ],
            "nothing for web: not a Python app, and no venv"
        );
        assert!(o.lines[at + 1].dim && o.lines[at + 2].dim);
        let reason = "fail api: service exited (code 1)\n      \
             python could not import a package (ModuleNotFoundError: No module named \
             'fastapi'): venv ~/src/demo-py/.venv (found in ~/src/demo-py)\n      \
             python resolves to ~/src/demo-py/.venv/bin/python\n      \
             install into that venv (uv sync, or pip install into it) or name the right one: \
             issei app set demo-py api --venv <path> (pyproject: [tool.issei] venv = \"<path>\")";
        assert_eq!(dim_of(&o, "fail api"), Some((reason, false)));
        assert_eq!(
            o.first_fail().as_deref(),
            Some(
                "fail api: service exited (code 1); python could not import a package \
                 (ModuleNotFoundError: No module named 'fastapi'): venv ~/src/demo-py/.venv \
                 (found in ~/src/demo-py); python resolves to ~/src/demo-py/.venv/bin/python; \
                 install into that venv (uv sync, or pip install into it) or name the right \
                 one: issei app set demo-py api --venv <path> (pyproject: [tool.issei] venv = \
                 \"<path>\")"
            )
        );
        // An app's own output is never changed.
        assert!(
            t.contains(&"api    !   File \"/Users/me/src/demo-py/app.py\", line 1, in <module>")
        );
    }

    /// The no-venv warning is a warning (the `--force` offer), names a
    /// Python app, so a forced launch's plan says `venv none` for it.
    #[test]
    fn issei_2_1_a_python_app_the_warning_named_has_venv_none_in_the_plan() {
        let o = fed(include_str!("../testdata/issei-2.1-launch-forced.jsonl"));
        assert_eq!((o.warns, o.errors), (1, 0));
        let t = texts(&o);
        let at = t.iter().position(|l| l.starts_with("starting")).unwrap();
        assert_eq!(
            &t[at..at + 3],
            [
                "starting  api:4518  worker  web:4519",
                "api     venv none",
                "worker  venv ~/src/demo-py/venvs/worker (set) · via activate",
            ]
        );
        assert!(!t[at + 3].contains("venv"), "web: nothing");
        // An error stays one.
        let o = fed(include_str!(
            "../testdata/issei-2.1-preflight-bad-venv.jsonl"
        ));
        assert_eq!((o.warns, o.errors), (0, 1));
        assert_eq!(
            dim_of(&o, "error"),
            Some((
                "error  worker  venv: ~/src/demo-py/venvs/nope (set) is not a venv: no \
                 bin/activate or bin/python there; fix the app's venv setting (issei app set … \
                 --venv <path>, or --venv auto to look again)",
                false
            ))
        );
    }

    /// An older Issei's output reads exactly as before 2.1.0 (no `~`, no
    /// venv lines, a warning a warning).
    #[test]
    fn older_issei_runs_read_as_before() {
        let o = fed(include_str!("../testdata/issei-2.0.7-preflight-venv.jsonl"));
        assert_eq!((o.warns, o.errors), (1, 0));
        assert_eq!(
            o.lines,
            [Line {
                text: "warn   demo-py  python app: no .venv (or venv) found in the app's dir or \
                       the project root, so its packages will not be found; run `uv sync` (or \
                       create one)"
                    .into(),
                dim: false,
                output: false,
                err: false,
            }]
        );
        let o = fed(include_str!("../testdata/issei-2.0.7-fail-held.jsonl"));
        assert_eq!(
            texts(&o),
            [
                "starting  demo-api:4517",
                "fail demo-api: /Users/me/src/demo-shop/api/.env: a launch of demo-shop (run 41, \
                 issei pid 52310) still holds it and /Users/me/src/demo-shop/api/.env.issei.bak \
                 is its original; stop that launch first",
                "torn down · no file restored",
            ]
        );
        let o = fed(LAUNCH);
        assert_eq!(o.lines.len(), LAUNCH.lines().count(), "a line an event");
        let o = fed(include_str!("../testdata/issei-launch-error.jsonl"));
        assert_eq!((o.warns, o.errors), (1, 1));
    }

    #[test]
    fn past_the_cap_the_oldest_output_goes_and_the_events_stay() {
        let mut o = RunOut::default();
        o.take(Pipe::Out, br#"{"type":"up","app":"api"}"#, RunKind::Launch);
        o.take(Pipe::Out, b"\n", RunKind::Launch);
        let line = format!(
            "{}\n",
            serde_json::json!({"type": "output", "app": "api", "stream": "stdout",
                "line": "x".repeat(1000)})
        );
        for _ in 0..(CAP / 1000 + 50) {
            o.take(Pipe::Out, line.as_bytes(), RunKind::Launch);
        }
        assert!(o.dropped);
        assert!(o.output_bytes <= CAP);
        assert_eq!(o.lines[0].text, "api  up", "an event is never dropped");
    }

    #[test]
    fn a_plain_run_keeps_its_lines() {
        let mut o = RunOut::default();
        o.take(
            Pipe::Out,
            b"restored 1 file(s), stopped 1 app(s)\n",
            RunKind::Restore,
        );
        o.take(Pipe::Err, b"issei: something\n", RunKind::Restore);
        assert_eq!(o.last_said(), Some("restored 1 file(s), stopped 1 app(s)"));
        assert_eq!(o.stderr(), "issei: something");
    }

    #[test]
    fn a_run_thread_childs_one_sigterm_reaches_it() {
        // Through `run_thread` and a real child that traps TERM: a signal
        // mask blocked here would be the child's too, and it would never
        // stop (3.12.0's first live run). Past 3 s it is killed by its
        // token, and the test fails instead of hanging.
        let token = format!("pluck-term-test-{}", std::process::id());
        let sh = crate::sources::cli::Bin(PathBuf::from("/bin/sh"));
        let args = [
            "-c".to_string(),
            format!(
                "trap 'echo got-term; exit 0' TERM; echo up; while :; do sleep 0.05; done # {token}"
            ),
        ];
        let stop = AtomicBool::new(false);
        let out = Mutex::new(RunOut::default());
        let t = Instant::now();
        let status = std::thread::scope(|s| {
            s.spawn(|| {
                while !texts(&lock(&out)).contains(&"up") && t.elapsed() < Duration::from_secs(3) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                lock(&out).stop_at = Some(Instant::now());
                stop.store(true, Ordering::Relaxed);
                let stopped = Instant::now();
                while lock(&out).end.is_none() {
                    if stopped.elapsed() > Duration::from_secs(3) {
                        let _ = std::process::Command::new("/usr/bin/pkill")
                            .args(["-KILL", "-f", &token])
                            .status();
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
            });
            match run_thread(&sh, &args, &[], None, &stop, &out, RunKind::Prep, "sh") {
                super::super::Payload::Ran { status, .. } => status,
                _ => panic!("a run's end"),
            }
        });
        assert_eq!(status, "sh: got-term");
        let o = lock(&out);
        assert_eq!(texts(&o), ["up", "got-term"]);
        assert!(o.end.as_deref().unwrap().starts_with("stopped · "));
    }

    /// 3.52.0: a make target in the panel, through `run_thread` and the
    /// real make: found on the PATH given, run in its Makefile's dir,
    /// stdin closed (a recipe that reads gets end-of-file at once, never
    /// hangs), its output in the view; a failing one says its exit and
    /// make's own last line, never logged.
    #[test]
    fn a_make_target_runs_in_its_dir_with_stdin_closed() {
        if !Path::new("/usr/bin/make").exists() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("pluck-make-run-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("Makefile"),
            ".PHONY: test ask bad\ntest:\n\t@echo in-$$(basename $$(pwd))\nask:\n\t@read x || echo stdin-eof\nbad:\n\t@echo oops >&2; exit 3\n",
        )
        .unwrap();
        let make = crate::sources::cli::Bin(PathBuf::from("make"));
        let env = [("PATH".to_string(), "/usr/bin:/bin".to_string())];
        let name = dir.file_name().unwrap().to_string_lossy().into_owned();
        let run = |target: &str| {
            let stop = AtomicBool::new(false);
            let out = Mutex::new(RunOut::default());
            let t = Instant::now();
            let got = run_thread(
                &make,
                &[target.to_string()],
                &env,
                Some(&dir),
                &stop,
                &out,
                RunKind::Make,
                "make - x: t",
            );
            assert!(t.elapsed() < Duration::from_secs(10), "{target} hung");
            let super::super::Payload::Ran { status, .. } = got else {
                panic!("a run's end")
            };
            (status, out.into_inner().unwrap())
        };
        let (status, o) = run("test");
        assert_eq!(texts(&o), [format!("in-{name}").as_str()]);
        assert!(
            o.ok && status.starts_with("make - x: t: done · "),
            "{status}"
        );
        let (_, o) = run("ask");
        assert_eq!(texts(&o), ["stdin-eof"]);
        let (status, o) = run("bad");
        assert!(!o.ok);
        // make's own last word, after the recipe's `oops`.
        assert!(
            status.starts_with("make - x: t: exit 2 · ") && status.ends_with("Error 3"),
            "{status}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn times_read_in_seconds_minutes_or_hours() {
        assert_eq!(took(Duration::from_millis(1200)), "1.2 s");
        assert_eq!(took(Duration::from_secs(185)), "3 m 5 s");
        assert_eq!(took(Duration::from_secs(3840)), "1 h 4 m");
        assert_eq!(short(Duration::from_secs(185)), "3 m");
    }

    #[test]
    fn the_launch_path_is_the_setting_or_the_tool_dirs_that_exist() {
        assert_eq!(launch_path(" /x:/y ", None, "/usr/bin"), "/x:/y");
        let home = std::env::temp_dir().join(format!("pluck-issei-path-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        for d in [
            ".local/bin",
            ".nvm/versions/node/v18.12.0/bin",
            ".nvm/versions/node/v24.15.0/bin",
            ".nvm/versions/node/v16.18.0/bin",
            ".nvm/alias",
        ] {
            std::fs::create_dir_all(home.join(d)).unwrap();
        }
        let h = home.to_string_lossy().into_owned();
        let p = launch_path("", Some(&home), "/usr/bin:/bin");
        let dirs: Vec<&str> = p.split(':').collect();
        assert_eq!(dirs[0], format!("{h}/.local/bin"));
        assert_eq!(
            dirs[1],
            format!("{h}/.nvm/versions/node/v24.15.0/bin"),
            "the newest"
        );
        assert!(!p.contains(".cargo"), "a dir that is not there is left out");
        assert!(p.ends_with("/usr/bin:/bin"));
        std::fs::write(home.join(".nvm/alias/default"), "18\n").unwrap();
        assert!(
            launch_path("", Some(&home), "").contains("v18.12.0"),
            "the default"
        );
        let _ = std::fs::remove_dir_all(&home);
    }
}
