//! The home directory is this user's alone: history, bookmarks, sessions, the config, the
//! log and Chromium's profile (cookies, local storage, the cache) under `cache/`.
//!
//! `main` sets the process umask to 077 first thing, so everything Ermine, Chromium and
//! the processes they start create is 0600 (directories 0700). What an older Ermine, an
//! editor or another program left with wider modes is tightened at every start
//! (`tighten`): group and other lose every bit, the owner's bits stay (a userscript in
//! `userscripts/` keeps its execute bit, so 0755 becomes 0700 and 0644 becomes 0600).
//! Symbolic links are neither changed nor followed.
//!
//! The home directory without `cache/` is a few dozen entries, walked at every start
//! before anything else. `cache/` is Chromium's profile: a fake one of 20,000 entries took
//! 0.6 s with every mode wide and 0.1 s with every mode right (`tests::timing`, dev
//! build), so it is walked on a thread of its own, once: `cache/.private` records that it
//! was, and since every process that writes there runs under the 077 umask the walk is
//! skipped from then on (only `cache/` itself is checked). Deleting the marker makes the
//! next start walk it again.

use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// What `tighten` found: entries looked at and entries whose mode it changed.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Tightened {
    pub seen: usize,
    pub changed: usize,
}

/// The umask Ermine was started with, for the programs it starts for the user.
static USER_UMASK: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0o022);

/// `umask(077)` for this process and the processes it starts (Chromium's helpers). The
/// programs started for the user (`:spawn`, userscripts, the editor, the file picker,
/// `open`) get the umask Ermine was started with back (`user_umask`, `process.rs`): what
/// they create outside Ermine's home directory is the user's business.
pub fn set_umask() {
    let old = unsafe { libc::umask(0o077) };
    // `mode_t` is u16 on macOS and u32 on Linux.
    #[allow(clippy::unnecessary_cast)]
    USER_UMASK.store(old as u32, std::sync::atomic::Ordering::Relaxed);
}

/// The umask Ermine was started with.
pub fn user_umask() -> libc::mode_t {
    USER_UMASK.load(std::sync::atomic::Ordering::Relaxed) as libc::mode_t
}

/// Take group and other permissions off `root` and everything below it, except the
/// subtrees in `skip` (relative to `root`). Errors on single entries (a file that went
/// away meanwhile) are skipped; only an unreadable `root` is an error.
pub fn tighten(root: &Path, skip: &[&str]) -> io::Result<Tightened> {
    let mut done = Tightened::default();
    let skip: Vec<PathBuf> = skip.iter().map(|s| root.join(s)).collect();
    fix(root, &std::fs::symlink_metadata(root)?, &mut done);
    let mut dirs = vec![root.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if skip.contains(&path) {
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            fix(&path, &meta, &mut done);
            if meta.is_dir() {
                dirs.push(path);
            }
        }
    }
    Ok(done)
}

/// One entry: files and directories lose group and other bits, links stay as they are.
fn fix(path: &Path, meta: &std::fs::Metadata, done: &mut Tightened) {
    done.seen += 1;
    if meta.file_type().is_symlink() {
        return;
    }
    let mode = meta.permissions().mode() & 0o7777;
    let want = if meta.is_dir() {
        // The owner must be able to list and enter it.
        (mode & 0o700) | 0o700
    } else {
        mode & 0o700
    };
    if want != mode && std::fs::set_permissions(path, std::fs::Permissions::from_mode(want)).is_ok()
    {
        done.changed += 1;
    }
}

/// `tighten` for the home directory at a start: everything but `cache/` now, `cache/`
/// (Chromium's profile, thousands of entries) on a thread of its own that ends when done.
pub fn tighten_home(home: &Path) {
    match tighten(home, &["cache"]) {
        Ok(t) if t.changed > 0 => {
            tracing::info!(
                seen = t.seen,
                changed = t.changed,
                "home directory: modes tightened"
            )
        }
        Ok(_) => {}
        Err(e) => tracing::warn!("home directory: modes not checked: {e}"),
    }
    tighten_in_background(home.join("cache"));
}

/// The marker of a `cache/` walked once (`tighten_in_background`).
const MARKER: &str = ".private";

fn tighten_in_background(dir: PathBuf) {
    let Ok(meta) = std::fs::symlink_metadata(&dir) else {
        return;
    };
    if dir.join(MARKER).exists() {
        fix(&dir, &meta, &mut Tightened::default());
        return;
    }
    let _ = std::thread::Builder::new()
        .name("ermine-modes".into())
        .spawn(move || {
            let start = std::time::Instant::now();
            match tighten(&dir, &[]) {
                Ok(t) => {
                    tracing::info!(
                        seen = t.seen,
                        changed = t.changed,
                        elapsed = ?start.elapsed(),
                        "cache: modes checked"
                    );
                    let _ = std::fs::write(
                        dir.join(MARKER),
                        "Ermine made every file here 0600 and every directory 0700.\n",
                    );
                }
                Err(e) => tracing::warn!("cache: modes not checked: {e}"),
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ermine-private-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn mode(p: &Path) -> u32 {
        std::fs::symlink_metadata(p).unwrap().permissions().mode() & 0o7777
    }

    fn set(p: &Path, m: u32) {
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
    }

    #[test]
    fn everything_becomes_the_owners_alone() {
        let home = scratch("home");
        set(&home, 0o755);
        for d in ["sessions", "cache/cef/default", "userscripts"] {
            std::fs::create_dir_all(home.join(d)).unwrap();
        }
        set(&home.join("sessions"), 0o755);
        set(&home.join("cache/cef"), 0o775);
        for (f, m) in [
            ("config.toml", 0o644),
            ("sessions/_autosave.toml", 0o644),
            ("cache/cef/default/Cookies", 0o644),
            ("cache/cef/cef.log", 0o666),
            ("userscripts/hello", 0o755),
            ("private.txt", 0o600),
            ("readonly", 0o444),
        ] {
            std::fs::write(home.join(f), "x").unwrap();
            set(&home.join(f), m);
        }
        // A link to a file outside: neither the link nor its target changes.
        let elsewhere = scratch("elsewhere");
        let outside = elsewhere.join("outside");
        std::fs::write(&outside, "y").unwrap();
        set(&outside, 0o644);
        std::os::unix::fs::symlink(&outside, home.join("sessions/link")).unwrap();
        let t = tighten(&home, &[]).unwrap();
        assert_eq!(mode(&home), 0o700);
        assert_eq!(mode(&home.join("sessions")), 0o700);
        assert_eq!(mode(&home.join("cache/cef")), 0o700);
        assert_eq!(mode(&home.join("config.toml")), 0o600);
        assert_eq!(mode(&home.join("sessions/_autosave.toml")), 0o600);
        assert_eq!(mode(&home.join("cache/cef/default/Cookies")), 0o600);
        assert_eq!(mode(&home.join("cache/cef/cef.log")), 0o600);
        assert_eq!(
            mode(&home.join("userscripts/hello")),
            0o700,
            "keeps its x bit"
        );
        assert_eq!(mode(&home.join("private.txt")), 0o600);
        assert_eq!(mode(&home.join("readonly")), 0o400);
        assert!(t.changed >= 9, "{t:?}");
        assert_eq!(mode(&outside), 0o644, "a link is not followed");
        assert_eq!(
            tighten(&home, &[]).unwrap().changed,
            0,
            "right already: nothing to do"
        );
        std::fs::remove_dir_all(&home).unwrap();
        std::fs::remove_dir_all(&elsewhere).unwrap();
    }

    #[test]
    fn a_skipped_subtree_is_left_alone() {
        let home = scratch("skip");
        std::fs::create_dir_all(home.join("cache")).unwrap();
        std::fs::write(home.join("cache/x"), "x").unwrap();
        set(&home.join("cache/x"), 0o644);
        std::fs::write(home.join("y"), "y").unwrap();
        set(&home.join("y"), 0o644);
        tighten(&home, &["cache"]).unwrap();
        assert_eq!(mode(&home.join("y")), 0o600);
        assert_eq!(mode(&home.join("cache/x")), 0o644);
        std::fs::remove_dir_all(&home).unwrap();
    }

    /// `cargo test -p ermine-app --release private::tests::timing -- --ignored --nocapture`:
    /// a fake profile of 20,000 files in 400 directories, wide modes and then right.
    #[test]
    #[ignore]
    fn timing() {
        let home = scratch("timing");
        for d in 0..400 {
            let dir = home.join(format!("cache/cef/default/Cache/Cache_Data/{d:03}"));
            std::fs::create_dir_all(&dir).unwrap();
            for f in 0..50 {
                let p = dir.join(format!("f{f:02}"));
                std::fs::write(&p, "0123456789").unwrap();
                set(&p, 0o644);
            }
        }
        let start = std::time::Instant::now();
        let first = tighten(&home, &[]).unwrap();
        let wide = start.elapsed();
        let start = std::time::Instant::now();
        let again = tighten(&home, &[]).unwrap();
        let right = start.elapsed();
        println!("wide modes: {first:?} in {wide:?}; right already: {again:?} in {right:?}");
        assert_eq!(again.changed, 0);
        std::fs::remove_dir_all(&home).unwrap();
    }
}
