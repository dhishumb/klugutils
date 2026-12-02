//! What the window manager says the window is, where winit's own copy can
//! be stale.
//!
//! winit 0.30 on X11 keeps the fullscreen state it last asked for
//! (`SharedState::fullscreen`) and answers `Window::fullscreen()` from that
//! copy; nothing rereads `_NET_WM_STATE` when someone else changes it. And
//! since EWMH lets any client ask the window manager to take a window out
//! of fullscreen (Pluck and Ermine do when they open a window over it,
//! Tatami does it itself), Ply's copy can say "fullscreen" about a window
//! that is tiled. So the fullscreen action asks the X server instead.

use winit::window::Window;

/// How long the fullscreen action waits for the answer before it goes on
/// winit's word, as it always did. A local X server answers in a
/// millisecond or two; this only matters when it does not answer at all.
#[cfg(target_os = "linux")]
const QUERY_BOUND: std::time::Duration = std::time::Duration::from_millis(250);

/// Is `window` fullscreen, by its `_NET_WM_STATE` on the X server? `None`
/// when that can't be known: not an X11 window (Wayland, macOS), no
/// connection, or no answer within `QUERY_BOUND`.
///
/// The question goes on a connection of its own, from a thread of its own:
/// a round trip on winit's connection would block the event loop for as
/// long as the server takes, with no bound. Here the event loop waits at
/// most `QUERY_BOUND`. A thread that never hears back stays parked, and
/// while it does no other is started, so a hung server costs one thread,
/// not one per key press. x11rb's pure-Rust connection hands errors back
/// as values: no Xlib error or I/O-error handler that can end the process.
#[cfg(target_os = "linux")]
pub fn x11_fullscreen(window: &Window) -> Option<bool> {
    use std::sync::atomic::{AtomicBool, Ordering};
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    static ASKING: AtomicBool = AtomicBool::new(false);

    let xid = match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Xlib(h) => u32::try_from(h.window).ok()?,
        RawWindowHandle::Xcb(h) => h.window.get(),
        _ => return None,
    };
    if ASKING.swap(true, Ordering::AcqRel) {
        tracing::warn!("fullscreen: the last question to the X server is still unanswered");
        return None;
    }
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let asked = std::thread::Builder::new()
        .name("ply-wm-state".into())
        .spawn(move || {
            let answer = query_fullscreen(xid);
            ASKING.store(false, Ordering::Release);
            let _ = tx.send(answer);
        });
    if let Err(e) = asked {
        ASKING.store(false, Ordering::Release);
        tracing::warn!(error = %e, "fullscreen: no thread to ask the X server");
        return None;
    }
    match rx.recv_timeout(QUERY_BOUND) {
        Ok(answer) => answer,
        Err(_) => {
            tracing::warn!(
                bound_ms = QUERY_BOUND.as_millis() as u64,
                "fullscreen: the X server did not say in time; going on winit's word"
            );
            None
        }
    }
}

#[cfg(not(target_os = "linux"))]
pub fn x11_fullscreen(_window: &Window) -> Option<bool> {
    None
}

/// One connection, three round trips: the two atoms, then the property.
#[cfg(target_os = "linux")]
fn query_fullscreen(xid: u32) -> Option<bool> {
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _};

    let (conn, _) = x11rb::connect(None)
        .map_err(|e| tracing::warn!(error = %e, "fullscreen: no X connection to ask on"))
        .ok()?;
    let state = conn.intern_atom(true, b"_NET_WM_STATE").ok()?;
    let full = conn.intern_atom(true, b"_NET_WM_STATE_FULLSCREEN").ok()?;
    let (state, full) = (state.reply().ok()?.atom, full.reply().ok()?.atom);
    // `only_if_exists`: an atom nobody has made can't be on any window.
    if state == x11rb::NONE || full == x11rb::NONE {
        return Some(false);
    }
    let prop = conn
        .get_property(false, xid, state, AtomEnum::ATOM, 0, 64)
        .ok()?
        .reply()
        .map_err(|e| tracing::warn!(error = %e, "fullscreen: reading _NET_WM_STATE failed"))
        .ok()?;
    // Dropping `conn` closes it; nothing was created on it.
    Some(
        prop.value32()
            .is_some_and(|mut atoms| atoms.any(|a| a == full)),
    )
}
