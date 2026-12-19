//! The command-line surface. Every command has a `--json` form; `stream`
//! and `run` emit one schema-versioned event per line.

use std::io::{IsTerminal, Write};
use std::time::{Duration, Instant};

use earwig_core::table::{clock, human_bytes};
use earwig_core::{
    ConnState, Envelope, Event, Session, SessionOptions, UnifiedLog, capabilities, list_listeners,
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
    0
}

fn options(o: &StreamOpts) -> SessionOptions {
    SessionOptions {
        connections: !o.no_connections,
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

/// Human-readable form of an event; `None` for ones not worth a line
/// (byte-count updates of connections already shown).
fn human(env: &Envelope) -> Option<String> {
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
            human(&env)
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
