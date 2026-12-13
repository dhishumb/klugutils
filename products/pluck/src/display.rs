//! Is there a display to run on? (Linux.) `main::run_daemon` asks before
//! it starts the clipboard watcher or the event loop.
//!
//! The bug this answers (seen on a real desktop, 2026-12-12): the machine
//! logs in on a tty and starts X later (xinit, or a display manager that
//! never activates `graphical-session.target`), and `DISPLAY` /
//! `XAUTHORITY` reach the systemd user manager only once X is up
//! (`systemctl --user import-environment DISPLAY XAUTHORITY` in
//! `~/.xinitrc`). systemd started `pluck daemon` at login with no
//! `DISPLAY`: clipboard-rs panicked on its thread, the event loop failed,
//! and the process exited 0, so `Restart=on-failure` never fired and
//! Pluck stayed dead for the whole session.
//!
//! Now, with no display that answers:
//! - **Under the systemd unit** (`launchagent::launched_by_agent`): one
//!   line, then it waits. Every 1, 2, 3, 4, then 5 s (never more) it asks
//!   the user manager for its environment (`systemctl --user
//!   show-environment`) and looks again at its own (an X server that comes
//!   back on the same `DISPLAY`). Once one answers it logs one line and
//!   starts again in place (`exec`, the same pid, so systemd sees nothing
//!   happen) with the manager's `DISPLAY`, `XAUTHORITY` and
//!   `WAYLAND_DISPLAY`: a process keeps the environment it was started
//!   with, so a new start is what takes the imported variables. It never
//!   gives up (the wait costs one `systemctl` call every 5 s), and it
//!   never counts against the unit's start limit. A failed `exec` exits
//!   `NO_DISPLAY_EXIT`, and `Restart=on-failure` starts a new copy, which
//!   systemd gives the manager's environment.
//! - **Anywhere else** (`pluck daemon` from a tty, a test): one line, and
//!   it exits `NO_DISPLAY_EXIT`.
//!
//! "Answers" is checked without talking X: a local `DISPLAY` (`:0`,
//! `unix:0.0`) needs its socket, `/tmp/.X11-unix/X0` or the same name in
//! Linux's abstract namespace, to take a connection; a relative
//! `WAYLAND_DISPLAY` needs `$XDG_RUNTIME_DIR/<name>`. A remote `DISPLAY`
//! (`localhost:10.0`, ssh's) or a socket path is taken as there. A server
//! that answers but refuses Pluck (a wrong `XAUTHORITY`) still fails the
//! event loop, which now exits 1 (a failure: systemd restarts it, within
//! the unit's start limit).

// The decision is pure and tested on every platform; only Linux runs it.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::path::PathBuf;
use std::time::Duration;

/// The exit status of a daemon with no display: `EX_TEMPFAIL`
/// (sysexits.h), nonzero so `Restart=on-failure` applies, and told apart
/// from a crash (1, or a signal).
pub const NO_DISPLAY_EXIT: i32 = 75;

/// The exit status when the event loop could not be made for any other
/// reason.
pub const EVENT_LOOP_EXIT: i32 = 1;

/// The start of the line logged when there is no display; `pluck status`
/// and `pluck doctor` look for it (`log::last_stop_in`).
pub const NO_DISPLAY_LINE: &str = "no display yet";

/// The line logged when starting again with the manager's display failed.
pub const REEXEC_FAILED_LINE: &str = "display: could not start again";

/// The longest wait between two looks.
pub const POLL_CAP: Duration = Duration::from_secs(5);

/// What a new start takes from the user manager: what a restart by
/// systemd would give it. (`WAYLAND_SOCKET` is an inherited fd number,
/// never the manager's to give.)
pub const PASSED: [&str; 3] = ["DISPLAY", "XAUTHORITY", "WAYLAND_DISPLAY"];

/// A socket a display server listens on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Socket {
    Path(PathBuf),
    /// Linux's abstract namespace (Xorg listens there and on the file).
    Abstract(String),
}

/// How far a display variable can be checked without connecting to it.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Target {
    /// Any one of these taking a connection is enough.
    Sockets(Vec<Socket>),
    /// A remote host or a socket path: taken as there.
    Unchecked,
}

/// Where an X `DISPLAY` listens, or None when it is not a display name.
/// Pure.
fn x_target(display: &str) -> Option<Target> {
    let d = display.trim();
    if d.is_empty() {
        return None;
    }
    if d.starts_with('/') {
        return Some(Target::Unchecked);
    }
    let (host, rest) = d.rsplit_once(':')?;
    let number = rest.split('.').next().unwrap_or("");
    let n: u32 = number.parse().ok()?;
    if host.is_empty() || host == "unix" {
        let name = format!("/tmp/.X11-unix/X{n}");
        Some(Target::Sockets(vec![
            Socket::Path(PathBuf::from(&name)),
            Socket::Abstract(name),
        ]))
    } else {
        Some(Target::Unchecked)
    }
}

/// Where a `WAYLAND_DISPLAY` listens. Pure.
fn wayland_target(name: &str, runtime_dir: Option<&str>) -> Option<Target> {
    let n = name.trim();
    if n.is_empty() {
        return None;
    }
    if n.starts_with('/') {
        return Some(Target::Sockets(vec![Socket::Path(PathBuf::from(n))]));
    }
    match runtime_dir.filter(|d| !d.is_empty()) {
        Some(d) => Some(Target::Sockets(vec![Socket::Path(
            PathBuf::from(d).join(n),
        )])),
        None => Some(Target::Unchecked),
    }
}

fn socket_name(s: &Socket) -> String {
    match s {
        Socket::Path(p) => p.display().to_string(),
        Socket::Abstract(n) => format!("@{n}"),
    }
}

/// Is there a display, by these variables (`get`) and these sockets
/// (`answers`)? `Ok` says which (`DISPLAY=:0`), `Err` why not. Pure.
pub fn find(
    get: &dyn Fn(&str) -> Option<String>,
    answers: &dyn Fn(&Socket) -> bool,
) -> Result<String, String> {
    let set = |k: &str| get(k).filter(|v| !v.trim().is_empty());
    if set("WAYLAND_SOCKET").is_some() {
        return Ok("WAYLAND_SOCKET".into());
    }
    let mut why = Vec::new();
    let candidates = [
        (
            "WAYLAND_DISPLAY",
            set("WAYLAND_DISPLAY").map(|v| {
                let t = wayland_target(&v, get("XDG_RUNTIME_DIR").as_deref());
                (v, t)
            }),
        ),
        ("DISPLAY", set("DISPLAY").map(|v| (v.clone(), x_target(&v)))),
    ];
    for (var, found) in candidates {
        let Some((value, target)) = found else {
            continue;
        };
        match target {
            None => why.push(format!("{var}={value} is not a display name")),
            Some(Target::Unchecked) => return Ok(format!("{var}={value}")),
            Some(Target::Sockets(sockets)) => {
                if sockets.iter().any(answers) {
                    return Ok(format!("{var}={value}"));
                }
                why.push(format!(
                    "nothing answers on {var}={value} ({})",
                    sockets
                        .iter()
                        .map(socket_name)
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
        }
    }
    if why.is_empty() {
        Err("DISPLAY, WAYLAND_DISPLAY and WAYLAND_SOCKET are not set".into())
    } else {
        Err(why.join("; "))
    }
}

/// The wait before look number `attempt` (from 0): 1, 2, 3, 4, then 5 s.
/// Pure.
pub fn poll_delay(attempt: u32) -> Duration {
    Duration::from_secs(u64::from(attempt.saturating_add(1))).min(POLL_CAP)
}

/// `systemctl --user show-environment` as (name, value) pairs. A value
/// systemd had to quote (`$'…'`) is unquoted. Pure.
pub fn parse_show_environment(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| {
            let (k, v) = l.split_once('=')?;
            if k.is_empty() || !k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                return None;
            }
            Some((k.to_string(), unquote(v)))
        })
        .collect()
}

/// A `$'…'` value as systemd writes one (`\\`, `\'`, `\"`, `\n`, `\t`);
/// anything else as it is.
fn unquote(v: &str) -> String {
    let Some(inner) = v.strip_prefix("$'").and_then(|s| s.strip_suffix('\'')) else {
        return v.to_string();
    };
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some(o) => out.push(o),
            None => out.push('\\'),
        }
    }
    out
}

fn lookup(vars: &[(String, String)], k: &str) -> Option<String> {
    vars.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone())
}

#[cfg(target_os = "linux")]
fn answers(s: &Socket) -> bool {
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::net::{SocketAddr, UnixStream};
    match s {
        Socket::Path(p) => UnixStream::connect(p).is_ok(),
        Socket::Abstract(n) => SocketAddr::from_abstract_name(n.as_bytes())
            .and_then(|a| UnixStream::connect_addr(&a))
            .is_ok(),
    }
}

#[cfg(target_os = "linux")]
fn own(k: &str) -> Option<String> {
    std::env::var(k).ok()
}

/// Return when there is a display; otherwise wait for one (`under_unit`)
/// or exit `NO_DISPLAY_EXIT`. See the module docs.
#[cfg(target_os = "linux")]
pub fn ensure(under_unit: bool) {
    let why = match find(&own, &answers) {
        Ok(_) => return,
        Err(why) => why,
    };
    if !under_unit {
        say!(
            "{NO_DISPLAY_LINE} ({why}); exiting with status {NO_DISPLAY_EXIT} \
             (the systemd unit, {}, waits for one and starts by itself)",
            crate::launchagent::unit_name_for(&crate::launchagent::label())
        );
        crate::log::flush();
        std::process::exit(NO_DISPLAY_EXIT);
    }
    say!(
        "{NO_DISPLAY_LINE} ({why}); waiting for the session's DISPLAY \
         (systemctl --user show-environment, every {} s at most), then starting",
        POLL_CAP.as_secs()
    );
    let started = std::time::Instant::now();
    let mut said_failure = false;
    let mut attempt = 0u32;
    loop {
        std::thread::sleep(poll_delay(attempt));
        attempt = attempt.saturating_add(1);
        let waited = started.elapsed().as_secs();
        // An X server back on the DISPLAY this process has.
        if let Ok(desc) = find(&own, &answers) {
            say!("display: {desc} answers after {waited} s; starting");
            return;
        }
        match manager_env() {
            Ok(vars) => {
                said_failure = false;
                let get = |k: &str| {
                    lookup(&vars, k).or_else(|| (k == "XDG_RUNTIME_DIR").then(|| own(k)).flatten())
                };
                if let Ok(desc) = find(&get, &answers) {
                    say!(
                        "display: the session has {desc} after {waited} s; \
                         starting again with it"
                    );
                    reexec(&vars);
                }
            }
            Err(e) if !said_failure => {
                say!("display: {e}; still waiting");
                said_failure = true;
            }
            Err(_) => {}
        }
    }
}

/// The user manager's environment.
#[cfg(target_os = "linux")]
fn manager_env() -> Result<Vec<(String, String)>, String> {
    let out = std::process::Command::new("systemctl")
        .args(["--user", "show-environment"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("systemctl --user show-environment: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "systemctl --user show-environment → {}",
            out.status
        ));
    }
    Ok(parse_show_environment(&String::from_utf8_lossy(
        &out.stdout,
    )))
}

/// Start this program again in place, with the manager's display
/// variables (`PASSED`; one the manager lacks is removed). stderr goes to
/// the unit's own log (`systemd.log`, as the unit set it): the log pipe
/// `log::install` put on fd 2 has no reader after the exec. Returns only
/// by exiting.
#[cfg(target_os = "linux")]
fn reexec(vars: &[(String, String)]) -> ! {
    use std::os::unix::process::CommandExt;
    let err = match std::env::current_exe() {
        Ok(exe) => {
            let mut cmd = std::process::Command::new(exe);
            cmd.args(std::env::args_os().skip(1));
            for k in PASSED {
                match lookup(vars, k) {
                    Some(v) => cmd.env(k, v),
                    None => cmd.env_remove(k),
                };
            }
            let stderr = crate::paths::file(crate::brand::LAUNCHD_LOG_FILE)
                .and_then(|p| {
                    std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(p)
                        .ok()
                })
                .map(std::process::Stdio::from)
                .unwrap_or_else(std::process::Stdio::null);
            cmd.stderr(stderr);
            crate::log::flush();
            cmd.exec().to_string()
        }
        Err(e) => format!("current_exe: {e}"),
    };
    say!(
        "{REEXEC_FAILED_LINE} ({err}); exiting with status {NO_DISPLAY_EXIT} \
         for systemd to start a new copy"
    );
    crate::log::flush();
    std::process::exit(NO_DISPLAY_EXIT);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> + use<> {
        let v: Vec<(String, String)> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |k| lookup(&v, k)
    }

    fn none_answer(_: &Socket) -> bool {
        false
    }

    fn all_answer(_: &Socket) -> bool {
        true
    }

    /// The observed bug: systemd started the daemon with none of the
    /// three set. That is no display, whatever answers.
    #[test]
    fn no_variables_is_no_display() {
        let e = find(&env(&[]), &all_answer).unwrap_err();
        assert_eq!(e, "DISPLAY, WAYLAND_DISPLAY and WAYLAND_SOCKET are not set");
        // Set but empty is not set.
        let e = find(
            &env(&[("DISPLAY", ""), ("WAYLAND_DISPLAY", " ")]),
            &all_answer,
        );
        assert!(e.is_err(), "{e:?}");
    }

    #[test]
    fn a_local_display_needs_its_socket_to_answer() {
        let only_x0_file = |s: &Socket| *s == Socket::Path("/tmp/.X11-unix/X0".into());
        let only_x0_abstract = |s: &Socket| *s == Socket::Abstract("/tmp/.X11-unix/X0".into());
        for d in [":0", ":0.0", "unix:0", "unix:0.1"] {
            let e = env(&[("DISPLAY", d)]);
            assert_eq!(find(&e, &only_x0_file), Ok(format!("DISPLAY={d}")));
            assert_eq!(find(&e, &only_x0_abstract), Ok(format!("DISPLAY={d}")));
        }
        // A stale DISPLAY (X has gone, the manager still has it).
        let e = find(&env(&[("DISPLAY", ":1")]), &only_x0_file).unwrap_err();
        assert_eq!(
            e,
            "nothing answers on DISPLAY=:1 (/tmp/.X11-unix/X1, @/tmp/.X11-unix/X1)"
        );
    }

    #[test]
    fn a_remote_display_or_a_socket_path_is_taken_as_there() {
        for d in [
            "localhost:10.0",
            "10.0.0.2:0",
            "/private/tmp/x/org.xquartz:0",
        ] {
            assert_eq!(
                find(&env(&[("DISPLAY", d)]), &none_answer),
                Ok(format!("DISPLAY={d}"))
            );
        }
    }

    #[test]
    fn a_display_that_is_not_a_name_is_said() {
        for d in ["foo", ":x", ":"] {
            let e = find(&env(&[("DISPLAY", d)]), &all_answer).unwrap_err();
            assert_eq!(e, format!("DISPLAY={d} is not a display name"));
        }
    }

    #[test]
    fn wayland_counts_when_its_socket_answers() {
        assert_eq!(
            find(&env(&[("WAYLAND_SOCKET", "3")]), &none_answer),
            Ok("WAYLAND_SOCKET".into())
        );
        let wl = env(&[
            ("WAYLAND_DISPLAY", "wayland-0"),
            ("XDG_RUNTIME_DIR", "/run/user/1000"),
        ]);
        let at = |s: &Socket| *s == Socket::Path("/run/user/1000/wayland-0".into());
        assert_eq!(find(&wl, &at), Ok("WAYLAND_DISPLAY=wayland-0".into()));
        assert!(find(&wl, &none_answer).is_err());
        // No runtime dir: libwayland's to judge.
        assert_eq!(
            find(&env(&[("WAYLAND_DISPLAY", "wayland-0")]), &none_answer),
            Ok("WAYLAND_DISPLAY=wayland-0".into())
        );
        // A dead Wayland socket, a live X: X.
        let both = env(&[
            ("WAYLAND_DISPLAY", "wayland-0"),
            ("XDG_RUNTIME_DIR", "/run/user/1000"),
            ("DISPLAY", ":0"),
        ]);
        let x_only = |s: &Socket| matches!(s, Socket::Path(p) if p.starts_with("/tmp/.X11-unix"));
        assert_eq!(find(&both, &x_only), Ok("DISPLAY=:0".into()));
        let e = find(&both, &none_answer).unwrap_err();
        assert!(
            e.starts_with("nothing answers on WAYLAND_DISPLAY=wayland-0 (/run/user/1000/wayland-0); nothing answers on DISPLAY=:0"),
            "{e}"
        );
    }

    /// Steady and capped: never a busy loop, never longer than 5 s.
    #[test]
    fn the_wait_grows_to_five_seconds_and_stays_there() {
        let secs: Vec<u64> = (0..8).map(|a| poll_delay(a).as_secs()).collect();
        assert_eq!(secs, [1, 2, 3, 4, 5, 5, 5, 5]);
        assert_eq!(poll_delay(u32::MAX), POLL_CAP);
    }

    #[test]
    fn the_managers_environment_is_read() {
        let text = "HOME=/home/x\nLANG=en_GB.UTF-8\nDISPLAY=:0\n\
                    XAUTHORITY=$'/home/x/my \\'auth\\''\nPATH=/usr/bin:/bin\nnot a line\n";
        let vars = parse_show_environment(text);
        assert_eq!(lookup(&vars, "DISPLAY").as_deref(), Some(":0"));
        assert_eq!(
            lookup(&vars, "XAUTHORITY").as_deref(),
            Some("/home/x/my 'auth'")
        );
        assert_eq!(lookup(&vars, "PATH").as_deref(), Some("/usr/bin:/bin"));
        assert_eq!(lookup(&vars, "WAYLAND_DISPLAY"), None);
        assert_eq!(vars.len(), 5, "{vars:?}");
        // Before X: no DISPLAY in the manager, so no display.
        let before = parse_show_environment("HOME=/home/x\nLANG=C\n");
        assert!(find(&|k| lookup(&before, k), &all_answer).is_err());
    }

    /// Nonzero and not a crash's status: `Restart=on-failure` restarts it,
    /// and the log and `systemctl status` tell it apart.
    #[test]
    fn the_no_display_status_is_a_distinct_failure() {
        assert_ne!(NO_DISPLAY_EXIT, 0);
        assert_ne!(NO_DISPLAY_EXIT, EVENT_LOOP_EXIT);
        assert_ne!(NO_DISPLAY_EXIT, crate::cli::USAGE_EXIT);
        assert_ne!(EVENT_LOOP_EXIT, 0);
    }
}
