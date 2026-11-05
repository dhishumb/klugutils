//! The daemon's logs (7.1): every line of `~/.kludge/server.log` stamped,
//! panics written as stamped error records, and the one-hour retention
//! trim of every log kludge writes (`kludge_log`).
//!
//! - **The stamper** ([`install_stamper`], `kludge server --daemonize`
//!   only, and only when its stderr is a regular file - the log the client
//!   opened): fds 1 and 2 become a pipe, and a `kludge-log-stamp` thread
//!   writes each line to the log as `<stamp> <level> <text>`
//!   ([`stamp_line`]: ANSI stripped; a blank or indented line - a
//!   backtrace frame, an eyre report's body - is a continuation, left
//!   unstamped; a line that is already stamped passes as it is), under the
//!   log writers' lock. So every `eprintln!` in any crate, and every child
//!   that inherits the daemon's stderr, lands stamped. [`flush`] (at the end
//!   of `serve` and from `atexit`) drains the pipe: a sentinel line written
//!   after everything else comes back through the thread.
//! - **Panics** ([`install_panic_hook`]): before the default hook, one
//!   stamped `ERROR panic: <message> at <location>` record, so the trim
//!   keeps it a day. The sessions' `catch_unwind` is unchanged.
//! - **Retention** ([`Retention`]): on start and every 5 minutes on the
//!   server's background ticker (never a session's render loop): every log
//!   trimmed in place ([`kludge_log::trim_file`]) and `*.log.1` /
//!   `*.log.old` removed from `~/.kludge`.

use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use kludge_log::Level;

/// The line [`flush`] sends through the pipe to learn it has drained.
const SENTINEL: &[u8] = b"\x01kludge-log-drain\n";

/// One raw line (no newline) as the log gets it, its newline included.
pub(crate) fn stamp_line(raw: &str, now: SystemTime) -> String {
    let text = kludge_log::strip_ansi(raw);
    let text = text.trim_end_matches('\r');
    if kludge_log::stamp_of(text.as_bytes()).is_some()
        || text.is_empty()
        || text.starts_with([' ', '\t'])
    {
        return format!("{text}\n");
    }
    kludge_log::line(now, kludge_log::level_of(text), text)
}

/// The stamped record a panic leaves before the default hook prints it.
pub(crate) fn panic_line(now: SystemTime, message: &str, location: &str) -> String {
    kludge_log::line(
        now,
        Level::Error,
        &format!("panic: {message} at {location}"),
    )
}

/// Write [`panic_line`] to stderr (the stamper passes it through: it is
/// stamped already), then run the hook that was installed before.
pub(crate) fn install_panic_hook() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let message = if let Some(s) = info.payload().downcast_ref::<&'static str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "<opaque panic payload>".to_string()
        };
        let location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "<no location>".into());
        eprint!("{}", panic_line(SystemTime::now(), &message, &location));
        prev(info);
    }));
}

struct Stamper {
    /// A write end of the pipe kept for the sentinel.
    sentinel: i32,
    requested: AtomicU64,
    drained: Mutex<u64>,
    cv: Condvar,
}

static STAMPER: OnceLock<Stamper> = OnceLock::new();

/// Route this process's stdout and stderr through the stamper (module
/// docs). False, and nothing changed, unless stderr is a regular file.
#[cfg(unix)]
pub(crate) fn install_stamper() -> bool {
    use std::os::fd::FromRawFd;
    // SAFETY: plain fd syscalls on fds this function owns or 1 / 2.
    unsafe {
        let mut st: libc::stat = std::mem::zeroed();
        if libc::fstat(2, &mut st) != 0 || (st.st_mode & libc::S_IFMT) != libc::S_IFREG {
            return false;
        }
        let dest = libc::fcntl(2, libc::F_DUPFD_CLOEXEC, 3);
        if dest < 0 {
            return false;
        }
        let mut p = [0i32; 2];
        if libc::pipe(p.as_mut_ptr()) != 0 {
            libc::close(dest);
            return false;
        }
        libc::fcntl(p[0], libc::F_SETFD, libc::FD_CLOEXEC);
        let sentinel = libc::fcntl(p[1], libc::F_DUPFD_CLOEXEC, 3);
        if sentinel < 0 || libc::dup2(p[1], 1) < 0 || libc::dup2(p[1], 2) < 0 {
            // Put stderr back on the log.
            libc::dup2(dest, 1);
            libc::dup2(dest, 2);
            for fd in [p[0], p[1], dest, sentinel] {
                if fd >= 0 {
                    libc::close(fd);
                }
            }
            return false;
        }
        libc::close(p[1]);
        let log = std::fs::File::from_raw_fd(dest);
        let read = std::fs::File::from_raw_fd(p[0]);
        let _ = STAMPER.set(Stamper {
            sentinel,
            requested: AtomicU64::new(0),
            drained: Mutex::new(0),
            cv: Condvar::new(),
        });
        let spawned = std::thread::Builder::new()
            .name("kludge-log-stamp".into())
            .spawn(move || pump(read, log));
        if spawned.is_err() {
            return false;
        }
        libc::atexit(flush_at_exit);
    }
    true
}

#[cfg(not(unix))]
pub(crate) fn install_stamper() -> bool {
    false
}

extern "C" fn flush_at_exit() {
    flush();
}

/// The stamper thread: lines in, stamped lines out, until the pipe's last
/// writer goes.
fn pump(mut read: std::fs::File, log: std::fs::File) {
    let mut carry: Vec<u8> = Vec::new();
    let mut buf = vec![0u8; 16 * 1024];
    loop {
        let n = match read.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        carry.extend_from_slice(&buf[..n]);
        let mut out = String::new();
        let mut drained = 0u64;
        while let Some(i) = carry.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = carry.drain(..=i).collect();
            if line == SENTINEL {
                drained += 1;
                continue;
            }
            let text = String::from_utf8_lossy(&line[..line.len() - 1]);
            out.push_str(&stamp_line(&text, SystemTime::now()));
        }
        if !out.is_empty() {
            let _ = kludge_log::write_locked(&log, out.as_bytes());
        }
        if drained > 0
            && let Some(s) = STAMPER.get()
        {
            *s.drained.lock().unwrap_or_else(|e| e.into_inner()) += drained;
            s.cv.notify_all();
        }
    }
    if !carry.is_empty() {
        let text = String::from_utf8_lossy(&carry).into_owned();
        let _ = kludge_log::write_locked(&log, stamp_line(&text, SystemTime::now()).as_bytes());
    }
}

/// Wait (at most a second) until everything this process wrote to stdout
/// or stderr is in the log. A no-op without the stamper.
pub(crate) fn flush() {
    let Some(s) = STAMPER.get() else { return };
    {
        use std::io::Write;
        let _ = std::io::stdout().flush();
    }
    let want = s.requested.fetch_add(1, Ordering::SeqCst) + 1;
    #[cfg(unix)]
    // SAFETY: writing a static buffer to an fd this module owns.
    unsafe {
        libc::write(s.sentinel, SENTINEL.as_ptr().cast(), SENTINEL.len());
    }
    let deadline = Instant::now() + Duration::from_secs(1);
    let mut got = s.drained.lock().unwrap_or_else(|e| e.into_inner());
    while *got < want {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return;
        }
        got = match s.cv.wait_timeout(got, left) {
            Ok((g, _)) => g,
            Err(e) => e.into_inner().0,
        };
    }
}

/// The logs the server trims, and when it last did.
pub(crate) struct Retention {
    last: Option<Instant>,
    logs: Vec<PathBuf>,
    /// Where rotated logs are removed (`~/.kludge`).
    dir: Option<PathBuf>,
}

impl Retention {
    /// Over `logs`, removing rotated ones in `dir`.
    pub(crate) fn new(logs: Vec<PathBuf>, dir: Option<PathBuf>) -> Self {
        Self {
            last: None,
            logs,
            dir,
        }
    }

    /// The server's: `server.log`, `dap.log` (and a configured trace path,
    /// and `/tmp/kludge-dap.log` when it is this user's), `draft.log`.
    pub(crate) fn for_server(trace: Option<PathBuf>) -> Self {
        let dir = dirs::home_dir().map(|h| h.join(".kludge"));
        let mut logs: Vec<PathBuf> = Vec::new();
        if let Ok(p) = crate::paths::server_log_path() {
            logs.push(p);
        }
        if let Some(d) = &dir {
            logs.push(d.join("dap.log"));
            logs.push(d.join("draft.log"));
        }
        logs.extend(trace);
        let tmp = PathBuf::from("/tmp/kludge-dap.log");
        if owned_by_me(&tmp) {
            logs.push(tmp);
        }
        logs.sort();
        logs.dedup();
        Self::new(logs, dir)
    }

    /// Whether a trim is due at `now` (the first call always is).
    pub(crate) fn due(&self, now: Instant) -> bool {
        self.last
            .is_none_or(|l| now.saturating_duration_since(l) >= kludge_log::EVERY)
    }

    /// Trim when due; the lines worth logging (a removal, a failure).
    pub(crate) fn tick(&mut self, now: Instant, wall: SystemTime) -> Vec<String> {
        if !self.due(now) {
            return Vec::new();
        }
        self.last = Some(now);
        let mut lines = Vec::new();
        if let Some(d) = &self.dir {
            for p in kludge_log::remove_rotated(d) {
                lines.push(format!("log: removed the rotated {}", p.display()));
            }
        }
        for p in &self.logs {
            if let Err(e) = kludge_log::trim_file(p, wall) {
                lines.push(format!("log: could not trim {}: {e}", p.display()));
            }
        }
        lines
    }
}

#[cfg(unix)]
fn owned_by_me(p: &std::path::Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: geteuid has no preconditions.
    std::fs::symlink_metadata(p).is_ok_and(|m| m.is_file() && m.uid() == unsafe { libc::geteuid() })
}

#[cfg(not(unix))]
fn owned_by_me(_: &std::path::Path) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> SystemTime {
        std::time::UNIX_EPOCH + Duration::from_secs(1_793_890_800)
    }

    #[test]
    fn lines_are_stamped_once_and_continuations_kept() {
        assert_eq!(
            stamp_line("kludge server: session 3 ended", now()),
            "2026-11-05T15:00:00.000000Z  INFO kludge server: session 3 ended\n"
        );
        assert_eq!(
            stamp_line("\x1b[31mError:\x1b[0m ", now()),
            "2026-11-05T15:00:00.000000Z ERROR Error: \n"
        );
        assert_eq!(
            stamp_line("kludge: warning: recovery: the key was not sealed", now()),
            "2026-11-05T15:00:00.000000Z  WARN kludge: warning: recovery: the key was not sealed\n"
        );
        assert_eq!(
            stamp_line("   0: the store is closed", now()),
            "   0: the store is closed\n"
        );
        assert_eq!(stamp_line("", now()), "\n");
        let pre = panic_line(now(), "boom", "src/a.rs:1:2");
        assert_eq!(stamp_line(pre.trim_end(), now()), pre);
    }

    #[test]
    fn the_panic_record_is_stamped_and_kept_a_day() {
        let line = panic_line(now(), "index out of bounds", "src/app.rs:10:5");
        assert_eq!(
            line,
            "2026-11-05T15:00:00.000000Z ERROR panic: index out of bounds at src/app.rs:10:5\n"
        );
        // The default hook's lines after it, through the stamper.
        let later = now() + Duration::from_secs(1);
        let body = format!(
            "{line}{}{}",
            stamp_line(
                "thread 'kludge-session-1' panicked at src/app.rs:10:5:",
                later
            ),
            stamp_line("note: run with `RUST_BACKTRACE=1`", later),
        );
        let in_23h = now() + Duration::from_secs(23 * 3600);
        let kept = String::from_utf8(kludge_log::trim(body.as_bytes(), in_23h)).unwrap();
        assert!(kept.starts_with(&line), "{kept}");
        assert!(kept.contains("panicked at src/app.rs:10:5"), "{kept}");
        assert!(
            !kept.contains("RUST_BACKTRACE"),
            "an info line keeps the hour rule"
        );
        let in_25h = now() + Duration::from_secs(25 * 3600);
        assert!(kludge_log::trim(body.as_bytes(), in_25h).is_empty());
    }

    #[test]
    fn retention_runs_on_start_then_every_five_minutes() {
        let d = std::env::temp_dir().join(format!("kludge-retention-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let log = d.join("server.log");
        let old = kludge_log::line(now() - Duration::from_secs(7200), Level::Info, "old");
        let new = kludge_log::line(now(), Level::Info, "new");
        std::fs::write(&log, format!("{old}{new}")).unwrap();
        std::fs::write(d.join("draft.log.1"), "rotated").unwrap();
        let mut r = Retention::new(vec![log.clone(), d.join("missing.log")], Some(d.clone()));
        let t0 = Instant::now();
        assert!(r.due(t0));
        let lines = r.tick(t0, now());
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("draft.log.1"));
        assert_eq!(std::fs::read_to_string(&log).unwrap(), new);
        assert!(!d.join("draft.log.1").exists());
        assert!(!r.due(t0 + Duration::from_secs(299)));
        std::fs::write(&log, format!("{old}{new}")).unwrap();
        assert!(r.tick(t0 + Duration::from_secs(299), now()).is_empty());
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            format!("{old}{new}")
        );
        assert!(r.due(t0 + kludge_log::EVERY));
        r.tick(t0 + kludge_log::EVERY, now());
        assert_eq!(std::fs::read_to_string(&log).unwrap(), new);
        let _ = std::fs::remove_dir_all(&d);
    }
}
