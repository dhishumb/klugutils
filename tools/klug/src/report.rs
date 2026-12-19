//! `klug report [--file PATH]`: one screenful about this machine, made to
//! be photographed or pasted to whoever is helping.
//!
//! Read-only and safe at any time: it never prompts, opens no dialog,
//! starts nothing and stops nothing, and each question is bounded (the
//! probe's). It never prints a secret, key material or the environment.
//! A product's store is asked about only with that product's own status
//! command where it reads no key with dialogs on: `ply store status` only
//! of a plyd running the installed build (any ply command starts a plyd
//! that isn't running, and makes one of another build switch or exit),
//! `ermine store status` and `yoink store status` (headless: no Keychain
//! dialog); on Linux only while the login keyring is unlocked (a read of
//! a locked one would bring up its dialog). Kludge, Issei, Pluck and
//! Tatami have no such command (Issei's `store check` can create a key),
//! so none is run.

use std::io::Write;
use std::path::{Path, PathBuf};

use crate::Ctx;
use crate::keyring;
use crate::layout;
use crate::live::{self, Info, git};
use crate::manifest::{Manifest, Tenant};
use crate::privacy;
use crate::probe::Proc;
use crate::registry::Registry;
use crate::summary;
use crate::util::{Result, expand, hostname, local_stamp, now_secs, tilde, write_private};

/// How many lines of a failed product's log.
const LOG_LINES: usize = 15;
/// Longer lines are cut (a photo can't show them anyway).
const WIDTH: usize = 160;

/// `klug report [--file PATH]`.
pub fn command(ctx: &Ctx, out: &mut dyn Write, rest: &[String]) -> Result<i32> {
    let usage = "usage: klug report [--file PATH]";
    let mut file: Option<PathBuf> = None;
    let mut it = rest.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--file" => {
                let p = it.next().ok_or(usage)?;
                file = Some(expand(p, &ctx.home));
            }
            _ => return Err(usage.to_string()),
        }
    }
    let text = gather(ctx)?;
    write!(out, "{text}").map_err(|e| e.to_string())?;
    if let Some(p) = file {
        let p = if p.is_relative() {
            std::env::current_dir().map(|d| d.join(&p)).unwrap_or(p)
        } else {
            p
        };
        write_private(&p, text.as_bytes())?;
        writeln!(out, "written to {}", p.display()).map_err(|e| e.to_string())?;
    }
    Ok(0)
}

/// Cuts a line to [`WIDTH`] characters and drops terminal colours.
fn clean(line: &str) -> String {
    let mut s = String::new();
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            // CSI: ESC [ … final byte in @..~
            if chars.peek() == Some(&'[') {
                chars.next();
                for d in chars.by_ref() {
                    if ('@'..='~').contains(&d) {
                        break;
                    }
                }
            }
            continue;
        }
        if c == '\r' || (c.is_control() && c != '\t') {
            continue;
        }
        s.push(c);
    }
    if s.chars().count() > WIDTH {
        s = s.chars().take(WIDTH - 1).collect::<String>() + "…";
    }
    s
}

/// The whole report.
pub fn gather(ctx: &Ctx) -> Result<String> {
    let mut r: Vec<String> = Vec::new();
    r.push(format!(
        "klug report  {}  host {}",
        local_stamp(now_secs()),
        hostname()
    ));
    r.push(format!(
        "klug {}  checkout {}  {}",
        env!("CARGO_PKG_VERSION"),
        tilde(&ctx.repo, &ctx.home),
        checkout(ctx)
    ));
    r.push(format!(
        "os: {}",
        ctx.probe
            .os_version()
            .unwrap_or_else(|| format!("{} (version unknown)", ctx.os))
    ));
    let m = match Manifest::load(&ctx.repo) {
        Ok(m) => m,
        Err(e) => {
            r.push(format!("klug.toml: {e}"));
            return Ok(r.join("\n") + "\n");
        }
    };
    // Read-only: a machine klug never ran on has no registry.
    let reg = Registry::open_read(&ctx.klug_home).ok();
    let procs = ctx.probe.processes();
    let keyring_ok = ctx.os != "linux" || keyring::ready(&keyring::state(ctx));
    let privacy_rows = if ctx.os == "macos" && !layout::scratch(ctx) {
        privacy::rows(ctx, &m, &[]).unwrap_or_default()
    } else {
        Vec::new()
    };
    let (app_dir, _) = match &reg {
        Some(reg) => layout::app_dir(ctx, &m, reg),
        None => (expand("~/Applications", &ctx.home), "default"),
    };
    r.push("products:".to_string());
    for n in m.names() {
        let t = m.get(&n)?;
        let info = reg
            .as_ref()
            .and_then(|reg| Info::gather(ctx, reg, &n, t).ok());
        let installed = info
            .as_ref()
            .map(|i| i.installed.clone())
            .unwrap_or_else(|| live::installed_version(ctx, t));
        let selected = info
            .as_ref()
            .map(|i| i.selected)
            .unwrap_or_else(|| t.selected_by_default(&ctx.os));
        let state = info.as_ref().map(|i| i.state()).unwrap_or_else(|| {
            if installed.is_some() {
                "outside".to_string()
            } else {
                "never".to_string()
            }
        });
        if !selected && installed.is_none() {
            r.push(format!("  {n:<8} not selected, not installed"));
            continue;
        }
        r.push(format!(
            "  {n:<8} {}, installed {}, pin {}, state {state}",
            if selected { "selected" } else { "not selected" },
            installed.as_deref().unwrap_or("none"),
            t.pin()
        ));
        let mut second = vec![format!("data {}", data(ctx, &n))];
        let daemon = daemon(ctx, &n, t, &app_dir, procs.as_deref());
        if let Some(d) = &daemon {
            second.push(d.line.clone());
        }
        r.push(format!("           {}", second.join("  |  ")));
        let mut third = Vec::new();
        if ctx.os == "macos"
            && let Some(b) = t.binaries.first()
        {
            third.push(format!("signed {}", signed(ctx, t, b, &app_dir)));
        }
        if !t.privacy.is_empty() && ctx.os == "macos" {
            let p = privacy_rows
                .iter()
                .find(|row| row.tenant == n)
                .map(|row| row.state.words().to_string())
                .unwrap_or_else(|| "unknown".to_string());
            third.push(format!("privacy {p}"));
        }
        if let Some(s) = store(ctx, &n, t, daemon.as_ref(), keyring_ok, installed.is_some()) {
            third.push(format!("store {s}"));
        }
        if !third.is_empty() {
            r.push(format!("           {}", third.join("  |  ")));
        }
    }
    if ctx.os == "linux" {
        let k = keyring::state(ctx);
        let mut buf = Vec::new();
        let _ = keyring::report(ctx, &mut buf, &k);
        r.push("keyring (klug keyring --check):".to_string());
        r.extend(String::from_utf8_lossy(&buf).lines().map(str::to_string));
        r.push(if keyring::ready(&k) {
            "  ready: Login is unlocked".to_string()
        } else {
            format!("  not ready: {}", keyring::why(&k))
        });
    }
    last_run(ctx, reg.as_ref(), &mut r);
    Ok(r.into_iter()
        .map(|l| clean(&l))
        .collect::<Vec<_>>()
        .join("\n")
        + "\n")
}

/// `branch @ commit (clean | N changed)`.
fn checkout(ctx: &Ctx) -> String {
    let branch = git(ctx, &["symbolic-ref", "--quiet", "--short", "HEAD"])
        .unwrap_or_else(|_| "detached".to_string());
    let commit = git(ctx, &["rev-parse", "--short", "HEAD"]).unwrap_or_else(|_| "?".to_string());
    let dirty = match git(ctx, &["status", "--porcelain", "--untracked-files=no"]) {
        Ok(s) if s.is_empty() => "clean".to_string(),
        Ok(s) => format!("{} changed", s.lines().count()),
        Err(_) => "status unknown".to_string(),
    };
    format!("{branch} @ {commit} ({dirty})")
}

/// Its data folder, and whether it is the old or the new one.
fn data(ctx: &Ctx, n: &str) -> String {
    let Some(l) = layout::layout(ctx, n) else {
        return "-".to_string();
    };
    let old = l.present();
    match (l.new_exists(), old.is_empty()) {
        (true, true) => format!("{} (new)", tilde(&l.new, &ctx.home)),
        (false, false) => format!(
            "{} (old; moving it ended with klugutils tag last-migrate)",
            old.iter()
                .map(|p| tilde(p, &ctx.home))
                .collect::<Vec<_>>()
                .join(" + ")
        ),
        (true, false) => format!(
            "BOTH {} and {} (old and new)",
            old.iter()
                .map(|p| tilde(p, &ctx.home))
                .collect::<Vec<_>>()
                .join(" + "),
            tilde(&l.new, &ctx.home)
        ),
        (false, true) => "none yet".to_string(),
    }
}

/// A product's daemon, as seen.
struct Daemon {
    line: String,
    /// Its pid when it runs.
    pid: Option<u32>,
    /// Its executable.
    exe: PathBuf,
}

/// The daemon's executable: Ply's plyd beside ply, Kludge's server (the
/// kludge binary itself), klug.toml's `daemon` (Tatami, Pluck).
fn daemon_exe(ctx: &Ctx, n: &str, t: &Tenant, app_dir: &Path) -> Option<PathBuf> {
    let first = || t.binaries.first().map(|b| layout::path(ctx, b, app_dir));
    match n {
        "ply" => first().map(|p| p.with_file_name("plyd")),
        _ => t.daemon.as_ref().map(|d| layout::path(ctx, d, app_dir)),
    }
}

/// The processes running `exe` (macOS's `ps` names the path; Linux's only
/// the first 15 characters of the name).
fn running<'a>(procs: Option<&'a [Proc]>, exe: &Path, linux: bool) -> Vec<&'a Proc> {
    let path = exe.display().to_string();
    let name: String = exe
        .file_name()
        .map(|f| f.to_string_lossy().chars().take(15).collect())
        .unwrap_or_default();
    procs
        .unwrap_or_default()
        .iter()
        .filter(|p| p.exe == path || (linux && p.exe == name))
        .collect()
}

fn daemon(
    ctx: &Ctx,
    n: &str,
    t: &Tenant,
    app_dir: &Path,
    procs: Option<&[Proc]>,
) -> Option<Daemon> {
    if n == "kludge" {
        // Its server is the kludge binary itself: its own status (no key
        // read, never starts one).
        let bin = layout::path(ctx, t.binaries.first()?, app_dir);
        if !bin.exists() {
            return None;
        }
        let argv = vec![
            bin.display().to_string(),
            "server".to_string(),
            "status".to_string(),
        ];
        let said = ctx.probe.ask(&argv, &ctx.child_vars());
        let pid = said.as_deref().and_then(|s| {
            let rest = &s[s.find("running (pid ")? + 13..];
            rest[..rest.find(|c: char| !c.is_ascii_digit())?]
                .parse()
                .ok()
        });
        let since = pid.and_then(|p| procs?.iter().find(|x| x.pid == p).map(|x| x.started));
        let line = match (said.as_deref(), pid) {
            (_, Some(p)) => format!("server running (pid {p}{})", since_words(since)),
            (Some(s), None) if s.contains("not running") => "server not running".to_string(),
            _ => "server: no answer".to_string(),
        };
        return Some(Daemon {
            line,
            pid,
            exe: bin,
        });
    }
    let exe = daemon_exe(ctx, n, t, app_dir)?;
    let name = exe
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_default();
    let Some(ps) = procs else {
        return Some(Daemon {
            line: format!("{name}: can't list processes"),
            pid: None,
            exe,
        });
    };
    let found = running(Some(ps), &exe, ctx.os == "linux");
    let line = match found.as_slice() {
        [] => format!("{name} not running"),
        [p] => format!(
            "{name} running (pid {}{})",
            p.pid,
            since_words(Some(p.started))
        ),
        many => format!(
            "{name} running {} times (pids {})",
            many.len(),
            many.iter()
                .map(|p| p.pid.to_string())
                .collect::<Vec<_>>()
                .join(" ")
        ),
    };
    Some(Daemon {
        line,
        pid: (found.len() == 1).then(|| found[0].pid),
        exe,
    })
}

fn since_words(started: Option<i64>) -> String {
    match started {
        Some(s) if s > 0 => format!(", since {}", local_stamp(s)),
        _ => String::new(),
    }
}

/// What its first binary (and app, when it differs) is signed with.
fn signed(ctx: &Ctx, t: &Tenant, bin: &str, app_dir: &Path) -> String {
    let words = |s: Option<String>| match s.as_deref() {
        None => "unknown".to_string(),
        Some("adhoc") => "ad hoc".to_string(),
        Some(s) => s.to_string(),
    };
    let bin = layout::path(ctx, bin, app_dir);
    if !bin.exists() {
        return "- (not installed)".to_string();
    }
    let b = words(ctx.probe.signature(&bin));
    let app = t
        .apps
        .first()
        .map(|a| layout::path(ctx, a, app_dir))
        .filter(|a| a.exists())
        .map(|a| words(ctx.probe.signature(&a)));
    match app {
        Some(a) if a != b => format!("{b} (app: {a})"),
        _ => b,
    }
}

/// The store's state, from the product's own non-prompting status
/// command; None where there is none to run.
fn store(
    ctx: &Ctx,
    n: &str,
    t: &Tenant,
    d: Option<&Daemon>,
    keyring_ok: bool,
    installed: bool,
) -> Option<String> {
    if !installed {
        return None;
    }
    let bin = expand(t.binaries.first()?, &ctx.home);
    match n {
        "ply" => {
            let d = d?;
            let Some(pid) = d.pid else {
                return Some(if d.line.contains("not running") {
                    "not asked (plyd isn't running; asking would start it)".to_string()
                } else {
                    "not asked (no single plyd running)".to_string()
                });
            };
            if stale(&d.exe, pid) {
                return Some(
                    "not asked (the running plyd is older than the installed build; asking would make it switch or restart)"
                        .to_string(),
                );
            }
            let mut env = ctx.child_vars();
            env.extend(crate::install::session_env(ctx));
            Some(match ctx.probe.ply_store(&bin, "status", &env).as_deref() {
                Some(text) => first_with(text, "state:")
                    .map(|l| l.trim_start_matches("state:").trim().to_string())
                    .unwrap_or_else(|| "no state line".to_string()),
                None => "no answer".to_string(),
            })
        }
        "ermine" | "yoink" => {
            if !keyring_ok {
                return Some(
                    "not asked (the login keyring is locked; reading it would bring up its dialog)"
                        .to_string(),
                );
            }
            let argv = vec![
                bin.display().to_string(),
                "store".to_string(),
                "status".to_string(),
            ];
            Some(match ctx.probe.ask(&argv, &ctx.child_vars()) {
                Some(text) => first_with(&text, "key:")
                    .map(|l| {
                        // `key: <where>, service S, account A: <state>`
                        let state = l.rsplit(": ").next().unwrap_or(l);
                        format!("key {state}")
                    })
                    .unwrap_or_else(|| "no key line".to_string()),
                None => "no answer".to_string(),
            })
        }
        _ => None,
    }
}

fn first_with<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    text.lines().map(str::trim).find(|l| l.starts_with(prefix))
}

/// Whether Ply's installer counts `pid` as running a build older than the
/// installed one (`<bin>/.plyd.stale-pids`).
fn stale(plyd: &Path, pid: u32) -> bool {
    let list = plyd.with_file_name(".plyd.stale-pids");
    std::fs::read_to_string(list)
        .map(|t| t.lines().any(|l| l.trim() == pid.to_string()))
        .unwrap_or(false)
}

/// The newest run: what ran, what failed, its log and the end of the
/// failing product's log; then the last run's ending block.
fn last_run(ctx: &Ctx, reg: Option<&Registry>, r: &mut Vec<String>) {
    let runs = reg.and_then(|reg| reg.runs().ok()).unwrap_or_default();
    let Some(run) = runs.first() else {
        r.push("last run: none yet".to_string());
        return;
    };
    r.push(format!(
        "last run: {} `{}`  {}  {}",
        run.id,
        run.command,
        local_stamp(run.started),
        run.result.as_deref().unwrap_or("unfinished")
    ));
    let steps = reg
        .and_then(|reg| reg.steps(run.id).ok())
        .unwrap_or_default();
    let mut failed_log: Option<(String, PathBuf)> = None;
    for s in &steps {
        let log = s.log_path.as_deref().map(PathBuf::from);
        r.push(format!(
            "  {:<8} {} -> {}  {}{}",
            s.tenant,
            s.from_version.as_deref().unwrap_or("none"),
            s.to_version.as_deref().unwrap_or("none"),
            s.result,
            log.as_ref()
                .map(|l| format!("  log: {}", tilde(l, &ctx.home)))
                .unwrap_or_default()
        ));
        if s.result == "failed"
            && failed_log.is_none()
            && let Some(l) = log
        {
            failed_log = Some((s.tenant.clone(), l));
        }
    }
    if let Ok(text) = std::fs::read_to_string(summary::last_path(ctx)) {
        r.push("its ending:".to_string());
        r.extend(text.lines().map(|l| format!("  {l}")));
    }
    if let Some((n, log)) = failed_log {
        r.push(format!(
            "last {LOG_LINES} lines of {n}'s log ({}):",
            tilde(&log, &ctx.home)
        ));
        match std::fs::read_to_string(&log) {
            Ok(text) => {
                let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
                let from = lines.len().saturating_sub(LOG_LINES);
                r.extend(lines[from..].iter().map(|l| format!("  | {l}")));
            }
            Err(e) => r.push(format!("  can't read it: {e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::clean;

    #[test]
    fn colours_go_and_long_lines_are_cut() {
        assert_eq!(clean("\u{1b}[33m⚠\u{1b}[0m warn\r"), "⚠ warn");
        let long = "x".repeat(400);
        assert_eq!(clean(&long).chars().count(), 160);
    }
}
