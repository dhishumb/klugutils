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
    let dir = runtime_dir_path()?;
    std::fs::create_dir_all(&dir)?;
    restrict_to_owner(&dir)?;
    Ok(dir)
}

/// [`runtime_dir`]'s path, nothing created: what a probe (is a server
/// listening?) reads, so a CLI opener never makes `~/.kludge/run`.
pub fn runtime_dir_path() -> io::Result<PathBuf> {
    Ok(match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(base) if !base.is_empty() => PathBuf::from(base).join("kludge"),
        _ => dirs::home_dir()
            .ok_or_else(|| io::Error::other("no home directory"))?
            .join(".kludge")
            .join("run"),
    })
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

/// Whether `$KLUDGE_DB_PATH` puts the store outside `~/.kludge`.
pub fn db_overridden() -> bool {
    std::env::var_os("KLUDGE_DB_PATH").is_some_and(|p| !p.is_empty())
}

/// The home whose `~/.kludge` belongs to the store (the one-time import
/// of pre-v3.8 config files reads it): `None` when `$KLUDGE_DB_PATH`
/// puts the store elsewhere, so such a run never reads or moves files
/// in the real `~/.kludge`. Tests never read the real home either.
pub fn store_home() -> Option<PathBuf> {
    if cfg!(test) || db_overridden() {
        return None;
    }
    dirs::home_dir()
}

/// 7.0, on every start (the server, every CLI opener, the client): the
/// data dir owner-only - `0700` dirs, `0600` files - for what kludge
/// keeps there. The data dir is the store's directory: `~/.kludge`, or
/// `$KLUDGE_DB_PATH`'s parent, and then nothing in the real `~/.kludge`
/// is touched. Best effort: an error leaves a mode as it was.
pub fn tighten_data_dir() {
    let db = kludge_storage::default_db_path();
    tighten(&db, !db_overridden());
}

/// [`tighten_data_dir`] for the store at `db`: its directory and the
/// store's files (`kludge.db`, `-wal`, `-shm`, `.lock`, an
/// `.before-import-*` backup); with `default_layout` (`~/.kludge`) also
/// `server.log`, `server.json`, `dap.log`, `install.json`, and `run/`,
/// `models/`, `slm/`, `imported/` throughout (symlinks never followed).
pub(crate) fn tighten(db: &std::path::Path, default_layout: bool) {
    let Some(dir) = db.parent().filter(|d| !d.as_os_str().is_empty()) else {
        return;
    };
    set_mode(dir, 0o700);
    let Some(name) = db.file_name().map(|n| n.to_string_lossy().into_owned()) else {
        return;
    };
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let fname = e.file_name().to_string_lossy().into_owned();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        let path = e.path();
        if (fname.starts_with(&name) || fname.starts_with("db-key.age")) && ft.is_file() {
            // kludge.db, -wal, -shm, .lock, .enc-tmp, .before-import-*;
            // the recovery blob and its sidecar (7.1).
            set_mode(&path, 0o600);
        } else if default_layout {
            match fname.as_str() {
                "server.log" | "server.json" | "dap.log" | "install.json" if ft.is_file() => {
                    set_mode(&path, 0o600)
                }
                "run" | "models" | "slm" | "imported" if ft.is_dir() => tighten_tree(&path, 0),
                _ => {}
            }
        }
    }
}

fn tighten_tree(dir: &std::path::Path, depth: usize) {
    set_mode(dir, 0o700);
    if depth > 8 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() {
            tighten_tree(&e.path(), depth + 1);
        } else if ft.is_file() {
            set_mode(&e.path(), 0o600);
        }
    }
}

#[cfg(unix)]
fn set_mode(path: &std::path::Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(m) = std::fs::symlink_metadata(path)
        && m.permissions().mode() & 0o777 != mode
        && m.permissions().mode() & 0o077 != 0
    {
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
    }
}

#[cfg(not(unix))]
fn set_mode(_path: &std::path::Path, _mode: u32) {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn mode(p: &std::path::Path) -> u32 {
        std::fs::symlink_metadata(p).unwrap().permissions().mode() & 0o777
    }

    fn loose(p: &std::path::Path) {
        std::fs::set_permissions(
            p,
            std::fs::Permissions::from_mode(if p.is_dir() { 0o755 } else { 0o644 }),
        )
        .unwrap();
    }

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("kludge-paths-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn the_default_data_dir_is_tightened_throughout() {
        let home = scratch("default").join(".kludge");
        for d in ["run", "models/llm/m", "slm/data", "imported", "other"] {
            std::fs::create_dir_all(home.join(d)).unwrap();
        }
        for f in [
            "kludge.db",
            "kludge.db-wal",
            "kludge.db.lock",
            "server.log",
            "server.json",
            "models/llm/m/model.gguf",
            "imported/config.toml",
            "other/keep.txt",
        ] {
            std::fs::write(home.join(f), b"x").unwrap();
        }
        for p in [
            home.clone(),
            home.join("run"),
            home.join("models"),
            home.join("models/llm/m"),
            home.join("other"),
            home.join("kludge.db"),
            home.join("kludge.db-wal"),
            home.join("server.log"),
            home.join("models/llm/m/model.gguf"),
            home.join("imported/config.toml"),
            home.join("other/keep.txt"),
        ] {
            loose(&p);
        }
        tighten(&home.join("kludge.db"), true);
        assert_eq!(mode(&home), 0o700);
        for d in ["run", "models", "models/llm/m", "slm", "imported"] {
            assert_eq!(mode(&home.join(d)), 0o700, "{d}");
        }
        for f in [
            "kludge.db",
            "kludge.db-wal",
            "kludge.db.lock",
            "server.log",
            "server.json",
            "models/llm/m/model.gguf",
            "imported/config.toml",
        ] {
            assert_eq!(mode(&home.join(f)), 0o600, "{f}");
        }
        // Not kludge's: left alone.
        assert_eq!(mode(&home.join("other")), 0o755);
        assert_eq!(mode(&home.join("other/keep.txt")), 0o644);
        let _ = std::fs::remove_dir_all(home.parent().unwrap());
    }

    /// `$KLUDGE_DB_PATH` elsewhere: only the store's own dir and files
    /// change - a `.kludge` beside it (the real one, in life) is never
    /// touched.
    #[test]
    fn an_overridden_store_tightens_only_its_own_dir() {
        let root = scratch("override");
        let real = root.join("home").join(".kludge");
        std::fs::create_dir_all(real.join("run")).unwrap();
        std::fs::write(real.join("server.log"), b"x").unwrap();
        std::fs::write(real.join("kludge.db"), b"x").unwrap();
        let data = root.join("data");
        std::fs::create_dir_all(data.join("models")).unwrap();
        std::fs::write(data.join("kludge.db"), b"x").unwrap();
        std::fs::write(data.join("server.log"), b"x").unwrap();
        for p in [
            real.clone(),
            real.join("run"),
            real.join("server.log"),
            real.join("kludge.db"),
            data.clone(),
            data.join("models"),
            data.join("kludge.db"),
            data.join("server.log"),
        ] {
            loose(&p);
        }
        tighten(&data.join("kludge.db"), false);
        assert_eq!(mode(&data), 0o700);
        assert_eq!(mode(&data.join("kludge.db")), 0o600);
        // Not the store's: an overridden dir is not ~/.kludge.
        assert_eq!(mode(&data.join("models")), 0o755);
        assert_eq!(mode(&data.join("server.log")), 0o644);
        for p in [real.clone(), real.join("run")] {
            assert_eq!(mode(&p), 0o755, "{}", p.display());
        }
        for p in [real.join("server.log"), real.join("kludge.db")] {
            assert_eq!(mode(&p), 0o644, "{}", p.display());
        }
        let _ = std::fs::remove_dir_all(&root);
    }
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
