//! The command-line surface. Every command has a `--json` form; `stream`
//! and `run` emit one schema-versioned event per line.

use std::collections::HashSet;
use std::io::{IsTerminal, Write};
use std::process::Command;
use std::time::{Duration, Instant};

use earwig_core::install::{self, InstallPlan};
use earwig_core::proxy::{self, ProxyOptions};
use earwig_core::table::{clock, human_bytes, human_duration, human_us};
use earwig_core::{
    AllocSites, ConnState, Envelope, Event, Flow, FlowKind, HeapSnapshot, LeakReport,
    ProfileOptions, ProfileRequest, ProfileSample, Runtime, Session, SessionOptions, UnifiedLog,
    capabilities, list_listeners, pct,
};
use serde_json::json;

use crate::{LaunchArgs, ProfileArgs, ProxyArgs, StreamOpts, UnifiedLogArg};

mod aws;
mod extra;
mod shells;

pub use aws::aws_summary;
pub use extra::{info, restart};
pub use shells::{install_shell, proxy_off, proxy_on, uninstall_shell};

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
    if f.os == "linux" {
        println!(
            "  {} capture helper {}",
            yn(f.helper_installed),
            install::HELPER
        );
        println!(
            "  {} it has the raw-socket capability ({})",
            yn(f.helper_capable),
            install::HELPER_CAPS
        );
        println!("  {} {} may run it", yn(f.helper_runnable), f.user);
        println!(
            "  {} it is this earwig's (helper version {})",
            yn(f.helper_current),
            install::HELPER_VERSION
        );
        println!(
            "  {} this process may capture by itself (root)",
            yn(f.self_capable)
        );
        if let Some(n) = &st.next_step {
            println!("next: {n}");
        }
        return;
    }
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
///
/// Without `--user`, the shell integration (no sudo) comes first, so it is
/// in place even when the privileged step is declined or fails.
pub fn install(
    dry_run: bool,
    status: bool,
    user: Option<&str>,
    shells: &[proxy::shell::Shell],
    json: bool,
) -> i32 {
    if status {
        let st = install::status(user);
        let sh = shells::shell_status().ok();
        if json {
            return print_json(&json!({
                "schema": earwig_core::SCHEMA_VERSION,
                "install": st,
                "shell": sh,
            }));
        }
        print_status(&st);
        if let Some(sh) = &sh {
            shells::print_shell_status(sh);
        }
        return 0;
    }
    let me = earwig_core::platform::current_user();
    let Some(user) = user.map(str::to_string).or_else(|| me.clone()) else {
        return fail(json, "cannot tell who you are; pass --user NAME");
    };
    let is_self = me.as_deref() == Some(user.as_str());
    let plan = match InstallPlan::new(&user) {
        Ok(p) => p,
        Err(e) => return fail(json, &e),
    };
    let script = plan.install_script();
    // The shell step is per user: only for yourself.
    let own = is_self;
    if dry_run {
        if json {
            return print_json(&json!({
                "user": user,
                "script": script,
                "boot_script": plan.boot_script(),
                "plist": plan.plist(),
            }));
        }
        // stdout stays the script alone (`earwig install --dry-run | sudo sh`).
        if own {
            eprintln!(
                "earwig: install would also add the shell integration block (no sudo); `earwig install --shell-only --dry-run` shows it"
            );
        }
        print!("{script}");
        return 0;
    }
    if !user_exists(&user) {
        return fail(json, &format!("no such user: {user}"));
    }
    let shell_results = if own {
        match shells::install_blocks(shells) {
            Ok(r) => {
                if !json {
                    shells::print_results(&r);
                }
                Some(r)
            }
            Err(e) => {
                // Not fatal for capture: say so and go on.
                eprintln!("earwig: shell integration not installed: {e}");
                None
            }
        }
    } else {
        None
    };
    let before = install::status(Some(&user));
    if install::already_set_up(&before) {
        if json {
            return print_json(
                &json!({ "install": before, "changed": false, "shell": shell_results }),
            );
        }
        println!("earwig: capture already installed; {}", before.summary);
        return 0;
    }
    if !json && cfg!(target_os = "linux") {
        eprintln!(
            "earwig: running the install script as root via sudo (see it with `earwig install --dry-run`):"
        );
        eprintln!(
            "  {} for {user}, a copy of earwig with the raw-socket capability ({})",
            install::HELPER,
            install::HELPER_CAPS
        );
    } else if !json {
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
        return print_json(&json!({ "install": after, "changed": true, "shell": shell_results }));
    }
    print_status(&after);
    0
}

/// `earwig uninstall`: undo `earwig install`.
///
/// The shell integration block goes first (no sudo).
pub fn uninstall(dry_run: bool, json: bool) -> i32 {
    let script = install::uninstall_script();
    if dry_run {
        if json {
            return print_json(&json!({ "script": script, "shell": shells::shell_status().ok() }));
        }
        if shells::shell_status().is_ok_and(|v| v.iter().any(|s| s.installed)) {
            eprintln!(
                "earwig: uninstall would also remove the shell integration block; `earwig uninstall --shell-only --dry-run` shows where"
            );
        }
        print!("{script}");
        return 0;
    }
    let shell_results = match shells::remove_blocks() {
        Ok(r) => {
            if !json {
                for r in r
                    .iter()
                    .filter(|r| r.change == proxy::rc::RcChange::Removed)
                {
                    println!(
                        "earwig: removed the earwig block from {}",
                        r.target.display()
                    );
                }
            }
            Some(r)
        }
        Err(e) => {
            eprintln!("earwig: shell integration not removed: {e}");
            None
        }
    };
    let installed = [install::PLIST, install::DIR, install::HELPER_DIR]
        .iter()
        .any(|p| std::path::Path::new(p).exists());
    if !installed {
        if json {
            return print_json(&json!({ "changed": false, "shell": shell_results }));
        }
        println!("earwig: packet capture is not installed; nothing to undo with sudo");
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

/// What earwig loads into a program it starts.
pub(crate) fn in_process_options(launch: &LaunchArgs) -> earwig_core::InProcessOptions {
    if launch.no_in_process {
        earwig_core::InProcessOptions::OFF
    } else {
        earwig_core::InProcessOptions::ON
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
                    if cfg!(target_os = "macos") {
                        println!(
                            "If you trusted the CA in a keychain, remove that too (see `earwig proxy ca --trust-instructions`)."
                        );
                    }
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

/// Set by SIGINT, SIGTERM or SIGHUP while `earwig proxy` runs.
static STOP_SIGNAL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

extern "C" fn on_stop_signal(_: libc::c_int) {
    // Async-signal-safe: only an atomic store.
    STOP_SIGNAL.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// `earwig proxy`: the shared proxy, for shells that follow it and
/// programs started with its variables.
///
/// `background`: the proxy `earwig proxy on` starts, detached: no event
/// output (its stdout is a log file), owner "earwig proxy on".
pub fn proxy(
    a: &ProxyArgs,
    duration: Option<f64>,
    reveal: bool,
    background: bool,
    json: bool,
) -> i32 {
    #[cfg(not(feature = "proxy"))]
    {
        let _ = (a, duration, reveal, background);
        fail(
            json,
            "this build has no HTTPS proxy (cargo feature `proxy`)",
        )
    }
    #[cfg(feature = "proxy")]
    {
        use std::sync::atomic::Ordering;
        let json = json || !std::io::stdout().is_terminal();
        let dir = proxy::shared::state_dir();
        let session = match Session::shared_proxy(earwig_core::SharedProxyOptions {
            proxy: proxy_options(a, reveal),
            reveal_secrets: reveal,
            state_dir: Some(dir.clone()),
            owner: if background {
                "earwig proxy on".into()
            } else {
                "earwig proxy".into()
            },
        }) {
            Ok(s) => s,
            Err(e @ earwig_core::Error::SharedProxyRunning(_)) => {
                return fail(
                    json,
                    &format!(
                        "{e}. `earwig proxy status` shows it; `earwig proxy off` turns it off"
                    ),
                );
            }
            Err(e) => return fail(json, &e.to_string()),
        };
        let (Some(addr), Some(st)) = (session.proxy_addr(), session.proxy_status()) else {
            return fail(json, "the proxy did not start");
        };
        // Stop cleanly (removing the state file, so shells let go) on
        // Ctrl-C, kill or a closed terminal.
        for sig in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
            // SAFETY: the handler only stores to an atomic.
            unsafe {
                libc::signal(sig, on_stop_signal as *const () as libc::sighandler_t);
            }
        }
        let cert = std::path::PathBuf::from(st.ca_cert.clone().unwrap_or_default());
        let bundle = std::path::PathBuf::from(st.ca_bundle.clone().unwrap_or_default());
        if background {
            println!(
                "earwig: shared HTTPS proxy on {addr} (pid {}, started by `earwig proxy on`)",
                std::process::id()
            );
            while session.is_running() && !STOP_SIGNAL.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(100));
            }
            session.stop();
            println!("earwig: stopped");
            return 0;
        }
        // stdout carries only events in JSON mode: the settings go to stderr.
        let mut err = std::io::stderr();
        let _ = writeln!(
            err,
            "earwig: shared HTTPS proxy on {addr} (state: {}).\n\
             earwig: shells with the integration follow it at their next prompt ({}).\n\
             earwig: or start programs with these variables (per process; nothing system-wide changes):",
            proxy::shared::state_path(&dir).display(),
            shells::integration_hint()
        );
        for (k, v) in proxy::env_vars(addr, &cert, &bundle) {
            let _ = writeln!(err, "export {k}='{v}'");
        }
        let _ = writeln!(
            err,
            "earwig: running programs cannot be redirected. Ctrl-C stops (shells let go at their next prompt)."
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
            tap_to: None,
            proxy: a.clone(),
        };
        std::thread::scope(|sc| {
            sc.spawn(|| {
                while session.is_running() {
                    if STOP_SIGNAL.load(Ordering::SeqCst) {
                        session.stop();
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            });
            pump(&session, &o, json, OnSignal::Stop);
            session.stop();
        });
        0
    }
}

/// The state as JSON (`earwig proxy --status --json`).
fn shared_status_json(
    dir: &std::path::Path,
    st: &proxy::shared::SharedProxyStatus,
) -> serde_json::Value {
    use proxy::shared::SharedProxyStatus as S;
    let state = match st {
        S::Running(s) | S::Stale { state: s, .. } => Some(s),
        _ => None,
    };
    let reason = match st {
        S::Stale { reason, .. } | S::Invalid { reason } => Some(reason.clone()),
        _ => None,
    };
    json!({
        "schema": earwig_core::SCHEMA_VERSION,
        "state": st.as_str(),
        "running": st.running().is_some(),
        "state_file": proxy::shared::state_path(dir),
        "address": state.map(|s| s.address.to_string()),
        "pid": state.map(|s| s.pid),
        "owner": state.map(|s| s.owner.clone()),
        "ca_cert": state.map(|s| s.ca_cert.clone()),
        "ca_bundle": state.map(|s| s.ca_bundle.clone()),
        "started_ms": state.map(|s| s.started_ms),
        "reason": reason,
    })
}

/// `earwig proxy --status`: exit 0 when a shared proxy runs, 1 when not.
pub fn proxy_status(json: bool) -> i32 {
    let dir = proxy::shared::state_dir();
    let st = proxy::shared::shared_status(&dir);
    let code = if st.running().is_some() { 0 } else { 1 };
    if json {
        let mut v = shared_status_json(&dir, &st);
        v["shell"] = json!(shells::shell_status().ok());
        print_json(&v);
        return code;
    }
    println!("{}", st.describe());
    println!("{}", shells::integration_hint());
    code
}

/// Is `pid` an `earwig proxy` command (the only owner `--stop` signals)?
pub(crate) fn is_earwig_proxy_command(pid: u32) -> bool {
    let Some(p) = earwig_core::platform::process_info(pid) else {
        return false;
    };
    let named = p.name == "earwig"
        || p.path.as_deref().is_some_and(|x| {
            std::path::Path::new(x)
                .file_name()
                .is_some_and(|n| n == "earwig")
        });
    let words: Vec<&str> = p.command.split_whitespace().collect();
    named && words.contains(&"proxy") && !words.iter().any(|w| *w == "--stop" || *w == "--status")
}

/// `earwig shell-init zsh|bash [--default-on]`.
pub fn shell_init(shell: proxy::shell::Shell, default_on: bool, json: bool) -> i32 {
    let earwig = earwig::earwig_command();
    let code = proxy::shell::shell_init(
        shell,
        &proxy::shell::ShellInitOptions {
            default_on,
            state_dir: None,
            earwig: Some(earwig.clone()),
        },
    );
    if json {
        return print_json(&json!({
            "shell": shell.name(),
            "rc_file": shell.rc_file(),
            "setup_line": proxy::shell::setup_line(shell, &earwig),
            "default_on": default_on,
            "state_dir": proxy::shared::state_dir(),
            "code": code,
        }));
    }
    print!("{code}");
    if std::io::stdout().is_terminal() {
        eprintln!(
            "earwig: this is the code, not a change. `earwig install --shell-only` sets your shells up (no sudo); or add `{}` to {} yourself.",
            proxy::shell::setup_line(shell, &earwig),
            shell.rc_file()
        );
    }
    0
}

/// What `human` has printed: flows by id (the last [`PRINTED_FLOWS`]: a
/// stream can run for days), and marks for the one-off lines.
struct Printed {
    flows: earwig_core::aging::RecentIds,
    marks: HashSet<u64>,
}

/// Flow ids remembered as printed. A flow is re-sent only while it is in
/// progress, so a repeat never comes from this far back.
const PRINTED_FLOWS: usize = 16_384;

impl Default for Printed {
    fn default() -> Self {
        Printed {
            flows: earwig_core::aging::RecentIds::new(PRINTED_FLOWS),
            marks: HashSet::new(),
        }
    }
}

/// One line for a flow, printed once: an HTTP exchange when it
/// completes, a TLS connection when its SNI is known, other flows when
/// they end.
fn human_flow(f: &Flow, printed: &mut earwig_core::aging::RecentIds) -> Option<String> {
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
    } else if f.in_process {
        " [in-process]"
    } else {
        ""
    };
    let from = match (&f.process, f.pid) {
        (Some(n), Some(p)) if f.proxied => format!(" from {n} ({p})"),
        _ => String::new(),
    };
    Some(format!(
        "{} {:<6} {arrow} {}:{} {} {} ({}, in {}, out {}){how}{from}{}",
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
    .map(|line| match f.aws.as_deref() {
        Some(a) => format!("{line}\n         {}", aws_line(a)),
        None => line,
    })
}

/// One line about an AWS call: `AWS DynamoDB Query table=Orders
/// us-east-1 · error ... · attempt 2/3 · req 1234`.
pub(crate) fn aws_line(a: &earwig_core::aws::AwsCall) -> String {
    let mut parts = vec![format!("AWS {}", a.title())];
    if let Some(r) = &a.resource {
        parts.push(ellipsize(r, 80));
    }
    if let Some(r) = &a.region {
        parts.push(r.clone());
    }
    let mut extra: Vec<String> = Vec::new();
    if a.encrypted {
        extra.push("encrypted: run with --proxy to see the operation".into());
    }
    if let Some(c) = &a.error_code {
        let m = a
            .error_message
            .as_deref()
            .map(|m| format!(": {}", ellipsize(m, 80)))
            .unwrap_or_default();
        extra.push(format!("error {c}{m}"));
    }
    if a.throttled {
        extra.push("THROTTLED".into());
    }
    if let Some(n) = a.attempt {
        extra.push(match a.max_attempts {
            Some(m) => format!("attempt {n}/{m}"),
            None => format!("attempt {n}"),
        });
    }
    if let (Some(i), Some(o)) = (a.input_tokens, a.output_tokens) {
        extra.push(format!("tokens {i} in, {o} out"));
    }
    if let Some(c) = &a.consumed_capacity {
        extra.push(format!("{c} capacity units"));
    }
    if let Some(n) = a.item_count {
        extra.push(format!("{n} items"));
    }
    if let Some(r) = &a.request_id {
        extra.push(format!("req {r}"));
    }
    let mut out = parts.join(" ");
    for e in extra {
        out.push_str(" · ");
        out.push_str(&e);
    }
    out
}

/// Human-readable form of an event; `None` for ones not worth a line
/// (byte-count updates of connections already shown).
fn human(env: &Envelope, printed: &mut Printed) -> Option<String> {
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
        Event::Flow(f) => human_flow(f, &mut printed.flows),
        Event::Overview(o) => extra::human_overview_event(o, &mut printed.marks),
        Event::Tap(t) => extra::human_tap(t, &mut printed.marks),
        Event::InProcess(s) => extra::human_in_process(s, &mut printed.marks),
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
            "\n  {:>5.1}% {:>5.1}% {:>9} {:>9}  {:<60} {}{}{}",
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
            match f.origin {
                Some(earwig_core::model::CodeOrigin::App) => "  [your code]",
                _ => "",
            },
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
    if let Some(py) = &h.python {
        s.push_str(&format!(
            " · Python (tracemalloc, pid {}) {} in {} blocks, peak {}",
            py.pid,
            human_bytes(py.traced_bytes),
            py.traced_count,
            human_bytes(py.peak_bytes)
        ));
    }
    for n in &h.notes {
        s.push_str(&format!("\n  note: {n}"));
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

/// The last SIGINT, SIGTERM or SIGHUP received (0: none since the last
/// look), for `run`, `stream` and `export`.
static LAST_SIGNAL: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

extern "C" fn on_signal(sig: libc::c_int) {
    // Async-signal-safe: only an atomic store.
    LAST_SIGNAL.store(sig, std::sync::atomic::Ordering::SeqCst);
}

/// Catch SIGINT, SIGTERM and SIGHUP instead of dying of them, so `pump`
/// can act on them (see [`OnSignal`]). Call after spawning a child:
/// handlers, unlike "ignore", are not inherited across `exec`.
fn capture_stop_signals() {
    for sig in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        // SAFETY: the handler only stores to an atomic.
        unsafe {
            libc::signal(sig, on_signal as *const () as libc::sighandler_t);
        }
    }
}

/// What a stop signal does to [`pump`].
#[derive(Clone, Copy)]
pub(crate) enum OnSignal {
    /// Watching a process earwig did not start: stop watching.
    Stop,
    /// A child earwig started (`run`, `restart`): pass the signal on and
    /// keep reading until it exits, at most [`CHILD_GRACE`] after a
    /// SIGTERM or SIGHUP (then the session kills it, and what it started).
    Forward,
}

/// How long a child may take to exit after a forwarded SIGTERM or SIGHUP.
const CHILD_GRACE: Duration = Duration::from_secs(10);

/// Did Ctrl-C at the terminal already reach the child? It does when earwig
/// runs in the terminal's foreground process group (the child shares it).
fn terminal_sent_sigint() -> bool {
    // SAFETY: plain queries of this process and its stdin.
    unsafe { libc::isatty(0) == 1 && libc::tcgetpgrp(0) == libc::getpgrp() }
}

/// Print events until the process exits, the deadline passes, stdout
/// closes or a stop signal says so ([`OnSignal`]). Returns the process's
/// exit code when known.
fn pump(session: &Session, o: &StreamOpts, json: bool, on_signal: OnSignal) -> Option<i32> {
    let rx = session.subscribe();
    let mut deadline = o
        .duration
        .map(|s| Instant::now() + Duration::from_secs_f64(s.max(0.0)));
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let mut printed = Printed::default();
    let mut tapper = extra::Tapper::new(o);
    loop {
        let sig = LAST_SIGNAL.swap(0, std::sync::atomic::Ordering::SeqCst);
        if sig != 0 {
            match on_signal {
                OnSignal::Stop => return None,
                OnSignal::Forward => {
                    // The terminal sent a Ctrl-C to the whole process
                    // group (the program has it already): only remember
                    // what it started, so `stop` ends what outlives it.
                    let from_terminal = sig == libc::SIGINT && terminal_sent_sigint();
                    session.signal_launched(if from_terminal { 0 } else { sig });
                    if sig != libc::SIGINT {
                        let grace = Instant::now() + CHILD_GRACE;
                        deadline = Some(deadline.map_or(grace, |d| d.min(grace)));
                    }
                }
            }
        }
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
    // Ctrl-C (or a kill) ends the watch, not the watched process; the
    // export is still written.
    capture_stop_signals();
    pump(&session, o, json, OnSignal::Stop);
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
    // `--tap` records requests sent to the tap, as with `stream`.
    let mut tapper = extra::Tapper::new(o);
    // Ctrl-C (or a kill) ends the recording early; the file is still written.
    capture_stop_signals();
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        if let Some(t) = tapper.poll(&session) {
            // Nothing else is printed while recording: say where to send.
            eprintln!(
                "earwig: tapping incoming requests: send them to {} (relayed to {})",
                t.url().unwrap_or_default(),
                t.upstream.as_deref().unwrap_or("?")
            );
        }
        if LAST_SIGNAL.swap(0, std::sync::atomic::Ordering::SeqCst) != 0 {
            break;
        }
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
        in_process: in_process_options(launch),
        ..options(o)
    };
    let session = match Session::launch_with(command, opts) {
        Ok(s) => s,
        Err(e) => return fail(json, &e.to_string()),
    };
    // Ctrl-C at the terminal reaches the child (same process group);
    // earwig keeps running until the child has exited so its last lines
    // and exit code are shown. A SIGINT, SIGTERM or SIGHUP sent to earwig
    // alone (`kill`, a supervisor, a script) is passed on to the child, so
    // it is never left running without earwig, and the export is written.
    capture_stop_signals();
    let code = pump(&session, o, json, OnSignal::Forward);
    if let Some(path) = &p.export {
        write_export(&session, path, json);
    }
    // Stopping kills the child if --for ended the run first.
    session.stop();
    code.unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stream_remembers_a_bounded_number_of_printed_flows() {
        let mut printed = Printed::default();
        let done = |id: u64| Flow {
            id,
            end_ms: Some(1),
            ..Flow::default()
        };
        for id in 1..=(3 * PRINTED_FLOWS as u64) {
            assert!(human_flow(&done(id), &mut printed.flows).is_some());
        }
        assert!(printed.flows.len() <= PRINTED_FLOWS);
        let last = 3 * PRINTED_FLOWS as u64;
        assert!(
            human_flow(&done(last), &mut printed.flows).is_none(),
            "a recent flow is printed once"
        );
    }
}
