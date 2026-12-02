//! X11 glue for Linux (3.38.0, plan `docs/plans/linux-wave-1.md`, Design
//! 6): the monitor under the pointer (the panel opens there), the focused
//! window and its `WM_CLASS` (the paste goes back to it, with Ctrl+Shift+v
//! in a terminal), and whether Return is still held (its key repeat must
//! not land in the window a paste goes to).
//!
//! One connection for the process, made on first use and made again after
//! an error. Every call is best effort: no X server answers None.

use std::sync::Mutex;

use x11rb::connection::Connection;
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ClientMessageEvent, ConnectionExt as _, EventMask, Window,
};
use x11rb::rust_connection::RustConnection;

struct Conn {
    conn: RustConnection,
    root: Window,
    /// The keycode of Return, looked up once.
    ret: Option<u8>,
}

static CONN: Mutex<Option<Conn>> = Mutex::new(None);

/// Run `f` on the shared connection; on an error the connection is dropped
/// and the next call connects again.
fn with<R>(f: impl FnOnce(&mut Conn) -> Result<R, String>) -> Option<R> {
    let mut slot = CONN.lock().unwrap_or_else(|p| p.into_inner());
    if slot.is_none() {
        let (conn, screen) = x11rb::connect(None).ok()?;
        let root = conn.setup().roots.get(screen)?.root;
        *slot = Some(Conn {
            conn,
            root,
            ret: None,
        });
    }
    let c = slot.as_mut()?;
    match f(c) {
        Ok(r) => Some(r),
        Err(e) => {
            say!("x11: {e}");
            *slot = None;
            None
        }
    }
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn atom(c: &RustConnection, name: &str) -> Result<Atom, String> {
    Ok(c.intern_atom(false, name.as_bytes())
        .map_err(err)?
        .reply()
        .map_err(err)?
        .atom)
}

/// A monitor as RandR lists it, in root-window pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Monitor {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

/// The monitor holding `(px, py)`; else the one nearest to it; else None.
/// Pure (tested).
pub fn monitor_at(monitors: &[Monitor], px: i32, py: i32) -> Option<Monitor> {
    let inside =
        |m: &Monitor| px >= m.x && py >= m.y && px < m.x + m.w as i32 && py < m.y + m.h as i32;
    if let Some(m) = monitors.iter().find(|m| inside(m)) {
        return Some(*m);
    }
    let dist = |m: &Monitor| {
        let dx = (m.x - px).max(px - (m.x + m.w as i32 - 1)).max(0) as i64;
        let dy = (m.y - py).max(py - (m.y + m.h as i32 - 1)).max(0) as i64;
        dx * dx + dy * dy
    };
    monitors.iter().min_by_key(|m| dist(m)).copied()
}

/// The pointer's position and the monitors (RandR 1.5 `GetMonitors`; the
/// root window as one monitor when RandR has none).
pub fn pointer_and_monitors() -> Option<((i32, i32), Vec<Monitor>)> {
    with(|c| {
        let p = c
            .conn
            .query_pointer(c.root)
            .map_err(err)?
            .reply()
            .map_err(err)?;
        let mut mons: Vec<Monitor> = match c.conn.randr_get_monitors(c.root, true) {
            Ok(cookie) => match cookie.reply() {
                Ok(r) => r
                    .monitors
                    .iter()
                    .map(|m| Monitor {
                        x: i32::from(m.x),
                        y: i32::from(m.y),
                        w: u32::from(m.width),
                        h: u32::from(m.height),
                    })
                    .collect(),
                Err(_) => Vec::new(),
            },
            Err(_) => Vec::new(),
        };
        if mons.is_empty() {
            let g = c
                .conn
                .get_geometry(c.root)
                .map_err(err)?
                .reply()
                .map_err(err)?;
            mons.push(Monitor {
                x: 0,
                y: 0,
                w: u32::from(g.width),
                h: u32::from(g.height),
            });
        }
        Ok(((i32::from(p.root_x), i32::from(p.root_y)), mons))
    })
}

/// `Xft.dpi` from the root window's `RESOURCE_MANAGER`, the scale winit
/// takes for X11 when it is set (dpi / 96). None when it is not.
pub fn xft_scale() -> Option<f64> {
    let text = with(|c| {
        let r = c
            .conn
            .get_property(
                false,
                c.root,
                AtomEnum::RESOURCE_MANAGER,
                AtomEnum::STRING,
                0,
                1 << 20,
            )
            .map_err(err)?
            .reply()
            .map_err(err)?;
        Ok(String::from_utf8_lossy(&r.value).into_owned())
    })?;
    xft_dpi(&text).map(|d| d / 96.0)
}

/// `Xft.dpi:` in an X resources text. Pure (tested).
pub fn xft_dpi(resources: &str) -> Option<f64> {
    resources.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        (k.trim() == "Xft.dpi")
            .then(|| v.trim().parse::<f64>().ok())
            .flatten()
            .filter(|d| *d > 0.0)
    })
}

/// The focused window: the X input focus (dwm and most window managers
/// put it on the client), else what the window manager says is active
/// (`_NET_ACTIVE_WINDOW`; dwm leaves it stale after focus moves it did
/// not make). None for the root or nothing.
pub fn active_window() -> Option<u32> {
    with(|c| {
        let focus = c
            .conn
            .get_input_focus()
            .map_err(err)?
            .reply()
            .map_err(err)?
            .focus;
        if focus > 1 && focus != c.root {
            return Ok(Some(focus));
        }
        let net = atom(&c.conn, "_NET_ACTIVE_WINDOW")?;
        let r = c
            .conn
            .get_property(false, c.root, net, AtomEnum::WINDOW, 0, 1)
            .map_err(err)?
            .reply()
            .map_err(err)?;
        Ok(r.value32()
            .and_then(|mut v| v.next())
            .filter(|w| *w > 1 && *w != c.root))
    })
    .flatten()
}

/// `window`'s `WM_CLASS` (instance, class), or its nearest ancestor's
/// that has one (the input focus can be a child of the client window).
pub fn window_class(window: u32) -> Option<(String, String)> {
    with(|c| {
        let mut w = window;
        for _ in 0..8 {
            let r = c
                .conn
                .get_property(false, w, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 256)
                .map_err(err)?
                .reply()
                .map_err(err)?;
            if let Some(pair) = parse_wm_class(&r.value) {
                return Ok(Some(pair));
            }
            let t = c.conn.query_tree(w).map_err(err)?.reply().map_err(err)?;
            if t.parent == 0 || t.parent == t.root {
                return Ok(None);
            }
            w = t.parent;
        }
        Ok(None)
    })
    .flatten()
}

/// `WM_CLASS`'s value: two NUL-terminated strings. Pure (tested).
pub fn parse_wm_class(value: &[u8]) -> Option<(String, String)> {
    if value.is_empty() {
        return None;
    }
    let mut parts = value.split(|b| *b == 0);
    let instance = String::from_utf8_lossy(parts.next()?).into_owned();
    let class = String::from_utf8_lossy(parts.next().unwrap_or_default()).into_owned();
    (!instance.is_empty() || !class.is_empty()).then_some((instance, class))
}

/// Ask the window manager to activate `window` (`_NET_ACTIVE_WINDOW`, from
/// a pager: source 2). dwm marks a window it does not focus urgent, so
/// this is sent only when the focus is elsewhere.
pub fn activate(window: u32) -> bool {
    with(|c| {
        let net = atom(&c.conn, "_NET_ACTIVE_WINDOW")?;
        let ev = ClientMessageEvent::new(32, window, net, [2u32, 0, 0, 0, 0]);
        c.conn
            .send_event(
                false,
                c.root,
                EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
                ev,
            )
            .map_err(err)?;
        c.conn.flush().map_err(err)?;
        Ok(true)
    })
    .unwrap_or(false)
}

/// Right before a launch that opens a window (`crate::fullscreen`): if `window` (the one
/// the person was in before the panel; else the focused or active one) is fullscreen, ask
/// the window manager to take it out, so the new window is tiled beside it instead of
/// opening invisible underneath. On a connection of its own on a thread, bounded by
/// `fullscreen::BOUND`: a display that does not answer never holds the launch (or the
/// shared connection). Returns what happened, for the log.
pub fn leave_fullscreen_for_launch(window: Option<u32>) -> String {
    let (tx, rx) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("leave-fullscreen".into())
        .spawn(move || {
            let _ = tx.send(leave_fullscreen_now(window));
        });
    if let Err(e) = spawned {
        return format!("no thread ({e})");
    }
    match rx.recv_timeout(crate::fullscreen::BOUND) {
        Ok(Ok(said)) => said,
        Ok(Err(e)) => format!("X: {e}"),
        Err(_) => format!(
            "the X server did not answer within {} ms; launching anyway",
            crate::fullscreen::BOUND.as_millis()
        ),
    }
}

fn leave_fullscreen_now(window: Option<u32>) -> Result<String, String> {
    use crate::fullscreen::{Verdict, remove_request, verdict};
    let (conn, screen) = x11rb::connect(None).map_err(err)?;
    let root = conn.setup().roots.get(screen).ok_or("no screen")?.root;
    let target = match window.filter(|w| *w > 1 && *w != root) {
        Some(w) => Some(w),
        None => {
            let focus = conn
                .get_input_focus()
                .map_err(err)?
                .reply()
                .map_err(err)?
                .focus;
            if focus > 1 && focus != root {
                Some(focus)
            } else {
                let net = atom(&conn, "_NET_ACTIVE_WINDOW")?;
                conn.get_property(false, root, net, AtomEnum::WINDOW, 0, 1)
                    .map_err(err)?
                    .reply()
                    .map_err(err)?
                    .value32()
                    .and_then(|mut v| v.next())
                    .filter(|w| *w > 1 && *w != root)
            }
        }
    };
    let Some(target) = target else {
        return Ok(Verdict::NoWindow.words().into());
    };
    // Up to the client: the window that carries WM_STATE (the focus can be a child of it).
    let wm_state = atom(&conn, "WM_STATE")?;
    let mut client = target;
    for _ in 0..8 {
        let p = conn
            .get_property(false, client, wm_state, AtomEnum::ANY, 0, 0)
            .map_err(err)?
            .reply()
            .map_err(err)?;
        if p.type_ != 0 {
            break;
        }
        let t = conn.query_tree(client).map_err(err)?.reply().map_err(err)?;
        if t.parent == 0 || t.parent == t.root {
            break;
        }
        client = t.parent;
    }
    let attrs = conn
        .get_window_attributes(client)
        .map_err(err)?
        .reply()
        .map_err(err)?;
    let class = conn
        .get_property(false, client, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 256)
        .map_err(err)?
        .reply()
        .map_err(err)?;
    let ours = parse_wm_class(&class.value)
        .is_some_and(|(_, c)| c.eq_ignore_ascii_case(crate::brand::APP_ID));
    let (net_state, net_fs) = (
        atom(&conn, "_NET_WM_STATE")?,
        atom(&conn, "_NET_WM_STATE_FULLSCREEN")?,
    );
    let states: Vec<u32> = conn
        .get_property(false, client, net_state, AtomEnum::ATOM, 0, 32)
        .map_err(err)?
        .reply()
        .map_err(err)?
        .value32()
        .map(|v| v.collect())
        .unwrap_or_default();
    let v = verdict(Some(client), attrs.override_redirect, ours, &states, net_fs);
    if v == Verdict::Leave {
        let ev = ClientMessageEvent::new(32, client, net_state, remove_request(net_fs));
        conn.send_event(
            false,
            root,
            EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
            ev,
        )
        .map_err(err)?
        .check()
        .map_err(err)?;
        conn.flush().map_err(err)?;
    }
    Ok(format!("window 0x{client:x}: {}", v.words()))
}

/// Whether Shift, Control, Alt or Super is held (the pointer's modifier
/// mask): a hotkey's modifiers, until the user lets go.
pub fn modifiers_held() -> bool {
    use x11rb::protocol::xproto::KeyButMask as M;
    with(|c| {
        let p = c
            .conn
            .query_pointer(c.root)
            .map_err(err)?
            .reply()
            .map_err(err)?;
        Ok(p.mask.intersects(M::SHIFT | M::CONTROL | M::MOD1 | M::MOD4))
    })
    .unwrap_or(false)
}

/// Whether `window` is mapped and viewable.
pub fn viewable(window: u32) -> bool {
    use x11rb::protocol::xproto::MapState;
    with(|c| {
        let a = c
            .conn
            .get_window_attributes(window)
            .map_err(err)?
            .reply()
            .map_err(err)?;
        Ok(a.map_state == MapState::VIEWABLE)
    })
    .unwrap_or(false)
}

/// Raise `window` and give it the input focus (a client may focus its
/// own viewable window; dwm keeps it while the window is its selected
/// client). True when the request went out.
pub fn take_focus(window: u32) -> bool {
    use x11rb::protocol::xproto::{ConfigureWindowAux, InputFocus, StackMode};
    with(|c| {
        c.conn
            .configure_window(
                window,
                &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE),
            )
            .map_err(err)?;
        c.conn
            .set_input_focus(InputFocus::PARENT, window, x11rb::CURRENT_TIME)
            .map_err(err)?;
        c.conn.flush().map_err(err)?;
        Ok(true)
    })
    .unwrap_or(false)
}

/// Is Return held down right now (`QueryKeymap`)?
pub fn return_is_down() -> bool {
    with(|c| {
        let code = match c.ret {
            Some(k) => k,
            None => {
                let k = keycode_of(&c.conn, 0xff0d)?.ok_or("no keycode for Return")?;
                c.ret = Some(k);
                k
            }
        };
        let keys = c
            .conn
            .query_keymap()
            .map_err(err)?
            .reply()
            .map_err(err)?
            .keys;
        Ok(keys[usize::from(code / 8)] & (1 << (code % 8)) != 0)
    })
    .unwrap_or(false)
}

/// The first keycode whose keysyms include `keysym`.
fn keycode_of(c: &RustConnection, keysym: u32) -> Result<Option<u8>, String> {
    let setup = c.setup();
    let (min, max) = (setup.min_keycode, setup.max_keycode);
    let m = c
        .get_keyboard_mapping(min, max - min + 1)
        .map_err(err)?
        .reply()
        .map_err(err)?;
    let per = usize::from(m.keysyms_per_keycode.max(1));
    Ok(m.keysyms
        .chunks(per)
        .position(|syms| syms.contains(&keysym))
        .and_then(|i| u8::try_from(i).ok())
        .map(|i| min + i))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pointer_picks_its_monitor_else_the_nearest() {
        let left = Monitor {
            x: 0,
            y: 0,
            w: 2560,
            h: 1440,
        };
        let right = Monitor {
            x: 2560,
            y: 0,
            w: 1920,
            h: 1080,
        };
        let both = [left, right];
        assert_eq!(monitor_at(&both, 10, 10), Some(left));
        assert_eq!(monitor_at(&both, 2560, 0), Some(right));
        assert_eq!(monitor_at(&both, 4479, 1079), Some(right));
        // Below the shorter monitor: the nearest one.
        assert_eq!(monitor_at(&both, 3000, 1300), Some(right));
        assert_eq!(monitor_at(&both, 100, 5000), Some(left));
        assert_eq!(monitor_at(&[], 0, 0), None);
    }

    #[test]
    fn wm_class_is_two_nul_terminated_strings() {
        assert_eq!(
            parse_wm_class(b"st-256color\0St\0"),
            Some(("st-256color".into(), "St".into()))
        );
        assert_eq!(
            parse_wm_class(b"\0pluck\0"),
            Some((String::new(), "pluck".into()))
        );
        assert_eq!(
            parse_wm_class(b"kitty\0"),
            Some(("kitty".into(), String::new()))
        );
        assert_eq!(parse_wm_class(b""), None);
        assert_eq!(parse_wm_class(b"\0\0"), None);
    }

    #[test]
    fn xft_dpi_is_read_from_the_resources() {
        assert_eq!(xft_dpi("Xft.antialias:\t1\nXft.dpi:\t144\n"), Some(144.0));
        assert_eq!(xft_dpi("Xft.dpi: 96"), Some(96.0));
        assert_eq!(xft_dpi("Xcursor.size: 24\n"), None);
        assert_eq!(xft_dpi("Xft.dpi: none"), None);
    }
}
