//! macOS window tweaks winit doesn't expose.
//!
//! Background blur uses the same private CoreGraphics entry points every
//! translucent macOS terminal uses (Ghostty, kitty, Alacritty, iTerm2):
//! `CGSSetWindowBackgroundBlurRadius` on the window server connection.
//! Without it a `bg_opacity < 1` window just shows whatever is behind it
//! at full sharpness, which reads as washed out rather than frosted.

#[cfg(target_os = "macos")]
pub fn set_background_blur(window: &winit::window::Window, radius: u32) {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let Ok(handle) = window.window_handle() else {
        return;
    };
    let RawWindowHandle::AppKit(h) = handle.as_raw() else {
        return;
    };
    // SAFETY: winit guarantees `ns_view` is a live NSView for the lifetime
    // of the window we were handed, and `window` / `windowNumber` are
    // plain AppKit accessors with no side effects.
    let number: isize = unsafe {
        let view: &AnyObject = &*(h.ns_view.as_ptr() as *const AnyObject);
        let ns_window: *mut AnyObject = msg_send![view, window];
        if ns_window.is_null() {
            return;
        }
        msg_send![ns_window, windowNumber]
    };
    if number <= 0 {
        return;
    }
    // SAFETY: private but stable-since-10.x window-server calls; both take
    // plain integers and only affect compositing of our own window.
    let rc = unsafe {
        CGSSetWindowBackgroundBlurRadius(CGSMainConnectionID(), number as u32, radius as i32)
    };
    if rc != 0 {
        tracing::warn!(rc, radius, "CGSSetWindowBackgroundBlurRadius failed");
    }
}

#[cfg(target_os = "macos")]
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGSMainConnectionID() -> u32;
    fn CGSSetWindowBackgroundBlurRadius(cid: u32, wid: u32, radius: i32) -> i32;
}

#[cfg(not(target_os = "macos"))]
pub fn set_background_blur(_window: &winit::window::Window, _radius: u32) {}

/// System alert sound for BEL when `[bell] audible = true`.
#[cfg(target_os = "macos")]
pub fn beep() {
    // SAFETY: AppKit's NSBeep takes no arguments and has no preconditions.
    unsafe { NSBeep() }
}

#[cfg(target_os = "macos")]
#[link(name = "AppKit", kind = "framework")]
unsafe extern "C" {
    fn NSBeep();
}

#[cfg(not(target_os = "macos"))]
pub fn beep() {}
