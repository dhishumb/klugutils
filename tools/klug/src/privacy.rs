//! `klug privacy status [--json]` and `klug privacy fix [t…]` (macOS):
//! klug owns the products' privacy grants (docs/plans/grant-once.md,
//! design 4).
//!
//! A tenant with `privacy = ["accessibility"]` in klug.toml names its
//! daemon, the daemon's launchd job (its first agent), the client macOS
//! keeps the grant under (`privacy_id`) and the product's own question to
//! its daemon (`privacy_ask`: `tatami ping`, `pluck status`). Trust is
//! asked of the product, never read from TCC.db (which needs Full Disk
//! Access). Every touch of the system goes through the probe, so the tests
//! fake launchd, tccutil and Settings.
//!
//! `fix` restarts a daemon through launchd when launchd isn't what started
//! it (macOS charges a process's grant to whoever started it); when it is
//! still untrusted and a person is at the terminal, it drops macOS's row
//! for that one client (`tccutil reset Accessibility <id>`; never bare),
//! lets the daemon raise macOS's own prompt, opens Settings, says exactly
//! what to click and waits for the product to say it is trusted, saying how
//! long is left; Enter (the person switched it on) restarts the daemon
//! through launchd, since a running daemon may never see the switch (the
//! work Mac, 2026-12-02), and so does the end of the wait, once. A bare
//! binary's row may not reset (design 7): then it says to remove it with −
//! and add it again. An app's row resets by its bundle id, so no product
//! in an app ever needs the file picker.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;

use crate::Ctx;
use crate::Waited;
use crate::layout;
use crate::manifest::{Manifest, Tenant};
use crate::probe::Reset;
use crate::registry::Registry;
use crate::util::{Result, now_secs, tilde};

/// How long `fix` waits for the click, how often it asks, and how often it
/// says how long is left.
pub const WAIT: Duration = Duration::from_secs(180);
pub const EVERY: Duration = Duration::from_secs(2);
pub const TELL_EVERY: Duration = Duration::from_secs(30);
/// How long a daemon gets to come up after a restart.
pub const UP: Duration = Duration::from_secs(10);

fn w(e: std::io::Error) -> String {
    e.to_string()
}

/// Where a product's grant stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum State {
    /// Its launchd-started daemon says it is trusted.
    Trusted,
    /// Its launchd-started daemon says it is not.
    Untrusted,
    /// Its daemon runs, but launchd didn't start it: whatever it says is
    /// its starter's grant (a terminal's), not its own.
    OutsideLaunchd,
    NotRunning,
    NotInstalled,
    /// It runs but its answer names no grant (an older build).
    Unknown,
}

impl State {
    pub fn words(self) -> &'static str {
        match self {
            State::Trusted => "trusted",
            State::Untrusted => "NOT trusted",
            State::OutsideLaunchd => "outside launchd",
            State::NotRunning => "not running",
            State::NotInstalled => "not installed",
            State::Unknown => "unknown",
        }
    }
}

/// One product's grant, as `status --json` prints it (the field order is
/// the JSON's).
#[derive(Clone, Debug, Serialize)]
pub struct Row {
    pub tenant: String,
    pub grant: String,
    pub state: State,
    /// What the product said: None when it said nothing about it.
    pub trusted: Option<bool>,
    /// Whether launchd's job runs this daemon; None when it can't be told.
    pub launchd: Option<bool>,
    pub pid: Option<u32>,
    pub job: String,
    pub job_pid: Option<u32>,
    pub signed: Option<String>,
    pub id: String,
    pub daemon: String,
    pub note: Option<String>,
    /// What the product said, for the line that confirms a grant.
    #[serde(skip)]
    pub answer: Option<String>,
}

/// A `privacy` tenant, its paths resolved.
pub struct Target<'a> {
    pub name: String,
    pub tenant: &'a Tenant,
    /// `daemon`, or `old_daemon` while `daemon` is not installed.
    pub daemon: PathBuf,
    /// `old_daemon`, when klug.toml names one.
    pub old_daemon: Option<PathBuf>,
    pub label: String,
    pub id: String,
    pub ask: Vec<String>,
    pub logs: Vec<PathBuf>,
}

impl Target<'_> {
    /// What System Settings lists: an app's name, else the binary's.
    pub fn display(&self) -> String {
        match app_of(&self.daemon) {
            Some(app) => app
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default(),
            None => self
                .daemon
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default(),
        }
    }

    /// What to add with + in Settings: the app, else the binary.
    pub fn add_path(&self, home: &Path) -> String {
        tilde(&app_of(&self.daemon).unwrap_or(self.daemon.clone()), home)
    }

    /// The product's question as a person would type it (`tatami ping`).
    pub fn ask_shown(&self) -> String {
        self.ask
            .iter()
            .enumerate()
            .map(|(i, a)| {
                if i == 0 {
                    Path::new(a)
                        .file_name()
                        .map(|f| f.to_string_lossy().into_owned())
                        .unwrap_or_else(|| a.clone())
                } else {
                    a.clone()
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// The daemon klug checks: `daemon` when it is installed, else
/// `old_daemon` when that is (a Mac on the layout from before).
fn pick_daemon(daemon: PathBuf, old: Option<&PathBuf>) -> PathBuf {
    match old {
        Some(o) if !daemon.exists() && o.exists() => o.clone(),
        _ => daemon,
    }
}

/// The `.app` a path is inside of.
fn app_of(p: &Path) -> Option<PathBuf> {
    let mut at = p.to_path_buf();
    loop {
        if at.extension().is_some_and(|e| e == "app") {
            return Some(at);
        }
        if !at.pop() {
            return None;
        }
    }
}

/// The `privacy` tenants, in klug.toml's order; only `only` when given
/// (any other name is an error).
pub fn targets<'a>(
    ctx: &Ctx,
    m: &'a Manifest,
    reg: &Registry,
    only: &[String],
) -> Result<Vec<Target<'a>>> {
    for n in only {
        if m.get(n)?.privacy.is_empty() {
            return Err(format!(
                "{n} needs no privacy grant (no `privacy` in klug.toml)"
            ));
        }
    }
    let (app_dir, _) = layout::app_dir(ctx, m, reg);
    let mut v = Vec::new();
    for n in m.names() {
        let t = m.get(&n)?;
        if t.privacy.is_empty() || (!only.is_empty() && !only.contains(&n)) {
            continue;
        }
        let mut ask = t.privacy_ask.clone();
        if let Some(first) = ask.first_mut() {
            *first = layout::path(ctx, first, &app_dir).display().to_string();
        }
        let old_daemon = t
            .old_daemon
            .as_deref()
            .map(|o| layout::path(ctx, o, &app_dir));
        v.push(Target {
            name: n.clone(),
            tenant: t,
            daemon: pick_daemon(
                layout::path(ctx, t.daemon.as_deref().unwrap_or(""), &app_dir),
                old_daemon.as_ref(),
            ),
            old_daemon,
            label: t.agents.first().cloned().unwrap_or_default(),
            id: t.privacy_id.clone().unwrap_or_default(),
            ask,
            logs: t
                .logs
                .iter()
                .map(|l| layout::path(ctx, l, &app_dir))
                .collect(),
        });
    }
    Ok(v)
}

/// What an answer says about Accessibility: `Accessibility granted`,
/// `accessibility: trusted` true; `NOT granted`, `not trusted` false; the
/// first mention that says either. None when none does.
pub fn parse_trust(text: &str) -> Option<bool> {
    let lower = text.to_ascii_lowercase();
    let mut from = 0;
    while let Some(i) = lower[from..].find("accessibility") {
        let rest = lower[from + i + "accessibility".len()..].trim_start_matches([':', ' ']);
        for (word, yes) in [
            ("granted", true),
            ("trusted", true),
            ("not granted", false),
            ("not trusted", false),
        ] {
            if rest.starts_with(word) {
                return Some(yes);
            }
        }
        from += i + 1;
    }
    None
}

/// A `pid N` line in an answer (`pluck status`).
pub fn parse_pid(text: &str) -> Option<u32> {
    text.lines()
        .find_map(|l| l.trim().strip_prefix("pid ")?.trim().parse().ok())
}

/// The last line of `logs` that says something about Accessibility.
fn log_hint(logs: &[PathBuf]) -> Option<String> {
    let mut last = None;
    for l in logs {
        let Ok(text) = std::fs::read_to_string(l) else {
            continue;
        };
        if let Some(line) = text.lines().rev().find(|l| parse_trust(l).is_some()) {
            last = Some(line.chars().take(160).collect::<String>());
        }
    }
    last
}

/// Asks the product and launchd where `t`'s grant stands.
pub fn check(ctx: &Ctx, t: &Target) -> Row {
    let mut row = Row {
        tenant: t.name.clone(),
        grant: t.tenant.privacy.join(", "),
        state: State::NotInstalled,
        trusted: None,
        launchd: None,
        pid: None,
        job: t.label.clone(),
        job_pid: None,
        signed: None,
        id: t.id.clone(),
        daemon: tilde(&t.daemon, &ctx.home),
        note: None,
        answer: None,
    };
    if !t.daemon.exists() {
        return row;
    }
    row.signed = ctx.probe.signature(&t.daemon);
    let answer = ctx.probe.ask(&t.ask, &ctx.env);
    row.trusted = answer.as_deref().and_then(parse_trust);
    let job = ctx.probe.launchd_job(&t.label);
    row.job_pid = job.as_ref().and_then(|j| j.pid);
    let said = answer.as_deref().and_then(parse_pid);
    // launchd may still run the old path (a link into the app now) until
    // its agent is loaded again: that daemon is this product's too.
    let exes: Vec<String> = std::iter::once(&t.daemon)
        .chain(t.old_daemon.as_ref())
        .map(|p| p.display().to_string())
        .collect();
    row.pid = said.or_else(|| match ctx.probe.processes() {
        Some(ps) => {
            let pids: Vec<u32> = ps
                .iter()
                .filter(|p| exes.contains(&p.exe))
                .map(|p| p.pid)
                .collect();
            match row.job_pid {
                Some(j) if pids.contains(&j) => Some(j),
                _ => pids.first().copied(),
            }
        }
        // Can't list processes: launchd's word for it.
        None => row.job_pid,
    });
    row.launchd = row.pid.map(|p| row.job_pid == Some(p));
    let running = answer.is_some() || row.pid.is_some();
    row.state = if !running {
        State::NotRunning
    } else if row.launchd == Some(false) {
        State::OutsideLaunchd
    } else {
        match row.trusted {
            Some(true) => State::Trusted,
            Some(false) => State::Untrusted,
            None => State::Unknown,
        }
    };
    if row.state == State::Unknown {
        let shown = t.ask_shown();
        let mut note = if answer.is_some() {
            format!(
                "`{shown}` names no Accessibility state (an older build that doesn't report it)"
            )
        } else {
            format!("it runs, but `{shown}` gave no answer")
        };
        if let Some(h) = log_hint(&t.logs) {
            note.push_str(&format!("; its log last said: {h}"));
        }
        row.note = Some(note);
    }
    row.answer = answer;
    row
}

/// Every `privacy` tenant's row (only `only` when given).
pub fn rows(ctx: &Ctx, m: &Manifest, only: &[String]) -> Result<Vec<Row>> {
    let reg = Registry::open_read(&ctx.klug_home)?;
    Ok(targets(ctx, m, &reg, only)?
        .iter()
        .map(|t| check(ctx, t))
        .collect())
}

/// `klug privacy …`.
pub fn command(ctx: &Ctx, out: &mut dyn Write, rest: &[String]) -> Result<i32> {
    let usage = "usage: klug privacy status [--json] | klug privacy fix [t...]";
    match rest.split_first() {
        Some((s, args)) if s == "status" => {
            let (fl, names) = crate::flags(args, &["--json"])?;
            if !names.is_empty() {
                return Err(usage.to_string());
            }
            status(ctx, out, !fl.is_empty())
        }
        Some((f, args)) if f == "fix" => {
            let names = crate::flags(args, &[])?.1;
            fix(ctx, out, &names)
        }
        _ => Err(usage.to_string()),
    }
}

/// Why nothing is checked here, if so.
fn not_here(ctx: &Ctx) -> Option<String> {
    if ctx.os != "macos" {
        return Some(format!(
            "privacy grants are macOS's; nothing to check on {}",
            ctx.os
        ));
    }
    if layout::scratch(ctx) {
        return Some(
            "KLUG_SCRATCH=1: scratch installs are signed ad hoc and run no daemon; nothing is checked, restarted or reset"
                .to_string(),
        );
    }
    None
}

/// `klug privacy status [--json]`: exit 0 when every installed product is
/// trusted, else 1.
pub fn status(ctx: &Ctx, out: &mut dyn Write, json: bool) -> Result<i32> {
    if let Some(why) = not_here(ctx) {
        if json {
            writeln!(out, "[]").map_err(w)?;
        } else {
            writeln!(out, "klug privacy: {why}").map_err(w)?;
        }
        return Ok(0);
    }
    let m = Manifest::load(&ctx.repo)?;
    let rows = rows(ctx, &m, &[])?;
    if json {
        let s = serde_json::to_string_pretty(&rows).map_err(|e| e.to_string())?;
        writeln!(out, "{s}").map_err(w)?;
    } else {
        print_rows(out, &rows)?;
        ply_lines(ctx, &m, out);
    }
    Ok(if all_trusted(&rows) { 0 } else { 1 })
}

/// Every installed one is trusted.
pub fn all_trusted(rows: &[Row]) -> bool {
    rows.iter()
        .all(|r| matches!(r.state, State::Trusted | State::NotInstalled))
}

fn launchd_words(r: &Row) -> String {
    match (r.launchd, r.pid, r.job_pid) {
        (Some(true), Some(p), _) => format!("yes (pid {p})"),
        (Some(false), Some(p), Some(j)) => format!("no (pid {p}; launchd's is {j})"),
        (Some(false), Some(p), None) => format!("no (pid {p}; launchd's job isn't running)"),
        _ => "-".to_string(),
    }
}

fn print_rows(out: &mut dyn Write, rows: &[Row]) -> Result<()> {
    if rows.is_empty() {
        writeln!(
            out,
            "klug privacy: no tenant in klug.toml needs a privacy grant"
        )
        .map_err(w)?;
        return Ok(());
    }
    writeln!(
        out,
        "{:<8} {:<14} {:<16} {:<34} signed",
        "tenant", "grant", "state", "started by launchd"
    )
    .map_err(w)?;
    for r in rows {
        writeln!(
            out,
            "{:<8} {:<14} {:<16} {:<34} {}",
            r.tenant,
            r.grant,
            r.state.words(),
            launchd_words(r),
            r.signed.as_deref().unwrap_or("-")
        )
        .map_err(w)?;
    }
    for r in rows {
        if let Some(n) = &r.note {
            writeln!(out, "  {}: {n}", r.tenant).map_err(w)?;
        }
    }
    let bad: Vec<&str> = rows
        .iter()
        .filter(|r| {
            !matches!(
                r.state,
                State::Trusted | State::NotInstalled | State::Unknown
            )
        })
        .map(|r| r.tenant.as_str())
        .collect();
    if !bad.is_empty() {
        writeln!(out, "`klug privacy fix` repairs {}", bad.join(", ")).map_err(w)?;
    }
    Ok(())
}

/// `klug privacy fix [t…]`: exit 0 when every one named (default: every
/// installed one) ends trusted.
pub fn fix(ctx: &Ctx, out: &mut dyn Write, only: &[String]) -> Result<i32> {
    if let Some(why) = not_here(ctx) {
        writeln!(out, "klug privacy fix: {why}").map_err(w)?;
        return Ok(if ctx.os == "macos" { 1 } else { 0 });
    }
    let m = Manifest::load(&ctx.repo)?;
    let reg = Registry::open_read(&ctx.klug_home)?;
    let ts = targets(ctx, &m, &reg, only)?;
    let mut ok = true;
    for t in &ts {
        ok &= fix_one(ctx, out, t)?;
    }
    Ok(if ok { 0 } else { 1 })
}

/// One product; whether it ends trusted (or isn't installed).
fn fix_one(ctx: &Ctx, out: &mut dyn Write, t: &Target) -> Result<bool> {
    let n = &t.name;
    let mut row = check(ctx, t);
    match row.state {
        State::Trusted => {
            old_row_note(ctx, out, t)?;
            writeln!(out, "{n}: Accessibility granted").map_err(w)?;
            return Ok(true);
        }
        State::NotInstalled => {
            writeln!(out, "{n}: not installed; nothing to fix").map_err(w)?;
            return Ok(true);
        }
        State::Unknown => {
            writeln!(
                out,
                "{n}: can't tell whether Accessibility is granted ({}); nothing reset",
                row.note.as_deref().unwrap_or("no answer")
            )
            .map_err(w)?;
            return Ok(false);
        }
        State::NotRunning | State::OutsideLaunchd => {
            // First the cheap repair: launchd starts it, so macOS checks
            // the daemon's own grant.
            if ctx.probe.launchd_job(&t.label).is_none() {
                writeln!(
                    out,
                    "{n}: {}; launchd has no job {} (its installer sets it up: `klug install {n}`)",
                    row.state.words(),
                    t.label
                )
                .map_err(w)?;
                return Ok(false);
            }
            if let Err(e) = ctx.probe.kickstart(&t.label) {
                writeln!(
                    out,
                    "{n}: {}; launchd could not restart it ({e})",
                    row.state.words()
                )
                .map_err(w)?;
                return Ok(false);
            }
            writeln!(
                out,
                "{n}: was {}; restarted through launchd ({})",
                row.state.words(),
                t.label
            )
            .map_err(w)?;
            row = wait_up(ctx, t);
            match row.state {
                State::Trusted => {
                    old_row_note(ctx, out, t)?;
                    writeln!(out, "{n}: Accessibility granted").map_err(w)?;
                    return Ok(true);
                }
                State::Untrusted => {}
                other => {
                    writeln!(
                        out,
                        "{n}: still {} after the restart{}",
                        other.words(),
                        row.note
                            .as_deref()
                            .map(|n| format!(" ({n})"))
                            .unwrap_or_default()
                    )
                    .map_err(w)?;
                    return Ok(false);
                }
            }
        }
        State::Untrusted => {}
    }
    grant(ctx, out, t)
}

/// After a restart: until the daemon answers under launchd, [`UP`] at most.
fn wait_up(ctx: &Ctx, t: &Target) -> Row {
    let step = Duration::from_secs(1);
    let mut row = check(ctx, t);
    let mut waited = Duration::ZERO;
    while !matches!(row.state, State::Trusted | State::Untrusted) && waited < UP {
        ctx.probe.sleep(step);
        waited += step;
        row = check(ctx, t);
    }
    row
}

/// The click: drop the stale row (its own identifier only), let the daemon
/// raise macOS's prompt, open Settings, say what to click, wait.
fn grant(ctx: &Ctx, out: &mut dyn Write, t: &Target) -> Result<bool> {
    let n = &t.name;
    if !ctx.answers.terminal() {
        writeln!(
            out,
            "{n}: Accessibility NOT granted; it needs one click: run `klug privacy fix {n}` at the terminal"
        )
        .map_err(w)?;
        return Ok(false);
    }
    let display = t.display();
    let app = app_of(&t.daemon);
    let mut reset = ctx.probe.tcc_reset("Accessibility", &t.id);
    // tccutil finds an app by its bundle id through LaunchServices, which
    // may never have seen one that launchd starts by its executable: tell
    // it about the app, and ask once more.
    if let (Reset::Unchanged(_), Some(a)) = (&reset, &app)
        && ctx.probe.register_app(a).is_ok()
    {
        reset = ctx.probe.tcc_reset("Accessibility", &t.id);
    }
    let changed = match reset {
        Reset::Done => {
            writeln!(
                out,
                "{n}: dropped macOS's old Accessibility row for {} (tccutil reset)",
                t.id
            )
            .map_err(w)?;
            true
        }
        Reset::Unchanged(why) => {
            let by_hand = if app.is_some() {
                "if one is there, it goes in System Settings"
            } else {
                "it has to go by hand"
            };
            writeln!(
                out,
                "{n}: tccutil could not drop its old row ({}); {by_hand}",
                why.lines().next().unwrap_or("")
            )
            .map_err(w)?;
            false
        }
    };
    // With the row gone, a daemon asks at start: macOS's own prompt. An
    // app asks even without a reset: macOS lists it once it has asked.
    if changed || app.is_some() {
        match ctx.probe.kickstart(&t.label) {
            Ok(()) => writeln!(
                out,
                "{n}: restarted through launchd, so it asks macOS for the grant"
            )
            .map_err(w)?,
            Err(e) => writeln!(out, "{n}: launchd could not restart it ({e})").map_err(w)?,
        }
    }
    let opened = ctx.probe.open_accessibility_settings().is_ok();
    let click = if changed {
        format!(
            "allow {display} when macOS asks, or switch {display} on in System Settings → Privacy & Security → Accessibility"
        )
    } else if app.is_some() {
        // No file picker for an app: removed, it asks again when restarted.
        format!(
            "switch {display} on in System Settings → Privacy & Security → Accessibility; if it is on already, select it, remove it with − and press Enter here (klug restarts {display}, and macOS asks again)"
        )
    } else {
        format!(
            "in System Settings → Privacy & Security → Accessibility, remove {display} with −, then add {} with +",
            t.add_path(&ctx.home)
        )
    };
    writeln!(
        out,
        "{n}: {click}{}",
        if opened { " (opened for you)" } else { "" }
    )
    .map_err(w)?;
    old_row_note(ctx, out, t)?;
    wait_for_grant(ctx, out, t, &click)
}

/// Waits for the grant, [`WAIT`] at most, asking the product every
/// [`EVERY`] and saying how long is left every [`TELL_EVERY`]. Enter at the
/// terminal (the person switched it on) restarts the daemon through
/// launchd so a fresh process asks macOS: on the work Mac (2026-12-02) the
/// list showed tatamid switched on while the running daemon said NOT
/// granted until it was restarted. The end of the wait does that once more
/// before giving up. Ctrl+C at any point leaves the daemon running under
/// launchd with nothing half done: it notices a later switch by itself.
fn wait_for_grant(ctx: &Ctx, out: &mut dyn Write, t: &Target, click: &str) -> Result<bool> {
    let n = &t.name;
    let display = t.display();
    let ask = t.ask_shown();
    writeln!(
        out,
        "  waiting up to {} minutes for {display} to be allowed (`{ask}` is asked every {} s).",
        WAIT.as_secs() / 60,
        EVERY.as_secs()
    )
    .map_err(w)?;
    writeln!(
        out,
        "  Press Enter once {display} is switched on: klug restarts it through launchd so macOS's answer is seen."
    )
    .map_err(w)?;
    writeln!(
        out,
        "  Ctrl+C is safe: {display} keeps running under launchd and notices the switch by itself; `klug privacy fix {n}` checks again."
    )
    .map_err(w)?;
    let _ = out.flush();
    let mut waited = Duration::ZERO;
    let mut told = Duration::ZERO;
    while waited < WAIT {
        let enter = match ctx.answers.line_within(EVERY) {
            Waited::Line(_) => true,
            Waited::TimedOut => false,
            Waited::Unsupported => {
                ctx.probe.sleep(EVERY);
                false
            }
        };
        waited += EVERY;
        let row = if enter {
            let row = restart_and_ask(ctx, out, t)?;
            if row.state != State::Trusted {
                writeln!(
                    out,
                    "{n}: still {} after the restart: {click}",
                    row.state.words()
                )
                .map_err(w)?;
            }
            row
        } else {
            check(ctx, t)
        };
        if row.state == State::Trusted {
            return granted(out, t, &row);
        }
        if waited >= told + TELL_EVERY && waited < WAIT {
            told = waited;
            let left = (WAIT - waited).as_secs();
            writeln!(
                out,
                "  {}:{:02} left: `{ask}` says {}; waiting for {display} to be switched on (Enter once it is; Ctrl+C is safe)",
                left / 60,
                left % 60,
                row.state.words()
            )
            .map_err(w)?;
            let _ = out.flush();
        }
    }
    // Switched on, but the running daemon never saw it: one restart.
    let row = restart_and_ask(ctx, out, t)?;
    if row.state == State::Trusted {
        return granted(out, t, &row);
    }
    writeln!(
        out,
        "{n}: still NOT granted after {} minutes: {click}; then `klug privacy fix {n}` again",
        WAIT.as_secs() / 60
    )
    .map_err(w)?;
    Ok(false)
}

/// Restarts the daemon through launchd and asks it again once it is up.
fn restart_and_ask(ctx: &Ctx, out: &mut dyn Write, t: &Target) -> Result<Row> {
    let n = &t.name;
    match ctx.probe.kickstart(&t.label) {
        Ok(()) => writeln!(
            out,
            "{n}: restarted {} through launchd ({}), so macOS's answer is read afresh",
            t.display(),
            t.label
        )
        .map_err(w)?,
        Err(e) => writeln!(out, "{n}: launchd could not restart it ({e})").map_err(w)?,
    }
    Ok(wait_up(ctx, t))
}

/// The grant confirmed by the product's own answer.
fn granted(out: &mut dyn Write, t: &Target, row: &Row) -> Result<bool> {
    if let Some(a) = row.answer.as_deref().and_then(|a| a.lines().next()) {
        writeln!(out, "  `{}`: {}", t.ask_shown(), a.trim()).map_err(w)?;
    }
    writeln!(out, "{}: Accessibility granted", t.name).map_err(w)?;
    Ok(true)
}

/// Once per Mac: the daemon moved into an app, and the bare binary it was
/// is kept beside its old place (its installer's `.<name>.prev`), so
/// System Settings may still list that binary: macOS kept its row by path,
/// which no reset reaches (grant-once.md design 7). Harmless; said once,
/// recorded in the registry. TCC.db is not read: Accessibility's rows are
/// in the system one, which needs Full Disk Access.
fn old_row_note(ctx: &Ctx, out: &mut dyn Write, t: &Target) -> Result<()> {
    let Some(old) = &t.old_daemon else {
        return Ok(());
    };
    if app_of(&t.daemon).is_none() || !kept_aside(old) {
        return Ok(());
    }
    let key = format!("privacy_old_row_{}", t.name);
    let reg = Registry::open(&ctx.klug_home).ok();
    if reg
        .as_ref()
        .is_some_and(|r| r.machine(&key).ok().flatten().is_some())
    {
        return Ok(());
    }
    let name = old
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_default();
    writeln!(
        out,
        "{}: System Settings may also list `{name}`: that is {} from before {} was an app. It is no longer used and harmless (even switched on); select it and press − to tidy up. (Said once.)",
        t.name,
        tilde(old, &ctx.home),
        t.display()
    )
    .map_err(w)?;
    if let Some(r) = reg {
        let _ = r.set_machine(&key, &now_secs().to_string());
    }
    Ok(())
}

/// A bare binary an installer kept beside `p` (`.<name>.prev`, `<name>.prev`).
fn kept_aside(p: &Path) -> bool {
    let (Some(dir), Some(name)) = (p.parent(), p.file_name()) else {
        return false;
    };
    let name = name.to_string_lossy();
    [format!(".{name}.prev"), format!("{name}.prev")]
        .iter()
        .any(|k| {
            dir.join(k)
                .symlink_metadata()
                .is_ok_and(|m| m.file_type().is_file())
        })
}

/// Ply (macOS, from 3.20.0): Ply asks macOS for nothing itself, but every
/// program in a pane asks as the process responsible for plyd. Once
/// Plyterm.app holds plyd, that is Plyterm, from the plyd the window
/// started responsible for itself (products/ply/crates/ply-gui/src/
/// spawn_plyd.rs, which writes `plyd.started` beside the socket). Once per
/// Mac: what to grant and what to tidy. Each time: a running plyd started
/// before that (its responsible process is still whatever started it, an
/// `exec` keeps it), with what makes it Plyterm's. Nothing is reset, and
/// nothing here fails a run: Ply has no answer to give about a grant.
pub fn ply_lines(ctx: &Ctx, m: &Manifest, out: &mut dyn Write) {
    let Ok(t) = m.get("ply") else {
        return;
    };
    let Ok(reg) = Registry::open(&ctx.klug_home) else {
        return;
    };
    let (app_dir, _) = layout::app_dir(ctx, m, &reg);
    let Some(app) = t
        .apps
        .iter()
        .map(|a| layout::path(ctx, a, &app_dir))
        .find(|a| a.file_name().is_some_and(|f| f == "Plyterm.app"))
    else {
        return;
    };
    let inside = app.join("Contents/MacOS/plyd");
    if !inside.is_file() {
        return; // the script app of 3.19 and before: nothing to say yet
    }
    let key = "privacy_ply_app";
    if reg.machine(key).ok().flatten().is_none() {
        let _ = writeln!(
            out,
            "privacy: ply: Ply is the app Plyterm now ({}, com.dhishumb.plyterm). Programs in Ply's panes ask macOS as Plyterm: grant Plyterm once what they ask for (Screen Recording, Accessibility, Automation, …) and it stays granted across updates. Old entries named Plyterm, ply or plyd no longer match: select each and press − in System Settings → Privacy & Security (or `tccutil reset All com.dhishumb.plyterm`, which resets Plyterm's entries only). (Said once.)",
            tilde(&app, &ctx.home)
        );
        let _ = reg.set_machine(key, &now_secs().to_string());
    }
    let bin = t
        .binaries
        .iter()
        .map(|b| layout::path(ctx, b, &app_dir))
        .find(|b| b.file_name().is_some_and(|f| f == "plyd"));
    let marker = t
        .sockets
        .iter()
        .map(|s| layout::path(ctx, s, &app_dir))
        .filter_map(|s| s.parent().map(|d| d.join("plyd.started")))
        .find_map(|f| std::fs::read_to_string(f).ok())
        .unwrap_or_default();
    let field = |k: &str| {
        marker
            .lines()
            .find_map(|l| l.strip_prefix(k).map(|v| v.trim().to_string()))
    };
    let (own_pid, own) = (
        field("pid ").and_then(|p| p.parse::<u32>().ok()),
        field("responsible ").as_deref() == Some("self"),
    );
    let Some(ps) = ctx.probe.processes() else {
        return;
    };
    for p in ps.iter().filter(|p| {
        let exe = Path::new(&p.exe);
        exe.file_name().is_some_and(|f| f == "plyd")
            && (exe.starts_with(&app) || bin.as_deref() == Some(exe))
    }) {
        if own && own_pid == Some(p.pid) {
            let _ = writeln!(
                out,
                "privacy: ply: plyd (pid {}) runs as Plyterm: what its panes ask macOS for is Plyterm's to grant",
                p.pid
            );
        } else {
            let _ = writeln!(
                out,
                "privacy: ply: plyd (pid {}) was started before Ply was the app Plyterm, so programs in its panes still ask macOS as whatever started it (a terminal, or a window long gone). From its next restart (`restart now` in Ply's palette, which ends its shells, or the next login) they ask as Plyterm; until then a grant to Plyterm may not reach them.",
                p.pid
            );
        }
    }
}

/// The end of `update`, `install` and `migrate`: one line when every
/// installed product is trusted; else `fix` for the others in the same
/// run. Nothing on Linux, under KLUG_SCRATCH=1, or when no installed
/// tenant needs a grant. Never fails the run.
pub fn after_run(ctx: &Ctx, out: &mut dyn Write) {
    if not_here(ctx).is_some() {
        return;
    }
    let Ok(m) = Manifest::load(&ctx.repo) else {
        return;
    };
    ply_lines(ctx, &m, out);
    let rows = match rows(ctx, &m, &[]) {
        Ok(r) => r,
        Err(e) => {
            let _ = writeln!(out, "privacy: could not check ({e})");
            return;
        }
    };
    let installed: Vec<&Row> = rows
        .iter()
        .filter(|r| r.state != State::NotInstalled)
        .collect();
    if installed.is_empty() {
        return;
    }
    let granted: Vec<&str> = installed
        .iter()
        .filter(|r| r.state == State::Trusted)
        .map(|r| r.tenant.as_str())
        .collect();
    if !granted.is_empty() {
        let _ = writeln!(
            out,
            "privacy: Accessibility granted: {}",
            granted.join(", ")
        );
        let names: Vec<String> = granted.iter().map(|g| g.to_string()).collect();
        if let Ok(reg) = Registry::open_read(&ctx.klug_home)
            && let Ok(ts) = targets(ctx, &m, &reg, &names)
        {
            for t in &ts {
                let _ = old_row_note(ctx, out, t);
            }
        }
    }
    // A product that can't say is not repaired: nothing is reset on a
    // guess (an older build that doesn't report its grant).
    for r in installed.iter().filter(|r| r.state == State::Unknown) {
        let _ = writeln!(
            out,
            "privacy: {}: can't tell whether Accessibility is granted ({}); nothing reset",
            r.tenant,
            r.note.as_deref().unwrap_or("no answer")
        );
    }
    let bad: Vec<String> = installed
        .iter()
        .filter(|r| !matches!(r.state, State::Trusted | State::Unknown))
        .map(|r| r.tenant.clone())
        .collect();
    if bad.is_empty() {
        return;
    }
    let _ = writeln!(
        out,
        "privacy: {}; fixing now",
        installed
            .iter()
            .filter(|r| bad.contains(&r.tenant))
            .map(|r| format!("{} {}", r.tenant, r.state.words()))
            .collect::<Vec<_>>()
            .join(", ")
    );
    // One at a time, so the run's ending names each one still untrusted.
    let mut left = Vec::new();
    for n in &bad {
        match fix(ctx, out, std::slice::from_ref(n)) {
            Ok(0) => {}
            Ok(_) => left.push(n.clone()),
            Err(e) => {
                let _ = writeln!(out, "privacy: {e}");
                left.push(n.clone());
            }
        }
    }
    if !left.is_empty() {
        let mut run = ctx.run.borrow_mut();
        for n in &left {
            run.need(&format!(
                "{n}: Accessibility is not granted; `./klug privacy fix {n}` at a terminal says what to click"
            ));
        }
        run.next(
            crate::summary::NEXT_PRIVACY,
            &format!("./klug privacy fix {}", left.join(" ")),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trust_answers() {
        assert_eq!(
            parse_trust(
                "pong: tatamid 1.6.2 (abdbabb7+), Accessibility granted, 2 windows on 4 workspaces"
            ),
            Some(true)
        );
        assert_eq!(
            parse_trust(
                "pong: tatamid 1.6.2, Accessibility NOT granted (System Settings → Privacy & Security → Accessibility → tatamid), 0 windows"
            ),
            Some(false)
        );
        assert_eq!(
            parse_trust("running\npid 1267\naccessibility granted\nversion 3.38.1\n"),
            Some(true)
        );
        assert_eq!(
            parse_trust(
                "2026-11-24 23:11:29.012 pluck: accessibility: NOT trusted — pastes will only reach the clipboard until Pluck is enabled in System Settings → Privacy & Security → Accessibility"
            ),
            Some(false)
        );
        assert_eq!(
            parse_trust("pluck: accessibility not trusted; copying only"),
            Some(false)
        );
        assert_eq!(parse_trust("pluck: accessibility: trusted"), Some(true));
        assert_eq!(parse_trust("running\npid 1267\nversion 3.37.0\n"), None);
        assert_eq!(parse_trust("Privacy & Security → Accessibility → x"), None);
    }

    #[test]
    fn pids_and_apps() {
        assert_eq!(parse_pid("running\npid 1267\nuptime 26m\n"), Some(1267));
        assert_eq!(parse_pid("pong: tatamid"), None);
        assert_eq!(
            app_of(Path::new("/Applications/Pluck.app/Contents/MacOS/pluck")),
            Some(PathBuf::from("/Applications/Pluck.app"))
        );
        assert_eq!(app_of(Path::new("/Users/u/.local/bin/tatamid")), None);
    }
}
