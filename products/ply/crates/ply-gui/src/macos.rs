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

/// Is macOS quitting us because the user is logging out, restarting or
/// shutting down? Then the quit comes as a `quit` Apple Event carrying a
/// reason, and it is still the current event while the app terminates;
/// ⌘Q from the menu has no event, and a Dock quit has no reason. Apple's
/// own recipe for telling the two apart.
#[cfg(target_os = "macos")]
pub fn session_is_ending() -> bool {
    use objc2::msg_send;
    use objc2::runtime::{AnyClass, AnyObject};

    const fn code(c: &[u8; 4]) -> u32 {
        u32::from_be_bytes(*c)
    }
    const QUIT_APPLICATION: u32 = code(b"quit");
    const QUIT_REASON: u32 = code(b"why?");
    // kAELogOut, kAEReallyLogOut, kAEShowRestartDialog,
    // kAEShowShutdownDialog, kAERestart, kAEShutDown.
    const ENDING: [u32; 6] = [
        code(b"logo"),
        code(b"rlgo"),
        code(b"rrst"),
        code(b"rsdn"),
        code(b"rest"),
        code(b"shut"),
    ];
    let Some(manager) = AnyClass::get(c"NSAppleEventManager") else {
        return false;
    };
    // SAFETY: documented Foundation accessors with the argument and return
    // types given (AEEventID, AEKeyword and OSType are all UInt32); every
    // object is checked for nil before it is messaged.
    unsafe {
        let manager: *mut AnyObject = msg_send![manager, sharedAppleEventManager];
        if manager.is_null() {
            return false;
        }
        let event: *mut AnyObject = msg_send![manager, currentAppleEvent];
        if event.is_null() {
            return false;
        }
        let id: u32 = msg_send![event, eventID];
        if id != QUIT_APPLICATION {
            return false;
        }
        let mut why: *mut AnyObject = msg_send![event, attributeDescriptorForKeyword: QUIT_REASON];
        if why.is_null() {
            why = msg_send![event, paramDescriptorForKeyword: QUIT_REASON];
        }
        if why.is_null() {
            return false;
        }
        let reason: u32 = msg_send![why, typeCodeValue];
        ENDING.contains(&reason)
    }
}

#[cfg(not(target_os = "macos"))]
pub fn session_is_ending() -> bool {
    false
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    /// Outside a quit (a test has no current Apple Event) it says no, and
    /// every message on the way is one Foundation answers.
    #[test]
    fn no_quit_event_is_not_a_logout() {
        assert!(!super::session_is_ending());
    }
}

/// The `NSWindow` behind a winit window, or null if winit handed us
/// something else.
#[cfg(target_os = "macos")]
fn ns_window(window: &winit::window::Window) -> *mut objc2::runtime::AnyObject {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let Ok(handle) = window.window_handle() else {
        return std::ptr::null_mut();
    };
    let RawWindowHandle::AppKit(h) = handle.as_raw() else {
        return std::ptr::null_mut();
    };
    // SAFETY: winit guarantees `ns_view` is a live NSView for the lifetime
    // of the window we were handed; `window` is a plain accessor.
    unsafe {
        let view: &AnyObject = &*(h.ns_view.as_ptr() as *const AnyObject);
        msg_send![view, window]
    }
}

/// `NSRect` as AppKit returns it; objc2 needs the encoding to call
/// methods that return one by value.
#[cfg(target_os = "macos")]
#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct NsRect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

#[cfg(target_os = "macos")]
// SAFETY: matches AppKit's `CGRect { CGPoint origin; CGSize size }`, four
// doubles in a row.
unsafe impl objc2::encode::Encode for NsRect {
    const ENCODING: objc2::encode::Encoding = objc2::encode::Encoding::Struct(
        "CGRect",
        &[
            objc2::encode::Encoding::Struct(
                "CGPoint",
                &[
                    objc2::encode::Encoding::Double,
                    objc2::encode::Encoding::Double,
                ],
            ),
            objc2::encode::Encoding::Struct(
                "CGSize",
                &[
                    objc2::encode::Encoding::Double,
                    objc2::encode::Encoding::Double,
                ],
            ),
        ],
    );
}

#[cfg(target_os = "macos")]
const NS_TITLED: usize = 1;
#[cfg(target_os = "macos")]
const NS_FULL_SIZE_CONTENT_VIEW: usize = 1 << 15;
#[cfg(target_os = "macos")]
const NS_ZOOM_BUTTON: usize = 2;

/// Ghostty's title-bar look: no title text, no bar of its own, the traffic
/// lights float over whatever we draw and the content view runs to the
/// top edge. Only meaningful while the window has a title bar; a
/// borderless window is left alone. `on = false` puts the plain system
/// bar back.
#[cfg(target_os = "macos")]
pub fn set_transparent_titlebar(window: &winit::window::Window, on: bool) {
    use objc2::msg_send;
    use objc2::runtime::Bool;

    let w = ns_window(window);
    if w.is_null() {
        return;
    }
    // SAFETY: `w` is our own live NSWindow; these are documented AppKit
    // setters with the argument types given.
    unsafe {
        let mask: usize = msg_send![w, styleMask];
        if mask & NS_TITLED == 0 {
            return;
        }
        let want = if on {
            mask | NS_FULL_SIZE_CONTENT_VIEW
        } else {
            mask & !NS_FULL_SIZE_CONTENT_VIEW
        };
        if want != mask {
            let _: () = msg_send![w, setStyleMask: want];
        }
        let _: () = msg_send![w, setTitlebarAppearsTransparent: Bool::new(on)];
        // NSWindowTitleVisibility: 0 visible, 1 hidden.
        let hidden: isize = if on { 1 } else { 0 };
        let _: () = msg_send![w, setTitleVisibility: hidden];
    }
}

/// How much of the top edge the native title bar owns, in logical points:
/// `(right edge of the traffic lights, height of the bar)`. `None` for a
/// borderless window.
#[cfg(target_os = "macos")]
pub fn titlebar_inset(window: &winit::window::Window) -> Option<(f32, f32)> {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;

    let w = ns_window(window);
    if w.is_null() {
        return None;
    }
    // SAFETY: `w` is our own live NSWindow; plain AppKit getters.
    unsafe {
        let mask: usize = msg_send![w, styleMask];
        if mask & NS_TITLED == 0 {
            return None;
        }
        let frame: NsRect = msg_send![w, frame];
        let layout: NsRect = msg_send![w, contentLayoutRect];
        let bar_h = (frame.h - layout.h).max(0.0);
        let zoom: *mut AnyObject = msg_send![w, standardWindowButton: NS_ZOOM_BUTTON];
        let lights_right = if zoom.is_null() {
            0.0
        } else {
            let f: NsRect = msg_send![zoom, frame];
            f.x + f.w
        };
        Some((lights_right as f32, bar_h as f32))
    }
}

#[cfg(not(target_os = "macos"))]
pub fn set_transparent_titlebar(_window: &winit::window::Window, _on: bool) {}

#[cfg(not(target_os = "macos"))]
pub fn titlebar_inset(_window: &winit::window::Window) -> Option<(f32, f32)> {
    None
}
