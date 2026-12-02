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

use winit::event_loop::ActiveEventLoop;
use winit::window::Window;

/// Which windowing system a window is on, for what can be asked of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    X11,
    Wayland,
    MacOs,
    /// Anything else: nothing is carried or restored there.
    Other,
}

/// The platform `event_loop` makes windows on.
pub fn platform(event_loop: &ActiveEventLoop) -> Platform {
    if cfg!(target_os = "macos") {
        return Platform::MacOs;
    }
    use winit::raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
    match event_loop.display_handle().map(|h| h.as_raw()) {
        Ok(RawDisplayHandle::Xlib(_) | RawDisplayHandle::Xcb(_)) => Platform::X11,
        Ok(RawDisplayHandle::Wayland(_)) => Platform::Wayland,
        _ => Platform::Other,
    }
}

/// What `_NET_WM_STATE` says of a window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WmState {
    pub fullscreen: bool,
    /// Maximized both ways.
    pub maximized: bool,
}

/// How long the event loop waits for the X server before it goes on
/// winit's word, as it always did. A local X server answers in a
/// millisecond or two; this only matters when it does not answer at all.
#[cfg(target_os = "linux")]
const QUERY_BOUND: std::time::Duration = std::time::Duration::from_millis(250);

/// `window`'s `_NET_WM_STATE` on the X server. `None` when that can't be
/// known: not an X11 window (Wayland, macOS), no connection, or no answer
/// within `QUERY_BOUND`.
#[cfg(target_os = "linux")]
pub fn x11_state(window: &Window) -> Option<WmState> {
    let xid = xid(window)?;
    ask(move || query_state(xid))
}

#[cfg(not(target_os = "linux"))]
pub fn x11_state(_window: &Window) -> Option<WmState> {
    None
}

/// What `x11_map_fullscreen` set up, for `x11_ask_fullscreen` once the
/// window is shown.
#[derive(Debug, Clone, Copy)]
pub struct MappedFullscreen {
    #[cfg(target_os = "linux")]
    atoms: StateAtoms,
}

/// Before `window` is first mapped: put `_NET_WM_STATE_FULLSCREEN` (and
/// the two maximized states, if `maximized`) on it. EWMH has a client set
/// the property itself on a window not yet mapped, and a window manager
/// that reads it then (dwm does) maps the window fullscreen: it never
/// shows as a normal window first. One that doesn't read it (Tatami
/// doesn't) gets the request `x11_ask_fullscreen` sends once the window is
/// shown. Neither asks for the keyboard; winit's `set_fullscreen` would
/// (`set_input_focus` in `set_fullscreen_hint`), whether or not the window
/// had it. Written on winit's own connection, so the property is in place
/// before winit's map request, in the same stream. The atoms come from a
/// bounded question on a connection of our own: interning them on winit's
/// would be a round trip with no bound. `None` if it could not be done
/// (not X11, no answer); the window then maps as it would have.
#[cfg(target_os = "linux")]
pub fn x11_map_fullscreen(window: &Window, maximized: bool) -> Option<MappedFullscreen> {
    use std::os::raw::c_ulong;
    let (xid, dpy) = (xid(window)?, xlib_display(window)?);
    let atoms = ask(intern_state_atoms)?;
    let mut values: Vec<c_ulong> = vec![c_ulong::from(atoms.fullscreen)];
    if maximized {
        values.extend([c_ulong::from(atoms.max_horz), c_ulong::from(atoms.max_vert)]);
    }
    let xlib = x11_dl::xlib::Xlib::open().ok()?;
    // SAFETY: `dpy` is winit's display, alive as long as `window`; Xlib
    // takes format-32 property data as an array of C longs; the call only
    // queues a request (errors go to winit's handler, which logs).
    unsafe {
        (xlib.XChangeProperty)(
            dpy,
            c_ulong::from(xid),
            atoms.state.into(),
            x11_dl::xlib::XA_ATOM,
            32,
            x11_dl::xlib::PropModeAppend,
            values.as_ptr().cast(),
            values.len() as i32,
        );
        (xlib.XFlush)(dpy);
    }
    Some(MappedFullscreen { atoms })
}

#[cfg(not(target_os = "linux"))]
pub fn x11_map_fullscreen(_window: &Window, _maximized: bool) -> Option<MappedFullscreen> {
    None
}

/// Right after `window` is shown: the EWMH request to put it in
/// fullscreen, as winit's `set_fullscreen` sends it but without taking the
/// keyboard, for a window manager that didn't read the property at map
/// (to one that did, it is fullscreen already and nothing changes). Queued
/// on winit's connection behind its map request; nothing waits.
#[cfg(target_os = "linux")]
pub fn x11_ask_fullscreen(window: &Window, mapped: MappedFullscreen) {
    use std::os::raw::{c_long, c_ulong};
    use x11_dl::xlib;
    let (Some(xid), Some(dpy)) = (xid(window), xlib_display(window)) else {
        return;
    };
    let Ok(x) = xlib::Xlib::open() else {
        return;
    };
    let mut data = xlib::ClientMessageData::new();
    // _NET_WM_STATE_ADD, the state, none, source: an application.
    data.set_long(0, 1);
    data.set_long(1, c_long::from(mapped.atoms.fullscreen));
    data.set_long(2, 0);
    data.set_long(3, 1);
    let mut ev = xlib::XEvent {
        client_message: xlib::XClientMessageEvent {
            type_: xlib::ClientMessage,
            serial: 0,
            send_event: xlib::True,
            display: dpy,
            window: c_ulong::from(xid),
            message_type: c_ulong::from(mapped.atoms.state),
            format: 32,
            data,
        },
    };
    // SAFETY: winit's display, alive as long as `window`; the default
    // root comes from the display structure (no request); XSendEvent
    // only queues.
    unsafe {
        let root = (x.XDefaultRootWindow)(dpy);
        (x.XSendEvent)(
            dpy,
            root,
            xlib::False,
            xlib::SubstructureRedirectMask | xlib::SubstructureNotifyMask,
            &mut ev,
        );
        (x.XFlush)(dpy);
    }
}

#[cfg(not(target_os = "linux"))]
pub fn x11_ask_fullscreen(_window: &Window, _mapped: MappedFullscreen) {}

/// winit's Xlib display, for a request queued behind its own.
#[cfg(target_os = "linux")]
fn xlib_display(window: &Window) -> Option<*mut x11_dl::xlib::Display> {
    use winit::raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
    match window.display_handle().ok()?.as_raw() {
        RawDisplayHandle::Xlib(d) => d.display.map(|p| p.as_ptr().cast()),
        _ => None,
    }
}

/// Is `window` an X11 window? (Its handle says; nothing is asked.)
pub fn is_x11(window: &Window) -> bool {
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    window.window_handle().is_ok_and(|h| {
        matches!(
            h.as_raw(),
            RawWindowHandle::Xlib(_) | RawWindowHandle::Xcb(_)
        )
    })
}

#[cfg(target_os = "linux")]
fn xid(window: &Window) -> Option<u32> {
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Xlib(h) => u32::try_from(h.window).ok(),
        RawWindowHandle::Xcb(h) => Some(h.window.get()),
        _ => None,
    }
}

/// Run `question` on a connection of its own, from a thread of its own,
/// and wait at most `QUERY_BOUND` for the answer: a round trip on winit's
/// connection would block the event loop for as long as the server takes,
/// with no bound. A thread that never hears back stays parked, and while
/// it does no other is started, so a hung server costs one thread, not one
/// per key press. x11rb's pure-Rust connection hands errors back as
/// values: no Xlib error or I/O-error handler that can end the process.
#[cfg(target_os = "linux")]
fn ask<T: Send + 'static>(question: impl FnOnce() -> Option<T> + Send + 'static) -> Option<T> {
    use std::sync::atomic::{AtomicBool, Ordering};
    static ASKING: AtomicBool = AtomicBool::new(false);

    if ASKING.swap(true, Ordering::AcqRel) {
        tracing::warn!("wm state: the last question to the X server is still unanswered");
        return None;
    }
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let asked = std::thread::Builder::new()
        .name("ply-wm-state".into())
        .spawn(move || {
            let answer = question();
            ASKING.store(false, Ordering::Release);
            let _ = tx.send(answer);
        });
    if let Err(e) = asked {
        ASKING.store(false, Ordering::Release);
        tracing::warn!(error = %e, "wm state: no thread to ask the X server");
        return None;
    }
    match rx.recv_timeout(QUERY_BOUND) {
        Ok(answer) => answer,
        Err(_) => {
            tracing::warn!(
                bound_ms = QUERY_BOUND.as_millis() as u64,
                "wm state: the X server did not say in time; going on winit's word"
            );
            None
        }
    }
}

#[cfg(target_os = "linux")]
fn connect() -> Option<x11rb::rust_connection::RustConnection> {
    x11rb::connect(None)
        .map_err(|e| tracing::warn!(error = %e, "wm state: no X connection to ask on"))
        .ok()
        .map(|(conn, _)| conn)
}

#[cfg(target_os = "linux")]
#[derive(Debug, Clone, Copy)]
struct StateAtoms {
    state: u32,
    fullscreen: u32,
    max_horz: u32,
    max_vert: u32,
}

/// The atoms, made if need be (winit has made them on any X server it
/// opened a window on). Nothing else is created; dropping the connection
/// closes it.
#[cfg(target_os = "linux")]
fn intern_state_atoms() -> Option<StateAtoms> {
    intern_on(&connect()?)
}

#[cfg(target_os = "linux")]
fn intern_on(conn: &x11rb::rust_connection::RustConnection) -> Option<StateAtoms> {
    use x11rb::protocol::xproto::ConnectionExt as _;
    let cookies = [
        conn.intern_atom(false, b"_NET_WM_STATE").ok()?,
        conn.intern_atom(false, b"_NET_WM_STATE_FULLSCREEN").ok()?,
        conn.intern_atom(false, b"_NET_WM_STATE_MAXIMIZED_HORZ")
            .ok()?,
        conn.intern_atom(false, b"_NET_WM_STATE_MAXIMIZED_VERT")
            .ok()?,
    ];
    let mut got = Vec::with_capacity(4);
    for c in cookies {
        got.push(c.reply().ok()?.atom);
    }
    Some(StateAtoms {
        state: got[0],
        fullscreen: got[1],
        max_horz: got[2],
        max_vert: got[3],
    })
}

/// One connection, two waits: the atoms (made if need be, as above), then
/// the property.
#[cfg(target_os = "linux")]
fn query_state(xid: u32) -> Option<WmState> {
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _};
    let conn = connect()?;
    let atoms = intern_on(&conn)?;
    let prop = conn
        .get_property(false, xid, atoms.state, AtomEnum::ATOM, 0, 64)
        .ok()?
        .reply()
        .map_err(|e| tracing::warn!(error = %e, "wm state: reading _NET_WM_STATE failed"))
        .ok()?;
    let on: Vec<u32> = prop.value32().map(|a| a.collect()).unwrap_or_default();
    Some(WmState {
        fullscreen: on.contains(&atoms.fullscreen),
        maximized: on.contains(&atoms.max_horz) && on.contains(&atoms.max_vert),
    })
}
