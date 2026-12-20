//! `earwig info`, `earwig restart`, `--tap`, and the human lines for the
//! `overview` and `tap` events.

use std::collections::HashSet;
use std::io::{BufRead, IsTerminal, Write};
use std::time::{Duration, Instant};

use earwig_core::overview::{ProcessOverview, StreamKind, env_vars};
use earwig_core::table::{human_bytes, human_duration};
use earwig_core::{RestartOptions, RestartPlan, Session, SessionOptions, TapStatus};
use serde_json::json;

use super::{
    OnSignal, capture_stop_signals, fail, in_process_options, options, print_json, profile_options,
    pump, write_export,
};
use crate::{LaunchArgs, ProfileArgs, StreamOpts};

/// `earwig info <pid>`: one overview of a running process. `env`: also
/// the environment's values (redacted unless `reveal`).
pub fn info(pid: u32, env: bool, reveal: bool, json: bool) -> i32 {
    let o = match earwig_core::process_overview(pid, Duration::from_millis(500)) {
        Ok(o) => o,
        Err(e) => return fail(json, &e.to_string()),
    };
    let vars = env.then(|| match earwig_core::platform::proc_args_full(pid) {
        Ok(a) => Ok(env_vars(&a.env, true, reveal)),
        Err(e) => Err(e),
    });
    if json {
        let mut v = serde_json::to_value(&o).unwrap_or_default();
        if let Some(vars) = vars {
            v["env"]["values"] = match vars {
                Ok(list) => serde_json::to_value(list).unwrap_or_default(),
                Err(e) => json!({ "error": e }),
            };
        }
        return print_json(&v);
    }
    print!("{}", human_overview(&o));
    if let Some(vars) = vars {
        match vars {
            Ok(list) => {
                println!(
                    "\nEnvironment (values{}):",
                    if reveal { "" } else { "; secrets redacted" }
                );
                for v in list {
                    println!("  {}={}", v.name, v.value.unwrap_or_default());
                }
            }
            Err(e) => println!("\nEnvironment: {e}"),
        }
    }
    0
}

fn stream_line(name: &str, s: &earwig_core::StdStream) -> String {
    format!("  {name:<7} {}", s.describe())
}

/// The overview as a few readable sections.
pub fn human_overview(o: &ProcessOverview) -> String {
    use std::fmt::Write as _;
    let mut s = String::new();
    let p = &o.process;
    let _ = writeln!(s, "Process");
    let _ = writeln!(
        s,
        "  {} (pid {}){}",
        p.name,
        p.pid,
        p.user
            .as_deref()
            .map(|u| format!(", user {u}"))
            .unwrap_or_default()
    );
    if let Some(parent) = &p.parent {
        let _ = writeln!(s, "  parent  {}", parent.label());
    }
    if let Some(e) = &p.executable {
        let _ = writeln!(s, "  exe     {e}");
    }
    match (&p.argv_note, p.argv.is_empty()) {
        (Some(n), true) => {
            let _ = writeln!(s, "  argv    ({n})");
        }
        _ => {
            let _ = writeln!(s, "  argv    {}", p.argv.join(" "));
        }
    }
    let _ = writeln!(
        s,
        "  cwd     {}",
        p.cwd.as_deref().or(p.cwd_note.as_deref()).unwrap_or("?")
    );
    if let Some(st) = p.started_ms {
        let up = earwig_core::now_ms().saturating_sub(st);
        let _ = writeln!(
            s,
            "  started {} ago{}",
            human_duration(up),
            p.state
                .as_deref()
                .map(|x| format!(", {x}"))
                .unwrap_or_default()
        );
    }
    let _ = writeln!(s, "{}", stream_line("stdin", &p.stdin));
    let _ = writeln!(s, "{}", stream_line("stdout", &p.stdout));
    let _ = writeln!(s, "{}", stream_line("stderr", &p.stderr));
    if !p.children.is_empty() {
        let kids: Vec<String> = p.children.iter().map(|c| c.label()).collect();
        let _ = writeln!(s, "  children {}", kids.join(", "));
    }
    if [&p.stdout, &p.stderr]
        .iter()
        .any(|x| x.kind == StreamKind::Terminal)
    {
        let _ = writeln!(
            s,
            "  note    prints to its terminal; {} lets no other program read that. `earwig restart {}` runs it under earwig to see its output.",
            if cfg!(target_os = "linux") {
                "Linux"
            } else {
                "macOS"
            },
            p.pid
        );
    }
    let _ = writeln!(s, "\nResources");
    match &o.resources {
        Some(r) => {
            let _ = writeln!(
                s,
                "  cpu {}  memory {} (footprint {})  threads {}  files {}  sockets {}",
                r.cpu_pct()
                    .map(|c| format!("{c:.1}%"))
                    .unwrap_or_else(|| "-".into()),
                r.resident_bytes
                    .map(human_bytes)
                    .unwrap_or_else(|| "-".into()),
                r.footprint_bytes
                    .map(human_bytes)
                    .unwrap_or_else(|| "-".into()),
                r.threads
                    .map(|t| t.to_string())
                    .unwrap_or_else(|| "-".into()),
                r.open_files
                    .map(|t| t.to_string())
                    .unwrap_or_else(|| "-".into()),
                r.sockets
                    .map(|t| t.to_string())
                    .unwrap_or_else(|| "-".into()),
            );
        }
        None => {
            let _ = writeln!(
                s,
                "  {}",
                o.resources_note.as_deref().unwrap_or("not known")
            );
        }
    }
    let n = &o.network;
    let _ = writeln!(s, "\nNetwork");
    if n.listening.is_empty() {
        let _ = writeln!(s, "  listening: none");
    } else {
        let l: Vec<String> = n
            .listening
            .iter()
            .map(|l| format!("{}:{}", l.address, l.port))
            .collect();
        let _ = writeln!(s, "  listening {}", l.join(", "));
    }
    let _ = writeln!(
        s,
        "  open connections: {} in, {} out",
        n.inbound_open, n.outbound_open
    );
    for r in &n.top_remotes {
        let _ = writeln!(
            s,
            "    {} x{}{}",
            r.name,
            r.connections,
            r.service
                .as_deref()
                .map(|x| format!(" ({x})"))
                .unwrap_or_default()
        );
    }
    if let Some(note) = &n.note {
        let _ = writeln!(s, "  {note}");
    }
    let c = &o.code;
    let _ = writeln!(s, "\nCode");
    if let Some(rt) = &c.runtime {
        let _ = writeln!(
            s,
            "  runtime {}{}{}",
            rt.kind.label(),
            rt.version
                .as_deref()
                .map(|v| format!(" {v}"))
                .unwrap_or_default(),
            rt.venv
                .as_deref()
                .map(|v| format!(" (venv {v})"))
                .unwrap_or_default()
        );
    }
    if !c.frameworks.is_empty() {
        let _ = writeln!(s, "  frameworks {}", c.frameworks.join(", "));
    }
    if let Some(e) = &c.entry {
        let _ = writeln!(s, "  entry   {e}");
    }
    match &c.project {
        Some(pr) => {
            let _ = writeln!(
                s,
                "  project {} ({}) [{}]",
                pr.name.as_deref().unwrap_or("?"),
                pr.root,
                pr.markers.join(", ")
            );
            if let Some(pkg) = &pr.package {
                let _ = writeln!(s, "  package {pkg}");
            }
            if pr.git.is_none() {
                let _ = writeln!(s, "  git     not a git repository");
            }
            if let Some(g) = &pr.git {
                let _ = writeln!(
                    s,
                    "  git     {} {}{}{}",
                    g.branch.as_deref().unwrap_or("?"),
                    g.commit.as_deref().unwrap_or(""),
                    match g.dirty {
                        Some(true) => " (uncommitted changes)",
                        Some(false) => " (clean)",
                        None => "",
                    },
                    g.note
                        .as_deref()
                        .map(|n| format!(" [{n}]"))
                        .unwrap_or_default()
                );
            }
        }
        None => {
            let _ = writeln!(
                s,
                "  project: {}",
                c.project_note.as_deref().unwrap_or("none found")
            );
        }
    }
    if let Some(sym) = &c.symbols {
        let _ = writeln!(s, "  symbols {}", sym.summary);
    }
    if !c.source_files.is_empty() {
        let _ = writeln!(s, "  source files open: {}", c.source_files.join(", "));
    }
    if let Some(n) = &c.source_note {
        let _ = writeln!(s, "  ({n})");
    }
    let _ = writeln!(
        s,
        "\nEnvironment: {} variables (names only; `--env` shows values)",
        o.env.names.len()
    );
    s
}

/// The `overview` event, for `stream` in a terminal: one line.
pub fn human_overview_line(o: &ProcessOverview) -> String {
    let p = &o.process;
    let rt = o
        .code
        .runtime
        .as_ref()
        .map(|r| {
            format!(
                "{}{}",
                r.kind.label(),
                r.version
                    .as_deref()
                    .map(|v| format!(" {v}"))
                    .unwrap_or_default()
            )
        })
        .unwrap_or_else(|| "?".into());
    let project = o
        .code
        .project
        .as_ref()
        .map(|p| match (&p.name, &p.package) {
            (Some(n), Some(pkg)) => format!("{n} (package {pkg})"),
            (Some(n), None) => n.clone(),
            (None, Some(pkg)) => pkg.clone(),
            (None, None) => "-".into(),
        })
        .unwrap_or_else(|| "-".into());
    format!(
        "earwig: {} (pid {}) · {rt} · project {project} · cwd {} · stdout {}",
        p.name,
        p.pid,
        p.cwd.as_deref().unwrap_or("?"),
        p.stdout.describe()
    )
}

/// Marks in `human`'s printed set (flow ids never get this high).
const TAP_SHOWN: u64 = u64::MAX;
const OVERVIEW_SHOWN: u64 = u64::MAX - 1;

/// The `overview` event: one line per app process (it repeats as it
/// changes). A launched program's overview moves from the launcher to the
/// server it starts (`uv run server.py`: Python, not uv) when that one
/// listens, and is printed again then.
pub fn human_overview_event(o: &ProcessOverview, printed: &mut HashSet<u64>) -> Option<String> {
    printed
        .insert(OVERVIEW_SHOWN - u64::from(o.process.pid) - 1)
        .then(|| human_overview_line(o))
}

/// The `tap` event: when it starts, stops or fails.
pub fn human_tap(t: &TapStatus, printed: &mut HashSet<u64>) -> Option<String> {
    if let Some(e) = &t.error {
        return Some(format!("earwig: tap: {e}"));
    }
    if t.running && printed.insert(TAP_SHOWN) {
        return Some(format!(
            "earwig: tapping incoming requests: send them to {} (relayed to {})",
            t.url().unwrap_or_default(),
            t.upstream.as_deref().unwrap_or("?")
        ));
    }
    if !t.running && printed.remove(&TAP_SHOWN) {
        return Some(format!(
            "earwig: tap stopped ({} connections, {} requests)",
            t.connections, t.requests
        ));
    }
    None
}

/// One line when what earwig sees from inside the program changes
/// (requests captured in-process, the Python agent).
pub fn human_in_process(
    s: &earwig_core::InProcessStatus,
    printed: &mut HashSet<u64>,
) -> Option<String> {
    use earwig_core::ProbeState;
    let mut lines = Vec::new();
    for (what, p, base) in [
        ("requests", &s.traffic, 1u64 << 60),
        ("python", &s.python, 1u64 << 61),
    ] {
        let code = match p.state {
            ProbeState::Active => 1,
            ProbeState::Unavailable => 2,
            ProbeState::Off if p.detail.is_some() => 3,
            _ => continue,
        };
        // Once per state, and again when the set of processes changes.
        let key = base | (code << 40) | p.pids.len() as u64;
        if printed.insert(key)
            && let Some(d) = &p.detail
        {
            let _ = what;
            lines.push(format!("earwig: {d}"));
        }
    }
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// Starts `--tap` once the app listens (it may not yet, for `run`).
pub struct Tapper {
    want: Option<u16>,
    upstream: Option<u16>,
    started: bool,
    first: Instant,
    last: Option<Instant>,
    complained: bool,
}

impl Tapper {
    pub fn new(o: &StreamOpts) -> Tapper {
        Tapper {
            // `--tap-to PORT` alone taps on a free port.
            want: o.tap.or(o.tap_to.map(|_| 0)),
            upstream: o.tap_to,
            started: false,
            first: Instant::now(),
            last: None,
            complained: false,
        }
    }

    /// Try (about once a second) until it runs. Returns the tap's status
    /// when it has just started.
    pub fn poll(&mut self, session: &Session) -> Option<TapStatus> {
        let port = self.want?;
        if self.started
            || self
                .last
                .is_some_and(|t| t.elapsed() < Duration::from_secs(1))
        {
            return None;
        }
        self.last = Some(Instant::now());
        match session.start_tap((port != 0).then_some(port), self.upstream) {
            Ok(st) => {
                self.started = true;
                Some(st)
            }
            Err(e) => {
                if !self.complained && self.first.elapsed() > Duration::from_secs(30) {
                    self.complained = true;
                    eprintln!("earwig: --tap: {e} (still trying)");
                }
                None
            }
        }
    }
}

fn print_plan(plan: &RestartPlan, opts: &RestartOptions) {
    eprintln!("earwig restart: {}", plan.why);
    eprintln!(
        "  stop     {} with SIGTERM (SIGKILL after {}s)",
        plan.target.label(),
        opts.term_timeout.as_secs()
    );
    for w in &plan.warnings {
        eprintln!("  note     {w}");
    }
    eprintln!("  then run {}", plan.command_line());
    eprintln!("  exe      {}", plan.executable);
    eprintln!("  in       {}", plan.cwd);
    eprintln!(
        "  env      {} variables as before{}",
        plan.env_names.len(),
        if plan.env_added.is_empty() {
            String::new()
        } else {
            format!(
                ", plus {}",
                plan.env_added
                    .iter()
                    .map(|(k, v)| format!("{k}={v}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            )
        }
    );
    if !plan.ports.is_empty() {
        eprintln!(
            "  ports    waits for {} to be free",
            plan.ports
                .iter()
                .map(u16::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    eprintln!(
        "  The terminal it ran in will show it ended; from now on it runs under this earwig and stops when earwig stops."
    );
}

/// `earwig restart <pid>`: show the plan, confirm, restart, then stream
/// like `earwig run`.
pub fn restart(
    pid: u32,
    yes: bool,
    dry_run: bool,
    o: &StreamOpts,
    p: &ProfileArgs,
    launch: &LaunchArgs,
    json: bool,
) -> i32 {
    let plan = match earwig_core::restart_plan_for(pid) {
        Ok(p) => p,
        Err(e) => return fail(json, &format!("cannot restart pid {pid}: {e}")),
    };
    let ropts = RestartOptions {
        proxy: o.proxy.proxy,
        malloc_stacks: launch.malloc_stacks,
        ..RestartOptions::default()
    };
    if dry_run {
        if json {
            return print_json(&json!({
                "target": plan.target,
                "chain": plan.chain,
                "why": plan.why,
                "executable": plan.executable,
                "argv": plan.argv,
                "cwd": plan.cwd,
                "env_names": plan.env_names,
                "env_added": plan.env_added,
                "ports": plan.ports,
                "warnings": plan.warnings,
            }));
        }
        print_plan(&plan, &ropts);
        return 0;
    }
    if !json {
        print_plan(&plan, &ropts);
    }
    if !yes {
        if !std::io::stdin().is_terminal() {
            return fail(json, "not restarting without confirmation: pass --yes");
        }
        eprint!("Restart it? [y/N] ");
        let _ = std::io::stderr().flush();
        let mut answer = String::new();
        let _ = std::io::stdin().lock().read_line(&mut answer);
        if !matches!(answer.trim(), "y" | "Y" | "yes") {
            eprintln!("earwig: not restarted; nothing was changed");
            return 1;
        }
    }
    let watched = match Session::attach_with(
        pid,
        SessionOptions {
            connections: false,
            logs: false,
            ..SessionOptions::default()
        },
    ) {
        Ok(s) => s,
        Err(e) => return fail(json, &e.to_string()),
    };
    let opts = SessionOptions {
        profile: profile_options(p, Some(launch)),
        in_process: in_process_options(launch),
        ..options(o)
    };
    let session = match watched.restart(&plan, &ropts, opts) {
        Ok(s) => s,
        Err(e) => return fail(json, &format!("restart failed: {e}")),
    };
    drop(watched);
    // As `run`: Ctrl-C reaches the program, a signal sent to earwig alone
    // is passed on; earwig waits for its end.
    capture_stop_signals();
    let code = pump(&session, o, json, OnSignal::Forward);
    if let Some(path) = &p.export {
        write_export(&session, path, json);
    }
    session.stop();
    code.unwrap_or(0)
}
