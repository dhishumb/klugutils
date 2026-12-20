//! The window started from a terminal runs on its own, as Ermine's does:
//! `earwig` (and `earwig gui`, `earwig open FILE`) starts the same binary
//! again in its own session, its output going to `window.log` in earwig's
//! folder, waits until the window is up (at most [`READY_WAIT`]) and
//! exits 0, so the shell prompt comes back and Ctrl-C or closing the
//! terminal leaves the window alone.
//!
//! - Only when stderr is a terminal: a start with no terminal (scripts,
//!   tests, a launcher that reads the output) keeps the window in the
//!   foreground, as `--foreground` and `EARWIG_FOREGROUND=1` do.
//! - A window that cannot open (no display) fails before it says it is
//!   up: the launcher sees the pipe close, prints what the window wrote
//!   and exits with its status, so the reason reaches the terminal.
//! - Anything in the way of starting it on its own (no folder for the
//!   log, no binary path, a failed spawn) keeps it in the foreground,
//!   with one line saying so.
//! - The log is bounded: trimmed to its last [`LOG_KEEP`] bytes when it
//!   passes [`LOG_MAX`], at each start and every [`TRIM_EVERY`] while the
//!   window runs.

use std::io::{Read, Seek, SeekFrom, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Set (to anything but empty) to keep the window in the terminal.
pub const FOREGROUND_ENV: &str = "EARWIG_FOREGROUND";
/// Internal: the pipe the window process writes to once its window is up.
const READY_ENV: &str = "EARWIG_WINDOW_READY_FD";
/// The window's log, in earwig's folder.
pub const LOG_NAME: &str = "window.log";
/// The log is trimmed once it is larger than this...
pub const LOG_MAX: u64 = 1024 * 1024;
/// ...to about its last this many bytes (whole lines).
pub const LOG_KEEP: u64 = 256 * 1024;
/// How often a running window trims its log.
const TRIM_EVERY: Duration = Duration::from_secs(5 * 60);
/// How long the launcher waits for the window to say it is up.
const READY_WAIT: Duration = Duration::from_secs(5);

/// The window process's end of the ready pipe (`None` in the foreground).
static READY: Mutex<Option<OwnedFd>> = Mutex::new(None);

/// Where the window's log goes: `window.log` in earwig's folder
/// (`$EARWIG_STATE_DIR`, else `$KLUG_HOME/data/earwig`).
pub fn log_path() -> PathBuf {
    earwig_core::proxy::shared::state_dir().join(LOG_NAME)
}

/// At the very start of `main`, while there is one thread: take the
/// ready pipe a launcher handed over (and the variable naming it out of
/// the environment, so nothing the window starts inherits either).
pub fn take_handed_pipe() {
    let Some(v) = std::env::var_os(READY_ENV) else {
        return;
    };
    // SAFETY: called first thing in main, before any thread exists.
    unsafe { std::env::remove_var(READY_ENV) };
    let Some(fd) = v.to_str().and_then(|s| s.parse::<RawFd>().ok()) else {
        return;
    };
    if fd <= 2 || !is_pipe(fd) {
        return;
    }
    // SAFETY: the launcher opened this pipe end for us (checked to be a
    // pipe); nothing else in this process owns it.
    let owned = unsafe { OwnedFd::from_raw_fd(fd) };
    // Not to anything the window starts: its programs must not keep the
    // launcher waiting.
    // SAFETY: fcntl on a descriptor we own.
    unsafe { libc::fcntl(owned.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) };
    *READY.lock().unwrap_or_else(|e| e.into_inner()) = Some(owned);
}

fn is_pipe(fd: RawFd) -> bool {
    // SAFETY: fstat fills a struct we own; a bad fd fails with EBADF.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    unsafe { libc::fstat(fd, &mut st) == 0 && (st.st_mode & libc::S_IFMT) == libc::S_IFIFO }
}

/// Whether this is a window process a launcher started (its output in
/// the log).
pub fn is_detached() -> bool {
    READY.lock().unwrap_or_else(|e| e.into_inner()).is_some()
}

/// The window is up: tell the launcher, which then exits. Nothing in the
/// foreground; once only.
pub fn ready() {
    if let Some(fd) = READY.lock().unwrap_or_else(|e| e.into_inner()).take() {
        let _ = std::fs::File::from(fd).write_all(b"1");
    }
}

/// A detached window keeps its log bounded while it runs.
pub fn trim_while_running() {
    let path = log_path();
    let _ = std::thread::Builder::new()
        .name("earwig-log-trim".into())
        .spawn(move || {
            loop {
                std::thread::sleep(TRIM_EVERY);
                let _ = trim_log(&path, LOG_MAX, LOG_KEEP);
            }
        });
}

/// Trim `path` in place to about its last `keep` bytes, from a line
/// start, when it is larger than `max`: true when it did. In place works
/// because the window's stdout and stderr append (`O_APPEND`): a write
/// after the trim lands at the new end, not past a hole.
pub fn trim_log(path: &Path, max: u64, keep: u64) -> std::io::Result<bool> {
    let mut f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)?;
    let len = f.metadata()?.len();
    if len <= max {
        return Ok(false);
    }
    let keep = keep.min(len);
    f.seek(SeekFrom::Start(len - keep))?;
    let mut tail = Vec::with_capacity(keep as usize);
    (&mut f).take(keep).read_to_end(&mut tail)?;
    let start = tail.iter().position(|&b| b == b'\n').map_or(0, |i| i + 1);
    let mut out = format!("earwig: {LOG_NAME} trimmed to its last lines\n").into_bytes();
    out.extend_from_slice(&tail[start..]);
    f.seek(SeekFrom::Start(0))?;
    f.write_all(&out)?;
    f.set_len(out.len() as u64)?;
    Ok(true)
}

/// Whether the window should stay attached to this process.
fn stays(foreground: bool) -> bool {
    foreground
        || std::env::var_os(FOREGROUND_ENV).is_some_and(|v| !v.is_empty())
        || !std::io::IsTerminal::is_terminal(&std::io::stderr())
}

/// For a command that opens the window: started from a terminal (and not
/// `--foreground`), start the window on its own and exit; else return
/// and let the caller open it here.
pub fn window(foreground: bool) {
    if stays(foreground) {
        return;
    }
    match start() {
        Ok(code) => std::process::exit(code),
        Err(why) => {
            eprintln!(
                "earwig: could not start the window on its own ({why}); running it in this terminal"
            )
        }
    }
}

/// Start this binary again with the same arguments in its own session,
/// output to the log; wait for it to say its window is up. The exit
/// status for the launcher, or why it could not start one.
fn start() -> Result<i32, String> {
    let dir = earwig_core::proxy::shared::state_dir();
    earwig_core::proxy::shared::ensure_state_dir(&dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    let log = dir.join(LOG_NAME);
    let _ = trim_log(&log, LOG_MAX, LOG_KEEP);
    let out = {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(&log)
            .map_err(|e| format!("{}: {e}", log.display()))?
    };
    let from = out.metadata().map(|m| m.len()).unwrap_or(0);
    let err = out.try_clone().map_err(|e| e.to_string())?;
    let exe = std::env::current_exe().map_err(|e| format!("no path to earwig: {e}"))?;
    let (reader, writer) = std::io::pipe().map_err(|e| e.to_string())?;
    // At 3 or above (a launcher with stdin or stdout closed could get a
    // pipe end at 0 or 1, which the child's stdio would overwrite).
    let writer = OwnedFd::from(writer)
        .try_clone()
        .map_err(|e| e.to_string())?;
    let wfd = writer.as_raw_fd();
    let mut cmd = Command::new(exe);
    cmd.args(std::env::args_os().skip(1))
        .env(READY_ENV, wfd.to_string())
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err);
    // SAFETY: setsid and fcntl are async-signal-safe and touch nothing
    // but this child. Its own session (no controlling terminal): neither
    // a hang-up nor Ctrl-C in the terminal reaches it. The ready pipe's
    // end is kept open across the exec, only in this child.
    unsafe {
        cmd.pre_exec(move || {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::fcntl(wfd, libc::F_SETFD, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    // Only the window holds the write end now: its exit closes the pipe.
    drop(writer);
    let pid = child.id();
    match wait_ready(&reader, READY_WAIT) {
        Wait::Ready => {
            eprintln!(
                "earwig: the window runs on its own (pid {pid}; log {}); --foreground keeps it in this terminal",
                log.display()
            );
            Ok(0)
        }
        Wait::Slow => {
            eprintln!(
                "earwig: the window is still starting, on its own (pid {pid}; log {})",
                log.display()
            );
            Ok(0)
        }
        Wait::Closed => {
            // Gone before its window was up: what it said, and its status.
            let deadline = Instant::now() + Duration::from_secs(2);
            let status = loop {
                match child.try_wait() {
                    Ok(Some(st)) => break Some(st),
                    Ok(None) if Instant::now() < deadline => {
                        std::thread::sleep(Duration::from_millis(20))
                    }
                    _ => break None,
                }
            };
            let Some(status) = status else {
                // Running, and closed the pipe without a word: up.
                eprintln!(
                    "earwig: the window runs on its own (pid {pid}; log {})",
                    log.display()
                );
                return Ok(0);
            };
            for line in said_since(&log, from) {
                eprintln!("{line}");
            }
            let code = status.code().unwrap_or(1);
            if code == 0 {
                return Ok(0);
            }
            eprintln!(
                "earwig: the window did not open ({status}); its output is in {}",
                log.display()
            );
            Ok(code)
        }
    }
}

enum Wait {
    /// The window said it is up.
    Ready,
    /// No word within the wait.
    Slow,
    /// The pipe closed without a word.
    Closed,
}

fn wait_ready(reader: &std::io::PipeReader, within: Duration) -> Wait {
    let deadline = Instant::now() + within;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Wait::Slow;
        }
        let mut p = libc::pollfd {
            fd: reader.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let ms = left.as_millis().clamp(1, i32::MAX as u128) as libc::c_int;
        // SAFETY: one pollfd we own.
        let n = unsafe { libc::poll(&mut p, 1, ms) };
        if n < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Wait::Slow;
        }
        if n == 0 {
            return Wait::Slow;
        }
        let mut b = [0u8; 1];
        return match (&*reader).read(&mut b) {
            Ok(1) => Wait::Ready,
            Ok(_) => Wait::Closed,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => Wait::Closed,
        };
    }
}

/// The log's lines written after byte `from` (the last 40 of them).
fn said_since(log: &Path, from: u64) -> Vec<String> {
    let Ok(mut f) = std::fs::File::open(log) else {
        return Vec::new();
    };
    if f.seek(SeekFrom::Start(from)).is_err() {
        return Vec::new();
    }
    let mut b = Vec::new();
    let _ = f.take(64 * 1024).read_to_end(&mut b);
    let text = String::from_utf8_lossy(&b);
    let lines: Vec<String> = text.lines().map(str::to_string).collect();
    let skip = lines.len().saturating_sub(40);
    lines.into_iter().skip(skip).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("earwig-detach-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_small_log_is_left_alone() {
        let d = scratch("small");
        let p = d.join(LOG_NAME);
        std::fs::write(&p, "one\ntwo\n").unwrap();
        assert!(!trim_log(&p, 100, 10).unwrap());
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "one\ntwo\n");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_large_log_keeps_its_last_whole_lines_and_appends_after_them() {
        let d = scratch("large");
        let p = d.join(LOG_NAME);
        let text: String = (0..1000).map(|i| format!("line {i:04}\n")).collect();
        std::fs::write(&p, &text).unwrap();
        // An appending writer, as the window's stderr is.
        let mut w = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
        assert!(trim_log(&p, 4000, 100).unwrap());
        let after = std::fs::read_to_string(&p).unwrap();
        assert!(after.len() <= 100 + 60, "{}", after.len());
        assert!(after.starts_with("earwig: window.log trimmed"), "{after}");
        assert!(after.ends_with("line 0999\n"), "{after}");
        assert!(after.lines().skip(1).all(|l| l.starts_with("line ")));
        writeln!(w, "later").unwrap();
        let after = std::fs::read_to_string(&p).unwrap();
        assert!(after.ends_with("line 0999\nlater\n"), "{after}");
        assert!(!after.contains('\0'), "a hole after the trim");
        // Bounded however often it grows.
        for _ in 0..50 {
            w.write_all(text.as_bytes()).unwrap();
            trim_log(&p, 4000, 100).unwrap();
            assert!(std::fs::metadata(&p).unwrap().len() <= 4000);
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn no_log_is_an_error_not_a_panic() {
        let d = scratch("none");
        assert!(trim_log(&d.join("missing"), 10, 5).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }
}
