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
//!    rewritten. When the run installed Earwig, right after its install
//!    ([`after_earwig_install`]): Earwig's installer, under klug (`KLUG=1`),
//!    says nothing of a block from an older earwig, since this step
//!    refreshes it before anything checks. What it could not do (or a stale
//!    block left out with `--no-shell`) is a `needs you` line of the ending;
//! 2. packet capture, only when the status says it is off, partly set up
//!    or set up by an older Earwig: a short statement of what changes, then
//!    the script through `sudo -n` with the password sudo took at the start
//!    of the run (below). Skipped, with one line saying how to do it later,
//!    away from a terminal (CI, the rehearsals), in a scratch or test run
//!    without the `KLUG_SUDO` stand-in, on `update` after an automatic try
//!    that did not finish (`setup earwig` asks again), and when the start
//!    asked nothing or was refused. It never asks a password itself, so a
//!    run is unattended after its start. A cancelled or failed sudo never
//!    fails the run: Earwig stays installed, in reduced mode.
//!
//! **At the start** ([`AtStart`], the owner's wish of 2026-12-21: "can
//! it be asked at the start ... so its out of the way"): setup, update and
//! install work out, before anything is built, whether step 2 will need an
//! administrator (Earwig selected, its step not left out or refused
//! before, and capture off, partial or older by the installed earwig's
//! status; or Earwig not installed yet), and only at a terminal
//! ([`AtStart`]). When the run asks the login keychain (macOS) or keyring
//! (Linux) password anyway, that is the one prompt: once accepted there it
//! is offered to `sudo -S -v` once, on a pipe; sudo's own prompt (`sudo
//! -v`, which klug never sees) only when sudo's password differs or no
//! login password was asked. sudo keeps its own timestamp, which a thread
//! in klug ([`Keepalive`]) renews with `sudo -n -v` every minute, and
//! `sudo -k` drops when the run ends. Earwig's script must come from the
//! built earwig (on Linux the helper is a copy of it), so Earwig is
//! installed first and the step runs right after it ([`earwig_first`],
//! [`admin_early`]; at once when Earwig is current): temporary admin rights
//! (about 10 minutes on a work Mac) end, and sudo checks them at every
//! call. Without them at the start (macOS: not in the admin group) nothing
//! is asked, the rest installs, and the ending names `./klug admin earwig`;
//! rights that end before the step are named the same way. Neither counts
//! as a refusal. The step's only change verify sees is its `system` paths
//! appearing, which verify expects. A capture that turns out older only
//! once the new earwig is built is not asked for mid-run: the next update's
//! start asks.
//!
//! `--no-shell` / `--no-admin` on setup, update or install leave either
//! out on this machine (remembered in the registry; `--shell` / `--admin`
//! put it back).

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::{Arc, Condvar, Mutex};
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
/// `quiet`: `sudo -n`, which never asks a password (it fails instead).
fn run_as_root(ctx: &Ctx, sudo: &Path, script: &str, quiet: bool) -> Result<i32> {
    let dir = ctx.klug_home.join("tmp");
    crate::util::private_dir(&dir)?;
    let file = dir.join(format!("earwig-admin-{}.sh", std::process::id()));
    crate::util::write_private(&file, script.as_bytes())?;
    let mut cmd = Command::new(sudo);
    if quiet {
        cmd.arg("-n");
    }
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
    if ctx.probe.admin_rights() == Some(false) {
        writeln!(
            out,
            "klug admin earwig: this account has no administrator rights right now (not in the admin group), so sudo would refuse; once it has them, run this again (it takes a few seconds)"
        )
        .map_err(w)?;
        return Ok(1);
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
    let code = match run_as_root(ctx, &sudo(ctx), &script, false) {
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
    /// What the start of this run settled ([`AtStart`]).
    pub start: Start,
    /// The shell integration step ran right after Earwig's install in this
    /// run ([`after_earwig_install`]); the last phase says no more of it.
    pub shell_done: bool,
}

/// What the start of a run settled about the administrator password.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Start {
    /// Not asked: not needed as far as the start could tell, or nobody
    /// (or no sudo) to ask. The step after the install asks nothing.
    #[default]
    NotAsked,
    /// sudo took the password; its timestamp is kept fresh for the run.
    Ready,
    /// Asked, and sudo was cancelled, refused it, or could not run: why.
    Declined(String),
    /// Not asked: this account has no administrator rights right now
    /// (macOS: not in the admin group, as with temporary admin rights that
    /// ended). Not a refusal: the next run looks again.
    NoRights,
    /// The step ran right after Earwig's install, or at the start when
    /// Earwig was current ([`admin_early`]); the last phase says no more.
    Done,
}

/// What the ending lists when the account has no administrator rights.
const NO_RIGHTS_NEED: &str = "earwig packet capture: needs administrator rights, which this account does not have right now; once it has them, `./klug admin earwig` (a few seconds)";

/// The step's line when the rights went between the start and the step.
const RIGHTS_ENDED: &str = "packet capture not set up: administrator rights ended before Earwig was built; get them again, then `./klug admin earwig` (a few seconds)";

/// Whether sudo still lets this run in without a password.
enum Still {
    Yes,
    /// The timestamp ran out: sudo would ask a password.
    Lapsed,
    /// This account may not use sudo any more (temporary admin rights
    /// ended): sudo checks its rules at every call, whatever the
    /// timestamp.
    NoRights,
}

/// `sudo -n -v`, which never asks: its answer, and when it fails, why
/// (sudo's words, or the account's groups as [`crate::probe::Probe::admin_rights`]
/// reads them).
fn still(ctx: &Ctx, sudo: &Path) -> Still {
    let (ok, err) = match output_of(ctx, sudo, &["-n", "-v"], QUIET_LIMIT) {
        Ok((ok, _, err)) => (ok, err),
        Err(_) => (false, String::new()),
    };
    if ok {
        return Still::Yes;
    }
    let refused = ["may not run sudo", "not in the sudoers", "is not allowed"]
        .iter()
        .any(|s| err.contains(s));
    if refused || ctx.probe.admin_rights() == Some(false) {
        Still::NoRights
    } else {
        Still::Lapsed
    }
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
            start: Start::NotAsked,
            shell_done: false,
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
    // Both done right after Earwig's install: nothing left to say.
    if auto.shell_done && auto.start == Start::Done {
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
    if !auto.shell_done {
        shell_step(ctx, out, &bin, shell_on, auto.shell == Some(false))?;
    }
    admin_step(ctx, out, m, reg, &bin, admin_on, auto)
}

/// Right after Earwig's own install in this run (the `after_ok` of
/// [`crate::install::execute`]): [`admin_early`], then the shell
/// integration at once, not in the last phase. Earwig's installer, under
/// klug, says nothing of a block from an older earwig and leaves it to this
/// step, so it is refreshed (or what stops it said, and named in the
/// ending) before anything else runs or checks, even when a later product
/// fails and the last phase never comes.
pub fn after_earwig_install(
    ctx: &Ctx,
    out: &mut dyn Write,
    m: &Manifest,
    reg: &crate::registry::Registry,
    tenants: &[String],
    auto: &mut Auto,
) -> Result<()> {
    admin_early(ctx, out, m, reg, tenants, auto)?;
    let Some(bin) = after_install_bin(ctx, m, tenants) else {
        return Ok(());
    };
    if let Some(on) = auto.shell {
        reg.set_machine(AUTO_SHELL_KEY, if on { "yes" } else { "no" })?;
    }
    let on = machine_value(reg, AUTO_SHELL_KEY)?.as_deref() != Some("no");
    shell_step(ctx, out, &bin, on, auto.shell == Some(false))?;
    auto.shell_done = true;
    Ok(())
}

/// `earwig install --shell-only --status --json`: (every block there and
/// current, some block there but not this earwig's).
fn shell_status(ctx: &Ctx, bin: &Path) -> (bool, bool) {
    let v = match stdout_of(
        ctx,
        bin,
        &["install", "--shell-only", "--status", "--json"],
        ASK_LIMIT,
    ) {
        Ok((_, text)) => serde_json::from_str::<serde_json::Value>(text.trim()).ok(),
        Err(_) => None,
    };
    let Some(v) = v else {
        return (false, false);
    };
    let current = v["installed"].as_bool().unwrap_or(false);
    let stale = v["shell"].as_array().is_some_and(|a| {
        a.iter().any(|s| {
            s["installed"].as_bool() == Some(true) && s["current"].as_bool() == Some(false)
        })
    });
    (current, stale)
}

/// `earwig install --shell-only`, unless its status says the block and its
/// code file are there and current. What it could not do is also a `needs
/// you` line of the ending: the step may run mid-run, right after Earwig's
/// install.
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
        // Left out, yet a block is there and not this earwig's: klug does
        // not touch it, so it is the owner's to refresh or remove.
        if shell_status(ctx, bin).1 {
            writeln!(
                out,
                "  earwig: the shell integration block is another earwig's, or an older one's, and left out on this machine (--no-shell): `{shown} install --shell-only` refreshes it, `{shown} uninstall --shell-only` removes it"
            )
            .map_err(w)?;
            ctx.run.borrow_mut().need(&format!(
                "earwig shell integration: an older block, left out here (--no-shell): `{shown} install --shell-only` refreshes it, `{shown} uninstall --shell-only` removes it"
            ));
        }
        return Ok(());
    }
    let (current, _) = shell_status(ctx, bin);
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
            ctx.run.borrow_mut().need(&format!(
                "earwig shell integration: not installed ({why}); `{shown} install --shell-only` tries again"
            ));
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
    // Done right after Earwig's install (or at the start): said there.
    if auto.start == Start::Done {
        return Ok(());
    }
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
    if let Start::Declined(why) = &auto.start {
        need();
        return say(
            out,
            &format!(
                "packet capture not set up ({why}); Earwig is installed and works in reduced mode. `./klug admin earwig` sets it up later"
            ),
        );
    }
    // No administrator rights at the start: not a refusal (the next run
    // looks again).
    if auto.start == Start::NoRights {
        ctx.run.borrow_mut().need(NO_RIGHTS_NEED);
        return say(
            out,
            "packet capture not set up: this account has no administrator rights right now; once it has them, `./klug admin earwig` does this one step in a few seconds",
        );
    }
    if !auto.retry && machine_value(reg, ADMIN_FAILED_KEY)?.is_some() {
        need();
        return say(
            out,
            "packet capture is off (reduced mode): the last try did not finish. `./klug admin earwig` sets it up (or `./klug setup earwig` asks again)",
        );
    }
    // Never a password here: only what sudo took at the start.
    if auto.start != Start::Ready {
        need();
        return say(
            out,
            &format!(
                "packet capture not set up: {}, found only once this run's earwig was built, so its start asked no password. The next `./klug update` asks at its start (or `./klug admin earwig` now)",
                before.what()
            ),
        );
    }
    match still(ctx, &sudo) {
        Still::Yes => {}
        Still::NoRights => {
            ctx.run.borrow_mut().need(NO_RIGHTS_NEED);
            return say(out, RIGHTS_ENDED);
        }
        Still::Lapsed => {
            need();
            return say(
                out,
                "packet capture not set up: the administrator password from the start of this run has run out (sudo's own timeout); Earwig works in reduced mode. The next `./klug update` asks at its start (or `./klug admin earwig` now)",
            );
        }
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
        "with the administrator password sudo took at the start of this run. `./klug admin earwig --dry-run` shows the script; `--no-admin` leaves this step out.",
    )?;
    out.flush().map_err(w)?;
    let code = run_as_root(ctx, &sudo, &script, true);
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
        // Rights taken away while the script ran: not a refusal either.
        (Ok(c), _) if *c != 0 && ctx.probe.admin_rights() == Some(false) => {
            ctx.run.borrow_mut().need(NO_RIGHTS_NEED);
            say(out, RIGHTS_ENDED)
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

// ------------------------------------------------------------ at the start

/// The one line before sudo's prompt at the start of a run.
pub const START_LINE: &str = "earwig: packet capture needs an administrator once; sudo asks your password now, so the rest of the run needs nothing from you (Ctrl-C skips it: Earwig then works in reduced mode)";

/// sudo's prompt (`sudo -v -p`; no `%`, which sudo would expand).
pub const SUDO_PROMPT: &str = "Password for sudo (Earwig's packet capture): ";

/// How often [`Keepalive`] renews sudo's timestamp: well inside sudo's
/// default timeouts (5 minutes on macOS, 15 on most Linux systems).
pub const REFRESH: Duration = Duration::from_secs(60);

/// How long a `sudo -n` that cannot ask anything gets before it is killed.
const QUIET_LIMIT: Duration = Duration::from_secs(10);

/// Whether Earwig's capture, as the installed earwig says it (None: no
/// earwig installed yet), will need the administrator step. With no earwig
/// to ask, its paths under /Library or /usr/local/lib all there mean an
/// earlier install set it up: nothing asked (the step after the build says
/// it when they turn out older, and the next update's start asks).
pub fn capture_needs_admin(now: Option<&Capture>, system_present: bool) -> bool {
    match now {
        Some(Capture::Off | Capture::Older | Capture::Partial(_)) => true,
        Some(Capture::On | Capture::NeedsLogin | Capture::Unknown(_)) => false,
        None => !system_present,
    }
}

/// Whether this run's start asks the administrator password: macOS or
/// Linux, Earwig among `tenants` and installed or about to be
/// (`will_install`), its step not left out here (`--no-admin`) nor refused
/// on an earlier run (unless `setup earwig` or `--admin` asks again), a
/// person at the terminal, a sudo klug may run, and capture needing it
/// ([`capture_needs_admin`]). Asks earwig its status (bounded); no sudo.
pub fn wanted_at_start(
    ctx: &Ctx,
    m: &Manifest,
    reg: &crate::registry::Registry,
    tenants: &[String],
    will_install: &[String],
    auto: &Auto,
) -> Result<bool> {
    if words(ctx).is_none() || !tenants.iter().any(|t| t == TENANT) {
        return Ok(false);
    }
    let on = match auto.admin {
        Some(on) => on,
        None => machine_value(reg, AUTO_ADMIN_KEY)?.as_deref() != Some("no"),
    };
    if !on
        || (!auto.retry && machine_value(reg, ADMIN_FAILED_KEY)?.is_some())
        || !ctx.answers.terminal()
        || auto_sudo(ctx).is_none()
    {
        return Ok(false);
    }
    let installed = earwig_bin(ctx, m).is_some();
    if !installed && !will_install.iter().any(|t| t == TENANT) {
        return Ok(false);
    }
    let now = if installed { capture(ctx, m) } else { None };
    let system = m.get(TENANT)?.system_here(&ctx.os);
    let present = !system.is_empty()
        && system
            .iter()
            .all(|p| Path::new(p).symlink_metadata().is_ok());
    Ok(capture_needs_admin(now.as_ref(), present))
}

/// The line before the login password's prompt when that password is
/// offered to sudo too.
pub const SHARED_LINE: &str = "earwig: packet capture needs an administrator once; the login password asked next is offered to sudo for it too, so the rest of the run needs nothing from you";

/// macOS: the login keychain's prompt when its password is offered to sudo.
pub const SHARED_KEYCHAIN_PROMPT: &str = "Login password (usually your Mac login password; for the login keychain, and as administrator for Earwig's packet capture): ";

/// Linux: the login keyring's prompt when its password is offered to sudo.
pub const SHARED_KEYRING_PROMPT: &str =
    "login password (for the login keyring, and as administrator for Earwig's packet capture): ";

/// Earwig's administrator password at the start of setup, update and
/// install, before anything is built. [`AtStart::decide`] works out
/// whether the run needs it ([`wanted_at_start`]); [`AtStart::ask`] asks
/// it, with the login password the run asked anyway when there is one
/// (the owner, 2026-12-21: "most times the password is same"):
///
/// - a login password the keychain (macOS) or keyring (Linux) accepted is
///   offered to `sudo -S -v` once, on a pipe (never argv, environment,
///   file or log; wiped after). Taken: no second prompt.
/// - refused (another password for sudo, not an administrator, sudo wants
///   a terminal, ...): one line, then sudo's own prompt, as below. The
///   refusal alone is never a decline.
/// - no login password this run: one line, then `sudo -v` asks in the
///   terminal (klug never sees that one; Ctrl-C reaches sudo, not klug).
///
/// Taken: [`Start::Ready`] and a [`Keepalive`], held here for the run.
/// sudo's own prompt cancelled, refused or failed: [`Start::Declined`],
/// remembered like a cancelled try (update does not ask again; `setup
/// earwig` does), and the run goes on.
#[derive(Default)]
pub struct AtStart {
    /// The sudo to ask, while the password is still to be asked.
    pending: Option<PathBuf>,
    start: Start,
    keep: Option<Keepalive>,
}

impl AtStart {
    /// Whether this run will need Earwig's administrator password
    /// ([`wanted_at_start`]). Asks nothing. When it will, but this account
    /// has no administrator rights right now (macOS: not in the admin
    /// group, as when temporary admin rights ended), one line says so and
    /// nothing is asked or offered to sudo: [`Start::NoRights`], which is
    /// no refusal (the next run looks again).
    pub fn decide(
        ctx: &Ctx,
        out: &mut dyn Write,
        m: &Manifest,
        reg: &crate::registry::Registry,
        tenants: &[String],
        will_install: &[String],
        auto: &Auto,
    ) -> Result<AtStart> {
        if !wanted_at_start(ctx, m, reg, tenants, will_install, auto)? {
            return Ok(AtStart::default());
        }
        if ctx.probe.admin_rights() == Some(false) {
            writeln!(
                out,
                "  earwig: packet capture needs administrator rights, which this account does not have right now; the run installs everything else, and once you have them `./klug admin earwig` does that one step in a few seconds"
            )
            .map_err(w)?;
            return Ok(AtStart {
                start: Start::NoRights,
                ..AtStart::default()
            });
        }
        Ok(AtStart {
            pending: auto_sudo(ctx),
            ..AtStart::default()
        })
    }

    /// Whether the password is still to be asked.
    pub fn wants(&self) -> bool {
        self.pending.is_some()
    }

    /// What the start settled, for the step after the install.
    pub fn start(&self) -> Start {
        self.start.clone()
    }

    /// Whether a [`Keepalive`] is held (sudo took a password).
    pub fn holds(&self) -> bool {
        self.keep.is_some()
    }

    /// [`SHARED_LINE`], before a login password prompt that will be offered
    /// to sudo; nothing when the password is not wanted.
    pub fn announce(&self, out: &mut dyn Write) -> Result<()> {
        if self.wants() {
            writeln!(out, "  {SHARED_LINE}").map_err(w)?;
        }
        Ok(())
    }

    /// Asks it, once: `login` is a password the keychain or keyring
    /// accepted this run, offered to sudo first; `announced`: the line
    /// before the login prompt said so. Nothing when not wanted or asked
    /// already.
    pub fn ask(
        &mut self,
        ctx: &Ctx,
        out: &mut dyn Write,
        reg: &crate::registry::Registry,
        login: Option<&str>,
        announced: bool,
    ) -> Result<()> {
        let Some(sudo) = self.pending.take() else {
            return Ok(());
        };
        match login {
            Some(pw) if sudo_takes(ctx, &sudo, pw) => {
                writeln!(
                    out,
                    "  earwig: sudo took the same password; packet capture is set up once Earwig is built, with no further question"
                )
                .map_err(w)?;
                self.start = Start::Ready;
                self.keep = Some(Keepalive::start(sudo, ctx.child_vars(), REFRESH));
                return Ok(());
            }
            Some(_) => writeln!(
                out,
                "  earwig: the login password is not your sudo password here; sudo asks its own (Ctrl-C skips it: Earwig then works in reduced mode)"
            )
            .map_err(w)?,
            None if announced => writeln!(
                out,
                "  earwig: sudo asks its own password (Ctrl-C skips it: Earwig then works in reduced mode)"
            )
            .map_err(w)?,
            None => writeln!(out, "  {START_LINE}").map_err(w)?,
        }
        out.flush().map_err(w)?;
        let mut cmd = Command::new(&sudo);
        cmd.args(["-v", "-p", SUDO_PROMPT]);
        ctx.child_env(&mut cmd);
        let why = match status_keeping_klug(&mut cmd) {
            Ok(s) if s.success() => {
                writeln!(
                    out,
                    "  earwig: password taken; packet capture is set up once Earwig is built, with no further question"
                )
                .map_err(w)?;
                self.start = Start::Ready;
                self.keep = Some(Keepalive::start(sudo, ctx.child_vars(), REFRESH));
                return Ok(());
            }
            Ok(s) => match s.code() {
                Some(c) => format!("sudo was cancelled or did not take the password: exit {c}"),
                None => "sudo was cancelled".to_string(),
            },
            Err(e) => format!("could not run {}: {e}", sudo.display()),
        };
        writeln!(
            out,
            "  earwig: no administrator password ({why}); everything else goes on as usual, Earwig in reduced mode, and the ending says how to set up packet capture later"
        )
        .map_err(w)?;
        reg.set_machine(ADMIN_FAILED_KEY, &crate::util::now_secs().to_string())?;
        self.start = Start::Declined(why);
        Ok(())
    }
}

/// When sudo took the password at the start and Earwig is in `plan`,
/// Earwig goes first and its administrator step runs right after it
/// ([`admin_early`], from the install loop), so the step comes minutes
/// after the password, not after every other build: temporary admin rights
/// (about 10 minutes on a work Mac) end, and sudo checks them at every
/// call, whatever its timestamp. Moved only when nothing else in the plan
/// requires Earwig and Earwig requires nothing in it; any other run's order
/// is unchanged. Whether Earwig is in the plan (its step then runs after
/// Earwig's install, wherever that is).
pub fn earwig_first(
    out: &mut dyn Write,
    m: &Manifest,
    plan: &mut crate::plan::Plan,
    auto: &Auto,
) -> Result<bool> {
    let Some(i) = plan.steps.iter().position(|s| s.tenant == TENANT) else {
        return Ok(false);
    };
    if auto.start != Start::Ready || i == 0 {
        return Ok(true);
    }
    let names: Vec<&str> = plan.steps.iter().map(|s| s.tenant.as_str()).collect();
    let tied = m
        .get(TENANT)
        .is_ok_and(|t| t.requires.keys().any(|d| names.contains(&d.as_str())))
        || names
            .iter()
            .filter_map(|n| m.get(n).ok())
            .any(|t| t.requires.contains_key(TENANT));
    if !tied {
        let s = plan.steps.remove(i);
        plan.steps.insert(0, s);
        writeln!(
            out,
            "  earwig goes first: its packet capture is set up right after it, while the administrator rights are fresh"
        )
        .map_err(w)?;
    }
    Ok(true)
}

/// Earwig's administrator step as soon as the installed earwig is the one
/// this run wants: right after its install ([`earwig_first`]), or before
/// any build when Earwig is current. Only when sudo took the password at
/// the start; afterwards [`Start::Done`], so the last phase does only the
/// shell integration. `tenants` as for [`after_install`].
pub fn admin_early(
    ctx: &Ctx,
    out: &mut dyn Write,
    m: &Manifest,
    reg: &crate::registry::Registry,
    tenants: &[String],
    auto: &mut Auto,
) -> Result<()> {
    if auto.start != Start::Ready {
        return Ok(());
    }
    let Some(bin) = after_install_bin(ctx, m, tenants) else {
        return Ok(());
    };
    if let Some(on) = auto.admin {
        reg.set_machine(AUTO_ADMIN_KEY, if on { "yes" } else { "no" })?;
    }
    let on = machine_value(reg, AUTO_ADMIN_KEY)?.as_deref() != Some("no");
    admin_step(ctx, out, m, reg, &bin, on, auto)?;
    auto.start = Start::Done;
    Ok(())
}

/// Offers `pw` to `<sudo> -S -v -p ''` once, on a pipe closed after one
/// line, so a password sudo refuses costs one failed attempt (it then
/// reads the end of input and gives up). Nothing on argv or in the
/// environment; the buffer is wiped; sudo's messages are not shown (the
/// caller says what happened). Killed after [`QUIET_LIMIT`]. Whether sudo
/// took it.
fn sudo_takes(ctx: &Ctx, sudo: &Path, pw: &str) -> bool {
    let mut cmd = Command::new(sudo);
    cmd.args(["-S", "-v", "-p", ""])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    ctx.child_env(&mut cmd);
    let Ok(mut child) = cmd.spawn() else {
        return false;
    };
    if let Some(mut stdin) = child.stdin.take() {
        let mut line = zeroize::Zeroizing::new(Vec::with_capacity(pw.len() + 1));
        line.extend_from_slice(pw.as_bytes());
        line.push(b'\n');
        // A sudo that needs no password (a fresh timestamp) may not read:
        // a broken pipe is no failure of ours.
        let _ = stdin.write_all(&line);
        drop(stdin);
    }
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(st)) => return st.success(),
            Ok(None) if start.elapsed() < QUIET_LIMIT => {
                std::thread::sleep(Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

/// `<sudo> <args>` that can ask nothing (stdin, stdout and stderr closed),
/// killed after [`QUIET_LIMIT`]: whether it succeeded.
fn quiet_sudo(sudo: &Path, env: &[(String, String)], args: &[&str]) -> bool {
    let mut cmd = Command::new(sudo);
    cmd.args(args)
        .envs(env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let Ok(mut child) = cmd.spawn() else {
        return false;
    };
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(st)) => return st.success(),
            Ok(None) if start.elapsed() < QUIET_LIMIT => {
                std::thread::sleep(Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

/// Keeps sudo's timestamp from the start of a run fresh while it builds:
/// a thread in klug (no process of its own) runs `sudo -n -v` every
/// `every`, which never asks a password. Dropping it (the run returned,
/// failed or panicked) stops the thread, waits for it, and runs `sudo -k`,
/// so root is not left a sudo away after the run. When klug is killed
/// (Ctrl-C during a build) the thread ends with it: nothing is left
/// running, and the timestamp ends by sudo's own timeout.
pub struct Keepalive {
    sudo: PathBuf,
    env: Vec<(String, String)>,
    stop: Arc<(Mutex<bool>, Condvar)>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Keepalive {
    /// Starts renewing with `sudo` (and `env` over klug's environment).
    pub fn start(sudo: PathBuf, env: Vec<(String, String)>, every: Duration) -> Keepalive {
        let stop = Arc::new((Mutex::new(false), Condvar::new()));
        let thread = {
            let (sudo, env, stop) = (sudo.clone(), env.clone(), Arc::clone(&stop));
            std::thread::Builder::new()
                .name("klug-sudo-keepalive".to_string())
                .spawn(move || {
                    let (lock, cv) = &*stop;
                    loop {
                        {
                            let g = lock.lock().unwrap_or_else(|e| e.into_inner());
                            let (g, _) = cv
                                .wait_timeout_while(g, every, |stopped| !*stopped)
                                .unwrap_or_else(|e| e.into_inner());
                            if *g {
                                return;
                            }
                        }
                        let _ = quiet_sudo(&sudo, &env, &["-n", "-v"]);
                    }
                })
                .ok()
        };
        Keepalive {
            sudo,
            env,
            stop,
            thread,
        }
    }
}

impl Drop for Keepalive {
    fn drop(&mut self) {
        let (lock, cv) = &*self.stop;
        *lock.lock().unwrap_or_else(|e| e.into_inner()) = true;
        cv.notify_all();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        let _ = quiet_sudo(&self.sudo, &self.env, &["-k"]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_capture_needs_the_password_at_the_start() {
        // Installed earwig's answer decides.
        for c in [
            Capture::Off,
            Capture::Older,
            Capture::Partial("missing".to_string()),
        ] {
            assert!(capture_needs_admin(Some(&c), false), "{c:?}");
            assert!(capture_needs_admin(Some(&c), true), "{c:?}");
        }
        for c in [
            Capture::On,
            Capture::NeedsLogin,
            Capture::Unknown("x".to_string()),
        ] {
            assert!(!capture_needs_admin(Some(&c), false), "{c:?}");
        }
        // No earwig yet: asked, unless an earlier install left it all there.
        assert!(capture_needs_admin(None, false));
        assert!(!capture_needs_admin(None, true));
        // sudo's prompt has nothing sudo would expand.
        assert!(!SUDO_PROMPT.contains('%'));
    }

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
