//! stderr → `~/.pluck/pluck.log`, appended, timestamped, kept one hour.
//!
//! `eprintln!` stays the logging API everywhere. When stderr is not a
//! terminal (Finder, Spotlight, launchd), `install` points fd 2 at a pipe
//! and a writer thread copies what arrives into the log file, starting
//! every line with a local `YYYY-MM-DD HH:MM:SS.mmm` timestamp (the
//! millisecond part is what show-latency measurements read). The file is
//! opened in append mode (0600), so a second launch never wipes the first
//! one's evidence.
//!
//! Retention (`install` starts it: a pass at once, then every 5 minutes):
//! `pluck.log` and `launchd.log` (launchd's stderr for the job) keep one
//! hour of records, and error records a day (the rule Tatami's logtrim
//! uses). A record is a timestamped line and the lines that continue it:
//! a line with no timestamp (launchd.log, a raw write), or one whose text
//! after the timestamp starts with a space or a tab (a backtrace's frames,
//! which the writer stamps one by one). A record is an error record when
//! one of its lines is ERROR level or holds Rust's `panicked at `. Pluck
//! lines have no level field, so ERROR level means: colour codes
//! stripped, past the timestamp and the `pluck: ` prefix, the text starts
//! with `ERROR ` or `ERROR:` (the panic hook logs `ERROR panic: …`); a
//! line that only mentions `error` or `FAILED` later on is ordinary. A
//! run of untimed lines at the start of a file is as old as the file's
//! mtime, or as its first timestamped line when that is older. An
//! unterminated last line (being written) is always kept. Past
//! `MAX_BYTES` after all that, the oldest lines go too (a safety net
//! against a runaway logger; there is no size rotation any more).
//!
//! The trim is in place: same inode, mode 0600, the kept bytes written at
//! offset 0 and the file truncated to them, so `O_APPEND` writers (the
//! writer thread, whatever launchd handed the file to) carry on at the
//! new end. Bytes appended after the trim read the file are read again
//! and kept; only a write landing between the last such read and the
//! truncate could be cut, and `pluck.log` is trimmed under the writer's
//! lock, so for it there is no such window. No generations are kept:
//! `*.log.N` files in the data dir (the old `pluck.log.1`) are deleted.
//!
//! Timestamps are compared as local-time strings, so in the repeated hour
//! after a DST change some lines live up to an hour longer.
//!
//! `main` calls `install` only after the instance lock is held: a second
//! copy that is about to exit must not touch the running copy's log.
//! Anything that ends the process without unwinding (`quit_now`, the
//! panic hook) calls `flush` first so lines still in the pipe are written.

// The file sink is only wired up on macOS; on other platforms the module
// keeps compiling (and its tests run) but `install` is a no-op.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

pub const FILE_NAME: &str = crate::brand::LOG_FILE;
/// The size cap retention enforces after the time rule (a safety net).
pub const MAX_BYTES: usize = 4 * 1024 * 1024;
/// How long an ordinary line is kept.
pub const KEEP: Duration = Duration::from_secs(60 * 60);
/// How long an error line is kept.
pub const KEEP_ERRORS: Duration = Duration::from_secs(24 * 60 * 60);
/// How often retention runs after its pass at start.
pub const RETENTION_PERIOD: Duration = Duration::from_secs(5 * 60);

/// Route stderr into the log file and start retention. The stderr part
/// is skipped when stderr is a terminal (a `cargo run` keeps its output);
/// both are no-ops off Unix (3.38.0: Linux too).
pub fn install() {
    #[cfg(unix)]
    imp::install();
}

/// Write out anything still buffered in the stderr pipe. Waits at most
/// ~0.5 s for the writer thread, so it is safe from a panic hook.
pub fn flush() {
    #[cfg(unix)]
    imp::flush();
}

/// Owner-only (0600), also when an earlier version left it wider.
fn open_append(path: &Path) -> io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        opts.mode(0o600);
        let f = opts.open(path)?;
        f.set_permissions(fs::Permissions::from_mode(0o600))?;
        Ok(f)
    }
    #[cfg(not(unix))]
    {
        opts.open(path)
    }
}

/// The log file plus the line state needed to prefix timestamps across
/// arbitrary read boundaries.
struct Sink {
    path: PathBuf,
    file: File,
    at_line_start: bool,
    /// The file ended mid-line (a crash during a write): start the first
    /// new line on a fresh line.
    needs_newline: bool,
}

impl Sink {
    fn open(path: &Path) -> io::Result<Sink> {
        let file = open_append(path)?;
        let size = file.metadata()?.len();
        let needs_newline = size > 0 && last_byte(path)? != Some(b'\n');
        Ok(Sink {
            path: path.to_path_buf(),
            file,
            at_line_start: true,
            needs_newline,
        })
    }

    /// Retention rewrote the file: whether it now ends mid-line. (Mid our
    /// own line the unterminated tail is always kept, nothing changes.)
    fn trimmed(&mut self) {
        if self.at_line_start {
            self.needs_newline = last_byte(&self.path)
                .ok()
                .flatten()
                .is_some_and(|b| b != b'\n');
        }
    }

    /// Append raw stderr bytes, starting each line with `now()` and a space.
    fn write(&mut self, mut bytes: &[u8], now: &mut impl FnMut() -> String) -> io::Result<()> {
        while !bytes.is_empty() {
            if self.at_line_start {
                if self.needs_newline {
                    self.file.write_all(b"\n")?;
                    self.needs_newline = false;
                }
                let mut ts = now();
                ts.push(' ');
                self.file.write_all(ts.as_bytes())?;
                self.at_line_start = false;
            }
            let end = bytes
                .iter()
                .position(|&b| b == b'\n')
                .map_or(bytes.len(), |i| i + 1);
            let (line, rest) = bytes.split_at(end);
            self.file.write_all(line)?;
            self.at_line_start = line.ends_with(b"\n");
            bytes = rest;
        }
        Ok(())
    }
}

fn last_byte(path: &Path) -> io::Result<Option<u8>> {
    let mut f = File::open(path)?;
    if f.seek(SeekFrom::End(0))? == 0 {
        return Ok(None);
    }
    f.seek(SeekFrom::End(-1))?;
    let mut b = [0u8; 1];
    f.read_exact(&mut b)?;
    Ok(Some(b[0]))
}

/// The current local time as `YYYY-MM-DD HH:MM:SS.mmm`.
#[cfg(unix)]
pub fn timestamp() -> String {
    stamp_at(SystemTime::now())
}

/// `t` in local time as `YYYY-MM-DD HH:MM:SS.mmm`.
#[cfg(unix)]
fn stamp_at(t: SystemTime) -> String {
    use std::time::UNIX_EPOCH;
    let since = t.duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = since.as_secs() as libc::time_t;
    // SAFETY: `tm` is plain data; localtime_r only writes into it.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&secs, &mut tm) };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec,
        since.subsec_millis()
    )
}

/// Length of `YYYY-MM-DD HH:MM:SS.mmm`.
const STAMP_LEN: usize = 23;

/// The `YYYY-MM-DD HH:MM:SS.mmm` prefix of `line`, if it has one.
fn stamp_of(line: &[u8]) -> Option<&[u8]> {
    let shape = b"dddd-dd-dd dd:dd:dd.ddd";
    let ts = line.get(..STAMP_LEN)?;
    shape
        .iter()
        .zip(ts)
        .all(|(&s, &c)| {
            if s == b'd' {
                c.is_ascii_digit()
            } else {
                s == c
            }
        })
        .then_some(ts)
}

/// Whether `line` is an error line (see the module doc): with colour
/// codes stripped, past its timestamp and the `pluck: ` prefix, its text
/// starts with `ERROR ` or `ERROR:`, or it holds Rust's `panicked at `.
fn is_error_line(line: &[u8]) -> bool {
    let plain = strip_colour(line);
    let mut text = plain.as_slice();
    if stamp_of(text).is_some() {
        text = &text[STAMP_LEN..];
        text = text.strip_prefix(b" ").unwrap_or(text);
    }
    let prefix = concat!(cli_name!(), ": ").as_bytes();
    text = text.strip_prefix(prefix).unwrap_or(text);
    text.starts_with(b"ERROR ")
        || text.starts_with(b"ERROR:")
        || plain.windows(12).any(|w| w == b"panicked at ")
}

/// `line` without ANSI escape sequences (`ESC [ … final byte`).
fn strip_colour(line: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(line.len());
    let mut i = 0;
    while i < line.len() {
        if line[i] == 0x1b {
            // ESC, an optional `[`, parameters, then one final byte in @..~.
            let mut j = i + 1;
            if line.get(j) == Some(&b'[') {
                j += 1;
                while line.get(j).is_some_and(|b| (0x20..0x40).contains(b)) {
                    j += 1;
                }
            }
            i = (j + 1).min(line.len());
        } else {
            out.push(line[i]);
            i += 1;
        }
    }
    out
}

/// A line that starts a record: timestamped, and its text after the
/// timestamp does not start with a space or a tab.
fn is_head(line: &[u8]) -> bool {
    stamp_of(line).is_some() && !matches!(line.get(STAMP_LEN + 1), Some(b' ' | b'\t'))
}

/// A timestamped line and the lines that continue it (a byte range of
/// the text), or the untimed run a file starts with.
struct Record<'a> {
    start: usize,
    end: usize,
    /// The record's first timestamp (none for a leading untimed run).
    stamp: Option<&'a [u8]>,
    error: bool,
}

fn records(text: &[u8]) -> Vec<Record<'_>> {
    let mut out: Vec<Record> = Vec::new();
    let mut at = 0;
    for line in text.split_inclusive(|&b| b == b'\n') {
        let end = at + line.len();
        let error = is_error_line(line);
        match out.last_mut() {
            Some(r) if !is_head(line) => {
                r.end = end;
                r.error |= error;
                if r.stamp.is_none() {
                    r.stamp = stamp_of(line);
                }
            }
            _ => out.push(Record {
                start: at,
                end,
                stamp: stamp_of(line),
                error,
            }),
        }
        at = end;
    }
    out
}

/// How old a record is, against the retention cut-offs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Age {
    /// Under `KEEP`: kept.
    Fresh,
    /// Under `KEEP_ERRORS`: kept when it is an error record.
    Day,
    /// Dropped.
    Old,
}

fn age_of(d: Duration) -> Age {
    if d < KEEP {
        Age::Fresh
    } else if d < KEEP_ERRORS {
        Age::Day
    } else {
        Age::Old
    }
}

/// The local timestamps `KEEP` and `KEEP_ERRORS` ago.
#[derive(Clone, Debug)]
struct Cutoffs {
    keep: String,
    errors: String,
}

impl Cutoffs {
    #[cfg(unix)]
    fn at(now: SystemTime) -> Cutoffs {
        let ago = |d| now.checked_sub(d).unwrap_or(std::time::UNIX_EPOCH);
        Cutoffs {
            keep: stamp_at(ago(KEEP)),
            errors: stamp_at(ago(KEEP_ERRORS)),
        }
    }

    fn age(&self, stamp: &[u8]) -> Age {
        if stamp >= self.keep.as_bytes() {
            Age::Fresh
        } else if stamp >= self.errors.as_bytes() {
            Age::Day
        } else {
            Age::Old
        }
    }
}

/// What retention keeps of `text`; `untimed` is the age of a leading run
/// of untimed lines by the file's mtime.
fn retained(text: &[u8], cut: &Cutoffs, untimed: Age, cap: usize) -> Vec<u8> {
    let recs = records(text);
    let first = recs
        .iter()
        .find_map(|r| r.stamp)
        .map_or(Age::Fresh, |s| cut.age(s));
    // An unterminated last line is being written: always kept.
    let body_end = if text.ends_with(b"\n") {
        text.len()
    } else {
        text.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1)
    };
    let mut out = Vec::with_capacity(text.len());
    for r in &recs {
        let age = r.stamp.map_or(untimed.max(first), |s| cut.age(s));
        if age == Age::Fresh || (age == Age::Day && r.error) {
            out.extend_from_slice(&text[r.start..r.end.min(body_end).max(r.start)]);
        }
    }
    out.extend_from_slice(&text[body_end..]);
    if out.len() > cap {
        let cut_at = out.len() - cap;
        let from = if out[cut_at - 1] == b'\n' {
            cut_at
        } else {
            out[cut_at..]
                .iter()
                .position(|&b| b == b'\n')
                .map_or(out.len(), |i| cut_at + i + 1)
        };
        out.drain(..from);
    }
    out
}

/// One file's trim: its length before (including anything appended
/// during the trim) and after.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Trimmed {
    before: u64,
    after: u64,
}

/// Apply retention to `path` in place (see the module doc). `race` runs
/// between the read and the rewrite (tests append there). `Ok(None)`: no
/// file, or nothing to drop.
fn trim_file(
    path: &Path,
    cut: &Cutoffs,
    now: SystemTime,
    cap: usize,
    race: impl FnOnce(),
) -> io::Result<Option<Trimmed>> {
    let mut f = match OpenOptions::new().read(true).write(true).open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let meta = f.metadata()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            f.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
    }
    let untimed = meta.modified().ok().map_or(Age::Fresh, |m| {
        age_of(now.duration_since(m).unwrap_or_default())
    });
    let mut text = Vec::new();
    f.read_to_end(&mut text)?;
    let mut out = retained(&text, cut, untimed, cap);
    if out.len() == text.len() {
        return Ok(None); // `retained` only removes: same length, same bytes
    }
    race();
    // Copy down. Whatever was appended since the read is read again and
    // kept; `out` never outgrows what was read, so no write lands on bytes
    // not yet read.
    let mut read_to = text.len() as u64;
    let mut written = 0;
    loop {
        f.seek(SeekFrom::Start(read_to))?;
        let n = f.read_to_end(&mut out)?;
        read_to += n as u64;
        if n == 0 && written == out.len() {
            break;
        }
        f.seek(SeekFrom::Start(written as u64))?;
        f.write_all(&out[written..])?;
        written = out.len();
    }
    f.set_len(out.len() as u64)?;
    Ok(Some(Trimmed {
        before: read_to,
        after: out.len() as u64,
    }))
}

/// `pluck.log.1`, `launchd.log.3`: a rotated generation.
fn is_stale_name(name: &str) -> bool {
    name.rsplit_once(".log.").is_some_and(|(stem, n)| {
        !stem.is_empty() && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())
    })
}

/// Delete the rotated generations in `dir` (regular files only). Returns
/// what was deleted.
fn remove_stale(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    rd.flatten()
        .filter(|e| e.file_name().to_str().is_some_and(is_stale_name))
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| e.path())
        .filter(|p| fs::remove_file(p).is_ok())
        .collect()
}

#[cfg(unix)]
mod imp {
    use std::os::fd::RawFd;
    use std::path::Path;
    use std::sync::{Mutex, MutexGuard, OnceLock, TryLockError};
    use std::time::{Duration, SystemTime};

    use super::{Cutoffs, FILE_NAME, MAX_BYTES, RETENTION_PERIOD, Sink, timestamp};

    struct Pump {
        sink: Sink,
        /// Read end of the stderr pipe, non-blocking.
        fd: RawFd,
    }

    /// Whoever holds this lock is the only reader of the pipe, so bytes are
    /// never held outside it: `flush` taking the lock and draining sees
    /// everything written so far, in order. Retention trims `pluck.log`
    /// under it.
    static PUMP: OnceLock<Mutex<Pump>> = OnceLock::new();

    fn lock(m: &Mutex<Pump>) -> MutexGuard<'_, Pump> {
        m.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn install() {
        install_pump();
        // After the pump, so every `pluck.log` trim takes the pump's lock.
        start_retention();
    }

    fn install_pump() {
        // SAFETY: plain fd query.
        if unsafe { libc::isatty(2) } == 1 {
            return;
        }
        let Some(path) = crate::paths::file(FILE_NAME) else {
            return;
        };
        let sink = match Sink::open(&path) {
            Ok(s) => s,
            Err(e) => {
                say!(
                    "could not open {}: {e}; logging stays on stderr",
                    path.display()
                );
                return;
            }
        };
        let mut fds = [0 as RawFd; 2];
        // SAFETY: pipe/fcntl/dup2/close on fds we own; fd 2 is replaced
        // atomically by dup2, so no write to stderr is ever lost.
        unsafe {
            if libc::pipe(fds.as_mut_ptr()) != 0 {
                say!("log pipe failed: {}", std::io::Error::last_os_error());
                return;
            }
            let (r, w) = (fds[0], fds[1]);
            libc::fcntl(r, libc::F_SETFD, libc::FD_CLOEXEC);
            libc::fcntl(w, libc::F_SETFD, libc::FD_CLOEXEC);
            let flags = libc::fcntl(r, libc::F_GETFL);
            libc::fcntl(r, libc::F_SETFL, flags | libc::O_NONBLOCK);
            if libc::dup2(w, 2) == -1 {
                say!("log dup2 failed: {}", std::io::Error::last_os_error());
                libc::close(r);
                libc::close(w);
                return;
            }
            libc::close(w);
            if PUMP.set(Mutex::new(Pump { sink, fd: r })).is_err() {
                return; // installed twice; the first pump keeps running
            }
        }
        std::thread::Builder::new()
            .name("log".into())
            .spawn(run)
            .expect("spawn log thread");
    }

    /// The writer thread: wait until the pipe is readable, then drain it
    /// under the lock. Never logs itself — it would be writing to its own
    /// pipe.
    fn run() {
        let pump = PUMP.get().expect("pump installed");
        let fd = lock(pump).fd;
        loop {
            let mut pfd = libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: one valid pollfd.
            let rc = unsafe { libc::poll(&mut pfd, 1, -1) };
            if rc < 0 {
                if std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
                    std::thread::sleep(Duration::from_millis(100));
                }
                continue;
            }
            if !drain(&mut lock(pump)) {
                return; // every writer is gone; nothing more will come
            }
        }
    }

    /// Copy everything currently in the pipe into the file. Returns false
    /// at end of file.
    fn drain(p: &mut Pump) -> bool {
        let mut buf = [0u8; 8192];
        loop {
            // SAFETY: reading into a buffer we own.
            let n = unsafe { libc::read(p.fd, buf.as_mut_ptr().cast(), buf.len()) };
            if n > 0 {
                // A failed file write (disk full) drops the bytes; there is
                // nowhere better to report it.
                let _ = p.sink.write(&buf[..n as usize], &mut timestamp);
            } else if n == 0 {
                return false;
            } else if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            } else {
                return true; // EAGAIN: drained
            }
        }
    }

    pub fn flush() {
        let Some(pump) = PUMP.get() else {
            return;
        };
        // try_lock, not lock: if the writer thread itself is the one
        // panicking it holds the lock for good, and the hook must not hang.
        for _ in 0..50 {
            match pump.try_lock() {
                Ok(mut p) => {
                    drain(&mut p);
                    return;
                }
                Err(TryLockError::Poisoned(p)) => {
                    drain(&mut p.into_inner());
                    return;
                }
                Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(10)),
            }
        }
    }

    /// The retention thread: a pass now, then one every `RETENTION_PERIOD`.
    fn start_retention() {
        static STARTED: OnceLock<()> = OnceLock::new();
        if STARTED.set(()).is_err() {
            return;
        }
        let spawned = std::thread::Builder::new()
            .name("log-retention".into())
            .spawn(|| {
                let mut failing = [None, None];
                loop {
                    pass(&mut failing);
                    std::thread::sleep(RETENTION_PERIOD);
                }
            });
        if let Err(e) = spawned {
            say!("log retention: could not start: {e}");
        }
    }

    /// One retention pass over `pluck.log`, `launchd.log` and the stale
    /// generations. A failure is logged once, until that file trims again
    /// or fails differently.
    fn pass(failing: &mut [Option<String>; 2]) {
        let Some(dir) = crate::paths::dir() else {
            return;
        };
        let now = SystemTime::now();
        let cut = Cutoffs::at(now);
        let trim = |path: &Path| super::trim_file(path, &cut, now, MAX_BYTES, || {});

        let log = dir.join(FILE_NAME);
        let log_result = match PUMP.get() {
            Some(m) => {
                let mut p = lock(m);
                let r = trim(&log);
                if let Ok(Some(_)) = r {
                    p.sink.trimmed();
                }
                r
            }
            None => trim(&log),
        };
        let launchd = dir.join(crate::brand::LAUNCHD_LOG_FILE);
        let launchd_result = trim(&launchd);
        // Logged only now, with the pump's lock released.
        let results = [(log, log_result), (launchd, launchd_result)];
        for (slot, (path, r)) in failing.iter_mut().zip(results) {
            match r {
                Ok(_) => *slot = None,
                Err(e) => {
                    let msg = e.to_string();
                    if slot.as_deref() != Some(msg.as_str()) {
                        say!("log retention: could not trim {}: {msg}", path.display());
                        *slot = Some(msg);
                    }
                }
            }
        }
        for p in super::remove_stale(&dir) {
            say!("log retention: removed {}", p.display());
        }
    }
}

/// Daemon starts recorded in the current log file, for `pluck status`
/// and the Settings window: where the window they are counted over
/// begins, how many `pluck: starting` lines it holds, and the last one's
/// time.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Starts {
    /// Timestamp of the file's first ordinary (non-error) record: from
    /// there on every line is still in the file, so every start since is
    /// counted. With retention that is about an hour ago at most; error
    /// records before it are kept a day, the starts between them are not.
    pub log_start: Option<String>,
    pub count: usize,
    pub last: Option<String>,
}

/// The line marker `main::run_daemon` logs on every start.
/// (`brand::LOG_PREFIX` is `cli_name!()` too.)
pub const START_MARKER: &str = concat!(cli_name!(), ": starting (");

/// The `YYYY-MM-DD HH:MM:SS.mmm` prefix of a log line, if it has one.
fn line_timestamp(line: &str) -> Option<&str> {
    stamp_of(line.as_bytes()).and_then(|_| line.get(..STAMP_LEN))
}

/// Pure part of `starts`.
pub fn starts_in(text: &str) -> Starts {
    let log_start = records(text.as_bytes())
        .iter()
        .find(|r| !r.error && r.stamp.is_some())
        .and_then(|r| r.stamp)
        .map(|s| String::from_utf8_lossy(s).into_owned());
    let mut s = Starts {
        log_start,
        ..Starts::default()
    };
    for line in text.lines() {
        if line.contains(START_MARKER) {
            s.count += 1;
            s.last = line_timestamp(line).map(str::to_string);
        }
    }
    s
}

/// `starts_in` over `~/.pluck/pluck.log`; None when there is no log.
pub fn starts() -> Option<Starts> {
    let path = crate::paths::file(FILE_NAME)?;
    let bytes = fs::read(path).ok()?;
    Some(starts_in(&String::from_utf8_lossy(&bytes)))
}

/// What the lines that say why a daemon is not up start with, after the
/// `pluck: ` prefix.
const STOP_LINES: [&str; 4] = [
    crate::display::NO_DISPLAY_LINE,
    crate::display::REEXEC_FAILED_LINE,
    "event loop failed",
    "ERROR panic",
];

/// Why the last run is not up, as its last line saying so (`STOP_LINES`)
/// since the last `pluck: starting`, without the timestamp and the
/// prefix: `no display yet (…); waiting …`. None when that run said
/// nothing of the sort (a Quit, a kill). Pure.
pub fn last_stop_in(text: &str) -> Option<String> {
    let prefix = concat!(cli_name!(), ": ");
    let from = text.rfind(START_MARKER).unwrap_or(0);
    text[from..].lines().rev().find_map(|l| {
        let at = l.find(prefix)?;
        let rest = &l[at + prefix.len()..];
        STOP_LINES
            .iter()
            .any(|s| rest.starts_with(s))
            .then(|| rest.trim_end().to_string())
    })
}

/// `last_stop_in` over `pluck.log`.
pub fn last_stop() -> Option<String> {
    let path = crate::paths::file(FILE_NAME)?;
    let bytes = fs::read(path).ok()?;
    last_stop_in(&String::from_utf8_lossy(&bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TS: &str = "2026-10-23 12:34:56.789";

    /// Fake "now" 2026-11-05 12:00: ordinary lines from 11:00 on are kept,
    /// error lines from 2026-11-04 12:00 on.
    fn cut() -> Cutoffs {
        Cutoffs {
            keep: "2026-11-05 11:00:00.000".into(),
            errors: "2026-11-04 12:00:00.000".into(),
        }
    }
    const FRESH: &str = "2026-11-05 11:30:00.000";
    const HOURS_OLD: &str = "2026-11-05 09:00:00.000";
    const DAYS_OLD: &str = "2026-11-03 09:00:00.000";

    fn keep(text: &str, untimed: Age) -> String {
        String::from_utf8(retained(text.as_bytes(), &cut(), untimed, MAX_BYTES)).unwrap()
    }

    /// `pluck status` / `pluck doctor` say why the daemon is not up: the
    /// last run's own words, never an older run's.
    #[test]
    fn the_last_runs_reason_is_read_from_the_log() {
        let observed = "2026-12-12 09:00:00.001 pluck: starting (build 3.51.0, pid 7)\n\
                        2026-12-12 09:00:00.002 pluck: clipboard watcher started\n\
                        2026-12-12 09:00:00.003 pluck: ERROR panic: Failed to create X server context at x11.rs:743:44 (thread clipboard-watch)\n\
                        2026-12-12 09:00:00.040 pluck: event loop failed: winit EventLoopError: neither WAYLAND_DISPLAY nor DISPLAY is set\n";
        assert_eq!(
            last_stop_in(observed).as_deref(),
            Some(
                "event loop failed: winit EventLoopError: neither WAYLAND_DISPLAY nor DISPLAY is set"
            )
        );
        let waiting = format!(
            "{observed}2026-12-12 09:05:00.000 pluck: starting (build 3.52.0, pid 8)\n\
             2026-12-12 09:05:00.001 pluck: no display yet (DISPLAY, WAYLAND_DISPLAY and \
             WAYLAND_SOCKET are not set); waiting for the session's DISPLAY\n"
        );
        assert_eq!(
            last_stop_in(&waiting).as_deref(),
            Some(
                "no display yet (DISPLAY, WAYLAND_DISPLAY and WAYLAND_SOCKET are not set); \
                 waiting for the session's DISPLAY"
            )
        );
        // A later run that said nothing of the sort (Quit): nothing.
        let quit = format!(
            "{waiting}2026-12-12 09:10:00.000 pluck: starting (build 3.52.0, pid 9)\n\
             2026-12-12 09:10:00.001 pluck: quit_now\n"
        );
        assert_eq!(last_stop_in(&quit), None);
        assert_eq!(last_stop_in(""), None);
    }

    #[test]
    fn starts_are_counted_from_the_log() {
        let log = "2026-10-20 09:00:00.001 pluck: starting (build 2.8.0, pid 1)\n\
                   2026-10-20 09:00:00.010 pluck: ipc: listening on /x\n\
                   a continuation line without a timestamp\n\
                   2026-10-22 17:30:12.345 pluck: starting (build 2.9.0, pid 2)\n";
        assert_eq!(
            starts_in(log),
            Starts {
                log_start: Some("2026-10-20 09:00:00.001".into()),
                count: 2,
                last: Some("2026-10-22 17:30:12.345".into()),
            }
        );
        assert_eq!(starts_in(""), Starts::default());
    }

    #[test]
    fn starts_are_counted_from_the_first_ordinary_line_not_a_kept_error() {
        // What retention leaves: an error from yesterday, then the hour.
        let log = format!(
            "{HOURS_OLD} pluck: ERROR panic: boom at x.rs:1 (thread main)\n\
             {HOURS_OLD}    0: std::backtrace\n\
             {FRESH} pluck: starting (build 4.0.0, pid 9)\n"
        );
        let s = starts_in(&log);
        assert_eq!(s.log_start.as_deref(), Some(FRESH));
        assert_eq!(s.count, 1);
    }

    #[test]
    fn old_lines_are_dropped_and_the_last_hour_kept() {
        let text = format!(
            "{DAYS_OLD} pluck: days ago\n\
             {HOURS_OLD} pluck: hours ago\n\
             {FRESH} pluck: recent\n"
        );
        assert_eq!(keep(&text, Age::Fresh), format!("{FRESH} pluck: recent\n"));
        // Everything recent: nothing dropped.
        let recent = format!("{FRESH} pluck: a\n{FRESH} pluck: b\n");
        assert_eq!(keep(&recent, Age::Old), recent);
    }

    #[test]
    fn error_lines_are_kept_for_a_day() {
        let kept = [
            "pluck: ERROR panic: boom at x.rs:1 (thread main)",
            "pluck: ERROR: store: bad",
            "ERROR from a child, no prefix",
            "\x1b[31mpluck: ERROR\x1b[0m coloured",
            "pluck: \x1b[1;31mERROR\x1b[0m: coloured after the prefix",
            "pluck: thread 'main' panicked at src/x.rs:1:1:",
        ];
        let ordinary = [
            "pluck: ordinary",
            "pluck: WARN hotkey: slow",
            "pluck: FAILED to register Ctrl+Shift+v",
            "pluck: paste failed: could not post event, error 5",
            "pluck: an ERROR mentioned later on",
            "pluck: ERRORS is not a level",
        ];
        let mut text = String::new();
        for (k, o) in kept.iter().zip(ordinary) {
            text.push_str(&format!("{HOURS_OLD} {k}\n{HOURS_OLD} {o}\n"));
        }
        text.push_str(&format!("{DAYS_OLD} pluck: ERROR older than a day\n"));
        let got = keep(&text, Age::Fresh);
        let want: String = kept.iter().map(|k| format!("{HOURS_OLD} {k}\n")).collect();
        assert_eq!(got, want);
    }

    #[test]
    fn an_error_record_keeps_its_continuation_lines() {
        let text = format!(
            "{HOURS_OLD} pluck: ERROR kludge: run exited 3\n\
             stderr: something untimed\n\
             {HOURS_OLD}   indented, stamped by the writer\n\
             {HOURS_OLD} pluck: ordinary, old\n\
             its untimed continuation\n"
        );
        let want = format!(
            "{HOURS_OLD} pluck: ERROR kludge: run exited 3\n\
             stderr: something untimed\n\
             {HOURS_OLD}   indented, stamped by the writer\n"
        );
        assert_eq!(keep(&text, Age::Fresh), want);
    }

    #[test]
    fn continuation_lines_follow_their_line() {
        let text = format!(
            "{HOURS_OLD} pluck: ordinary, old\n\
             an untimed line after it\n\
             {HOURS_OLD} pluck: ERROR panic: boom at x.rs:1 (thread main)\n\
             {HOURS_OLD}    0: std::backtrace::Backtrace::create\n\
             {HOURS_OLD}              at /rustc/x/backtrace.rs:331:13\n\
             untimed, also the panic's\n\
             {HOURS_OLD} pluck: back to ordinary\n\
             {FRESH} pluck: recent\n\
             \ttabbed, the recent line's\n"
        );
        let want = format!(
            "{HOURS_OLD} pluck: ERROR panic: boom at x.rs:1 (thread main)\n\
             {HOURS_OLD}    0: std::backtrace::Backtrace::create\n\
             {HOURS_OLD}              at /rustc/x/backtrace.rs:331:13\n\
             untimed, also the panic's\n\
             {FRESH} pluck: recent\n\
             \ttabbed, the recent line's\n"
        );
        assert_eq!(keep(&text, Age::Fresh), want);
    }

    #[test]
    fn a_panic_in_a_continuation_keeps_the_whole_record() {
        let text = format!(
            "{HOURS_OLD} pluck: issei: app output\nthread 'main' panicked at src/a.rs:1:1:\n"
        );
        assert_eq!(keep(&text, Age::Fresh), text);
        let text = format!("{HOURS_OLD} pluck: job ended\nerror: exit 3\n");
        assert_eq!(keep(&text, Age::Fresh), "");
    }

    #[test]
    fn a_leading_untimed_run_is_as_old_as_the_mtime_or_the_first_stamp() {
        let untimed = "launchd said this\nand this\n";
        assert_eq!(keep(untimed, Age::Fresh), untimed);
        assert_eq!(keep(untimed, Age::Day), "");
        let panic = "pluck: starting (build 4.0.0, pid 1)\npluck: ERROR panic: boom\n";
        assert_eq!(keep(panic, Age::Day), panic);
        assert_eq!(keep(panic, Age::Old), "");
        // A fresh mtime, but the first stamped line is older: so is the run.
        let text = format!("{untimed}{HOURS_OLD} pluck: old\n{FRESH} pluck: new\n");
        assert_eq!(keep(&text, Age::Fresh), format!("{FRESH} pluck: new\n"));
    }

    #[test]
    fn an_unterminated_last_line_is_always_kept() {
        let text = format!("{HOURS_OLD} pluck: old\n{HOURS_OLD} pluck: half a li");
        assert_eq!(
            keep(&text, Age::Fresh),
            format!("{HOURS_OLD} pluck: half a li")
        );
    }

    #[test]
    fn the_size_cap_keeps_the_newest_whole_lines() {
        let text = format!("{FRESH} aaaa\n{FRESH} bbbb\n{FRESH} cccc\n");
        let line = FRESH.len() + 6;
        let got = retained(text.as_bytes(), &cut(), Age::Fresh, 2 * line);
        assert_eq!(
            String::from_utf8(got).unwrap(),
            format!("{FRESH} bbbb\n{FRESH} cccc\n")
        );
        let got = retained(text.as_bytes(), &cut(), Age::Fresh, 2 * line - 1);
        assert_eq!(String::from_utf8(got).unwrap(), format!("{FRESH} cccc\n"));
    }

    #[test]
    fn empty_and_missing_files_are_left_alone() {
        let d = crate::paths::test_dir("log-trim-empty");
        let p = d.join(FILE_NAME);
        let now = SystemTime::now();
        assert_eq!(trim_file(&p, &cut(), now, MAX_BYTES, || {}).unwrap(), None);
        assert!(!p.exists());
        fs::write(&p, "").unwrap();
        assert_eq!(trim_file(&p, &cut(), now, MAX_BYTES, || {}).unwrap(), None);
        assert_eq!(fs::read(&p).unwrap(), b"");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_file_with_no_timestamps_goes_by_its_mtime() {
        let d = crate::paths::test_dir("log-trim-untimed");
        let p = d.join(crate::brand::LAUNCHD_LOG_FILE);
        let text = "pluck: another instance is already running; exiting\n";
        fs::write(&p, text).unwrap();
        let now = SystemTime::now();
        // Written just now: kept.
        assert_eq!(trim_file(&p, &cut(), now, MAX_BYTES, || {}).unwrap(), None);
        assert_eq!(fs::read_to_string(&p).unwrap(), text);
        // Two hours later: dropped.
        let later = now + Duration::from_secs(2 * 3600);
        let t = trim_file(&p, &cut(), later, MAX_BYTES, || {}).unwrap();
        assert_eq!(
            t,
            Some(Trimmed {
                before: text.len() as u64,
                after: 0
            })
        );
        assert_eq!(fs::read(&p).unwrap(), b"");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_line_appended_during_the_trim_survives() {
        let d = crate::paths::test_dir("log-trim-race");
        let p = d.join(crate::brand::LAUNCHD_LOG_FILE);
        let old = format!("{HOURS_OLD} pluck: old\n");
        let kept = format!("{FRESH} pluck: kept\n");
        fs::write(&p, format!("{old}{kept}")).unwrap();
        // launchd's handle: O_APPEND, open across the trim.
        let mut appender = OpenOptions::new().append(true).open(&p).unwrap();
        let late = "appended after the read\n";
        let t = trim_file(&p, &cut(), SystemTime::now(), MAX_BYTES, || {
            appender.write_all(late.as_bytes()).unwrap();
        })
        .unwrap()
        .unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), format!("{kept}{late}"));
        assert_eq!(t.before, (old.len() + kept.len() + late.len()) as u64);
        assert_eq!(t.after, (kept.len() + late.len()) as u64);
        // The same handle appends at the new end: no gap, no hole.
        appender.write_all(b"after the trim\n").unwrap();
        assert_eq!(
            fs::read_to_string(&p).unwrap(),
            format!("{kept}{late}after the trim\n")
        );
        let _ = fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn the_trim_keeps_the_inode_and_makes_the_mode_0600() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let d = crate::paths::test_dir("log-trim-inode");
        let p = d.join(FILE_NAME);
        fs::write(&p, format!("{HOURS_OLD} pluck: old\n{FRESH} pluck: new\n")).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o644)).unwrap();
        let ino = fs::metadata(&p).unwrap().ino();
        trim_file(&p, &cut(), SystemTime::now(), MAX_BYTES, || {})
            .unwrap()
            .unwrap();
        let meta = fs::metadata(&p).unwrap();
        assert_eq!(meta.ino(), ino);
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        assert_eq!(
            fs::read_to_string(&p).unwrap(),
            format!("{FRESH} pluck: new\n")
        );
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn the_sink_carries_on_at_the_new_end_after_a_trim() {
        let d = crate::paths::test_dir("log-trim-sink");
        let p = d.join(FILE_NAME);
        let mut sink = Sink::open(&p).unwrap();
        let stamps = [HOURS_OLD, HOURS_OLD, FRESH, FRESH];
        let mut it = stamps.iter();
        let mut now = || it.next().unwrap().to_string();
        sink.write(b"pluck: one\npluck: two\npluck: three\n", &mut now)
            .unwrap();
        trim_file(&p, &cut(), SystemTime::now(), MAX_BYTES, || {})
            .unwrap()
            .unwrap();
        sink.trimmed();
        sink.write(b"pluck: four\n", &mut now).unwrap();
        assert_eq!(
            fs::read_to_string(&p).unwrap(),
            format!("{FRESH} pluck: three\n{FRESH} pluck: four\n")
        );
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn the_sink_restarts_on_a_fresh_line_when_a_trim_leaves_a_torn_tail() {
        let d = crate::paths::test_dir("log-trim-torn");
        let p = d.join(FILE_NAME);
        let mut sink = Sink::open(&p).unwrap();
        // Another writer left half a line at the end.
        OpenOptions::new()
            .append(true)
            .open(&p)
            .unwrap()
            .write_all(format!("{HOURS_OLD} pluck: old\n{FRESH} half").as_bytes())
            .unwrap();
        trim_file(&p, &cut(), SystemTime::now(), MAX_BYTES, || {})
            .unwrap()
            .unwrap();
        sink.trimmed();
        sink.write(b"pluck: next\n", &mut fixed()).unwrap();
        assert_eq!(
            fs::read_to_string(&p).unwrap(),
            format!("{FRESH} half\n{TS} pluck: next\n")
        );
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn rotated_generations_are_deleted() {
        assert!(is_stale_name("pluck.log.1"));
        assert!(is_stale_name("launchd.log.12"));
        assert!(!is_stale_name("pluck.log"));
        assert!(!is_stale_name("pluck.log.bak"));
        assert!(!is_stale_name(".log.1"));
        assert!(!is_stale_name("pluck.log."));
        let d = crate::paths::test_dir("log-stale");
        for n in [
            "pluck.log.1",
            "launchd.log.2",
            "pluck.log",
            "launchd.log",
            "notes.json",
        ] {
            fs::write(d.join(n), "x").unwrap();
        }
        fs::create_dir(d.join("dir.log.3")).unwrap();
        let mut gone: Vec<String> = remove_stale(&d)
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        gone.sort();
        assert_eq!(gone, ["launchd.log.2", "pluck.log.1"]);
        for n in ["pluck.log", "launchd.log", "notes.json", "dir.log.3"] {
            assert!(d.join(n).exists(), "{n}");
        }
        let _ = fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn real_cutoffs_are_an_hour_and_a_day_back() {
        let now = SystemTime::now();
        let c = Cutoffs::at(now);
        let stamp = stamp_at(now);
        assert!(stamp_of(c.keep.as_bytes()).is_some(), "{c:?}");
        assert!(c.errors < c.keep && c.keep < stamp, "{c:?} {stamp}");
        assert_eq!(c.age(stamp.as_bytes()), Age::Fresh);
        let two_hours = stamp_at(now - Duration::from_secs(2 * 3600));
        assert_eq!(c.age(two_hours.as_bytes()), Age::Day);
        let two_days = stamp_at(now - Duration::from_secs(48 * 3600));
        assert_eq!(c.age(two_days.as_bytes()), Age::Old);
    }

    fn fixed() -> impl FnMut() -> String {
        || TS.to_string()
    }

    /// `YYYY-MM-DD HH:MM:SS.mmm ` at the start of `line`.
    fn starts_with_timestamp(line: &str) -> bool {
        stamp_of(line.as_bytes()).is_some() && line.as_bytes().get(STAMP_LEN) == Some(&b' ')
    }

    #[test]
    fn every_line_is_prefixed_across_chunk_boundaries() {
        let d = crate::paths::test_dir("log-prefix");
        let p = d.join(FILE_NAME);
        let mut sink = Sink::open(&p).unwrap();
        let mut now = fixed();
        sink.write(b"pluck: one\npluck: tw", &mut now).unwrap();
        sink.write(b"o\n\npluck: three\n", &mut now).unwrap();
        let got = fs::read_to_string(&p).unwrap();
        assert_eq!(
            got,
            format!("{TS} pluck: one\n{TS} pluck: two\n{TS} \n{TS} pluck: three\n")
        );
        assert!(got.lines().all(starts_with_timestamp));
        let _ = fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn real_timestamps_have_the_documented_shape() {
        let d = crate::paths::test_dir("log-real-ts");
        let p = d.join(FILE_NAME);
        let mut sink = Sink::open(&p).unwrap();
        sink.write(b"a\nb\nc\n", &mut timestamp).unwrap();
        let got = fs::read_to_string(&p).unwrap();
        assert_eq!(got.lines().count(), 3);
        assert!(got.lines().all(starts_with_timestamp), "{got:?}");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn appends_instead_of_truncating() {
        let d = crate::paths::test_dir("log-append");
        let p = d.join(FILE_NAME);
        Sink::open(&p)
            .unwrap()
            .write(b"first run\n", &mut fixed())
            .unwrap();
        Sink::open(&p)
            .unwrap()
            .write(b"second run\n", &mut fixed())
            .unwrap();
        assert_eq!(
            fs::read_to_string(&p).unwrap(),
            format!("{TS} first run\n{TS} second run\n")
        );
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_large_log_is_no_longer_rotated() {
        let d = crate::paths::test_dir("log-no-rotate");
        let p = d.join(FILE_NAME);
        let mut old = vec![b'x'; 1024 * 1024];
        old.push(b'\n');
        fs::write(&p, &old).unwrap();
        Sink::open(&p)
            .unwrap()
            .write(b"pluck: next\n", &mut fixed())
            .unwrap();
        assert!(!d.join(format!("{FILE_NAME}.1")).exists());
        assert!(fs::read(&p).unwrap().starts_with(&old));
        let _ = fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn the_log_is_opened_0600() {
        use std::os::unix::fs::PermissionsExt;
        let d = crate::paths::test_dir("log-mode");
        let p = d.join(FILE_NAME);
        fs::write(&p, "").unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o644)).unwrap();
        Sink::open(&p).unwrap();
        let mode = fs::metadata(&p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_torn_last_line_does_not_swallow_the_next_one() {
        let d = crate::paths::test_dir("log-torn");
        let p = d.join(FILE_NAME);
        fs::write(&p, "2026-10-22 23:59:59.000 pluck: half a li").unwrap();
        Sink::open(&p)
            .unwrap()
            .write(b"pluck: starting\n", &mut fixed())
            .unwrap();
        let got = fs::read_to_string(&p).unwrap();
        assert_eq!(
            got.lines().nth(1),
            Some(format!("{TS} pluck: starting").as_str())
        );
        let _ = fs::remove_dir_all(&d);
    }
}
