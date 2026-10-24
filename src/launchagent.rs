//! The launchd LaunchAgent that supervises the daemon, and the
//! `hoarder daemon start|stop|restart|install|uninstall|status` controls.
//!
//! `~/Library/LaunchAgents/Hoarder.plist`, label `Hoarder` — the same file
//! and label the `auto-launch` crate used before 2.6.0, so an upgrade
//! replaces the old plist in place. Beyond `RunAtLoad` it sets `KeepAlive`
//! (launchd restarts the daemon whenever it exits, after a crash too),
//! `ThrottleInterval` 5 s and `StandardErrorPath` `~/.hoarder/launchd.log`
//! (only what is printed before `log::install` lands there). It runs
//! `hoarder daemon` explicitly; a bare `hoarder` picks a role (see
//! `cli::role`).
//!
//! **Scratch label.** With `$HOARDER_HOME` set, the label is
//! `Hoarder.scratch-<8 hex digits of an FNV-1a hash of the path>` (plist
//! `~/Library/LaunchAgents/<label>.plist`), and the plist passes
//! `HOARDER_HOME` (and `HOARDER_ISOLATED`, when set) to the job. A scratch
//! instance can therefore exercise install / start / stop / uninstall
//! without ever touching the real `Hoarder` agent, and its job runs
//! against the scratch data dir, never `~/.hoarder`. A scratch daemon
//! still never installs or loads an agent by itself (`sync_on_startup`
//! is skipped); only the explicit commands do.
//!
//! Because of `KeepAlive`, three things need care:
//! - A launchd-started copy that finds another instance running must not
//!   exit (launchd would restart it every 5 s); `main` makes it wait for
//!   the instance lock instead (`launched_by_agent`).
//! - Quit must unload the agent first or launchd brings the daemon
//!   straight back (`before_quit`); `stop` boots it out for the same
//!   reason.
//! - `launchctl bootout` stops the job's process, so a copy that *is* the
//!   job never boots itself out from `install`/`uninstall`; the change to
//!   the plist file applies at the next login (or after Quit).
//!
//! Other platforms: every operation returns "unsupported on this
//! platform"; the daemon controls that only need the socket still try it.

use std::ffi::OsStr;
use std::time::{Duration, Instant};

use crate::ipc::{self, Request, Response};

/// The real agent's launchd label, plist file name and the value launchd
/// puts in `XPC_SERVICE_NAME` for the job's process. Milestone 5 changes
/// it (with the bundle id) to `com.dhishumb.pluck`.
pub const LABEL: &str = "Hoarder";

/// `install`/`start` on a machine without the agent.
pub const NOT_INSTALLED: &str = "the LaunchAgent is not installed (hoarder daemon install)";

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub const UNSUPPORTED: &str = "unsupported on this platform";

/// 64-bit FNV-1a: stable across Rust releases (unlike `DefaultHasher`), so
/// a scratch home keeps its label between builds.
fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// The label for a data dir override (`$HOARDER_HOME`): `LABEL` without
/// one, `Hoarder.scratch-<hash>` with one. Pure.
pub fn label_for(home_override: Option<&OsStr>) -> String {
    match home_override {
        Some(h) if !h.is_empty() => {
            format!("{LABEL}.scratch-{:08x}", fnv1a(h.as_encoded_bytes()) as u32)
        }
        _ => LABEL.to_string(),
    }
}

/// This process's label (see the module docs).
pub fn label() -> String {
    label_for(std::env::var_os(crate::paths::HOME_ENV).as_deref())
}

/// Environment the job needs: a scratch agent must run against its
/// scratch data dir (and stay isolated if the installer was).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn job_env() -> Vec<(String, String)> {
    if !crate::paths::home_overridden() {
        return Vec::new();
    }
    [crate::paths::HOME_ENV, crate::store::ISOLATED_ENV]
        .iter()
        .filter_map(|k| {
            let v = std::env::var(k).ok()?;
            (!v.is_empty()).then(|| (k.to_string(), v))
        })
        .collect()
}

/// What to register: the executable itself. launchd execs the path
/// directly, so it must be the binary, not the `.app` directory. Running
/// the binary inside a bundle still honours the bundle's `Info.plist`
/// (`LSUIElement`), because NSBundle.mainBundle resolves from the
/// executable path.
fn launch_path() -> Option<String> {
    Some(std::env::current_exe().ok()?.to_string_lossy().to_string())
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The LaunchAgent plist: `label` runs `exe daemon`, launchd's own stderr
/// goes to `stderr_path`, and `env` (empty for the real agent) becomes
/// `EnvironmentVariables`. Pure so the content can be tested; a plist
/// that differs from this no longer matches `plist_is_current` and is
/// rewritten on the next start.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn plist_xml(label: &str, exe: &str, stderr_path: &str, env: &[(String, String)]) -> String {
    let env_xml = if env.is_empty() {
        String::new()
    } else {
        let mut s = String::from("\t<key>EnvironmentVariables</key>\n\t<dict>\n");
        for (k, v) in env {
            s.push_str(&format!(
                "\t\t<key>{}</key>\n\t\t<string>{}</string>\n",
                xml_escape(k),
                xml_escape(v)
            ));
        }
        s.push_str("\t</dict>\n");
        s
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>{label}</string>
	<key>ProgramArguments</key>
	<array>
		<string>{exe}</string>
		<string>daemon</string>
	</array>
	<key>RunAtLoad</key>
	<true/>
	<key>KeepAlive</key>
	<true/>
	<key>ThrottleInterval</key>
	<integer>5</integer>
	<key>ProcessType</key>
	<string>Interactive</string>
	<key>StandardErrorPath</key>
	<string>{stderr}</string>
{env_xml}</dict>
</plist>
"#,
        label = xml_escape(label),
        exe = xml_escape(exe),
        stderr = xml_escape(stderr_path),
    )
}

/// The loaded job as `launchctl print` describes it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AgentStatus {
    /// `running`, `not running`, … (launchd's `state`).
    pub state: String,
    pub pid: Option<u32>,
    /// `exit code 1`, `signal Terminated: 15`, or None if it never exited.
    pub last_exit: Option<String>,
    /// How many times launchd has started it since it was loaded.
    pub runs: Option<u32>,
}

/// Parse `launchctl print gui/<uid>/<label>`. Only the job's own
/// top-level keys count (one tab of indent); nested dictionaries (event
/// sources, coalitions) have their own `state` lines. Pure.
pub fn parse_print(text: &str) -> AgentStatus {
    let mut st = AgentStatus::default();
    for line in text.lines() {
        let Some(body) = line.strip_prefix('\t') else {
            continue;
        };
        if body.starts_with('\t') {
            continue;
        }
        let Some((key, value)) = body.split_once(" = ") else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "state" => st.state = value.to_string(),
            "pid" => st.pid = value.parse().ok(),
            "runs" => st.runs = value.parse().ok(),
            "last exit code" if !value.starts_with('(') => {
                st.last_exit = Some(format!("exit code {value}"));
            }
            "last terminating signal" => st.last_exit = Some(format!("signal {value}")),
            _ => {}
        }
    }
    st
}

/// True when this process was started by our LaunchAgent.
pub fn launched_by_agent() -> bool {
    std::env::var("XPC_SERVICE_NAME").is_ok_and(|v| v == label())
}

/// Is the plist file there?
pub fn is_installed() -> bool {
    imp::plist_path().is_some_and(|p| p.is_file())
}

/// Is the job loaded into launchd (whether or not its process runs)?
pub fn is_loaded() -> bool {
    status().is_some()
}

/// The loaded job's state, or None when it is not loaded.
pub fn status() -> Option<AgentStatus> {
    imp::print().ok().map(|t| parse_print(&t))
}

/// Write the plist for the running executable and load it (launchd then
/// starts `hoarder daemon`, which waits on the instance lock if a daemon
/// is already running).
pub fn install() -> Result<(), String> {
    let exe = launch_path().ok_or("current_exe failed")?;
    install_path(&exe)
}

fn install_path(exe: &str) -> Result<(), String> {
    let r = imp::install(exe);
    match &r {
        Ok(()) => {
            eprintln!("hoarder: launchagent: {} installed ({exe})", label());
            record(true, exe);
        }
        Err(e) => eprintln!("hoarder: launchagent: install failed: {e}"),
    }
    r
}

/// Remove the plist. With `unload`, also boot the job out, which stops a
/// daemon launchd is running (not when this process is the job itself).
/// Without it the loaded job keeps running until logout and simply does
/// not come back at the next login (Settings → Launch at login off).
pub fn uninstall(unload: bool) -> Result<(), String> {
    let r = imp::uninstall(unload);
    match &r {
        Ok(()) => {
            eprintln!(
                "hoarder: launchagent: {} uninstalled{}",
                label(),
                if unload { " and unloaded" } else { "" }
            );
            record(false, "");
        }
        Err(e) => eprintln!("hoarder: launchagent: uninstall failed: {e}"),
    }
    r
}

/// Mirror the agent's state in `config.autostart` / `autostart_path`, so
/// `sync_on_startup` does not undo it. Callers that have no config loaded
/// (none today) skip this.
fn record(enabled: bool, exe: &str) {
    if !crate::config::is_initialized() {
        return;
    }
    let exe = exe.to_string();
    crate::config::update(|c| {
        c.autostart = enabled;
        c.autostart_path = exe;
    });
}

/// Load (`bootstrap`) the installed agent, or start its process if it is
/// loaded but not running (`kickstart`).
pub fn start() -> Result<(), String> {
    if !is_installed() {
        return Err(NOT_INSTALLED.into());
    }
    if is_loaded() {
        imp::kickstart(false)
    } else {
        imp::bootstrap()
    }
}

/// Unload the agent (`bootout`): launchd stops its process and KeepAlive
/// no longer applies. Ok(false) when it was not loaded.
pub fn stop() -> Result<bool, String> {
    if !is_loaded() {
        return Ok(false);
    }
    imp::bootout().map(|()| true)
}

/// Kill and restart the job's process (`kickstart -k`).
pub fn restart() -> Result<(), String> {
    if !is_loaded() {
        return Err(format!("{} is not loaded", label()));
    }
    imp::kickstart(true)
}

/// Reconcile the LaunchAgent with `config.autostart` on every daemon start.
///
/// Also re-registers when the binary has moved since the agent was
/// written (e.g. the 1.0.x `~/.cargo/bin/hoarder` → `/Applications/Hoarder.app`
/// after `scripts/install.sh`), rewrites a plist that predates the
/// current one, and loads the agent when it is enabled but not loaded
/// (after Quit, until the next login) so this copy is supervised too.
/// Skipped entirely with `$HOARDER_HOME` set.
#[cfg(target_os = "macos")]
pub fn sync_on_startup() {
    if crate::paths::home_overridden() {
        eprintln!(
            "hoarder: launchagent: {} is set; not installing or loading {} by itself",
            crate::paths::HOME_ENV,
            label()
        );
        return;
    }
    let cfg = crate::config::get();
    let want = cfg.autostart;
    let Some(exe) = launch_path() else {
        return;
    };
    let actual = is_installed();
    if want != actual {
        let _ = if want {
            install_path(&exe)
        } else {
            uninstall(true)
        };
        return;
    }
    if !want {
        return;
    }
    let target = if cfg.autostart_path == exe {
        exe
    } else {
        // The agent points somewhere else. Only follow the move when the
        // old target is gone (1.0.x ~/.cargo/bin/hoarder removed by the
        // installer, a renamed .app, …). If the old path still exists,
        // this is just a second copy being run — a `cargo run` dev build,
        // the loose ~/.local/bin binary — and it must not hijack the agent.
        // `is_file`, not `exists`: a recorded directory (1.2.0 briefly
        // registered the .app bundle, which launchd can't exec) counts as
        // stale.
        let old_exists =
            !cfg.autostart_path.is_empty() && std::path::Path::new(&cfg.autostart_path).is_file();
        if !old_exists {
            eprintln!(
                "hoarder: launchagent: target {:?} is gone; re-registering as {exe:?}",
                cfg.autostart_path
            );
            let _ = install_path(&exe);
            return;
        }
        cfg.autostart_path.clone()
    };
    if !imp::plist_is_current(&target) {
        eprintln!("hoarder: launchagent: plist is out of date; rewriting it");
        let _ = install_path(&target);
    } else if !launched_by_agent() && !is_loaded() {
        eprintln!("hoarder: launchagent: not loaded; loading it");
        let _ = install_path(&target);
    }
}

#[cfg(not(target_os = "macos"))]
pub fn sync_on_startup() {
    if crate::config::get().autostart {
        eprintln!("hoarder: launchagent: launch at login is {UNSUPPORTED}");
    }
}

/// Called by `quit_now`. With `KeepAlive`, launchd would restart a quit
/// daemon within seconds, so unload the agent first; it loads again at
/// the next login. If this process is the job, the bootout ends it — that
/// is the quit. Works on the scratch label too, so a scratch job can be
/// quit.
pub fn before_quit() {
    if !is_loaded() {
        return;
    }
    eprintln!(
        "hoarder: quit: unloading LaunchAgent {} so launchd does not restart the daemon \
         (it loads again at the next login)",
        label()
    );
    // If we are the job, bootout ends this process: get the line out first.
    crate::log::flush();
    match imp::bootout() {
        Ok(()) => eprintln!("hoarder: quit: LaunchAgent unloaded"),
        Err(e) => eprintln!("hoarder: quit: {e}"),
    }
}

// ───────────────────────── daemon controls ─────────────────────────
//
// What `hoarder daemon start|stop|restart` and the Settings window's
// Daemon section do: the agent when there is one, the socket and a
// detached `hoarder daemon` when there is not.

/// The daemon's `Status` answer, or None when nothing answers the socket.
pub fn daemon_status() -> Option<Response> {
    match ipc::request(&Request::Status) {
        Ok(r @ Response::Status { .. }) => Some(r),
        _ => None,
    }
}

fn wait_until(timeout: Duration, mut done: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    done()
}

/// Start the daemon: through the agent when it is installed, otherwise a
/// detached, unsupervised `hoarder daemon`. Returns what happened.
pub fn control_start() -> Result<String, String> {
    if daemon_status().is_some() {
        return Ok("already running".into());
    }
    let how = if is_installed() {
        start()?;
        format!("started by launchd ({})", label())
    } else {
        let pid = spawn_detached(&["daemon"])?;
        format!("started pid {pid} (no LaunchAgent installed: not supervised)")
    };
    if wait_until(Duration::from_secs(10), || daemon_status().is_some()) {
        Ok(how)
    } else {
        Err(format!("{how}, but it is not answering yet"))
    }
}

/// Stop the daemon: boot the agent out (so KeepAlive does not bring it
/// back), then ask whatever still answers the socket to quit.
pub fn control_stop() -> Result<String, String> {
    let mut done = Vec::new();
    match stop() {
        Ok(true) => done.push(format!("unloaded {}", label())),
        Ok(false) => {}
        Err(e) if e == UNSUPPORTED => {}
        Err(e) => return Err(e),
    }
    if daemon_status().is_some() {
        match ipc::request(&Request::Quit) {
            Ok(Response::Ok) => done.push("asked the daemon to quit".into()),
            Ok(other) => return Err(format!("quit: unexpected response {other:?}")),
            Err(e) => return Err(e),
        }
    }
    if !wait_until(Duration::from_secs(5), || daemon_status().is_none()) {
        return Err("the daemon is still answering after 5 s".into());
    }
    Ok(if done.is_empty() {
        "not running".into()
    } else {
        done.join("; ")
    })
}

/// Restart the daemon: `kickstart -k` when the agent is loaded, else quit
/// it over the socket and start a detached one.
pub fn control_restart() -> Result<String, String> {
    if is_loaded() {
        restart()?;
        let back = wait_until(Duration::from_secs(10), || daemon_status().is_some());
        return if back {
            Ok(format!("restarted by launchd ({})", label()))
        } else {
            Err("kickstarted, but the daemon is not answering yet".into())
        };
    }
    if daemon_status().is_some() {
        let _ = ipc::request(&Request::Quit);
        if !wait_until(Duration::from_secs(5), || daemon_status().is_none()) {
            return Err("the daemon did not quit within 5 s".into());
        }
    }
    control_start()
}

/// Run this executable with `args`, detached: its own process group (so
/// launchd stopping our job, which signals the job's process group, does
/// not take it down), stdio on /dev/null, and without the LaunchServices
/// / launchd identity variables (a child must pick its role from its
/// arguments, and must not think it is the agent's job). Reaped on a
/// thread. Returns the child's pid.
pub fn spawn_detached(args: &[&str]) -> Result<u32, String> {
    use std::process::{Command, Stdio};
    let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let mut cmd = Command::new(&exe);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .env_remove(crate::cli::BUNDLE_ID_ENV)
        .env_remove("XPC_SERVICE_NAME");
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("spawn {} {}: {e}", exe.display(), args.join(" ")))?;
    let pid = child.id();
    let _ = std::thread::Builder::new()
        .name("reap".into())
        .spawn(move || {
            let _ = child.wait();
        });
    Ok(pid)
}

#[cfg(target_os = "macos")]
mod imp {
    use std::path::PathBuf;
    use std::process::Command;
    use std::time::Duration;

    use super::{job_env, label, launched_by_agent, plist_xml};

    pub fn plist_path() -> Option<PathBuf> {
        let home = directories::BaseDirs::new()?.home_dir().to_path_buf();
        Some(
            home.join("Library/LaunchAgents")
                .join(format!("{}.plist", label())),
        )
    }

    fn stderr_path() -> String {
        crate::paths::file("launchd.log")
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| "/dev/null".into())
    }

    fn domain() -> String {
        // SAFETY: getuid cannot fail.
        format!("gui/{}", unsafe { libc::getuid() })
    }

    fn service() -> String {
        format!("{}/{}", domain(), label())
    }

    fn launchctl(args: &[&str]) -> Result<String, String> {
        let out = Command::new("/bin/launchctl")
            .args(args)
            .output()
            .map_err(|e| format!("launchctl: {e}"))?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            let msg = String::from_utf8_lossy(&out.stderr);
            let msg = if msg.trim().is_empty() {
                String::from_utf8_lossy(&out.stdout)
            } else {
                msg
            };
            Err(format!(
                "launchctl {} → {}: {}",
                args.join(" "),
                out.status,
                msg.trim()
            ))
        }
    }

    pub fn print() -> Result<String, String> {
        launchctl(&["print", &service()])
    }

    pub fn plist_is_current(exe: &str) -> bool {
        plist_path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .is_some_and(|s| s == plist_xml(&label(), exe, &stderr_path(), &job_env()))
    }

    pub fn bootstrap() -> Result<(), String> {
        let path = plist_path().ok_or("no home directory")?;
        let path = path.to_string_lossy();
        let mut last = Ok(String::new());
        for attempt in 0..3 {
            if attempt > 0 {
                std::thread::sleep(Duration::from_millis(300));
            }
            last = launchctl(&["bootstrap", &domain(), &path]);
            if last.is_ok() {
                eprintln!("hoarder: launchagent: loaded {} into {}", label(), domain());
                break;
            }
        }
        last.map(|_| ())
    }

    pub fn bootout() -> Result<(), String> {
        launchctl(&["bootout", &service()]).map(|_| ())?;
        eprintln!("hoarder: launchagent: unloaded {}", label());
        Ok(())
    }

    pub fn kickstart(kill: bool) -> Result<(), String> {
        let svc = service();
        let args: Vec<&str> = if kill {
            vec!["kickstart", "-k", &svc]
        } else {
            vec!["kickstart", &svc]
        };
        launchctl(&args).map(|_| ())?;
        eprintln!(
            "hoarder: launchagent: kickstart{} {}",
            if kill { " -k" } else { "" },
            label()
        );
        Ok(())
    }

    pub fn install(exe: &str) -> Result<(), String> {
        let path = plist_path().ok_or("no home directory")?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        crate::paths::atomic_write(
            &path,
            plist_xml(&label(), exe, &stderr_path(), &job_env()).as_bytes(),
        )
        .map_err(|e| format!("{}: {e}", path.display()))?;
        eprintln!("hoarder: launchagent: wrote {}", path.display());
        if launched_by_agent() {
            // Reloading would stop this very process.
            eprintln!(
                "hoarder: launchagent: running as the {} job; the new plist applies at the next login",
                label()
            );
            return Ok(());
        }
        // Unload whatever is loaded under the label (an old plist, or a
        // standby copy of us), then load the new plist. With RunAtLoad,
        // launchd starts a copy that waits on the instance lock.
        let _ = launchctl(&["bootout", &service()]);
        bootstrap()
    }

    pub fn uninstall(unload: bool) -> Result<(), String> {
        if let Some(path) = plist_path() {
            match std::fs::remove_file(&path) {
                Ok(()) => eprintln!("hoarder: launchagent: removed {}", path.display()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(format!("{}: {e}", path.display())),
            }
        }
        if !unload {
            return Ok(());
        }
        if launched_by_agent() {
            eprintln!(
                "hoarder: launchagent: running as the {} job; it stays loaded until Quit or logout",
                label()
            );
        } else if print().is_ok() {
            bootout()?;
        }
        Ok(())
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use super::UNSUPPORTED;
    use std::path::PathBuf;

    pub fn plist_path() -> Option<PathBuf> {
        None
    }
    pub fn print() -> Result<String, String> {
        Err(UNSUPPORTED.into())
    }
    pub fn bootstrap() -> Result<(), String> {
        Err(UNSUPPORTED.into())
    }
    pub fn bootout() -> Result<(), String> {
        Err(UNSUPPORTED.into())
    }
    pub fn kickstart(_kill: bool) -> Result<(), String> {
        Err(UNSUPPORTED.into())
    }
    pub fn install(_exe: &str) -> Result<(), String> {
        Err(UNSUPPORTED.into())
    }
    pub fn uninstall(_unload: bool) -> Result<(), String> {
        Err(UNSUPPORTED.into())
    }
}

/// Where the plist lives (for `hoarder daemon status` and Settings).
pub fn plist_path() -> Option<std::path::PathBuf> {
    imp::plist_path()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn real(exe: &str, stderr: &str) -> String {
        plist_xml(LABEL, exe, stderr, &[])
    }

    #[test]
    fn plist_has_the_supervision_keys() {
        let xml = real(
            "/Applications/Hoarder.app/Contents/MacOS/hoarder",
            "/Users/x/.hoarder/launchd.log",
        );
        for want in [
            "<key>Label</key>\n\t<string>Hoarder</string>",
            "<key>ProgramArguments</key>\n\t<array>\n\t\t<string>/Applications/Hoarder.app/Contents/MacOS/hoarder</string>\n\t\t<string>daemon</string>\n\t</array>",
            "<key>RunAtLoad</key>\n\t<true/>",
            "<key>KeepAlive</key>\n\t<true/>",
            "<key>ThrottleInterval</key>\n\t<integer>5</integer>",
            "<key>ProcessType</key>\n\t<string>Interactive</string>",
            "<key>StandardErrorPath</key>\n\t<string>/Users/x/.hoarder/launchd.log</string>",
        ] {
            assert!(xml.contains(want), "missing {want:?} in\n{xml}");
        }
        assert!(
            !xml.contains("EnvironmentVariables"),
            "real agent has no env"
        );
    }

    /// The real agent's plist is byte-for-byte what 2.7.0–2.8.0 wrote, so
    /// an upgrade does not rewrite (and reload) it.
    #[test]
    fn real_plist_is_unchanged_since_2_7() {
        let want = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n\t<key>Label</key>\n\t<string>Hoarder</string>\n\t<key>ProgramArguments</key>\n\t<array>\n\t\t<string>/x/hoarder</string>\n\t\t<string>daemon</string>\n\t</array>\n\t<key>RunAtLoad</key>\n\t<true/>\n\t<key>KeepAlive</key>\n\t<true/>\n\t<key>ThrottleInterval</key>\n\t<integer>5</integer>\n\t<key>ProcessType</key>\n\t<string>Interactive</string>\n\t<key>StandardErrorPath</key>\n\t<string>/l</string>\n</dict>\n</plist>\n";
        assert_eq!(real("/x/hoarder", "/l"), want);
    }

    #[test]
    fn plist_escapes_paths() {
        let xml = real("/tmp/a&b<c>/hoarder", "/tmp/log");
        assert!(xml.contains("<string>/tmp/a&amp;b&lt;c&gt;/hoarder</string>"));
    }

    #[test]
    fn scratch_label_depends_on_the_home_override() {
        assert_eq!(label_for(None), "Hoarder");
        assert_eq!(label_for(Some(OsStr::new(""))), "Hoarder");
        let a = label_for(Some(OsStr::new("/tmp/h1")));
        let b = label_for(Some(OsStr::new("/tmp/h2")));
        assert!(a.starts_with("Hoarder.scratch-") && a.len() == "Hoarder.scratch-".len() + 8);
        assert_ne!(a, b);
        assert_eq!(a, label_for(Some(OsStr::new("/tmp/h1"))), "stable");
    }

    #[test]
    fn scratch_plist_passes_its_home_to_the_job() {
        let env = vec![("HOARDER_HOME".to_string(), "/tmp/s&h".to_string())];
        let xml = plist_xml("Hoarder.scratch-0badf00d", "/x/hoarder", "/l", &env);
        assert!(xml.contains("<string>Hoarder.scratch-0badf00d</string>"));
        assert!(xml.contains(
            "\t<key>EnvironmentVariables</key>\n\t<dict>\n\t\t<key>HOARDER_HOME</key>\n\t\t<string>/tmp/s&amp;h</string>\n\t</dict>\n</dict>"
        ));
    }

    /// Captured from `launchctl print gui/501/Hoarder` on 2026-10-24 (the
    /// 2.5.1 agent after `install.sh --upgrade` SIGTERM'd it), trimmed.
    const PRINT_EXITED: &str = "gui/501/Hoarder = {
\tactive count = 0
\tpath = /Users/vgupta/Library/LaunchAgents/Hoarder.plist
\ttype = LaunchAgent
\tstate = not running

\tprogram = /Applications/Hoarder.app/Contents/MacOS/hoarder
\targuments = {
\t\t/Applications/Hoarder.app/Contents/MacOS/hoarder
\t}

\tenvironment = {
\t\tOSLogRateLimit => 64
\t\tXPC_SERVICE_NAME => Hoarder
\t}

\tdomain = gui/501 [100015]
\tminimum runtime = 10
\texit timeout = 5
\truns = 1
\tlast terminating signal = Terminated: 15

\tresource coalition = {
\t\tID = 2362
\t\ttype = resource
\t\tstate = active
\t\tactive count = 1
\t\tname = Hoarder
\t}

\tspawn type = daemon (3)
\tjob state = exited
\tproperties = runatload | inferred program | managed LWCR | has LWCR
}
";

    /// Captured from a running agent (`com.apple.cloudphotod`), trimmed.
    const PRINT_RUNNING: &str = "gui/501/com.apple.cloudphotod = {
\tactive count = 8
\tpath = /System/Library/LaunchAgents/com.apple.cloudphotod.plist
\ttype = LaunchAgent
\tstate = running

\tprogram = /System/Library/PrivateFrameworks/CloudPhotoLibrary.framework/Versions/A/Support//cloudphotod
\tdomain = gui/501 [100015]
\tminimum runtime = 10
\texit timeout = 5
\truns = 15
\tpid = 14914
\timmediate reason = xpc event
\tlast exit code = 0
\tevent channels = {
\t\t\"com.apple.cloudphotod.periodic\" = {
\t\t\tstate = active
\t\t}
\t}
\tjob state = running
}
";

    #[test]
    fn launchctl_print_is_parsed() {
        assert_eq!(
            parse_print(PRINT_EXITED),
            AgentStatus {
                state: "not running".into(),
                pid: None,
                last_exit: Some("signal Terminated: 15".into()),
                runs: Some(1),
            }
        );
        let running = parse_print(PRINT_RUNNING);
        assert_eq!(
            running,
            AgentStatus {
                state: "running".into(),
                pid: Some(14914),
                last_exit: Some("exit code 0".into()),
                runs: Some(15),
            }
        );
        let never = parse_print("x = {\n\tstate = running\n\tlast exit code = (never exited)\n}\n");
        assert_eq!(never.last_exit, None);
    }

    /// launchd's own parser agrees the file is a valid plist.
    #[cfg(target_os = "macos")]
    #[test]
    fn plist_passes_plutil() {
        let d = crate::paths::test_dir("plist-lint");
        for (name, xml) in [
            (
                "Hoarder.plist",
                real("/Applications/Hoarder.app/Contents/MacOS/hoarder", "/tmp/l"),
            ),
            (
                "scratch.plist",
                plist_xml(
                    "Hoarder.scratch-1",
                    "/x",
                    "/tmp/l",
                    &[("HOARDER_HOME".into(), "/tmp/h".into())],
                ),
            ),
        ] {
            let p = d.join(name);
            std::fs::write(&p, xml).unwrap();
            let lint = std::process::Command::new("/usr/bin/plutil")
                .arg("-lint")
                .arg(&p)
                .output()
                .unwrap();
            assert!(
                lint.status.success(),
                "{}",
                String::from_utf8_lossy(&lint.stdout)
            );
            let keep = std::process::Command::new("/usr/bin/plutil")
                .args(["-extract", "KeepAlive", "raw"])
                .arg(&p)
                .output()
                .unwrap();
            assert_eq!(String::from_utf8_lossy(&keep.stdout).trim(), "true");
        }
        let _ = std::fs::remove_dir_all(&d);
    }
}
