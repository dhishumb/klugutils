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

/// Where to put the popup so it sits at the top-right of the monitor the
/// mouse cursor is on, as an egui viewport position (logical points in
/// eframe's coordinate space, which it multiplies by `pixels_per_point`).
pub fn popup_position(cfg: &Config, pixels_per_point: f32) -> Option<egui::Pos2> {
    let m = cursor_monitor()?;
    let (w, h) = (cfg.popup_width as f64, cfg.popup_height as f64);
    // On macOS widths are already points; on Windows the native unit is
    // physical pixels, so size and margins scale with the monitor's DPI.
    let unit = native_unit_scale(&m);
    let x = m.x + m.w - w * unit - cfg.margin_right as f64 * unit;
    let y = m.y + cfg.margin_top as f64 * unit;
    let _ = h;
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
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSEvent, NSScreen, NSView,
        NSWindowCollectionBehavior,
    };
    use objc2_foundation::MainThreadMarker;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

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
        eprintln!("hoarder: window collection behavior {:?}", window.collectionBehavior());
    }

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
    use super::MonitorRect;
    use raw_window_handle::HasWindowHandle;
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    };
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

    pub fn init_app() {}

    pub fn configure_window(_handle: &impl HasWindowHandle) {}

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
    pub fn cursor_monitor() -> Option<MonitorRect> {
        None
    }
    pub fn exit_now() -> ! {
        std::process::exit(0)
    }
}

pub use imp::*;

/// The modifier glyph for on-screen hints: ⌘ on macOS, Ctrl elsewhere.
pub const MOD_LABEL: &str = if cfg!(target_os = "macos") { "⌘" } else { "Ctrl+" };
