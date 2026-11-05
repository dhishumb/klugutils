//! The log files kludge writes (7.1): `~/.kludge/server.log`, `dap.log`,
//! `draft.log`. One line format, one lock, one retention rule - the
//! owner's for every product (Tatami 1.3.4 shipped it first; this matches
//! it):
//!
//! - **Every line starts with a UTC timestamp** ([`stamp`]:
//!   `2026-11-05T15:00:00.123456Z`, optionally inside `[ ]` as the DAP
//!   trace writes it), then a level field (` INFO`, ` WARN`, `ERROR`) -
//!   [`line`]. A line with no timestamp belongs to the stamped line before
//!   it: a record is one stamped line plus the unstamped lines after it
//!   (a panic's message and backtrace, a multi-line error).
//! - **Retention** ([`trim`], pure over the text and the time): a record
//!   older than [`KEEP`] (one hour) is dropped; one whose level field is
//!   `ERROR` (the DAP trace's `!! error` too) or whose text contains
//!   `panicked at ` is kept [`KEEP_ERRORS`] (24 hours). A line that only
//!   mentions "ERROR" in its message keeps the one-hour rule. Unstamped
//!   lines at the very start (no record to belong to) and garbage go; a
//!   last line still being written (no newline yet) stays.
//! - **In place** ([`trim_file`]): read, compute, then truncate and write
//!   the same inode, all under the exclusive `flock` every writer takes
//!   for its append ([`append`], [`write_locked`]) - so an open `O_APPEND`
//!   handle (the daemon's stderr, the DAP trace) keeps appending after
//!   the kept lines with no gap and no stray file.
//! - **Plain text**: a writer strips ANSI before it writes a log
//!   ([`strip_ansi`]); colour is for terminals.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// How long a record is kept.
pub const KEEP: Duration = Duration::from_secs(60 * 60);

/// How long an error or panic record is kept.
pub const KEEP_ERRORS: Duration = Duration::from_secs(24 * 60 * 60);

/// How often the server trims (and once on start).
pub const EVERY: Duration = Duration::from_secs(5 * 60);

/// A line's level field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Info,
    Warn,
    Error,
}

impl Level {
    /// `INFO` / `WARN` / `ERROR`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Error => "ERROR",
        }
    }
}

/// `t` as `2026-11-05T15:00:00.123456Z` (UTC, microseconds).
pub fn stamp(t: SystemTime) -> String {
    let d = t.duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = d.as_secs();
    let (y, m, day) = civil_from_days((secs / 86_400) as i64);
    let rem = secs % 86_400;
    format!(
        "{y:04}-{m:02}-{day:02}T{:02}:{:02}:{:02}.{:06}Z",
        rem / 3600,
        (rem / 60) % 60,
        rem % 60,
        d.subsec_micros()
    )
}

/// Days since 1970-01-01 to (year, month, day) - Howard Hinnant's
/// `civil_from_days`.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// One log record: `<stamp> <level> <text>`, the level right-aligned in
/// five columns, ending in a newline. Further lines of `text` follow
/// unstamped (they belong to this record).
pub fn line(t: SystemTime, level: Level, text: &str) -> String {
    let mut s = format!("{} {:>5} {}", stamp(t), level.as_str(), text);
    if !s.ends_with('\n') {
        s.push('\n');
    }
    s
}

/// The level a plain message reads as: `Error:` / `error:` openings and
/// panics are errors, a `warning` opening a warning, the rest info.
pub fn level_of(text: &str) -> Level {
    let t = text.trim_start();
    let lower = t.to_ascii_lowercase();
    if lower.starts_with("error:")
        || lower.starts_with("error[")
        || lower.starts_with("fatal")
        || t.contains("panicked")
    {
        Level::Error
    } else if lower.starts_with("warning") || lower.starts_with("kludge: warning") {
        Level::Warn
    } else {
        Level::Info
    }
}

/// `text` with every ANSI escape sequence removed (CSI, OSC, two-byte).
pub fn strip_ansi(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] != 0x1b {
            out.push(b[i]);
            i += 1;
            continue;
        }
        match b.get(i + 1) {
            Some(b'[') => {
                i += 2;
                while i < b.len() && !(0x40..=0x7e).contains(&b[i]) {
                    i += 1;
                }
                i += 1;
            }
            Some(b']') => {
                i += 2;
                while i < b.len() {
                    if b[i] == 0x07 {
                        i += 1;
                        break;
                    }
                    if b[i] == 0x1b && b.get(i + 1) == Some(&b'\\') {
                        i += 2;
                        break;
                    }
                    i += 1;
                }
            }
            Some(_) => i += 2,
            None => i += 1,
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The `YYYY-MM-DDTHH:MM:SS` a line starts with (past any colour codes
/// and an opening `[`), or `None` for an unstamped line.
pub fn stamp_of(mut line: &[u8]) -> Option<&[u8]> {
    while line.first() == Some(&0x1b) {
        let end = line.iter().position(|&b| b == b'm')?;
        line = &line[end + 1..];
    }
    if line.first() == Some(&b'[') {
        line = &line[1..];
    }
    let s = line.get(..19)?;
    let digits = |r: std::ops::Range<usize>| s[r].iter().all(u8::is_ascii_digit);
    (digits(0..4)
        && s[4] == b'-'
        && digits(5..7)
        && s[7] == b'-'
        && digits(8..10)
        && s[10] == b'T'
        && digits(11..13)
        && s[13] == b':'
        && digits(14..16)
        && s[16] == b':'
        && digits(17..19))
    .then_some(s)
}

/// `line` without its timestamp and level field (`Error: x` from
/// `<stamp> ERROR Error: x`); an unstamped line as it is.
pub fn strip_stamp(line: &str) -> &str {
    if stamp_of(line.as_bytes()).is_none() {
        return line;
    }
    let rest = line.trim_start();
    let rest = rest.split_once(' ').map_or("", |(_, r)| r).trim_start();
    match rest.split_once(' ') {
        Some((lvl, r)) if matches!(lvl, "INFO" | "WARN" | "ERROR" | "DEBUG" | "TRACE") => r,
        None if matches!(rest, "INFO" | "WARN" | "ERROR") => "",
        _ => rest,
    }
}

/// Whether a record (its lines, the stamped one first) is kept a day: the
/// first line's level field is `ERROR` (or the DAP trace's `!! error`),
/// or any line holds `panicked at `.
fn is_error_record(record: &[&[u8]]) -> bool {
    let first = record
        .first()
        .map(|l| strip_ansi(&String::from_utf8_lossy(l)))
        .unwrap_or_default();
    let mut words = first.split(' ').filter(|w| !w.is_empty()).skip(1);
    let level = words.next();
    let next = words.next();
    level == Some("ERROR")
        || (level == Some("!!") && next == Some("error"))
        || record
            .iter()
            .any(|l| l.windows(12).any(|w| w == b"panicked at "))
}

/// The log text `body` as kept at `now`: records stamped within [`KEEP`],
/// error and panic records within [`KEEP_ERRORS`] (module docs).
pub fn trim(body: &[u8], now: SystemTime) -> Vec<u8> {
    let cut = |d: Duration| stamp(now.checked_sub(d).unwrap_or(UNIX_EPOCH));
    let cutoff = cut(KEEP);
    let error_cutoff = cut(KEEP_ERRORS);
    let (cutoff, error_cutoff) = (&cutoff.as_bytes()[..19], &error_cutoff.as_bytes()[..19]);
    // A line still being written (no newline yet) always stays.
    let done = body.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
    let mut out = Vec::with_capacity(body.len());
    let mut record: Vec<&[u8]> = Vec::new();
    let flush = |record: &mut Vec<&[u8]>, out: &mut Vec<u8>| {
        let keep = record
            .first()
            .and_then(|l| stamp_of(l))
            .is_some_and(|s| s >= cutoff || (s >= error_cutoff && is_error_record(record)));
        if keep {
            record.iter().for_each(|l| out.extend_from_slice(l));
        }
        record.clear();
    };
    for l in body[..done].split_inclusive(|&b| b == b'\n') {
        if stamp_of(l).is_some() {
            flush(&mut record, &mut out);
        }
        record.push(l);
    }
    flush(&mut record, &mut out);
    out.extend_from_slice(&body[done..]);
    out
}

/// Trim the log at `path` in place ([`trim`] at `now`): under the
/// writers' lock, read it, then truncate and write the kept text into the
/// same file. Returns the bytes dropped; a missing file is 0.
pub fn trim_file(path: &Path, now: SystemTime) -> io::Result<usize> {
    let mut f = match OpenOptions::new().read(true).append(true).open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(e),
    };
    f.lock()?;
    let mut body = Vec::new();
    f.read_to_end(&mut body)?;
    let kept = trim(&body, now);
    if kept.len() == body.len() {
        return Ok(0);
    }
    f.set_len(0)?;
    // Append mode: the write lands at the new end, offset 0.
    f.write_all(&kept)?;
    f.flush()?;
    Ok(body.len() - kept.len())
}

/// Append `text` to the log at `path` (created `0600`) under the writers'
/// lock.
pub fn append(path: &Path, text: &str) -> io::Result<()> {
    let mut o = OpenOptions::new();
    o.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let f = o.open(path)?;
    write_locked(&f, text.as_bytes())
}

/// Write `bytes` to an open log handle (opened for append) under the
/// writers' lock.
pub fn write_locked(f: &File, bytes: &[u8]) -> io::Result<()> {
    f.lock()?;
    let mut w = f;
    let r = w.write_all(bytes);
    let _ = f.unlock();
    r
}

/// Remove the rotated or old logs in `dir` (`*.log.1`, `*.log.old`), as
/// the retention trim replaces rotation. The paths removed.
pub fn remove_rotated(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut gone = Vec::new();
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let is_file = e.file_type().map(|t| t.is_file()).unwrap_or(false);
        if is_file
            && (name.ends_with(".log.1") || name.ends_with(".log.old"))
            && std::fs::remove_file(e.path()).is_ok()
        {
            gone.push(e.path());
        }
    }
    gone
}

#[cfg(test)]
mod tests;
