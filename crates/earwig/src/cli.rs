//! The command-line surface. Every command has a `--json` form; `stream`
//! and `run` emit one schema-versioned event per line.

use std::collections::HashSet;
use std::io::{IsTerminal, Write};
use std::process::Command;
use std::time::{Duration, Instant};

use earwig_core::install::{self, InstallPlan, InstallState};
use earwig_core::proxy::{self, ProxyOptions};
use earwig_core::table::{clock, human_bytes, human_duration, human_us};
use earwig_core::{
    AllocSites, ConnState, Envelope, Event, Flow, FlowKind, HeapSnapshot, LeakReport,
    ProfileOptions, ProfileRequest, ProfileSample, Runtime, Session, SessionOptions, UnifiedLog,
    capabilities, list_listeners, pct,
};
use serde_json::json;

use crate::{LaunchArgs, ProfileArgs, ProxyArgs, StreamOpts, UnifiedLogArg};

mod extra;
pub use extra::{info, restart};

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

fn profile_options(p: &ProfileArgs, launch: Option<&LaunchArgs>) -> ProfileOptions {
    ProfileOptions {
        sample: p.profile.then(|| ProfileRequest {
            duration: Duration::from_secs(p.profile_secs.max(1)),
            repeat: true,
            runtime: p.runtime.runtime(),
            ..Default::default()
        }),
        heap_every: p
            .heap
            .then(|| Duration::from_secs_f64(p.heap_every.max(1.0))),
        malloc_stacks: launch.is_some_and(|l| l.malloc_stacks),
        node_inspect: launch.is_some_and(|l| l.node_inspect),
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
        reveal_secrets: o.reveal_secrets,
        proxy: o
            .proxy
            .proxy
            .then(|| proxy_options(&o.proxy, o.reveal_secrets)),
        ..SessionOptions::default()
    }
}

fn proxy_options(a: &ProxyArgs, reveal: bool) -> ProxyOptions {
    ProxyOptions {
        port: a.proxy_port.unwrap_or(0),
        passthrough: a.proxy_passthrough.clone(),
        ca_dir: a.ca_dir.clone(),
        reveal_secrets: reveal,
        ..ProxyOptions::default()
    }
}

/// What `earwig proxy ca` does.
pub enum CaAction {
    Path,
    TrustInstructions,
    Remove,
}

fn ca_common_name(dir: &std::path::Path) -> Option<String> {
    let meta = std::fs::read_to_string(dir.join(proxy::CA_META_FILE)).ok()?;
    let v: serde_json::Value = serde_json::from_str(&meta).ok()?;
    v["common_name"].as_str().map(str::to_string)
}

/// `earwig proxy ca --path | --trust-instructions | --remove`. Never
/// changes any trust setting itself.
pub fn proxy_ca(dir: Option<std::path::PathBuf>, action: CaAction, json: bool) -> i32 {
    let dir = dir.unwrap_or_else(proxy::ca_dir);
    let cert = proxy::ca_cert_path(&dir);
    let exists = cert.exists();
    let name = ca_common_name(&dir);
    match action {
        CaAction::Path => {
            if json {
                return print_json(&json!({
                    "ca_cert": cert,
                    "ca_bundle": proxy::ca_bundle_path(&dir),
                    "exists": exists,
                    "common_name": name,
                }));
            }
            println!("{}", cert.display());
            if !exists {
                eprintln!(
                    "earwig: no CA there yet; `earwig run --proxy` or `earwig proxy` creates it"
                );
            }
            0
        }
        CaAction::TrustInstructions => {
            let text = proxy::trust_instructions(&cert, name.as_deref());
            if json {
                return print_json(
                    &json!({ "ca_cert": cert, "exists": exists, "instructions": text }),
                );
            }
            if !exists {
                eprintln!(
                    "earwig: no CA there yet; `earwig run --proxy` or `earwig proxy` creates it"
                );
            }
            print!("{text}");
            0
        }
        CaAction::Remove => match proxy::remove_ca(&dir) {
            Ok(removed) => {
                if json {
                    return print_json(&json!({ "removed": removed }));
                }
                if removed.is_empty() {
                    println!("no CA files in {}", dir.display());
                } else {
                    for r in &removed {
                        println!("removed {}", r.display());
                    }
                    println!(
                        "If you trusted the CA in a keychain, remove that too (see `earwig proxy ca --trust-instructions`)."
                    );
                }
                0
            }
            Err(e) => fail(
                json,
                &format!("cannot remove the CA in {}: {e}", dir.display()),
            ),
        },
    }
}

/// `earwig proxy`: the proxy alone, for programs started elsewhere.
pub fn proxy(a: &ProxyArgs, duration: Option<f64>, reveal: bool, json: bool) -> i32 {
    #[cfg(not(feature = "proxy"))]
    {
        let _ = (a, duration, reveal);
        fail(
            json,
            "this build has no HTTPS proxy (cargo feature `proxy`)",
        )
    }
    #[cfg(feature = "proxy")]
    {
        let json = json || !std::io::stdout().is_terminal();
        let session = match Session::proxy(proxy_options(a, reveal), reveal) {
            Ok(s) => s,
            Err(e) => return fail(json, &e.to_string()),
        };
        let (Some(addr), Some(st)) = (session.proxy_addr(), session.proxy_status()) else {
            return fail(json, "the proxy did not start");
        };
        let cert = std::path::PathBuf::from(st.ca_cert.clone().unwrap_or_default());
        let bundle = std::path::PathBuf::from(st.ca_bundle.clone().unwrap_or_default());
        // stdout carries only events in JSON mode: the settings go to stderr.
        let mut err = std::io::stderr();
        let _ = writeln!(
            err,
            "earwig: HTTPS proxy on {addr}. Start programs with these variables (per process; nothing system-wide changes):"
        );
        for (k, v) in proxy::env_vars(addr, &cert, &bundle) {
            let _ = writeln!(err, "export {k}='{v}'");
        }
        let _ = writeln!(
            err,
            "earwig: only programs started with them go through the proxy; running ones cannot be redirected. Ctrl-C stops."
        );
        let o = StreamOpts {
            duration,
            no_connections: true,
            no_capture: true,
            no_logs: true,
            unified_log: UnifiedLogArg::Never,
            no_children: true,
            poll_ms: 500,
            reveal_secrets: reveal,
            tap: None,
            proxy: a.clone(),
        };
        // Ctrl-C ends the process; the OS closes the listener and
        // sockets. Only the CA files persist.
        pump(&session, &o, json);
        session.stop();
        0
    }
}

/// One line for a flow, printed once: an HTTP exchange when it
/// completes, a TLS connection when its SNI is known, other flows when
/// they end.
fn human_flow(f: &Flow, printed: &mut HashSet<u64>) -> Option<String> {
    let done = match f.kind {
        k if k.is_http() => {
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
        FlowKind::Grpc => {
            let status = f.grpc.as_ref().and_then(|c| c.status_name()).unwrap_or("-");
            let msgs = f
                .grpc
                .as_ref()
                .map(|c| format!(" ({} req, {} resp msgs)", c.request_count, c.response_count))
                .unwrap_or_default();
            format!("{} -> {status}{msgs}", f.summary())
        }
        k if k.is_http() => {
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
    let how = if f.decrypted {
        " [decrypted]"
    } else if f.proxied {
        " [via proxy]"
    } else {
        ""
    };
    Some(format!(
        "{} {:<6} {arrow} {}:{} {} {} ({}, in {}, out {}){how}{}",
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
        Event::Overview(o) => extra::human_overview_event(o, printed),
        Event::Tap(t) => extra::human_tap(t, printed),
        Event::Notice(n) => Some(format!("earwig: {}", n.message)),
        Event::Proxy(p) if p.running && p.connections == 0 => Some(format!(
            "earwig: HTTPS proxy on {} ({} {}); only programs given its variables are decrypted",
            p.address.as_deref().unwrap_or("?"),
            if p.ca_created { "created CA" } else { "CA" },
            p.ca_cert.as_deref().unwrap_or("?"),
        )),
        Event::ProfileSample(p) => Some(human_profile(p, 10)),
        Event::HeapSnapshot(h) => Some(human_heap(h)),
        Event::Leaks(l) => Some(human_leaks(l)),
        Event::AllocSites(a) => Some(human_alloc_sites(a, 10)),
        Event::Exited(x) => Some(match (x.code, x.signal) {
            (Some(c), _) => format!("earwig: process exited with code {c}"),
            (None, Some(s)) => format!("earwig: process killed by signal {s}"),
            _ => "earwig: process exited".into(),
        }),
        _ => None,
    }
}

fn ellipsize(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// A profile window: summary line, then the top functions by self time.
fn human_profile(p: &ProfileSample, top: usize) -> String {
    let mut out = format!(
        "{} PROFILE {} {} window, {} samples ({} threads, every ≈{}), {:.0}% waiting{}",
        clock(p.ts_ms),
        p.source.as_str(),
        human_duration(p.duration_ms),
        p.sample_count,
        p.threads,
        human_us(p.interval_us),
        pct(p.waiting_samples, p.sample_count),
        if p.partial { ", partial" } else { "" },
    );
    for w in &p.warnings {
        out.push_str(&format!("\n  note: {w}"));
    }
    let mut busy: Vec<_> = p.functions.iter().filter(|f| !f.waiting).collect();
    busy.sort_by_key(|a| std::cmp::Reverse(a.self_samples));
    if !busy.is_empty() {
        out.push_str(&format!(
            "\n  {:>6} {:>6} {:>9} {:>9}  {:<60} MODULE",
            "SELF%", "TOTAL%", "SELF", "TOTAL", "FUNCTION (not waiting)"
        ));
    }
    for f in busy.iter().take(top) {
        out.push_str(&format!(
            "\n  {:>5.1}% {:>5.1}% {:>9} {:>9}  {:<60} {}{}",
            f.self_pct(),
            f.total_pct(),
            human_us(f.self_us),
            human_us(f.total_us),
            ellipsize(&f.function, 60),
            f.namespace.as_deref().unwrap_or(&f.module),
            f.source
                .as_deref()
                .map(|s| format!("  {s}"))
                .unwrap_or_default(),
        ));
    }
    // By self time: where the CPU is (total is ~100% for the runtime's
    // entry points).
    let mut mods: Vec<_> = p.modules.iter().filter(|m| m.self_samples > 0).collect();
    mods.sort_by_key(|m| std::cmp::Reverse(m.self_samples));
    if !mods.is_empty() {
        out.push_str("\n  modules by self time (waiting included):");
        for m in mods.iter().take(top.min(8)) {
            out.push_str(&format!(
                "\n  {:>5.1}% {:>9}  {} (total {:.1}%)",
                m.self_pct(),
                human_us(m.self_us),
                m.name,
                m.total_pct()
            ));
        }
    }
    out
}

fn opt_bytes(v: Option<u64>) -> String {
    v.map(human_bytes).unwrap_or_else(|| "-".into())
}

fn human_heap(h: &HeapSnapshot) -> String {
    let mut s = format!(
        "{} HEAP    footprint {} malloc {} in {} blocks",
        clock(h.ts_ms),
        opt_bytes(h.physical_footprint),
        opt_bytes(h.malloc_bytes),
        h.malloc_count
            .map(|c| c.to_string())
            .unwrap_or_else(|| "-".into()),
    );
    if let Some(js) = &h.js_heap {
        s.push_str(&format!(" · JS heap {}", human_bytes(js.used_bytes)));
    }
    s
}

fn human_leaks(l: &LeakReport) -> String {
    let mut s = format!(
        "{} LEAKS   {} leaked in {} blocks",
        clock(l.ts_ms),
        human_bytes(l.leaked_bytes),
        l.leak_count
    );
    for g in l.groups.iter().take(5) {
        s.push_str(&format!(
            "\n  {} x {} ({}) {}",
            g.count,
            human_bytes(g.size),
            human_bytes(g.bytes),
            g.name
        ));
        // Innermost frame that is not the allocator.
        if let Some(f) = g.stack.iter().rev().find(|f| {
            !earwig_core::profile::symbols::is_allocator(
                &f.module,
                &f.function,
                f.namespace.as_deref(),
            )
        }) {
            s.push_str(&format!(
                "  allocated in {}{}",
                f.function,
                f.source
                    .as_deref()
                    .map(|x| format!(" ({x})"))
                    .unwrap_or_default()
            ));
        }
    }
    if !l.has_stacks && l.leak_count > 0 {
        s.push_str("\n  (no allocation stacks: run the program with `earwig run --malloc-stacks`)");
    }
    s
}

fn human_alloc_sites(a: &AllocSites, top: usize) -> String {
    let mut s = format!(
        "{} ALLOCS  {} live in {} blocks, by allocating function:",
        clock(a.ts_ms),
        human_bytes(a.total_bytes),
        a.total_count
    );
    let mut sites: Vec<_> = a.sites.iter().collect();
    sites.sort_by_key(|x| std::cmp::Reverse(x.bytes));
    for x in sites.iter().take(top) {
        s.push_str(&format!(
            "\n  {:>9} {:>7} blocks  {}{}",
            human_bytes(x.bytes),
            x.count,
            x.function,
            x.source
                .as_deref()
                .map(|v| format!("  ({v})"))
                .unwrap_or_default()
        ));
    }
    s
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
    let mut tapper = extra::Tapper::new(o);
    loop {
        tapper.poll(session);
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

/// Write the session to `path` (after `--export` or `earwig export`).
fn write_export(session: &Session, path: &std::path::Path, json: bool) -> i32 {
    match session.export_to(path) {
        Ok(()) => {
            if !json {
                eprintln!("earwig: wrote {}", path.display());
            }
            0
        }
        Err(e) => {
            eprintln!("earwig: export to {} failed: {e}", path.display());
            1
        }
    }
}

pub fn stream(pid: u32, o: &StreamOpts, p: &ProfileArgs, json: bool) -> i32 {
    // Piped output is for programs: always JSON there.
    let json = json || !std::io::stdout().is_terminal();
    let opts = SessionOptions {
        profile: profile_options(p, None),
        ..options(o)
    };
    let session = match Session::attach_with(pid, opts) {
        Ok(s) => s,
        Err(e) => return fail(json, &e.to_string()),
    };
    pump(&session, o, json);
    if let Some(path) = &p.export {
        return write_export(&session, path, json);
    }
    0
}

/// `earwig export`: follow for `--for` seconds (10 by default) or until
/// the process exits, then write one JSON file.
pub fn export(
    pid: u32,
    o: &StreamOpts,
    p: &ProfileArgs,
    output: Option<std::path::PathBuf>,
    json: bool,
) -> i32 {
    let opts = SessionOptions {
        profile: profile_options(p, None),
        ..options(o)
    };
    let session = match Session::attach_with(pid, opts) {
        Ok(s) => s,
        Err(e) => return fail(json, &e.to_string()),
    };
    let secs = o.duration.unwrap_or(10.0).max(0.0);
    if !json {
        eprintln!("earwig: recording pid {pid} for {secs} s ...");
    }
    let rx = session.subscribe();
    let deadline = Instant::now() + Duration::from_secs_f64(secs);
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match rx.recv_timeout(left.min(Duration::from_millis(250))) {
            Ok(env) if matches!(env.event, Event::Exited(_)) => break,
            Ok(_) | Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(_) => break,
        }
    }
    // Completed profiling windows are kept; one in progress is dropped.
    session.stop_heap_polling();
    session.stop_profile();
    let export = session.export();
    session.stop();
    let path = output.unwrap_or_else(|| export.file_name().into());
    match export.save(&path) {
        Ok(()) => {
            if json {
                return print_json(&json!({
                    "schema": earwig_core::SCHEMA_VERSION,
                    "file": path,
                    "connections": export.connections.len(),
                    "flows": export.flows.len(),
                    "logs": export.logs.len(),
                    "profiles": export.profiles.len(),
                    "heap": export.heap.len(),
                }));
            }
            println!(
                "wrote {} ({} connections, {} flows, {} log lines, {} profiles, {} heap snapshots)",
                path.display(),
                export.connections.len(),
                export.flows.len(),
                export.logs.len(),
                export.profiles.len(),
                export.heap.len()
            );
            0
        }
        Err(e) => fail(json, &format!("{}: {e}", path.display())),
    }
}

/// What `earwig profile` received.
#[derive(Default)]
struct Collected {
    profile: Option<ProfileSample>,
    heap: Vec<HeapSnapshot>,
    leaks: Option<LeakReport>,
    alloc: Option<AllocSites>,
    notices: Vec<String>,
    exited: bool,
}

impl Collected {
    fn take(&mut self, env: Envelope) {
        match env.event {
            Event::ProfileSample(p) => self.profile = Some(*p),
            Event::HeapSnapshot(h) => self.heap.push(*h),
            Event::Leaks(l) => self.leaks = Some(*l),
            Event::AllocSites(a) => self.alloc = Some(*a),
            Event::Notice(n) => self.notices.push(n.message),
            Event::Exited(_) => self.exited = true,
            _ => {}
        }
    }
}

/// Start a one-off check and wait for its result (or its failure notice).
fn on_demand(
    session: &Session,
    rx: &std::sync::mpsc::Receiver<Envelope>,
    col: &mut Collected,
    start: fn(&Session) -> earwig_core::Result<()>,
    done: fn(&Collected) -> bool,
) {
    if col.exited {
        return;
    }
    if let Err(e) = start(session) {
        col.notices.push(e.to_string());
        return;
    }
    let until = Instant::now() + Duration::from_secs(180);
    while Instant::now() < until && !done(col) && !col.exited {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(env) => col.take(env),
            Err(_) => {
                let st = session.profile_status();
                if !st.leak_check && !st.alloc_sites {
                    // Finished: anything it sent is queued already.
                    while let Ok(env) = rx.try_recv() {
                        col.take(env);
                    }
                    break;
                }
            }
        }
    }
}

/// Options of `earwig profile`.
pub struct ProfileCmd {
    pub duration: u64,
    pub interval_ms: u64,
    pub runtime: Runtime,
    pub sample: bool,
    pub heap: bool,
    pub heap_every: f64,
    pub leaks: bool,
    pub alloc_sites: bool,
    pub top: usize,
    pub tree: bool,
}

/// `earwig profile`: one window, plus heap, leaks and allocation sites on
/// request; a report (or one JSON object) at the end.
pub fn profile(pid: u32, c: &ProfileCmd, json: bool) -> i32 {
    let opts = SessionOptions {
        connections: false,
        logs: false,
        unified_log: UnifiedLog::Never,
        ..SessionOptions::default()
    };
    let session = match Session::attach_with(pid, opts) {
        Ok(s) => s,
        Err(e) => return fail(json, &e.to_string()),
    };
    let rx = session.subscribe();
    let window = Duration::from_secs(c.duration.max(1));
    if !json {
        eprintln!(
            "earwig: profiling {} (pid {pid}) for {} s{}{} ...",
            session.info().process.name,
            window.as_secs(),
            if c.heap { ", with heap snapshots" } else { "" },
            if c.sample { "" } else { " (no sampling)" },
        );
    }
    if c.sample
        && let Err(e) = session.start_profile(ProfileRequest {
            duration: window,
            interval: Duration::from_millis(c.interval_ms.max(1)),
            repeat: false,
            runtime: c.runtime,
        })
    {
        return fail(json, &e.to_string());
    }
    if c.heap
        && let Err(e) = session.start_heap_polling(Duration::from_secs_f64(c.heap_every.max(1.0)))
    {
        return fail(json, &e.to_string());
    }

    let mut col = Collected::default();
    // Phase 1: the window (sampling ends by itself; heap polls meanwhile).
    // `sample` symbolicates after the window: allow it time.
    let started = Instant::now();
    let limit = window + Duration::from_secs(120);
    loop {
        let sampling_done =
            !c.sample || col.profile.is_some() || !session.profile_status().sampling;
        let heap_done = !c.heap || started.elapsed() >= window;
        if col.exited || (sampling_done && heap_done) {
            break;
        }
        if started.elapsed() > limit {
            col.notices.push("profiling took too long; stopped".into());
            break;
        }
        if let Ok(env) = rx.recv_timeout(Duration::from_millis(200)) {
            col.take(env);
        }
    }
    session.stop_heap_polling();
    session.stop_profile();
    // The profile is emitted before sampling reports done: collect it.
    while let Ok(env) = rx.recv_timeout(Duration::from_millis(150)) {
        col.take(env);
    }

    // Phase 2: on-demand checks, one after the other.
    if c.leaks {
        on_demand(&session, &rx, &mut col, Session::check_leaks, |c| {
            c.leaks.is_some()
        });
    }
    if c.alloc_sites {
        on_demand(&session, &rx, &mut col, Session::collect_alloc_sites, |c| {
            c.alloc.is_some()
        });
    }
    session.stop();
    let Collected {
        profile,
        heap,
        leaks,
        alloc,
        notices,
        ..
    } = col;

    let growth = earwig_core::profile::heap_growth(&heap);
    let failed = c.sample && profile.is_none();
    if json {
        let mut p = profile.clone();
        if let Some(p) = p.as_mut().filter(|_| !c.tree) {
            p.call_tree = None;
        }
        print_json(&json!({
            "schema": earwig_core::SCHEMA_VERSION,
            "pid": pid,
            "profile": p,
            "heap": heap,
            "heap_growth": (heap.len() >= 2).then_some(&growth),
            "leaks": leaks,
            "alloc_sites": alloc,
            "notices": notices,
        }));
        return i32::from(failed);
    }
    if let Some(p) = &profile {
        println!("{}", human_profile(p, c.top));
    }
    for h in &heap {
        println!("{}", human_heap(h));
    }
    if heap.len() >= 2 {
        println!(
            "heap growth over {}: malloc {}, footprint {}{}",
            human_duration(growth.span_ms),
            growth
                .malloc_delta
                .map(signed)
                .unwrap_or_else(|| "-".into()),
            growth
                .footprint_delta
                .map(signed)
                .unwrap_or_else(|| "-".into()),
            growth
                .bytes_per_sec
                .map(|r| format!(", trend {}/s", signed(r.round() as i64)))
                .unwrap_or_default()
        );
    }
    if let Some(l) = &leaks {
        println!("{}", human_leaks(l));
    }
    if let Some(a) = &alloc {
        println!("{}", human_alloc_sites(a, c.top));
    }
    for n in &notices {
        eprintln!("earwig: {n}");
    }
    i32::from(failed)
}

fn signed(d: i64) -> String {
    if d < 0 {
        format!("-{}", human_bytes(d.unsigned_abs()))
    } else {
        format!("+{}", human_bytes(d as u64))
    }
}

pub fn run(
    command: &[String],
    o: &StreamOpts,
    p: &ProfileArgs,
    launch: &LaunchArgs,
    json: bool,
) -> i32 {
    let opts = SessionOptions {
        inherit_stdin: true,
        profile: profile_options(p, Some(launch)),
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
    if let Some(path) = &p.export {
        write_export(&session, path, json);
    }
    // Stopping kills the child if --for ended the run first.
    session.stop();
    code.unwrap_or(0)
}
