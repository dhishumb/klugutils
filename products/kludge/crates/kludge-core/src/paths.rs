//! Where the daemon keeps its socket, lock and log.
//!
//! `$XDG_RUNTIME_DIR/kludge/` when the platform provides one, otherwise
//! `run/` in the data dir. macOS doesn't set `XDG_RUNTIME_DIR`, so in
//! practice that's the path you'll see there.
//!
//! The data dir (klug-paths, `kludge_storage::default_data_dir`):
//! `~/.klugutils/data/kludge`, whether or not it exists yet (`klug
//! migrate`, or `scripts/install.sh --migrate`, renames `~/.kludge` there).
//! `~/.kludge` is never looked at to decide where the files are; a machine
//! whose files were never moved gets one line naming it
//! (`legacy_store::unmigrated_line`). The socket, the log, `install.json`,
//! `models/`, `slm/`, `dap/` and the store all live in it.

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
/// listening?) reads, so a CLI opener never makes `<data dir>/run`.
/// `$XDG_RUNTIME_DIR/kludge` (a non-empty value), else `run/` in the data
/// dir (klug-paths' `run_dir`).
pub fn runtime_dir_path() -> io::Result<PathBuf> {
    klug_paths::run_dir(klug_paths::Product::Kludge)
        .ok_or_else(|| io::Error::other("no home directory"))
}

/// The data dir: `~/.klugutils/data/kludge`, whether or not it exists
/// (klug-paths' `data_dir`). Not moved by `$KLUDGE_DB_PATH`, which moves
/// only the store.
pub fn data_dir() -> io::Result<PathBuf> {
    klug_paths::data_dir(klug_paths::Product::Kludge)
        .ok_or_else(|| io::Error::other("no home directory"))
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
    Ok(data_dir()?.join("server.log"))
}

/// Whether `$KLUDGE_DB_PATH` puts the store outside the data dir.
pub fn db_overridden() -> bool {
    std::env::var_os("KLUDGE_DB_PATH").is_some_and(|p| !p.is_empty())
}

/// The data dir that belongs to the store (the one-time import of
/// pre-v3.8 config files reads it, and 8.8.0's `data_move` rewrites the
/// config's paths into it after a move): `None` when `$KLUDGE_DB_PATH`
/// puts the store elsewhere, so such a run never reads or moves files in
/// the real data dir. Tests never read the real one either.
pub fn store_data_dir() -> Option<PathBuf> {
    if cfg!(test) || db_overridden() {
        return None;
    }
    Some(kludge_storage::default_data_dir())
}

/// 7.0, on every start (the server, every CLI opener, the client): the
/// data dir owner-only - `0700` dirs, `0600` files. The data dir is the
/// store's directory: `~/.kludge` (8.8.0: or `~/.klugutils/data/kludge`),
/// where (7.1.1) every entry is tightened,
/// or `$KLUDGE_DB_PATH`'s parent, and then only the store's own files and
/// nothing in the real `~/.kludge`. `deep` (the daemon's and standalone's
/// start) walks `~/.kludge` to the bottom; otherwise (a CLI opener, the
/// client, `__complete`) only its top-level entries - a `0700` dir already
/// shuts what is under it, and the walk costs ~14 ms over a 5,000-file
/// venv (`measure_tighten_walk`). Best effort: an error leaves a mode as
/// it was.
pub fn tighten_data_dir(deep: bool) {
    let db = kludge_storage::default_db_path();
    tighten(
        &db,
        !db_overridden(),
        if deep { TIGHTEN_MAX_DEPTH } else { 0 },
    );
}

/// [`tighten_data_dir`] for the store at `db`. With `default_layout`
/// (`~/.kludge`) the whole directory, recursively (7.1.1: older entries -
/// a pre-v2 `db/`, config backups, `dap/`, `draft.log` - stayed `0644` /
/// `0755` under a `0700` dir): every directory `0700`, every regular file
/// `0600` - an owner execute bit kept (`dap/python`'s venv scripts), so
/// `0755` -> `0700` - only entries the current uid owns (a foreign one is
/// skipped with what is under it), symlinks never followed, an entry
/// already owner-only left alone (no write: `models/`' multi-GB files cost
/// one `lstat`). Without it (`$KLUDGE_DB_PATH`) only the directory and the
/// store's files (`kludge.db`, `-wal`, `-shm`, `.lock`, an
/// `.before-import-*` backup, the recovery blob).
pub(crate) fn tighten(db: &std::path::Path, default_layout: bool, max_depth: usize) {
    let Some(dir) = db.parent().filter(|d| !d.as_os_str().is_empty()) else {
        return;
    };
    // The data dir itself may be a symlink to where the user keeps it:
    // that target is the data dir, so it is followed (only here).
    if let Ok(m) = std::fs::metadata(dir) {
        tighten_entry(dir, &m);
    }
    if default_layout {
        tighten_tree(dir, 0, max_depth);
        return;
    }
    let Some(name) = db.file_name().map(|n| n.to_string_lossy().into_owned()) else {
        return;
    };
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let fname = e.file_name().to_string_lossy().into_owned();
        if !(fname.starts_with(&name) || fname.starts_with("db-key.age")) {
            continue;
        }
        // kludge.db, -wal, -shm, .lock, .enc-tmp, .before-import-*; the
        // recovery blob and its sidecar (7.1).
        if let Ok(m) = e.metadata()
            && m.file_type().is_file()
        {
            tighten_entry(&e.path(), &m);
        }
    }
}

/// How deep a deep [`tighten_tree`] goes: no symlink is followed, so
/// there is no cycle - this only bounds the recursion.
pub(crate) const TIGHTEN_MAX_DEPTH: usize = 64;

/// Tighten `dir`'s entries; below them while `depth < max_depth`.
fn tighten_tree(dir: &std::path::Path, depth: usize, max_depth: usize) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        // `DirEntry::metadata` is an `lstat`: a symlink is itself.
        let Ok(m) = e.metadata() else { continue };
        let ft = m.file_type();
        if ft.is_symlink() || !owned_by_me(&m) {
            continue;
        }
        let path = e.path();
        if ft.is_dir() {
            // Tightened before it is read: a dir the owner cannot list
            // gets its owner bits back first.
            tighten_entry(&path, &m);
            if depth < max_depth {
                tighten_tree(&path, depth + 1, max_depth);
            }
        } else if ft.is_file() {
            tighten_entry(&path, &m);
        }
    }
}

/// The owner-only mode for an entry now `mode`: group and other bits
/// dropped, the owner's `rwx` (a dir) or `rw` (a file) set, a file's
/// owner execute bit kept; `None` when it is owner-only already.
pub(crate) fn owner_only(mode: u32, is_dir: bool) -> Option<u32> {
    if mode & 0o077 == 0 {
        return None;
    }
    Some((mode & 0o700) | if is_dir { 0o700 } else { 0o600 })
}

#[cfg(unix)]
fn owned_by_me(m: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: geteuid has no preconditions.
    m.uid() == unsafe { libc::geteuid() }
}

#[cfg(not(unix))]
fn owned_by_me(_m: &std::fs::Metadata) -> bool {
    false
}

#[cfg(unix)]
fn tighten_entry(path: &std::path::Path, m: &std::fs::Metadata) {
    use std::os::unix::fs::PermissionsExt;
    if !owned_by_me(m) {
        return;
    }
    if let Some(mode) = owner_only(m.permissions().mode() & 0o7777, m.is_dir()) {
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
    }
}

#[cfg(not(unix))]
fn tighten_entry(_path: &std::path::Path, _m: &std::fs::Metadata) {}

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
        tighten(&home.join("kludge.db"), true, TIGHTEN_MAX_DEPTH);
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
        // 7.1.1: an entry of no fixed name is tightened too.
        assert_eq!(mode(&home.join("other")), 0o700);
        assert_eq!(mode(&home.join("other/keep.txt")), 0o600);
        let _ = std::fs::remove_dir_all(home.parent().unwrap());
    }

    /// 7.1.1: every entry under `~/.kludge`, at any depth, the names the
    /// 7.1.0 install left loose included; an owner execute bit kept; a
    /// symlink - in the tree, to a file or a dir outside it - never
    /// followed, so its target keeps its mode; an owner-only entry
    /// untouched.
    #[test]
    fn every_entry_is_tightened_and_a_symlink_target_outside_keeps_its_mode() {
        let root = scratch("walk");
        let home = root.join(".kludge");
        for d in [
            "agents.example",
            "dap/python/bin",
            "dap/js-debug/src",
            "db/blobs",
            "routing.example/a/b/c",
            "rules.example",
        ] {
            std::fs::create_dir_all(home.join(d)).unwrap();
        }
        let files = [
            "kludge.db",
            "config.default.v1.4.0.toml",
            "config.toml.bak.20260510-123330",
            "draft.log",
            "examples.README.md",
            "db/conf",
            "db/db",
            "db/blobs/1",
            "dap/js-debug/src/dapDebugServer.js",
            "routing.example/a/b/c/deep.toml",
            "agents.example/claude.toml",
        ];
        for f in files {
            std::fs::write(home.join(f), b"x").unwrap();
        }
        std::fs::write(home.join("dap/python/bin/pip"), b"#!/bin/sh\n").unwrap();
        let outside = root.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("target.txt"), b"x").unwrap();
        std::os::unix::fs::symlink(outside.join("target.txt"), home.join("rules.example/link"))
            .unwrap();
        std::os::unix::fs::symlink(&outside, home.join("dap/outside-dir")).unwrap();
        // Already owner-only: a read-only file stays read-only.
        std::fs::write(home.join("sealed"), b"x").unwrap();
        std::fs::set_permissions(home.join("sealed"), std::fs::Permissions::from_mode(0o400))
            .unwrap();
        let set = |p: &std::path::Path, m: u32| {
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap()
        };
        for d in [
            "",
            "agents.example",
            "dap",
            "dap/python",
            "dap/python/bin",
            "dap/js-debug",
            "dap/js-debug/src",
            "db",
            "db/blobs",
            "routing.example",
            "routing.example/a",
            "routing.example/a/b",
            "routing.example/a/b/c",
            "rules.example",
        ] {
            set(&home.join(d), 0o755);
        }
        for f in files {
            set(&home.join(f), 0o644);
        }
        set(&home.join("dap/python/bin/pip"), 0o755);
        set(&outside, 0o755);
        set(&outside.join("target.txt"), 0o644);

        tighten(&home.join("kludge.db"), true, TIGHTEN_MAX_DEPTH);

        assert_eq!(mode(&home), 0o700);
        for d in [
            "agents.example",
            "dap",
            "dap/python",
            "dap/python/bin",
            "dap/js-debug/src",
            "db",
            "db/blobs",
            "routing.example/a/b/c",
            "rules.example",
        ] {
            assert_eq!(mode(&home.join(d)), 0o700, "{d}");
        }
        for f in files {
            assert_eq!(mode(&home.join(f)), 0o600, "{f}");
        }
        assert_eq!(
            mode(&home.join("dap/python/bin/pip")),
            0o700,
            "owner x kept"
        );
        assert_eq!(mode(&home.join("sealed")), 0o400, "owner-only: untouched");
        // Outside the tree, reached only through symlinks: unchanged.
        assert_eq!(mode(&outside), 0o755);
        assert_eq!(mode(&outside.join("target.txt")), 0o644);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A CLI opener's start (not deep): every top-level entry, nothing
    /// under a directory - the `0700` dir already shuts it.
    #[test]
    fn a_shallow_start_tightens_the_top_level_only() {
        let home = scratch("shallow").join(".kludge");
        std::fs::create_dir_all(home.join("db/blobs")).unwrap();
        std::fs::write(home.join("draft.log"), b"x").unwrap();
        std::fs::write(home.join("db/conf"), b"x").unwrap();
        for p in [
            home.clone(),
            home.join("db"),
            home.join("db/blobs"),
            home.join("draft.log"),
            home.join("db/conf"),
        ] {
            loose(&p);
        }
        tighten(&home.join("kludge.db"), true, 0);
        assert_eq!(mode(&home), 0o700);
        assert_eq!(mode(&home.join("db")), 0o700);
        assert_eq!(mode(&home.join("draft.log")), 0o600);
        assert_eq!(mode(&home.join("db/blobs")), 0o755, "not walked");
        assert_eq!(mode(&home.join("db/conf")), 0o644, "not walked");
        let _ = std::fs::remove_dir_all(home.parent().unwrap());
    }

    #[test]
    fn owner_only_drops_group_and_other_and_keeps_owner_execute() {
        assert_eq!(owner_only(0o644, false), Some(0o600));
        assert_eq!(owner_only(0o755, false), Some(0o700));
        assert_eq!(owner_only(0o755, true), Some(0o700));
        assert_eq!(owner_only(0o444, false), Some(0o600));
        assert_eq!(owner_only(0o4755, false), Some(0o700), "setuid dropped");
        assert_eq!(owner_only(0o600, false), None);
        assert_eq!(owner_only(0o400, false), None);
        assert_eq!(owner_only(0o700, true), None);
    }

    /// The cost of a start's walk once everything is tight: one `lstat`
    /// per entry, no write. Run alone: `cargo test -p kludge-core --bin
    /// kludge --release measure_tighten_walk -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn measure_tighten_walk() {
        let home = scratch("measure").join(".kludge");
        let mut n = 0;
        for d in 0..50 {
            let dir = home.join(format!("dap/python/lib/site-packages/pkg{d}/sub"));
            std::fs::create_dir_all(&dir).unwrap();
            for f in 0..100 {
                std::fs::write(dir.join(format!("m{f}.py")), b"x").unwrap();
                n += 1;
            }
        }
        std::fs::write(home.join("kludge.db"), b"x").unwrap();
        let t = std::time::Instant::now();
        tighten(&home.join("kludge.db"), true, TIGHTEN_MAX_DEPTH);
        let first = t.elapsed();
        let mut runs = Vec::new();
        for _ in 0..20 {
            let t = std::time::Instant::now();
            tighten(&home.join("kludge.db"), true, TIGHTEN_MAX_DEPTH);
            runs.push(t.elapsed());
        }
        runs.sort();
        println!(
            "tighten walk, {n} files + {} dirs: first (chmod) {first:?}, then median {:?}, p95 {:?}",
            50 * 2 + 4,
            runs[runs.len() / 2],
            runs[runs.len() * 95 / 100]
        );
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
        tighten(&data.join("kludge.db"), false, TIGHTEN_MAX_DEPTH);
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
