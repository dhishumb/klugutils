//! The command-line surface. Every command has a `--json` form; `stream`
//! and `run` emit one schema-versioned event per line.

use std::collections::HashSet;
use std::io::{IsTerminal, Write};
use std::process::Command;
use std::time::{Duration, Instant};

use earwig_core::install::{self, InstallPlan, InstallState};
use earwig_core::table::{clock, human_bytes, human_duration};
use earwig_core::{
    ConnState, Envelope, Event, Flow, FlowKind, Session, SessionOptions, UnifiedLog, capabilities,
    list_listeners,
};
use serde_json::json;

use crate::{StreamOpts, UnifiedLogArg};

fn print_json(v: &serde_json::Value) -> i32 {
    match serde_json::to_string_pretty(v) {
        Ok(s) => {
            println!("{s}");
            0
        }
        Err(e) => {
            eprintln!("earwig: {e}");
            1
        }
    }
}

fn fail(json: bool, msg: &str) -> i32 {
    if json {
        println!("{}", json!({ "error": msg }));
    } else {
        eprintln!("earwig: {msg}");
    }
    1
}

pub fn list(json: bool) -> i32 {
    let listeners = match list_listeners() {
        Ok(l) => l,
        Err(e) => return fail(json, &e.to_string()),
    };
    if json {
        return print_json(&json!({
            "schema": earwig_core::SCHEMA_VERSION,
            "listeners": listeners,
        }));
    }
    println!("{:<6} {:<7} {:<20} COMMAND", "PORT", "PID", "NAME");
    for l in listeners {
        println!("{:<6} {:<7} {:<20} {}", l.port, l.pid, l.name, l.command);
    }
    0
}

pub fn caps(json: bool) -> i32 {
    let c = capabilities();
    if json {
        return print_json(&json!({
            "schema": earwig_core::SCHEMA_VERSION,
            "capabilities": c,
        }));
    }
    println!("{}", c.summary);
    for f in &c.features {
        println!(
            "  {} {:<28} {}",
            if f.available { "yes" } else { "no " },
            f.feature.label(),
            f.detail
        );
    }
    let mut fixes: Vec<&str> = c.features.iter().filter_map(|f| f.fix.as_deref()).collect();
    fixes.dedup();
    for fix in fixes {
        println!("to enable: {fix}");
    }
    0
}

fn print_status(st: &install::InstallStatus) {
    let f = &st.facts;
    let yn = |b: bool| if b { "yes" } else { "no " };
    println!("{}", st.summary);
    println!(
        "  {} group {} exists{}",
        yn(f.group_gid.is_some()),
        install::GROUP,
        f.group_gid
            .map(|g| format!(" (gid {g})"))
            .unwrap_or_default()
    );
    println!("  {} {} is a member", yn(f.user_in_group), f.user);
    println!(
        "  {} this login session has the group",
        yn(f.process_in_group)
    );
    println!(
        "  {} boot script {}",
        yn(f.boot_script_installed),
        install::BOOT_SCRIPT
    );
    println!("  {} launchd job {}", yn(f.plist_installed), install::PLIST);
    println!(
        "  {} launchd job loaded ({})",
        yn(f.daemon_loaded),
        install::LABEL
    );
    println!(
        "  {} /dev/bpf* group-readable by {}",
        yn(f.devices_group_readable),
        install::GROUP
    );
    println!("  {} a BPF device opens for this user", yn(f.bpf_readable));
    if f.wireshark_chmodbpf {
        println!(
            "  yes Wireshark's ChmodBPF is installed ({})",
            install::WIRESHARK_PLIST
        );
    }
    if let Some(n) = &st.next_step {
        println!("next: {n}");
    }
}

fn user_exists(user: &str) -> bool {
    Command::new("/usr/bin/id")
        .arg("-u")
        .arg(user)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Run a script as root through sudo. Returns sudo's exit code.
fn sudo_sh(script: &str) -> Result<i32, String> {
    let sudo = "/usr/bin/sudo";
    if !std::path::Path::new(sudo).exists() {
        return Err(format!("{sudo} not found"));
    }
    let st = Command::new(sudo)
        .args(["--", "/bin/sh", "-c", script])
        .status()
        .map_err(|e| format!("could not run sudo: {e}"))?;
    Ok(st.code().unwrap_or(1))
}

/// `earwig install`: the only command that runs anything as root.
pub fn install(dry_run: bool, status: bool, user: Option<&str>, json: bool) -> i32 {
    if status {
        let st = install::status(user);
        if json {
            return print_json(&json!({
                "schema": earwig_core::SCHEMA_VERSION,
                "install": st,
            }));
        }
        print_status(&st);
        return 0;
    }
    let Some(user) = user
        .map(str::to_string)
        .or_else(earwig_core::platform::current_user)
    else {
        return fail(json, "cannot tell who you are; pass --user NAME");
    };
    let plan = match InstallPlan::new(&user) {
        Ok(p) => p,
        Err(e) => return fail(json, &e),
    };
    let script = plan.install_script();
    if dry_run {
        if json {
            return print_json(&json!({
                "user": user,
                "script": script,
                "boot_script": plan.boot_script(),
                "plist": plan.plist(),
            }));
        }
        print!("{script}");
        return 0;
    }
    if !user_exists(&user) {
        return fail(json, &format!("no such user: {user}"));
    }
    let before = install::status(Some(&user));
    if before.state == InstallState::Ready && before.facts.plist_installed {
        if json {
            return print_json(&json!({ "install": before, "changed": false }));
        }
        println!("earwig: already installed; {}", before.summary);
        return 0;
    }
    if !json {
        eprintln!(
            "earwig: running the install script as root via sudo (see it with `earwig install --dry-run`):"
        );
        eprintln!(
            "  group {}, user {user} added to it, {} and {}",
            install::GROUP,
            install::BOOT_SCRIPT,
            install::PLIST
        );
    }
    match sudo_sh(&script) {
        Ok(0) => {}
        Ok(code) => {
            return fail(
                json,
                &format!(
                    "the install script failed (exit {code}). Without admin rights, ask an administrator to run: earwig install --dry-run --user {user} | sudo sh"
                ),
            );
        }
        Err(e) => {
            return fail(
                json,
                &format!(
                    "{e}. Ask an administrator to run: earwig install --dry-run --user {user} | sudo sh"
                ),
            );
        }
    }
    let after = install::status(Some(&user));
    if json {
        return print_json(&json!({ "install": after, "changed": true }));
    }
    print_status(&after);
    0
}

/// `earwig uninstall`: undo `earwig install`.
pub fn uninstall(dry_run: bool, json: bool) -> i32 {
    let script = install::uninstall_script();
    if dry_run {
        if json {
            return print_json(&json!({ "script": script }));
        }
        print!("{script}");
        return 0;
    }
    let installed = [install::PLIST, install::DIR]
        .iter()
        .any(|p| std::path::Path::new(p).exists());
    if !installed {
        if json {
            return print_json(&json!({ "changed": false }));
        }
        println!("earwig: nothing to uninstall");
        return 0;
    }
    if !json {
        eprintln!(
            "earwig: running the uninstall script as root via sudo (see it with `earwig uninstall --dry-run`)"
        );
    }
    match sudo_sh(&script) {
        Ok(0) => {
            if json {
                print_json(&json!({ "changed": true }))
            } else {
                0
            }
        }
        Ok(code) => fail(json, &format!("the uninstall script failed (exit {code})")),
        Err(e) => fail(json, &e),
    }
}

fn options(o: &StreamOpts) -> SessionOptions {
    SessionOptions {
        connections: !o.no_connections,
        capture: !o.no_capture,
        logs: !o.no_logs,
        unified_log: match o.unified_log {
            UnifiedLogArg::Auto => UnifiedLog::Auto,
            UnifiedLogArg::Always => UnifiedLog::Always,
            UnifiedLogArg::Never => UnifiedLog::Never,
        },
        include_children: !o.no_children,
        poll_interval: Duration::from_millis(o.poll_ms.max(100)),
        ..SessionOptions::default()
    }
}

/// One line for a flow, printed once: an HTTP exchange when it
/// completes, a TLS connection when its SNI is known, other flows when
/// they end.
fn human_flow(f: &Flow, printed: &mut HashSet<u64>) -> Option<String> {
    let done = match f.kind {
        FlowKind::Http => {
            f.response.as_ref().is_some_and(|r| r.complete)
                || f.end_ms.is_some()
                || f.note.is_some()
        }
        FlowKind::Tls => f.sni.is_some() || f.end_ms.is_some(),
        _ => f.end_ms.is_some(),
    };
    if !done || !printed.insert(f.id) {
        return None;
    }
    let arrow = match f.direction {
        earwig_core::Direction::Inbound => "<-",
        earwig_core::Direction::Outbound => "->",
    };
    let what = match f.kind {
        FlowKind::Http => {
            let status = f
                .response
                .as_ref()
                .and_then(|r| r.status)
                .map(|s| s.to_string())
                .unwrap_or_else(|| "-".into());
            format!("{} -> {status}", f.summary())
        }
        _ => f.summary(),
    };
    Some(format!(
        "{} {:<6} {arrow} {}:{} {} {} ({}, in {}, out {}){}",
        clock(f.ts_ms),
        f.kind.as_str(),
        f.host_or_ip(),
        f.remote.port(),
        what,
        f.service.as_ref().map(|s| s.label()).unwrap_or_default(),
        f.end_ms
            .map(|e| human_duration(e.saturating_sub(f.ts_ms)))
            .unwrap_or_else(|| "open".into()),
        human_bytes(f.bytes_in),
        human_bytes(f.bytes_out),
        f.note
            .as_deref()
            .map(|n| format!(" [{n}]"))
            .unwrap_or_default(),
    ))
}

/// Human-readable form of an event; `None` for ones not worth a line
/// (byte-count updates of connections already shown).
fn human(env: &Envelope, printed: &mut HashSet<u64>) -> Option<String> {
    match &env.event {
        Event::Started(i) => Some(format!(
            "earwig: watching {} (pid {}) · {}",
            i.process.name, i.process.pid, i.capabilities.summary
        )),
        Event::Log(l) => Some(format!(
            "{} {:<6} {:<20} {}",
            clock(l.ts_ms),
            l.level.as_str(),
            l.source_label(),
            l.message
        )),
        Event::Connection(c) => {
            let new = c.first_seen_ms == c.last_seen_ms && c.state != ConnState::Closed;
            if !new && c.state != ConnState::Closed {
                return None;
            }
            Some(format!(
                "{} {:<6} {:<12} {} {}:{} {} in={} out={}",
                clock(if new {
                    c.first_seen_ms
                } else {
                    c.closed_ms.unwrap_or(c.last_seen_ms)
                }),
                "CONN",
                c.state.as_str(),
                c.protocol.as_str(),
                c.host_or_ip(),
                c.remote.port(),
                c.service.as_ref().map(|s| s.label()).unwrap_or_default(),
                c.bytes_in.map(human_bytes).unwrap_or_else(|| "-".into()),
                c.bytes_out.map(human_bytes).unwrap_or_else(|| "-".into()),
            ))
        }
        Event::Flow(f) => human_flow(f, printed),
        Event::Notice(n) => Some(format!("earwig: {}", n.message)),
        Event::Exited(x) => Some(match (x.code, x.signal) {
            (Some(c), _) => format!("earwig: process exited with code {c}"),
            (None, Some(s)) => format!("earwig: process killed by signal {s}"),
            _ => "earwig: process exited".into(),
        }),
        _ => None,
    }
}

/// Print events until the process exits, the deadline passes, or stdout
/// closes. Returns the process's exit code when known.
fn pump(session: &Session, o: &StreamOpts, json: bool) -> Option<i32> {
    let rx = session.subscribe();
    let deadline = o
        .duration
        .map(|s| Instant::now() + Duration::from_secs_f64(s.max(0.0)));
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let mut printed = HashSet::new();
    loop {
        let wait = match deadline {
            // Deadline passed: stop.
            Some(d) => d
                .checked_duration_since(Instant::now())?
                .min(Duration::from_millis(250)),
            None => Duration::from_millis(250),
        };
        let env = match rx.recv_timeout(wait) {
            Ok(e) => e,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return None,
        };
        let line = if json {
            Some(env.to_json_line())
        } else {
            human(&env, &mut printed)
        };
        if let Some(line) = line {
            // A closed pipe (consumer went away) ends the stream quietly.
            if writeln!(out, "{line}").and_then(|_| out.flush()).is_err() {
                return None;
            }
        }
        if let Event::Exited(x) = &env.event {
            return x.code.or(x.signal.map(|s| 128 + s));
        }
    }
}

pub fn stream(pid: u32, o: &StreamOpts, json: bool) -> i32 {
    // Piped output is for programs: always JSON there.
    let json = json || !std::io::stdout().is_terminal();
    let session = match Session::attach_with(pid, options(o)) {
        Ok(s) => s,
        Err(e) => return fail(json, &e.to_string()),
    };
    pump(&session, o, json);
    0
}

pub fn run(command: &[String], o: &StreamOpts, json: bool) -> i32 {
    let opts = SessionOptions {
        inherit_stdin: true,
        ..options(o)
    };
    let session = match Session::launch_with(command, opts) {
        Ok(s) => s,
        Err(e) => return fail(json, &e.to_string()),
    };
    // Ctrl-C reaches the child (same process group); earwig keeps running
    // until the child has exited so its last lines and exit code are shown.
    // Set after spawning so the child does not inherit "ignore".
    // SAFETY: installing SIG_IGN for SIGINT has no preconditions.
    unsafe {
        libc::signal(libc::SIGINT, libc::SIG_IGN);
    }
    let code = pump(&session, o, json);
    // Stopping kills the child if --for ended the run first.
    session.stop();
    code.unwrap_or(0)
}
