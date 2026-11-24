//! A copied secret on the system clipboard, cleared after a while.
//!
//! - **macOS:** the pasteboard keeps the copy after yoink exits. A
//!   detached thread overwrites it with nothing after `clear_after` if it
//!   still holds the value (while the process lives).
//! - **Linux (X11):** a selection lives only while its owner does, and
//!   `yoink get --copy` exits at once, so the copy would vanish with it.
//!   It is handed to a short-lived helper instead: this binary again as
//!   `yoink serve-clipboard <secs>` (hidden), in a session of its own,
//!   the text on its stdin (never in argv or the environment). The helper
//!   takes the CLIPBOARD selection (marked for clipboard managers to
//!   leave out of their history), says `ok` on stdout, and serves it
//!   until another program takes the selection or `clear_after` passes;
//!   then, if it still owns the selection and it still holds the value,
//!   it clears it, and exits. A second copy's helper takes the selection
//!   from the first, which then exits.
//!
//! Best-effort: a clipboard manager may keep its own history regardless.

use std::time::Duration;
use yoink_core::{Error, Result};

/// How long the parent waits for the helper's `ok`.
#[cfg(target_os = "linux")]
const HELPER_READY: Duration = Duration::from_secs(5);

/// Copy `text` to the system clipboard and clear it after `clear_after`
/// if it still holds `text`.
#[cfg(not(target_os = "linux"))]
pub fn copy_with_autoclear(text: &str, clear_after: Duration) -> Result<()> {
    use arboard::Clipboard;
    let mut cb = Clipboard::new().map_err(|e| Error::Clipboard(e.to_string()))?;
    cb.set_text(text.to_string())
        .map_err(|e| Error::Clipboard(e.to_string()))?;

    let value = text.to_string();
    std::thread::spawn(move || {
        std::thread::sleep(clear_after);
        if let Ok(mut cb) = Clipboard::new()
            && let Ok(current) = cb.get_text()
            && current == value
        {
            let _ = cb.set_text(String::new());
        }
    });
    Ok(())
}

/// Copy `text` to the X11 clipboard through the helper (see the module
/// docs) and return once it serves it; it is cleared after
/// `clear_after` unless another program has taken the selection.
#[cfg(target_os = "linux")]
pub fn copy_with_autoclear(text: &str, clear_after: Duration) -> Result<()> {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};

    let exe = std::env::current_exe().map_err(|e| Error::Clipboard(e.to_string()))?;
    let mut cmd = Command::new(exe);
    cmd.arg("serve-clipboard")
        .arg(clear_after.as_secs().max(1).to_string())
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
        stdin
            .write_all(text.as_bytes())
            .map_err(|e| Error::Clipboard(format!("the clipboard helper: {e}")))?;
    }
    let Some(stdout) = child.stdout.take() else {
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
        // It serves the copy on its own from here. Reaped on a thread, so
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

/// The helper (`yoink serve-clipboard <secs>`, Linux): read the text from
/// stdin, take the CLIPBOARD selection, say `ok`, serve it until another
/// program takes it or `secs` pass, then clear it if it is still ours.
#[cfg(target_os = "linux")]
pub fn serve(secs: u64) -> Result<()> {
    use arboard::{Clipboard, SetExtLinux};
    use std::io::{Read, Write};
    use std::time::Instant;
    use zeroize::Zeroizing;

    let mut text = Zeroizing::new(String::new());
    std::io::stdin().read_to_string(&mut text)?;
    let mut out = std::io::stdout();
    let mut cb = match Clipboard::new() {
        Ok(cb) => cb,
        Err(e) => {
            let _ = writeln!(out, "error: no clipboard here ({e})");
            return Err(Error::Clipboard(e.to_string()));
        }
    };
    // Taken now, without waiting, so the parent hears `ok` only once the
    // selection is ours.
    if let Err(e) = cb.set().exclude_from_history().text(text.to_string()) {
        let _ = writeln!(out, "error: {e}");
        return Err(Error::Clipboard(e.to_string()));
    }
    let _ = writeln!(out, "ok");
    let _ = out.flush();
    let deadline = Instant::now() + Duration::from_secs(secs.max(1));
    // Serve until another owner takes it (arboard wakes us) or the
    // deadline passes. Setting the same text again keeps the ownership.
    let _ = cb
        .set()
        .exclude_from_history()
        .wait_until(deadline)
        .text(text.to_string());
    if Instant::now() < deadline {
        // Another program owns the clipboard now: nothing of ours to clear.
        return Ok(());
    }
    if cb.get_text().is_ok_and(|t| t == *text) {
        let _ = cb.clear();
    }
    Ok(())
}

/// The helper on a platform that needs none.
#[cfg(not(target_os = "linux"))]
pub fn serve(_secs: u64) -> Result<()> {
    Err(Error::Usage(
        "serve-clipboard is Linux's clipboard helper; nothing to serve here".into(),
    ))
}
