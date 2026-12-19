//! Native debugging of a Python process (8.21): a Python app that
//! imports a Rust (pyo3 / maturin) or C extension is debugged by two
//! debuggers on the one process - debugpy for the Python frames and
//! `lldb-dap` for the native ones. debugpy cannot step into compiled
//! code; LLDB attached to the same interpreter can. While either has the
//! process stopped, the other is frozen.
//!
//! This module is what the editor and `kludge debug --native-check` share:
//!
//! - [`NativeConfig`]: the `debug` document's `[native]` table (`mode`,
//!   `install`, `adapter`).
//! - [`find_adapter`]: where `lldb-dap` is, in a fixed order, through an
//!   injected [`NativeHost`].
//! - [`permission`]: whether a debugger may attach **without any dialog**
//!   (macOS developer mode and its groups, Linux Yama `ptrace_scope`, a
//!   protected interpreter). Checked before every attach; a dialog is
//!   never risked.
//! - [`install_plan`] / [`InstallRun`]: getting `lldb-dap` with Homebrew
//!   (`brew install lldb`, never `sudo`, never a prompt) when it is missing.
//! - [`check`]: the one-line verdict (`--native-check`, Pluck's line).
//! - [`attach_config`]: the `lldb-dap` attach for a pid.
//!
//! Every user-facing sentence is here, so the three products say the same.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc as std_mpsc;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::config::{LaunchConfig, LaunchRequest, LaunchSource};

/// `[native] mode`: whether a Python app Issei marks native gets the
/// native debugger by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NativeMode {
    /// Attach `lldb-dap` to an app Issei marks native (`debug_ready`'s
    /// `native`); `<leader> d m` for any other debugpy app.
    #[default]
    Auto,
    /// Only `<leader> d m` attaches it.
    Off,
}

/// `[native] install`: what happens when no `lldb-dap` is found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InstallMode {
    /// `brew install lldb` the first time a native debug needs it.
    #[default]
    Auto,
    /// Say how; `<leader> d m` installs.
    Ask,
    /// Never install; say the command.
    Off,
}

/// The `debug` document's `[native]` table.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct NativeConfig {
    #[serde(default)]
    pub mode: NativeMode,
    #[serde(default)]
    pub install: InstallMode,
    /// A path (or a name on `PATH`) of `lldb-dap`, `lldb-vscode` or
    /// `codelldb`, or `connect://<host>:<port>` for an `lldb-dap
    /// --connection listen://<host>:<port>` already running. Empty: look.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adapter: Option<String>,
}

/// The platform, as far as attaching goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    Mac,
    Linux,
    Other,
}

impl Os {
    pub fn this() -> Self {
        if cfg!(target_os = "macos") {
            Os::Mac
        } else if cfg!(target_os = "linux") {
            Os::Linux
        } else {
            Os::Other
        }
    }
}

/// What the checks read from the machine. [`RealHost`] runs and reads the
/// real things; tests inject their own. Every method is cheap and never
/// raises a dialog (no `xcrun` without a developer directory: on a Mac
/// without the Command Line Tools `/usr/bin/xcrun` offers to install them
/// in a window).
pub trait NativeHost {
    fn os(&self) -> Os;
    /// `name` on the session's `PATH`.
    fn which(&self, name: &str) -> Option<PathBuf>;
    /// The session `PATH`'s directories (for `lldb-dap-18` and the like).
    fn path_dirs(&self) -> Vec<PathBuf>;
    fn is_file(&self, p: &Path) -> bool;
    /// macOS: the active developer directory (`xcode-select -p`), when
    /// there is one.
    fn developer_dir(&self) -> Option<PathBuf>;
    /// macOS: `xcrun -f <name>`; only asked when a developer dir exists.
    fn xcrun(&self, name: &str) -> Option<PathBuf>;
    /// macOS: `DevToolsSecurity -status`'s output; `None` when it did not
    /// run.
    fn devtools_status(&self) -> Option<String>;
    /// macOS: the user's groups (`id -Gn`).
    fn groups(&self) -> Vec<String>;
    /// Linux: `/proc/sys/kernel/yama/ptrace_scope`; `None` without Yama.
    fn ptrace_scope(&self) -> Option<u8>;
    /// Linux: whether this process has `CAP_SYS_PTRACE` (lldb-dap, its
    /// child, inherits it).
    fn has_cap_sys_ptrace(&self) -> bool;
    /// The executable `pid` runs, symlinks followed.
    fn exe_of(&self, pid: u32) -> Option<PathBuf>;
    fn home(&self) -> Option<PathBuf>;
    fn user(&self) -> String;
    /// `rustc --print sysroot` run in `cwd` (a `rust-toolchain.toml`
    /// there picks the toolchain) when `rustc` is on the session `PATH`;
    /// `None` otherwise. The default asks nothing.
    fn rustc_sysroot(&self, _cwd: &Path) -> Option<PathBuf> {
        None
    }
}

/// The real machine, with the session's `PATH`.
pub struct RealHost {
    pub path: String,
}

impl RealHost {
    /// The session env's `PATH` (`extra_env` over the process's).
    pub fn for_env(extra_env: &[(String, String)]) -> Self {
        Self {
            path: crate::manager::session_var(extra_env, "PATH").unwrap_or_default(),
        }
    }
}

/// A command's stdout when it ran and exited 0; stdin null, never a tty.
fn run_out(program: &str, args: &[&str]) -> Option<String> {
    let out = std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Test hook (debug builds only): `KLUDGE_NATIVE_<what>` replaces a probe,
/// so a scenario's kludge never depends on the machine it runs on.
fn test_override(what: &str) -> Option<String> {
    if cfg!(debug_assertions) {
        std::env::var(format!("KLUDGE_NATIVE_{what}")).ok()
    } else {
        None
    }
}

impl NativeHost for RealHost {
    fn os(&self) -> Os {
        match test_override("OS").as_deref() {
            Some("mac") => Os::Mac,
            Some("linux") => Os::Linux,
            Some(_) => Os::Other,
            None => Os::this(),
        }
    }

    fn which(&self, name: &str) -> Option<PathBuf> {
        crate::manager::which_in(&self.path, name)
    }

    fn path_dirs(&self) -> Vec<PathBuf> {
        self.path
            .split(':')
            .filter(|d| !d.is_empty())
            .map(PathBuf::from)
            .collect()
    }

    fn is_file(&self, p: &Path) -> bool {
        p.is_file()
    }

    fn developer_dir(&self) -> Option<PathBuf> {
        if let Some(d) = test_override("DEVELOPER_DIR") {
            return (!d.is_empty()).then(|| PathBuf::from(d));
        }
        // `xcode-select -p` answers with an error, never a window.
        let p = run_out("/usr/bin/xcode-select", &["-p"]).map(PathBuf::from)?;
        p.is_dir().then_some(p)
    }

    fn xcrun(&self, name: &str) -> Option<PathBuf> {
        self.developer_dir()?;
        run_out("/usr/bin/xcrun", &["-f", name])
            .map(PathBuf::from)
            .filter(|p| p.is_file())
    }

    fn devtools_status(&self) -> Option<String> {
        if let Some(s) = test_override("DEVTOOLS_STATUS") {
            return Some(s);
        }
        run_out("/usr/sbin/DevToolsSecurity", &["-status"])
    }

    fn groups(&self) -> Vec<String> {
        if let Some(s) = test_override("GROUPS") {
            return s.split_whitespace().map(String::from).collect();
        }
        run_out("/usr/bin/id", &["-Gn"])
            .map(|s| s.split_whitespace().map(String::from).collect())
            .unwrap_or_default()
    }

    fn ptrace_scope(&self) -> Option<u8> {
        if let Some(s) = test_override("PTRACE_SCOPE") {
            return s.trim().parse().ok();
        }
        std::fs::read_to_string("/proc/sys/kernel/yama/ptrace_scope")
            .ok()?
            .trim()
            .parse()
            .ok()
    }

    fn has_cap_sys_ptrace(&self) -> bool {
        let Ok(status) = std::fs::read_to_string("/proc/self/status") else {
            return false;
        };
        cap_eff_has_sys_ptrace(&status)
    }

    fn exe_of(&self, pid: u32) -> Option<PathBuf> {
        let raw = if Path::new("/proc").join(pid.to_string()).is_dir() {
            std::fs::read_link(format!("/proc/{pid}/exe")).ok()
        } else {
            run_out("/bin/ps", &["-o", "comm=", "-p", &pid.to_string()]).map(PathBuf::from)
        }?;
        Some(std::fs::canonicalize(&raw).unwrap_or(raw))
    }

    fn home(&self) -> Option<PathBuf> {
        dirs::home_dir()
    }

    fn user(&self) -> String {
        std::env::var("USER").unwrap_or_else(|_| "$USER".into())
    }

    fn rustc_sysroot(&self, cwd: &Path) -> Option<PathBuf> {
        let rustc = self.which("rustc")?;
        let mut cmd = std::process::Command::new(rustc);
        cmd.args(["--print", "sysroot"])
            .current_dir(cwd)
            .env("PATH", &self.path)
            // A toolchain file naming one not installed must not start a
            // download (rustup >= 1.28 reads this).
            .env("RUSTUP_AUTO_INSTALL", "0");
        let out = run_capped(cmd, SYSROOT_WAIT)?;
        let p = PathBuf::from(out);
        p.is_dir().then_some(p)
    }
}

/// How long `rustc --print sysroot` may take (rustup's proxy resolving a
/// toolchain); past it the formatters are skipped.
const SYSROOT_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// `cmd`'s stdout when it exits 0 within `wait`; stdin null, stderr
/// dropped, killed when late.
fn run_capped(mut cmd: std::process::Command, wait: std::time::Duration) -> Option<String> {
    use std::io::Read;
    let mut child = cmd
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let start = std::time::Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if start.elapsed() < wait => {
                std::thread::sleep(std::time::Duration::from_millis(20))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let mut out = String::new();
    child.stdout.take()?.read_to_string(&mut out).ok()?;
    status.success().then(|| out.trim().to_string())
}

/// rustc's LLDB formatters as lldb-dap `initCommands` (what `rust-lldb`
/// does): `lldb_lookup.py` imported, then `lldb_commands` sourced, from
/// `<sysroot>/lib/rustlib/etc`, so a `String`, a `Vec` or an `Option`
/// reads as its value. Empty when the files are not there, or a path
/// holds a quote or a line break (it could not be quoted for lldb).
pub fn rust_formatter_commands(sysroot: &Path, host: &dyn NativeHost) -> Vec<String> {
    let etc = sysroot.join("lib/rustlib/etc");
    let lookup = etc.join("lldb_lookup.py");
    let commands = etc.join("lldb_commands");
    let quotable = |p: &Path| {
        let s = p.to_string_lossy();
        (!s.contains(['"', '\n', '\r', '\\'])).then(|| s.into_owned())
    };
    let (Some(l), true) = (quotable(&lookup), host.is_file(&lookup)) else {
        return Vec::new();
    };
    let mut out = vec![format!("command script import \"{l}\"")];
    if let (Some(c), true) = (quotable(&commands), host.is_file(&commands)) {
        out.push(format!("command source -s 0 \"{c}\""));
    }
    out
}

/// `CapEff:` of a `/proc/<pid>/status` text holds bit 19 (`CAP_SYS_PTRACE`).
pub fn cap_eff_has_sys_ptrace(status: &str) -> bool {
    status
        .lines()
        .find_map(|l| l.strip_prefix("CapEff:"))
        .and_then(|v| u64::from_str_radix(v.trim(), 16).ok())
        .is_some_and(|caps| caps & (1 << 19) != 0)
}

/// Which native adapter was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Adapter {
    /// The program to run (stdio), or `connect://host:port`.
    pub program: String,
    /// `lldb-dap` (also `lldb-vscode`, the same protocol) or `codelldb`.
    pub kind: AdapterKind,
    /// Where it came from, for the console: `the debug config`, `PATH`,
    /// `the Command Line Tools`, `Homebrew's lldb`...
    pub from: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdapterKind {
    LldbDap,
    CodeLldb,
}

/// The Homebrew prefixes checked without running `brew`: the one the
/// `brew` on `PATH` lives in, then the stock ones (Apple silicon, Intel,
/// Linuxbrew system and user).
fn brew_prefixes(host: &dyn NativeHost) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(brew) = host.which("brew")
        && let Some(prefix) = brew.parent().and_then(Path::parent)
    {
        out.push(prefix.to_path_buf());
    }
    for p in ["/opt/homebrew", "/usr/local", "/home/linuxbrew/.linuxbrew"] {
        out.push(PathBuf::from(p));
    }
    if let Some(h) = host.home() {
        out.push(h.join(".linuxbrew"));
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|p| seen.insert(p.clone()));
    out
}

/// The highest `<base>-<N>` on the session `PATH` (Debian / apt.llvm.org
/// install `lldb-dap-18`, `lldb-vscode-14` and no plain name).
fn versioned(host: &dyn NativeHost, base: &str) -> Option<PathBuf> {
    let mut best: Option<(u32, PathBuf)> = None;
    for dir in host.path_dirs() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Some(n) = name
                .strip_prefix(base)
                .and_then(|r| r.strip_prefix('-'))
                .and_then(|v| v.parse::<u32>().ok())
            else {
                continue;
            };
            let p = dir.join(&name);
            if host.is_file(&p) && best.as_ref().is_none_or(|(b, _)| n > *b) {
                best = Some((n, p));
            }
        }
    }
    best.map(|(_, p)| p)
}

/// Find the native adapter, first hit wins:
/// 1. `[native] adapter` (a path, a name on `PATH`, or `connect://`);
/// 2. `lldb-dap` on `PATH`;
/// 3. macOS: the active developer directory's `usr/bin/lldb-dap` (the
///    Command Line Tools / Xcode), then `xcrun -f lldb-dap` - only when a
///    developer directory exists;
/// 4. Homebrew: `lldb` (keg-only on macOS: `<prefix>/opt/lldb/bin`;
///    linked on Linux: `<prefix>/bin`), then an `llvm` installed before
///    Homebrew split lldb out of it (`<prefix>/opt/llvm/bin`);
/// 5. `lldb-vscode` on `PATH`, then a versioned `lldb-dap-N` /
///    `lldb-vscode-N` (the highest N).
///
/// `Err` names what the configured adapter was when it is not there.
pub fn find_adapter(cfg: &NativeConfig, host: &dyn NativeHost) -> Result<Option<Adapter>, String> {
    let kind_of = |p: &str| {
        if Path::new(p)
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with("codelldb"))
        {
            AdapterKind::CodeLldb
        } else {
            AdapterKind::LldbDap
        }
    };
    if let Some(a) = cfg
        .adapter
        .as_deref()
        .map(str::trim)
        .filter(|a| !a.is_empty())
    {
        if a.starts_with("connect://") {
            return Ok(Some(Adapter {
                program: a.to_string(),
                kind: AdapterKind::LldbDap,
                from: "the debug config",
            }));
        }
        let p = if a.contains('/') {
            Some(PathBuf::from(a)).filter(|p| host.is_file(p))
        } else {
            host.which(a)
        };
        return match p {
            Some(p) => Ok(Some(Adapter {
                kind: kind_of(a),
                program: p.display().to_string(),
                from: "the debug config",
            })),
            None => Err(format!(
                "the debug config's [native] adapter `{a}` is not there"
            )),
        };
    }
    let found = |p: PathBuf, from: &'static str| {
        Ok(Some(Adapter {
            program: p.display().to_string(),
            kind: AdapterKind::LldbDap,
            from,
        }))
    };
    if let Some(p) = host.which("lldb-dap") {
        return found(p, "PATH");
    }
    if host.os() == Os::Mac
        && let Some(dev) = host.developer_dir()
    {
        for p in [
            dev.join("usr/bin/lldb-dap"),
            dev.join("Toolchains/XcodeDefault.xctoolchain/usr/bin/lldb-dap"),
        ] {
            if host.is_file(&p) {
                return found(p, "the Command Line Tools");
            }
        }
        if let Some(p) = host.xcrun("lldb-dap") {
            return found(p, "the Command Line Tools");
        }
    }
    for prefix in brew_prefixes(host) {
        for (rel, from) in [
            ("opt/lldb/bin/lldb-dap", "Homebrew's lldb"),
            ("bin/lldb-dap", "Homebrew's lldb"),
            ("opt/llvm/bin/lldb-dap", "Homebrew's llvm"),
        ] {
            let p = prefix.join(rel);
            if host.is_file(&p) {
                return found(p, from);
            }
        }
    }
    if let Some(p) = host.which("lldb-vscode") {
        return found(p, "PATH");
    }
    if let Some(p) = versioned(host, "lldb-dap").or_else(|| versioned(host, "lldb-vscode")) {
        return found(p, "PATH");
    }
    Ok(None)
}

/// Why a debugger may not attach now. Each has its one line ([`Self::line`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Blocked {
    /// macOS developer mode is off: an attach raises a password dialog.
    DeveloperMode,
    /// macOS: `DevToolsSecurity -status` gave no answer.
    DeveloperModeUnknown,
    /// macOS: developer mode is on but the user is in neither `admin` nor
    /// `_developer`, so an attach still asks.
    NotDeveloper(String),
    /// Linux: Yama's `ptrace_scope` stops attaching to a non-child.
    PtraceScope(u8),
    /// The interpreter is protected (SIP, or Apple-signed with the
    /// hardened runtime): no debugger may attach.
    Protected(PathBuf),
    /// Neither macOS nor Linux.
    Unsupported,
}

impl Blocked {
    pub fn line(&self) -> String {
        match self {
            Blocked::DeveloperMode => "rust debugging is off: run `sudo DevToolsSecurity -enable` once (macOS asks before a debugger may attach)".into(),
            Blocked::DeveloperModeUnknown => "rust debugging is off: `DevToolsSecurity -status` did not answer, so attaching could raise a password dialog".into(),
            Blocked::NotDeveloper(user) => format!(
                "rust debugging is off: macOS lets only admin or _developer users attach without asking - run `sudo dseditgroup -o edit -a {user} -t user _developer` once"
            ),
            Blocked::PtraceScope(3) => "rust debugging is off: kernel.yama.ptrace_scope is 3, which stops every attach until a reboot with it lower (sysctl kernel.yama.ptrace_scope=0 in /etc/sysctl.d)".into(),
            Blocked::PtraceScope(n) => format!(
                "rust debugging is off: kernel.yama.ptrace_scope is {n}, which stops a debugger attaching to a process it did not start - run `sudo sysctl kernel.yama.ptrace_scope=0` (or give lldb-dap CAP_SYS_PTRACE)"
            ),
            Blocked::Protected(p) => format!(
                "rust debugging is off for this app: its python ({}) is protected by macOS, so no debugger may attach - give the venv a python from uv, Homebrew or python.org",
                p.display()
            ),
            Blocked::Unsupported => "rust debugging is off: attaching a native debugger is supported on macOS and Linux only".into(),
        }
    }

    /// A short word for JSON: `developer-mode`, `ptrace-scope`...
    pub fn word(&self) -> &'static str {
        match self {
            Blocked::DeveloperMode | Blocked::DeveloperModeUnknown => "developer-mode",
            Blocked::NotDeveloper(_) => "developer-group",
            Blocked::PtraceScope(_) => "ptrace-scope",
            Blocked::Protected(_) => "protected-python",
            Blocked::Unsupported => "unsupported",
        }
    }
}

/// Whether macOS' `DevToolsSecurity -status` says developer mode is on.
pub fn devtools_enabled(status: &str) -> Option<bool> {
    let s = status.to_ascii_lowercase();
    if s.contains("disabled") {
        Some(false)
    } else if s.contains("enabled") {
        Some(true)
    } else {
        None
    }
}

/// An interpreter no debugger may attach to on macOS: under SIP's paths,
/// or Apple's own (the Command Line Tools' / Xcode's python3 is signed
/// with the hardened runtime and no `get-task-allow`).
pub fn protected_python(exe: &Path) -> bool {
    let s = exe.to_string_lossy();
    [
        "/usr/bin/",
        "/bin/",
        "/sbin/",
        "/usr/sbin/",
        "/usr/libexec/",
        "/System/",
    ]
    .iter()
    .any(|p| s.starts_with(p))
        || s.starts_with("/Library/Developer/CommandLineTools/")
        || (s.starts_with("/Applications/Xcode") && s.contains(".app/Contents/Developer/"))
}

/// Whether a debugger may attach to `pid` now without any dialog. Run
/// before every attach - right after an install too.
pub fn permission(host: &dyn NativeHost, pid: Option<u32>) -> Result<(), Blocked> {
    match host.os() {
        Os::Mac => {
            match host.devtools_status().as_deref().and_then(devtools_enabled) {
                Some(true) => {}
                Some(false) => return Err(Blocked::DeveloperMode),
                None => return Err(Blocked::DeveloperModeUnknown),
            }
            let groups = host.groups();
            if !groups.iter().any(|g| g == "admin" || g == "_developer") {
                return Err(Blocked::NotDeveloper(host.user()));
            }
            if let Some(exe) = pid.and_then(|p| host.exe_of(p))
                && protected_python(&exe)
            {
                return Err(Blocked::Protected(exe));
            }
            Ok(())
        }
        Os::Linux => match host.ptrace_scope() {
            Some(3) => Err(Blocked::PtraceScope(3)),
            Some(n) if n >= 1 && !host.has_cap_sys_ptrace() => Err(Blocked::PtraceScope(n)),
            _ => Ok(()),
        },
        Os::Other => Err(Blocked::Unsupported),
    }
}

/// How `lldb-dap` would be got.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallPlan {
    /// `<brew> install lldb`, non-interactive.
    Brew { brew: PathBuf },
    /// No Homebrew: the line saying what to run (never run here: on macOS
    /// `xcode-select --install` opens a window, on Linux it needs sudo).
    ByHand(String),
}

/// The formula with `bin/lldb-dap`: `lldb` (Homebrew split it out of
/// `llvm`; the llvm 23 bottle holds no lldb file). Keg-only on macOS
/// (`<prefix>/opt/lldb/bin`), linked on Linux.
pub const BREW_FORMULA: &str = "lldb";
/// What the install costs, said before it starts: the lldb bottle is
/// small, but it pulls llvm (formulae.brew.sh, Dec 2026: arm64 bottles
/// about 470 MB down, 1.9 GB installed).
pub const BREW_SIZE: &str = "about 470 MB download, 1.9 GB on disk with llvm";

/// The command a person runs by hand.
pub fn brew_command() -> String {
    format!("brew install {BREW_FORMULA}")
}

pub fn install_plan(host: &dyn NativeHost) -> InstallPlan {
    if let Some(brew) = host.which("brew").or_else(|| {
        brew_prefixes(host)
            .into_iter()
            .map(|p| p.join("bin/brew"))
            .find(|p| host.is_file(p))
    }) {
        return InstallPlan::Brew { brew };
    }
    InstallPlan::ByHand(match host.os() {
        Os::Mac => "rust debugging needs lldb-dap: run `xcode-select --install` (the Command Line Tools have it), or install Homebrew and run `brew install lldb`".into(),
        _ => "rust debugging needs lldb-dap: run `sudo apt install lldb` (Debian / Ubuntu; `sudo dnf install lldb` on Fedora), or install Homebrew and run `brew install lldb`".into(),
    })
}

/// The install's program, arguments and environment: stdin is null, it
/// runs in its own process group, Homebrew neither updates itself nor
/// asks anything (`NONINTERACTIVE`), nothing is `sudo`.
pub fn brew_install_argv(brew: &Path) -> (PathBuf, Vec<String>, Vec<(String, String)>) {
    (
        brew.to_path_buf(),
        vec!["install".into(), BREW_FORMULA.into()],
        vec![
            ("HOMEBREW_NO_AUTO_UPDATE".into(), "1".into()),
            ("HOMEBREW_NO_INSTALL_CLEANUP".into(), "1".into()),
            ("HOMEBREW_NO_ENV_HINTS".into(), "1".into()),
            ("HOMEBREW_NO_ANALYTICS".into(), "1".into()),
            ("NONINTERACTIVE".into(), "1".into()),
            ("CI".into(), "1".into()),
        ],
    )
}

/// The first line an install prints.
pub fn install_first_line() -> String {
    format!(
        "installing lldb-dap for rust debugging: {} (LLVM's debugger, {BREW_SIZE}; python debugging carries on; <leader> d m cancels)",
        brew_command()
    )
}

/// The verdict for the console, the status row, `--native-check` and
/// Pluck: ready, or why not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Ready(Adapter),
    /// `[native] mode = "off"`: only `<leader> d m` attaches.
    Off,
    Blocked(Blocked),
    /// Not found; installed by itself on first use.
    WillInstall,
    /// Not found; `<leader> d m` installs (`install = "ask"`).
    AskInstall,
    /// Not found and not installed by kludge: the line says how.
    NotInstalled(String),
    /// An earlier install failed or was cancelled (`<leader> d m` tries
    /// again).
    InstallFailed(String),
    /// The configured adapter is not there.
    BadConfig(String),
}

impl Verdict {
    pub fn ready(&self) -> bool {
        matches!(self, Verdict::Ready(_))
    }

    /// `ready`, `off`, `blocked`, `will-install`, `ask-install`,
    /// `not-installed`, `install-failed`, `bad-config`.
    pub fn state(&self) -> &'static str {
        match self {
            Verdict::Ready(_) => "ready",
            Verdict::Off => "off",
            Verdict::Blocked(_) => "blocked",
            Verdict::WillInstall => "will-install",
            Verdict::AskInstall => "ask-install",
            Verdict::NotInstalled(_) => "not-installed",
            Verdict::InstallFailed(_) => "install-failed",
            Verdict::BadConfig(_) => "bad-config",
        }
    }

    pub fn line(&self) -> String {
        match self {
            Verdict::Ready(a) => format!("rust debugging: ready ({} from {})", a.program, a.from),
            Verdict::Off => "rust debugging is off in the debug config ([native] mode = \"off\"); <leader> d m attaches it to the front app".into(),
            Verdict::Blocked(b) => b.line(),
            Verdict::WillInstall => format!(
                "rust debugging: lldb-dap will be installed on first debug ({})",
                brew_command()
            ),
            Verdict::AskInstall => format!(
                "rust debugging needs lldb-dap: <leader> d m installs it ({}, {BREW_SIZE})",
                brew_command()
            ),
            Verdict::NotInstalled(line) | Verdict::InstallFailed(line) | Verdict::BadConfig(line) => {
                line.clone()
            }
        }
    }

    /// The command that gets the adapter, when Homebrew would.
    pub fn install(&self) -> Option<String> {
        matches!(
            self,
            Verdict::WillInstall | Verdict::AskInstall | Verdict::InstallFailed(_)
        )
        .then(brew_command)
    }
}

/// The verdict before an attach (`pid` the interpreter, when known):
/// the permission first (nothing may pop a dialog), then the adapter, then
/// how it would be installed. `failed` is a remembered failed install.
pub fn check(
    cfg: &NativeConfig,
    host: &dyn NativeHost,
    pid: Option<u32>,
    failed: Option<&str>,
) -> Verdict {
    if let Err(b) = permission(host, pid) {
        return Verdict::Blocked(b);
    }
    match find_adapter(cfg, host) {
        Err(line) => Verdict::BadConfig(line),
        Ok(Some(a)) => Verdict::Ready(a),
        Ok(None) => match install_plan(host) {
            InstallPlan::ByHand(line) => Verdict::NotInstalled(line),
            InstallPlan::Brew { .. } => match (failed, cfg.install) {
                (Some(why), _) => Verdict::InstallFailed(why.to_string()),
                (None, InstallMode::Auto) => Verdict::WillInstall,
                (None, InstallMode::Ask) => Verdict::AskInstall,
                (None, InstallMode::Off) => Verdict::NotInstalled(format!(
                    "rust debugging needs lldb-dap: run `{}` (the debug config's [native] install is off)",
                    brew_command()
                )),
            },
        },
    }
}

/// The `lldb-dap` attach to `pid`. `connect://host:port` as the adapter
/// connects to an `lldb-dap --connection listen://...` already running.
/// `init` ([`rust_formatter_commands`]) goes in lldb-dap's
/// `initCommands`; CodeLLDB loads its own formatters and gets none.
pub fn attach_config(
    name: String,
    adapter: &Adapter,
    pid: u32,
    cwd: String,
    init: &[String],
) -> LaunchConfig {
    let mut extra: HashMap<String, toml::Value> = HashMap::new();
    extra.insert("pid".into(), toml::Value::Integer(pid.into()));
    let kind = match adapter.kind {
        AdapterKind::LldbDap => "lldb-dap",
        AdapterKind::CodeLldb => "codelldb",
    };
    if adapter.kind == AdapterKind::CodeLldb {
        extra.insert(
            "sourceLanguages".into(),
            toml::Value::Array(vec![toml::Value::String("rust".into())]),
        );
    } else if !init.is_empty() {
        extra.insert(
            "initCommands".into(),
            toml::Value::Array(init.iter().cloned().map(toml::Value::String).collect()),
        );
    }
    // The found program runs as is (stdio); `connect://` is connected to
    // (`manager::direct_connect_addr`).
    let (adapter_command, adapter_args) = (Some(adapter.program.clone()), Some(Vec::new()));
    LaunchConfig {
        name,
        adapter: kind.into(),
        program: String::new(),
        request: LaunchRequest::Attach,
        args: Vec::new(),
        cwd: Some(cwd),
        env: HashMap::new(),
        extra,
        adapter_command,
        adapter_args,
        pre_launch: None,
        extra_env: Vec::new(),
        source: LaunchSource::Document,
    }
}

/// The extensions whose breakpoints go to the native debugger.
pub fn is_native_source(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|e| e.to_str()),
        Some("rs" | "c" | "cc" | "cpp" | "cxx" | "h" | "hh" | "hpp" | "m" | "mm")
    )
}

/// The line said once when the extension carries no debug info.
pub fn no_symbols_line(module: &str) -> String {
    format!(
        "rust: {module} was built without debug symbols - run `maturin develop` (not --release), or set [profile.release] debug = true, then restart the app"
    )
}

/// What one module event of lldb-dap says about symbols: `Some(false)`
/// when it loaded without them (`symbolStatus` "Symbols not found."),
/// `Some(true)` with them, `None` when it does not say.
pub fn module_has_symbols(symbol_status: Option<&str>) -> Option<bool> {
    let s = symbol_status?.to_ascii_lowercase();
    if s.contains("not found") || s.contains("no symbols") {
        Some(false)
    } else if s.contains("loaded") {
        Some(true)
    } else {
        None
    }
}

/// An install in flight: `brew install lldb` as a child in its own
/// process group, its output lines on a channel, cancellable.
pub struct InstallRun {
    pid: u32,
    lines: std_mpsc::Receiver<InstallMsg>,
    cancelled: Arc<Mutex<bool>>,
}

/// What an install reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallMsg {
    Line(String),
    /// It ended: `Ok` installed, `Err` the line saying what to run by hand.
    Done(Result<(), String>),
}

impl InstallRun {
    /// Start `program args` with `env` (stdin null, own process group,
    /// output merged into lines). `Err` when it could not start.
    pub fn start(
        program: &Path,
        args: &[String],
        env: &[(String, String)],
        path: &str,
    ) -> Result<Self, String> {
        use std::io::BufRead;
        #[cfg(unix)]
        use std::os::unix::process::CommandExt;
        let mut cmd = std::process::Command::new(program);
        cmd.args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        if !path.is_empty() {
            cmd.env("PATH", path);
        }
        // Nothing may ask: no tty for sudo's or git's prompts either.
        cmd.env_remove("SUDO_ASKPASS");
        cmd.env("GIT_TERMINAL_PROMPT", "0");
        for (k, v) in env {
            cmd.env(k, v);
        }
        #[cfg(unix)]
        cmd.process_group(0);
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("{}: {e}", program.display()))?;
        let pid = child.id();
        let (tx, rx) = std_mpsc::channel();
        let cancelled = Arc::new(Mutex::new(false));
        let readers: Vec<_> = [
            child
                .stdout
                .take()
                .map(|s| Box::new(s) as Box<dyn std::io::Read + Send>),
            child
                .stderr
                .take()
                .map(|s| Box::new(s) as Box<dyn std::io::Read + Send>),
        ]
        .into_iter()
        .flatten()
        .map(|r| {
            let tx = tx.clone();
            std::thread::spawn(move || {
                for line in std::io::BufReader::new(r).lines().map_while(Result::ok) {
                    let _ = tx.send(InstallMsg::Line(line));
                }
            })
        })
        .collect();
        let was_cancelled = cancelled.clone();
        let shown = format!("{} {}", program.display(), args.join(" "));
        std::thread::Builder::new()
            .name("kludge-native-install".into())
            .spawn(move || {
                let status = child.wait();
                for r in readers {
                    let _ = r.join();
                }
                let cancelled = *was_cancelled.lock().unwrap_or_else(|e| e.into_inner());
                let done = match status {
                    Ok(s) if s.success() && !cancelled => Ok(()),
                    _ if cancelled => Err(format!(
                        "lldb-dap install cancelled: run `{}` by hand, then <leader> d m",
                        brew_command()
                    )),
                    Ok(s) => Err(format!(
                        "lldb-dap install failed ({shown}: {s}): run `{}` by hand, then <leader> d m",
                        brew_command()
                    )),
                    Err(e) => Err(format!(
                        "lldb-dap install failed ({e}): run `{}` by hand, then <leader> d m",
                        brew_command()
                    )),
                };
                let _ = tx.send(InstallMsg::Done(done));
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            pid,
            lines: rx,
            cancelled,
        })
    }

    /// What arrived since the last call.
    pub fn drain(&self) -> Vec<InstallMsg> {
        self.lines.try_iter().collect()
    }

    /// The child's pid (its process group).
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Stop it: SIGTERM to its process group, SIGKILL 3 s later if it is
    /// still there. `Done(Err(cancelled))` follows.
    pub fn cancel(&self) {
        *self.cancelled.lock().unwrap_or_else(|e| e.into_inner()) = true;
        #[cfg(unix)]
        {
            let pg = self.pid as libc::pid_t;
            // SAFETY: signalling a process group this run created.
            unsafe {
                libc::kill(-pg, libc::SIGTERM);
            }
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(3));
                // SAFETY: as above; ESRCH once it is gone.
                unsafe {
                    libc::kill(-pg, libc::SIGKILL);
                }
            });
        }
    }
}

impl Drop for InstallRun {
    /// An install whose owner went (the session ended) is stopped, never
    /// left running unseen.
    fn drop(&mut self) {
        let done = self
            .lines
            .try_iter()
            .any(|m| matches!(m, InstallMsg::Done(_)));
        if !done {
            self.cancel();
        }
    }
}

#[cfg(test)]
#[path = "native_tests.rs"]
mod tests;
