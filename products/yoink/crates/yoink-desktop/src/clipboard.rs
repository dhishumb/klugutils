//! A copied secret on the system clipboard, cleared after a while.
//!
//! `yoink get --copy` exits at once, so nothing in its own process can
//! clear the copy later (until 2.4.1 macOS tried with a thread, which died
//! with the process: the copy was never cleared). On macOS and Linux the
//! copy is handed to a short-lived helper instead: this binary again as
//! `yoink serve-clipboard <secs>` (hidden), in a session of its own, the
//! text on its stdin (never in argv or the environment), held in memory
//! that is zeroed when it is let go ([`read_secret`]). The helper puts the
//! text on the clipboard (marked for clipboard managers to leave out of
//! their history), says `ok` on stdout, and then:
//!
//! - **macOS:** looks at the pasteboard's change count every
//!   [`POLL`]. Anything copied since (another program, or a second yoink
//!   copy, whose helper then takes over) changes it: the helper exits and
//!   touches nothing. At the clear time, when nothing has, it clears the
//!   pasteboard if it still holds the text, and exits. So at most one
//!   clearer is alive, a moment after a new copy. The text is read back
//!   only while the change count says it is the helper's own, so it never
//!   reads another program's copy.
//! - **Linux (X11):** a selection lives only while its owner does, so the
//!   helper serves it until another program takes the selection (a second
//!   copy's helper does, and the first then exits) or the clear time
//!   passes; then, if it still owns the selection and it still holds the
//!   text, it clears it, and exits.
//!
//! The clear time is the vault's `clipboard_clear_secs`, at most 24 h
//! ([`yoink_core::model::MAX_HOLD_SECS`]), counted on the wall clock too,
//! so a machine asleep in between clears on waking. Whatever happens, the
//! helper exits [`GRACE`] after it (a watchdog thread), so it can neither
//! hang nor pile up.
//!
//! Debug builds only: `YOINK_TEST_CLIPBOARD=<file>` puts a file in place
//! of the clipboard ([`FileBoard`]), so tests never touch the real one.
//!
//! Best-effort: a clipboard manager may keep its own history regardless,
//! and the platform's own copy of the text (arboard's buffer on Linux,
//! the NSString and the pasteboard server's on macOS) is not ours to zero.

use crate::clock::{Clock, Since};
use std::io::{Read, Write};
use std::time::Duration;
use yoink_core::model::MAX_HOLD_SECS;
use yoink_core::{Error, Result};
use zeroize::{Zeroize, Zeroizing};

/// How long the parent waits for the helper's `ok`.
#[cfg(unix)]
const HELPER_READY: Duration = Duration::from_secs(5);
/// How often the macOS clearer looks whether a newer copy replaced ours.
pub const POLL: Duration = Duration::from_millis(250);
/// The helper exits this long after its clear time, whatever it is doing.
pub const GRACE: Duration = Duration::from_secs(5);
/// The most the helper takes on its stdin.
pub const MAX_TEXT: usize = 1 << 20;
/// Debug builds: a file standing in for the clipboard.
pub const TEST_BOARD_VAR: &str = "YOINK_TEST_CLIPBOARD";

/// `clear_after` within 1 s and 24 h.
pub fn bounded(clear_after: Duration) -> Duration {
    clear_after.clamp(Duration::from_secs(1), Duration::from_secs(MAX_HOLD_SECS))
}

/// A clipboard as the clearer sees it.
pub trait Board {
    /// Put `text` on it; its stamp afterwards.
    fn put(&mut self, text: &str) -> Result<u64>;
    /// A number every write changes, by anyone (`None`: unreadable).
    fn stamp(&mut self) -> Option<u64>;
    /// Whether it holds exactly `text`.
    fn holds(&mut self, text: &str) -> bool;
    /// Empty it.
    fn clear(&mut self);
}

/// How a helper's watch ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// The clear time came with the text still there: cleared.
    Cleared,
    /// Something else was copied first: left alone.
    Replaced,
}

/// Watch `board`, which holds `text` at `stamp`, until `clear_after` (at
/// most 24 h) on `clock` or until anything else is copied, looking every
/// [`POLL`]; clear it in the first case only, and only if the stamp and
/// the text are still ours.
pub fn watch(
    board: &mut dyn Board,
    clock: &dyn Clock,
    text: &str,
    stamp: u64,
    clear_after: Duration,
) -> Ended {
    let clear_after = bounded(clear_after);
    loop {
        let now = clock.elapsed();
        if now >= clear_after {
            break;
        }
        clock.sleep(POLL.min(clear_after - now));
        if board.stamp() != Some(stamp) {
            return Ended::Replaced;
        }
    }
    // The stamp first: the text is read back only while it is still ours.
    if board.stamp() == Some(stamp) && board.holds(text) {
        board.clear();
        Ended::Cleared
    } else {
        Ended::Replaced
    }
}

/// The helper's work on a polled board: put `text` there, say `ok` (or
/// `error: …`) on `out`, and [`watch`] it.
pub fn serve_on(
    board: &mut dyn Board,
    clock: &dyn Clock,
    text: &str,
    clear_after: Duration,
    out: &mut dyn Write,
) -> Result<Ended> {
    let stamp = match board.put(text) {
        Ok(s) => s,
        Err(e) => {
            say_error(out, &e);
            return Err(e);
        }
    };
    let _ = writeln!(out, "ok");
    let _ = out.flush();
    Ok(watch(board, clock, text, stamp, clear_after))
}

/// The helper's `error: …` line; the parent makes it its own error again.
fn say_error(out: &mut dyn Write, e: &Error) {
    let _ = match e {
        Error::Clipboard(m) => writeln!(out, "error: {m}"),
        e => writeln!(out, "error: {e}"),
    };
}

/// Read the text from `r` (at most `limit` bytes) into memory that is
/// zeroed when it is let go, also each buffer it outgrows on the way.
pub fn read_secret(mut r: impl Read, limit: usize) -> Result<Zeroizing<String>> {
    let mut buf = Zeroizing::new(Vec::with_capacity(256));
    let mut chunk = Zeroizing::new([0u8; 256]);
    loop {
        let n = match r.read(&mut chunk[..]) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        };
        let len = buf.len() + n;
        if len > limit {
            return Err(Error::Clipboard(format!("more than {limit} bytes to copy")));
        }
        if len > buf.capacity() {
            // Grown by hand: Vec's own growth would free the old buffer
            // with the text still in it.
            let mut bigger = Zeroizing::new(Vec::with_capacity(len.max(buf.capacity() * 2)));
            bigger.extend_from_slice(&buf);
            buf = bigger;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    match String::from_utf8(std::mem::take(&mut *buf)) {
        Ok(s) => Ok(Zeroizing::new(s)),
        Err(e) => {
            e.into_bytes().zeroize();
            Err(Error::Clipboard("the text to copy is not UTF-8".into()))
        }
    }
}

/// Copy `text` to the system clipboard through the helper (see the module
/// docs) and return once it holds it; it is cleared after `clear_after`
/// (at most 24 h) unless something else has been copied since.
#[cfg(unix)]
pub fn copy_with_autoclear(text: &str, clear_after: Duration) -> Result<()> {
    use std::io::{BufRead, BufReader};
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};

    let exe = std::env::current_exe().map_err(|e| Error::Clipboard(e.to_string()))?;
    let mut cmd = Command::new(exe);
    cmd.arg("serve-clipboard")
        .arg(bounded(clear_after).as_secs().to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .current_dir("/");
    // SAFETY: setsid is async-signal-safe and touches no memory of ours.
    // The helper leaves the terminal's session, so closing the terminal
    // (or the TUI's teardown) does not end the copy early.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| Error::Clipboard(format!("the clipboard helper did not start: {e}")))?;
    if let Some(mut stdin) = child.stdin.take() {
        // Dropped at the end of this block: EOF ends the text.
        if let Err(e) = stdin.write_all(text.as_bytes()) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Error::Clipboard(format!("the clipboard helper: {e}")));
        }
    }
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(Error::Clipboard(
            "the clipboard helper has no stdout".into(),
        ));
    };
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = BufReader::new(stdout).read_line(&mut line);
        let _ = tx.send(line);
    });
    let Ok(line) = rx.recv_timeout(HELPER_READY) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(Error::Clipboard(format!(
            "the clipboard helper did not answer within {}s",
            HELPER_READY.as_secs()
        )));
    };
    let line = line.trim();
    if line == "ok" {
        // It holds the copy on its own from here. Reaped on a thread, so
        // a long-lived caller (the TUI) leaves no zombie; a short one
        // exits first and init reaps it.
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        return Ok(());
    }
    let _ = child.wait();
    Err(Error::Clipboard(if line.is_empty() {
        "the clipboard helper exited without taking the clipboard".into()
    } else {
        line.trim_start_matches("error: ").to_string()
    }))
}

/// Elsewhere (Windows): a thread of this process clears it, so only while
/// the process lives (the TUI); `get --copy` cannot clear it there.
#[cfg(not(unix))]
pub fn copy_with_autoclear(text: &str, clear_after: Duration) -> Result<()> {
    use arboard::Clipboard;
    let mut cb = Clipboard::new().map_err(|e| Error::Clipboard(e.to_string()))?;
    cb.set_text(text)
        .map_err(|e| Error::Clipboard(e.to_string()))?;
    let value = Zeroizing::new(text.to_string());
    let clear_after = bounded(clear_after);
    std::thread::spawn(move || {
        std::thread::sleep(clear_after);
        if let Ok(mut cb) = Clipboard::new()
            && let Ok(current) = cb.get_text().map(Zeroizing::new)
            && *current == *value
        {
            let _ = cb.clear();
        }
    });
    Ok(())
}

/// The helper, `yoink serve-clipboard <secs>`: read the text from stdin,
/// put it on the clipboard, say `ok`, and clear it after `secs` (at most
/// 24 h) if it is still ours (see the module docs).
pub fn serve(secs: u64) -> Result<()> {
    let text = read_secret(std::io::stdin().lock(), MAX_TEXT)?;
    let clear_after = bounded(Duration::from_secs(secs));
    exit_after(clear_after + GRACE);
    let mut out = std::io::stdout();
    if let Some(mut board) = FileBoard::from_env() {
        serve_on(&mut board, &Since::now(), &text, clear_after, &mut out)?;
        return Ok(());
    }
    platform::serve(&text, clear_after, &mut out)
}

/// The watchdog: end the process once `limit` has passed (wall clock
/// included), whatever the main thread is waiting on. On Linux the
/// selection goes with it.
fn exit_after(limit: Duration) {
    let since = Since::now();
    let _ = std::thread::Builder::new()
        .name("exit-after".into())
        .spawn(move || {
            loop {
                let e = since.elapsed();
                if e >= limit {
                    std::process::exit(0);
                }
                std::thread::sleep((limit - e).min(Duration::from_secs(1)));
            }
        });
}

/// Debug builds: a file for the clipboard (`YOINK_TEST_CLIPBOARD`). The
/// text is the file; `<file>.stamp` counts the writes; `<file>.pid` is the
/// process that last put text there.
pub struct FileBoard {
    path: std::path::PathBuf,
}

impl FileBoard {
    /// The test board, in a debug build when `YOINK_TEST_CLIPBOARD` is set;
    /// a release build never has one.
    pub fn from_env() -> Option<FileBoard> {
        if !cfg!(debug_assertions) {
            return None;
        }
        let path = std::env::var_os(TEST_BOARD_VAR).filter(|v| !v.is_empty())?;
        Some(FileBoard { path: path.into() })
    }

    fn side(&self, ext: &str) -> std::path::PathBuf {
        let mut p = self.path.clone().into_os_string();
        p.push(ext);
        p.into()
    }

    fn write(&mut self, text: &str) -> Result<u64> {
        std::fs::write(&self.path, text.as_bytes())?;
        let n = self.stamp().unwrap_or(0) + 1;
        std::fs::write(self.side(".stamp"), n.to_string())?;
        Ok(n)
    }
}

impl Board for FileBoard {
    fn put(&mut self, text: &str) -> Result<u64> {
        let n = self.write(text)?;
        std::fs::write(self.side(".pid"), std::process::id().to_string())?;
        Ok(n)
    }

    fn stamp(&mut self) -> Option<u64> {
        std::fs::read_to_string(self.side(".stamp"))
            .ok()?
            .trim()
            .parse()
            .ok()
    }

    fn holds(&mut self, text: &str) -> bool {
        std::fs::read(&self.path)
            .map(Zeroizing::new)
            .is_ok_and(|b| b.as_slice() == text.as_bytes())
    }

    fn clear(&mut self) {
        let _ = self.write("");
    }
}

#[cfg(target_os = "macos")]
mod platform {
    //! A pasteboard through AppKit: the general one for the helper, a
    //! private one (`pasteboardWithUniqueName`) for the tests, so no test
    //! touches the user's clipboard. Its change count (never its text)
    //! says whether anything else was copied since.
    use super::{Board, serve_on};
    use crate::clock::Since;
    use objc2::rc::{Retained, autoreleasepool};
    use objc2::{ClassType, msg_send};
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};
    use objc2_foundation::NSString;
    use std::io::Write;
    use std::time::Duration;
    use yoink_core::{Error, Result};

    /// The type clipboard managers leave out of their history
    /// (nspasteboard.org), as arboard's `exclude_from_history` writes it.
    const CONCEALED: &str = "org.nspasteboard.ConcealedType";

    pub struct Pasteboard {
        pb: Retained<NSPasteboard>,
        /// A private one, let go from the pasteboard server on drop.
        unique: bool,
    }

    impl Drop for Pasteboard {
        fn drop(&mut self) {
            if self.unique {
                // SAFETY: releaseGlobally takes nothing and returns nothing.
                let () = unsafe { msg_send![&*self.pb, releaseGlobally] };
            }
        }
    }

    impl Pasteboard {
        /// The general pasteboard; an error where there is none (a
        /// launchd daemon), where AppKit gives nil despite its docs.
        pub fn general() -> Result<Pasteboard> {
            let pb: Option<Retained<NSPasteboard>> = autoreleasepool(|_| {
                // SAFETY: generalPasteboard takes nothing and returns an
                // NSPasteboard or nil.
                unsafe { msg_send![NSPasteboard::class(), generalPasteboard] }
            });
            pb.map(|pb| Pasteboard { pb, unique: false })
                .ok_or_else(|| Error::Clipboard("no clipboard here (no pasteboard)".into()))
        }

        /// A pasteboard of its own (tests), let go when dropped.
        #[cfg(test)]
        pub fn unique() -> Pasteboard {
            Pasteboard {
                pb: autoreleasepool(|_| NSPasteboard::pasteboardWithUniqueName()),
                unique: true,
            }
        }

        /// The pasteboard itself (a test writes to it as another program).
        #[cfg(test)]
        pub fn raw(&self) -> &NSPasteboard {
            &self.pb
        }

        /// Whether the copy is marked concealed.
        #[cfg(test)]
        pub fn is_concealed(&self) -> bool {
            autoreleasepool(|_| {
                self.pb
                    .stringForType(&NSString::from_str(CONCEALED))
                    .is_some()
            })
        }
    }

    impl Board for Pasteboard {
        fn put(&mut self, text: &str) -> Result<u64> {
            autoreleasepool(|_| {
                self.pb.clearContents();
                // SAFETY: an AppKit constant, read only.
                let string_type = unsafe { NSPasteboardTypeString };
                if !self
                    .pb
                    .setString_forType(&NSString::from_str(text), string_type)
                {
                    return Err(Error::Clipboard("the pasteboard refused the text".into()));
                }
                self.pb
                    .setString_forType(&NSString::from_str(""), &NSString::from_str(CONCEALED));
                Ok(())
            })?;
            self.stamp()
                .ok_or_else(|| Error::Clipboard("no pasteboard change count".into()))
        }

        fn stamp(&mut self) -> Option<u64> {
            u64::try_from(autoreleasepool(|_| self.pb.changeCount())).ok()
        }

        fn holds(&mut self, text: &str) -> bool {
            autoreleasepool(|pool| {
                // SAFETY: an AppKit constant, read only.
                let string_type = unsafe { NSPasteboardTypeString };
                self.pb.stringForType(string_type).is_some_and(|s| {
                    // SAFETY: the &str is used only inside this pool.
                    // Compared in place: no Rust copy of the text is made.
                    let held = unsafe { s.to_str(pool) };
                    held == text
                })
            })
        }

        fn clear(&mut self) {
            autoreleasepool(|_| {
                self.pb.clearContents();
            });
        }
    }

    pub fn serve(text: &str, clear_after: Duration, out: &mut dyn Write) -> Result<()> {
        let mut board = match Pasteboard::general() {
            Ok(b) => b,
            Err(e) => {
                super::say_error(out, &e);
                return Err(e);
            }
        };
        serve_on(&mut board, &Since::now(), text, clear_after, out).map(|_| ())
    }

    #[cfg(test)]
    mod tests {
        use super::super::{Ended, watch};
        use super::*;
        use crate::clock::FakeClock;

        /// The real AppKit path, on a private pasteboard: cleared at the
        /// timeout while it is ours, left alone once another program
        /// copied, marked concealed.
        #[test]
        fn a_private_pasteboard_is_cleared_only_while_the_copy_is_ours() {
            let mut b = Pasteboard::unique();
            let stamp = b.put("fixture-copy").unwrap();
            assert_eq!(b.stamp(), Some(stamp), "a look does not change it");
            assert!(b.holds("fixture-copy") && !b.holds("fixture"));
            assert!(b.is_concealed());
            let ended = watch(
                &mut b,
                &FakeClock::new(),
                "fixture-copy",
                stamp,
                Duration::from_secs(2),
            );
            assert_eq!(ended, Ended::Cleared);
            assert!(!b.holds("fixture-copy"));

            let stamp = b.put("fixture-copy").unwrap();
            // Another program copies, the same text even.
            autoreleasepool(|_| {
                let pb = b.raw();
                pb.clearContents();
                // SAFETY: an AppKit constant, read only.
                pb.setString_forType(&NSString::from_str("fixture-copy"), unsafe {
                    NSPasteboardTypeString
                });
            });
            assert_ne!(b.stamp(), Some(stamp));
            let ended = watch(
                &mut b,
                &FakeClock::new(),
                "fixture-copy",
                stamp,
                Duration::from_secs(2),
            );
            assert_eq!(ended, Ended::Replaced);
            assert!(b.holds("fixture-copy"), "the other copy stays");
        }
    }
}

#[cfg(target_os = "linux")]
mod platform {
    //! The X11 CLIPBOARD selection, served by this process until another
    //! program takes it or the clear time passes.
    use arboard::{Clipboard, SetExtLinux};
    use std::io::Write;
    use std::time::{Duration, Instant};
    use yoink_core::{Error, Result};
    use zeroize::Zeroizing;

    pub fn serve(text: &str, clear_after: Duration, out: &mut dyn Write) -> Result<()> {
        let mut cb = match Clipboard::new() {
            Ok(cb) => cb,
            Err(e) => {
                let _ = writeln!(out, "error: no clipboard here ({e})");
                return Err(Error::Clipboard(e.to_string()));
            }
        };
        // Taken now, without waiting, so the parent hears `ok` only once
        // the selection is ours.
        if let Err(e) = cb.set().exclude_from_history().text(text) {
            let _ = writeln!(out, "error: {e}");
            return Err(Error::Clipboard(e.to_string()));
        }
        let _ = writeln!(out, "ok");
        let _ = out.flush();
        let now = Instant::now();
        // At most 24 h on (`bounded`), which an Instant always holds; the
        // watchdog ends the process on the wall clock as well.
        let deadline = now.checked_add(clear_after).unwrap_or(now);
        // Serve until another owner takes it (arboard wakes us) or the
        // deadline passes. Setting the same text again keeps the ownership.
        let _ = cb
            .set()
            .exclude_from_history()
            .wait_until(deadline)
            .text(text);
        if Instant::now() < deadline {
            // Another program owns the clipboard now: nothing of ours to clear.
            return Ok(());
        }
        if cb
            .get_text()
            .map(Zeroizing::new)
            .is_ok_and(|t| t.as_str() == text)
        {
            let _ = cb.clear();
        }
        Ok(())
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod platform {
    use std::io::Write;
    use std::time::Duration;
    use yoink_core::{Error, Result};

    pub fn serve(_text: &str, _clear_after: Duration, _out: &mut dyn Write) -> Result<()> {
        Err(Error::Usage(
            "serve-clipboard is the macOS and Linux clipboard helper; nothing to serve here".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::FakeClock;
    use std::cell::Cell;
    use std::rc::Rc;

    /// A clipboard in memory. `other_at`: another program copies at that
    /// time on the shared clock (`now`).
    struct MemBoard {
        text: Zeroizing<String>,
        stamp: u64,
        now: Rc<Cell<Duration>>,
        other_at: Option<(Duration, &'static str)>,
        cleared_at: Option<Duration>,
    }

    impl MemBoard {
        fn new(now: Rc<Cell<Duration>>) -> MemBoard {
            MemBoard {
                text: Zeroizing::new(String::new()),
                stamp: 7,
                now,
                other_at: None,
                cleared_at: None,
            }
        }

        fn tick(&mut self) {
            if let Some((at, what)) = self.other_at
                && self.now.get() >= at
            {
                self.other_at = None;
                *self.text = what.to_string();
                self.stamp += 1;
            }
        }
    }

    impl Board for MemBoard {
        fn put(&mut self, text: &str) -> Result<u64> {
            *self.text = text.to_string();
            self.stamp += 1;
            Ok(self.stamp)
        }
        fn stamp(&mut self) -> Option<u64> {
            self.tick();
            Some(self.stamp)
        }
        fn holds(&mut self, text: &str) -> bool {
            self.tick();
            self.text.as_str() == text
        }
        fn clear(&mut self) {
            self.text.zeroize();
            self.stamp += 1;
            self.cleared_at = Some(self.now.get());
        }
    }

    /// A [`FakeClock`] whose time the board sees too.
    struct Shared {
        clock: FakeClock,
        now: Rc<Cell<Duration>>,
    }

    impl Clock for Shared {
        fn elapsed(&self) -> Duration {
            self.clock.elapsed()
        }
        fn sleep(&self, d: Duration) {
            self.clock.sleep(d);
            self.now.set(self.clock.elapsed());
        }
    }

    fn setup() -> (MemBoard, Shared) {
        let now = Rc::new(Cell::new(Duration::ZERO));
        let clock = Shared {
            clock: FakeClock::new(),
            now: now.clone(),
        };
        (MemBoard::new(now), clock)
    }

    const TEXT: &str = "fixture-copy";

    #[test]
    fn the_copy_is_cleared_at_the_clear_time_and_not_before() {
        let (mut b, c) = setup();
        let mut out = Vec::new();
        let ended = serve_on(&mut b, &c, TEXT, Duration::from_secs(15), &mut out).unwrap();
        assert_eq!(out, b"ok\n");
        assert_eq!(ended, Ended::Cleared);
        assert_eq!(b.cleared_at, Some(Duration::from_secs(15)));
        assert!(b.text.is_empty());
    }

    #[test]
    fn a_newer_copy_ends_the_watch_at_once_and_is_left_alone() {
        let (mut b, c) = setup();
        b.other_at = Some((Duration::from_secs(3), "someone else's text"));
        let mut out = Vec::new();
        let ended = serve_on(&mut b, &c, TEXT, Duration::from_secs(15), &mut out).unwrap();
        assert_eq!(ended, Ended::Replaced);
        assert_eq!(b.cleared_at, None);
        assert_eq!(b.text.as_str(), "someone else's text");
        // Gone within one look after it: at most one clearer alive.
        assert!(
            c.elapsed() <= Duration::from_secs(3) + POLL,
            "{:?}",
            c.elapsed()
        );
    }

    #[test]
    fn the_same_text_copied_again_by_another_is_still_left_alone() {
        let (mut b, c) = setup();
        b.other_at = Some((Duration::from_secs(1), TEXT));
        let mut out = Vec::new();
        let ended = serve_on(&mut b, &c, TEXT, Duration::from_secs(15), &mut out).unwrap();
        assert_eq!((ended, b.cleared_at), (Ended::Replaced, None));
    }

    #[test]
    fn never_is_a_day_and_a_machine_asleep_clears_on_waking() {
        let (mut b, c) = setup();
        let mut out = Vec::new();
        let ended = serve_on(&mut b, &c, TEXT, Duration::from_secs(u64::MAX), &mut out).unwrap();
        assert_eq!(ended, Ended::Cleared);
        assert_eq!(b.cleared_at, Some(Duration::from_secs(MAX_HOLD_SECS)));

        // Asleep for two days a second in: the next look clears it.
        let (mut b, c) = setup();
        let stamp = b.put(TEXT).unwrap();
        c.sleep(Duration::from_secs(1));
        c.clock.jump(Duration::from_secs(2 * 86_400));
        assert_eq!(
            watch(&mut b, &c, TEXT, stamp, Duration::from_secs(60)),
            Ended::Cleared
        );
    }

    #[test]
    fn a_board_that_refuses_says_error_and_watches_nothing() {
        struct No;
        impl Board for No {
            fn put(&mut self, _: &str) -> Result<u64> {
                Err(Error::Clipboard("no pasteboard".into()))
            }
            fn stamp(&mut self) -> Option<u64> {
                None
            }
            fn holds(&mut self, _: &str) -> bool {
                false
            }
            fn clear(&mut self) {
                panic!("nothing to clear");
            }
        }
        let mut out = Vec::new();
        assert!(
            serve_on(
                &mut No,
                &FakeClock::new(),
                TEXT,
                Duration::from_secs(1),
                &mut out
            )
            .is_err()
        );
        assert_eq!(String::from_utf8(out).unwrap(), "error: no pasteboard\n");
    }

    #[test]
    fn read_secret_takes_the_whole_text_and_refuses_too_much_or_not_utf8() {
        let long = "x".repeat(5000);
        assert_eq!(
            read_secret(long.as_bytes(), MAX_TEXT).unwrap().as_str(),
            long
        );
        assert_eq!(read_secret(&b""[..], 10).unwrap().as_str(), "");
        assert!(read_secret(long.as_bytes(), 4999).is_err());
        assert!(read_secret(&[0xff, 0xfe][..], 10).is_err());
    }
}
