//! Linux (8.10.0): one clipboard handle held for the life of the server
//! and of a standalone process, so a copy outlives the key that made it.
//!
//! On X11 a copy lives only while some process serves the selection.
//! arboard shares one X11 context between every `Clipboard` of a process
//! and tears it down - the copy gone, with no clipboard manager to hand it
//! to on a bare window manager (dwm) - when the last handle drops. Every
//! copy site (`y` in the editor, `Y` in the Files tab, the HTTP / Cloud /
//! Git / Settings copies) makes a handle and drops it at once, so before
//! this a copy vanished as it was made. With this one held, the context
//! stays and the copy is served until another program takes the
//! selection. macOS's pasteboard keeps a copy by itself: nothing to hold.

/// Make and keep the process's clipboard handle (Linux). `Err` names why
/// there is none (no display): copies then fail where they are made, as
/// before. Called once, at the start; a second call holds another handle
/// and changes nothing.
#[cfg(target_os = "linux")]
pub(crate) fn hold() -> Result<(), String> {
    let cb = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    // Never dropped: the handle is the point. One per process.
    std::mem::forget(cb);
    Ok(())
}

/// Nothing to hold off Linux.
#[cfg(not(target_os = "linux"))]
pub(crate) fn hold() -> Result<(), String> {
    Ok(())
}

/// [`hold`] on a thread of its own, so nothing waits on the display
/// (8.10.2). An X server that takes the connection and never answers (one
/// stopped or hung, a forwarded display whose far end is gone) keeps
/// arboard's connect waiting for ever; the server held its clipboard
/// before its accept loop, so it bound the socket and answered nobody, and
/// every `kludge` (and `server start`) hung on it. `report` gets the
/// reason there is no clipboard (no display); it is never called while
/// the display hangs, the thread just stays parked.
pub(crate) fn hold_in_background(report: fn(&str)) {
    let spawned = std::thread::Builder::new()
        .name("kludge-clipboard".into())
        .spawn(move || {
            if let Err(e) = hold() {
                report(&e);
            }
        });
    if let Err(e) = spawned {
        report(&e.to_string());
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    /// On an X display (a scratch Xvfb: `DISPLAY=:N`), with xclip: a copy
    /// made through a handle dropped at once is still served while the hold
    /// lives - read back by another process. `KLUDGE_CLIPBOARD_CONTROL=1`
    /// runs the control instead: no hold, and the copy is gone with its
    /// handle (what 8.9 did). `#[ignore]`: needs a display; run each mode in
    /// its own process (`--exact`), the hold is process-wide.
    #[test]
    #[ignore]
    fn a_copy_outlives_its_handle_on_x11() {
        let control = std::env::var_os("KLUDGE_CLIPBOARD_CONTROL").is_some();
        if !control {
            super::hold().expect("a display (DISPLAY=:N)");
        }
        let text = format!("kludge-hold-{}", std::process::id());
        {
            let mut cb = arboard::Clipboard::new().expect("a display");
            cb.set_text(text.clone()).unwrap();
        }
        let out = std::process::Command::new("xclip")
            .args(["-selection", "clipboard", "-o"])
            .output()
            .expect("xclip");
        let got = String::from_utf8_lossy(&out.stdout).into_owned();
        if control {
            assert_ne!(got, text, "without a hold the copy went with its handle");
        } else {
            assert_eq!(got, text, "{}", String::from_utf8_lossy(&out.stderr));
        }
    }
}
