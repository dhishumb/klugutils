//! The launchd LaunchAgent that supervises the daemon, and the
//! `pluck daemon start|stop|restart|install|uninstall|status` controls.
//!
//! `~/Library/LaunchAgents/com.dhishumb.pluck.plist`, label
//! `brand::AGENT_LABEL` (`com.dhishumb.pluck`; the pre-3.0 agent,
//! `brand::legacy::AGENT_LABEL`, is booted out and removed by
//! `scripts/install.sh`). Beyond `RunAtLoad` it sets `KeepAlive`
//! (launchd restarts the daemon whenever it exits, after a crash too),
//! `ThrottleInterval` 5 s and `StandardErrorPath` `~/.pluck/launchd.log`
//! (only what is printed before `log::install` lands there). It runs
//! `pluck daemon` explicitly; a bare `pluck` picks a role (see
//! `cli::role`).
//!
//! **Scratch label.** With `$PLUCK_HOME` set, the label is
//! `com.dhishumb.pluck.scratch-<8 hex digits of an FNV-1a hash of the path>` (plist
//! `~/Library/LaunchAgents/<label>.plist`), and the plist passes
//! `PLUCK_HOME` (and `PLUCK_ISOLATED`, when set) to the job. A scratch
//! instance can therefore exercise install / start / stop / uninstall
//! without ever touching the real agent, and its job runs
//! against the scratch data dir, never `~/.pluck`. A scratch daemon
//! still never installs or loads an agent by itself (`sync_on_startup`
//! is skipped); only the explicit commands do.
//!
//! **`KLUG_SCRATCH=1`** (3.34.0, a scratch-`HOME` install,
//! docs/plans/klug-migrate.md): nothing here runs `launchctl` at all, so
//! the user's real agent can never be booted out, kickstarted or replaced,
//! whatever the label. `install` still writes the plist (under the scratch
//! `HOME`, naming the current data folder's `launchd.log`) and loads
//! nothing; `pluck daemon start` starts a detached daemon; the daemon
//! never installs or loads an agent by itself.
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
//! **Linux (3.38.0, plan `docs/plans/linux-wave-1.md`, Design 6):** the
//! same controls drive a systemd user unit, `pluck.service` in
//! `$XDG_CONFIG_HOME/systemd/user` (`pluck-scratch-<hash>.service` under a
//! `$PLUCK_HOME`), written by `unit_text`: `Restart=on-failure` after 5 s,
//! backing off to 2 min, and at most 5 starts in 10 min, then systemd
//! leaves it stopped (before, `Restart=always` with no start limit
//! restarted a daemon that crashed at start every 5 s forever, each start
//! reading the Secret Service again). A clean exit (Quit) stays down.
//! `KillMode=process` (what the daemon started, a Ply window,
//! an app from the launcher, outlives a restart, as a detached process
//! does under launchd), stderr appended to `systemd.log` in the data
//! folder, stdout dropped (clipboard-rs prints on every clipboard change),
//! `WantedBy=default.target`. `PLUCK_UNIT` in its environment is how a
//! copy knows it is the unit's (launchd's `XPC_SERVICE_NAME`). "Loaded"
//! is active (running, starting or waiting to restart); `stop` stops it
//! (enabled, it starts again at the next login); `install` writes, enables
//! and starts it; `uninstall` disables and removes it. `KLUG_SCRATCH=1`
//! runs no `systemctl` at all.
//!
//! No display at login (X started later by xinit or a display manager
//! that never activates `graphical-session.target`): the unit's copy waits
//! in place for the user manager to get `DISPLAY`, then starts again on it
//! (`display::ensure`); a copy with no display anywhere else exits 75, an
//! event loop that fails exits 1. Before, both exited 0 and
//! `Restart=on-failure` left Pluck dead for the session.
//!
//! Other platforms: every operation returns "unsupported on this
//! platform"; the daemon controls that only need the socket still try it.

use std::ffi::OsStr;
use std::time::{Duration, Instant};

use crate::ipc::{self, Request, Response};

/// The real agent's launchd label, plist file name and the value launchd
/// puts in `XPC_SERVICE_NAME` for the job's process.
pub const LABEL: &str = crate::brand::AGENT_LABEL;

/// `install`/`start` on a machine without the agent.
pub const NOT_INSTALLED: &str = concat!(
    "the LaunchAgent is not installed (",
    cli_name!(),
    " daemon install)"
);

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

/// The label for a data dir override (`$PLUCK_HOME`): `LABEL` without
/// one, `<LABEL>.scratch-<hash>` with one. Pure.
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
/// executable path. Symlinks are resolved: `~/.local/bin/pluck` links to
/// the bundle's binary, and the agent must run the bundle's.
fn launch_path() -> Option<String> {
    Some(own_exe().ok()?.to_string_lossy().to_string())
}

/// This executable with symlinks resolved (falls back to `current_exe`).
fn own_exe() -> std::io::Result<std::path::PathBuf> {
    let exe = std::env::current_exe()?;
    Ok(std::fs::canonicalize(&exe).unwrap_or(exe))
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
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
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

/// True when this process was started by our LaunchAgent (on Linux, our
/// systemd unit: `PLUCK_UNIT`, which only the unit sets).
pub fn launched_by_agent() -> bool {
    !no_launchctl() && std::env::var(AGENT_ENV).is_ok_and(|v| v == label())
}

/// The variable the supervisor puts the job's label in.
#[cfg(not(target_os = "linux"))]
const AGENT_ENV: &str = "XPC_SERVICE_NAME";
#[cfg(target_os = "linux")]
const AGENT_ENV: &str = UNIT_ENV;
/// What the systemd unit puts its label in (`launched_by_agent` on Linux).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const UNIT_ENV: &str = "PLUCK_UNIT";

/// The systemd unit's name for `label` (3.38.0): `pluck.service` for the
/// real one, `pluck-scratch-<hash>.service` for a scratch one. Pure.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn unit_name_for(label: &str) -> String {
    match label.strip_prefix(LABEL) {
        Some(rest) if !rest.is_empty() => {
            format!("{}-{}.service", cli_name!(), rest.trim_start_matches('.'))
        }
        _ => concat!(cli_name!(), ".service").to_string(),
    }
}

/// One word of a unit file's `ExecStart=` or `Environment=`: `%` doubled
/// (a specifier otherwise), and quoted with `"` when it holds a space, a
/// quote or a backslash. Pure.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn unit_word(s: &str) -> String {
    let s = s.replace('%', "%%");
    if s.chars()
        .any(|c| c.is_whitespace() || c == '"' || c == '\\' || c == '\'')
    {
        format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        s
    }
}

/// The systemd user unit (3.38.0): `label`'s job runs `exe daemon`,
/// systemd's own stderr for it goes to `stderr_path`, `env` (empty for the
/// real unit) joins `PLUCK_UNIT`. Pure, as `plist_xml`: a unit file that
/// differs from this is rewritten on the next start.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn unit_text(label: &str, exe: &str, stderr_path: &str, env: &[(String, String)]) -> String {
    let mut envs = vec![format!(
        "Environment={}",
        unit_word(&format!("{UNIT_ENV}={label}"))
    )];
    envs.extend(
        env.iter()
            .map(|(k, v)| format!("Environment={}", unit_word(&format!("{k}={v}")))),
    );
    format!(
        "# Written by `{cli} daemon install`; rewritten when it differs.\n\
         [Unit]\n\
         Description={app}: clipboard history and the launcher\n\
         After=graphical-session.target\n\
         StartLimitIntervalSec=600\n\
         StartLimitBurst=5\n\
         \n\
         [Service]\n\
         Type=simple\n\
         ExecStart={exe} daemon\n\
         {envs}\n\
         Restart=on-failure\n\
         RestartSec=5\n\
         RestartSteps=5\n\
         RestartMaxDelaySec=120\n\
         KillMode=process\n\
         StandardOutput=null\n\
         StandardError=append:{stderr}\n\
         \n\
         [Install]\n\
         WantedBy=default.target\n",
        cli = cli_name!(),
        app = crate::brand::APP_NAME,
        exe = unit_word(exe),
        envs = envs.join("\n"),
        stderr = stderr_path.replace('%', "%%"),
    )
}

/// `systemctl --user show` output (`Key=Value` lines) as an
/// `AgentStatus`, or None when the unit is not active ("not loaded" in
/// launchd's words). Pure.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn parse_show(text: &str) -> Option<AgentStatus> {
    let get = |k: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(k)?.strip_prefix('='))
            .map(str::trim)
    };
    let active = get("ActiveState").unwrap_or("");
    if get("LoadState") != Some("loaded") || matches!(active, "" | "inactive" | "failed") {
        return None;
    }
    let sub = get("SubState").unwrap_or("");
    let state = match (active, sub) {
        ("active", "running") => "running".to_string(),
        ("activating", "auto-restart") => "waiting to restart".to_string(),
        (a, "") => a.to_string(),
        (a, s) => format!("{a} ({s})"),
    };
    let pid = get("MainPID")
        .and_then(|p| p.parse::<u32>().ok())
        .filter(|p| *p > 0);
    let restarts = get("NRestarts").and_then(|n| n.parse::<u32>().ok());
    let status = get("ExecMainStatus").and_then(|n| n.parse::<i32>().ok());
    let last_exit = match (get("ExecMainCode"), status) {
        // CLD_EXITED, CLD_KILLED, CLD_DUMPED.
        (Some("1"), Some(n)) if n != 0 => Some(format!("exit code {n}")),
        (Some("2" | "3"), Some(n)) => Some(format!("signal {n}")),
        _ => None,
    };
    Some(AgentStatus {
        state,
        pid,
        last_exit,
        runs: restarts.map(|n| n + 1),
    })
}

/// `KLUG_SCRATCH=1`: never run `launchctl` (see the module docs).
pub fn no_launchctl() -> bool {
    crate::paths::klug_scratch()
}

/// What a refused `launchctl` says.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const SCRATCH_NO_LAUNCHCTL: &str = "KLUG_SCRATCH=1: no launchctl";

/// The pre-3.0 agent (`brand::legacy::AGENT_LABEL`) is still loaded. Its
/// daemon would record every copy a second time and fight Pluck for the
/// hotkey; `scripts/install.sh` boots it out.
pub fn legacy_agent_loaded() -> bool {
    imp::print_label(crate::brand::legacy::AGENT_LABEL).is_ok()
}

/// One line for the log and `pluck status` when `legacy_agent_loaded`.
pub fn legacy_agent_warning() -> String {
    use crate::brand::legacy;
    format!(
        "WARNING: the pre-3.0 {} LaunchAgent is still loaded (two clipboard managers fight \
         over the hotkey); run scripts/install.sh, or: launchctl bootout gui/$UID/{}",
        legacy::APP_NAME,
        legacy::AGENT_LABEL
    )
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
    imp::status()
}

/// Write the plist for the running executable and load it (launchd then
/// starts `pluck daemon`, which waits on the instance lock if a daemon
/// is already running).
pub fn install() -> Result<(), String> {
    let exe = launch_path().ok_or("current_exe failed")?;
    install_path(&exe)
}

fn install_path(exe: &str) -> Result<(), String> {
    // config.json first: loading the agent starts a daemon right away, and
    // it must find `autostart` already on (its startup check would remove
    // an agent the config says is off). The daemon's first start also
    // migrates the pre-3.0 config and keeps this launch-at-login state
    // (`migrate`); a config written after the bootstrap would race it.
    let was_installed = is_installed();
    record(true, exe);
    let r = imp::install(exe);
    match &r {
        Ok(()) => say!("launchagent: {} installed ({exe})", label()),
        Err(e) => {
            say!("launchagent: install failed: {e}");
            if !was_installed && !is_installed() {
                record(false, "");
            }
        }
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
            say!(
                "launchagent: {} uninstalled{}",
                label(),
                if unload { " and unloaded" } else { "" }
            );
            record(false, "");
        }
        Err(e) => say!("launchagent: uninstall failed: {e}"),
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
/// written (a rebuilt or moved `.app`, `autostart_path` cleared by
/// `migrate`), rewrites a plist that predates the
/// current one, and loads the agent when it is enabled but not loaded
/// (after Quit, until the next login) so this copy is supervised too.
/// Skipped entirely with `$PLUCK_HOME` set.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub fn sync_on_startup() {
    if no_launchctl() {
        say!(
            "launchagent: {}=1; not installing or loading {} by itself",
            crate::paths::SCRATCH_ENV,
            label()
        );
        return;
    }
    if crate::paths::home_overridden() {
        say!(
            "launchagent: {} is set; not installing or loading {} by itself",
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
        // old target is gone (a renamed .app, a removed binary, an empty
        // path, …). If the old path still exists,
        // this is just a second copy being run — a `cargo run` dev build,
        // the loose ~/.local/bin binary — and it must not hijack the agent.
        // `is_file`, not `exists`: a recorded directory (1.2.0 briefly
        // registered the .app bundle, which launchd can't exec) counts as
        // stale.
        let old_exists =
            !cfg.autostart_path.is_empty() && std::path::Path::new(&cfg.autostart_path).is_file();
        if !old_exists {
            say!(
                "launchagent: target {:?} is gone; re-registering as {exe:?}",
                cfg.autostart_path
            );
            let _ = install_path(&exe);
            return;
        }
        cfg.autostart_path.clone()
    };
    if !imp::plist_is_current(&target) {
        say!("launchagent: plist is out of date; rewriting it");
        let _ = install_path(&target);
    } else if !launched_by_agent() && !is_loaded() {
        say!("launchagent: not loaded; loading it");
        let _ = install_path(&target);
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn sync_on_startup() {
    if crate::config::get().autostart {
        say!("launchagent: launch at login is {UNSUPPORTED}");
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
    say!(
        "quit: unloading LaunchAgent {} so launchd does not restart the daemon \
         (it loads again at the next login)",
        label()
    );
    // If we are the job, bootout ends this process: get the line out first.
    crate::log::flush();
    match imp::bootout() {
        Ok(()) => say!("quit: LaunchAgent unloaded"),
        Err(e) => say!("quit: {e}"),
    }
}

// ───────────────────────── daemon controls ─────────────────────────
//
// What `pluck daemon start|stop|restart` and the Settings window's
// Daemon section do: the agent when there is one, the socket and a
// detached `pluck daemon` when there is not.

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
/// detached, unsupervised `pluck daemon`. Returns what happened.
pub fn control_start() -> Result<String, String> {
    if daemon_status().is_some() {
        return Ok("already running".into());
    }
    let how = if is_installed() && !no_launchctl() {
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
    let exe = own_exe().map_err(|e| format!("current_exe: {e}"))?;
    let mut cmd = Command::new(crate::command::guarded(&exe, args).as_ref());
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .env_remove(crate::cli::BUNDLE_ID_ENV)
        .env_remove("XPC_SERVICE_NAME")
        .env_remove("PLUCK_UNIT")
        .env_remove("INVOCATION_ID")
        .env_remove("JOURNAL_STREAM");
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
        crate::paths::file(crate::brand::LAUNCHD_LOG_FILE)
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
        if super::no_launchctl() {
            return Err(format!(
                "{} (launchctl {})",
                super::SCRATCH_NO_LAUNCHCTL,
                args.join(" ")
            ));
        }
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

    pub fn status() -> Option<super::AgentStatus> {
        print().ok().map(|t| super::parse_print(&t))
    }

    pub fn print_label(label: &str) -> Result<String, String> {
        launchctl(&["print", &format!("{}/{label}", domain())])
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
                say!("launchagent: loaded {} into {}", label(), domain());
                break;
            }
        }
        last.map(|_| ())
    }

    pub fn bootout() -> Result<(), String> {
        launchctl(&["bootout", &service()]).map(|_| ())?;
        say!("launchagent: unloaded {}", label());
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
        say!(
            "launchagent: kickstart{} {}",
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
        say!("launchagent: wrote {}", path.display());
        if super::no_launchctl() {
            say!(
                "launchagent: {}; {} is not loaded",
                super::SCRATCH_NO_LAUNCHCTL,
                label()
            );
            return Ok(());
        }
        if launched_by_agent() {
            // Reloading would stop this very process.
            say!(
                "launchagent: running as the {} job; the new plist applies at the next login",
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
                Ok(()) => say!("launchagent: removed {}", path.display()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(format!("{}: {e}", path.display())),
            }
        }
        if !unload {
            return Ok(());
        }
        if launched_by_agent() {
            say!(
                "launchagent: running as the {} job; it stays loaded until Quit or logout",
                label()
            );
        } else if print().is_ok() {
            bootout()?;
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use std::path::PathBuf;
    use std::process::Command;

    use super::{AgentStatus, job_env, label, launched_by_agent, unit_name_for, unit_text};

    fn unit() -> String {
        unit_name_for(&label())
    }

    /// `$XDG_CONFIG_HOME/systemd/user/<unit>` (else `~/.config/…`).
    pub fn plist_path() -> Option<PathBuf> {
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| Some(directories::BaseDirs::new()?.home_dir().join(".config")))?;
        Some(config.join("systemd/user").join(unit()))
    }

    fn stderr_path() -> String {
        crate::paths::file(crate::brand::LAUNCHD_LOG_FILE)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| "/dev/null".into())
    }

    fn systemctl(args: &[&str]) -> Result<String, String> {
        if super::no_launchctl() {
            return Err(format!(
                "{} (systemctl --user {})",
                super::SCRATCH_NO_LAUNCHCTL,
                args.join(" ")
            ));
        }
        let out = Command::new("systemctl")
            .arg("--user")
            .args(args)
            .output()
            .map_err(|e| format!("systemctl: {e}"))?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            let msg = String::from_utf8_lossy(&out.stderr);
            Err(format!(
                "systemctl --user {} → {}: {}",
                args.join(" "),
                out.status,
                msg.trim()
            ))
        }
    }

    pub fn print() -> Result<String, String> {
        systemctl(&[
            "show",
            &unit(),
            "--property=LoadState,ActiveState,SubState,MainPID,NRestarts,ExecMainCode,ExecMainStatus",
        ])
    }

    /// Hoarder never ran here.
    pub fn print_label(_label: &str) -> Result<String, String> {
        Err(super::UNSUPPORTED.into())
    }

    pub fn status() -> Option<AgentStatus> {
        if super::no_launchctl() {
            return None;
        }
        print().ok().and_then(|t| super::parse_show(&t))
    }

    pub fn plist_is_current(exe: &str) -> bool {
        plist_path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .is_some_and(|s| s == unit_text(&label(), exe, &stderr_path(), &job_env()))
    }

    /// Load and start: systemd reads the unit file, then starts it.
    pub fn bootstrap() -> Result<(), String> {
        systemctl(&["daemon-reload"])?;
        systemctl(&["start", &unit()])?;
        say!("launchagent: started {}", unit());
        Ok(())
    }

    /// Stop it (it stays enabled: back at the next login). The unit's own
    /// process does not wait for its own stop.
    pub fn bootout() -> Result<(), String> {
        let u = unit();
        if launched_by_agent() {
            systemctl(&["stop", "--no-block", &u])?;
        } else {
            systemctl(&["stop", &u])?;
        }
        say!("launchagent: stopped {u}");
        Ok(())
    }

    pub fn kickstart(kill: bool) -> Result<(), String> {
        let u = unit();
        systemctl(&[if kill { "restart" } else { "start" }, &u])?;
        say!(
            "launchagent: {} {u}",
            if kill { "restarted" } else { "started" }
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
            unit_text(&label(), exe, &stderr_path(), &job_env()).as_bytes(),
        )
        .map_err(|e| format!("{}: {e}", path.display()))?;
        say!("launchagent: wrote {}", path.display());
        if super::no_launchctl() {
            say!(
                "launchagent: {}; {} is not enabled or started",
                super::SCRATCH_NO_LAUNCHCTL,
                unit()
            );
            return Ok(());
        }
        systemctl(&["daemon-reload"])?;
        systemctl(&["enable", &unit()])?;
        if launched_by_agent() {
            // Restarting would stop this very process.
            say!(
                "launchagent: running as {}; the new unit applies at its next start",
                unit()
            );
            return Ok(());
        }
        // A copy started now waits on the instance lock if one runs.
        systemctl(&["restart", &unit()])?;
        say!("launchagent: enabled and started {}", unit());
        Ok(())
    }

    pub fn uninstall(unload: bool) -> Result<(), String> {
        if !super::no_launchctl() && plist_path().is_some_and(|p| p.is_file()) {
            let _ = systemctl(&["disable", &unit()]);
        }
        if let Some(path) = plist_path() {
            match std::fs::remove_file(&path) {
                Ok(()) => say!("launchagent: removed {}", path.display()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(format!("{}: {e}", path.display())),
            }
        }
        if super::no_launchctl() {
            return Ok(());
        }
        if unload {
            if launched_by_agent() {
                say!(
                    "launchagent: running as {}; it runs until Quit or logout",
                    unit()
                );
            } else if status().is_some() {
                bootout()?;
            }
        }
        let _ = systemctl(&["daemon-reload"]);
        Ok(())
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod imp {
    use super::UNSUPPORTED;
    use std::path::PathBuf;

    pub fn plist_path() -> Option<PathBuf> {
        None
    }
    #[allow(dead_code)]
    pub fn print() -> Result<String, String> {
        Err(UNSUPPORTED.into())
    }
    pub fn print_label(_label: &str) -> Result<String, String> {
        Err(UNSUPPORTED.into())
    }
    pub fn status() -> Option<super::AgentStatus> {
        None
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

/// Where the plist lives (for `pluck daemon status` and Settings).
pub fn plist_path() -> Option<std::path::PathBuf> {
    imp::plist_path()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_systemd_unit_is_named_after_the_label() {
        assert_eq!(unit_name_for(LABEL), "pluck.service");
        assert_eq!(
            unit_name_for(&label_for(Some(OsStr::new("/tmp/pk")))),
            format!("pluck-scratch-{:08x}.service", fnv1a(b"/tmp/pk") as u32)
        );
    }

    #[test]
    fn the_systemd_unit_restarts_keeps_children_and_names_its_job() {
        let t = unit_text(
            LABEL,
            "/home/x/.local/bin/pluck",
            "/home/x/.klugutils/data/pluck/systemd.log",
            &[],
        );
        for line in [
            "ExecStart=/home/x/.local/bin/pluck daemon",
            "Environment=PLUCK_UNIT=com.dhishumb.pluck",
            "Restart=on-failure",
            "RestartSec=5",
            "RestartSteps=5",
            "RestartMaxDelaySec=120",
            "KillMode=process",
            "StartLimitIntervalSec=600",
            "StartLimitBurst=5",
            "StandardOutput=null",
            "StandardError=append:/home/x/.klugutils/data/pluck/systemd.log",
            "WantedBy=default.target",
        ] {
            assert!(t.lines().any(|l| l == line), "{line} missing in:\n{t}");
        }
        // A daemon that crashes at start is not restarted forever: the
        // start limit is a [Unit] setting (systemd ignores it elsewhere).
        for gone in ["Restart=always", "StartLimitIntervalSec=0"] {
            assert!(!t.lines().any(|l| l == gone), "{gone} in:\n{t}");
        }
        // No display at login (X started later, `graphical-session.target`
        // never active): the unit still starts, the daemon waits in place
        // for the session's DISPLAY (`display::ensure`, no start used up),
        // and its no-display exit, 75, stays a failure systemd restarts.
        for gone in [
            "SuccessExitStatus=",
            "RestartPreventExitStatus=",
            "Requires=graphical-session.target",
            "BindsTo=graphical-session.target",
            "PartOf=graphical-session.target",
            "WantedBy=graphical-session.target",
        ] {
            assert!(!t.lines().any(|l| l.starts_with(gone)), "{gone} in:\n{t}");
        }
        assert_eq!(crate::display::NO_DISPLAY_EXIT, 75);
        let service = t.find("[Service]").unwrap();
        assert!(t.find("StartLimitBurst=5").unwrap() < service, "{t}");
        assert!(
            t.find("StartLimitIntervalSec=600").unwrap() < service,
            "{t}"
        );
        // A scratch unit runs against its folder; awkward words quoted.
        let t = unit_text(
            "com.dhishumb.pluck.scratch-0011aabb",
            "/tmp/my dir/pluck",
            "/tmp/pk/systemd.log",
            &[
                ("PLUCK_HOME".into(), "/tmp/pk 100%".into()),
                ("PLUCK_ISOLATED".into(), "1".into()),
            ],
        );
        assert!(
            t.contains("ExecStart=\"/tmp/my dir/pluck\" daemon\n"),
            "{t}"
        );
        assert!(
            t.contains("Environment=\"PLUCK_HOME=/tmp/pk 100%%\"\n"),
            "{t}"
        );
        assert!(t.contains("Environment=PLUCK_ISOLATED=1\n"), "{t}");
        assert!(
            t.contains("Environment=PLUCK_UNIT=com.dhishumb.pluck.scratch-0011aabb\n"),
            "{t}"
        );
    }

    #[test]
    fn systemctl_show_reads_as_the_agents_state() {
        let running = "LoadState=loaded\nActiveState=active\nSubState=running\nMainPID=4242\n\
                       NRestarts=2\nExecMainCode=0\nExecMainStatus=0\n";
        assert_eq!(
            parse_show(running),
            Some(AgentStatus {
                state: "running".into(),
                pid: Some(4242),
                last_exit: None,
                runs: Some(3),
            })
        );
        let waiting = "LoadState=loaded\nActiveState=activating\nSubState=auto-restart\n\
                       MainPID=0\nNRestarts=5\nExecMainCode=1\nExecMainStatus=1\n";
        let w = parse_show(waiting).unwrap();
        assert_eq!(w.state, "waiting to restart");
        assert_eq!(w.pid, None);
        assert_eq!(w.last_exit.as_deref(), Some("exit code 1"));
        let killed = "LoadState=loaded\nActiveState=activating\nSubState=auto-restart\n\
                      ExecMainCode=2\nExecMainStatus=9\n";
        assert_eq!(
            parse_show(killed).unwrap().last_exit.as_deref(),
            Some("signal 9")
        );
        for gone in [
            "LoadState=loaded\nActiveState=inactive\nSubState=dead\n",
            "LoadState=loaded\nActiveState=failed\nSubState=failed\n",
            "LoadState=not-found\nActiveState=inactive\n",
            "",
        ] {
            assert_eq!(parse_show(gone), None, "{gone:?}");
        }
    }

    fn real(exe: &str, stderr: &str) -> String {
        plist_xml(LABEL, exe, stderr, &[])
    }

    #[test]
    fn plist_has_the_supervision_keys() {
        let xml = real(
            "/Applications/Pluck.app/Contents/MacOS/pluck",
            "/Users/x/.pluck/launchd.log",
        );
        for want in [
            "<key>Label</key>\n\t<string>com.dhishumb.pluck</string>",
            "<key>ProgramArguments</key>\n\t<array>\n\t\t<string>/Applications/Pluck.app/Contents/MacOS/pluck</string>\n\t\t<string>daemon</string>\n\t</array>",
            "<key>RunAtLoad</key>\n\t<true/>",
            "<key>KeepAlive</key>\n\t<true/>",
            "<key>ThrottleInterval</key>\n\t<integer>5</integer>",
            "<key>ProcessType</key>\n\t<string>Interactive</string>",
            "<key>StandardErrorPath</key>\n\t<string>/Users/x/.pluck/launchd.log</string>",
        ] {
            assert!(xml.contains(want), "missing {want:?} in\n{xml}");
        }
        assert!(
            !xml.contains("EnvironmentVariables"),
            "real agent has no env"
        );
    }

    /// The real agent's plist, byte for byte: `plist_is_current` compares
    /// against exactly this, so any change rewrites (and reloads) it once.
    #[test]
    fn real_plist_is_exactly_this() {
        let want = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n\t<key>Label</key>\n\t<string>com.dhishumb.pluck</string>\n\t<key>ProgramArguments</key>\n\t<array>\n\t\t<string>/x/pluck</string>\n\t\t<string>daemon</string>\n\t</array>\n\t<key>RunAtLoad</key>\n\t<true/>\n\t<key>KeepAlive</key>\n\t<true/>\n\t<key>ThrottleInterval</key>\n\t<integer>5</integer>\n\t<key>ProcessType</key>\n\t<string>Interactive</string>\n\t<key>StandardErrorPath</key>\n\t<string>/l</string>\n</dict>\n</plist>\n";
        assert_eq!(real("/x/pluck", "/l"), want);
    }

    #[test]
    fn plist_escapes_paths() {
        let xml = real("/tmp/a&b<c>/pluck", "/tmp/log");
        assert!(xml.contains("<string>/tmp/a&amp;b&lt;c&gt;/pluck</string>"));
    }

    #[test]
    fn scratch_label_depends_on_the_home_override() {
        assert_eq!(label_for(None), "com.dhishumb.pluck");
        assert_eq!(label_for(Some(OsStr::new(""))), "com.dhishumb.pluck");
        let a = label_for(Some(OsStr::new("/tmp/h1")));
        let b = label_for(Some(OsStr::new("/tmp/h2")));
        let prefix = "com.dhishumb.pluck.scratch-";
        assert!(a.starts_with(prefix) && a.len() == prefix.len() + 8, "{a}");
        assert_ne!(a, b);
        assert_eq!(a, label_for(Some(OsStr::new("/tmp/h1"))), "stable");
    }

    #[test]
    fn scratch_plist_passes_its_home_to_the_job() {
        let env = vec![("PLUCK_HOME".to_string(), "/tmp/s&h".to_string())];
        let xml = plist_xml(
            "com.dhishumb.pluck.scratch-0badf00d",
            "/x/pluck",
            "/l",
            &env,
        );
        assert!(xml.contains("<string>com.dhishumb.pluck.scratch-0badf00d</string>"));
        assert!(xml.contains(
            "\t<key>EnvironmentVariables</key>\n\t<dict>\n\t\t<key>PLUCK_HOME</key>\n\t\t<string>/tmp/s&amp;h</string>\n\t</dict>\n</dict>"
        ));
    }

    /// Captured from `launchctl print` on 2026-10-24 (the pre-3.0 agent
    /// after `install.sh --upgrade` SIGTERM'd it), trimmed, names changed.
    const PRINT_EXITED: &str = "gui/501/Pluck = {
\tactive count = 0
\tpath = /Users/vgupta/Library/LaunchAgents/Pluck.plist
\ttype = LaunchAgent
\tstate = not running

\tprogram = /Applications/Pluck.app/Contents/MacOS/pluck
\targuments = {
\t\t/Applications/Pluck.app/Contents/MacOS/pluck
\t}

\tenvironment = {
\t\tOSLogRateLimit => 64
\t\tXPC_SERVICE_NAME => Pluck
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
\t\tname = Pluck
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
                "com.dhishumb.pluck.plist",
                real("/Applications/Pluck.app/Contents/MacOS/pluck", "/tmp/l"),
            ),
            (
                "scratch.plist",
                plist_xml(
                    "com.dhishumb.pluck.scratch-1",
                    "/x",
                    "/tmp/l",
                    &[("PLUCK_HOME".into(), "/tmp/h".into())],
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
