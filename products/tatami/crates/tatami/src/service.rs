//! `tatami service …`: a per-user launchd agent that starts `tatamid` at
//! login and restarts it after a crash, never after `quit`. `install` and
//! `uninstall` are the installer's; `enable`/`disable` toggle start at
//! login without touching a running daemon (the menu's "Start at login");
//! `start`/`stop`/`restart` are the daemon's lifecycle. The agent points
//! at the `tatamid` next to this binary, so installing new binaries in
//! place is enough. On macOS from 1.10.0 that `tatamid` is a link into
//! Tatami.app, and the agent names the app's executable itself: macOS
//! keeps the Accessibility grant for the app (its bundle id), and only a
//! process started as the app's executable is the app to it.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

const LABEL: &str = "com.vgupta.tatami";

fn plist_path() -> Option<PathBuf> {
    Some(
        PathBuf::from(std::env::var_os("HOME")?)
            .join("Library/LaunchAgents")
            .join(format!("{LABEL}.plist")),
    )
}

/// The `tatamid` next to this binary, for the agent to run. This binary
/// is often run through a link (`~/.local/bin/tatami`, and `current_exe`
/// is then the link's path), so the `tatamid` beside it may be a link too.
fn daemon_path() -> Option<PathBuf> {
    let me = std::env::current_exe().ok()?;
    let sibling = me.parent()?.join("tatamid");
    sibling.exists().then(|| program_of(sibling))
}

/// What launchd is to run for `daemon`: a link is followed to the file
/// (the app's `Contents/MacOS/tatamid`), anything else is itself.
fn program_of(daemon: PathBuf) -> PathBuf {
    let linked = fs::symlink_metadata(&daemon).is_ok_and(|m| m.file_type().is_symlink());
    if linked {
        fs::canonicalize(&daemon).unwrap_or(daemon)
    } else {
        daemon
    }
}

fn log_dir() -> PathBuf {
    tatami_state_dir().join("log")
}

/// Mirrors tatami-state's resolution without depending on the crate:
/// `$TATAMI_STATE_DIR`, else klug-paths' `tatami_state_dir`
/// (`data/tatami/state`, whether or not it exists).
pub(crate) fn tatami_state_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("TATAMI_STATE_DIR") {
        return PathBuf::from(d);
    }
    klug_paths::tatami_state_dir().unwrap_or_else(|| PathBuf::from("/tmp/tatami-state"))
}

fn uid() -> u32 {
    // SAFETY: getuid cannot fail and has no preconditions.
    unsafe { getuid() }
}
unsafe extern "C" {
    fn getuid() -> u32;
}

fn launchctl(args: &[&str]) -> bool {
    Command::new("launchctl")
        .args(args)
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn daemon_running() -> bool {
    Command::new("pgrep")
        .args(["-x", "tatamid"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn is_loaded(target: &str) -> bool {
    Command::new("launchctl")
        .args(["print", target])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// The plist's `AssociatedBundleIdentifiers` when the daemon is an app's
/// executable: System Settings' Login Items then lists the agent as
/// Tatami, the app, rather than as an unnamed background item of
/// whoever signed it. The bare binary has no app to name.
fn associated(daemon: &Path) -> String {
    let in_app = daemon
        .parent()
        .and_then(|d| d.parent())
        .and_then(|d| d.parent())
        .and_then(|a| a.extension())
        .is_some_and(|x| x == "app")
        && daemon
            .parent()
            .is_some_and(|d| d.ends_with("Contents/MacOS"));
    if in_app {
        format!("\n\t<key>AssociatedBundleIdentifiers</key><array><string>{LABEL}</string></array>")
    } else {
        String::new()
    }
}

/// The agent: start at login, restart only after a crash (`SuccessfulExit
/// = false`), so `tatami quit` stays quit and `tatami service start`
/// brings it back.
fn write_plist(plist: &Path) -> Result<PathBuf, String> {
    let daemon = daemon_path()
        .ok_or("no `tatamid` next to this binary; install both to the same directory")?;
    let logs = log_dir();
    let _ = tatami_protocol::private::create_dir(&logs);
    let assoc = associated(&daemon);
    let body = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key><string>{LABEL}</string>
	<key>ProgramArguments</key><array><string>{daemon}</string></array>
	<key>RunAtLoad</key><true/>
	<key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>
	<key>ProcessType</key><string>Interactive</string>
	<key>StandardOutPath</key><string>{out}</string>
	<key>StandardErrorPath</key><string>{out}</string>
	<key>EnvironmentVariables</key><dict><key>RUST_LOG</key><string>info</string></dict>{assoc}
</dict>
</plist>
"#,
        daemon = daemon.display(),
        out = logs.join("tatamid.log").display(),
    );
    if let Some(dir) = plist.parent() {
        let _ = fs::create_dir_all(dir);
    }
    fs::write(plist, body).map_err(|e| format!("write {}: {e}", plist.display()))?;
    Ok(daemon)
}

fn bootstrap(plist: &Path) -> bool {
    launchctl(&[
        "bootstrap",
        &format!("gui/{}", uid()),
        plist.to_str().unwrap_or_default(),
    ])
}

pub fn run(args: &[String]) -> ExitCode {
    let Some(plist) = plist_path() else {
        eprintln!("tatami: HOME is not set");
        return ExitCode::FAILURE;
    };
    let target = format!("gui/{}/{LABEL}", uid());
    match args.first().map(String::as_str) {
        Some("install") => {
            let daemon = match write_plist(&plist) {
                Ok(d) => d,
                Err(e) => {
                    eprintln!("tatami: {e}");
                    return ExitCode::FAILURE;
                }
            };
            // Re-bootstrap cleanly if an older agent is loaded.
            let _ = launchctl(&["bootout", &target]);
            if !bootstrap(&plist) {
                eprintln!("tatami: launchctl bootstrap failed");
                return ExitCode::FAILURE;
            }
            println!("installed {} → {}", plist.display(), daemon.display());
            println!("logs: {}", log_dir().join("tatamid.log").display());
            ExitCode::SUCCESS
        }
        // The plist alone, for the installer's `--migrate`: the log moves
        // with the state folder. Loading it (or not) is the caller's.
        Some("write-plist") => match write_plist(&plist) {
            Ok(_) => {
                println!("wrote {}", plist.display());
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("tatami: {e}");
                ExitCode::FAILURE
            }
        },
        Some("uninstall") => {
            let _ = launchctl(&["bootout", &target]);
            match fs::remove_file(&plist) {
                Ok(()) => println!("removed {}", plist.display()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => println!("not installed"),
                Err(e) => {
                    eprintln!("tatami: {e}");
                    return ExitCode::FAILURE;
                }
            }
            ExitCode::SUCCESS
        }
        // Start at login, without disturbing a daemon that is running now.
        Some("enable") => {
            if let Err(e) = write_plist(&plist) {
                eprintln!("tatami: {e}");
                return ExitCode::FAILURE;
            }
            if is_loaded(&target) {
                println!("tatamid starts at login (already loaded)");
            } else if daemon_running() {
                println!("tatamid starts at login; the running daemon continues");
            } else if bootstrap(&plist) {
                println!("tatamid starts at login, and is starting now");
            } else {
                eprintln!("tatami: launchctl bootstrap failed; starts at next login");
            }
            ExitCode::SUCCESS
        }
        Some("disable") => {
            match fs::remove_file(&plist) {
                Ok(()) => println!(
                    "tatamid no longer starts at login; a running daemon continues until `tatami quit`"
                ),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => println!("not installed"),
                Err(e) => {
                    eprintln!("tatami: {e}");
                    return ExitCode::FAILURE;
                }
            }
            ExitCode::SUCCESS
        }
        Some("start") => {
            if daemon_running() {
                println!("tatamid is already running");
                return ExitCode::SUCCESS;
            }
            let ok = if is_loaded(&target) {
                launchctl(&["kickstart", &target])
            } else if plist.exists() {
                bootstrap(&plist)
            } else {
                eprintln!(
                    "tatami: no launchd agent; `tatami service enable` first, or run `tatamid`"
                );
                return ExitCode::FAILURE;
            };
            if ok {
                println!("started {LABEL}");
                ExitCode::SUCCESS
            } else {
                eprintln!("tatami: launchctl could not start {LABEL}");
                ExitCode::FAILURE
            }
        }
        Some("stop") => {
            if !daemon_running() {
                println!("tatamid is not running");
                return ExitCode::SUCCESS;
            }
            // `quit` saves the layout and un-parks every window; launchd
            // does not restart a clean exit.
            crate::request(vec!["quit".into()])
        }
        // Quit through the socket first: after a hot swap the running
        // daemon is not launchd's process, and `kickstart -k` would not
        // reach it.
        Some("restart") => {
            if daemon_running() {
                let _ = crate::request(vec!["quit".into()]);
                for _ in 0..40 {
                    if !daemon_running() {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(250));
                }
            }
            let ok = if is_loaded(&target) {
                launchctl(&["kickstart", "-k", &target])
            } else if plist.exists() {
                bootstrap(&plist)
            } else {
                eprintln!(
                    "tatami: no launchd agent; `tatami service enable` first, or run `tatamid`"
                );
                return ExitCode::FAILURE;
            };
            if ok {
                println!("restarted {LABEL}");
                ExitCode::SUCCESS
            } else {
                eprintln!("tatami: launchctl could not start {LABEL}");
                ExitCode::FAILURE
            }
        }
        Some("status") | None => {
            println!(
                "start at login: {} ({})",
                if plist.exists() { "yes" } else { "no" },
                plist.display()
            );
            println!(
                "launchd: {}",
                if is_loaded(&target) {
                    "loaded"
                } else {
                    "not loaded"
                }
            );
            println!(
                "tatamid: {}",
                if daemon_running() {
                    "running"
                } else {
                    "not running"
                }
            );
            ExitCode::SUCCESS
        }
        Some(other) => {
            eprintln!(
                "tatami: unknown service command `{other}` (install|write-plist|uninstall|enable|disable|start|stop|restart|status)"
            );
            ExitCode::FAILURE
        }
    }
}

/// `tatami hot-swap` on macOS. The daemon asks launchd for the new
/// tatamid (one started from here, a terminal, would be the terminal's
/// for Accessibility and lose tatamid's grant), so launchd must be able
/// to: an agent on disk but not loaded is loaded first, and with no
/// daemon running there is nothing to swap, so launchd starts one.
#[cfg(target_os = "macos")]
pub fn hot_swap(args: Vec<String>) -> ExitCode {
    let Some(plist) = plist_path() else {
        eprintln!("tatami: HOME is not set");
        return ExitCode::FAILURE;
    };
    let target = format!("gui/{}/{LABEL}", uid());
    if !is_loaded(&target) {
        if !plist.exists() {
            eprintln!(
                "tatami: no launchd agent ({}); only launchd may start tatamid on macOS, \
                 or it loses the Accessibility grant. `tatami service install` sets it up",
                plist.display()
            );
            return ExitCode::FAILURE;
        }
        if !bootstrap(&plist) {
            eprintln!("tatami: launchctl bootstrap {} failed", plist.display());
            return ExitCode::FAILURE;
        }
        println!(
            "loaded the launchd agent {LABEL}: tatamid is started by launchd, never from a terminal"
        );
    }
    if !daemon_running() {
        return if launchctl(&["kickstart", &target]) {
            println!("tatamid was not running: launchd started it (`tatami service start`)");
            ExitCode::SUCCESS
        } else {
            eprintln!("tatami: launchctl could not start {LABEL}");
            ExitCode::FAILURE
        };
    }
    crate::request(args)
}

/// Quick environment checks that need no daemon.
pub fn doctor() -> ExitCode {
    let sock = tatami_protocol::socket_path();
    println!(
        "socket: {} ({})",
        sock.display(),
        if sock.exists() { "present" } else { "absent" }
    );
    println!(
        "tatamid process: {}",
        if daemon_running() {
            "running"
        } else {
            "not running"
        }
    );
    for other in ["Rectangle", "AeroSpace", "yabai", "skhd", "Amethyst"] {
        let on = Command::new("pgrep")
            .args(["-x", other])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        if on {
            println!("warning: {other} is running and will fight over windows or Alt chords");
        }
    }
    let spaces = Command::new("defaults")
        .args(["read", "com.apple.spaces", "spans-displays"])
        .output()
        .ok();
    if let Some(o) = spaces {
        let v = String::from_utf8_lossy(&o.stdout).trim().to_string();
        if !v.is_empty() {
            println!(
                "'Displays have separate Spaces': {}",
                if v == "0" {
                    "off (displays span)"
                } else {
                    "on"
                }
            );
        }
    }
    println!("Accessibility trust is reported by the daemon: `tatami ping`");
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ~/.local/bin/tatamid linking into Tatami.app: the agent runs the
    /// app's executable, not the link (macOS would not see the app). A
    /// bare binary is named as it is, links in its folders and all.
    #[test]
    fn the_agent_runs_the_file_a_link_names() {
        let root = std::env::temp_dir().join(format!("tatami-service-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let macos = root.join("Tatami.app/Contents/MacOS");
        let bin = root.join("bin");
        fs::create_dir_all(&macos).unwrap();
        fs::create_dir_all(&bin).unwrap();
        fs::write(macos.join("tatamid"), "").unwrap();
        std::os::unix::fs::symlink(macos.join("tatamid"), bin.join("tatamid")).unwrap();
        fs::write(bin.join("bare"), "").unwrap();
        let real = fs::canonicalize(macos.join("tatamid")).unwrap();
        assert_eq!(program_of(bin.join("tatamid")), real);
        assert!(real.ends_with("Tatami.app/Contents/MacOS/tatamid"));
        assert_eq!(program_of(bin.join("bare")), bin.join("bare"));
        // A broken link is left as it is (and fails to start, visibly).
        std::os::unix::fs::symlink(root.join("gone"), bin.join("dangling")).unwrap();
        assert_eq!(program_of(bin.join("dangling")), bin.join("dangling"));
        // Only the app's executable names the app to Login Items.
        assert!(associated(&real).contains("<string>com.vgupta.tatami</string>"));
        assert_eq!(associated(&bin.join("bare")), "");
        let _ = fs::remove_dir_all(&root);
    }
}
