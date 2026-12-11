//! The system clipboard, for the run tab's `y` (the shown log).
//!
//! - **macOS:** `pbcopy`, looked up on the given path (tests put a fake
//!   one there).
//! - **Linux:** arboard on X11. An X11 selection lives only while its
//!   owner does, so one clipboard handle is kept for the life of the
//!   process: the copy stays pasteable while issei runs (a clipboard
//!   manager, such as Pluck's history, keeps it after). A failed handle
//!   is dropped and made again on the next copy.
//!
//! Each error is one line ending in what to do instead (`w` saves the
//! log to a file).

use std::ffi::OsStr;

/// The `y` key's words in the help: what copies.
pub const HOW: &str = if cfg!(target_os = "linux") {
    "copy the log"
} else {
    "copy the log (pbcopy)"
};

/// Put `text` on the clipboard. `search_path` is where `pbcopy` is
/// looked for (macOS); Linux needs no program.
#[cfg(not(target_os = "linux"))]
pub fn copy(text: &str, search_path: &OsStr) -> Result<(), String> {
    let cwd = std::env::temp_dir();
    let bin = which::which_in("pbcopy", Some(search_path), &cwd)
        .map_err(|_| "pbcopy is not on PATH — w saves the log to a file".to_string())?;
    let mut child = std::process::Command::new(&bin)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("pbcopy: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        use std::io::Write;
        stdin
            .write_all(text.as_bytes())
            .map_err(|e| format!("pbcopy: {e}"))?;
    }
    match child.wait() {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(format!("pbcopy exited with {s}")),
        Err(e) => Err(format!("pbcopy: {e}")),
    }
}

/// Put `text` on the clipboard (the X11 CLIPBOARD selection), served by
/// this process's one long-lived handle.
#[cfg(target_os = "linux")]
pub fn copy(text: &str, _search_path: &OsStr) -> Result<(), String> {
    use std::sync::{Mutex, OnceLock};
    static HANDLE: OnceLock<Mutex<Option<arboard::Clipboard>>> = OnceLock::new();
    let mut handle = HANDLE
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if handle.is_none() {
        let made = arboard::Clipboard::new()
            .map_err(|e| format!("no clipboard here ({e}) — w saves the log to a file"))?;
        *handle = Some(made);
    }
    let set = handle
        .as_mut()
        .map(|c| c.set_text(text.to_string()))
        .unwrap_or(Ok(()));
    set.map_err(|e| {
        *handle = None;
        format!("the clipboard refused the copy ({e}) — w saves the log to a file")
    })
}
