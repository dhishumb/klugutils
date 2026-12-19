//! `klug admin earwig [--undo]`: the one step on a Mac that needs an
//! administrator, kept out of `setup` and `update` (docs/plans/
//! earwig-onboarding.md, design 6). Also the capture-mode line `status`,
//! `doctor` and the end of an update show for Earwig.
//!
//! Earwig works without privileges ("reduced mode"). Packet capture for
//! programs it did not start needs read access to `/dev/bpf*`, which its own
//! `earwig install` gives once through `sudo`: an `access_bpf` group with
//! the user in it, a boot script and a LaunchDaemon under `/Library`
//! (klug.toml `system`). Here klug:
//!
//! 1. asks the installed earwig what is set up (`earwig install --status
//!    --json`, no sudo, bounded);
//! 2. takes the script from earwig itself (`earwig install --dry-run`, or
//!    `earwig uninstall --dry-run` for `--undo`) and shows it, with what
//!    it changes;
//! 3. only at a terminal, and only on `y`, runs exactly that script with
//!    `sudo /bin/sh <file>` in this terminal (sudo asks the password; no
//!    dialog), then asks the status again.
//!
//! `--dry-run` shows and runs nothing. `setup`, `update` and `install`
//! never call any of this beyond the status question: they never run sudo
//! and never ask for an administrator password. The shell integration
//! block (`earwig install --shell-only`, no sudo) is not part of this.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::Ctx;
use crate::layout;
use crate::manifest::Manifest;
use crate::util::{Result, expand, tilde};

/// The one product with an administrator step.
pub const TENANT: &str = "earwig";

/// How long earwig gets to answer a status or dry-run question.
const ASK_LIMIT: Duration = Duration::from_secs(10);

/// The test seam for `sudo`: honoured only in an isolated context (klug's
/// tests) or a scratch run (KLUG_SCRATCH=1); a real run always uses
/// `/usr/bin/sudo`.
pub const SUDO_ENV: &str = "KLUG_SUDO";

pub const USAGE: &str = "usage: klug admin earwig [--undo] [--dry-run]";

fn w(e: std::io::Error) -> String {
    e.to_string()
}

/// Earwig's capture state, as `earwig install --status --json` says it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Capture {
    /// Packet capture works for this user.
    On,
    /// Set up; this login session does not have the group yet.
    NeedsLogin,
    /// Set up by an older Earwig whose boot script differs from the one
    /// this one would install.
    Older,
    /// Some pieces missing, with earwig's own summary.
    Partial(String),
    /// Not set up: reduced mode.
    Off,
    /// No answer (earwig missing, failed, too slow, or unreadable JSON).
    Unknown(String),
}

impl Capture {
    /// What is so, in words.
    pub fn what(&self) -> String {
        match self {
            Capture::On => "capture on".to_string(),
            Capture::NeedsLogin => {
                "capture set up; log out and back in for it to apply".to_string()
            }
            Capture::Older => "capture set up by an older Earwig".to_string(),
            Capture::Partial(s) => format!("capture partly set up ({s})"),
            Capture::Off => "capture off (reduced mode)".to_string(),
            Capture::Unknown(why) => format!("capture: cannot tell ({why})"),
        }
    }

    /// What to run about it, if anything.
    pub fn fix(&self) -> Option<&'static str> {
        match self {
            Capture::Older => Some("`./klug admin earwig` updates it"),
            Capture::Partial(_) => Some("`./klug admin earwig` repairs it"),
            Capture::Off => {
                Some("`./klug admin earwig` sets it up (an administrator password, once)")
            }
            _ => None,
        }
    }

    /// The words for the status and doctor line.
    pub fn line(&self) -> String {
        match self.fix() {
            Some(f) => format!("{}: {f}", self.what()),
            None => self.what(),
        }
    }

    /// A short word for `status --json`.
    pub fn word(&self) -> &'static str {
        match self {
            Capture::On => "on",
            Capture::NeedsLogin => "login needed",
            Capture::Older => "older",
            Capture::Partial(_) => "partial",
            Capture::Off => "off",
            Capture::Unknown(_) => "unknown",
        }
    }
}

/// Reads `earwig install --status --json`'s answer.
pub fn parse_status(text: &str) -> Capture {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(text.trim()) else {
        return Capture::Unknown("its answer is not JSON".to_string());
    };
    let install = &v["install"];
    let facts = &install["facts"];
    let older = facts["boot_script_installed"].as_bool() == Some(true)
        && facts["boot_script_current"].as_bool() == Some(false);
    match install["state"].as_str() {
        Some("ready") if older => Capture::Older,
        Some("ready") => Capture::On,
        Some("needs_relogin") if older => Capture::Older,
        Some("needs_relogin") => Capture::NeedsLogin,
        Some("partial") => Capture::Partial(
            install["summary"]
                .as_str()
                .unwrap_or("partly installed")
                .to_string(),
        ),
        Some("not_installed") => Capture::Off,
        Some(other) => Capture::Unknown(format!("state {other:?}")),
        None => Capture::Unknown("no state in its answer".to_string()),
    }
}

/// The installed earwig, when there is one.
fn earwig_bin(ctx: &Ctx, m: &Manifest) -> Option<PathBuf> {
    let t = m.tenant.get(TENANT)?;
    let b = expand(t.binaries.first()?, &ctx.home);
    b.exists().then_some(b)
}

/// Runs `bin args` with klug's child environment, stdin closed and stderr
/// dropped, killed after `limit`: (exit success, stdout).
fn stdout_of(ctx: &Ctx, bin: &Path, args: &[&str], limit: Duration) -> Result<(bool, String)> {
    let mut cmd = Command::new(bin);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    ctx.child_env(&mut cmd);
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let mut out = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut s = Vec::new();
        if let Some(o) = out.as_mut() {
            let _ = o.read_to_end(&mut s);
        }
        s
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(st) => break st,
            None if start.elapsed() > limit => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("no answer within {}s", limit.as_secs()));
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    let text = String::from_utf8_lossy(&reader.join().unwrap_or_default()).into_owned();
    Ok((status.success(), text))
}

/// Earwig's capture state on this Mac; None where there is no question to
/// ask (not macOS, no earwig tenant, earwig not installed).
pub fn capture(ctx: &Ctx, m: &Manifest) -> Option<Capture> {
    if ctx.os != "macos" {
        return None;
    }
    let bin = earwig_bin(ctx, m)?;
    Some(
        match stdout_of(ctx, &bin, &["install", "--status", "--json"], ASK_LIMIT) {
            Ok((_, text)) if !text.trim().is_empty() => parse_status(&text),
            Ok((ok, _)) => Capture::Unknown(format!(
                "`earwig install --status --json` {}",
                if ok { "said nothing" } else { "failed" }
            )),
            Err(e) => Capture::Unknown(e),
        },
    )
}

/// The `sudo` to run: `/usr/bin/sudo`, or [`SUDO_ENV`] in a test or
/// scratch run.
fn sudo(ctx: &Ctx) -> PathBuf {
    if (ctx.isolated || layout::scratch(ctx))
        && let Some(s) = ctx.var(SUDO_ENV).filter(|s| !s.is_empty())
    {
        return PathBuf::from(s);
    }
    PathBuf::from("/usr/bin/sudo")
}

/// `klug admin …`.
pub fn command(ctx: &Ctx, out: &mut dyn Write, rest: &[String]) -> Result<i32> {
    let mut undo = false;
    let mut dry = false;
    let mut names = Vec::new();
    for a in rest {
        match a.as_str() {
            "--undo" => undo = true,
            "--dry-run" => dry = true,
            "-h" | "--help" => {
                writeln!(out, "{USAGE}").map_err(w)?;
                return Ok(0);
            }
            s if s.starts_with('-') => return Err(format!("unknown option {s}\n{USAGE}")),
            s => names.push(s.to_string()),
        }
    }
    match names.as_slice() {
        [n] if n == TENANT => {}
        [n] => {
            writeln!(
                out,
                "klug admin: {n} has no administrator step (only {TENANT} has one)"
            )
            .map_err(w)?;
            return Ok(2);
        }
        _ => return Err(USAGE.to_string()),
    }
    let m = Manifest::load(&ctx.repo)?;
    let t = m.get(TENANT)?;
    if ctx.os != "macos" {
        writeln!(
            out,
            "klug admin earwig: packet capture is set up on macOS only; nothing to do on {}",
            ctx.os
        )
        .map_err(w)?;
        return Ok(1);
    }
    let Some(bin) = earwig_bin(ctx, &m) else {
        writeln!(
            out,
            "klug admin earwig: earwig is not installed here; `./klug setup earwig` installs it (no administrator password)"
        )
        .map_err(w)?;
        return Ok(1);
    };
    let shown_bin = tilde(&bin, &ctx.home);

    // 1. What is set up now.
    let before = capture(ctx, &m).unwrap_or(Capture::Unknown("no answer".to_string()));
    writeln!(out, "earwig: {}", before.line()).map_err(w)?;
    let present: Vec<&String> = t
        .system
        .iter()
        .filter(|p| Path::new(p).symlink_metadata().is_ok())
        .collect();
    if !undo && before == Capture::On {
        writeln!(out, "klug admin earwig: nothing to do").map_err(w)?;
        return Ok(0);
    }
    if undo && present.is_empty() && before == Capture::Off {
        writeln!(
            out,
            "klug admin earwig --undo: nothing of earwig's is under /Library; nothing to undo"
        )
        .map_err(w)?;
        return Ok(0);
    }

    // 2. The script, from earwig itself.
    let args: &[&str] = if undo {
        &["uninstall", "--dry-run"]
    } else {
        &["install", "--dry-run"]
    };
    let script = match stdout_of(ctx, &bin, args, ASK_LIMIT) {
        Ok((true, s)) if s.starts_with("#!/bin/sh") => s,
        Ok((ok, s)) => {
            writeln!(
                out,
                "klug admin earwig: `{shown_bin} {}` gave no script ({}); nothing run",
                args.join(" "),
                if ok {
                    format!("{} bytes, not a shell script", s.len())
                } else {
                    "it failed".to_string()
                }
            )
            .map_err(w)?;
            return Ok(1);
        }
        Err(e) => {
            writeln!(
                out,
                "klug admin earwig: `{shown_bin} {}`: {e}; nothing run",
                args.join(" ")
            )
            .map_err(w)?;
            return Ok(1);
        }
    };
    writeln!(out).map_err(w)?;
    if undo {
        writeln!(
            out,
            "This takes back what `klug admin earwig` set up, as root (sudo, your password once):"
        )
        .map_err(w)?;
        writeln!(
            out,
            "  the launchd job and boot script under /Library, your access_bpf membership, and the access_bpf group if earwig made it"
        )
        .map_err(w)?;
        writeln!(
            out,
            "  (Wireshark's ChmodBPF, if installed, keeps the group and /dev/bpf*). The shell integration block is not touched:"
        )
        .map_err(w)?;
        writeln!(out, "  `earwig uninstall --shell-only` removes it.").map_err(w)?;
    } else {
        writeln!(
            out,
            "This lets you capture packets without sudo, for programs earwig did not start. As root (sudo, your password once):"
        )
        .map_err(w)?;
        writeln!(
            out,
            "  an access_bpf group (Wireshark's, if it is there) with you in it, read access to /dev/bpf* for that group at every boot:"
        )
        .map_err(w)?;
        for p in &t.system {
            writeln!(out, "    {p}").map_err(w)?;
        }
        writeln!(
            out,
            "  It takes effect after you log out and back in. `./klug admin earwig --undo` takes it back."
        )
        .map_err(w)?;
    }
    writeln!(out, "\nThe script (from `{shown_bin} {}`):", args.join(" ")).map_err(w)?;
    writeln!(out, "-----").map_err(w)?;
    write!(out, "{script}").map_err(w)?;
    if !script.ends_with('\n') {
        writeln!(out).map_err(w)?;
    }
    writeln!(out, "-----").map_err(w)?;
    if dry {
        writeln!(out, "klug admin earwig: --dry-run; nothing run").map_err(w)?;
        return Ok(0);
    }
    if !ctx.answers.terminal() {
        writeln!(
            out,
            "klug admin earwig: sudo asks your password at a terminal, and this is not one; nothing run"
        )
        .map_err(w)?;
        return Ok(1);
    }
    if !ctx.confirm(out, "Run it now with sudo?") {
        writeln!(out, "klug admin earwig: nothing run").map_err(w)?;
        return Ok(0);
    }

    // 3. Exactly the script shown, from a private file.
    let dir = ctx.klug_home.join("tmp");
    crate::util::private_dir(&dir)?;
    let file = dir.join(format!("earwig-admin-{}.sh", std::process::id()));
    crate::util::write_private(&file, script.as_bytes())?;
    let mut cmd = Command::new(sudo(ctx));
    cmd.arg("/bin/sh").arg(&file);
    ctx.child_env(&mut cmd);
    let st = cmd.status();
    let _ = std::fs::remove_file(&file);
    let code = match st {
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => {
            writeln!(out, "klug admin earwig: could not run sudo: {e}").map_err(w)?;
            return Ok(1);
        }
    };
    let after = capture(ctx, &m).unwrap_or(Capture::Unknown("no answer".to_string()));
    writeln!(out, "earwig: {}", after.line()).map_err(w)?;
    if code != 0 {
        writeln!(
            out,
            "klug admin earwig: the script ended with exit {code}; without administrator rights, give `earwig install --dry-run --user $(id -un)` to whoever has them"
        )
        .map_err(w)?;
        return Ok(1);
    }
    Ok(0)
}

/// Registry key: the end of an update said once that capture is off.
pub const HINT_KEY: &str = "earwig_capture_hint";

/// After an update that has Earwig selected and installed: one line when
/// capture is off, the first time only (recorded in the registry).
pub fn hint_once(
    ctx: &Ctx,
    out: &mut dyn Write,
    m: &Manifest,
    reg: &crate::registry::Registry,
    selected: &[String],
) -> Result<()> {
    if !selected.iter().any(|s| s == TENANT) || reg.machine(HINT_KEY)?.is_some() {
        return Ok(());
    }
    if let Some(Capture::Off) = capture(ctx, m) {
        writeln!(
            out,
            "earwig: packet capture is off (reduced mode); `./klug admin earwig` sets it up with your administrator password, once. Not said again."
        )
        .map_err(w)?;
        reg.set_machine(HINT_KEY, &crate::util::now_secs().to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(state: &str, installed: bool, current: bool) -> String {
        serde_json::json!({
            "schema": 1,
            "install": {
                "state": state,
                "summary": "partly installed; missing: the boot script",
                "facts": {"boot_script_installed": installed, "boot_script_current": current},
            },
            "shell": null,
        })
        .to_string()
    }

    #[test]
    fn each_state_reads_as_one_line() {
        assert_eq!(parse_status(&st("ready", true, true)), Capture::On);
        assert_eq!(parse_status(&st("ready", true, false)), Capture::Older);
        // Wireshark's ChmodBPF: no boot script of earwig's, nothing older.
        assert_eq!(parse_status(&st("ready", false, false)), Capture::On);
        assert_eq!(
            parse_status(&st("needs_relogin", true, true)),
            Capture::NeedsLogin
        );
        assert_eq!(
            parse_status(&st("not_installed", false, false)),
            Capture::Off
        );
        assert!(matches!(
            parse_status(&st("partial", false, false)),
            Capture::Partial(s) if s.contains("boot script")
        ));
        assert!(matches!(parse_status("oops"), Capture::Unknown(_)));
        assert!(matches!(parse_status("{}"), Capture::Unknown(_)));
        // 0.1.0 has no boot_script_current: never "older".
        let old = r#"{"install":{"state":"ready","facts":{"boot_script_installed":true}}}"#;
        assert_eq!(parse_status(old), Capture::On);
        assert!(Capture::Off.line().contains("./klug admin earwig"));
    }
}
