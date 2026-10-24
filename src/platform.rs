//! OS-specific glue that egui/eframe don't cover: app activation policy,
//! macOS Spaces, and "which monitor is the cursor on" for positioning the
//! popup. Everything here is a no-op on platforms it doesn't apply to.

use crate::config::Config;

/// A monitor's rectangle in the OS's native global coordinate space, with
/// a top-left origin.
///
/// - macOS: points (what AppKit calls "screen coordinates", flipped so y
///   grows downward), `scale` is the backing scale factor.
/// - Windows: physical pixels (virtual-screen coordinates), `scale` is
///   the monitor's effective DPI / 96.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MonitorRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub scale: f64,
}

/// Top-left corner of the popup in native global coordinates (see
/// `MonitorRect`), on the monitor the cursor is on.
fn native_popup_origin(cfg: &Config) -> Option<(f64, f64, MonitorRect)> {
    let m = cursor_monitor()?;
    let unit = native_unit_scale(&m);
    let x = m.x + m.w - cfg.popup_width as f64 * unit - cfg.margin_right as f64 * unit;
    let y = m.y + cfg.margin_top as f64 * unit;
    Some((x, y, m))
}

/// Where to put the popup so it sits at the top-right of the monitor the
/// mouse cursor is on, as an egui viewport position (logical points in
/// eframe's coordinate space, which it multiplies by `pixels_per_point`).
pub fn popup_position(cfg: &Config, pixels_per_point: f32) -> Option<egui::Pos2> {
    let (x, y, m) = native_popup_origin(cfg)?;
    let (vx, vy) = native_to_viewport(x, y, pixels_per_point);
    eprintln!(
        "hoarder: position popup at ({x:.0}, {y:.0}) size {}x{} on monitor origin ({:.0}, {:.0}) {:.0}w scale {}",
        cfg.popup_width, cfg.popup_height, m.x, m.y, m.w, m.scale
    );
    Some(egui::pos2(vx as f32, vy as f32))
}

#[cfg(target_os = "macos")]
fn native_unit_scale(_m: &MonitorRect) -> f64 {
    1.0
}

#[cfg(not(target_os = "macos"))]
fn native_unit_scale(m: &MonitorRect) -> f64 {
    m.scale
}

/// eframe turns `ViewportCommand::OuterPosition(p)` into a *physical*
/// position `p × pixels_per_point`. On macOS winit then converts that back
/// to logical with the same factor, so points pass through unchanged. On
/// Windows winit uses the physical value directly.
#[cfg(target_os = "macos")]
fn native_to_viewport(x: f64, y: f64, _ppp: f32) -> (f64, f64) {
    (x, y)
}

#[cfg(not(target_os = "macos"))]
fn native_to_viewport(x: f64, y: f64, ppp: f32) -> (f64, f64) {
    let ppp = ppp.max(0.01) as f64;
    (x / ppp, y / ppp)
}

// ───────────────────────────── macOS ─────────────────────────────

#[cfg(target_os = "macos")]
mod imp {
    use super::MonitorRect;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use objc2::rc::Retained;
    use objc2::runtime::NSObjectProtocol;
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSEvent, NSScreen, NSView, NSWindow,
        NSWindowCollectionBehavior,
    };
    use objc2_foundation::{MainThreadMarker, NSPoint};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    use crate::config::Config;

    /// The popup's NSWindow, retained once for the life of the process so
    /// `present_window` can reach it from the hotkey/tray threads.
    static WINDOW: AtomicUsize = AtomicUsize::new(0);

    /// No Dock icon, no app menu: Hoarder is a tray/menu-bar app. The
    /// `.app` bundle also sets `LSUIElement`, which covers the first frame
    /// before this runs; this handles the bare binary.
    pub fn init_app() {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        NSApplication::sharedApplication(mtm)
            .setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    }

    /// The popup is summoned by a global hotkey from whatever Space the user
    /// is on. Without `CanJoinAllSpaces` it lives on the Space that was
    /// active when Hoarder launched; `FullScreenAuxiliary` lets it appear
    /// over a full-screen app.
    pub fn configure_window(handle: &impl HasWindowHandle) {
        let Ok(h) = handle.window_handle() else {
            return;
        };
        let RawWindowHandle::AppKit(appkit) = h.as_raw() else {
            return;
        };
        // SAFETY: winit hands us the live NSView it owns; we only read its
        // window and flip a flag, on the main thread (eframe calls us from
        // the UI pass).
        let view: &NSView = unsafe { appkit.ns_view.cast::<NSView>().as_ref() };
        let Some(window) = view.window() else {
            return;
        };
        let behavior = window.collectionBehavior()
            | NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary;
        window.setCollectionBehavior(behavior);
        eprintln!(
            "hoarder: window collection behavior {:?}",
            window.collectionBehavior()
        );
        WINDOW.store(Retained::into_raw(window) as usize, Ordering::Release);
    }

    /// Order the popup window front *natively*, from any thread.
    ///
    /// eframe only ever schedules a winit redraw, and AppKit never
    /// delivers one to a window that is ordered out — so a hidden popup
    /// never runs a frame, and the `Event` that should show it is never
    /// processed. Making the window visible first (positioned, not key)
    /// lets the following `request_repaint` produce a frame; the app
    /// then sends `Focus` and takes over.
    pub fn present_window(cfg: Config) {
        dispatch2::DispatchQueue::main().exec_async(move || {
            let ptr = WINDOW.load(Ordering::Acquire);
            if ptr == 0 {
                return;
            }
            // SAFETY: a retained NSWindow stored by configure_window; we
            // are on the main thread (main dispatch queue).
            let window: &NSWindow = unsafe { &*(ptr as *const NSWindow) };
            let Some(mtm) = MainThreadMarker::new() else {
                return;
            };
            // Remember who is frontmost BEFORE we activate ourselves; the
            // paste hands focus back to that app. (The app's own capture
            // in `show()` runs a frame later, when we're already active.)
            crate::focus::capture_prev_app();
            if let Some((x, y_top, _)) = super::native_popup_origin(&cfg) {
                // AppKit frames have a bottom-left origin relative to the
                // menu-bar screen; convert from our top-left space.
                let origin_h = NSScreen::screens(mtm)
                    .firstObject()
                    .map_or(0.0, |s| s.frame().size.height);
                let h = window.frame().size.height;
                window.setFrameOrigin(NSPoint::new(x, origin_h - (y_top + h)));
            }
            if !window.isVisible() {
                window.orderFrontRegardless();
            }
            activate_and_key(window, mtm, 0);
        });
    }

    /// Make Hoarder the active app and the popup its key window, and keep
    /// checking for a short while: on macOS 14+ activation is cooperative
    /// and a request can be refused, which leaves the popup visible but
    /// typing into the previous app. Retries are scheduled on the main
    /// queue so the UI never blocks.
    fn activate_and_key(window: &NSWindow, mtm: MainThreadMarker, attempt: u32) {
        let app = NSApplication::sharedApplication(mtm);
        if app.respondsToSelector(objc2::sel!(activate)) {
            app.activate();
        }
        #[allow(deprecated)]
        app.activateIgnoringOtherApps(true);
        window.makeKeyAndOrderFront(None);
        let active = app.isActive();
        let key = window.isKeyWindow();
        eprintln!("hoarder: activate attempt {attempt}: active={active} key={key}");
        if (!active || !key) && attempt < 4 {
            let ptr = window as *const NSWindow as usize;
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(80));
                dispatch2::DispatchQueue::main().exec_async(move || {
                    // SAFETY: same retained window as in present_window.
                    let window: &NSWindow = unsafe { &*(ptr as *const NSWindow) };
                    if let Some(mtm) = MainThreadMarker::new()
                        && window.isVisible()
                    {
                        activate_and_key(window, mtm, attempt + 1);
                    }
                });
            });
        }
    }

    /// True when macOS lets this process synthesize keystrokes (the
    /// Accessibility grant). With `prompt`, the system "would like to
    /// control this computer" dialog is shown when it isn't; once the app
    /// is in the Accessibility list macOS never prompts again, even if
    /// the entry is stale, so the popup also shows a banner.
    pub fn accessibility_trusted(prompt: bool) -> bool {
        use objc2_foundation::{NSDictionary, NSNumber, NSString, ns_string};
        #[link(name = "ApplicationServices", kind = "framework")]
        unsafe extern "C" {
            fn AXIsProcessTrustedWithOptions(
                options: *const NSDictionary<NSString, NSNumber>,
            ) -> bool;
        }
        let opts = NSDictionary::from_slices(
            &[ns_string!("AXTrustedCheckOptionPrompt")],
            &[&*NSNumber::new_bool(prompt)],
        );
        // SAFETY: NSDictionary is toll-free bridged to CFDictionary and
        // stays alive for the call.
        unsafe { AXIsProcessTrustedWithOptions(&*opts) }
    }

    /// Open System Settings on Privacy & Security → Accessibility.
    pub fn open_accessibility_settings() {
        let _ = std::process::Command::new("open")
            .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
            .spawn();
    }

    /// True while the physical key with this virtual key code is down.
    pub fn key_is_down(vk: u16) -> bool {
        unsafe extern "C" {
            fn CGEventSourceKeyState(state: i32, key: u16) -> bool;
        }
        const COMBINED_SESSION_STATE: i32 = 0;
        unsafe { CGEventSourceKeyState(COMBINED_SESSION_STATE, vk) }
    }

    /// Virtual key code of Return.
    pub const VK_RETURN: u16 = 36;

    pub fn cursor_monitor() -> Option<MonitorRect> {
        let mtm = MainThreadMarker::new()?;
        let loc = NSEvent::mouseLocation();
        let screens = NSScreen::screens(mtm);
        // AppKit's global coordinates have their origin at the bottom-left
        // of the screen that owns the menu bar (screens[0]); flip y around
        // its height to get a top-left origin.
        let origin_h = screens.firstObject()?.frame().size.height;
        for screen in screens.iter() {
            let f = screen.frame();
            let contains = loc.x >= f.origin.x
                && loc.x < f.origin.x + f.size.width
                && loc.y >= f.origin.y
                && loc.y < f.origin.y + f.size.height;
            if contains {
                return Some(MonitorRect {
                    x: f.origin.x,
                    y: origin_h - (f.origin.y + f.size.height),
                    w: f.size.width,
                    h: f.size.height,
                    scale: screen.backingScaleFactor(),
                });
            }
        }
        // Cursor on no screen (mid-reconfigure): fall back to the main one.
        let f = screens.firstObject()?.frame();
        Some(MonitorRect {
            x: f.origin.x,
            y: 0.0,
            w: f.size.width,
            h: f.size.height,
            scale: screens.firstObject()?.backingScaleFactor(),
        })
    }

    /// Terminate without running the C `atexit` chain: some AppKit
    /// background threads / autorelease pools can hold up
    /// `std::process::exit`.
    pub fn exit_now() -> ! {
        unsafe { libc::_exit(0) }
    }
}

// ───────────────────────────── Windows ─────────────────────────────

#[cfg(target_os = "windows")]
mod imp {
    use std::sync::atomic::{AtomicIsize, Ordering};

    use super::MonitorRect;
    use crate::config::Config;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::{HWND, POINT};
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
    };
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetCursorPos, HWND_TOPMOST, IsWindowVisible, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOSIZE,
        SWP_SHOWWINDOW, SetForegroundWindow, SetWindowPos, ShowWindow,
    };

    static HWND_PTR: AtomicIsize = AtomicIsize::new(0);

    pub fn init_app() {}

    pub fn configure_window(handle: &impl HasWindowHandle) {
        let Ok(h) = handle.window_handle() else {
            return;
        };
        if let RawWindowHandle::Win32(w) = h.as_raw() {
            HWND_PTR.store(w.hwnd.get(), Ordering::Release);
        }
    }

    /// Show the popup window without activating it, from any thread (Win32
    /// window calls are allowed cross-thread). See the macOS version for
    /// why this exists.
    pub fn present_window(cfg: Config) {
        let raw = HWND_PTR.load(Ordering::Acquire);
        if raw == 0 {
            return;
        }
        let hwnd = HWND(raw as *mut _);
        crate::focus::capture_prev_app();
        // SAFETY: plain Win32 calls on a window handle we own.
        unsafe {
            if let Some((x, y, _)) = super::native_popup_origin(&cfg) {
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_TOPMOST),
                    x as i32,
                    y as i32,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
            if !IsWindowVisible(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
            // The hotkey counts as our input, so the foreground lock lets
            // us take focus here.
            let _ = SetForegroundWindow(hwnd);
        }
    }

    pub fn key_is_down(vk: u16) -> bool {
        // SAFETY: plain Win32 query.
        unsafe { (GetAsyncKeyState(vk as i32) as u16 & 0x8000) != 0 }
    }

    pub const VK_RETURN: u16 = 0x0D;
    /// Windows needs no permission to synthesize input.
    pub fn accessibility_trusted(_prompt: bool) -> bool {
        true
    }
    pub fn open_accessibility_settings() {}

    pub fn cursor_monitor() -> Option<MonitorRect> {
        let mut pt = POINT::default();
        // SAFETY: plain Win32 calls with valid out-pointers.
        unsafe {
            GetCursorPos(&mut pt).ok()?;
            let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if !GetMonitorInfoW(hmon, &mut info).as_bool() {
                return None;
            }
            let (mut dpi_x, mut dpi_y) = (96u32, 96u32);
            let _ = GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
            // rcWork excludes the taskbar.
            let r = info.rcWork;
            Some(MonitorRect {
                x: r.left as f64,
                y: r.top as f64,
                w: (r.right - r.left) as f64,
                h: (r.bottom - r.top) as f64,
                scale: dpi_x as f64 / 96.0,
            })
        }
    }

    pub fn exit_now() -> ! {
        std::process::exit(0)
    }
}

// ───────────────────────────── other ─────────────────────────────

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod imp {
    use super::MonitorRect;
    use raw_window_handle::HasWindowHandle;

    pub fn init_app() {}
    pub fn configure_window(_handle: &impl HasWindowHandle) {}
    pub fn present_window(_cfg: crate::config::Config) {}
    pub fn key_is_down(_vk: u16) -> bool {
        false
    }
    pub const VK_RETURN: u16 = 0;
    /// No permission model here.
    pub fn accessibility_trusted(_prompt: bool) -> bool {
        true
    }
    pub fn open_accessibility_settings() {}
    pub fn cursor_monitor() -> Option<MonitorRect> {
        None
    }
    pub fn exit_now() -> ! {
        std::process::exit(0)
    }
}

pub use imp::*;

/// Run `f` on the main thread and wait for it. macOS Text Services (which
/// enigo consults to map a letter to a key code) asserts it is on the
/// main queue and traps otherwise; CGEvent posting itself is fine
/// anywhere. Elsewhere this just calls `f`.
#[cfg(target_os = "macos")]
pub fn on_main_thread<F: FnOnce() + Send>(f: F) {
    if objc2_foundation::MainThreadMarker::new().is_some() {
        f();
    } else {
        dispatch2::DispatchQueue::main().exec_sync(f);
    }
}

#[cfg(not(target_os = "macos"))]
pub fn on_main_thread<F: FnOnce() + Send>(f: F) {
    f();
}

/// Render an accelerator string for the UI: `Ctrl+Shift+v` → `⌃⇧v` on
/// macOS, `Ctrl+Shift+v` elsewhere. Key letters are shown lowercase: a
/// capital reads as "hold Shift", which these chords never need.
pub fn accel_label(accel: &str) -> String {
    let parts: Vec<&str> = accel
        .split('+')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    if cfg!(target_os = "macos") {
        parts
            .iter()
            .map(|p| match p.to_ascii_lowercase().as_str() {
                "cmd" | "command" | "super" | "cmdorctrl" | "commandorcontrol" => "⌘".to_string(),
                "ctrl" | "control" => "⌃".to_string(),
                "alt" | "option" => "⌥".to_string(),
                "shift" => "⇧".to_string(),
                _ => p.to_lowercase(),
            })
            .collect()
    } else {
        parts
            .iter()
            .map(|p| match p.to_ascii_lowercase().as_str() {
                "cmdorctrl" | "commandorcontrol" | "control" => "Ctrl".to_string(),
                "option" => "Alt".to_string(),
                _ if p.len() == 1 => p.to_lowercase(),
                _ => {
                    let mut c = p.chars();
                    c.next().map_or(String::new(), |f| {
                        f.to_uppercase().collect::<String>() + &c.as_str().to_lowercase()
                    })
                }
            })
            .collect::<Vec<_>>()
            .join("+")
    }
}

/// The in-popup leader for on-screen hints: Control everywhere (⌃ glyph
/// on macOS).
pub const MOD_LABEL: &str = if cfg!(target_os = "macos") {
    "⌃"
} else {
    "Ctrl+"
};

#[cfg(test)]
mod tests {
    use super::accel_label;

    #[test]
    fn labels_follow_the_platform() {
        if cfg!(target_os = "macos") {
            assert_eq!(accel_label("CmdOrCtrl+Alt+3"), "⌘⌥3");
            assert_eq!(accel_label("CmdOrCtrl+Shift+V"), "⌘⇧v");
        } else {
            assert_eq!(accel_label("CmdOrCtrl+Alt+3"), "Ctrl+Alt+3");
            assert_eq!(accel_label("CmdOrCtrl+Shift+V"), "Ctrl+Shift+v");
        }
    }
}
