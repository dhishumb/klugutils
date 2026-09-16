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

/// The Unix socket clients connect to.
pub fn socket_path() -> io::Result<PathBuf> {
    Ok(runtime_dir()?.join("server.sock"))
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
