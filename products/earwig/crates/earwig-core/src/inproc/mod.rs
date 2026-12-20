//! Seeing inside programs earwig starts, without root.
//!
//! When earwig starts a program (`earwig run`, "Restart under earwig",
//! [`crate::Session::launch_with`]), it gives that program, and only it,
//! two helpers through its environment:
//!
//! - **The interposer** (`DYLD_INSERT_LIBRARIES`): a small library that
//!   copies the bytes of the program's TCP connections to earwig as the
//!   program reads and writes them (see [`proto`]). earwig decodes them
//!   like captured packets: requests on the app's **own** port and plain
//!   HTTP calls it makes become ordinary Traffic flows
//!   ([`crate::Flow::in_process`]), each with a connection row. Bounded
//!   and non-blocking: when earwig cannot keep up, messages are dropped
//!   and counted (the decoder sees a gap), never queued in the program.
//!   macOS ignores the variable for programs it protects (`/usr/bin`,
//!   `/bin/sh`, ...), setuid programs and hardened-runtime programs
//!   without the `allow-dyld-environment-variables` entitlement;
//!   [`dyld_policy`] tells in advance and the session's
//!   [`crate::InProcessStatus`] says so. HTTPS stays encrypted (the
//!   library sees TLS records; use the proxy for those contents).
//! - **The Python agent** (`PYTHONPATH`): a `sitecustomize` that runs any
//!   existing `sitecustomize` first and then connects a standard-library
//!   agent. Idle it is one blocked thread. On request it samples every
//!   thread's Python stack ([`crate::profile::python`]) and takes
//!   `tracemalloc` snapshots ([`crate::PyHeap`]). It also restores the
//!   interposer for a Python started through `/bin/sh` or `/usr/bin/env`
//!   (which drop `DYLD_*` variables) by starting the interpreter again,
//!   once, before any of the program's code runs.
//!
//! Both are inert when earwig is gone. Variables earwig sets:
//! [`ENV_SOCKET`], [`ENV_DYLIB`], `DYLD_INSERT_LIBRARIES`, [`ENV_AGENT`],
//! [`ENV_PROJECT_ROOT`], `PYTHONPATH`. Helpers are written once per
//! version to [`helpers_dir`]; the sockets live in a private directory
//! per session.

mod macho;
pub mod proto;

pub(crate) mod agent;
pub(crate) mod receiver;

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub use macho::{
    DyldPolicy, Signature, dyld_policy, is_protected_path, parse_signature, read_signature,
    resolve_program,
};

/// The interposer's socket (a unix datagram socket earwig reads).
pub const ENV_SOCKET: &str = "EARWIG_IP_SOCK";
/// The interposer library's path (the Python agent uses it to restore
/// `DYLD_INSERT_LIBRARIES`).
pub const ENV_DYLIB: &str = "EARWIG_IP_DYLIB";
/// The Python agent's socket (a unix stream socket earwig listens on).
pub const ENV_AGENT: &str = "EARWIG_AGENT_SOCK";
/// The project folder, so the agent can tell the app's code from
/// libraries.
pub const ENV_PROJECT_ROOT: &str = "EARWIG_PROJECT_ROOT";
/// Set by the agent when it restarted the interpreter (loop guard).
pub const ENV_REEXEC: &str = "EARWIG_IP_REEXEC";

/// File name of the interposer library.
pub const DYLIB_NAME: &str = "libearwig_interpose.dylib";
/// Directory names holding the Python agent (any earwig version's), for
/// cleaning stale entries out of `PYTHONPATH`.
const AGENT_DIR_NAME: &str = "python";

#[cfg(earwig_interposer)]
static DYLIB: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/libearwig_interpose.dylib"));
#[cfg(not(earwig_interposer))]
static DYLIB: &[u8] = &[];

static SITECUSTOMIZE: &str = include_str!("../../agent/sitecustomize.py");
static AGENT: &str = include_str!("../../agent/earwig_agent.py");

/// What earwig loads into a program it starts.
///
/// **Off by default** in the SDK: a program an embedding app launches runs
/// as it would without earwig, and nothing is written to disk for it.
/// Opt in with [`InProcessOptions::ON`] (what the `earwig` app and CLI
/// use), or set the fields. The interposer also needs a build with the
/// `interpose` feature (off by default in `earwig-core`; it needs the
/// system's clang); without it `traffic` reports "unavailable" and the
/// Python agent still works.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InProcessOptions {
    /// Load the interposer (requests and responses on the app's own
    /// connections).
    pub traffic: bool,
    /// Put the Python agent on `PYTHONPATH` (Python functions and
    /// memory).
    pub python: bool,
    /// Where to write the helpers; `None`: [`helpers_dir`].
    pub helpers_dir: Option<PathBuf>,
}

impl Default for InProcessOptions {
    /// [`InProcessOptions::OFF`]: an embedder opts in.
    fn default() -> Self {
        InProcessOptions::OFF
    }
}

impl InProcessOptions {
    /// Neither helper (the default).
    pub const OFF: InProcessOptions = InProcessOptions {
        traffic: false,
        python: false,
        helpers_dir: None,
    };

    /// Both helpers, written to [`helpers_dir`]: what `earwig run`,
    /// restart and the window's "Run a command" use.
    pub const ON: InProcessOptions = InProcessOptions {
        traffic: true,
        python: true,
        helpers_dir: None,
    };

    pub fn any(&self) -> bool {
        self.traffic || self.python
    }
}

/// The first line a Python agent sends.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct AgentHello {
    pub pid: u32,
    pub ppid: u32,
    /// `3.13.5`.
    pub python: String,
    /// `cpython`, `pypy`.
    pub implementation: String,
    pub executable: String,
    pub argv: Vec<String>,
    pub cwd: String,
    pub prefix: String,
    pub base_prefix: String,
    /// The interposer is loaded in this process too.
    pub interposer: bool,
}

/// Does this build carry the interposer? (cargo feature `interpose`, on
/// by default, macOS only.)
pub fn interposer_built() -> bool {
    !DYLIB.is_empty()
}

/// Where helpers are written: `<state dir>/helpers/<version>-<hash>`
/// (the state dir is `$EARWIG_STATE_DIR`, else earwig's data directory).
pub fn helpers_dir() -> PathBuf {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in DYLIB
        .iter()
        .chain(SITECUSTOMIZE.as_bytes())
        .chain(AGENT.as_bytes())
    {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    crate::proxy::shared::state_dir()
        .join("helpers")
        .join(format!("{}-{h:016x}", env!("CARGO_PKG_VERSION")))
}

/// How long another build's helpers folder may sit unused before
/// [`prune_helpers`] removes it: a day, as everything earwig keeps.
pub const HELPERS_UNUSED: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

/// Removes the folders next to `current` (other builds' helpers under
/// `helpers/`) whose last change is older than `unused`. A program started
/// by that build has its library loaded already; at worst a later restart
/// of it runs without the Python agent. `current` and anything that is not
/// a plain folder are left alone. Returns how many went. Never fails.
pub fn prune_helpers(current: &Path, unused: std::time::Duration) -> usize {
    let Some(root) = current.parent() else {
        return 0;
    };
    let Ok(rd) = std::fs::read_dir(root) else {
        return 0;
    };
    let now = std::time::SystemTime::now();
    let mut n = 0;
    for e in rd.flatten() {
        let p = e.path();
        if p == current {
            continue;
        }
        let Ok(md) = p.symlink_metadata() else {
            continue;
        };
        let old = md
            .modified()
            .ok()
            .and_then(|m| now.duration_since(m).ok())
            .is_some_and(|age| age >= unused);
        if md.is_dir() && old && std::fs::remove_dir_all(&p).is_ok() {
            n += 1;
        }
    }
    n
}

/// Write `bytes` to `path` unless it already holds exactly them
/// (atomically: a temporary file renamed into place).
fn write_once(path: &Path, bytes: &[u8], mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if std::fs::read(path).is_ok_and(|have| have == bytes) {
        return Ok(());
    }
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    std::fs::write(&tmp, bytes)?;
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode))?;
    std::fs::rename(&tmp, path)
}

fn private_dir(d: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(d)
}

/// The interposer library, written to [`helpers_dir`] on first use.
pub fn interposer_path() -> Result<PathBuf, String> {
    interposer_in(&helpers_dir())
}

/// The interposer library, written to `dir` on first use.
pub fn interposer_in(dir: &Path) -> Result<PathBuf, String> {
    if !interposer_built() && cfg!(target_os = "linux") {
        return Err(
            "not available on Linux (the interposer is a macOS library): use packet capture, the tap or the HTTPS proxy".into(),
        );
    }
    if !interposer_built() {
        return Err(
            "this build of earwig has no interposer (cargo feature `interpose`, macOS only)".into(),
        );
    }
    private_dir(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let p = dir.join(DYLIB_NAME);
    write_once(&p, DYLIB, 0o755).map_err(|e| format!("cannot write {}: {e}", p.display()))?;
    Ok(p)
}

/// The directory to put first on `PYTHONPATH` (its `sitecustomize.py`
/// and `earwig_agent.py`), written on first use.
pub fn python_agent_dir() -> Result<PathBuf, String> {
    python_agent_in(&helpers_dir())
}

/// [`python_agent_dir`] under `dir` instead of [`helpers_dir`].
pub fn python_agent_in(dir: &Path) -> Result<PathBuf, String> {
    let dir = dir.join(AGENT_DIR_NAME);
    private_dir(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    for (name, text) in [
        ("sitecustomize.py", SITECUSTOMIZE),
        ("earwig_agent.py", AGENT),
    ] {
        let p = dir.join(name);
        write_once(&p, text.as_bytes(), 0o644)
            .map_err(|e| format!("cannot write {}: {e}", p.display()))?;
    }
    Ok(dir)
}

/// The helpers and sockets prepared for one launch.
#[derive(Clone, Debug, Default)]
pub(crate) struct Prepared {
    /// The private directory holding the sockets.
    pub dir: Option<PathBuf>,
    pub ip_sock: Option<PathBuf>,
    pub dylib: Option<PathBuf>,
    pub agent_sock: Option<PathBuf>,
    pub agent_dir: Option<PathBuf>,
    pub project_root: Option<PathBuf>,
}

/// A fresh private directory for one session's sockets. Unix socket
/// paths are short (104 bytes), so it goes in the temporary directory,
/// or `/tmp` when that is too long.
pub(crate) fn socket_dir() -> std::io::Result<PathBuf> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let name = format!(
        "earwig-{}-{}-{}",
        std::process::id(),
        crate::model::now_ms() % 1_000_000_000,
        N.fetch_add(1, Ordering::Relaxed)
    );
    let mut base = std::env::temp_dir();
    if base.join(&name).join("agent.sock").as_os_str().len() > 100 {
        base = PathBuf::from("/tmp");
    }
    let d = base.join(name);
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().mode(0o700).create(&d)?;
    Ok(d)
}

/// Is this `PYTHONPATH` / `DYLD_INSERT_LIBRARIES` entry one of earwig's
/// (from this or an earlier earwig run that started the program)?
fn is_earwig_entry(entry: &str) -> bool {
    let p = Path::new(entry);
    let in_helpers = p
        .ancestors()
        .any(|a| a.file_name().is_some_and(|n| n == "helpers"));
    p.file_name().is_some_and(|n| n == DYLIB_NAME)
        || (in_helpers && p.file_name().is_some_and(|n| n == AGENT_DIR_NAME))
        || p.join("earwig_agent.py").is_file()
}

/// `list` (colon-separated) without earwig's entries, with `first` in
/// front.
fn path_list(first: Option<&Path>, list: Option<&str>) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    if let Some(f) = first {
        parts.push(f.to_string_lossy().into_owned());
    }
    for e in list.unwrap_or("").split(':') {
        if !e.is_empty() && !is_earwig_entry(e) {
            parts.push(e.to_string());
        }
    }
    (!parts.is_empty()).then(|| parts.join(":"))
}

impl Prepared {
    /// The variables to set and to remove for the program, given its
    /// environment (`get`), so earwig's entries are never doubled or
    /// left over from an earlier run.
    pub(crate) fn env(
        &self,
        get: &dyn Fn(&str) -> Option<String>,
    ) -> (Vec<(String, String)>, Vec<String>) {
        let mut set = Vec::new();
        let mut unset = vec![ENV_REEXEC.to_string()];
        let dyld = path_list(
            self.dylib.as_deref(),
            get("DYLD_INSERT_LIBRARIES").as_deref(),
        );
        match dyld {
            Some(v) => set.push(("DYLD_INSERT_LIBRARIES".to_string(), v)),
            None => unset.push("DYLD_INSERT_LIBRARIES".to_string()),
        }
        match (&self.ip_sock, &self.dylib) {
            (Some(s), Some(d)) => {
                set.push((ENV_SOCKET.into(), s.to_string_lossy().into_owned()));
                set.push((ENV_DYLIB.into(), d.to_string_lossy().into_owned()));
            }
            _ => {
                unset.push(ENV_SOCKET.into());
                unset.push(ENV_DYLIB.into());
            }
        }
        let pp = path_list(self.agent_dir.as_deref(), get("PYTHONPATH").as_deref());
        match pp {
            Some(v) => set.push(("PYTHONPATH".to_string(), v)),
            None => unset.push("PYTHONPATH".to_string()),
        }
        match &self.agent_sock {
            Some(s) => set.push((ENV_AGENT.into(), s.to_string_lossy().into_owned())),
            None => unset.push(ENV_AGENT.into()),
        }
        match &self.project_root {
            Some(r) if self.agent_sock.is_some() => {
                set.push((ENV_PROJECT_ROOT.into(), r.to_string_lossy().into_owned()))
            }
            _ => unset.push(ENV_PROJECT_ROOT.into()),
        }
        // Only what was really there is removed.
        unset.retain(|k| get(k).is_some());
        (set, unset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The SDK starts programs as they are unless the embedder opts in;
    /// nothing is written for them.
    #[test]
    fn off_by_default_and_nothing_is_written() {
        assert_eq!(InProcessOptions::default(), InProcessOptions::OFF);
        assert!(!crate::SessionOptions::default().in_process.any());
        let on = InProcessOptions::ON;
        assert!(on.any() && on.traffic && on.python);
        let dir = std::env::temp_dir().join(format!(
            "earwig-inproc-off-{}-{}",
            std::process::id(),
            crate::model::now_ms()
        ));
        let opts = crate::SessionOptions {
            connections: false,
            capture: false,
            in_process: InProcessOptions {
                helpers_dir: Some(dir.join("helpers")),
                ..InProcessOptions::OFF
            },
            ..Default::default()
        };
        let s = crate::Session::launch_with(&["/bin/sh", "-c", "printenv"], opts).unwrap();
        let rx = s.subscribe();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut env = Vec::new();
        while std::time::Instant::now() < until {
            match rx.recv_timeout(std::time::Duration::from_millis(100)) {
                Ok(e) => match e.event {
                    crate::Event::Log(l) => env.push(l.message),
                    crate::Event::Exited(_) => break,
                    _ => {}
                },
                Err(_) if !s.is_running() => break,
                Err(_) => {}
            }
        }
        assert!(!env.is_empty());
        assert!(
            env.iter()
                .all(|l| !l.contains(ENV_SOCKET) && !l.contains(ENV_AGENT)),
            "{env:?}"
        );
        assert!(!dir.exists(), "helpers written for an OFF launch");
    }

    #[test]
    fn env_merges_and_cleans_old_entries() {
        let p = Prepared {
            dir: None,
            ip_sock: Some("/t/ip.sock".into()),
            dylib: Some("/h/helpers/0.1.0-a/libearwig_interpose.dylib".into()),
            agent_sock: Some("/t/agent.sock".into()),
            agent_dir: Some("/h/helpers/0.1.0-a/python".into()),
            project_root: Some("/src/app".into()),
        };
        let old = |k: &str| match k {
            "DYLD_INSERT_LIBRARIES" => {
                Some("/old/helpers/0.0.9-b/libearwig_interpose.dylib:/x/libother.dylib".into())
            }
            "PYTHONPATH" => Some("/old/helpers/0.0.9-b/python:/src/app/lib".into()),
            "EARWIG_IP_REEXEC" => Some("123".into()),
            _ => None,
        };
        let (set, unset) = p.env(&old);
        let get = |k: &str| set.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        assert_eq!(
            get("DYLD_INSERT_LIBRARIES"),
            Some("/h/helpers/0.1.0-a/libearwig_interpose.dylib:/x/libother.dylib")
        );
        assert_eq!(
            get("PYTHONPATH"),
            Some("/h/helpers/0.1.0-a/python:/src/app/lib")
        );
        assert_eq!(get(ENV_SOCKET), Some("/t/ip.sock"));
        assert_eq!(get(ENV_PROJECT_ROOT), Some("/src/app"));
        assert_eq!(unset, vec![ENV_REEXEC.to_string()]);

        // Opted out: earwig's leftovers go, the user's entries stay.
        let off = Prepared::default();
        let (set, unset) = off.env(&old);
        assert_eq!(
            set,
            vec![
                (
                    "DYLD_INSERT_LIBRARIES".to_string(),
                    "/x/libother.dylib".to_string()
                ),
                ("PYTHONPATH".to_string(), "/src/app/lib".to_string())
            ]
        );
        assert_eq!(unset, vec![ENV_REEXEC.to_string()]);
        let (set, unset) = off.env(&|_| None);
        assert!(set.is_empty() && unset.is_empty());
    }

    #[test]
    fn other_builds_helpers_go_after_a_day_unused() {
        let root = std::env::temp_dir().join(format!(
            "earwig-helpers-prune-{}-{}",
            std::process::id(),
            crate::model::now_ms()
        ));
        let current = root.join("0.2.0-aaaa");
        let other = root.join("0.1.0-bbbb");
        let link = root.join("a-link");
        std::fs::create_dir_all(&current).unwrap();
        std::fs::create_dir_all(other.join("python")).unwrap();
        std::fs::write(root.join("a-file"), "x").unwrap();
        std::os::unix::fs::symlink(&current, &link).unwrap();
        // Used within the day: kept.
        assert_eq!(prune_helpers(&current, HELPERS_UNUSED), 0);
        assert!(other.exists());
        // Unused for longer than the limit (zero here): only the other
        // build's folder goes; the current one, files and links stay.
        assert_eq!(prune_helpers(&current, std::time::Duration::ZERO), 1);
        assert!(!other.exists());
        assert!(current.exists() && root.join("a-file").exists());
        assert!(link.symlink_metadata().is_ok());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn helpers_are_written_once_and_found() {
        let base = std::env::temp_dir().join(format!("earwig-helpers-{}", std::process::id()));
        let dir = python_agent_in(&base).unwrap();
        assert!(dir.join("sitecustomize.py").is_file());
        assert!(dir.join("earwig_agent.py").is_file());
        if interposer_built() {
            let p = interposer_in(&base).unwrap();
            assert_eq!(std::fs::read(&p).unwrap(), DYLIB);
            // Again: same file, untouched.
            let m1 = std::fs::metadata(&p).unwrap().modified().unwrap();
            assert_eq!(interposer_in(&base).unwrap(), p);
            assert_eq!(std::fs::metadata(&p).unwrap().modified().unwrap(), m1);
        }
        let _ = std::fs::remove_dir_all(&base);
    }
}
