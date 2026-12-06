//! A running Ply that can't switch to a new build in place.
//!
//! Ply's installer switches a running plyd to the new build in place (same
//! pid, every shell kept). A plyd older than that, or already running a
//! build older than the last install, can't be: `--upgrade` (Linux) then
//! changes nothing, exits 75 and prints
//! one `klug-signal: ply-restart-needed pid=… shells=… why=…` line
//! (products/ply/scripts/install.sh, `klug_restart_signal`). klug reads
//! that line, never the prose around it.
//!
//! What klug does with it ([`handle`]): it says what is true (the shells
//! end, the sessions come back from disk), and at a terminal asks once,
//! default No. On a yes it does the whole thing itself, so its Keychain
//! grant reaches the new build (a restart done by hand outside klug left
//! the new build without one: `state: locked`, on the work Mac,
//! 2026-12-02):
//!
//! 1. `--upgrade` with `KLUG_PLY_RESTART=1` and the grant hook: the
//!    installer installs, has the new plyd read the session state's key
//!    (`check_new_build_key`) and touches nothing running; only after its
//!    `klug-signal: ply-key-ok` does klug stop anything. A build that
//!    can't read the key is taken back out by the installer;
//! 2. the restart, as Ply's palette `restart now` does it
//!    ([`crate::probe::Probe::ply_restart`]);
//! 3. plyd up again, bounded, and `ply store status` open (a locked store
//!    gets one `ply store unlock`);
//! 4. the caller runs the refused step again.
//!
//! klug never ends a shell without that typed yes: not at a terminal, on
//! a no, or when klug itself runs in one of Ply's shells (the restart
//! would end klug too), it stops with the way to do it under klug.

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::time::Duration;

use crate::Ctx;
use crate::grant::Grants;
use crate::install::{Exit, run_installer_exit, session_env};
use crate::layout;
use crate::manifest::{Manifest, Tenant};
use crate::probe::PlyRestart;
use crate::registry::Registry;
use crate::summary::{NEXT_FAILED, NEXT_PLY, Outcome as Said};
use crate::util::{Result, expand, tilde};

/// The installer's line when it waits for a daemon that can't switch.
pub const NEEDED: &str = "klug-signal: ply-restart-needed";
/// `--upgrade` under [`ENV`]: the new plyd read the state's key.
pub const KEY_OK: &str = "klug-signal: ply-key-ok";
/// `--upgrade` under [`ENV`]: it couldn't; `restored=1` when the previous
/// build is back.
pub const KEY_BAD: &str = "klug-signal: ply-key-unreadable";
/// Set for that `--upgrade`.
pub const ENV: &str = "KLUG_PLY_RESTART";

/// How long plyd gets to come back after the restart: a reopened window
/// starts it within a few seconds; `ply store status` starts it otherwise.
const UP_WINDOW: Duration = Duration::from_secs(15);
const UP_TRIES: u32 = 3;
const UP_EVERY: Duration = Duration::from_secs(5);

fn w(e: std::io::Error) -> String {
    e.to_string()
}

/// What the installer's line says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub pid: u32,
    /// The shells (pane processes) it holds, counted by the installer.
    pub shells: Option<u32>,
    pub why: String,
}

/// The last [`NEEDED`] line in `text`.
pub fn parse(text: &str) -> Option<Refusal> {
    let line = text
        .lines()
        .rev()
        .find_map(|l| l.trim().strip_prefix(NEEDED))?;
    let (fields, why) = match line.find(" why=") {
        Some(i) => (&line[..i], line[i + 5..].trim().to_string()),
        None => (line, String::new()),
    };
    let get = |k: &str| {
        fields
            .split_whitespace()
            .find_map(|f| f.strip_prefix(k)?.strip_prefix('='))
    };
    Some(Refusal {
        pid: get("pid")?.parse().ok().filter(|p| *p > 1)?,
        shells: get("shells").and_then(|s| s.parse().ok()),
        why,
    })
}

/// How long `log` is now: a run's own output starts there.
pub fn mark(log: &Path) -> u64 {
    std::fs::metadata(log).map(|m| m.len()).unwrap_or(0)
}

/// What was written to `log` since `from`.
pub fn since(log: &Path, from: u64) -> String {
    let Ok(mut f) = std::fs::File::open(log) else {
        return String::new();
    };
    if f.seek(SeekFrom::Start(from)).is_err() {
        return String::new();
    }
    let mut b = Vec::new();
    let _ = f.read_to_end(&mut b);
    String::from_utf8_lossy(&b).into_owned()
}

/// Ply's installer waited for a daemon that can't switch: exit 75 and the
/// line, in what it wrote to `log` since `from`.
pub fn refusal(name: &str, ran: &Result<Exit>, log: &Path, from: u64) -> Option<Refusal> {
    if name != "ply" || !matches!(ran, Ok(Exit::Waiting)) {
        return None;
    }
    parse(&since(log, from))
}

/// How [`handle`] ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The new build runs, its store open: run the refused step again.
    Restarted,
    /// Nothing was done (no, no terminal, inside Ply): Ply waits.
    Declined,
    /// It stopped part way: why, and what to do. Nothing more is run.
    Failed(String),
}

/// What [`handle`] needs from the step that was refused.
pub struct Step<'a> {
    pub m: &'a Manifest,
    pub reg: &'a Registry,
    pub t: &'a Tenant,
    /// products/ply.
    pub dir: &'a Path,
    /// Its log, appended to.
    pub log: &'a Path,
    /// The installer environment of the run (signing, grants).
    pub env: &'a [(String, String)],
    pub grants: Option<&'a Grants>,
    /// What installs the new build without moving anything (`--upgrade`).
    pub install: Vec<String>,
}

fn shells_words(r: &Refusal) -> String {
    match r.shells {
        Some(1) => "1 shell".to_string(),
        Some(n) => format!("{n} shells"),
        None => "its shells".to_string(),
    }
}

/// Explains, asks, and on a yes installs, proves, restarts and checks.
pub fn handle(ctx: &Ctx, out: &mut dyn Write, s: &Step, r: &Refusal) -> Result<Outcome> {
    let verb = ctx.run.borrow().verb().to_string();
    let again = format!("./klug {verb}");
    let shells = shells_words(r);
    writeln!(out).map_err(w)?;
    writeln!(
        out,
        "ply: the running Ply is too old to switch to the new build while it runs (plyd pid {}{}).",
        r.pid,
        if r.why.is_empty() {
            String::new()
        } else {
            format!(": {}", r.why)
        }
    )
    .map_err(w)?;
    writeln!(
        out,
        "  It holds {shells}. Restarting Ply ends the programs running in its panes;"
    )
    .map_err(w)?;
    writeln!(
        out,
        "  sessions, layouts and scrollback come back from disk."
    )
    .map_err(w)?;
    let declined = |out: &mut dyn Write, first: &str, how: &str| -> Result<Outcome> {
        writeln!(out, "  {first}").map_err(w)?;
        writeln!(
            out,
            "  Nothing was restarted; every shell keeps running, and Ply was not upgraded or moved."
        )
        .map_err(w)?;
        writeln!(out, "  To do it: {how}").map_err(w)?;
        let mut run = ctx.run.borrow_mut();
        run.product(
            "ply",
            Said::Waiting(format!(
                "the running Ply must restart (ends {shells}); not done"
            )),
        );
        run.need(&format!(
            "ply: a restart of Ply under klug (ends {shells}; sessions come back): {how}"
        ));
        run.next(
            NEXT_PLY,
            &format!("{again}   (at a terminal outside Ply; answer yes to restart Ply)"),
        );
        Ok(Outcome::Declined)
    };
    let how = format!("run `{again}` again at a terminal and answer yes.");
    if !ctx.answers.terminal() {
        return declined(
            out,
            "klug is not at a terminal, so it asks nothing and ends no shell.",
            &how,
        );
    }
    // klug in one of plyd's own shells would end with it, half way.
    match ctx.probe.ancestors() {
        Some(a) if a.contains(&r.pid) => {
            return declined(
                out,
                &format!(
                    "klug runs in one of Ply's own shells (under plyd {}), so a restart would end klug half way.",
                    r.pid
                ),
                &format!(
                    "open Terminal (not Plyterm), `cd {}`, run `{again}` and answer yes.",
                    tilde(&ctx.repo, &ctx.home)
                ),
            );
        }
        None => {
            return declined(
                out,
                "klug can't tell whether it runs in one of Ply's own shells (ps gave no answer).",
                &format!("run `{again}` again from Terminal (not Plyterm) and answer yes."),
            );
        }
        Some(_) => {}
    }
    if !ctx.confirm(out, &format!("Restart Ply now (ends {shells})?")) {
        return declined(out, "Not restarted (you said no).", &how);
    }
    restart(ctx, out, s, r, &again)
}

/// The yes: steps 1 to 3.
fn restart(ctx: &Ctx, out: &mut dyn Write, s: &Step, r: &Refusal, again: &str) -> Result<Outcome> {
    let (app_dir, _) = layout::app_dir(ctx, s.m, s.reg);
    let ply =
        s.t.binaries
            .first()
            .map(|b| layout::path(ctx, b, &app_dir))
            .unwrap_or_else(|| expand("~/.local/bin/ply", &ctx.home));
    let plyd = ply.with_file_name("plyd");
    let ply_shown = tilde(&ply, &ctx.home);
    let failed = |why: String, next: &str| -> Result<Outcome> {
        let mut run = ctx.run.borrow_mut();
        run.next(NEXT_FAILED, next);
        Ok(Outcome::Failed(why))
    };

    // 1. the new build, granted, and its proof
    writeln!(
        out,
        "ply: 1/3 installing the new build ({}){}; nothing running is touched",
        s.install.join(" "),
        if s.grants.is_some() {
            ", with its Keychain grant"
        } else if ctx.os == "macos" && !layout::scratch(ctx) {
            " (no Keychain grant this run: if macOS asks for Ply's key, Always Allow)"
        } else {
            ""
        }
    )
    .map_err(w)?;
    out.flush().map_err(w)?;
    if let Ok(mut f) = std::fs::OpenOptions::new().append(true).open(s.log) {
        let _ = writeln!(f, "\n== klug: Ply restart, step 1: {}", s.install.join(" "));
    }
    let from = mark(s.log);
    let mut env = s.env.to_vec();
    env.push((ENV.to_string(), "1".to_string()));
    if let Some(g) = s.grants {
        g.enter(ctx, "ply", s.t);
    }
    let ran = run_installer_exit(ctx, s.dir, &s.install, s.log, &env);
    if let Some(g) = s.grants {
        g.leave(ctx, out);
    }
    let said = since(s.log, from);
    let has = |m: &str| said.lines().any(|l| l.trim().starts_with(m));
    let log = tilde(s.log, &ctx.home);
    if has(KEY_BAD) {
        let restored = said
            .lines()
            .any(|l| l.trim().starts_with(KEY_BAD) && l.contains("restored=1"));
        return failed(
            format!(
                "the new plyd can't read the session state's key, so nothing was restarted; every shell still runs{} (log: {log})",
                if restored {
                    ", and the previous build is back"
                } else {
                    ""
                }
            ),
            &format!(
                "{again}   (at a terminal: type your login keychain password when klug asks, or Always Allow when macOS asks)"
            ),
        );
    }
    match ran {
        Ok(Exit::Ok) if has(KEY_OK) => {}
        Ok(Exit::Ok) => {
            return failed(
                format!(
                    "its installer didn't say the new plyd reads the session state's key, so nothing was restarted (log: {log})"
                ),
                &format!("{again}   (after reading Ply's log)"),
            );
        }
        Ok(_) => {
            return failed(
                format!("the new build did not install, so nothing was restarted (log: {log})"),
                &format!("{again}   (after reading Ply's log)"),
            );
        }
        Err(e) => {
            return failed(
                format!("its installer did not run ({e}), so nothing was restarted"),
                &format!("{again}   (once that is fixed)"),
            );
        }
    }
    writeln!(
        out,
        "  ok: the new build is installed and its plyd reads the session state's key"
    )
    .map_err(w)?;

    // 2. the restart, as `restart now` does it
    writeln!(
        out,
        "ply: 2/3 restarting Ply: its windows close, plyd {} saves and stops, Plyterm opens again",
        r.pid
    )
    .map_err(w)?;
    out.flush().map_err(w)?;
    let mut session = ctx.child_vars();
    session.extend(session_env(ctx));
    let app = s.t.apps.first().map(|a| layout::path(ctx, a, &app_dir));
    let done = ctx.probe.ply_restart(&PlyRestart {
        ply: ply.clone(),
        plyd: plyd.clone(),
        pid: r.pid,
        app,
        env: session.clone(),
        scratch: layout::scratch(ctx),
    });
    let done = match done {
        Ok(d) => d,
        Err(e) => {
            return failed(
                format!(
                    "the restart stopped: {e}. Its shells may still run; opening Plyterm gets back to them"
                ),
                &format!("{again}   (once plyd {} is gone: `ps -p {}`)", r.pid, r.pid),
            );
        }
    };
    writeln!(
        out,
        "  plyd {} stopped (its sessions saved); {} window{} closed{}",
        r.pid,
        done.windows,
        if done.windows == 1 { "" } else { "s" },
        if done.relaunched {
            ", Plyterm opened again"
        } else {
            ""
        }
    )
    .map_err(w)?;

    // 3. up again, the store open
    writeln!(
        out,
        "ply: 3/3 waiting for plyd to come back and open the sessions"
    )
    .map_err(w)?;
    out.flush().map_err(w)?;
    let data = layout::layout(ctx, "ply")
        .map(|l| {
            if l.new_exists() {
                l.new
            } else {
                l.old.first().map(|o| o.path.clone()).unwrap_or(l.new)
            }
        })
        .map(|p| tilde(&p, &ctx.home))
        .unwrap_or_else(|| "Ply's folder".to_string());
    let Some(status) = wait_up(ctx, &ply, &plyd, r.pid, done.relaunched, &session) else {
        return failed(
            format!(
                "plyd did not come back after the restart; the sessions are safe on disk in {data}"
            ),
            &format!("open Plyterm (or run {ply_shown}), then {again}"),
        );
    };
    match Store::of(&status) {
        Store::Open(what) => {
            writeln!(out, "  ok: plyd is up; the session state is open ({what})").map_err(w)?
        }
        Store::Unknown(line) => {
            writeln!(out, "  plyd is up; `ply store status` said: {line}").map_err(w)?
        }
        Store::Locked(why) => {
            writeln!(
                out,
                "  plyd is up, but the session state is locked ({why}); running `{ply_shown} store unlock` once"
            )
            .map_err(w)?;
            out.flush().map_err(w)?;
            let _ = ctx.probe.ply_store(&ply, "unlock", &session);
            match ctx
                .probe
                .ply_store(&ply, "status", &session)
                .as_deref()
                .map(Store::of)
            {
                Some(Store::Open(what)) => {
                    writeln!(out, "  ok: the session state is open ({what})").map_err(w)?
                }
                _ => {
                    return failed(
                        format!(
                            "Ply restarted on the new build, but its session state is still locked; the sessions are safe on disk in {data}"
                        ),
                        &format!(
                            "{ply_shown} store unlock   (macOS may ask: Always Allow; then {again})"
                        ),
                    );
                }
            }
        }
    }
    writeln!(out, "ply: restarted on the new build").map_err(w)?;
    Ok(Outcome::Restarted)
}

/// `ply store status`'s first line.
#[derive(Debug, PartialEq, Eq)]
enum Store {
    Open(String),
    Locked(String),
    Unknown(String),
}

impl Store {
    fn of(text: &str) -> Store {
        let line = text
            .lines()
            .map(str::trim)
            .find(|l| l.starts_with("state:"))
            .unwrap_or_else(|| text.lines().next().unwrap_or("no answer").trim());
        if let Some(rest) = line.strip_prefix("state: open") {
            return Store::Open(rest.trim_start_matches([',', ' ']).to_string());
        }
        if let Some(rest) = line.strip_prefix("state: locked") {
            return Store::Locked(rest.trim_start_matches([':', ' ']).to_string());
        }
        Store::Unknown(line.to_string())
    }
}

/// plyd back: a reopened window starts it, so a new plyd is waited for
/// first; then `ply store status` answers (and starts one when none runs,
/// as every ply command does). Its output, or None when it never came.
fn wait_up(
    ctx: &Ctx,
    ply: &Path,
    plyd: &Path,
    old: u32,
    relaunched: bool,
    env: &[(String, String)],
) -> Option<String> {
    if relaunched {
        let step = Duration::from_secs(1);
        let mut waited = Duration::ZERO;
        while !new_plyd(ctx, plyd, old) && waited < UP_WINDOW {
            ctx.probe.sleep(step);
            waited += step;
        }
    }
    for i in 0..UP_TRIES {
        if let Some(t) = ctx.probe.ply_store(ply, "status", env) {
            return Some(t);
        }
        if i + 1 < UP_TRIES {
            ctx.probe.sleep(UP_EVERY);
        }
    }
    None
}

/// A plyd other than `old` runs (macOS's `ps` names its path, Linux's only
/// its name).
fn new_plyd(ctx: &Ctx, plyd: &Path, old: u32) -> bool {
    let real = plyd.canonicalize().ok();
    ctx.probe.processes().is_some_and(|ps| {
        ps.iter()
            .any(|p| p.pid != old && is_plyd(&p.exe, plyd, real.as_deref()))
    })
}

/// Whether a process started as `exe` runs the installed `plyd` (`real`:
/// where its link leads). From Ply 3.20.0 on macOS, `~/.local/bin/plyd`
/// is a link into Plyterm.app, and the reopened app's window starts the
/// plyd beside its own executable, by that path.
fn is_plyd(exe: &str, plyd: &Path, real: Option<&Path>) -> bool {
    exe == "plyd" || Path::new(exe) == plyd || real.is_some_and(|r| Path::new(exe) == r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_apps_plyd_is_the_installed_one() {
        let bin = Path::new("/Users/u/.local/bin/plyd");
        let app = Path::new("/Applications/Plyterm.app/Contents/MacOS/plyd");
        assert!(is_plyd("/Users/u/.local/bin/plyd", bin, Some(app)));
        assert!(is_plyd(
            "/Applications/Plyterm.app/Contents/MacOS/plyd",
            bin,
            Some(app)
        ));
        assert!(is_plyd("plyd", bin, None));
        assert!(!is_plyd(
            "/Applications/Plyterm.app/Contents/MacOS/plyd",
            bin,
            None
        ));
        assert!(!is_plyd("/tmp/target/debug/plyd", bin, Some(app)));
    }

    #[test]
    fn the_installers_line_is_read_and_prose_is_not() {
        let text = "⚠ --migrate: the running plyd (pid 2098) can't switch\n  klug says…\nklug-signal: ply-restart-needed pid=2098 shells=7 why=plyd 1.9.0 predates switching in place (2.0.0)\n";
        assert_eq!(
            parse(text),
            Some(Refusal {
                pid: 2098,
                shells: Some(7),
                why: "plyd 1.9.0 predates switching in place (2.0.0)".to_string()
            })
        );
        // Prose alone is never a signal.
        assert_eq!(
            parse("--migrate: the running plyd (pid 2098) can't switch to a new build in place"),
            None
        );
        // No pid, or a nonsense one: nothing to restart.
        assert_eq!(parse("klug-signal: ply-restart-needed shells=2"), None);
        assert_eq!(parse("klug-signal: ply-restart-needed pid=1"), None);
        // The last line wins; an unknown count is unknown.
        let two = "klug-signal: ply-restart-needed pid=5 shells=1 why=a\nklug-signal: ply-restart-needed pid=6 why=b c\n";
        assert_eq!(
            parse(two),
            Some(Refusal {
                pid: 6,
                shells: None,
                why: "b c".to_string()
            })
        );
    }

    #[test]
    fn store_status_lines() {
        assert_eq!(
            Store::of(
                "state: open, 12 sessions (/h/.ply/state.db)\nkey: keychain, account db-key\n"
            ),
            Store::Open("12 sessions (/h/.ply/state.db)".to_string())
        );
        assert_eq!(
            Store::of("state: locked: the key isn't readable\n"),
            Store::Locked("the key isn't readable".to_string())
        );
        assert!(matches!(Store::of("plyd 1.2"), Store::Unknown(_)));
    }

    #[test]
    fn only_a_waiting_ply_with_the_line_is_a_refusal() {
        let dir = std::env::temp_dir().join(format!("klug-plyr-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("ply.log");
        std::fs::write(
            &log,
            "klug-signal: ply-restart-needed pid=9 shells=2 why=x\n",
        )
        .unwrap();
        let from = mark(&log);
        // An old line before this run's start is not this run's.
        assert_eq!(refusal("ply", &Ok(Exit::Waiting), &log, from), None);
        assert!(refusal("ply", &Ok(Exit::Waiting), &log, 0).is_some());
        assert_eq!(refusal("ply", &Ok(Exit::Failed), &log, 0), None);
        assert_eq!(refusal("tatami", &Ok(Exit::Waiting), &log, 0), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
