//! Track and restore which application had focus before Pluck's panel
//! grabbed it, so the synthesized paste keystroke lands in the right place.

#[cfg(target_os = "macos")]
mod imp {
    use std::sync::atomic::{AtomicI32, Ordering};

    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, NSObjectProtocol};
    #[allow(deprecated)]
    use objc2_app_kit::NSApplicationActivationOptions;
    use objc2_app_kit::{NSApplication, NSRunningApplication, NSWorkspace};
    use objc2_foundation::{MainThreadMarker, NSArray, NSDictionary, NSString, ns_string};

    static PREV_PID: AtomicI32 = AtomicI32::new(0);

    pub fn capture_prev_app() {
        if MainThreadMarker::new().is_none() {
            return;
        }
        let our_pid = std::process::id() as i32;
        let workspace = NSWorkspace::sharedWorkspace();
        if let Some(app) = workspace.frontmostApplication() {
            let pid = app.processIdentifier();
            let name = app
                .localizedName()
                .map(|n| n.to_string())
                .unwrap_or_default();
            if pid == our_pid {
                return;
            }
            if pid > 0 {
                PREV_PID.store(pid, Ordering::Relaxed);
                say!("previous app = {name} (pid {pid})");
                return;
            }
            // Apps launched through a shim script (Plyterm.app) report
            // pid -1 here; ask the window server who owns the top window.
            match frontmost_window_owner(our_pid) {
                Some(pid) => {
                    PREV_PID.store(pid, Ordering::Relaxed);
                    say!("previous app = {name} (pid {pid}, via window list)");
                }
                None => {
                    say!("previous app = {name} with no pid; will deactivate instead")
                }
            }
        }
    }

    /// Owner pid of the frontmost normal-level window that isn't ours.
    fn frontmost_window_owner(our_pid: i32) -> Option<i32> {
        #[link(name = "CoreGraphics", kind = "framework")]
        unsafe extern "C" {
            fn CGWindowListCopyWindowInfo(
                option: u32,
                relative_to: u32,
            ) -> *mut NSArray<NSDictionary<NSString, AnyObject>>;
        }
        const ON_SCREEN_ONLY: u32 = 1 << 0;
        const EXCLUDE_DESKTOP_ELEMENTS: u32 = 1 << 4;
        // SAFETY: CGWindowListCopyWindowInfo returns a +1 CFArray (toll-free
        // bridged to NSArray) or NULL; we take ownership of it.
        let list = unsafe {
            Retained::from_raw(CGWindowListCopyWindowInfo(
                ON_SCREEN_ONLY | EXCLUDE_DESKTOP_ELEMENTS,
                0,
            ))
        }?;
        let int = |o: Option<Retained<AnyObject>>| -> i64 {
            // SAFETY: the values under these keys are CFNumbers.
            o.map_or(-1, |o| unsafe { objc2::msg_send![&*o, longLongValue] })
        };
        for dict in list.iter() {
            if int(dict.objectForKey(ns_string!("kCGWindowLayer"))) != 0 {
                continue;
            }
            let pid = int(dict.objectForKey(ns_string!("kCGWindowOwnerPID"))) as i32;
            if pid > 0 && pid != our_pid {
                return Some(pid);
            }
        }
        None
    }

    /// Last resort when the previous app can't be named: step down and
    /// let AppKit activate whichever app was active before us.
    fn deactivate() {
        if let Some(mtm) = MainThreadMarker::new() {
            NSApplication::sharedApplication(mtm).deactivate();
            say!("deactivated; previous app should regain focus");
        }
    }

    /// Re-activate the app that was frontmost before the popup opened.
    /// Must run on the main thread. Uses macOS 14's cooperative activation
    /// (yield + activateFromApplication) when available — the old
    /// `activateWithOptions` is ignored on recent systems unless the
    /// caller yields first — and falls back to it otherwise.
    pub fn restore_prev_app() {
        let pid = PREV_PID.load(Ordering::Relaxed);
        if pid <= 0 {
            deactivate();
            return;
        }
        let Some(app) =
            NSRunningApplication::runningApplicationWithProcessIdentifier(pid as libc::pid_t)
        else {
            say!("previous app pid {pid} is gone");
            deactivate();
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
        say!(
            "restore focus to pid {pid}: {}",
            if ok { "ok" } else { "refused" }
        );
        if !ok {
            deactivate();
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

/// Linux (3.38.0, X11): the window the window manager had active before
/// the panel took it (`_NET_ACTIVE_WINDOW`), and its `WM_CLASS`, which
/// picks the paste chord (`paste::paste_chord`). Hiding the panel already
/// gives the focus back under dwm (it focuses the top of its stack); the
/// window is asked for again only when something else has it.
#[cfg(target_os = "linux")]
mod imp {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU32, Ordering};

    static PREV: AtomicU32 = AtomicU32::new(0);
    static PREV_CLASS: Mutex<Option<(String, String)>> = Mutex::new(None);

    fn ours(class: &Option<(String, String)>) -> bool {
        class
            .as_ref()
            .is_some_and(|(_, c)| c.eq_ignore_ascii_case(crate::brand::APP_ID))
    }

    pub fn capture_prev_app() {
        let Some(w) = crate::x11::active_window() else {
            say!("previous window: none (no input focus, no _NET_ACTIVE_WINDOW)");
            return;
        };
        let class = crate::x11::window_class(w);
        if ours(&class) {
            say!("previous window: 0x{w:x} is the panel; the one before is kept");
            return;
        }
        PREV.store(w, Ordering::Relaxed);
        say!(
            "previous window = 0x{w:x} ({})",
            class
                .as_ref()
                .map_or("no WM_CLASS".to_string(), |(i, c)| format!("{i} / {c}"))
        );
        *PREV_CLASS.lock().unwrap_or_else(|p| p.into_inner()) = class;
    }

    pub fn restore_prev_app() {
        let w = PREV.load(Ordering::Relaxed);
        if w == 0 {
            return;
        }
        if crate::x11::active_window() == Some(w) {
            return;
        }
        let ok = crate::x11::activate(w);
        say!(
            "restore focus to window 0x{w:x}: {}",
            if ok { "asked" } else { "no X server" }
        );
    }

    /// The window the panel came from, if one was seen.
    pub fn prev_window() -> Option<u32> {
        Some(PREV.load(Ordering::Relaxed)).filter(|w| *w != 0)
    }

    /// The `WM_CLASS` of the window the panel came from.
    pub fn prev_class() -> Option<(String, String)> {
        PREV_CLASS.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
mod imp {
    pub fn capture_prev_app() {}
    pub fn restore_prev_app() {}
}

pub use imp::*;
