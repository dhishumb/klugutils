//! The shell integration (`earwig install --shell-only`, `earwig
//! uninstall --shell-only`) and the shared proxy's toggle (`earwig proxy
//! on|off|status`). No sudo anywhere here.

use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use earwig_core::proxy::rc::{self, RcChange, RcEnv, RcStatus};
use earwig_core::proxy::shared::{self, StopOutcome};
use earwig_core::proxy::shell::Shell;
use serde_json::json;

use super::{fail, print_json};
use crate::ProxyArgs;

/// The log of the background proxy `earwig proxy on` starts.
const BACKGROUND_LOG: &str = "shared-proxy.log";

fn rc_env() -> Result<RcEnv, String> {
    RcEnv::from_env().ok_or_else(|| "$HOME is not set; cannot find your shell's rc file".into())
}

/// The rc files for `shells` (default: zsh, and bash when ~/.bashrc
/// exists).
fn targets(env: &RcEnv, shells: &[Shell]) -> Vec<(Shell, PathBuf)> {
    let list = if shells.is_empty() {
        env.default_shells()
    } else {
        let mut v = shells.to_vec();
        v.dedup();
        v
    };
    list.into_iter().map(|s| (s, env.rc_path(s))).collect()
}

/// Every rc file earwig may have written (for status and removal).
fn all_targets(env: &RcEnv) -> Vec<(Shell, PathBuf)> {
    [Shell::Zsh, Shell::Bash]
        .into_iter()
        .map(|s| (s, env.rc_path(s)))
        .collect()
}

fn status_line(st: &RcStatus) -> String {
    let what = if let Some(e) = &st.error {
        format!("cannot tell ({e})")
    } else if st.installed && st.current {
        "installed".into()
    } else if st.installed {
        "installed, older version (`earwig install --shell-only` updates it)".into()
    } else if st.exists {
        "not installed".into()
    } else {
        "not installed (no such file)".into()
    };
    let target = match &st.target {
        Some(t) if *t != st.path => format!(" -> {}", t.display()),
        _ => String::new(),
    };
    format!("  {:<4} {}{target}: {what}", st.shell, st.path.display())
}

/// The shell integration's status, for `earwig install --status` and
/// `earwig proxy status`.
pub(crate) fn shell_status() -> Result<Vec<RcStatus>, String> {
    let env = rc_env()?;
    let earwig = earwig::earwig_command();
    let dir = shared::state_dir();
    Ok(all_targets(&env)
        .into_iter()
        .map(|(s, p)| rc::rc_status(s, &p, &earwig, &dir))
        .collect())
}

pub(crate) fn print_shell_status(sts: &[RcStatus]) {
    println!("shell integration (no sudo; `earwig install --shell-only`):");
    for st in sts {
        println!("{}", status_line(st));
    }
}

/// Install the block in each target; the results, or the first error.
pub(crate) fn install_blocks(shells: &[Shell]) -> Result<Vec<rc::RcResult>, String> {
    let env = rc_env()?;
    let earwig = earwig::earwig_command();
    let dir = shared::state_dir();
    targets(&env, shells)
        .into_iter()
        .map(|(s, p)| {
            rc::install(s, &p, &earwig, &dir).map_err(|e| format!("{}: {e}", p.display()))
        })
        .collect()
}

fn change_word(c: RcChange) -> &'static str {
    match c {
        RcChange::Added => "added the earwig block to",
        RcChange::Updated => "updated the earwig block in",
        RcChange::Unchanged => "already set up:",
        RcChange::Removed => "removed the earwig block from",
        _ => "no earwig block in",
    }
}

pub(crate) fn print_results(results: &[rc::RcResult]) {
    for r in results {
        let target = if r.target != r.path {
            format!(" (-> {})", r.target.display())
        } else {
            String::new()
        };
        println!(
            "earwig: {} {}{target}",
            change_word(r.change),
            r.path.display()
        );
    }
    if results
        .iter()
        .any(|r| matches!(r.change, RcChange::Added | RcChange::Updated))
    {
        println!(
            "earwig: new shells follow the \"HTTPS proxy for my shells\" toggle; in a shell already open, run `exec $SHELL` (or open a new one)."
        );
    }
}

/// `earwig install --shell-only [--dry-run | --status] [--shell S]...`.
pub fn install_shell(dry_run: bool, status: bool, shells: &[Shell], json: bool) -> i32 {
    let env = match rc_env() {
        Ok(e) => e,
        Err(e) => return fail(json, &e),
    };
    let earwig = earwig::earwig_command();
    let dir = shared::state_dir();
    if status {
        let sts: Vec<RcStatus> = all_targets(&env)
            .into_iter()
            .map(|(s, p)| rc::rc_status(s, &p, &earwig, &dir))
            .collect();
        // Installed (and current) everywhere it would be installed.
        let wanted = targets(&env, shells);
        let ok = wanted.iter().all(|(s, _)| {
            sts.iter()
                .any(|st| st.shell == s.name() && st.installed && st.current)
        });
        if json {
            print_json(&json!({
                "schema": earwig_core::SCHEMA_VERSION,
                "installed": ok,
                "shell": sts,
            }));
        } else {
            print_shell_status(&sts);
        }
        return if ok { 0 } else { 1 };
    }
    if dry_run {
        let mut plans = Vec::new();
        for (s, p) in targets(&env, shells) {
            let st = rc::rc_status(s, &p, &earwig, &dir);
            let block = rc::block(&earwig, &rc::init_path(&dir, s));
            let target = rc::plan_install(s, &p, &earwig, &dir)
                .map(|(t, _)| t)
                .map_err(|e| e.to_string());
            let change = match (&target, st.installed, st.current) {
                (Err(_), ..) => "error",
                (_, true, true) => "unchanged",
                (_, true, false) => "updated",
                _ => "added",
            };
            plans.push((s, p, target, change, block));
        }
        if json {
            let v: Vec<_> = plans
                .iter()
                .map(|(s, p, t, change, block)| {
                    json!({
                        "shell": s.name(),
                        "path": p,
                        "target": t.as_ref().ok(),
                        "error": t.as_ref().err(),
                        "change": change,
                        "block": block,
                        "init_file": rc::init_path(&dir, *s),
                    })
                })
                .collect();
            return print_json(&json!({ "dry_run": true, "shell": v }));
        }
        let mut code = 0;
        for (s, p, t, change, block) in &plans {
            match t {
                Ok(t) => {
                    let via = if t != p {
                        format!(" (a symlink; its target {} is edited)", t.display())
                    } else {
                        String::new()
                    };
                    println!(
                        "# {} {}{via}: the block would be {change}{}",
                        s.name(),
                        p.display(),
                        if *change == "added" {
                            " at the end"
                        } else {
                            ""
                        }
                    );
                    print!("{}", block.trim_start_matches('\n'));
                    println!(
                        "# and {}: the code the block loads (`earwig shell-init {} --default-on`), so a new shell starts no process",
                        rc::init_path(&dir, *s).display(),
                        s.name()
                    );
                }
                Err(e) => {
                    println!("# {} {}: cannot install: {e}", s.name(), p.display());
                    code = 1;
                }
            }
        }
        return code;
    }
    match install_blocks(shells) {
        Ok(results) => {
            if json {
                return print_json(&json!({ "shell": results }));
            }
            print_results(&results);
            0
        }
        Err(e) => fail(json, &e),
    }
}

/// Remove the block from every rc file that has it.
pub(crate) fn remove_blocks() -> Result<Vec<rc::RcResult>, String> {
    let env = rc_env()?;
    let dir = shared::state_dir();
    all_targets(&env)
        .into_iter()
        .map(|(s, p)| rc::remove(s, &p, &dir).map_err(|e| format!("{}: {e}", p.display())))
        .collect()
}

/// `earwig uninstall --shell-only [--dry-run]`.
pub fn uninstall_shell(dry_run: bool, json: bool) -> i32 {
    if dry_run {
        let sts = match shell_status() {
            Ok(s) => s,
            Err(e) => return fail(json, &e),
        };
        if json {
            return print_json(&json!({ "dry_run": true, "shell": sts }));
        }
        for st in &sts {
            if st.installed {
                println!(
                    "would remove the earwig block from {} (and nothing else)",
                    st.target.as_ref().unwrap_or(&st.path).display()
                );
            } else {
                println!("{}: no earwig block", st.path.display());
            }
        }
        return 0;
    }
    match remove_blocks() {
        Ok(results) => {
            if json {
                return print_json(&json!({ "shell": results }));
            }
            print_results(&results);
            0
        }
        Err(e) => fail(json, &e),
    }
}

/// `earwig proxy on`: start the shared proxy in the background unless one
/// runs.
pub fn proxy_on(a: &ProxyArgs, json: bool) -> i32 {
    let dir = shared::state_dir();
    if let Some(s) = shared::shared_status(&dir).running() {
        let msg = format!(
            "already on: the shared proxy runs on {} (pid {}{})",
            s.address,
            s.pid,
            if s.owner.is_empty() {
                String::new()
            } else {
                format!(", {}", s.owner)
            }
        );
        if json {
            return print_json(
                &json!({ "on": true, "started": false, "address": s.address.to_string(), "pid": s.pid, "owner": s.owner, "message": msg }),
            );
        }
        println!("earwig: {msg}");
        return 0;
    }
    shared::remove_stale_state(&dir);
    if let Err(e) = shared::ensure_state_dir(&dir) {
        return fail(json, &format!("cannot use {}: {e}", dir.display()));
    }
    let log_path = dir.join(BACKGROUND_LOG);
    let log = match std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&log_path)
    {
        Ok(f) => f,
        Err(e) => return fail(json, &format!("cannot write {}: {e}", log_path.display())),
    };
    let Ok(exe) = std::env::current_exe() else {
        return fail(json, "cannot find the earwig binary");
    };
    let mut cmd = Command::new(exe);
    cmd.args(["proxy", "--background"]);
    if let Some(p) = a.proxy_port {
        cmd.arg("--port").arg(p.to_string());
    }
    for h in &a.proxy_passthrough {
        cmd.arg("--passthrough").arg(h);
    }
    if let Some(d) = &a.ca_dir {
        cmd.arg("--ca-dir").arg(d);
    }
    let err = log.try_clone();
    cmd.stdin(Stdio::null()).stdout(log);
    match err {
        Ok(e) => cmd.stderr(e),
        Err(_) => cmd.stderr(Stdio::null()),
    };
    // Its own session: closing this terminal does not hang it up.
    // SAFETY: setsid is async-signal-safe and touches nothing else.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return fail(json, &format!("cannot start the proxy: {e}")),
    };
    let pid = child.id();
    let deadline = Instant::now() + Duration::from_secs(20);
    let state = loop {
        if let Some(s) = shared::shared_status(&dir).running() {
            break Some(s.clone());
        }
        if let Ok(Some(_)) = child.try_wait() {
            break None;
        }
        if Instant::now() >= deadline {
            break None;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let Some(s) = state.filter(|s| s.pid == pid) else {
        let tail = std::fs::read_to_string(&log_path).unwrap_or_default();
        let tail = tail.lines().rev().take(3).collect::<Vec<_>>();
        let why = tail.into_iter().rev().collect::<Vec<_>>().join(" / ");
        if child.try_wait().ok().flatten().is_none() {
            // Ours and not up in time: do not leave it behind.
            let _ = child.kill();
            let _ = child.wait();
        }
        return fail(
            json,
            &format!(
                "the proxy did not start{}",
                if why.is_empty() {
                    String::new()
                } else {
                    format!(": {why}")
                }
            ),
        );
    };
    let installed = shell_status()
        .map(|v| v.iter().any(|st| st.installed))
        .unwrap_or(false);
    if json {
        return print_json(&json!({
            "on": true,
            "started": true,
            "address": s.address.to_string(),
            "pid": s.pid,
            "owner": s.owner,
            "log": log_path,
            "shell_integration": installed,
        }));
    }
    println!(
        "earwig: HTTPS proxy for shells on: {} (pid {}, in the background; log {}).",
        s.address,
        s.pid,
        log_path.display()
    );
    if installed {
        println!(
            "earwig: shells with the integration use it from their next prompt; `earwig proxy off` turns it off."
        );
    } else {
        println!(
            "earwig: no shell has the integration yet: `earwig install --shell-only` adds it (no sudo)."
        );
    }
    0
}

/// `earwig proxy off` (and `--stop`): turn the shared proxy off,
/// whoever runs it.
pub fn proxy_off(json: bool) -> i32 {
    let dir = shared::state_dir();
    let report = |stopped: bool, removed_stale: bool, msg: &str| -> i32 {
        if json {
            print_json(
                &json!({ "on": false, "stopped": stopped, "removed_stale": removed_stale, "message": msg }),
            )
        } else {
            println!("earwig: {msg}");
            0
        }
    };
    match shared::stop(&dir, Duration::from_secs(5)) {
        Ok(StopOutcome::NotRunning) => report(false, false, "already off"),
        Ok(StopOutcome::RemovedStale) => report(
            false,
            true,
            "already off; removed a stale state file left by a proxy that is gone",
        ),
        Ok(StopOutcome::Stopped(s)) => report(
            true,
            false,
            &format!(
                "off: stopped the shared proxy on {} (pid {}{}); shells let go at their next prompt",
                s.address,
                s.pid,
                if s.owner.is_empty() {
                    String::new()
                } else {
                    format!(", {}", s.owner)
                }
            ),
        ),
        Ok(StopOutcome::Requested(s)) => {
            // An `earwig proxy` that did not answer the request (older
            // build, stuck): SIGTERM, which it handles.
            if s.pid != std::process::id() && super::is_earwig_proxy_command(s.pid) {
                // SAFETY: plain syscall; the pid was just checked to be an
                // `earwig proxy` of this user.
                unsafe {
                    libc::kill(s.pid as libc::pid_t, libc::SIGTERM);
                }
                let deadline = Instant::now() + Duration::from_secs(5);
                while Instant::now() < deadline && shared::is_running(&dir) {
                    std::thread::sleep(Duration::from_millis(50));
                }
                let _ = shared::remove_stale_state(&dir);
                if !shared::is_running(&dir) {
                    return report(
                        true,
                        false,
                        &format!("off: stopped the shared proxy (pid {})", s.pid),
                    );
                }
            }
            fail(
                json,
                &format!(
                    "asked the shared proxy on {} (pid {}, {}) to stop; it has not yet",
                    s.address,
                    s.pid,
                    if s.owner.is_empty() {
                        "unknown owner"
                    } else {
                        &s.owner
                    }
                ),
            )
        }
        Ok(_) => report(false, false, "unknown state"),
        Err(e) => fail(json, &format!("cannot write the stop request: {e}")),
    }
}

/// One line about the shell integration for `earwig proxy status`.
pub(crate) fn integration_hint() -> String {
    match shell_status() {
        Ok(v) if v.iter().any(|s| s.installed) => {
            let files: Vec<String> = v
                .iter()
                .filter(|s| s.installed)
                .map(|s| s.path.display().to_string())
                .collect();
            format!("shell integration: installed ({})", files.join(", "))
        }
        Ok(_) => "shell integration: not installed (`earwig install --shell-only`, no sudo)".into(),
        Err(e) => format!("shell integration: {e}"),
    }
}
