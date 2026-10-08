//! Track and restore which application had focus before Hoarder's popup
//! grabbed it, so the synthesized paste keystroke lands in the right place.

#[cfg(target_os = "macos")]
mod imp {
    use std::sync::atomic::{AtomicI32, Ordering};

    #[allow(deprecated)]
    use objc2_app_kit::NSApplicationActivationOptions;
    use objc2::runtime::NSObjectProtocol;
    use objc2_app_kit::{NSApplication, NSRunningApplication, NSWorkspace};
    use objc2_foundation::MainThreadMarker;

    static PREV_PID: AtomicI32 = AtomicI32::new(0);

    pub fn capture_prev_app() {
        if MainThreadMarker::new().is_none() {
            return;
        }
        let our_pid = std::process::id() as i32;
        let workspace = NSWorkspace::sharedWorkspace();
        if let Some(app) = workspace.frontmostApplication() {
            let pid = app.processIdentifier();
            if pid != our_pid && pid != 0 {
                PREV_PID.store(pid, Ordering::Relaxed);
                eprintln!(
                    "hoarder: previous app = {} (pid {pid})",
                    app.localizedName().map(|n| n.to_string()).unwrap_or_default()
                );
            }
        }
    }

    /// Re-activate the app that was frontmost before the popup opened.
    /// Must run on the main thread. Uses macOS 14's cooperative activation
    /// (yield + activateFromApplication) when available — the old
    /// `activateWithOptions` is ignored on recent systems unless the
    /// caller yields first — and falls back to it otherwise.
    pub fn restore_prev_app() {
        let pid = PREV_PID.load(Ordering::Relaxed);
        if pid == 0 {
            return;
        }
        let Some(app) = NSRunningApplication::runningApplicationWithProcessIdentifier(
            pid as libc::pid_t,
        ) else {
            eprintln!("hoarder: previous app pid {pid} is gone");
            return;
        };
        #[allow(deprecated)]
        let opts = NSApplicationActivationOptions::ActivateIgnoringOtherApps;
        let modern = app.respondsToSelector(objc2::sel!(activateFromApplication:options:));
        let ok = if modern {
            if let Some(mtm) = MainThreadMarker::new() {
                NSApplication::sharedApplication(mtm).yieldActivationToApplication(&app);
            }
            app.activateFromApplication_options(&NSRunningApplication::currentApplication(), opts)
        } else {
            #[allow(deprecated)]
            app.activateWithOptions(opts)
        };
        eprintln!("hoarder: restore focus to pid {pid}: {}", if ok { "ok" } else { "refused" });
    }
}

#[cfg(target_os = "windows")]
mod imp {
    use std::sync::atomic::{AtomicIsize, Ordering};

    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, SetForegroundWindow};

    static PREV_HWND: AtomicIsize = AtomicIsize::new(0);

    pub fn capture_prev_app() {
        // SAFETY: plain Win32 query, no pointers in.
        let hwnd = unsafe { GetForegroundWindow() };
        if !hwnd.is_invalid() {
            PREV_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
        }
    }

    pub fn restore_prev_app() {
        let raw = PREV_HWND.load(Ordering::Relaxed);
        if raw == 0 {
            return;
        }
        // SAFETY: HWNDs are plain handles; a stale one just makes the call fail.
        unsafe {
            let _ = SetForegroundWindow(HWND(raw as *mut _));
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod imp {
    pub fn capture_prev_app() {}
    pub fn restore_prev_app() {}
}

pub use imp::*;
