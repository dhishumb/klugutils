//! What klug asks the OS about, behind a trait so tests never call
//! `security`, `codesign` or plyd, and never create a certificate.

use std::path::Path;
use std::process::{Command, Stdio};

use crate::keychain::{self, Deleted};
use crate::util::Result;

/// A running process: its pid, when it started (unix seconds) and the
/// executable it runs (`ps`'s `comm`, a full path on macOS).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proc {
    pub pid: u32,
    pub started: i64,
    pub exe: String,
}

pub trait Probe {
    /// Whether a Keychain item with this service and account exists. Only
    /// existence: never its value.
    fn keychain_item_exists(&self, service: &str, account: &str) -> Result<bool>;

    /// The code signature's authority (`ply-codesign`), `adhoc` or
    /// `unsigned`; None where there is no code signing.
    fn signature(&self, path: &Path) -> Option<String>;

    /// The code-signing identities in the keychain search list, by name,
    /// with whether each is valid (trusted) for code signing. Certificates
    /// only: no password item is read.
    fn identities(&self) -> Result<Vec<(String, bool)>>;

    /// The SHA-1 of the valid code-signing identity `name`'s certificate
    /// (what `certificate leaf = H"…"` names); None when there is none.
    fn identity_sha1(&self, _name: &str) -> Option<String> {
        None
    }

    /// Whether this account may use sudo right now, asked without a
    /// password or a prompt: Some(false) only when it surely may not
    /// (macOS: not in the admin group, which temporary admin rights add and
    /// take away). None when it can't be told that way (Linux: sudo's rules
    /// are not readable without a password).
    fn admin_rights(&self) -> Option<bool> {
        None
    }

    /// Creates the self-signed code-signing identity `name` in the login
    /// keychain with `script` (tools/klug/scripts/identity-create.sh; one
    /// password prompt).
    fn create_identity(&self, name: &str, script: &Path) -> Result<()>;

    /// Removes the identity `name` (its private key and certificate) from
    /// the login keychain, with Keychain dialogs off: one macOS would ask
    /// about is refused, never shown.
    fn delete_identity(&self, name: &str) -> Deleted;

    /// The scratch-store items (`<base>-<12 hex>` accounts) among the
    /// generic passwords of `services` in the login keychain, as (service,
    /// account). Attributes only.
    fn scratch_items(&self, _services: &[String]) -> Result<Vec<(String, String)>> {
        Err("no Keychain here".to_string())
    }

    /// Deletes one scratch-store item from the login keychain (dialogs
    /// off); any other account is refused.
    fn delete_item(&self, _service: &str, _account: &str) -> Deleted {
        Deleted::Failed("no Keychain here".to_string())
    }

    /// Every running process; None when they can't be listed.
    fn processes(&self) -> Option<Vec<Proc>> {
        None
    }

    /// Whether plyd still runs a shell started before `before` (unix
    /// seconds), asked with `<ply> daemon shells --before <before> --json`
    /// and `env` over klug's environment; None when it can't say.
    fn ply_shells_before(&self, ply: &Path, before: i64, env: &[(String, String)]) -> Option<bool>;

    /// Linux: whether a Secret Service is on the session bus that `env`
    /// names (the bus daemon is asked; the keyring itself never is). None
    /// when it can't tell, and everywhere but Linux.
    fn secret_service(&self, _env: &[(String, String)]) -> Option<SecretService> {
        None
    }

    /// Linux: the login keyring as the Secret Service on the session bus
    /// that `env` names shows it, read so that nothing can prompt
    /// (`--auto-start=no`, a property read; never an unlock or a write).
    /// None where it can't be asked (not Linux).
    fn keyring(&self, _env: &[(String, String)]) -> Option<Keyring> {
        None
    }

    /// Linux: `gnome-keyring-daemon --replace --unlock --components=secrets`
    /// with `password` on its stdin (never in argv), bounded: replaces the
    /// running keyring daemon with one that has the Login keyring made, or
    /// unlocked, with that password. Its output (no secret in it) on exit 0.
    fn keyring_unlock(&self, _password: &[u8], _env: &[(String, String)]) -> Result<String> {
        Err("no gnome-keyring here".to_string())
    }

    /// Linux: the X displays with a socket in /tmp/.X11-unix (`X1` is 1);
    /// None when it can't be read.
    fn x_displays(&self) -> Option<Vec<u32>> {
        None
    }

    /// Runs `<repo>/klug` (the shim, which rebuilds klug when its source
    /// is newer) with `args` in place of this klug: `klug update` after a
    /// pull that changed klug's own source. Returns only on failure (the
    /// real one execs); a test's returns the exit code it pretends.
    fn rerun(&self, _shim: &Path, _args: &[String], _env: &[(String, String)]) -> Result<i32> {
        Err("can't run klug again here".to_string())
    }

    // ------------------------------------------------ privacy and doctor
    // (docs/plans/grant-once.md). Every default asks nothing and changes
    // nothing: a probe that doesn't know says None, Err or Unchanged.

    /// A product's own read-only answer (`tatami ping`, `pluck status`):
    /// its output when it exited 0 within a few seconds, else None.
    fn ask(&self, _argv: &[String], _env: &[(String, String)]) -> Option<String> {
        None
    }

    /// launchd's job `label` in this user's GUI domain (`launchctl print
    /// gui/<uid>/<label>`); None when launchd has no such job loaded.
    fn launchd_job(&self, _label: &str) -> Option<Job> {
        None
    }

    /// Restarts job `label` through launchd (`launchctl kickstart -k`), so
    /// the daemon is launchd's child, not a terminal's.
    fn kickstart(&self, _label: &str) -> Result<()> {
        Err("no launchd here".to_string())
    }

    /// Loads a LaunchAgent plist into the GUI domain (`launchctl
    /// bootstrap`).
    fn launchd_load(&self, _plist: &Path) -> Result<()> {
        Err("no launchd here".to_string())
    }

    /// Unloads job `label` (`launchctl bootout`).
    fn launchd_unload(&self, _label: &str) -> Result<()> {
        Err("no launchd here".to_string())
    }

    /// `tccutil reset <service> <id>`: drops macOS's row for one client.
    /// Only ever with a tenant's own identifier ([`tcc_reset_args`] refuses
    /// a bare or empty one, which would reset every app's grant).
    fn tcc_reset(&self, _service: &str, _id: &str) -> Reset {
        Reset::Unchanged("no tccutil here".to_string())
    }

    /// Tells LaunchServices about an app (`lsregister -f <app>`): tccutil
    /// finds an app by its bundle id through it, and an app launchd starts
    /// by its executable may never have been seen.
    fn register_app(&self, _app: &Path) -> Result<()> {
        Err("no LaunchServices here".to_string())
    }

    /// Opens System Settings on Privacy & Security → Accessibility.
    fn open_accessibility_settings(&self) -> Result<()> {
        Err("no System Settings here".to_string())
    }

    /// One notification (`osascript -e 'display notification …'`).
    fn notify(&self, _title: &str, _text: &str) -> Result<()> {
        Err("no notifications here".to_string())
    }

    /// Each Ply session and how many windows show it (`ply ls --json`,
    /// `windows_open`); None when ply gives no answer.
    fn ply_sessions(&self, _ply: &Path, _env: &[(String, String)]) -> Option<Vec<(String, u64)>> {
        None
    }

    /// When this Mac booted (unix seconds; `sysctl -n kern.boottime`).
    fn boot_time(&self) -> Option<i64> {
        None
    }

    /// Waits (the privacy fix's polling). Tests count instead of waiting.
    fn sleep(&self, d: std::time::Duration) {
        std::thread::sleep(d)
    }

    // ------------------------------------------------ Ply's restart, report
    // (src/plyrestart.rs, src/report.rs). Every default knows nothing and
    // does nothing.

    /// The processes above this klug: its parent, that one's parent, … up
    /// to init. None when they can't be read.
    fn ancestors(&self) -> Option<Vec<u32>> {
        None
    }

    /// Ply's `restart now` (products/ply/crates/ply-gui/src/restart.rs),
    /// done by klug after the user typed yes: the windows on the installed
    /// `ply` get SIGTERM and go (10 s at most), then the plyd `pid` (it
    /// must still run the installed plyd) gets SIGTERM, which saves the
    /// sessions, and goes (10 s at most), then plyterm is opened again
    /// when a window was open. Exact pids only, never `pkill`: a scratch
    /// or test plyd is somebody else's. Err when the daemon didn't stop.
    fn ply_restart(&self, _r: &PlyRestart) -> Result<PlyRestarted> {
        Err("Ply can't be restarted here".to_string())
    }

    /// `<ply> store <verb>` (`status`, `unlock`) with `env` over klug's
    /// environment, bounded: its output when it exited 0. Like every ply
    /// command it starts plyd when none runs and makes a plyd of another
    /// build switch or exit, so klug asks it only of a daemon running the
    /// installed build, or right after restarting one.
    fn ply_store(&self, _ply: &Path, _verb: &str, _env: &[(String, String)]) -> Option<String> {
        None
    }

    /// The OS and its version, one line (`macOS 15.1 (24B83)`, `Ubuntu
    /// 24.04.1 LTS`); None when it can't be read.
    fn os_version(&self) -> Option<String> {
        None
    }

    // ------------------------------------------------ klug check and its
    // repairs (src/check.rs). The defaults know only what `processes`
    // knows and change nothing.

    /// This user's processes, each with its executable's full path:
    /// macOS's `ps` gives it; Linux's `/proc/<pid>/exe`, which ends in
    /// ` (deleted)` once the file it ran was replaced, and the working
    /// folder (`/proc/<pid>/cwd`). None when they can't be listed.
    fn own_processes(&self) -> Option<Vec<Running>> {
        Some(
            self.processes()?
                .into_iter()
                .map(|p| Running {
                    pid: p.pid,
                    started: p.started,
                    exe: p.exe,
                    cwd: None,
                })
                .collect(),
        )
    }

    /// [`Probe::ask`] with its own bound: the output when `argv` exited 0
    /// within `limit`, else None (a stuck product never holds klug).
    fn ask_within(
        &self,
        argv: &[String],
        env: &[(String, String)],
        _limit: std::time::Duration,
    ) -> Option<String> {
        self.ask(argv, env)
    }

    /// Whether this user may add and remove entries in `dir` (access(2):
    /// nothing is written).
    fn writable(&self, dir: &Path) -> bool {
        crate::util::writable(dir)
    }

    /// Renames `from` to `to`, on one disk only (never a copy): Err says
    /// why not, [`OTHER_DISK`] when they are on different disks.
    fn rename(&self, from: &Path, to: &Path) -> Result<()> {
        rename_same_disk(from, to)
    }

    /// Runs a product's own command that acts (`kludge server restart`,
    /// `pluck daemon restart`, `ermine-cli call quit`) with `env` over
    /// klug's environment, bounded by `limit`: its output when it exited 0.
    /// klug sends no signal of its own to any product.
    fn run_bounded(
        &self,
        _argv: &[String],
        _env: &[(String, String)],
        _limit: std::time::Duration,
    ) -> Option<String> {
        None
    }

    /// Waits up to `limit` for the processes `pids` to be gone (nothing is
    /// sent to them): whether every one went.
    fn wait_gone(&self, _pids: &[u32], _limit: std::time::Duration) -> bool {
        false
    }

    /// Starts `prog` with `args` in its own session, its output nowhere,
    /// `env` over klug's environment: it outlives klug.
    fn start(&self, _prog: &Path, _args: &[String], _env: &[(String, String)]) -> Result<()> {
        Err("nothing is started here".to_string())
    }
}

/// A process of this user's, as [`Probe::own_processes`] sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Running {
    pub pid: u32,
    /// Unix seconds; 0 when unknown.
    pub started: i64,
    /// Its executable's full path (Linux: may end in [`DELETED`]).
    pub exe: String,
    /// Its working folder, where cheap to know (Linux).
    pub cwd: Option<std::path::PathBuf>,
}

/// What Linux appends to `/proc/<pid>/exe` once the file is gone.
pub const DELETED: &str = " (deleted)";

/// [`Probe::rename`]'s answer when the two places are on different disks.
pub const OTHER_DISK: &str = "on another disk";

/// A rename on one disk: refuses to replace anything, and says
/// [`OTHER_DISK`] for EXDEV.
pub fn rename_same_disk(from: &Path, to: &Path) -> Result<()> {
    if to.symlink_metadata().is_ok() {
        return Err(format!("{} is already there", to.display()));
    }
    match std::fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(e) if e.raw_os_error() == Some(libc::EXDEV) => Err(OTHER_DISK.to_string()),
        Err(e) => Err(e.to_string()),
    }
}

/// What [`Probe::ply_restart`] restarts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlyRestart {
    /// The installed `ply` (its windows run it).
    pub ply: std::path::PathBuf,
    /// The installed `plyd`.
    pub plyd: std::path::PathBuf,
    /// The daemon that can't switch in place.
    pub pid: u32,
    /// Plyterm.app (macOS), opened again as `restart now` does.
    pub app: Option<std::path::PathBuf>,
    /// The session (Linux: XDG_RUNTIME_DIR, DISPLAY) the window reopens in.
    pub env: Vec<(String, String)>,
    /// KLUG_SCRATCH=1: no window is closed or opened (the windows on this
    /// machine are the user's), only the scratch daemon is restarted.
    pub scratch: bool,
}

/// What a restart did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlyRestarted {
    /// Windows closed.
    pub windows: usize,
    /// Whether plyterm was opened again.
    pub relaunched: bool,
}

/// A launchd job as `launchctl print` shows it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Job {
    /// `state = running`.
    pub running: bool,
    /// `pid = N`, while it runs.
    pub pid: Option<u32>,
}

/// What `tccutil reset` did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reset {
    /// macOS dropped the client's row ("Successfully reset").
    Done,
    /// Nothing changed (a bare binary's row, which tccutil can't find by
    /// identifier; a refusal; no tccutil): why.
    Unchanged(String),
}

/// The privacy services klug knows, as `tccutil` names them.
pub const TCC_SERVICES: [&str; 1] = ["Accessibility"];

/// `tccutil reset`'s arguments for one client, or why not: the service
/// must be one klug knows and the identifier a reverse-DNS name of its
/// own (never empty, never bare: `tccutil reset Accessibility` alone
/// wipes every app's grant).
pub fn tcc_reset_args(service: &str, id: &str) -> Result<[String; 3]> {
    if !TCC_SERVICES.contains(&service) {
        return Err(format!("tccutil reset: unknown service {service:?}"));
    }
    let ok = !id.is_empty()
        && !id.starts_with(['-', '.'])
        && !id.ends_with('.')
        && id.contains('.')
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    if !ok {
        return Err(format!(
            "tccutil reset: refused: {id:?} is not one product's identifier (a bare reset would drop every app's grant)"
        ));
    }
    Ok(["reset".to_string(), service.to_string(), id.to_string()])
}

/// `launchctl print gui/<uid>/<label>` to a job: `state = running` and
/// `pid = N` at the job's own level (one tab), not a nested block's.
pub fn parse_launchctl_print(text: &str) -> Job {
    let mut job = Job::default();
    for line in text.lines() {
        // The job's own keys are indented by exactly one tab.
        let Some(rest) = line.strip_prefix('\t') else {
            continue;
        };
        if rest.starts_with('\t') {
            continue;
        }
        if let Some(v) = rest.strip_prefix("state = ") {
            job.running = v.trim() == "running";
        } else if let Some(v) = rest.strip_prefix("pid = ") {
            job.pid = v.trim().parse().ok();
        }
    }
    if !job.running {
        job.pid = None;
    }
    job
}

/// `ply ls --json` to (session, windows_open). None when it isn't that.
pub fn parse_ply_ls(text: &str) -> Option<Vec<(String, u64)>> {
    let start = text.find('[')?;
    let v: serde_json::Value = serde_json::from_str(text[start..].trim()).ok()?;
    let mut out = Vec::new();
    for s in v.as_array()? {
        let name = s.get("name")?.as_str()?.to_string();
        let windows = s.get("windows_open").and_then(|w| w.as_u64()).unwrap_or(0);
        out.push((name, windows));
    }
    Some(out)
}

/// `sysctl -n kern.boottime` (`{ sec = 1795579782, usec = 972503 } …`) to
/// unix seconds.
pub fn parse_boottime(text: &str) -> Option<i64> {
    let rest = &text[text.find("sec = ")? + 6..];
    let end = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    rest[..end].parse().ok()
}

/// AppleScript's string literal for `s`: quotes and backslashes escaped,
/// line breaks made spaces.
pub fn applescript_string(s: &str) -> String {
    let mut q = String::with_capacity(s.len() + 2);
    q.push('"');
    for c in s.chars() {
        match c {
            '"' | '\\' => {
                q.push('\\');
                q.push(c);
            }
            '\n' | '\r' => q.push(' '),
            c => q.push(c),
        }
    }
    q.push('"');
    q
}

/// Where the Secret Service stands on a session bus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SecretService {
    /// Something owns `org.freedesktop.secrets` (gnome-keyring, KeePassXC).
    Running,
    /// Nobody does, but the bus starts one when asked (D-Bus activation).
    Activatable,
    /// Neither.
    Absent,
}

/// The default Secret Service collection (the login keyring), as a
/// property read sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Collection {
    Unlocked,
    Locked,
    /// The service runs, but no collection is the default (a new user's
    /// gnome-keyring before anything made "Login").
    Missing,
    /// Nobody owns org.freedesktop.secrets; `activatable`: the bus starts
    /// one on the first request (with its keyring locked, or none).
    NotRunning {
        activatable: bool,
    },
    /// No session bus to ask.
    NoBus,
    /// The bus or the service gave an answer klug can't read.
    Unknown(String),
}

/// The login keyring and what is around it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Keyring {
    pub collection: Collection,
    /// Who owns org.freedesktop.secrets: (pid, its command name).
    pub owner: Option<(u32, String)>,
    /// This user's gnome-keyring-daemon processes.
    pub daemons: Vec<u32>,
    /// This user's gcr-prompter processes (a keyring dialog is up).
    pub prompters: Vec<u32>,
}

/// This user's processes whose command name (`/proc/<pid>/comm`) is
/// `comm`. Empty where there is no /proc.
pub fn mine_named(comm: &str) -> Vec<u32> {
    use std::os::unix::fs::MetadataExt;
    let Ok(dir) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    // SAFETY: a plain call.
    let me = unsafe { libc::getuid() };
    let mut pids: Vec<u32> = dir
        .flatten()
        .filter_map(|e| {
            let pid: u32 = e.file_name().to_str()?.parse().ok()?;
            if e.metadata().ok()?.uid() != me {
                return None;
            }
            let c = std::fs::read_to_string(e.path().join("comm")).ok()?;
            (c.trim_end() == comm).then_some(pid)
        })
        .collect();
    pids.sort_unstable();
    pids
}

/// busctl's answer to the default collection's `Locked` read.
pub fn parse_locked(ok: bool, text: &str) -> Collection {
    let t = text.trim();
    if ok && t == "b false" {
        return Collection::Unlocked;
    }
    if ok && t == "b true" {
        return Collection::Locked;
    }
    let missing = [
        "No such",
        "UnknownObject",
        "Unknown object",
        "not found",
        "does not exist",
        "NoSuchObject",
    ];
    if missing.iter().any(|m| t.contains(m)) {
        return Collection::Missing;
    }
    Collection::Unknown(if t.is_empty() {
        "no answer".to_string()
    } else {
        t.lines().next().unwrap_or(t).to_string()
    })
}

/// The real machine.
pub struct System;

impl Probe for System {
    fn keychain_item_exists(&self, service: &str, account: &str) -> Result<bool> {
        if !cfg!(target_os = "macos") {
            return Err("no Keychain on this platform".to_string());
        }
        // A scratch run (KLUG_SCRATCH=1) never asks the login keychain: the
        // items klug.toml names are the real stores' (`db-key`), which a
        // scratch HOME doesn't have (its stores' are `db-key-<hash>`), and
        // a scratch run must not look them up at all.
        if std::env::var("KLUG_SCRATCH").as_deref() == Ok("1") {
            return Ok(false);
        }
        // Attributes only: no -w, no -g, and the output is discarded.
        let status = Command::new("/usr/bin/security")
            .args(["find-generic-password", "-s", service, "-a", account])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| format!("security: {e}"))?;
        match status.code() {
            Some(0) => Ok(true),
            Some(44) => Ok(false), // errSecItemNotFound
            other => Err(format!(
                "security find-generic-password -s {service} -a {account}: exit {other:?}"
            )),
        }
    }

    fn signature(&self, path: &Path) -> Option<String> {
        if !cfg!(target_os = "macos") {
            return None;
        }
        let out = Command::new("/usr/bin/codesign")
            .arg("-dvv")
            .arg(path)
            .stdin(Stdio::null())
            .output()
            .ok()?;
        Some(parse_codesign(&format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )))
    }

    fn identities(&self) -> Result<Vec<(String, bool)>> {
        if !cfg!(target_os = "macos") {
            return Ok(Vec::new());
        }
        let out = Self::security(&["find-identity", "-p", "codesigning"])?;
        if !out.status.success() {
            return Err(format!(
                "security find-identity: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        Ok(parse_identities(&String::from_utf8_lossy(&out.stdout)))
    }

    fn identity_sha1(&self, name: &str) -> Option<String> {
        if !cfg!(target_os = "macos") {
            return None;
        }
        let out = Self::security(&["find-identity", "-v", "-p", "codesigning"]).ok()?;
        if !out.status.success() {
            return None;
        }
        identity_hash(&String::from_utf8_lossy(&out.stdout), name)
    }

    fn admin_rights(&self) -> Option<bool> {
        if !cfg!(target_os = "macos") {
            return None;
        }
        // macOS's sudoers lets %admin in; temporary admin rights add the
        // account to that group and take it out again. Asked of the
        // directory (no password, no prompt), bounded.
        let mut cmd = Command::new("/usr/sbin/dseditgroup");
        cmd.args(["-o", "checkmember", "admin"]);
        let (_, text) = crate::util::capture(cmd, std::time::Duration::from_secs(5)).ok()?;
        admin_member(&text)
    }

    fn create_identity(&self, name: &str, script: &Path) -> Result<()> {
        Self::not_scratch()?;
        // The script prompts (the trust setting asks for the password), so
        // it keeps the terminal.
        let status = Command::new("/bin/bash")
            .arg(script)
            .arg(name)
            .status()
            .map_err(|e| format!("{}: {e}", script.display()))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("{} {name} failed", script.display()))
        }
    }

    fn delete_identity(&self, name: &str) -> Deleted {
        if let Err(e) = Self::not_scratch() {
            return Deleted::Failed(e);
        }
        // Every identity of that name, valid or not (`find-identity`
        // without -v): exactly one, or nothing is deleted.
        let sha1 = match Self::security(&["find-identity", "-p", "codesigning"]) {
            Ok(out) if out.status.success() => {
                identity_hash(&String::from_utf8_lossy(&out.stdout), name)
            }
            Ok(out) => {
                return Deleted::Failed(format!(
                    "security find-identity: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                ));
            }
            Err(e) => return Deleted::Failed(e),
        };
        let Some(sha1) = sha1 else {
            return Deleted::Failed(format!("no single identity named {name}"));
        };
        match Self::login() {
            Ok(kc) => kc.delete_identity(&sha1),
            Err(e) => Deleted::Failed(e),
        }
    }

    fn scratch_items(&self, services: &[String]) -> Result<Vec<(String, String)>> {
        Self::not_scratch()?;
        let kc = Self::login()?;
        let mut v = Vec::new();
        for s in services {
            for a in kc.generic_accounts(s)? {
                v.push((s.clone(), a));
            }
        }
        Ok(keychain::scratch_only(v))
    }

    fn delete_item(&self, service: &str, account: &str) -> Deleted {
        if let Err(e) = Self::not_scratch() {
            return Deleted::Failed(e);
        }
        match Self::login() {
            Ok(kc) => kc.delete_scratch_item(service, account),
            Err(e) => Deleted::Failed(e),
        }
    }

    fn processes(&self) -> Option<Vec<Proc>> {
        let out = Command::new("/bin/ps")
            .args(["-axo", "pid=,etime=,comm="])
            .stdin(Stdio::null())
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        Some(parse_ps(
            &String::from_utf8_lossy(&out.stdout),
            crate::util::now_secs(),
        ))
    }

    fn ply_shells_before(&self, ply: &Path, before: i64, env: &[(String, String)]) -> Option<bool> {
        // Read-only, and it never starts a daemon (products/ply/crates/
        // ply-gui/src/cli.rs `shells`). Nothing is added to the
        // environment: a real run reaches the user's plyd where ply finds
        // it, a scratch run (env from KLUG_SCRATCH's caller) the scratch one.
        let mut cmd = Command::new(ply);
        cmd.args([
            "daemon",
            "shells",
            "--before",
            &before.to_string(),
            "--json",
        ]);
        for (k, v) in env {
            cmd.env(k, v);
        }
        match crate::util::capture(cmd, std::time::Duration::from_secs(20)) {
            Ok((true, text)) => parse_ply_shells(&text),
            _ => None,
        }
    }

    fn secret_service(&self, env: &[(String, String)]) -> Option<SecretService> {
        if !cfg!(target_os = "linux") {
            return None;
        }
        // Two questions to the bus daemon (org.freedesktop.DBus); nothing
        // is sent to org.freedesktop.secrets, so no keyring is started,
        // unlocked or read.
        let ask = |method: &str, args: &[&str]| -> Option<String> {
            let mut cmd = Command::new("busctl");
            cmd.args([
                "--user",
                "call",
                "org.freedesktop.DBus",
                "/org/freedesktop/DBus",
                "org.freedesktop.DBus",
                method,
            ])
            .args(args);
            for (k, v) in env {
                cmd.env(k, v);
            }
            match crate::util::capture(cmd, std::time::Duration::from_secs(10)) {
                Ok((true, text)) => Some(text),
                _ => None,
            }
        };
        let owned = ask("NameHasOwner", &["s", "org.freedesktop.secrets"])?;
        if owned.trim() == "b true" {
            return Some(SecretService::Running);
        }
        let names = ask("ListActivatableNames", &[])?;
        Some(if names.contains("\"org.freedesktop.secrets\"") {
            SecretService::Activatable
        } else {
            SecretService::Absent
        })
    }

    fn keyring(&self, env: &[(String, String)]) -> Option<Keyring> {
        if !cfg!(target_os = "linux") {
            return None;
        }
        // As scripts/linux-preflight.sh: the bus daemon first, then one
        // property read, never starting the service, never interactive.
        let bc = |args: &[&str]| -> std::result::Result<(bool, String), String> {
            let mut cmd = Command::new("busctl");
            cmd.args([
                "--user",
                "--timeout=3",
                "--auto-start=no",
                "--allow-interactive-authorization=no",
            ])
            .args(args);
            for (k, v) in env {
                cmd.env(k, v);
            }
            crate::util::capture(cmd, std::time::Duration::from_secs(5))
        };
        let dbus = |method: &str, args: &[&str]| {
            let mut a = vec![
                "call",
                "org.freedesktop.DBus",
                "/org/freedesktop/DBus",
                "org.freedesktop.DBus",
                method,
            ];
            a.extend_from_slice(args);
            bc(&a)
        };
        let daemons = mine_named("gnome-keyring-d");
        let prompters = mine_named("gcr-prompter");
        let done = |collection, owner| {
            Some(Keyring {
                collection,
                owner,
                daemons: daemons.clone(),
                prompters: prompters.clone(),
            })
        };
        let owned = match dbus("NameHasOwner", &["s", "org.freedesktop.secrets"]) {
            Ok((true, t)) => t.trim().to_string(),
            Ok((false, t)) => return done(Collection::Unknown(t.trim().to_string()), None),
            Err(e) => return done(Collection::Unknown(format!("busctl: {e}")), None),
        };
        if owned == "b false" {
            let activatable = matches!(dbus("ListActivatableNames", &[]),
                Ok((true, t)) if t.contains("\"org.freedesktop.secrets\""));
            return done(Collection::NotRunning { activatable }, None);
        }
        if owned != "b true" {
            return done(Collection::Unknown(owned), None);
        }
        let owner = match dbus(
            "GetConnectionUnixProcessID",
            &["s", "org.freedesktop.secrets"],
        ) {
            Ok((true, t)) => t
                .split_whitespace()
                .nth(1)
                .and_then(|p| p.parse::<u32>().ok())
                .map(|pid| {
                    let comm = std::fs::read_to_string(format!("/proc/{pid}/comm"))
                        .map(|c| c.trim_end().to_string())
                        .unwrap_or_else(|_| "?".to_string());
                    (pid, comm)
                }),
            _ => None,
        };
        let collection = match bc(&[
            "get-property",
            "org.freedesktop.secrets",
            "/org/freedesktop/secrets/aliases/default",
            "org.freedesktop.Secret.Collection",
            "Locked",
        ]) {
            Ok((ok, t)) => parse_locked(ok, &t),
            Err(e) => Collection::Unknown(format!("busctl: {e}")),
        };
        done(collection, owner)
    }

    fn keyring_unlock(&self, password: &[u8], env: &[(String, String)]) -> Result<String> {
        use std::io::{Read, Write};
        use std::os::unix::process::CommandExt;
        if !cfg!(target_os = "linux") {
            return Err("no gnome-keyring on this platform".to_string());
        }
        let mut cmd = Command::new("gnome-keyring-daemon");
        cmd.args(["--replace", "--unlock", "--components=secrets"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (k, v) in env {
            cmd.env(k, v);
        }
        // Its own session: the daemon it leaves must not go when this
        // terminal or klug does.
        // SAFETY: setsid is async-signal-safe.
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("gnome-keyring-daemon: {e}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(password);
            // Dropped here: the daemon reads to the end of input.
        }
        // The daemon it starts may keep the pipes: read them on threads
        // and stop waiting a moment after the command itself exits.
        let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
        for pipe in [
            child
                .stdout
                .take()
                .map(|p| Box::new(p) as Box<dyn Read + Send>),
            child
                .stderr
                .take()
                .map(|p| Box::new(p) as Box<dyn Read + Send>),
        ]
        .into_iter()
        .flatten()
        {
            let tx = tx.clone();
            std::thread::spawn(move || {
                let mut pipe = pipe;
                let mut buf = [0u8; 4096];
                while let Ok(n) = pipe.read(&mut buf) {
                    if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
            });
        }
        drop(tx);
        let start = std::time::Instant::now();
        let limit = std::time::Duration::from_secs(30);
        let status = loop {
            match child.try_wait().map_err(|e| e.to_string())? {
                Some(st) => break st,
                None if start.elapsed() > limit => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("gnome-keyring-daemon did not finish in 30s".to_string());
                }
                None => std::thread::sleep(std::time::Duration::from_millis(50)),
            }
        };
        let mut text = Vec::new();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(1);
        while let Some(left) = until.checked_duration_since(std::time::Instant::now()) {
            match rx.recv_timeout(left) {
                Ok(b) => text.extend_from_slice(&b),
                Err(_) => break,
            }
        }
        let text = String::from_utf8_lossy(&text).into_owned();
        if status.success() {
            Ok(text)
        } else {
            Err(format!(
                "gnome-keyring-daemon exited {}: {}",
                status
                    .code()
                    .map_or("on a signal".to_string(), |c| c.to_string()),
                text.trim()
            ))
        }
    }

    fn x_displays(&self) -> Option<Vec<u32>> {
        let dir = std::fs::read_dir("/tmp/.X11-unix").ok()?;
        let mut v: Vec<u32> = dir
            .flatten()
            .filter_map(|e| e.file_name().to_str()?.strip_prefix('X')?.parse().ok())
            .collect();
        v.sort_unstable();
        Some(v)
    }

    fn rerun(&self, shim: &Path, args: &[String], env: &[(String, String)]) -> Result<i32> {
        use std::os::unix::process::CommandExt;
        let mut cmd = Command::new(shim);
        cmd.args(args);
        for (k, v) in env {
            cmd.env(k, v);
        }
        Err(format!("{}: {}", shim.display(), cmd.exec()))
    }

    fn ask(&self, argv: &[String], env: &[(String, String)]) -> Option<String> {
        let (prog, args) = argv.split_first()?;
        let mut cmd = Command::new(prog);
        cmd.args(args);
        for (k, v) in env {
            cmd.env(k, v);
        }
        match crate::util::capture(cmd, std::time::Duration::from_secs(10)) {
            Ok((true, text)) => Some(text),
            _ => None,
        }
    }

    fn launchd_job(&self, label: &str) -> Option<Job> {
        if !cfg!(target_os = "macos") {
            return None;
        }
        // Read-only.
        let out = Command::new("/bin/launchctl")
            .arg("print")
            .arg(format!("{}/{label}", gui_domain()))
            .stdin(Stdio::null())
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        Some(parse_launchctl_print(&String::from_utf8_lossy(&out.stdout)))
    }

    fn kickstart(&self, label: &str) -> Result<()> {
        Self::launchd_allowed()?;
        Self::launchctl(&["kickstart", "-k", &format!("{}/{label}", gui_domain())])
    }

    fn launchd_load(&self, plist: &Path) -> Result<()> {
        Self::launchd_allowed()?;
        let plist = plist.to_string_lossy();
        Self::launchctl(&["bootstrap", &gui_domain(), &plist])
    }

    fn launchd_unload(&self, label: &str) -> Result<()> {
        Self::launchd_allowed()?;
        Self::launchctl(&["bootout", &format!("{}/{label}", gui_domain())])
    }

    fn tcc_reset(&self, service: &str, id: &str) -> Reset {
        let args = match tcc_reset_args(service, id) {
            Ok(a) => a,
            Err(e) => return Reset::Unchanged(e),
        };
        if let Err(e) = Self::launchd_allowed() {
            return Reset::Unchanged(e);
        }
        let mut cmd = Command::new("/usr/bin/tccutil");
        cmd.args(&args);
        match crate::util::capture(cmd, std::time::Duration::from_secs(20)) {
            Ok((ok, text)) => tccutil_result(ok, &text),
            Err(e) => Reset::Unchanged(format!("tccutil: {e}")),
        }
    }

    fn register_app(&self, app: &Path) -> Result<()> {
        Self::launchd_allowed()?;
        let mut cmd = Command::new(LSREGISTER);
        cmd.arg("-f").arg(app);
        match crate::util::capture(cmd, std::time::Duration::from_secs(30)) {
            Ok((true, _)) => Ok(()),
            Ok((false, t)) => Err(format!("lsregister: {}", t.trim())),
            Err(e) => Err(format!("lsregister: {e}")),
        }
    }

    fn open_accessibility_settings(&self) -> Result<()> {
        Self::launchd_allowed()?;
        let status = Command::new("/usr/bin/open")
            .arg(ACCESSIBILITY_PANE)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| format!("open: {e}"))?;
        if status.success() {
            Ok(())
        } else {
            Err("open could not show System Settings".to_string())
        }
    }

    fn notify(&self, title: &str, text: &str) -> Result<()> {
        if !cfg!(target_os = "macos") {
            return Err("no notifications on this platform".to_string());
        }
        if std::env::var("KLUG_SCRATCH").as_deref() == Ok("1") {
            return Err("KLUG_SCRATCH=1: no notification".to_string());
        }
        let script = format!(
            "display notification {} with title {}",
            applescript_string(text),
            applescript_string(title)
        );
        let mut cmd = Command::new("/usr/bin/osascript");
        cmd.args(["-e", &script]);
        match crate::util::capture(cmd, std::time::Duration::from_secs(10)) {
            Ok((true, _)) => Ok(()),
            Ok((false, t)) => Err(format!("osascript: {}", t.trim())),
            Err(e) => Err(format!("osascript: {e}")),
        }
    }

    fn ply_sessions(&self, ply: &Path, env: &[(String, String)]) -> Option<Vec<(String, u64)>> {
        // Read-only: lists sessions, never starts plyd.
        let mut cmd = Command::new(ply);
        cmd.args(["ls", "--json"]);
        for (k, v) in env {
            cmd.env(k, v);
        }
        match crate::util::capture(cmd, std::time::Duration::from_secs(20)) {
            Ok((true, text)) => parse_ply_ls(&text),
            _ => None,
        }
    }

    fn boot_time(&self) -> Option<i64> {
        if !cfg!(target_os = "macos") {
            return None;
        }
        let out = Command::new("/usr/sbin/sysctl")
            .args(["-n", "kern.boottime"])
            .stdin(Stdio::null())
            .output()
            .ok()?;
        parse_boottime(&String::from_utf8_lossy(&out.stdout))
    }

    fn ancestors(&self) -> Option<Vec<u32>> {
        let mut cmd = Command::new("ps");
        cmd.args(["-A", "-o", "pid=,ppid="]);
        match crate::util::capture(cmd, std::time::Duration::from_secs(10)) {
            Ok((true, text)) => Some(ancestry(&parse_ppids(&text), std::process::id())),
            _ => None,
        }
    }

    fn ply_restart(&self, r: &PlyRestart) -> Result<PlyRestarted> {
        let alive = |pid: u32| {
            // SAFETY: signal 0 only checks that the process exists.
            unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
        };
        let wait_gone = |pids: &[u32], limit: std::time::Duration| {
            let start = std::time::Instant::now();
            while pids.iter().any(|p| alive(*p)) && start.elapsed() < limit {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            !pids.iter().any(|p| alive(*p))
        };
        let term = |pid: u32| {
            // SAFETY: SIGTERM to one exact pid.
            unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
        };
        let ps = self.processes();
        if !runs(ps.as_deref(), r.pid, &r.plyd) {
            return Err(format!(
                "pid {} is not {} any more; nothing was stopped",
                r.pid,
                r.plyd.display()
            ));
        }
        // The windows first, through their normal quit (SIGTERM), so they
        // detach instead of watching their daemon go.
        let windows: Vec<u32> = if r.scratch {
            Vec::new()
        } else {
            running(ps.as_deref(), &r.ply)
        };
        for w in &windows {
            term(*w);
        }
        wait_gone(&windows, std::time::Duration::from_secs(10));
        // SIGTERM, never SIGKILL: plyd saves every session on SIGTERM.
        term(r.pid);
        if !wait_gone(&[r.pid], std::time::Duration::from_secs(10)) {
            return Err(format!(
                "plyd (pid {}) is still running 10 s after SIGTERM",
                r.pid
            ));
        }
        let mut relaunched = false;
        if !windows.is_empty() {
            relaunched = match r.app.as_ref().filter(|a| a.is_dir()) {
                // launchd starts the app, so the Dock keeps its icon.
                Some(app) if cfg!(target_os = "macos") => {
                    let mut cmd = Command::new("/usr/bin/open");
                    cmd.arg("-a").arg(app);
                    matches!(
                        crate::util::capture(cmd, std::time::Duration::from_secs(20)),
                        Ok((true, _))
                    )
                }
                _ => spawn_detached(&r.ply, &r.env).is_ok(),
            };
        }
        Ok(PlyRestarted {
            windows: windows.len(),
            relaunched,
        })
    }

    fn ply_store(&self, ply: &Path, verb: &str, env: &[(String, String)]) -> Option<String> {
        let mut cmd = Command::new(ply);
        cmd.args(["store", verb]);
        for (k, v) in env {
            cmd.env(k, v);
        }
        // An unlock may wait on macOS's Keychain dialog.
        let limit = if verb == "unlock" { 120 } else { 30 };
        match crate::util::capture(cmd, std::time::Duration::from_secs(limit)) {
            Ok((true, text)) => Some(text),
            _ => None,
        }
    }

    fn own_processes(&self) -> Option<Vec<Running>> {
        // SAFETY: a plain call.
        let uid = unsafe { libc::getuid() };
        if cfg!(target_os = "linux") {
            return Some(proc_own(uid));
        }
        let mut cmd = Command::new("/bin/ps");
        cmd.args(["-x", "-U", &uid.to_string(), "-o", "pid=,etime=,comm="]);
        match crate::util::capture(cmd, std::time::Duration::from_secs(10)) {
            Ok((true, text)) => Some(
                parse_ps(&text, crate::util::now_secs())
                    .into_iter()
                    .map(|p| Running {
                        pid: p.pid,
                        started: p.started,
                        exe: p.exe,
                        cwd: None,
                    })
                    .collect(),
            ),
            _ => None,
        }
    }

    fn ask_within(
        &self,
        argv: &[String],
        env: &[(String, String)],
        limit: std::time::Duration,
    ) -> Option<String> {
        let (prog, args) = argv.split_first()?;
        let mut cmd = Command::new(prog);
        cmd.args(args);
        for (k, v) in env {
            cmd.env(k, v);
        }
        match crate::util::capture(cmd, limit) {
            Ok((true, text)) => Some(text),
            _ => None,
        }
    }

    fn run_bounded(
        &self,
        argv: &[String],
        env: &[(String, String)],
        limit: std::time::Duration,
    ) -> Option<String> {
        self.ask_within(argv, env, limit)
    }

    fn wait_gone(&self, pids: &[u32], limit: std::time::Duration) -> bool {
        let alive = |pid: u32| {
            // SAFETY: signal 0 only checks that the process exists.
            unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
        };
        let start = std::time::Instant::now();
        while pids.iter().any(|p| alive(*p)) && start.elapsed() < limit {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        !pids.iter().any(|p| alive(*p))
    }

    fn start(&self, prog: &Path, args: &[String], env: &[(String, String)]) -> Result<()> {
        use std::os::unix::process::CommandExt;
        let mut cmd = Command::new(prog);
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            // As Ermine's `start_ermine`: no inherited bundle id.
            .env_remove("__CFBundleIdentifier");
        for (k, v) in env {
            cmd.env(k, v);
        }
        // SAFETY: setsid is async-signal-safe.
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        cmd.spawn()
            .map(drop)
            .map_err(|e| format!("{}: {e}", prog.display()))
    }

    fn os_version(&self) -> Option<String> {
        if cfg!(target_os = "macos") {
            let out = Command::new("/usr/bin/sw_vers")
                .stdin(Stdio::null())
                .output()
                .ok()?;
            return parse_sw_vers(&String::from_utf8_lossy(&out.stdout));
        }
        let text = std::fs::read_to_string("/etc/os-release").ok()?;
        parse_os_release(&text)
    }
}

/// Whether `pid` runs `exe`: macOS's `ps` names the path it was started
/// from; Linux's only the name, so `/proc/<pid>/exe` is read instead.
fn runs(ps: Option<&[Proc]>, pid: u32, exe: &Path) -> bool {
    if cfg!(target_os = "linux") {
        return running_from(exe).contains(&pid);
    }
    let want = exe.display().to_string();
    ps.is_some_and(|ps| ps.iter().any(|p| p.pid == pid && p.exe == want))
}

/// Every pid running `exe` (as [`runs`]).
fn running(ps: Option<&[Proc]>, exe: &Path) -> Vec<u32> {
    if cfg!(target_os = "linux") {
        return running_from(exe);
    }
    let want = exe.display().to_string();
    ps.map(|ps| ps.iter().filter(|p| p.exe == want).map(|p| p.pid).collect())
        .unwrap_or_default()
}

/// Starts `prog` in its own session, its output nowhere, so it outlives
/// klug (Ply's window on Linux, as `restart now` reopens it).
fn spawn_detached(prog: &Path, env: &[(String, String)]) -> Result<()> {
    use std::os::unix::process::CommandExt;
    let mut cmd = Command::new(prog);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for (k, v) in env {
        cmd.env(k, v);
    }
    // SAFETY: setsid is async-signal-safe.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    cmd.spawn()
        .map(drop)
        .map_err(|e| format!("{}: {e}", prog.display()))
}

/// `ps -A -o pid=,ppid=` to (pid, parent) pairs.
pub fn parse_ppids(text: &str) -> Vec<(u32, u32)> {
    text.lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            Some((it.next()?.parse().ok()?, it.next()?.parse().ok()?))
        })
        .collect()
}

/// The parents of `me`, nearest first, up to init (64 at most: a loop in
/// a listing taken while processes come and go can't run forever).
pub fn ancestry(pairs: &[(u32, u32)], me: u32) -> Vec<u32> {
    let mut v = Vec::new();
    let mut at = me;
    while v.len() < 64 {
        let Some(&(_, parent)) = pairs.iter().find(|(p, _)| *p == at) else {
            break;
        };
        if parent == 0 || parent == at || v.contains(&parent) {
            break;
        }
        v.push(parent);
        at = parent;
    }
    v
}

/// `sw_vers` to `macOS 15.1 (24B83)`.
pub fn parse_sw_vers(text: &str) -> Option<String> {
    let get = |k: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(k))
            .map(|v| v.trim_start_matches(':').trim().to_string())
    };
    let name = get("ProductName").unwrap_or_else(|| "macOS".to_string());
    let version = get("ProductVersion")?;
    Some(match get("BuildVersion") {
        Some(b) => format!("{name} {version} ({b})"),
        None => format!("{name} {version}"),
    })
}

/// /etc/os-release's PRETTY_NAME (else NAME VERSION_ID).
pub fn parse_os_release(text: &str) -> Option<String> {
    let get = |k: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(&format!("{k}=")))
            .map(|v| v.trim().trim_matches('"').to_string())
    };
    get("PRETTY_NAME").or_else(|| Some(format!("{} {}", get("NAME")?, get("VERSION_ID")?)))
}

/// LaunchServices' own registration tool (Ermine's installer uses it too).
pub const LSREGISTER: &str = "/System/Library/Frameworks/CoreServices.framework/Versions/A/Frameworks/LaunchServices.framework/Versions/A/Support/lsregister";

/// System Settings' Accessibility pane.
pub const ACCESSIBILITY_PANE: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility";

/// This user's launchd GUI domain, `gui/<uid>`.
pub fn gui_domain() -> String {
    // SAFETY: a plain call.
    format!("gui/{}", unsafe { libc::getuid() })
}

/// tccutil's exit and output to what it did: only "Successfully reset" is
/// a reset (a bare binary's row gets `No such bundle identifier`).
pub fn tccutil_result(ok: bool, text: &str) -> Reset {
    if ok && text.contains("Successfully reset") {
        Reset::Done
    } else {
        let t = text.trim();
        Reset::Unchanged(if t.is_empty() {
            "tccutil said nothing".to_string()
        } else {
            t.to_string()
        })
    }
}

/// Linux: this user's processes from /proc: the executable as the kernel
/// names it (` (deleted)` kept), the working folder, and when each started
/// (`stat`'s start time after `/proc/stat`'s boot time).
fn proc_own(uid: u32) -> Vec<Running> {
    use std::os::unix::fs::MetadataExt;
    let Ok(dir) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    let boot = std::fs::read_to_string("/proc/stat")
        .ok()
        .and_then(|s| {
            s.lines()
                .find_map(|l| l.strip_prefix("btime "))
                .and_then(|v| v.trim().parse::<i64>().ok())
        })
        .unwrap_or(0);
    // SAFETY: a plain call.
    let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as i64;
    let mut v: Vec<Running> = dir
        .flatten()
        .filter_map(|e| {
            let pid: u32 = e.file_name().to_str()?.parse().ok()?;
            if e.metadata().ok()?.uid() != uid {
                return None;
            }
            let exe = std::fs::read_link(e.path().join("exe")).ok()?;
            let started = std::fs::read_to_string(e.path().join("stat"))
                .ok()
                .and_then(|s| {
                    // The fields after `(comm)`: state is the 3rd field,
                    // starttime the 22nd.
                    let rest = &s[s.rfind(')')? + 2..];
                    rest.split_whitespace().nth(19)?.parse::<i64>().ok()
                })
                .filter(|_| boot > 0)
                .map(|ticks| boot + ticks / hz)
                .unwrap_or(0);
            Some(Running {
                pid,
                started,
                exe: exe.to_string_lossy().into_owned(),
                cwd: std::fs::read_link(e.path().join("cwd")).ok(),
            })
        })
        .collect();
    v.sort_by_key(|r| r.pid);
    v
}

/// Linux: the pids whose executable is `exe` (`/proc/<pid>/exe`; a binary
/// replaced since it started counts too). Empty where there is no /proc.
pub fn running_from(exe: &Path) -> Vec<u32> {
    let Ok(dir) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    let want = exe.as_os_str().to_string_lossy().into_owned();
    let mut pids: Vec<u32> = dir
        .flatten()
        .filter_map(|e| {
            let pid: u32 = e.file_name().to_str()?.parse().ok()?;
            let link = std::fs::read_link(e.path().join("exe")).ok()?;
            let link = link.to_string_lossy();
            let link = link.strip_suffix(" (deleted)").unwrap_or(&link);
            (link == want).then_some(pid)
        })
        .collect();
    pids.sort_unstable();
    pids
}

impl System {
    fn security(args: &[&str]) -> Result<std::process::Output> {
        Command::new("/usr/bin/security")
            .args(args)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("security {}: {e}", args.join(" ")))
    }

    /// The login keychain, opened by path.
    fn login() -> Result<keychain::Keychain> {
        keychain::Keychain::open(&keychain::login_keychain()?)
    }

    /// Refuses a keychain change from a scratch run (KLUG_SCRATCH=1): no
    /// certificate is ever made or removed for one.
    fn not_scratch() -> Result<()> {
        if std::env::var("KLUG_SCRATCH").as_deref() == Ok("1") {
            return Err("KLUG_SCRATCH=1: no certificate is made or removed".to_string());
        }
        if !cfg!(target_os = "macos") {
            return Err("no code signing on this platform".to_string());
        }
        Ok(())
    }

    /// Refuses a launchd, TCC or Settings change from a scratch run
    /// (KLUG_SCRATCH=1) or off macOS.
    fn launchd_allowed() -> Result<()> {
        if std::env::var("KLUG_SCRATCH").as_deref() == Ok("1") {
            return Err("KLUG_SCRATCH=1: launchd, TCC and Settings are left alone".to_string());
        }
        if !cfg!(target_os = "macos") {
            return Err("no launchd on this platform".to_string());
        }
        Ok(())
    }

    fn launchctl(args: &[&str]) -> Result<()> {
        let mut cmd = Command::new("/bin/launchctl");
        cmd.args(args);
        match crate::util::capture(cmd, std::time::Duration::from_secs(30)) {
            Ok((true, _)) => Ok(()),
            Ok((false, t)) => Err(format!("launchctl {}: {}", args.join(" "), t.trim())),
            Err(e) => Err(format!("launchctl {}: {e}", args.join(" "))),
        }
    }
}

/// `security find-identity -p codesigning` output to (name, valid). An
/// identity in the "Valid identities only" part is valid.
pub fn parse_identities(text: &str) -> Vec<(String, bool)> {
    let mut all: Vec<(String, bool)> = Vec::new();
    let mut valid_part = false;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with("Valid identities only") {
            valid_part = true;
            continue;
        }
        if t.starts_with("Matching identities") || t.starts_with("Policy:") {
            valid_part = false;
            continue;
        }
        // `1) 0A1B... "name" (CSSMERR_TP_NOT_TRUSTED)`
        let Some((num, rest)) = t.split_once(") ") else {
            continue;
        };
        if num.parse::<u32>().is_err() {
            continue;
        }
        let Some(start) = rest.find('"') else {
            continue;
        };
        let Some(len) = rest[start + 1..].find('"') else {
            continue;
        };
        let name = rest[start + 1..start + 1 + len].to_string();
        match all.iter_mut().find(|(n, _)| *n == name) {
            Some(e) => e.1 |= valid_part,
            None => all.push((name, valid_part)),
        }
    }
    all
}

/// `dseditgroup -o checkmember admin`'s answer: `yes <user> is a member of
/// admin` or `no <user> is NOT a member of admin`; None for anything else.
pub fn admin_member(text: &str) -> Option<bool> {
    let t = text.trim_start();
    if t.starts_with("yes ") {
        Some(true)
    } else if t.starts_with("no ") {
        Some(false)
    } else {
        None
    }
}

/// The SHA-1 of identity `name` in `security find-identity -v` output
/// (`1) 0A1B… "name"`); None when it is missing or named twice.
pub fn identity_hash(text: &str, name: &str) -> Option<String> {
    let quoted = format!("\"{name}\"");
    let mut found: Vec<String> = Vec::new();
    for line in text.lines() {
        let t = line.trim();
        let Some((num, rest)) = t.split_once(") ") else {
            continue;
        };
        if num.parse::<u32>().is_err() {
            continue;
        }
        let Some((hash, label)) = rest.split_once(' ') else {
            continue;
        };
        if label.trim() == quoted
            && hash.len() == 40
            && hash.bytes().all(|b| b.is_ascii_hexdigit())
            && !found.iter().any(|h| h.eq_ignore_ascii_case(hash))
        {
            found.push(hash.to_string());
        }
    }
    (found.len() == 1).then(|| found.remove(0))
}

/// `ply daemon shells --json` to "a shell from before is still running":
/// false when plyd isn't running or counts none, true when it counts some,
/// None for anything else (unknown is never safe to act on).
pub fn parse_ply_shells(text: &str) -> Option<bool> {
    let line = text
        .lines()
        .rev()
        .find(|l| l.trim_start().starts_with('{'))?;
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    if v.get("running")?.as_bool()? {
        Some(v.get("count")?.as_u64()? > 0)
    } else {
        Some(false)
    }
}

/// `ps -axo pid=,etime=,comm=` output to processes, each started `etime`
/// (`[[dd-]hh:]mm:ss`) before `now`. Lines that don't parse are skipped.
pub fn parse_ps(text: &str, now: i64) -> Vec<Proc> {
    let mut v = Vec::new();
    for line in text.lines() {
        let mut parts = line.trim_start().splitn(2, char::is_whitespace);
        let (Some(pid), Some(rest)) = (parts.next(), parts.next()) else {
            continue;
        };
        let rest = rest.trim_start();
        let Some((etime, exe)) = rest.split_once(char::is_whitespace) else {
            continue;
        };
        let (Ok(pid), Some(secs)) = (pid.parse::<u32>(), elapsed(etime)) else {
            continue;
        };
        v.push(Proc {
            pid,
            started: now - secs,
            exe: exe.trim().to_string(),
        });
    }
    v
}

/// `ps`'s etime (`[[dd-]hh:]mm:ss`) in seconds.
fn elapsed(t: &str) -> Option<i64> {
    let (days, hms) = match t.split_once('-') {
        Some((d, rest)) => (d.parse::<i64>().ok()?, rest),
        None => (0, t),
    };
    let mut secs = 0i64;
    let parts: Vec<&str> = hms.split(':').collect();
    if !(2..=3).contains(&parts.len()) {
        return None;
    }
    for p in parts {
        secs = secs * 60 + p.parse::<i64>().ok()?;
    }
    Some(days * 86_400 + secs)
}

/// `codesign -dvv` output to an authority, `adhoc` or `unsigned`.
pub fn parse_codesign(text: &str) -> String {
    if let Some(a) = text.lines().find_map(|l| l.strip_prefix("Authority=")) {
        return a.trim().to_string();
    }
    if text.lines().any(|l| l.trim() == "Signature=adhoc") {
        return "adhoc".to_string();
    }
    "unsigned".to_string()
}

#[cfg(test)]
mod tests {
    use super::{
        Collection, Job, Proc, Reset, admin_member, applescript_string, identity_hash,
        parse_boottime, parse_codesign, parse_identities, parse_launchctl_print, parse_locked,
        parse_ply_ls, parse_ply_shells, parse_ps, tcc_reset_args, tccutil_result,
    };
    use super::{ancestry, parse_os_release, parse_ppids, parse_sw_vers};

    #[test]
    fn admin_membership_reads_dseditgroups_answer() {
        assert_eq!(
            admin_member("yes vgupta is a member of admin\n"),
            Some(true)
        );
        assert_eq!(
            admin_member("no vgupta is NOT a member of admin\n"),
            Some(false)
        );
        assert_eq!(admin_member("Group not found.\n"), None);
        assert_eq!(admin_member(""), None);
    }

    #[test]
    fn ancestors_walk_up_and_stop() {
        // klug 700 in zsh 650 in a Ply pane (plyd 2098), under launchd.
        let pairs =
            parse_ppids("  1     0\n2098     1\n 650  2098\n 700   650\nbad line\n 999  700\n");
        assert_eq!(ancestry(&pairs, 700), [650, 2098, 1]);
        assert_eq!(ancestry(&pairs, 12345), Vec::<u32>::new());
        // A loop in a listing taken while processes come and go ends.
        assert_eq!(ancestry(&[(5, 6), (6, 5)], 5), [6, 5]);
    }

    #[test]
    fn os_lines() {
        assert_eq!(
            parse_sw_vers(
                "ProductName:\t\tmacOS\nProductVersion:\t\t15.1\nBuildVersion:\t\t24B83\n"
            )
            .as_deref(),
            Some("macOS 15.1 (24B83)")
        );
        assert_eq!(parse_sw_vers(""), None);
        assert_eq!(
            parse_os_release(
                "NAME=\"Ubuntu\"\nVERSION_ID=\"24.04\"\nPRETTY_NAME=\"Ubuntu 24.04.1 LTS\"\n"
            )
            .as_deref(),
            Some("Ubuntu 24.04.1 LTS")
        );
        assert_eq!(
            parse_os_release("NAME=Arch\nVERSION_ID=rolling\n").as_deref(),
            Some("Arch rolling")
        );
    }

    /// busctl's answers, as megabox gave them (2026-11-27).
    #[test]
    fn locked_reads() {
        assert_eq!(parse_locked(true, "b false\n"), Collection::Unlocked);
        assert_eq!(parse_locked(true, "b true\n"), Collection::Locked);
        assert_eq!(
            parse_locked(
                false,
                "Failed to get property Locked on interface org.freedesktop.Secret.Collection: No such object path '/org/freedesktop/secrets/aliases/default'\n"
            ),
            Collection::Missing
        );
        // gnome-keyring 48 with no Login keyring (the container rehearsal
        // of megabox, 2026-11-27).
        assert_eq!(
            parse_locked(
                false,
                "Failed to get property Locked on interface org.freedesktop.Secret.Collection: Object does not exist at path \u{201c}/org/freedesktop/secrets/collection/login\u{201d}\n"
            ),
            Collection::Missing
        );
        assert!(matches!(
            parse_locked(false, "Connection timed out\n"),
            Collection::Unknown(w) if w == "Connection timed out"
        ));
    }

    /// `launchctl print gui/501/com.vgupta.tatami` on the home Mac
    /// (2026-11-24), trimmed: nested blocks have their own `state =`.
    const PRINT: &str = "gui/501/com.vgupta.tatami = {\n\tactive count = 4\n\tpath = /Users/u/Library/LaunchAgents/com.vgupta.tatami.plist\n\ttype = LaunchAgent\n\tstate = running\n\n\tprogram = /Users/u/.local/bin/tatamid\n\tpid = 7905\n\tendpoints = {\n\t\tstate = active\n\t\tpid = 1\n\t}\n\tjob state = running\n}\n";

    #[test]
    fn launchctl_prints() {
        assert_eq!(
            parse_launchctl_print(PRINT),
            Job {
                running: true,
                pid: Some(7905)
            }
        );
        let stopped = PRINT
            .replace("\tstate = running", "\tstate = not running")
            .replace("\tpid = 7905\n", "");
        assert_eq!(parse_launchctl_print(&stopped), Job::default());
    }

    #[test]
    fn ply_ls_windows() {
        let text = r#"[{"last_used":1,"live":true,"name":"claude-dev","tabs":[],"windows_open":2},{"live":false,"name":"editor","tabs":[],"windows_open":0},{"name":"old"}]"#;
        assert_eq!(
            parse_ply_ls(text),
            Some(vec![
                ("claude-dev".to_string(), 2),
                ("editor".to_string(), 0),
                ("old".to_string(), 0)
            ])
        );
        assert_eq!(parse_ply_ls("plyd is not running"), None);
    }

    #[test]
    fn boottimes_tccutil_and_applescript() {
        assert_eq!(
            parse_boottime("{ sec = 1795579782, usec = 972503 } Tue Nov 24 23:09:42 2026\n"),
            Some(1_795_579_782)
        );
        assert_eq!(parse_boottime("nothing"), None);
        assert_eq!(
            tccutil_result(
                true,
                "Successfully reset Accessibility approval status for com.dhishumb.pluck\n"
            ),
            Reset::Done
        );
        assert!(matches!(
            tccutil_result(false, "tccutil: No such bundle identifier \"com.vgupta.tatami\"\n"),
            Reset::Unchanged(why) if why.contains("No such bundle identifier")
        ));
        assert!(matches!(tccutil_result(true, ""), Reset::Unchanged(_)));
        assert_eq!(
            applescript_string("a \"b\" \\ c\nd"),
            "\"a \\\"b\\\" \\\\ c d\""
        );
    }

    #[test]
    fn a_bare_reset_is_refused() {
        assert!(tcc_reset_args("Accessibility", "").is_err());
        assert!(tcc_reset_args("Accessibility", "nodots").is_err());
        assert!(tcc_reset_args("Accessibility", "-h").is_err());
        assert!(tcc_reset_args("All", "com.vgupta.tatami").is_err());
        assert!(tcc_reset_args("Accessibility", "com.vgupta.tatami").is_ok());
    }

    #[test]
    fn process_listings() {
        let text = "47053 14-01:13:49 /Users/u/.local/bin/plyd\n 9259    02:50:48 /Users/u/.local/bin/kludge\n15690 46:13 /Applications/Pluck App.app/Contents/MacOS/pluck\nnot a line\n";
        let now = 1_795_559_749;
        assert_eq!(
            parse_ps(text, now),
            [
                Proc {
                    pid: 47053,
                    started: now - (14 * 86_400 + 3600 + 13 * 60 + 49),
                    exe: "/Users/u/.local/bin/plyd".to_string()
                },
                Proc {
                    pid: 9259,
                    started: now - (2 * 3600 + 50 * 60 + 48),
                    exe: "/Users/u/.local/bin/kludge".to_string()
                },
                Proc {
                    pid: 15690,
                    started: now - (46 * 60 + 13),
                    exe: "/Applications/Pluck App.app/Contents/MacOS/pluck".to_string()
                },
            ]
        );
    }

    #[test]
    fn identity_hashes() {
        let h = "D6A0FE2C00112233445566778899AABBCCDDEEFF";
        let text = format!(
            "  1) {h} \"klugutils-codesign\"\n  2) 0011223344556677889900112233445566778899 \"klugutils-codesign-old\"\n     2 valid identities found\n"
        );
        assert_eq!(
            identity_hash(&text, "klugutils-codesign").as_deref(),
            Some(h)
        );
        assert_eq!(identity_hash(&text, "nope"), None);
        // Two certificates with one name: no answer, so no grant.
        let twice =
            format!("{text}  3) 1111111111111111111111111111111111111111 \"klugutils-codesign\"\n");
        assert_eq!(identity_hash(&twice, "klugutils-codesign"), None);
    }

    #[test]
    fn ply_shell_answers() {
        let j = |running: bool, count: u64| {
            format!(
                "{{\"running\":{running},\"socket\":\"/h/.ply/run/sock\",\"before\":7,\"count\":{count},\"shells\":[]}}"
            )
        };
        assert_eq!(parse_ply_shells(&j(true, 2)), Some(true));
        assert_eq!(parse_ply_shells(&j(true, 0)), Some(false));
        assert_eq!(parse_ply_shells(&j(false, 0)), Some(false));
        assert_eq!(
            parse_ply_shells("plyd is 3.11.1 and this ply is 3.12.0"),
            None
        );
        assert_eq!(parse_ply_shells("{\"count\":0}"), None);
    }

    #[test]
    fn identity_listings() {
        let text = "\nPolicy: Code Signing\n  Matching identities\n  1) 0A1B2C \"ply-codesign\"\n  2) 3D4E5F \"old-codesign\" (CSSMERR_TP_NOT_TRUSTED)\n     2 identities found\n\n  Valid identities only\n  1) 0A1B2C \"ply-codesign\"\n     1 valid identities found\n";
        assert_eq!(
            parse_identities(text),
            [
                ("ply-codesign".to_string(), true),
                ("old-codesign".to_string(), false)
            ]
        );
        assert!(parse_identities("     0 identities found\n").is_empty());
    }

    #[test]
    fn codesign_outputs() {
        assert_eq!(
            parse_codesign("Identifier=kludge\nSignature size=1653\nAuthority=kludge-codesign\n"),
            "kludge-codesign"
        );
        assert_eq!(
            parse_codesign("Identifier=yoink-64ff\nSignature=adhoc\n"),
            "adhoc"
        );
        assert_eq!(
            parse_codesign("/x: code object is not signed at all\n"),
            "unsigned"
        );
    }
}
