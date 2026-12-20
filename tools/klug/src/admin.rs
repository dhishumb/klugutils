//! Earwig's two steps after its install, and `klug admin earwig [--undo]`,
//! the one step that needs an administrator. Also the capture-mode line
//! `status` and `doctor` show for Earwig.
//!
//! Earwig works without privileges ("reduced mode"). Packet capture for
//! programs it did not start needs what its own `earwig install` gives once
//! through `sudo` (klug.toml `system`, each OS its own paths):
//!
//! - macOS: read access to `/dev/bpf*`: an `access_bpf` group with the user
//!   in it, a boot script and a LaunchDaemon under `/Library`;
//! - Linux: a raw socket: a root-owned copy of earwig with `cap_net_raw`
//!   only, that only the user's group may run, under
//!   `/usr/local/lib/earwig/` (a capability on `~/.local/bin/earwig` itself
//!   would be lost at every update's swap; the copy survives updates, so an
//!   update never asks again).
//!
//! `klug admin earwig`:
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
//! `--dry-run` shows and runs nothing.
//!
//! **After an install** ([`after_install`]: `setup`, `update` and `install`
//! with Earwig selected and installed; the owner's choice of 2026-12-19,
//! "packet capture is important"), by default and without a y/n question:
//!
//! 1. the shell integration (`earwig install --shell-only`, no sudo), only
//!    when `earwig install --shell-only --status --json` says it is not
//!    there or not current, so an rc file already right is never
//!    rewritten;
//! 2. packet capture, only when the status says it is off, partly set up
//!    or set up by an older Earwig: a short statement of what changes and
//!    why a password is needed first, then step 3 above without the
//!    question. Ctrl-C at sudo's prompt reaches sudo, not klug. Skipped,
//!    with one line saying how to do it later, away from a terminal (CI,
//!    the rehearsals), in a scratch or test run without the `KLUG_SUDO`
//!    stand-in, and on `update` after an automatic try that did not finish
//!    (`setup earwig` asks again). A cancelled or failed sudo never fails
//!    the run: Earwig stays installed, in reduced mode.
//!
//! `--no-shell` / `--no-admin` on setup, update or install leave either
//! out on this machine (remembered in the registry; `--shell` / `--admin`
//! put it back).

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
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
    // macOS: earwig's boot script differs; Linux: its capture helper does.
    let differs = |installed: &str, current: &str| {
        facts[installed].as_bool() == Some(true) && facts[current].as_bool() == Some(false)
    };
    let older = differs("boot_script_installed", "boot_script_current")
        || differs("helper_installed", "helper_current");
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

/// Runs `bin args` with klug's child environment and stdin closed, killed
/// after `limit`: (exit success, stdout, stderr).
fn output_of(
    ctx: &Ctx,
    bin: &Path,
    args: &[&str],
    limit: Duration,
) -> Result<(bool, String, String)> {
    let mut cmd = Command::new(bin);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    ctx.child_env(&mut cmd);
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let read_all = |mut r: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut s = Vec::new();
            if let Some(o) = r.as_mut() {
                let _ = o.read_to_end(&mut s);
            }
            String::from_utf8_lossy(&s).into_owned()
        })
    };
    let out = read_all(
        child
            .stdout
            .take()
            .map(|o| Box::new(o) as Box<dyn Read + Send>),
    );
    let err = read_all(
        child
            .stderr
            .take()
            .map(|e| Box::new(e) as Box<dyn Read + Send>),
    );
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
    Ok((
        status.success(),
        out.join().unwrap_or_default(),
        err.join().unwrap_or_default(),
    ))
}

/// [`output_of`] without its stderr: (exit success, stdout).
fn stdout_of(ctx: &Ctx, bin: &Path, args: &[&str], limit: Duration) -> Result<(bool, String)> {
    output_of(ctx, bin, args, limit).map(|(ok, out, _)| (ok, out))
}

/// Earwig's capture state on this machine; None where there is no
/// question to ask (not macOS or Linux, no earwig tenant, earwig not
/// installed).
pub fn capture(ctx: &Ctx, m: &Manifest) -> Option<Capture> {
    words(ctx)?;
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

/// The `sudo` the step after an install may run without a question: the
/// real one in a real run; in a test or scratch run only the
/// [`SUDO_ENV`] stand-in, never the real one (a rehearsal must not change
/// `/Library`).
fn auto_sudo(ctx: &Ctx) -> Option<PathBuf> {
    if ctx.isolated || layout::scratch(ctx) {
        return ctx
            .var(SUDO_ENV)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
    }
    Some(PathBuf::from("/usr/bin/sudo"))
}

/// Waits for `cmd` (sudo, at the terminal) while klug ignores Ctrl-C, as
/// system(3) does: a Ctrl-C at sudo's password prompt cancels sudo, and
/// klug carries on. The child gets the default action back.
fn status_keeping_klug(cmd: &mut Command) -> std::io::Result<ExitStatus> {
    use std::os::unix::process::CommandExt;
    // SAFETY: signal(2) is async-signal-safe; it only resets the child's
    // SIGINT and SIGQUIT to their defaults before exec.
    unsafe {
        cmd.pre_exec(|| {
            libc::signal(libc::SIGINT, libc::SIG_DFL);
            libc::signal(libc::SIGQUIT, libc::SIG_DFL);
            Ok(())
        });
    }
    // SAFETY: plain signal(2) calls; the previous handlers are put back.
    let (int, quit) = unsafe {
        (
            libc::signal(libc::SIGINT, libc::SIG_IGN),
            libc::signal(libc::SIGQUIT, libc::SIG_IGN),
        )
    };
    let st = cmd.status();
    // SAFETY: as above.
    unsafe {
        libc::signal(libc::SIGINT, int);
        libc::signal(libc::SIGQUIT, quit);
    }
    st
}

/// Runs exactly `script` as root: `<sudo> /bin/sh <file>` on a private
/// copy in `<root>/tmp` (removed after), in this terminal. Its exit code.
fn run_as_root(ctx: &Ctx, sudo: &Path, script: &str) -> Result<i32> {
    let dir = ctx.klug_home.join("tmp");
    crate::util::private_dir(&dir)?;
    let file = dir.join(format!("earwig-admin-{}.sh", std::process::id()));
    crate::util::write_private(&file, script.as_bytes())?;
    let mut cmd = Command::new(sudo);
    cmd.arg("/bin/sh").arg(&file);
    ctx.child_env(&mut cmd);
    let st = status_keeping_klug(&mut cmd);
    let _ = std::fs::remove_file(&file);
    match st {
        Ok(s) => Ok(s.code().unwrap_or(1)),
        Err(e) => Err(format!("could not run {}: {e}", sudo.display())),
    }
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
    let Some(say) = words(ctx) else {
        writeln!(
            out,
            "klug admin earwig: packet capture is set up on macOS and Linux only; nothing to do on {}",
            ctx.os
        )
        .map_err(w)?;
        return Ok(1);
    };
    let system = t.system_here(&ctx.os);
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
    let present: Vec<&&String> = system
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
            "klug admin earwig --undo: nothing of earwig's is under {}; nothing to undo",
            say.root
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
        for l in say.undo {
            writeln!(out, "  {l}").map_err(w)?;
        }
        writeln!(out, "  `earwig uninstall --shell-only` removes it.").map_err(w)?;
    } else {
        writeln!(
            out,
            "This lets you capture packets without sudo, for programs earwig did not start. As root (sudo, your password once):"
        )
        .map_err(w)?;
        writeln!(out, "  {}", say.admin_gives).map_err(w)?;
        for p in &system {
            writeln!(out, "    {p}").map_err(w)?;
        }
        writeln!(out, "  {}", say.admin_when).map_err(w)?;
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
    out.flush().map_err(w)?;
    let code = match run_as_root(ctx, &sudo(ctx), &script) {
        Ok(c) => c,
        Err(e) => {
            writeln!(out, "klug admin earwig: {e}").map_err(w)?;
            return Ok(1);
        }
    };
    let after = capture(ctx, &m).unwrap_or(Capture::Unknown("no answer".to_string()));
    writeln!(out, "earwig: {}", after.line()).map_err(w)?;
    if code == 0 && matches!(after, Capture::On | Capture::NeedsLogin) {
        let reg = crate::registry::Registry::open(&ctx.klug_home)?;
        reg.set_machine(ADMIN_FAILED_KEY, "")?;
    }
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

/// Registry key: with packet capture left out here (`--no-admin`), the end
/// of a run said once that capture is off.
pub const HINT_KEY: &str = "earwig_capture_hint";
/// Registry key: `no` when this machine leaves packet capture out of the
/// step after an install (`--no-admin`; `--admin` sets `yes`).
pub const AUTO_ADMIN_KEY: &str = "earwig_auto_admin";
/// Registry key: `no` when this machine leaves the shell integration out
/// (`--no-shell`; `--shell` sets `yes`).
pub const AUTO_SHELL_KEY: &str = "earwig_auto_shell";
/// Registry key: when the last automatic packet-capture step did not
/// finish (sudo cancelled or failed); empty once capture is set up.
pub const ADMIN_FAILED_KEY: &str = "earwig_admin_failed";

/// The flags setup, update and install take for the step after an install.
pub const AUTO_FLAGS: [&str; 4] = ["--no-admin", "--admin", "--no-shell", "--shell"];

/// What this run was told about the step after an install.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Auto {
    /// `--admin` (Some(true)) or `--no-admin` (Some(false)).
    pub admin: Option<bool>,
    /// `--shell` or `--no-shell`.
    pub shell: Option<bool>,
    /// Ask for the password even after an automatic try that did not
    /// finish (`klug setup earwig`, `--admin`).
    pub retry: bool,
}

impl Auto {
    /// From the flags given (any of [`AUTO_FLAGS`]) and the products named.
    pub fn from_flags(flags: &[String], named: &[String]) -> Result<Auto> {
        let pick = |on: &str, off: &str| -> Result<Option<bool>> {
            let yes = flags.iter().any(|f| f == on);
            let no = flags.iter().any(|f| f == off);
            match (yes, no) {
                (true, true) => Err(format!("{on} and {off} together: give one")),
                (true, false) => Ok(Some(true)),
                (false, true) => Ok(Some(false)),
                _ => Ok(None),
            }
        };
        let admin = pick("--admin", "--no-admin")?;
        let shell = pick("--shell", "--no-shell")?;
        Ok(Auto {
            admin,
            shell,
            retry: admin == Some(true) || named.iter().any(|n| n == TENANT),
        })
    }
}

/// A registry value that is set and not empty.
fn machine_value(reg: &crate::registry::Registry, key: &str) -> Result<Option<String>> {
    Ok(reg.machine(key)?.filter(|v| !v.is_empty()))
}

/// What `klug admin earwig` and the step after an install say about the
/// administrator step, per OS.
struct Words {
    /// Where its `system` paths live, for "nothing ... under {root}".
    root: &'static str,
    /// The step after an install, capture off.
    off: &'static str,
    /// The step after an install, set up by an older Earwig.
    older: &'static str,
    /// What the script sets up (the line before the paths).
    gives: &'static str,
    /// `klug admin earwig`: what it changes, before the paths.
    admin_gives: &'static str,
    /// `klug admin earwig`: after the paths.
    admin_when: &'static str,
    /// `klug admin earwig --undo`: what it takes back.
    undo: [&'static str; 2],
}

const MACOS_WORDS: Words = Words {
    root: "/Library",
    off: "packet capture, for programs earwig did not start, needs read access to /dev/bpf*, which macOS gives only to root. So, once, as root:",
    older: "packet capture was set up by an older Earwig; its boot job is brought up to date, as root:",
    gives: "an access_bpf group with you in it, and a job that lets that group read /dev/bpf* at every boot:",
    admin_gives: "an access_bpf group (Wireshark's, if it is there) with you in it, read access to /dev/bpf* for that group at every boot:",
    admin_when: "It takes effect after you log out and back in. `./klug admin earwig --undo` takes it back.",
    undo: [
        "the launchd job and boot script under /Library, your access_bpf membership, and the access_bpf group if earwig made it",
        "(Wireshark's ChmodBPF, if installed, keeps the group and /dev/bpf*). The shell integration block is not touched:",
    ],
};

const LINUX_WORDS: Words = Words {
    root: "/usr/local/lib/earwig",
    off: "packet capture, for programs earwig did not start, needs a raw socket, which Linux gives only to root or to a program with the cap_net_raw capability. So, once, as root:",
    older: "packet capture was set up by an older Earwig; its capture helper is brought up to date, as root:",
    gives: "a copy of earwig that may open raw sockets (cap_net_raw, nothing else), runnable by your group only; updates keep it:",
    admin_gives: "a root-owned copy of earwig with the raw-socket capability (cap_net_raw, nothing else) that only your group may run; earwig starts it to read packets:",
    admin_when: "It takes effect at once (attach again); updates keep it. `./klug admin earwig --undo` takes it back.",
    undo: [
        "the capture helper and its version stamp under /usr/local/lib/earwig, and that folder",
        "(nothing else of the system changes: no group, no trust store). The shell integration block is not touched:",
    ],
};

/// This OS's words; None where Earwig has no administrator step.
fn words(ctx: &Ctx) -> Option<&'static Words> {
    match ctx.os.as_str() {
        "macos" => Some(&MACOS_WORDS),
        "linux" => Some(&LINUX_WORDS),
        _ => None,
    }
}

/// What the ending lists when capture is left to do.
const CAPTURE_NEED: &str =
    "earwig packet capture: `./klug admin earwig` at a terminal (your password, once)";

/// The installed earwig when [`after_install`] has something to look at:
/// macOS or Linux, Earwig among `tenants`, and installed.
fn after_install_bin(ctx: &Ctx, m: &Manifest, tenants: &[String]) -> Option<PathBuf> {
    if words(ctx).is_none() || !tenants.iter().any(|s| s == TENANT) {
        return None;
    }
    earwig_bin(ctx, m)
}

/// Whether [`after_install`] may have something to do or say (for a phase
/// header): not when both steps are left out here, nothing was said about
/// them this run, and the one line about capture was said before.
pub fn after_install_applies(
    ctx: &Ctx,
    m: &Manifest,
    reg: &crate::registry::Registry,
    tenants: &[String],
    auto: &Auto,
) -> Result<bool> {
    if after_install_bin(ctx, m, tenants).is_none() {
        return Ok(false);
    }
    let left_out = |key| Ok::<_, String>(machine_value(reg, key)?.as_deref() == Some("no"));
    let quiet = auto.admin.is_none()
        && auto.shell.is_none()
        && left_out(AUTO_SHELL_KEY)?
        && left_out(AUTO_ADMIN_KEY)?
        && machine_value(reg, HINT_KEY)?.is_some();
    Ok(!quiet)
}

/// After setup, update or install with Earwig among `tenants` and
/// installed (macOS or Linux): the shell integration, then packet capture, each by
/// default and each only when it is not set up yet (see the module's
/// documentation). Never fails the run: what could not be done is one line
/// with the command that does it.
pub fn after_install(
    ctx: &Ctx,
    out: &mut dyn Write,
    m: &Manifest,
    reg: &crate::registry::Registry,
    tenants: &[String],
    auto: &Auto,
) -> Result<()> {
    let Some(bin) = after_install_bin(ctx, m, tenants) else {
        return Ok(());
    };
    for (key, said) in [(AUTO_SHELL_KEY, auto.shell), (AUTO_ADMIN_KEY, auto.admin)] {
        if let Some(on) = said {
            reg.set_machine(key, if on { "yes" } else { "no" })?;
        }
    }
    let shell_on = machine_value(reg, AUTO_SHELL_KEY)?.as_deref() != Some("no");
    let admin_on = machine_value(reg, AUTO_ADMIN_KEY)?.as_deref() != Some("no");
    shell_step(ctx, out, &bin, shell_on, auto.shell == Some(false))?;
    admin_step(ctx, out, m, reg, &bin, admin_on, auto)
}

/// `earwig install --shell-only`, unless its status says the block and its
/// code file are there and current.
fn shell_step(
    ctx: &Ctx,
    out: &mut dyn Write,
    bin: &Path,
    on: bool,
    left_out_now: bool,
) -> Result<()> {
    let shown = tilde(bin, &ctx.home);
    if !on {
        if left_out_now {
            writeln!(
                out,
                "  earwig: shell integration left out on this machine (--no-shell; `--shell` puts it back); `{shown} uninstall --shell-only` removes a block already there"
            )
            .map_err(w)?;
        }
        return Ok(());
    }
    let current = match stdout_of(
        ctx,
        bin,
        &["install", "--shell-only", "--status", "--json"],
        ASK_LIMIT,
    ) {
        Ok((_, text)) => serde_json::from_str::<serde_json::Value>(text.trim())
            .ok()
            .and_then(|v| v["installed"].as_bool())
            .unwrap_or(false),
        Err(_) => false,
    };
    if current {
        writeln!(out, "  earwig: shell integration: already set up").map_err(w)?;
        return Ok(());
    }
    match output_of(ctx, bin, &["install", "--shell-only"], ASK_LIMIT) {
        Ok((true, text, _)) => {
            for l in text.lines().filter(|l| !l.trim().is_empty()) {
                writeln!(out, "  {l}").map_err(w)?;
            }
        }
        res => {
            let why = match res {
                Ok((_, _, err)) => err
                    .lines()
                    .map(str::trim)
                    .find(|l| !l.is_empty())
                    .unwrap_or("it failed")
                    .to_string(),
                Err(e) => e,
            };
            writeln!(
                out,
                "  earwig: shell integration not installed ({why}); Earwig itself is installed. `{shown} install --shell-only` tries again"
            )
            .map_err(w)?;
        }
    }
    Ok(())
}

/// Packet capture: the statement, then the script through sudo, when the
/// status says it is not set up and nothing above says to leave it.
fn admin_step(
    ctx: &Ctx,
    out: &mut dyn Write,
    m: &Manifest,
    reg: &crate::registry::Registry,
    bin: &Path,
    on: bool,
    auto: &Auto,
) -> Result<()> {
    let say = |out: &mut dyn Write, s: &str| writeln!(out, "  earwig: {s}").map_err(w);
    let need = || ctx.run.borrow_mut().need(CAPTURE_NEED);
    let Some(words) = words(ctx) else {
        return Ok(());
    };
    let before = capture(ctx, m).unwrap_or(Capture::Unknown("no answer".to_string()));
    let opening = match &before {
        Capture::On => {
            reg.set_machine(ADMIN_FAILED_KEY, "")?;
            return say(out, "packet capture: already set up");
        }
        Capture::NeedsLogin => {
            reg.set_machine(ADMIN_FAILED_KEY, "")?;
            return say(
                out,
                "packet capture is set up; log out and back in for it to apply",
            );
        }
        Capture::Unknown(why) => {
            return say(
                out,
                &format!("packet capture: cannot tell ({why}); `./klug admin earwig` says more"),
            );
        }
        Capture::Off => words.off.to_string(),
        Capture::Older => words.older.to_string(),
        Capture::Partial(s) => {
            format!("packet capture is partly set up ({s}); the rest is done, as root:")
        }
    };
    if !on {
        if auto.admin == Some(false) || machine_value(reg, HINT_KEY)?.is_none() {
            say(
                out,
                "packet capture is off (reduced mode; left out on this machine, --no-admin): `./klug admin earwig` sets it up",
            )?;
            reg.set_machine(HINT_KEY, &crate::util::now_secs().to_string())?;
        }
        return Ok(());
    }
    if !ctx.answers.terminal() {
        need();
        return say(
            out,
            "packet capture not set up: sudo needs your password at a terminal, and this run has none. Earwig works in reduced mode until `./klug admin earwig` (at a terminal) sets it up",
        );
    }
    let Some(sudo) = auto_sudo(ctx) else {
        need();
        return say(
            out,
            "packet capture not set up: a scratch or test run never runs the real sudo. `./klug admin earwig` sets it up",
        );
    };
    if !auto.retry && machine_value(reg, ADMIN_FAILED_KEY)?.is_some() {
        need();
        return say(
            out,
            "packet capture is off (reduced mode): the last try did not finish. `./klug admin earwig` sets it up (or `./klug setup earwig` asks again)",
        );
    }
    let script = match stdout_of(ctx, bin, &["install", "--dry-run"], ASK_LIMIT) {
        Ok((true, s)) if s.starts_with("#!/bin/sh") => s,
        _ => {
            need();
            return say(
                out,
                &format!(
                    "packet capture not set up: `{} install --dry-run` gave no script; `./klug admin earwig` says more",
                    tilde(bin, &ctx.home)
                ),
            );
        }
    };
    say(out, &opening)?;
    writeln!(out, "    {}", words.gives).map_err(w)?;
    if let Ok(t) = m.get(TENANT) {
        for p in t.system_here(&ctx.os) {
            writeln!(out, "      {p}").map_err(w)?;
        }
    }
    say(
        out,
        "sudo asks your password for this now (Ctrl-C skips it: Earwig then works in reduced mode). `./klug admin earwig --dry-run` shows the script; `--no-admin` leaves this step out.",
    )?;
    out.flush().map_err(w)?;
    let code = run_as_root(ctx, &sudo, &script);
    let after = capture(ctx, m).unwrap_or(Capture::Unknown("no answer".to_string()));
    match (&code, &after) {
        (Ok(0), Capture::On) => {
            reg.set_machine(ADMIN_FAILED_KEY, "")?;
            say(out, "packet capture is on")
        }
        (Ok(0), Capture::NeedsLogin) => {
            reg.set_machine(ADMIN_FAILED_KEY, "")?;
            say(
                out,
                "packet capture is set up; log out and back in for it to apply",
            )
        }
        _ => {
            reg.set_machine(ADMIN_FAILED_KEY, &crate::util::now_secs().to_string())?;
            need();
            let why = match code {
                Ok(0) => format!("the script ran, but {}", after.what()),
                Ok(c) => format!("sudo was cancelled or failed: exit {c}"),
                Err(e) => e,
            };
            say(
                out,
                &format!(
                    "packet capture not set up ({why}); Earwig is installed and works in reduced mode. `./klug admin earwig` sets it up later"
                ),
            )
        }
    }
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
        // Linux: an older capture helper is "older"; one that is current, "on".
        let linux = |installed: bool, current: bool| {
            serde_json::json!({"install": {"state": "ready", "facts": {
                "os": "linux", "helper_installed": installed, "helper_current": current,
            }}})
            .to_string()
        };
        assert_eq!(parse_status(&linux(true, false)), Capture::Older);
        assert_eq!(parse_status(&linux(true, true)), Capture::On);
        // Capable by itself (root), no helper: on, not older.
        assert_eq!(parse_status(&linux(false, false)), Capture::On);
    }
}
