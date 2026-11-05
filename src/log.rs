//! stderr → `~/.pluck/pluck.log`, appended, rotated, timestamped.
//!
//! `eprintln!` stays the logging API everywhere. When stderr is not a
//! terminal (Finder, Spotlight, launchd), `install` points fd 2 at a pipe
//! and a writer thread copies what arrives into the log file, starting
//! every line with a local `YYYY-MM-DD HH:MM:SS.mmm` timestamp (the
//! millisecond part is what show-latency measurements read). The file is
//! opened in append mode, so a second launch never wipes the first one's
//! evidence, and is rotated to `pluck.log.1` once it passes 1 MiB —
//! checked when it is opened and before each new line, so a line is never
//! split across the two files.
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

pub const FILE_NAME: &str = crate::brand::LOG_FILE;
/// Rotate once the log is larger than this.
pub const MAX_BYTES: u64 = 1024 * 1024;

/// Route stderr into the log file. No-op when stderr is a terminal (a
/// `cargo run` keeps its output) and on platforms other than macOS.
pub fn install() {
    #[cfg(target_os = "macos")]
    imp::install();
}

/// Write out anything still buffered in the stderr pipe. Waits at most
/// ~0.5 s for the writer thread, so it is safe from a panic hook.
pub fn flush() {
    #[cfg(target_os = "macos")]
    imp::flush();
}

/// `<path>.1`, the single rotated generation.
fn rotated_path(path: &Path) -> PathBuf {
    let mut name = path
        .file_name()
        .map(std::ffi::OsString::from)
        .unwrap_or_default();
    name.push(".1");
    path.with_file_name(name)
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
    size: u64,
    max: u64,
    at_line_start: bool,
    /// The file ended mid-line (a crash during a write): start the first
    /// new line on a fresh line.
    needs_newline: bool,
}

impl Sink {
    fn open(path: &Path, max: u64) -> io::Result<Sink> {
        if fs::metadata(path).is_ok_and(|m| m.len() > max) {
            fs::rename(path, rotated_path(path))?;
        }
        let file = open_append(path)?;
        let size = file.metadata()?.len();
        let needs_newline = size > 0 && last_byte(path)? != Some(b'\n');
        Ok(Sink {
            path: path.to_path_buf(),
            file,
            size,
            max,
            at_line_start: true,
            needs_newline,
        })
    }

    fn rotate(&mut self) -> io::Result<()> {
        fs::rename(&self.path, rotated_path(&self.path))?;
        self.file = open_append(&self.path)?;
        self.size = 0;
        self.needs_newline = false;
        Ok(())
    }

    fn put(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.file.write_all(bytes)?;
        self.size += bytes.len() as u64;
        Ok(())
    }

    /// Append raw stderr bytes, starting each line with `now()` and a space.
    fn write(&mut self, mut bytes: &[u8], now: &mut impl FnMut() -> String) -> io::Result<()> {
        while !bytes.is_empty() {
            if self.at_line_start {
                if self.size > self.max {
                    self.rotate()?;
                }
                if self.needs_newline {
                    self.put(b"\n")?;
                    self.needs_newline = false;
                }
                let mut ts = now();
                ts.push(' ');
                self.put(ts.as_bytes())?;
                self.at_line_start = false;
            }
            let end = bytes
                .iter()
                .position(|&b| b == b'\n')
                .map_or(bytes.len(), |i| i + 1);
            let (line, rest) = bytes.split_at(end);
            self.put(line)?;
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
#[cfg(target_os = "macos")]
pub fn timestamp() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let secs = now.as_secs() as libc::time_t;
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
        now.subsec_millis()
    )
}

#[cfg(target_os = "macos")]
mod imp {
    use std::os::fd::RawFd;
    use std::sync::{Mutex, MutexGuard, OnceLock, TryLockError};
    use std::time::Duration;

    use super::{FILE_NAME, MAX_BYTES, Sink, timestamp};

    struct Pump {
        sink: Sink,
        /// Read end of the stderr pipe, non-blocking.
        fd: RawFd,
    }

    /// Whoever holds this lock is the only reader of the pipe, so bytes are
    /// never held outside it: `flush` taking the lock and draining sees
    /// everything written so far, in order.
    static PUMP: OnceLock<Mutex<Pump>> = OnceLock::new();

    fn lock(m: &Mutex<Pump>) -> MutexGuard<'_, Pump> {
        m.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn install() {
        // SAFETY: plain fd query.
        if unsafe { libc::isatty(2) } == 1 {
            return;
        }
        let Some(path) = crate::paths::file(FILE_NAME) else {
            return;
        };
        let sink = match Sink::open(&path, MAX_BYTES) {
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
}

/// Daemon starts recorded in the current log file, for `pluck status`
/// and the Settings window: when the file begins, how many
/// `pluck: starting` lines it holds, and the last one's time.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Starts {
    /// Timestamp of the file's first line.
    pub log_start: Option<String>,
    pub count: usize,
    pub last: Option<String>,
}

/// The line marker `main::run_daemon` logs on every start.
/// (`brand::LOG_PREFIX` is `cli_name!()` too.)
pub const START_MARKER: &str = concat!(cli_name!(), ": starting (");

/// The `YYYY-MM-DD HH:MM:SS.mmm` prefix of a log line, if it has one.
fn line_timestamp(line: &str) -> Option<&str> {
    let ts = line.get(..23)?;
    let b = ts.as_bytes();
    (b[0].is_ascii_digit() && b[4] == b'-' && b[10] == b' ' && b[19] == b'.').then_some(ts)
}

/// Pure part of `starts`.
pub fn starts_in(text: &str) -> Starts {
    let mut s = Starts::default();
    for line in text.lines() {
        if s.log_start.is_none() {
            s.log_start = line_timestamp(line).map(str::to_string);
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    const TS: &str = "2026-10-23 12:34:56.789";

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

    fn fixed() -> impl FnMut() -> String {
        || TS.to_string()
    }

    /// `YYYY-MM-DD HH:MM:SS.mmm ` at the start of `line`.
    fn starts_with_timestamp(line: &str) -> bool {
        let b = line.as_bytes();
        let shape = b"dddd-dd-dd dd:dd:dd.ddd ";
        b.len() >= shape.len()
            && shape.iter().zip(b).all(|(&s, &c)| {
                if s == b'd' {
                    c.is_ascii_digit()
                } else {
                    s == c
                }
            })
    }

    #[test]
    fn every_line_is_prefixed_across_chunk_boundaries() {
        let d = crate::paths::test_dir("log-prefix");
        let p = d.join(FILE_NAME);
        let mut sink = Sink::open(&p, MAX_BYTES).unwrap();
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

    #[cfg(target_os = "macos")]
    #[test]
    fn real_timestamps_have_the_documented_shape() {
        let d = crate::paths::test_dir("log-real-ts");
        let p = d.join(FILE_NAME);
        let mut sink = Sink::open(&p, MAX_BYTES).unwrap();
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
        Sink::open(&p, MAX_BYTES)
            .unwrap()
            .write(b"first run\n", &mut fixed())
            .unwrap();
        Sink::open(&p, MAX_BYTES)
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
    fn a_log_over_one_mib_rotates_at_open_and_the_new_file_starts_with_the_next_line() {
        let d = crate::paths::test_dir("log-rotate-open");
        let p = d.join(FILE_NAME);
        let mut old = vec![b'x'; MAX_BYTES as usize];
        old.push(b'\n'); // 1 MiB + 1 byte
        fs::write(&p, &old).unwrap();

        let mut sink = Sink::open(&p, MAX_BYTES).unwrap();
        sink.write(b"pluck: next\n", &mut fixed()).unwrap();

        assert_eq!(fs::read(rotated_path(&p)).unwrap(), old);
        assert_eq!(
            fs::read_to_string(&p).unwrap(),
            format!("{TS} pluck: next\n")
        );
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn exactly_one_mib_is_not_rotated() {
        let d = crate::paths::test_dir("log-rotate-edge");
        let p = d.join(FILE_NAME);
        let mut old = vec![b'x'; MAX_BYTES as usize - 1];
        old.push(b'\n');
        fs::write(&p, &old).unwrap();
        Sink::open(&p, MAX_BYTES).unwrap();
        assert!(!rotated_path(&p).exists());
        assert_eq!(fs::metadata(&p).unwrap().len(), MAX_BYTES);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_write_that_crosses_the_limit_rotates_before_the_next_line() {
        let d = crate::paths::test_dir("log-rotate-write");
        let p = d.join(FILE_NAME);
        let mut sink = Sink::open(&p, 64).unwrap();
        let mut now = fixed();
        sink.write(b"012345678901234567890123456789\n", &mut now)
            .unwrap(); // 55 bytes, under
        sink.write(b"still here, over the limit\n", &mut now)
            .unwrap(); // crosses
        sink.write(b"fresh file\n", &mut now).unwrap();
        let rotated = fs::read_to_string(rotated_path(&p)).unwrap();
        assert!(
            rotated.ends_with("still here, over the limit\n"),
            "{rotated:?}"
        );
        assert_eq!(
            fs::read_to_string(&p).unwrap(),
            format!("{TS} fresh file\n")
        );
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_torn_last_line_does_not_swallow_the_next_one() {
        let d = crate::paths::test_dir("log-torn");
        let p = d.join(FILE_NAME);
        fs::write(&p, "2026-10-22 23:59:59.000 pluck: half a li").unwrap();
        Sink::open(&p, MAX_BYTES)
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
