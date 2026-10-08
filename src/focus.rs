//! Track and restore which application had focus before Hoarder's popup
//! grabbed it, so the synthesized paste keystroke lands in the right place.

#[cfg(target_os = "macos")]
mod imp {
    use std::sync::atomic::{AtomicI32, Ordering};

    #[allow(deprecated)]
    use objc2_app_kit::NSApplicationActivationOptions;
    use objc2_app_kit::{NSRunningApplication, NSWorkspace};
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
            }
        }
    }

    pub fn restore_prev_app() {
        let pid = PREV_PID.load(Ordering::Relaxed);
        if pid == 0 {
            return;
        }
        let app = NSRunningApplication::runningApplicationWithProcessIdentifier(
            pid as libc::pid_t,
        );
        if let Some(app) = app {
            #[allow(deprecated)]
            let opts = NSApplicationActivationOptions::ActivateIgnoringOtherApps;
            let _ = app.activateWithOptions(opts);
        }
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
