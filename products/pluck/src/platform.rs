//! OS-specific glue that egui/eframe don't cover: app activation policy,
//! macOS Spaces and tiling-WM opt-out, and "which monitor is the cursor
//! on" for centring the panel. Everything here is a no-op on platforms it doesn't apply to.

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
    /// The part not under the menu bar or the Dock (macOS `visibleFrame`;
    /// Windows: the work area, as the rest), `(x, y, w, h)` in the same
    /// space: what the expanded viewer (3.22.0) is a fraction of.
    pub visible: (f64, f64, f64, f64),
}

/// How the process appears to the OS: `Accessory` (the daemon: no Dock
/// icon, no menu bar) or `Regular` (the Settings window: a Dock icon and
/// a normal app window while it is open). macOS only; elsewhere a no-op.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub enum ActivationPolicy {
    Regular,
    Accessory,
}

/// Panel geometry in points (decision 10, trimmed in 3.1.1): a 38 pt
/// search header, 30 pt rows and a 20 pt key-hint footer.
pub const PANEL_HEADER: f64 = 38.0;
pub const PANEL_ROW: f64 = 30.0;
pub const PANEL_FOOTER: f64 = 20.0;
/// The panel's top edge sits this far down its monitor (Spotlight-like:
/// dead centre would cover what the user is looking at).
pub const PANEL_TOP_FRACTION: f64 = 0.30;

/// Panel height in points for `rows` list rows.
pub fn panel_height(rows: usize) -> f64 {
    PANEL_HEADER + rows as f64 * PANEL_ROW + PANEL_FOOTER
}

/// Rows the panel makes room for: the visible items, at most
/// `panel_rows`, and at least one (an empty list shows a one-line hint).
pub fn visible_rows(items: usize, panel_rows: usize) -> usize {
    items.clamp(1, panel_rows.max(1))
}

/// The panel's frame `(x, y, w, h)` on `monitor`, in that monitor's native
/// units (see `MonitorRect`): `width` points wide, centred horizontally,
/// its top edge at 30 % of the monitor's height, tall enough for `rows`
/// rows. On macOS the native unit is the point; on Windows it is the
/// physical pixel, so `width` and the height are scaled by the monitor's
/// DPI factor, as the old corner placement did.
pub fn center_panel_origin(monitor: MonitorRect, width: f64, rows: usize) -> (f64, f64, f64, f64) {
    let unit = native_unit_scale(&monitor);
    let w = width * unit;
    let h = panel_height(rows) * unit;
    let x = monitor.x + (monitor.w - w) / 2.0;
    let y = monitor.y + PANEL_TOP_FRACTION * monitor.h;
    (x, y, w, h)
}

/// Where to put the panel on `monitor`, as an egui viewport position and
/// inner size (logical points in eframe's coordinate space, which it
/// multiplies by `pixels_per_point`).
pub fn panel_viewport_frame(
    monitor: MonitorRect,
    cfg: &Config,
    rows: usize,
    pixels_per_point: f32,
) -> (egui::Pos2, egui::Vec2) {
    let (x, y, w, h) = center_panel_origin(monitor, cfg.panel_width as f64, rows);
    let (vx, vy) = native_to_viewport(x, y, pixels_per_point);
    say!(
        "position panel at ({x:.0}, {y:.0}) size {w:.0}x{h:.0} ({rows} rows) on monitor origin ({:.0}, {:.0}) {:.0}x{:.0} scale {}",
        monitor.x,
        monitor.y,
        monitor.w,
        monitor.h,
        monitor.scale
    );
    (
        egui::pos2(vx as f32, vy as f32),
        egui::vec2(cfg.panel_width as f32, panel_height(rows) as f32),
    )
}

#[cfg(target_os = "macos")]
fn native_unit_scale(_m: &MonitorRect) -> f64 {
    1.0
}

#[cfg(not(target_os = "macos"))]
fn native_unit_scale(m: &MonitorRect) -> f64 {
    m.scale
}

/// The expanded viewer's largest size in points (3.22.0).
pub const VIEWER_MAX: (f64, f64) = (1400.0, 1000.0);

/// The expanded viewer's frame `(x, y, w, h)` on `monitor` (3.22.0), in
/// its native units: `viewer_width` × `viewer_height` of the visible frame,
/// rounded, at most `VIEWER_MAX`, at least the compact panel
/// (`panel_width` × `panel_rows` rows), centred on the visible frame.
pub fn expanded_frame(monitor: MonitorRect, cfg: &Config) -> (f64, f64, f64, f64) {
    let unit = native_unit_scale(&monitor);
    let (vx, vy, vw, vh) = monitor.visible;
    let (min_w, min_h) = (cfg.panel_width as f64, panel_height(cfg.panel_rows));
    let fit = |frac: f32, room: f64, most: f64, least: f64| {
        (frac as f64 * room / unit).round().min(most).max(least)
    };
    let w = fit(cfg.viewer_width.0, vw, VIEWER_MAX.0, min_w) * unit;
    let h = fit(cfg.viewer_height.0, vh, VIEWER_MAX.1, min_h) * unit;
    (vx + (vw - w) / 2.0, vy + (vh - h) / 2.0, w, h)
}

/// Where the expanded viewer goes on `monitor`: an egui viewport position
/// and inner size (as `panel_viewport_frame`). Only a move and a resize:
/// the window keeps its floating subrole and level (Tatami skips it).
pub fn expanded_viewport_frame(
    monitor: MonitorRect,
    cfg: &Config,
    pixels_per_point: f32,
) -> (egui::Pos2, egui::Vec2) {
    let (x, y, w, h) = expanded_frame(monitor, cfg);
    let unit = native_unit_scale(&monitor);
    let (vx, vy) = native_to_viewport(x, y, pixels_per_point);
    say!("expand panel to ({x:.0}, {y:.0}) size {w:.0}x{h:.0}");
    (
        egui::pos2(vx as f32, vy as f32),
        egui::vec2((w / unit) as f32, (h / unit) as f32),
    )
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
        NSAccessibility, NSAccessibilityFloatingWindowSubrole, NSApplication,
        NSApplicationActivationOptions, NSApplicationActivationPolicy, NSEvent,
        NSFloatingWindowLevel, NSRunningApplication, NSScreen, NSView, NSWindow,
        NSWindowCollectionBehavior,
    };
    use objc2_foundation::{MainThreadMarker, NSPoint, NSRect, NSSize};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    use crate::config::Config;

    /// The panel's NSWindow, retained once for the life of the process so
    /// `present_window` can reach it from the hotkey and socket threads.
    static WINDOW: AtomicUsize = AtomicUsize::new(0);

    /// No Dock icon, no app menu: Pluck is a background daemon. The
    /// `.app` bundle also sets `LSUIElement`, which covers the first frame
    /// before this runs; this handles the bare binary.
    pub fn init_app() {
        set_activation_policy(super::ActivationPolicy::Accessory);
    }

    /// Set the app's activation policy. Main thread only (eframe's
    /// creator closure is); elsewhere it does nothing.
    pub fn set_activation_policy(policy: super::ActivationPolicy) {
        let Some(mtm) = MainThreadMarker::new() else {
            say!("set_activation_policy({policy:?}) off the main thread; ignored");
            return;
        };
        let ns = match policy {
            super::ActivationPolicy::Regular => NSApplicationActivationPolicy::Regular,
            super::ActivationPolicy::Accessory => NSApplicationActivationPolicy::Accessory,
        };
        let app = NSApplication::sharedApplication(mtm);
        if app.activationPolicy() == ns {
            say!("activation policy {policy:?} (already)");
            return;
        }
        let ok = app.setActivationPolicy(ns);
        say!(
            "activation policy {policy:?}{}",
            if ok && app.activationPolicy() == ns {
                ""
            } else {
                " (refused)"
            }
        );
    }

    /// Bring this app to the front (the Settings window on open). On
    /// macOS 14+ `activateIgnoringOtherApps` is the same as `activate`.
    pub fn activate_app() {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        #[allow(deprecated)]
        NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
    }

    /// Bring another running app (a Settings window that is already open)
    /// to the front. Best effort: the system may refuse when we are not
    /// the active app.
    pub fn activate_pid(pid: i32) -> bool {
        let Some(app) = NSRunningApplication::runningApplicationWithProcessIdentifier(pid) else {
            return false;
        };
        #[allow(deprecated)]
        app.activateWithOptions(NSApplicationActivationOptions::ActivateIgnoringOtherApps)
    }

    /// The panel is summoned by a global hotkey from whatever Space the user
    /// is on. Without `CanJoinAllSpaces` it lives on the Space that was
    /// active when Pluck launched; `FullScreenAuxiliary` lets it appear
    /// over a full-screen app.
    ///
    /// Tiling window managers (tatami, yabai, AeroSpace) manage a window
    /// whose AX subrole is `AXStandardWindow`, which is what a borderless
    /// winit window reports. Declaring `AXFloatingWindow` makes every
    /// subrole-based tiler skip it; the floating level keeps it above the
    /// tiles; `Transient | IgnoresCycle` keeps it out of Mission Control
    /// and the ⌘` cycle; it is not movable because we place it on every
    /// show (decision 16).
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
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::Transient
            | NSWindowCollectionBehavior::IgnoresCycle;
        window.setCollectionBehavior(behavior);
        // SAFETY: an AppKit-provided NSString constant, valid for the life
        // of the process.
        let floating = unsafe { NSAccessibilityFloatingWindowSubrole };
        window.setAccessibilitySubrole(Some(floating));
        window.setLevel(NSFloatingWindowLevel);
        window.setMovable(false);
        say!(
            "window collection behavior {:?}",
            window.collectionBehavior()
        );
        say!(
            "window subrole {} level {} movable {}",
            window
                .accessibilitySubrole()
                .map_or_else(|| "(none)".to_string(), |s| s.to_string()),
            window.level(),
            window.isMovable()
        );
        WINDOW.store(Retained::into_raw(window) as usize, Ordering::Release);
    }

    /// Order the panel window front *natively*, from any thread, centred
    /// on the cursor's monitor and sized for `rows` rows.
    ///
    /// eframe only ever schedules a winit redraw, and AppKit never
    /// delivers one to a window that is ordered out — so a hidden panel
    /// never runs a frame, and the `Event` that should show it is never
    /// processed. Making the window visible first (positioned, not key)
    /// lets the following `request_repaint` produce a frame; the app
    /// then sends `Focus` and takes over.
    pub fn present_window(cfg: Config, rows: usize) {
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
            if let Some(m) = cursor_monitor() {
                let (x, y_top, w, h) =
                    super::center_panel_origin(m, cfg.panel_width as f64, rows);
                // AppKit frames have a bottom-left origin relative to the
                // menu-bar screen; convert from our top-left space.
                let origin_h = NSScreen::screens(mtm)
                    .firstObject()
                    .map_or(0.0, |s| s.frame().size.height);
                let frame = NSRect::new(
                    NSPoint::new(x, origin_h - (y_top + h)),
                    NSSize::new(w, h),
                );
                window.setFrame_display(frame, true);
                say!(
                    "present panel at ({x:.0}, {y_top:.0}) size {w:.0}x{h:.0} on monitor origin ({:.0}, {:.0}) {:.0}x{:.0}",
                    m.x, m.y, m.w, m.h
                );
            }
            if !window.isVisible() {
                window.orderFrontRegardless();
            }
            activate_and_key(window, mtm, 0);
        });
    }

    /// Bring the panel back where it is (3.22.1): up behind another app,
    /// a hotkey or a click on it makes it key again. Not moved, not
    /// resized, its level and subrole untouched (Tatami skips it). The app
    /// the user was in becomes the one a paste goes back to. From any
    /// thread.
    pub fn raise_window() {
        if WINDOW.load(Ordering::Acquire) == 0 {
            return;
        }
        dispatch2::DispatchQueue::main().exec_async(move || {
            let ptr = WINDOW.load(Ordering::Acquire);
            let Some(mtm) = MainThreadMarker::new() else {
                return;
            };
            // SAFETY: a retained NSWindow stored by configure_window; we
            // are on the main thread (main dispatch queue).
            let window: &NSWindow = unsafe { &*(ptr as *const NSWindow) };
            if !window.isVisible() {
                return;
            }
            crate::focus::capture_prev_app();
            activate_and_key(window, mtm, 0);
        });
    }

    /// Make Pluck the active app and the panel its key window, and keep
    /// checking for a short while: on macOS 14+ activation is cooperative
    /// and a request can be refused, which leaves the panel visible but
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
        say!("activate attempt {attempt}: active={active} key={key}");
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
    /// the entry is stale, so the panel footer also shows a hint.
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
        let _ = std::process::Command::new("/usr/bin/open")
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
        // A frame flipped to our top-left space.
        let flip = |f: NSRect| {
            (
                f.origin.x,
                origin_h - (f.origin.y + f.size.height),
                f.size.width,
                f.size.height,
            )
        };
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
                    visible: flip(screen.visibleFrame()),
                });
            }
        }
        // Cursor on no screen (mid-reconfigure): fall back to the main one.
        let main = screens.firstObject()?;
        let f = main.frame();
        Some(MonitorRect {
            x: f.origin.x,
            y: 0.0,
            w: f.size.width,
            h: f.size.height,
            scale: main.backingScaleFactor(),
            visible: flip(main.visibleFrame()),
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
        GetCursorPos, HWND_TOPMOST, IsWindowVisible, SW_SHOWNOACTIVATE, SWP_NOACTIVATE,
        SWP_SHOWWINDOW, SetForegroundWindow, SetWindowPos, ShowWindow,
    };

    static HWND_PTR: AtomicIsize = AtomicIsize::new(0);

    pub fn init_app() {}
    pub fn set_activation_policy(_policy: super::ActivationPolicy) {}
    pub fn activate_app() {}
    pub fn activate_pid(_pid: i32) -> bool {
        false
    }

    pub fn configure_window(handle: &impl HasWindowHandle) {
        let Ok(h) = handle.window_handle() else {
            return;
        };
        if let RawWindowHandle::Win32(w) = h.as_raw() {
            HWND_PTR.store(w.hwnd.get(), Ordering::Release);
        }
    }

    /// Show the panel window without activating it, from any thread (Win32
    /// window calls are allowed cross-thread), centred on the cursor's
    /// monitor and sized for `rows` rows, in physical pixels. See the
    /// macOS version for why this exists.
    pub fn present_window(cfg: Config, rows: usize) {
        let raw = HWND_PTR.load(Ordering::Acquire);
        if raw == 0 {
            return;
        }
        let hwnd = HWND(raw as *mut _);
        crate::focus::capture_prev_app();
        // SAFETY: plain Win32 calls on a window handle we own.
        unsafe {
            if let Some(m) = cursor_monitor() {
                let (x, y, w, h) = super::center_panel_origin(m, cfg.panel_width as f64, rows);
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_TOPMOST),
                    x as i32,
                    y as i32,
                    w as i32,
                    h as i32,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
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

    /// Bring the panel back where it is (3.22.1; see the macOS version).
    pub fn raise_window() {
        let raw = HWND_PTR.load(Ordering::Acquire);
        if raw == 0 {
            return;
        }
        crate::focus::capture_prev_app();
        // SAFETY: a plain Win32 call on a window handle we own.
        unsafe {
            let _ = SetForegroundWindow(HWND(raw as *mut _));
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
            let (x, y, w, h) = (
                r.left as f64,
                r.top as f64,
                (r.right - r.left) as f64,
                (r.bottom - r.top) as f64,
            );
            Some(MonitorRect {
                x,
                y,
                w,
                h,
                scale: dpi_x as f64 / 96.0,
                visible: (x, y, w, h),
            })
        }
    }

    pub fn exit_now() -> ! {
        std::process::exit(0)
    }
}

// ───────────────────────────── Linux (X11) ─────────────────────────────

/// Linux (3.38.0): the panel opens on the monitor under the pointer
/// (`x11::pointer_and_monitors`), centred as on macOS. Its window is an
/// X11 dialog (`main::run_daemon`), class `pluck`, title "Pluck panel",
/// so dwm and other tilers float it. Positions are root-window pixels;
/// `scale` is winit's (`Xft.dpi` / 96, else 1).
#[cfg(target_os = "linux")]
mod imp {
    use super::MonitorRect;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::sync::atomic::{AtomicU32, Ordering};

    /// The panel's X11 window, once its first frame ran.
    static PANEL: AtomicU32 = AtomicU32::new(0);

    pub fn init_app() {}
    pub fn set_activation_policy(_policy: super::ActivationPolicy) {}
    pub fn activate_app() {}
    pub fn activate_pid(_pid: i32) -> bool {
        false
    }
    pub fn configure_window(handle: &impl HasWindowHandle) {
        let id = match handle.window_handle().map(|h| h.as_raw()) {
            Ok(RawWindowHandle::Xlib(h)) => h.window as u32,
            Ok(RawWindowHandle::Xcb(h)) => h.window.get(),
            _ => 0,
        };
        PANEL.store(id, Ordering::Release);
        say!("panel: X11 window 0x{id:x}");
    }
    pub fn present_window(_cfg: crate::config::Config, _rows: usize) {}
    /// Make the panel the focused window, from any thread: as macOS's
    /// `activate_and_key`, it checks again a few times (80 ms apart), since
    /// a window just mapped is not viewable yet and a window manager can
    /// hand the focus elsewhere meanwhile (seen under dwm: the panel shown
    /// with nothing focused stayed unfocused, and typing went nowhere).
    pub fn raise_window() {
        let w = PANEL.load(Ordering::Acquire);
        if w == 0 {
            return;
        }
        std::thread::spawn(move || {
            for attempt in 0..6 {
                std::thread::sleep(std::time::Duration::from_millis(if attempt == 0 {
                    30
                } else {
                    80
                }));
                if !crate::x11::viewable(w) {
                    continue;
                }
                if crate::x11::active_window() == Some(w) {
                    if attempt > 0 {
                        say!("panel: focused (attempt {attempt})");
                    }
                    return;
                }
                crate::x11::take_focus(w);
            }
            say!("panel: could not take the focus");
        });
    }
    /// Return, as `key_is_down` takes it.
    pub const VK_RETURN: u16 = 0xff0d;
    pub fn key_is_down(vk: u16) -> bool {
        vk == VK_RETURN && crate::x11::return_is_down()
    }
    /// No permission model here: XTest needs none.
    pub fn accessibility_trusted(_prompt: bool) -> bool {
        true
    }
    pub fn open_accessibility_settings() {}
    pub fn cursor_monitor() -> Option<MonitorRect> {
        let ((px, py), monitors) = crate::x11::pointer_and_monitors()?;
        let m = crate::x11::monitor_at(&monitors, px, py)?;
        let scale = crate::x11::xft_scale().unwrap_or(1.0);
        let (x, y, w, h) = (
            f64::from(m.x),
            f64::from(m.y),
            f64::from(m.w),
            f64::from(m.h),
        );
        say!("cursor at ({px}, {py}) on monitor ({x:.0}, {y:.0}) {w:.0}x{h:.0} scale {scale}");
        Some(MonitorRect {
            x,
            y,
            w,
            h,
            scale,
            visible: (x, y, w, h),
        })
    }
    pub fn exit_now() -> ! {
        std::process::exit(0)
    }
}

// ───────────────────────────── other ─────────────────────────────

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
mod imp {
    use super::MonitorRect;
    use raw_window_handle::HasWindowHandle;

    pub fn init_app() {}
    pub fn set_activation_policy(_policy: super::ActivationPolicy) {}
    pub fn activate_app() {}
    pub fn activate_pid(_pid: i32) -> bool {
        false
    }
    pub fn configure_window(_handle: &impl HasWindowHandle) {}
    pub fn present_window(_cfg: crate::config::Config, _rows: usize) {}
    pub fn raise_window() {}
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

/// A system font with the key glyphs egui's bundled fonts lack (`⌃ ⌘ ⌥
/// ⌫ ⏎`; Hack has only `⇧ ↵`), loaded as a fallback so the footer hints
/// and slot badges don't render as boxes. macOS only: elsewhere the hints
/// spell out `Ctrl+`.
pub fn symbol_font() -> Option<Vec<u8>> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let path = "/System/Library/Fonts/Apple Symbols.ttf";
    match std::fs::read(path) {
        Ok(b) => Some(b),
        Err(e) => {
            say!("no symbol font ({path}: {e}); key glyphs may show as boxes");
            None
        }
    }
}

/// Render an accelerator string for the UI: `CmdOrCtrl+Shift+v` → `Cmd+Shift+v` on
/// macOS, `Ctrl+Shift+v` elsewhere. Key letters are shown lowercase: a
/// capital reads as "hold Shift", which these chords never need.
pub fn accel_label(accel: &str) -> String {
    let parts: Vec<&str> = accel
        .split('+')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    // Words, never the ⌃ ⌘ ⌥ ⇧ glyphs (3.4.1): the user read ⌃ as a key of
    // its own, not as Control.
    if cfg!(target_os = "macos") {
        parts
            .iter()
            .map(|p| match p.to_ascii_lowercase().as_str() {
                "cmd" | "command" | "super" | "cmdorctrl" | "commandorcontrol" => "Cmd".to_string(),
                "ctrl" | "control" => "Ctrl".to_string(),
                "alt" | "option" => "Opt".to_string(),
                "shift" => "Shift".to_string(),
                "space" => "Space".to_string(),
                _ => p.to_lowercase(),
            })
            .collect::<Vec<_>>()
            .join("+")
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

/// The in-panel leader for on-screen hints: Control, spelled out, on
/// every platform (⌘ is accepted too on macOS, unlabelled).
pub const MOD_LABEL: &str = "Ctrl+";

#[cfg(test)]
mod tests {
    use super::{MonitorRect, accel_label, center_panel_origin, expanded_frame, visible_rows};
    use crate::config::Config;

    fn screen(x: f64, y: f64, w: f64, h: f64) -> MonitorRect {
        MonitorRect {
            x,
            y: y - 33.0,
            w,
            h: h + 33.0,
            scale: 1.0,
            visible: (x, y, w, h),
        }
    }

    #[test]
    fn the_expanded_viewer_is_a_fraction_of_the_visible_frame_clamped_and_centred() {
        let cfg = Config::default();
        // A 14-inch laptop's visible frame: 0.72 × 0.78, centred.
        let (x, y, w, h) = expanded_frame(screen(0.0, 33.0, 1512.0, 945.0), &cfg);
        assert_eq!((w, h), (1089.0, 737.0));
        assert_eq!(
            (x, y),
            ((1512.0 - 1089.0) / 2.0, 33.0 + (945.0 - 737.0) / 2.0)
        );
        // A large monitor: at most 1400 × 1000.
        let (_, _, w, h) = expanded_frame(screen(0.0, 25.0, 3008.0, 1692.0), &cfg);
        assert_eq!((w, h), (1400.0, 1000.0));
        // Smaller than the compact panel: the compact panel.
        let (_, _, w, h) = expanded_frame(screen(0.0, 0.0, 600.0, 250.0), &cfg);
        assert_eq!((w, h), (640.0, 38.0 + 8.0 * 30.0 + 20.0));
        // A second screen at a non-zero origin: centred on it.
        let (x, y, w, h) = expanded_frame(screen(-1920.0, -400.0, 1920.0, 1055.0), &cfg);
        assert_eq!((x + w / 2.0, y + h / 2.0), (-960.0, -400.0 + 1055.0 / 2.0));
    }

    #[test]
    fn panel_is_centred_at_thirty_percent_of_the_cursor_monitor() {
        let m = MonitorRect {
            x: 3432.0,
            y: -163.0,
            w: 2560.0,
            h: 1440.0,
            scale: 1.0,
            visible: (3432.0, -163.0, 2560.0, 1440.0),
        };
        let (x, y, w, h) = center_panel_origin(m, 640.0, 8);
        assert_eq!(x, 3432.0 + (2560.0 - 640.0) / 2.0);
        assert_eq!(x, 3432.0 + 960.0);
        assert_eq!(y, -163.0 + 0.30 * 1440.0);
        assert_eq!(y, -163.0 + 432.0);
        assert_eq!(w, 640.0);
        assert_eq!(h, 38.0 + 8.0 * 30.0 + 20.0);
    }

    #[test]
    fn rows_follow_the_matches_up_to_panel_rows() {
        assert_eq!(visible_rows(0, 8), 1, "room for the empty-list hint");
        assert_eq!(visible_rows(3, 8), 3);
        assert_eq!(visible_rows(50, 8), 8);
        assert_eq!(visible_rows(50, 20), 20);
    }

    #[test]
    fn labels_follow_the_platform() {
        if cfg!(target_os = "macos") {
            assert_eq!(accel_label("CmdOrCtrl+Alt+3"), "Cmd+Opt+3");
            assert_eq!(accel_label("CmdOrCtrl+Shift+V"), "Cmd+Shift+v");
            assert_eq!(accel_label("Ctrl+Shift+Space"), "Ctrl+Shift+Space");
        } else {
            assert_eq!(accel_label("CmdOrCtrl+Alt+3"), "Ctrl+Alt+3");
            assert_eq!(accel_label("CmdOrCtrl+Shift+V"), "Ctrl+Shift+v");
        }
    }
}
