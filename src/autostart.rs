//! Launch at login, as a launchd LaunchAgent written by Hoarder itself.
//!
//! `~/Library/LaunchAgents/Hoarder.plist`, label `Hoarder` — the same file
//! and label the `auto-launch` crate used before 2.6.0, so an upgrade
//! replaces the old plist in place. Beyond `RunAtLoad` it sets `KeepAlive`
//! (launchd restarts Hoarder whenever it exits, after a crash too),
//! `ThrottleInterval` 5 s and `StandardErrorPath` `~/.hoarder/launchd.log`
//! (only what is printed before `log::install` lands there).
//!
//! Because of `KeepAlive`, three things need care:
//! - A launchd-started copy that finds another instance running must not
//!   exit (launchd would restart it every 5 s); `main` makes it wait for
//!   the instance lock instead (`launched_by_agent`).
//! - Quit must unload the agent first or launchd brings Hoarder straight
//!   back (`before_quit`).
//! - `launchctl bootout` stops the job's process, so a copy that *is* the
//!   job never boots itself out from the Settings toggle; the change to
//!   the plist file applies at the next login (or after Quit).
//!
//! Other platforms: launch at login is not implemented; the toggle logs
//! "unsupported".

/// launchd label, plist file name and the value launchd puts in
/// `XPC_SERVICE_NAME` for the job's process.
pub const LABEL: &str = "Hoarder";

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

/// The LaunchAgent plist for `exe`, with launchd's own stderr going to
/// `stderr_path`. Runs `exe daemon` (2.7.0+; a bare `hoarder` with data on
/// stdin would copy it instead). Pure so the content can be tested; a
/// plist without the `daemon` argument no longer matches
/// `plist_is_current` and is rewritten on the next start.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn plist_xml(exe: &str, stderr_path: &str) -> String {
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
</dict>
</plist>
"#,
        label = LABEL,
        exe = xml_escape(exe),
        stderr = xml_escape(stderr_path),
    )
}

/// True when this process was started by our LaunchAgent.
pub fn launched_by_agent() -> bool {
    std::env::var("XPC_SERVICE_NAME").is_ok_and(|v| v == LABEL)
}

/// Turn launch at login on or off for the running executable.
pub fn apply(enabled: bool) {
    let Some(path) = launch_path() else {
        eprintln!("hoarder: autostart: current_exe failed");
        return;
    };
    apply_path(enabled, &path);
}

fn apply_path(enabled: bool, path: &str) {
    if crate::paths::home_overridden() {
        eprintln!(
            "hoarder: autostart: {} is set; not touching the LaunchAgent",
            crate::paths::HOME_ENV
        );
        return;
    }
    let result = if enabled {
        imp::install(path)
    } else {
        imp::uninstall()
    };
    match result {
        Err(e) => eprintln!(
            "hoarder: autostart {} failed: {e}",
            if enabled { "enable" } else { "disable" }
        ),
        Ok(()) => {
            eprintln!(
                "hoarder: autostart {} → ok ({path})",
                if enabled { "enabled" } else { "disabled" }
            );
            crate::config::update(|c| {
                c.autostart_path = if enabled {
                    path.to_string()
                } else {
                    String::new()
                };
            });
        }
    }
}

/// Reconcile the LaunchAgent with `config.autostart` on every launch.
///
/// Also re-registers when the binary has moved since the agent was
/// written (e.g. the 1.0.x `~/.cargo/bin/hoarder` → `/Applications/Hoarder.app`
/// after `scripts/install.sh`), rewrites a plist that predates 2.6.0 (no
/// `KeepAlive`), and loads the agent when it is enabled but not loaded
/// (after Quit, until the next login) so this copy is supervised too.
#[cfg(target_os = "macos")]
pub fn sync_on_startup() {
    if crate::paths::home_overridden() {
        eprintln!(
            "hoarder: autostart: {} is set; leaving the LaunchAgent alone",
            crate::paths::HOME_ENV
        );
        return;
    }
    let cfg = crate::config::get();
    let want = cfg.autostart;
    let Some(exe) = launch_path() else {
        return;
    };
    let actual = imp::plist_exists();
    if want != actual {
        apply_path(want, &exe);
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
                "hoarder: autostart target {:?} is gone; re-registering as {exe:?}",
                cfg.autostart_path
            );
            apply_path(true, &exe);
            return;
        }
        cfg.autostart_path.clone()
    };
    if !imp::plist_is_current(&target) {
        eprintln!("hoarder: autostart: LaunchAgent plist is out of date; rewriting it");
        apply_path(true, &target);
    } else if !launched_by_agent() && !imp::job_loaded() {
        eprintln!("hoarder: autostart: LaunchAgent is not loaded; loading it");
        apply_path(true, &target);
    }
}

#[cfg(not(target_os = "macos"))]
pub fn sync_on_startup() {
    if crate::config::get().autostart {
        eprintln!("hoarder: autostart: launch at login is unsupported on this platform");
    }
}

/// Called by `quit_now`. With `KeepAlive`, launchd would restart a quit
/// Hoarder within seconds, so unload the agent first; it loads again at
/// the next login. If this process is the job, the bootout ends it — that
/// is the quit.
pub fn before_quit() {
    if crate::paths::home_overridden() {
        return;
    }
    imp::before_quit();
}

#[cfg(target_os = "macos")]
mod imp {
    use std::path::PathBuf;
    use std::process::Command;
    use std::time::Duration;

    use super::{LABEL, launched_by_agent, plist_xml};

    fn plist_path() -> Option<PathBuf> {
        let home = directories::BaseDirs::new()?.home_dir().to_path_buf();
        Some(
            home.join("Library/LaunchAgents")
                .join(format!("{LABEL}.plist")),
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
        format!("{}/{LABEL}", domain())
    }

    fn launchctl(args: &[&str]) -> Result<(), String> {
        let out = Command::new("/bin/launchctl")
            .args(args)
            .output()
            .map_err(|e| format!("launchctl: {e}"))?;
        if out.status.success() {
            Ok(())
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

    pub fn plist_exists() -> bool {
        plist_path().is_some_and(|p| p.is_file())
    }

    pub fn plist_is_current(exe: &str) -> bool {
        plist_path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .is_some_and(|s| s == plist_xml(exe, &stderr_path()))
    }

    pub fn job_loaded() -> bool {
        launchctl(&["print", &service()]).is_ok()
    }

    pub fn install(exe: &str) -> Result<(), String> {
        let path = plist_path().ok_or("no home directory")?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        crate::paths::atomic_write(&path, plist_xml(exe, &stderr_path()).as_bytes())
            .map_err(|e| format!("{}: {e}", path.display()))?;
        eprintln!("hoarder: autostart: wrote {}", path.display());
        if launched_by_agent() {
            // Reloading would stop this very process.
            eprintln!(
                "hoarder: autostart: running as the {LABEL} job; the new plist applies at the next login"
            );
            return Ok(());
        }
        // Unload whatever is loaded under the label (an old plist, or a
        // standby copy of us), then load the new plist. With RunAtLoad,
        // launchd starts a copy that waits on the instance lock.
        let _ = launchctl(&["bootout", &service()]);
        let path = path.to_string_lossy();
        let mut last = Ok(());
        for attempt in 0..3 {
            if attempt > 0 {
                std::thread::sleep(Duration::from_millis(300));
            }
            last = launchctl(&["bootstrap", &domain(), &path]);
            if last.is_ok() {
                eprintln!("hoarder: autostart: loaded {} into {}", LABEL, domain());
                break;
            }
        }
        last
    }

    pub fn uninstall() -> Result<(), String> {
        if let Some(path) = plist_path() {
            match std::fs::remove_file(&path) {
                Ok(()) => eprintln!("hoarder: autostart: removed {}", path.display()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(format!("{}: {e}", path.display())),
            }
        }
        if launched_by_agent() {
            eprintln!(
                "hoarder: autostart: running as the {LABEL} job; it stays loaded until Quit or logout"
            );
        } else if job_loaded() {
            launchctl(&["bootout", &service()])?;
            eprintln!("hoarder: autostart: unloaded {LABEL}");
        }
        Ok(())
    }

    pub fn before_quit() {
        if !job_loaded() {
            return;
        }
        eprintln!(
            "hoarder: quit: unloading LaunchAgent {LABEL} so launchd does not restart Hoarder \
             (it loads again at the next login)"
        );
        // If we are the job, bootout ends this process: get the line out first.
        crate::log::flush();
        match launchctl(&["bootout", &service()]) {
            Ok(()) => eprintln!("hoarder: quit: LaunchAgent unloaded"),
            Err(e) => eprintln!("hoarder: quit: {e}"),
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    pub fn install(_exe: &str) -> Result<(), String> {
        Err("unsupported on this platform".into())
    }

    pub fn uninstall() -> Result<(), String> {
        Err("unsupported on this platform".into())
    }

    pub fn before_quit() {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plist_has_the_supervision_keys() {
        let xml = plist_xml(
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
    }

    #[test]
    fn plist_escapes_paths() {
        let xml = plist_xml("/tmp/a&b<c>/hoarder", "/tmp/log");
        assert!(xml.contains("<string>/tmp/a&amp;b&lt;c&gt;/hoarder</string>"));
    }

    /// launchd's own parser agrees the file is a valid plist.
    #[cfg(target_os = "macos")]
    #[test]
    fn plist_passes_plutil() {
        let d = crate::paths::test_dir("plist-lint");
        let p = d.join("Hoarder.plist");
        std::fs::write(
            &p,
            plist_xml("/Applications/Hoarder.app/Contents/MacOS/hoarder", "/tmp/l"),
        )
        .unwrap();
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
        let _ = std::fs::remove_dir_all(&d);
    }
}
