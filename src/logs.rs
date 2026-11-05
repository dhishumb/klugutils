//! Log retention: `logs/issei.log` keeps one hour of lines, a day of
//! `ERROR` and panic lines, trimmed from the front in place on start
//! and every five minutes; any other file left in `logs/` goes after a
//! day. The one standard of the dhishumb tools (Tatami first). App
//! output is never written here: it lives in the Run tab's ring and on
//! a headless launch's stdout.

use std::{
    io::{Read, Seek, Write},
    path::Path,
    time::Duration,
};

use chrono::{DateTime, Utc};

pub const KEEP: Duration = Duration::from_secs(60 * 60);
pub const KEEP_ERRORS: Duration = Duration::from_secs(24 * 60 * 60);
pub const EVERY: Duration = Duration::from_secs(5 * 60);
pub const FILE: &str = "issei.log";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Trimmed {
    pub kept: usize,
    pub dropped: usize,
}

/// The timestamp a `tracing` line starts with (RFC 3339), if any. A
/// line without one continues the line before it.
fn stamp(line: &str) -> Option<DateTime<Utc>> {
    let first = line.split_whitespace().next()?;
    DateTime::parse_from_rfc3339(first)
        .ok()
        .map(|t| t.with_timezone(&Utc))
}

fn is_error(line: &str) -> bool {
    let head: String = line.chars().take(64).collect();
    head.contains("ERROR") || line.contains("panicked")
}

/// Which lines of `text` stay at `now`: each timestamped line with its
/// continuation lines, by its own age and kind.
pub fn keep(text: &str, now: DateTime<Utc>) -> (String, Trimmed) {
    let mut out = String::with_capacity(text.len());
    let mut t = Trimmed::default();
    let mut keeping = false;
    for line in text.split_inclusive('\n') {
        if let Some(at) = stamp(line) {
            let age = (now - at).to_std().unwrap_or_default();
            let limit = if is_error(line) { KEEP_ERRORS } else { KEEP };
            keeping = age <= limit;
        }
        if keeping {
            out.push_str(line);
            t.kept += 1;
        } else {
            t.dropped += 1;
        }
    }
    (out, t)
}

/// Trim `path` in place (the file stays the same inode, so a writer
/// that has it open in append mode keeps writing to it).
pub fn trim(path: &Path, now: DateTime<Utc>) -> std::io::Result<Trimmed> {
    let mut f = match std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
    {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Trimmed::default()),
        Err(e) => return Err(e),
    };
    let mut text = String::new();
    f.read_to_string(&mut text)?;
    let (kept, t) = keep(&text, now);
    if t.dropped > 0 {
        f.set_len(0)?;
        f.seek(std::io::SeekFrom::Start(0))?;
        f.write_all(kept.as_bytes())?;
    }
    Ok(t)
}

/// One pass over `dir`: trim [`FILE`], delete anything else older than
/// a day (a rotated or stray log). Errors are swallowed: retention
/// never stops issei.
pub fn sweep(dir: &Path) {
    let now = Utc::now();
    let _ = trim(&dir.join(FILE), now);
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        if e.file_name() == FILE {
            continue;
        }
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .map(|m| m.elapsed().unwrap_or_default() > KEEP_ERRORS)
            .unwrap_or(false);
        if old {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// [`sweep`] now and every [`EVERY`] on a background thread (the TUI;
/// a CLI call sweeps once on start and is gone before the next).
pub fn start_sweeper(dir: std::path::PathBuf) {
    sweep(&dir);
    std::thread::Builder::new()
        .name("log-retention".into())
        .spawn(move || {
            loop {
                std::thread::sleep(EVERY);
                sweep(&dir);
            }
        })
        .ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(now: DateTime<Utc>, ago_secs: i64, level: &str, msg: &str) -> String {
        let t = now - chrono::Duration::seconds(ago_secs);
        format!(
            "{}  {level} issei::x: {msg}\n",
            t.to_rfc3339_opts(chrono::SecondsFormat::Micros, true)
        )
    }

    #[test]
    fn an_hour_of_lines_a_day_of_errors_and_continuations_follow_their_line() {
        let now = Utc::now();
        let text = [
            at(now, 2 * 3600, "WARN", "old warn"),
            "    continuation of old warn\n".to_string(),
            at(now, 2 * 3600, "ERROR", "old error"),
            "    its continuation\n".to_string(),
            at(now, 25 * 3600, "ERROR", "ancient error"),
            at(now, 30 * 60, "WARN", "recent warn"),
            at(now, 30 * 60, "INFO", "thread 'main' panicked at x"),
            at(now, 2 * 3600, "INFO", "thread 'main' panicked at y"),
        ]
        .concat();
        let (kept, t) = keep(&text, now);
        assert_eq!((t.kept, t.dropped), (5, 3), "{kept}");
        assert!(!kept.contains("old warn"));
        assert!(kept.contains("old error") && kept.contains("its continuation"));
        assert!(!kept.contains("ancient error"));
        assert!(kept.contains("recent warn"));
        assert!(kept.contains("panicked at x") && kept.contains("panicked at y"));
        // Trim in place keeps the inode and the mode.
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join(FILE);
        std::fs::write(&p, &text).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600)).unwrap();
        let ino = std::fs::metadata(&p).unwrap().ino();
        let t2 = trim(&p, now).unwrap();
        assert_eq!(t2, t);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), kept);
        assert_eq!(std::fs::metadata(&p).unwrap().ino(), ino);
        assert_eq!(
            std::fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            trim(&p, now).unwrap(),
            Trimmed {
                kept: 5,
                dropped: 0
            }
        );
        assert_eq!(
            trim(&dir.path().join("none.log"), now).unwrap(),
            Trimmed::default()
        );
        // Other files: a stray old one goes, a fresh one stays.
        let stray = dir.path().join("issei.log.1");
        std::fs::write(&stray, "x").unwrap();
        let fresh = dir.path().join("other.log");
        std::fs::write(&fresh, "x").unwrap();
        let two_days = std::time::SystemTime::now() - Duration::from_secs(2 * 24 * 3600);
        std::fs::File::open(&stray)
            .unwrap()
            .set_modified(two_days)
            .unwrap();
        sweep(dir.path());
        assert!(!stray.exists());
        assert!(fresh.exists());
        assert!(p.exists());
    }
}
