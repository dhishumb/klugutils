//! The log files on disk: `ermine.log` (Ermine's own log once detached from a terminal,
//! or wherever a launcher sends stderr inside the home directory) and Chromium's
//! `cache/cef/cef.log`. Both keep the last hour, errors and panics the last day
//! (`ermine_core::logtrim`), trimmed in place at the start and every 5 minutes; rotated
//! copies (`ermine.log.1`, `cef.log.old`) are deleted.
//!
//! In place works because every writer appends: Chromium opens its log with `"a"`, and
//! `append_stdio` turns `O_APPEND` on for a stderr that is a file (a shell's `>` opens
//! without it), so a write after a trim lands at the new end instead of past a hole. A
//! line written between the read and the rewrite is lost; a few lines an hour at worst.

use ermine_core::logtrim::{self, Clock};
use std::path::{Path, PathBuf};

/// The two logs of a home directory.
pub fn paths(home: &Path) -> [PathBuf; 2] {
    [
        home.join("ermine.log"),
        home.join("cache").join("cef").join("cef.log"),
    ]
}

/// Set `O_APPEND` on stdout and stderr when they are regular files.
pub fn append_stdio() {
    for fd in [1, 2] {
        unsafe {
            let mut st: libc::stat = std::mem::zeroed();
            if libc::fstat(fd, &mut st) != 0 || (st.st_mode & libc::S_IFMT) != libc::S_IFREG {
                continue;
            }
            let flags = libc::fcntl(fd, libc::F_GETFL);
            if flags >= 0 && flags & libc::O_APPEND == 0 {
                libc::fcntl(fd, libc::F_SETFL, flags | libc::O_APPEND);
            }
        }
    }
}

/// Now, with the local time zone's offset (Chromium stamps its lines in local time).
pub fn clock() -> Clock {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let t = now as libc::time_t;
    let utc_offset = if unsafe { libc::localtime_r(&t, &mut tm) }.is_null() {
        0
    } else {
        tm.tm_gmtoff as i64
    };
    Clock { now, utc_offset }
}

/// Trim one log in place; the bytes dropped (0 when nothing changed or there is no log).
pub fn trim(path: &Path, clock: Clock) -> std::io::Result<usize> {
    use std::io::Write;
    let body = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(e),
    };
    let Some(kept) = logtrim::trim(&body, clock) else {
        return Ok(0);
    };
    let mut f = std::fs::OpenOptions::new().write(true).open(path)?;
    f.set_len(0)?;
    f.write_all(&kept)?;
    Ok(body.len().saturating_sub(kept.len()))
}

/// Rotated or old copies of the two logs (`ermine.log.1`, `ermine.log.old`, `cef.log.2`).
fn old_copies(home: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for log in paths(home) {
        let (Some(dir), Some(name)) = (log.parent(), log.file_name()) else {
            continue;
        };
        let prefix = format!("{}.", name.to_string_lossy());
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for e in entries.flatten() {
            if e.file_name().to_string_lossy().starts_with(&prefix)
                && e.file_type().is_ok_and(|t| t.is_file())
            {
                out.push(e.path());
            }
        }
    }
    out
}

/// Trim both logs and delete their old copies. Returns the bytes dropped.
pub fn trim_all(home: &Path) -> usize {
    let clock = clock();
    let mut dropped = 0;
    for path in paths(home) {
        match trim(&path, clock) {
            Ok(n) => dropped += n,
            Err(e) => tracing::warn!("log not trimmed ({}): {e}", path.display()),
        }
    }
    for old in old_copies(home) {
        let _ = std::fs::remove_file(old);
    }
    dropped
}

/// `trim_all` on a thread that ends when done (the 5-minute trim of a running Ermine).
pub fn trim_in_background(home: PathBuf) {
    let _ = std::thread::Builder::new()
        .name("ermine-logtrim".into())
        .spawn(move || {
            let n = trim_all(&home);
            if n > 0 {
                tracing::debug!(bytes = n, "logs: dropped old lines");
            }
        });
}

/// A panic as a stamped `ERROR panic: …` line first, so the log keeps it a day; its
/// message and the backtrace (with `RUST_BACKTRACE`) follow as continuation lines. Both
/// are redacted like every log line: Rust's default hook, which this replaces, writes the
/// message to stderr as it is.
pub fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        tracing::error!("panic: {info}");
        let bt = std::backtrace::Backtrace::capture();
        if bt.status() == std::backtrace::BacktraceStatus::Captured {
            let text = bt.to_string();
            let mut err = std::io::stderr().lock();
            for line in text.lines() {
                use std::io::Write;
                let _ = writeln!(err, "{}", ermine_core::redact::text(line));
            }
        }
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trims_in_place_and_deletes_old_copies() {
        let home = std::env::temp_dir().join(format!("ermine-logfiles-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join("cache/cef")).unwrap();
        let clock = Clock {
            now: 1_793_894_400, // 2026-11-05T16:00:00Z
            utc_offset: 0,
        };
        let [log, cef] = paths(&home);
        std::fs::write(
            &log,
            "2026-11-05T10:00:00.000000Z  INFO old\n2026-11-05T15:30:00.000000Z  INFO new\n",
        )
        .unwrap();
        std::fs::write(
            &cef,
            "[1:1:1105/155000.000000:WARNING:a.cc(1)] 'https://a.example/?t=SECRET'\n",
        )
        .unwrap();
        for old in ["ermine.log.1", "ermine.log.old", "cache/cef/cef.log.old"] {
            std::fs::write(home.join(old), "x").unwrap();
        }
        std::fs::write(home.join("config.toml.old"), "mine").unwrap();
        // A writer that appends, as Chromium and a stderr with `append_stdio` do.
        let mut w = std::fs::OpenOptions::new().append(true).open(&log).unwrap();
        assert!(trim(&log, clock).unwrap() > 0);
        trim(&cef, clock).unwrap();
        use std::io::Write;
        w.write_all(b"2026-11-05T16:00:01.000000Z  INFO after\n")
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            "2026-11-05T15:30:00.000000Z  INFO new\n2026-11-05T16:00:01.000000Z  INFO after\n"
        );
        assert!(!std::fs::read_to_string(&cef).unwrap().contains("SECRET"));
        for old in old_copies(&home) {
            std::fs::remove_file(old).unwrap();
        }
        assert!(
            !home.join("ermine.log.1").exists() && !home.join("cache/cef/cef.log.old").exists()
        );
        assert!(
            home.join("config.toml.old").exists(),
            "not a log: left alone"
        );
        std::fs::remove_dir_all(&home).unwrap();
    }
}
