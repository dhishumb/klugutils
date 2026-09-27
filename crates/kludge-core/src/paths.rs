//! Where the daemon keeps its socket, lock and log.
//!
//! `$XDG_RUNTIME_DIR/kludge/` when the platform provides one, otherwise
//! `~/.kludge/run/`. macOS doesn't set `XDG_RUNTIME_DIR`, so in practice
//! that's the path you'll see there.

use std::io;
use std::path::PathBuf;

/// Directory holding the socket and the server metadata file.
///
/// Created on demand with `0700` so another user on a shared box can't
/// reach the socket — everything kludge holds (agent credentials, the
/// vault viewer, the whole filesystem via the explorer) is reachable
/// through an attached session.
pub fn runtime_dir() -> io::Result<PathBuf> {
    let dir = match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(base) if !base.is_empty() => PathBuf::from(base).join("kludge"),
        _ => dirs::home_dir()
            .ok_or_else(|| io::Error::other("no home directory"))?
            .join(".kludge")
            .join("run"),
    };
    std::fs::create_dir_all(&dir)?;
    restrict_to_owner(&dir)?;
    Ok(dir)
}

/// Longest path a Unix socket can live at.
///
/// `sockaddr_un.sun_path` is a fixed-size array — 104 bytes on
/// macOS/BSD, 108 on Linux — and one of those is the NUL terminator.
/// Exceeding it fails at `bind` with a famously unhelpful error, so we
/// check before we get there.
#[cfg(target_os = "linux")]
const SUN_PATH_MAX: usize = 108;
#[cfg(not(target_os = "linux"))]
const SUN_PATH_MAX: usize = 104;

/// The Unix socket clients connect to.
///
/// Fails early when the path is too long for a Unix socket rather than
/// letting `bind` do it: the daemon starts detached, so its `bind`
/// failure would land in the log while the user only sees the client
/// time out. A long `$HOME` or a long `XDG_RUNTIME_DIR` is enough to
/// trigger it.
pub fn socket_path() -> io::Result<PathBuf> {
    let path = runtime_dir()?.join("server.sock");
    let len = path.as_os_str().len();
    // +1 for the NUL terminator `bind` appends.
    if len + 1 > SUN_PATH_MAX {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "socket path is {len} bytes but a Unix socket allows at most {} - \
                 set XDG_RUNTIME_DIR to a shorter directory (e.g. XDG_RUNTIME_DIR=/tmp/kludge) \
                 and restart the server.\n  path: {}",
                SUN_PATH_MAX - 1,
                path.display()
            ),
        ));
    }
    Ok(path)
}

/// Metadata about the running server (pid, version). Written at start,
/// removed at shutdown, and used to tell "server is up" from "stale
/// socket left behind by a crash".
pub fn server_meta_path() -> io::Result<PathBuf> {
    Ok(runtime_dir()?.join("server.json"))
}

/// Where a daemonized server sends stdout/stderr. Panics and startup
/// failures land here — it's the first place to look when `kludge`
/// can't reach a server it just spawned.
pub fn server_log_path() -> io::Result<PathBuf> {
    Ok(dirs::home_dir()
        .ok_or_else(|| io::Error::other("no home directory"))?
        .join(".kludge")
        .join("server.log"))
}

#[cfg(unix)]
fn restrict_to_owner(path: &std::path::Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
}

#[cfg(not(unix))]
fn restrict_to_owner(_path: &std::path::Path) -> io::Result<()> {
    Ok(())
}
