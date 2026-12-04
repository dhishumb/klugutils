//! The window manager proper: the X connection, the table of managed
//! windows and the handler for every X event. Non-reparenting: a managed
//! window is the client's own top-level with our border on it.
//!
//! Nothing here calls the event sink while the table is borrowed: handlers
//! queue `PlatformEvent`s in `State::out` and `deliver` hands them over
//! afterwards, so the reactor is free to call back into the platform.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tatami_core::{
    AppInfo, EventSink, KeySink, MonitorInfo, PlatformError, PlatformEvent, Shape, WindowInfo,
};
use tatami_protocol::{Rect, WindowHandle};
use x11rb::connection::Connection;
use x11rb::errors::ReplyOrIdError;
use x11rb::properties::{WmClass, WmHints, WmSizeHints};
use x11rb::protocol::Event;
use x11rb::protocol::randr::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{
    Allow, Atom, AtomEnum, ButtonIndex, ButtonPressEvent, ChangeWindowAttributesAux,
    ClientMessageEvent, ConfigWindow, ConfigureNotifyEvent, ConfigureRequestEvent,
    ConfigureWindowAux, ConnectionExt as _, CreateWindowAux, EventMask, GrabMode, InputFocus,
    MapState, ModMask, PropMode, Window, WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::{CURRENT_TIME, NONE};

use crate::cursor::{self, Cursors};
use crate::held::Held;
use crate::keys::Keys;
use crate::launch::Commands;
use crate::monitors;
use crate::overlay::Overlay;

pub(crate) type XResult<T> = Result<T, ReplyOrIdError>;
/// Asks the main loop to pump again by a given time (`None`: no need).
pub(crate) type WakeAt = Box<dyn Fn(Option<std::time::Instant>)>;

x11rb::atom_manager! {
    pub(crate) Atoms: AtomsCookie {
        WM_PROTOCOLS,
        WM_DELETE_WINDOW,
        WM_TAKE_FOCUS,
        WM_STATE,
        UTF8_STRING,
        _NET_SUPPORTED,
        _NET_SUPPORTING_WM_CHECK,
        _NET_WM_NAME,
        _NET_WM_PID,
        _NET_ACTIVE_WINDOW,
        _NET_CLIENT_LIST,
        _NET_WM_STATE,
        _NET_WM_STATE_FULLSCREEN,
        _NET_WM_WINDOW_TYPE,
        _NET_WM_WINDOW_TYPE_DESKTOP,
        _NET_WM_WINDOW_TYPE_DOCK,
        _NET_WM_WINDOW_TYPE_NOTIFICATION,
        _NET_WM_WINDOW_TYPE_DIALOG,
        _NET_WM_WINDOW_TYPE_UTILITY,
        _NET_WM_WINDOW_TYPE_TOOLBAR,
        _NET_WM_WINDOW_TYPE_SPLASH,
        _NET_WM_WINDOW_TYPE_MENU,
    }
}

/// Border width in pixels, and its two colours (ARGB; the alpha matters
/// only on 32-bit client visuals).
const BORDER: u32 = 2;
const BORDER_FOCUSED: u32 = 0xFF73_B8FF;
const BORDER_NORMAL: u32 = 0xFF33_3338;

/// ICCCM `WM_STATE` values.
const STATE_NORMAL: u32 = 1;
const STATE_ICONIC: u32 = 3;

pub(crate) struct Win {
    pub pid: i32,
    pub class: String,
    pub title: String,
    /// Outer frame (border included), as the core sees it.
    pub frame: Rect,
    /// Dialogs, transients and fixed-size windows: reported as not
    /// resizable, which is how the core knows to float them.
    pub float_hint: bool,
    /// Minimum inner size from `WM_NORMAL_HINTS`.
    pub min: (u32, u32),
    pub delete: bool,
    pub take_focus: bool,
    /// ICCCM `WM_HINTS` input: false asks the window manager never to set
    /// the keyboard focus on it (Ermine under a covering window). Read at
    /// manage and on every `WM_HINTS` change.
    pub input: bool,
    /// The core has placed this window at least once; from then on the
    /// client's own configure requests are answered, not obeyed.
    pub placed: bool,
    /// On screen (as far as X is concerned).
    pub mapped: bool,
    /// On a workspace that is not showing: unmapped by us, `frame` is
    /// the parking spot the core believes it sits in.
    pub hidden: bool,
    /// `UnmapNotify`s still to come for our own unmaps; any other one
    /// means the client withdrew the window.
    pub unmaps: u32,
    /// The app asked for fullscreen (`_NET_WM_STATE_FULLSCREEN`): while
    /// the core gives it (about) a whole monitor, it gets the whole
    /// monitor, no gaps and no border.
    pub fullscreen: bool,
}

#[derive(Default)]
pub(crate) struct State {
    pub wins: HashMap<Window, Win>,
    /// In the order they were managed (for `_NET_CLIENT_LIST`).
    pub order: Vec<Window>,
    pub focused: Option<Window>,
    /// The window wearing the focused border (the X focus once given).
    pub bordered: Option<Window>,
    pub out: Vec<PlatformEvent>,
    pub screens_changed: bool,
    /// Monitor frames as last queried, to tell a parking spot from a
    /// place on screen.
    pub mons: Vec<Rect>,
    pub drag: Option<Drag>,
}

/// A window following the pointer: the leader with the left button moves
/// it, with the right button resizes it from its bottom-right corner. The reactor
/// hears every step as a frame change and decides what it meant once the
/// window comes to rest (a float stays, a tile swaps or snaps back).
pub(crate) struct Drag {
    win: Window,
    resize: bool,
    /// Pointer and frame when the button went down.
    from: (i16, i16),
    frame: Rect,
}

pub(crate) struct Shared {
    /// Shared with the watchdog, which releases our grabs on it when the
    /// main thread is stuck (`watchdog.rs`).
    pub conn: Arc<RustConnection>,
    pub root: Window,
    pub atoms: Atoms,
    /// The EWMH "supporting WM check" window; also proof to ourselves
    /// that the connection is alive. Never mapped: `keyboard_taken`
    /// grabs on it.
    pub(crate) check: Window,
    /// Bits of a resource id that belong to the client, not the server.
    id_mask: u32,
    /// Our own resource ids' base: a window with it is one of ours.
    id_base: u32,
    pub st: RefCell<State>,
    /// What waits for another client to let go of the keyboard
    /// (`held.rs`).
    pub(crate) held: RefCell<Held>,
    sink: RefCell<Option<EventSink>>,
    pub(crate) keys: RefCell<Keys>,
    pub(crate) key_sink: RefCell<Option<KeySink>>,
    pub(crate) screen: usize,
    pub(crate) overlay: RefCell<Overlay>,
    /// Asks the main loop to run `pump` again by a given time.
    pub(crate) wake_at: RefCell<Option<WakeAt>>,
    /// How to start each app again; see `launch`.
    pub(crate) commands: RefCell<Commands>,
    /// The watchdog let go of the keyboard and the pointer while this
    /// thread was stuck; `after_rescue` takes back what is still wanted.
    pub(crate) rescued: Arc<AtomicBool>,
    /// The pointer's shapes for a leader drag.
    cursors: Cursors,
}

fn rect(x: i16, y: i16, w: u16, h: u16, border: u32) -> Rect {
    Rect::new(
        f64::from(x),
        f64::from(y),
        f64::from(u32::from(w) + 2 * border),
        f64::from(u32::from(h) + 2 * border),
    )
}

/// The size hints' minimum (inner size) as the outer frame the core plans
/// with, 0 in a dimension with none; `None` without one.
pub(crate) fn outer_min(min: (u32, u32)) -> Option<tatami_protocol::Size> {
    let outer = |m: u32| {
        if m > 1 {
            f64::from(m + 2 * BORDER)
        } else {
            0.0
        }
    };
    let (w, h) = (outer(min.0), outer(min.1));
    (w > 0.0 || h > 0.0).then_some(tatami_protocol::Size { w, h })
}

/// Outer frame to X geometry: position, then the inner size.
fn geometry(r: &Rect, min: (u32, u32)) -> (i32, i32, u32, u32) {
    let inner = |outer: f64, min: u32| {
        ((outer.round() as i64 - 2 * i64::from(BORDER)).max(1) as u32).max(min)
    };
    (
        r.x.round() as i32,
        r.y.round() as i32,
        inner(r.w, min.0),
        inner(r.h, min.1),
    )
}

impl Shared {
    /// Connect and become the window manager. Fails when another one
    /// already holds the root window's substructure redirect.
    /// `commands`: the file that remembers how each app was started.
    pub fn connect(commands: std::path::PathBuf) -> Result<Self, String> {
        let (conn, screen) = RustConnection::connect(None).map_err(|e| format!("X11: {e}"))?;
        let setup = conn.setup();
        let root = setup.roots[screen].root;
        let id_mask = setup.resource_id_mask;
        let id_base = setup.resource_id_base;
        let mask = EventMask::SUBSTRUCTURE_REDIRECT
            | EventMask::SUBSTRUCTURE_NOTIFY
            | EventMask::STRUCTURE_NOTIFY
            | EventMask::PROPERTY_CHANGE;
        conn.change_window_attributes(root, &ChangeWindowAttributesAux::new().event_mask(mask))
            .map_err(|e| format!("X11: {e}"))?
            .check()
            .map_err(|_| "another window manager is running on this display".to_string())?;
        let init = || -> XResult<(Atoms, Window)> {
            let atoms = Atoms::new(&conn)?.reply()?;
            let check = conn.generate_id()?;
            conn.create_window(
                0,
                check,
                root,
                -1,
                -1,
                1,
                1,
                0,
                WindowClass::INPUT_ONLY,
                0,
                &CreateWindowAux::new().override_redirect(1),
            )?;
            for w in [root, check] {
                conn.change_property32(
                    PropMode::REPLACE,
                    w,
                    atoms._NET_SUPPORTING_WM_CHECK,
                    AtomEnum::WINDOW,
                    &[check],
                )?;
            }
            conn.change_property8(
                PropMode::REPLACE,
                check,
                atoms._NET_WM_NAME,
                atoms.UTF8_STRING,
                b"tatami",
            )?;
            conn.change_property32(
                PropMode::REPLACE,
                root,
                atoms._NET_SUPPORTED,
                AtomEnum::ATOM,
                &[
                    atoms._NET_SUPPORTED,
                    atoms._NET_SUPPORTING_WM_CHECK,
                    atoms._NET_WM_NAME,
                    atoms._NET_ACTIVE_WINDOW,
                    atoms._NET_CLIENT_LIST,
                    atoms._NET_WM_WINDOW_TYPE,
                    atoms._NET_WM_STATE,
                    atoms._NET_WM_STATE_FULLSCREEN,
                ],
            )?;
            conn.randr_select_input(
                root,
                randr::NotifyMask::SCREEN_CHANGE
                    | randr::NotifyMask::CRTC_CHANGE
                    | randr::NotifyMask::OUTPUT_CHANGE,
            )?;
            Ok((atoms, check))
        };
        let (atoms, check) = init().map_err(|e| format!("X11: {e}"))?;
        let cursors = cursor::set_up(&conn, root);
        let sh = Self {
            conn: Arc::new(conn),
            root,
            atoms,
            check,
            id_mask,
            id_base,
            st: RefCell::default(),
            held: RefCell::default(),
            sink: RefCell::default(),
            keys: RefCell::default(),
            key_sink: RefCell::default(),
            screen,
            overlay: RefCell::default(),
            wake_at: RefCell::default(),
            commands: RefCell::new(Commands::load(commands, std::time::Instant::now())),
            rescued: Arc::default(),
            cursors,
        };
        sh.init_keys().map_err(|e| format!("X11: {e}"))?;
        sh.scan().map_err(|e| format!("X11: {e}"))?;
        Ok(sh)
    }

    pub fn set_sink(&self, sink: EventSink) {
        *self.sink.borrow_mut() = Some(sink);
    }

    /// Hand queued events to the sink. Events queued by the sink's own
    /// calls into the platform are picked up by the same loop.
    pub fn deliver(&self) {
        loop {
            let batch = std::mem::take(&mut self.st.borrow_mut().out);
            if batch.is_empty() {
                return;
            }
            let Some(mut sink) = self.sink.borrow_mut().take() else {
                return;
            };
            for ev in batch {
                sink(ev);
            }
            self.sink.borrow_mut().get_or_insert(sink);
        }
    }

    /// Drain every event the connection has, then flush our requests.
    pub fn pump(&self) {
        loop {
            match self.conn.poll_for_event() {
                Ok(Some(ev)) => {
                    if let Err(e) = self.handle(ev) {
                        tracing::debug!("x11: {e}");
                    }
                    self.deliver();
                }
                Ok(None) => break,
                Err(e) => {
                    // The server is gone; so is the session.
                    tracing::error!("X connection lost: {e}");
                    std::process::exit(1);
                }
            }
        }
        // After the events that queued up while we were stuck: they may
        // have ended the mode or the drag already.
        if self.rescued.swap(false, Ordering::Acquire) {
            self.after_rescue();
        }
        let now = std::time::Instant::now();
        self.look_again(now);
        self.overlay.borrow_mut().tick(self, now);
        if std::mem::take(&mut self.st.borrow_mut().screens_changed) {
            self.st.borrow_mut().out.push(PlatformEvent::ScreensChanged);
            self.deliver();
        }
        self.rearm();
        if let Err(e) = self.conn.flush() {
            tracing::error!("X connection lost: {e}");
            std::process::exit(1);
        }
    }

    /// The watchdog replayed clicks and let go of the keyboard and of a
    /// drag's pointer grab while this thread was stuck. A drag is over
    /// (its button was released long ago, or the stale press that began
    /// it grabbed the pointer after the fact); a keyboard grab the core
    /// still wants is taken again, so what the user sees (a mode, a
    /// prompt) and where keys go agree once more.
    fn after_rescue(&self) {
        if self.st.borrow_mut().drag.take().is_some() {
            let _ = self.conn.ungrab_pointer(CURRENT_TIME);
        }
        let all = self.keys.borrow().all;
        let regrabbed = all && self.grab_keyboard().unwrap_or(false);
        if all && !regrabbed {
            self.keys.borrow_mut().all = false;
        }
        tracing::info!(
            "main loop caught up after the watchdog{}",
            if regrabbed {
                "; the keyboard is the mode's again"
            } else {
                ""
            }
        );
    }

    pub fn screens(&self) -> Vec<MonitorInfo> {
        let mons = monitors::query(&self.conn, self.root).unwrap_or_else(|e| {
            tracing::warn!("monitors: {e}");
            Vec::new()
        });
        self.st.borrow_mut().mons = mons.iter().map(|m| m.frame).collect();
        mons
    }

    /// The status text changed: publish it on the root window (for
    /// anything that wants to read it) and let the pill decide whether
    /// it is worth showing.
    pub fn set_status(&self, text: &str) {
        let _ = self.conn.change_property8(
            PropMode::REPLACE,
            self.root,
            AtomEnum::WM_NAME,
            AtomEnum::STRING,
            text.as_bytes(),
        );
        // Where the user is looking: the monitor under the pointer.
        let mons = self.screens();
        let at = self
            .conn
            .query_pointer(self.root)
            .ok()
            .and_then(|c| c.reply().ok())
            .map(|p| tatami_protocol::Point {
                x: f64::from(p.root_x),
                y: f64::from(p.root_y),
            });
        let Some(mon) = at
            .and_then(|p| mons.iter().find(|m| m.frame.contains(p)))
            .or_else(|| mons.iter().find(|m| m.is_main))
            .or(mons.first())
        else {
            return;
        };
        self.overlay.borrow_mut().status(self, text, mon);
        self.rearm();
    }

    /// Have the main loop pump again by the earliest thing waiting: a
    /// toast to take down, a look at whether the keyboard is free.
    fn rearm(&self) {
        let due = [self.overlay.borrow().due(), self.next_look()]
            .into_iter()
            .flatten()
            .min();
        if let Some(wake_at) = self.wake_at.borrow().as_ref() {
            wake_at(due);
        }
    }

    /// `w` is a window of ours (the check window, the sheet, the pill,
    /// the outline), not a client's.
    pub(crate) fn ours(&self, w: Window) -> bool {
        w & !self.id_mask == self.id_base
    }

    // ---- properties ----------------------------------------------------

    fn prop(&self, w: Window, prop: Atom, len: u32) -> Option<Vec<u8>> {
        let r = self
            .conn
            .get_property(false, w, prop, AtomEnum::ANY, 0, len)
            .ok()?
            .reply()
            .ok()?;
        (r.type_ != NONE).then_some(r.value)
    }

    fn prop32(&self, w: Window, prop: Atom) -> Vec<u32> {
        self.conn
            .get_property(false, w, prop, AtomEnum::ANY, 0, 64)
            .ok()
            .and_then(|c| c.reply().ok())
            .and_then(|r| r.value32().map(Iterator::collect))
            .unwrap_or_default()
    }

    fn title(&self, w: Window) -> String {
        let bytes = self
            .prop(w, self.atoms._NET_WM_NAME, 1024)
            .filter(|v| !v.is_empty())
            .or_else(|| self.prop(w, AtomEnum::WM_NAME.into(), 1024))
            .unwrap_or_default();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    /// The owning process, or a stand-in id per X client for one that
    /// does not say (the core groups windows by pid).
    fn pid(&self, w: Window) -> i32 {
        match self.prop32(w, self.atoms._NET_WM_PID).first() {
            Some(&p) if p > 0 && p < 1 << 30 => p as i32,
            _ => (1 << 30) | ((w & !self.id_mask) >> self.id_mask.trailing_ones()) as i32,
        }
    }

    // ---- managing ------------------------------------------------------

    /// Adopt the windows that were here before us, quietly: the reactor's
    /// first rescan finds them through `running_apps`/`app_windows`.
    fn scan(&self) -> XResult<()> {
        let tree = self.conn.query_tree(self.root)?.reply()?;
        for w in tree.children {
            let Ok(attrs) = self.conn.get_window_attributes(w)?.reply() else {
                continue;
            };
            // Viewable, or hidden by a previous tatamid (a hot swap, a
            // crash): ours either way.
            let viewable = attrs.map_state == MapState::VIEWABLE;
            let iconic = self.prop32(w, self.atoms.WM_STATE).first() == Some(&STATE_ICONIC);
            if attrs.override_redirect || !(viewable || iconic) {
                continue;
            }
            self.manage(w, viewable)?;
        }
        self.screens();
        self.st.borrow_mut().out.clear();
        self.publish_clients()?;
        Ok(())
    }

    /// Start managing `w`. `Ok(false)`: not a window to manage (a dock,
    /// the desktop, a notification, or gone already).
    fn manage(&self, w: Window, mapped: bool) -> XResult<bool> {
        if w == self.check || self.st.borrow().wins.contains_key(&w) {
            return Ok(false);
        }
        let Ok(geo) = self.conn.get_geometry(w)?.reply() else {
            return Ok(false);
        };
        let a = &self.atoms;
        let types = self.prop32(w, a._NET_WM_WINDOW_TYPE);
        let is = |t: Atom| types.contains(&t);
        if is(a._NET_WM_WINDOW_TYPE_DESKTOP)
            || is(a._NET_WM_WINDOW_TYPE_DOCK)
            || is(a._NET_WM_WINDOW_TYPE_NOTIFICATION)
        {
            return Ok(false);
        }
        let hints = WmSizeHints::get_normal_hints(&*self.conn, w)?
            .reply()
            .ok()
            .flatten();
        let size = |s: Option<(i32, i32)>| s.map(|(w, h)| (w.max(0) as u32, h.max(0) as u32));
        let (min, max) = hints.map_or((None, None), |h| (size(h.min_size), size(h.max_size)));
        let fixed = matches!((min, max), (Some(a), Some(b)) if a == b && a.0 > 0 && a.1 > 0);
        let transient = !self.prop32(w, AtomEnum::WM_TRANSIENT_FOR.into()).is_empty();
        let float_hint = fixed
            || transient
            || is(a._NET_WM_WINDOW_TYPE_DIALOG)
            || is(a._NET_WM_WINDOW_TYPE_UTILITY)
            || is(a._NET_WM_WINDOW_TYPE_TOOLBAR)
            || is(a._NET_WM_WINDOW_TYPE_SPLASH)
            || is(a._NET_WM_WINDOW_TYPE_MENU);
        let class = WmClass::get(&*self.conn, w)?
            .reply()
            .ok()
            .flatten()
            .map(|c| String::from_utf8_lossy(c.class()).into_owned())
            .unwrap_or_default();
        let protocols = self.prop32(w, a.WM_PROTOCOLS);
        let pid = self.pid(w);
        self.commands.borrow_mut().note(&class, pid);
        let win = Win {
            pid,
            class,
            title: self.title(w),
            frame: rect(geo.x, geo.y, geo.width, geo.height, BORDER),
            float_hint,
            min: min.unwrap_or((1, 1)),
            delete: protocols.contains(&a.WM_DELETE_WINDOW),
            take_focus: protocols.contains(&a.WM_TAKE_FOCUS),
            input: self.input_hint(w),
            placed: false,
            mapped,
            hidden: !mapped,
            unmaps: 0,
            fullscreen: false,
        };
        // Clicks on a window come to us first (and are replayed to it):
        // that is all click-to-focus is.
        self.conn.grab_button(
            false,
            w,
            EventMask::BUTTON_PRESS,
            GrabMode::SYNC,
            GrabMode::ASYNC,
            NONE,
            NONE,
            ButtonIndex::ANY,
            ModMask::ANY,
        )?;
        self.conn.change_window_attributes(
            w,
            &ChangeWindowAttributesAux::new()
                .event_mask(EventMask::PROPERTY_CHANGE)
                .border_pixel(BORDER_NORMAL),
        )?;
        self.conn
            .configure_window(w, &ConfigureWindowAux::new().border_width(BORDER))?;
        if mapped {
            self.set_wm_state(w, STATE_NORMAL)?;
        }

        let mut st = self.st.borrow_mut();
        let new_app = !st.wins.values().any(|o| o.pid == win.pid);
        let ev = if new_app {
            PlatformEvent::AppLaunched(app_info(&win))
        } else {
            PlatformEvent::WindowCreated(window_info(w, &win))
        };
        st.wins.insert(w, win);
        st.order.push(w);
        st.out.push(ev);
        Ok(true)
    }

    fn unmanage(&self, w: Window) -> XResult<()> {
        {
            let mut st = self.st.borrow_mut();
            let Some(win) = st.wins.remove(&w) else {
                drop(st);
                // Not ours: a locker's or a menu's window going may be
                // its grab going too.
                self.look_soon();
                return Ok(());
            };
            if st.bordered == Some(w) {
                st.bordered = None;
            }
            st.order.retain(|&o| o != w);
            st.out
                .push(PlatformEvent::WindowDestroyed(WindowHandle(u64::from(w))));
            if !st.wins.values().any(|o| o.pid == win.pid) {
                st.out.push(PlatformEvent::AppTerminated(win.pid));
                self.commands.borrow_mut().gone(win.pid);
            }
            if st.focused == Some(w) {
                st.focused = None;
            }
        }
        if self.st.borrow().focused.is_none() {
            self.focus_root()?;
        } else if fell_to_root(self.conn.get_input_focus()?.reply()?.focus, self.root) {
            // It was not ours to give back, but the keyboard was its: a
            // client that took the focus itself (Pluck's panel sets it
            // with RevertToParent) after we had given it elsewhere. Its
            // going handed the focus to the root, where typing goes
            // nowhere; the window we hold focused takes it back.
            self.give_focus()?;
        }
        self.publish_clients()
    }

    fn set_wm_state(&self, w: Window, state: u32) -> XResult<()> {
        self.conn.change_property32(
            PropMode::REPLACE,
            w,
            self.atoms.WM_STATE,
            self.atoms.WM_STATE,
            &[state, NONE],
        )?;
        Ok(())
    }

    fn publish_clients(&self) -> XResult<()> {
        let st = self.st.borrow();
        self.conn.change_property32(
            PropMode::REPLACE,
            self.root,
            self.atoms._NET_CLIENT_LIST,
            AtomEnum::WINDOW,
            &st.order,
        )?;
        Ok(())
    }

    // ---- focus ---------------------------------------------------------

    /// Nothing is focused (the caller cleared `focused`): the root takes
    /// the keyboard, so our key grabs keep working (with focus `None` the
    /// server discards every key).
    fn focus_root(&self) -> XResult<()> {
        self.give_focus()
    }

    /// Give `w` the keyboard because the user or an app chose it (a
    /// click, an activation request): the core hears `WindowFocused`
    /// when that changed the focus.
    pub fn focus(&self, w: Window) -> XResult<()> {
        self.set_focus(w, true)
    }

    /// Give `w` the keyboard. A focus the core asked for (`tell` false)
    /// is no news to it, and telling it would have it answer events
    /// older than its own last word.
    fn set_focus(&self, w: Window, tell: bool) -> XResult<()> {
        {
            let mut st = self.st.borrow_mut();
            if !st.wins.contains_key(&w) {
                return Ok(());
            }
            let prev = st.focused.replace(w);
            if tell && prev != Some(w) {
                st.out
                    .push(PlatformEvent::WindowFocused(WindowHandle(u64::from(w))));
            }
        }
        self.give_focus()
    }

    /// Give the X focus to the window the core's focus is on (the root
    /// when none): its border, the keyboard, `_NET_ACTIVE_WINDOW`. While
    /// another client holds the keyboard (a locker, a menu) nothing
    /// moves; `held.rs` gives it once the grab is let go.
    pub(crate) fn give_focus(&self) -> XResult<()> {
        if self.keyboard_taken() {
            self.hold_focus();
            return Ok(());
        }
        self.held.borrow_mut().focus = false;
        let (target, prev) = {
            let mut st = self.st.borrow_mut();
            let target = st
                .focused
                .and_then(|w| st.wins.get(&w).map(|win| (w, win.take_focus, win.input)));
            let prev = std::mem::replace(&mut st.bordered, target.map(|t| t.0));
            (target, prev)
        };
        if let Some(p) = prev.filter(|&p| Some(p) != target.map(|t| t.0)) {
            self.conn.change_window_attributes(
                p,
                &ChangeWindowAttributesAux::new().border_pixel(BORDER_NORMAL),
            )?;
        }
        let Some((w, take_focus, input)) = target else {
            self.conn
                .set_input_focus(InputFocus::POINTER_ROOT, self.root, CURRENT_TIME)?;
            self.conn
                .delete_property(self.root, self.atoms._NET_ACTIVE_WINDOW)?;
            return Ok(());
        };
        self.conn.change_window_attributes(
            w,
            &ChangeWindowAttributesAux::new().border_pixel(BORDER_FOCUSED),
        )?;
        // ICCCM: a window that says it takes no input is never given the
        // keyboard; one that also speaks WM_TAKE_FOCUS decides itself.
        if input {
            self.conn
                .set_input_focus(InputFocus::POINTER_ROOT, w, CURRENT_TIME)?;
        }
        if take_focus {
            self.client_message(w, self.atoms.WM_TAKE_FOCUS)?;
        }
        self.conn.change_property32(
            PropMode::REPLACE,
            self.root,
            self.atoms._NET_ACTIVE_WINDOW,
            AtomEnum::WINDOW,
            &[w],
        )?;
        Ok(())
    }

    /// `WM_HINTS` input of `w` (`accepts_input`); yes when unreadable.
    fn input_hint(&self, w: Window) -> bool {
        let hints = WmHints::get(&*self.conn, w)
            .ok()
            .and_then(|c| c.reply().ok())
            .flatten();
        accepts_input(hints.and_then(|h| h.input))
    }

    fn client_message(&self, w: Window, protocol: Atom) -> XResult<()> {
        let ev = ClientMessageEvent::new(
            32,
            w,
            self.atoms.WM_PROTOCOLS,
            [protocol, CURRENT_TIME, 0, 0, 0],
        );
        self.conn.send_event(false, w, EventMask::NO_EVENT, ev)?;
        Ok(())
    }

    // ---- what the core asks for ----------------------------------------

    pub fn set_frame(&self, w: Window, r: Rect) -> Result<(), PlatformError> {
        let mut st = self.st.borrow_mut();
        // The core hides a window by parking it in a corner. Here hiding
        // is unmapping: the parking spot is only what we answer when
        // asked where the window is.
        let park = tatami_core::parking::is_parked(&r, &st.mons);
        let mons = st.mons.clone();
        let win = st.wins.get_mut(&w).ok_or(PlatformError::NoWindow)?;
        win.placed = true;
        if park {
            win.frame = r;
            win.hidden = true;
            if std::mem::take(&mut win.mapped) {
                win.unmaps += 1;
                self.conn.unmap_window(w).map_err(other)?;
                self.set_wm_state(w, STATE_ICONIC).map_err(other)?;
            }
            if st.focused == Some(w) {
                st.focused = None;
                drop(st);
                self.focus_root().map_err(other)?;
            }
            return Ok(());
        }
        let (x, y, iw, ih) = geometry(&r, win.min);
        win.frame = Rect::new(
            f64::from(x),
            f64::from(y),
            f64::from(iw + 2 * BORDER),
            f64::from(ih + 2 * BORDER),
        );
        let whole = win
            .fullscreen
            .then(|| fills_a_monitor(&win.frame, &mons))
            .flatten();
        match whole {
            // What the core hears is the frame it asked for; what the
            // window gets is the monitor.
            Some(m) => {
                self.conn
                    .configure_window(w, &self.on_top(w, whole_monitor(&m)))
                    .map_err(other)?;
            }
            None => {
                if std::mem::take(&mut win.fullscreen) {
                    // The core took the window out of fullscreen (a
                    // layout command): tell the app it no longer is.
                    self.conn
                        .delete_property(w, self.atoms._NET_WM_STATE)
                        .map_err(other)?;
                }
                self.conn
                    .configure_window(
                        w,
                        &ConfigureWindowAux::new()
                            .x(x)
                            .y(y)
                            .width(iw)
                            .height(ih)
                            .border_width(BORDER),
                    )
                    .map_err(other)?;
            }
        }
        if std::mem::take(&mut win.hidden) {
            win.mapped = true;
            self.conn.map_window(w).map_err(other)?;
            self.set_wm_state(w, STATE_NORMAL).map_err(other)?;
        }
        Ok(())
    }

    pub fn raise(&self, w: Window) -> Result<(), PlatformError> {
        self.lift(w)?;
        self.set_focus(w, false).map_err(other)
    }

    /// Above its siblings (as far as `on_top` allows), the keyboard left
    /// where it is.
    pub fn lift(&self, w: Window) -> Result<(), PlatformError> {
        if !self.st.borrow().wins.contains_key(&w) {
            return Err(PlatformError::NoWindow);
        }
        self.conn
            .configure_window(w, &self.on_top(w, ConfigureWindowAux::new()))
            .map_err(other)?;
        Ok(())
    }

    pub fn close(&self, w: Window) -> Result<(), PlatformError> {
        let delete = self
            .st
            .borrow()
            .wins
            .get(&w)
            .ok_or(PlatformError::NoWindow)?
            .delete;
        if delete {
            self.client_message(w, self.atoms.WM_DELETE_WINDOW)
                .map_err(other)
        } else {
            self.conn.kill_client(w).map(drop).map_err(other)
        }
    }

    // ---- X events ------------------------------------------------------

    fn handle(&self, ev: Event) -> XResult<()> {
        match ev {
            Event::MapRequest(e) => self.on_map_request(e.window),
            Event::ConfigureRequest(e) => self.on_configure_request(&e),
            Event::DestroyNotify(e) => self.unmanage(e.window),
            // Only unmaps reported on the root (substructure): a window we
            // manage was withdrawn by its client.
            Event::UnmapNotify(e) if e.event == self.root => {
                let ours = {
                    let mut st = self.st.borrow_mut();
                    match st.wins.get_mut(&e.window) {
                        Some(win) if win.unmaps > 0 => {
                            win.unmaps -= 1;
                            true
                        }
                        _ => false,
                    }
                };
                if ours {
                    Ok(())
                } else {
                    self.unmanage(e.window)
                }
            }
            Event::Expose(e) if e.count == 0 => {
                self.overlay.borrow().expose(self, e.window);
                Ok(())
            }
            Event::ButtonPress(e) if self.overlay.borrow().owns(e.event) => {
                let cmd = self.overlay.borrow().click(e.event_x, e.event_y);
                if let Some(cmd) = cmd {
                    self.st.borrow_mut().out.push(PlatformEvent::Command(cmd));
                }
                Ok(())
            }
            Event::ButtonPress(e) if (e.detail == 1 || e.detail == 3) && self.starts_drag(&e) => {
                self.conn.allow_events(Allow::ASYNC_POINTER, e.time)?;
                let shape = if e.detail == 3 {
                    self.cursors.resizing
                } else {
                    self.cursors.moving
                };
                self.conn.grab_pointer(
                    false,
                    self.root,
                    EventMask::BUTTON_RELEASE | EventMask::POINTER_MOTION,
                    GrabMode::ASYNC,
                    GrabMode::ASYNC,
                    NONE,
                    shape,
                    e.time,
                )?;
                self.conn
                    .configure_window(e.event, &self.on_top(e.event, ConfigureWindowAux::new()))?;
                self.focus(e.event)
            }
            Event::MotionNotify(e) => self.on_drag(e.root_x, e.root_y),
            Event::ButtonRelease(e) => {
                if self.st.borrow_mut().drag.take().is_some() {
                    self.conn.ungrab_pointer(e.time)?;
                }
                Ok(())
            }
            Event::ButtonPress(e) => {
                let w = e.event;
                let float = self.st.borrow().wins.get(&w).map(|win| win.float_hint);
                if let Some(float) = float {
                    if float {
                        self.conn
                            .configure_window(w, &self.on_top(w, ConfigureWindowAux::new()))?;
                    }
                    self.focus(w)?;
                }
                self.conn.allow_events(Allow::REPLAY_POINTER, e.time)?;
                Ok(())
            }
            Event::ClientMessage(e) => {
                // A pager, a launcher or the app itself asks for a window
                // to be activated: the core's `focus --window-id` knows
                // how to get there (workspace switch included).
                if e.type_ == self.atoms._NET_ACTIVE_WINDOW {
                    self.ask_focus(e.window);
                } else if e.type_ == self.atoms._NET_WM_STATE {
                    let d = e.data.as_data32();
                    if d[1] == self.atoms._NET_WM_STATE_FULLSCREEN
                        || d[2] == self.atoms._NET_WM_STATE_FULLSCREEN
                    {
                        return self.on_fullscreen_request(e.window, d[0]);
                    }
                }
                Ok(())
            }
            Event::PropertyNotify(e) => {
                if e.atom == u32::from(AtomEnum::WM_HINTS) {
                    let input = self.input_hint(e.window);
                    if let Some(win) = self.st.borrow_mut().wins.get_mut(&e.window) {
                        win.input = input;
                    }
                }
                if e.atom == self.atoms._NET_WM_NAME || e.atom == u32::from(AtomEnum::WM_NAME) {
                    let title = self.title(e.window);
                    let mut st = self.st.borrow_mut();
                    if let Some(win) = st.wins.get_mut(&e.window)
                        && win.title != title
                    {
                        win.title.clone_from(&title);
                        st.out.push(PlatformEvent::TitleChanged(
                            WindowHandle(u64::from(e.window)),
                            title,
                        ));
                    }
                }
                Ok(())
            }
            Event::KeyPress(e) => {
                self.on_key_press(e.detail, e.state.into());
                Ok(())
            }
            Event::KeyRelease(e) => {
                self.on_key_release(e.detail, e.state.into());
                Ok(())
            }
            Event::XkbStateNotify(e) => {
                self.on_xkb_state(e.mods.into());
                Ok(())
            }
            Event::RandrScreenChangeNotify(_) | Event::RandrNotify(_) => {
                self.st.borrow_mut().screens_changed = true;
                Ok(())
            }
            // A root resize without RandR (a nested server being resized).
            Event::ConfigureNotify(e) if e.window == self.root => {
                self.st.borrow_mut().screens_changed = true;
                Ok(())
            }
            Event::Error(e) => {
                // Windows vanish between an event and our answer to it; a
                // BadWindow here is routine.
                tracing::trace!(?e, "x11 error");
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Whether this press begins a drag: the leader, and only the leader,
    /// is held over a window that is not fullscreen.
    fn starts_drag(&self, e: &ButtonPressEvent) -> bool {
        if !self.keys.borrow().leader_held(u16::from(e.state)) {
            return false;
        }
        let mut st = self.st.borrow_mut();
        let Some(win) = st.wins.get(&e.event).filter(|w| !w.fullscreen) else {
            return false;
        };
        st.drag = Some(Drag {
            win: e.event,
            resize: e.detail == 3,
            from: (e.root_x, e.root_y),
            frame: win.frame,
        });
        true
    }

    fn on_drag(&self, x: i16, y: i16) -> XResult<()> {
        let mut st = self.st.borrow_mut();
        let Some(d) = &st.drag else {
            return Ok(());
        };
        let (w, resize, f) = (d.win, d.resize, d.frame);
        let (dx, dy) = (f64::from(x - d.from.0), f64::from(y - d.from.1));
        let Some(win) = st.wins.get_mut(&w) else {
            st.drag = None;
            return Ok(());
        };
        let want = if resize {
            Rect::new(f.x, f.y, f.w + dx, f.h + dy)
        } else {
            Rect::new(f.x + dx, f.y + dy, f.w, f.h)
        };
        let (gx, gy, iw, ih) = geometry(&want, win.min);
        win.frame = Rect::new(
            f64::from(gx),
            f64::from(gy),
            f64::from(iw + 2 * BORDER),
            f64::from(ih + 2 * BORDER),
        );
        let frame = win.frame;
        self.conn.configure_window(
            w,
            &ConfigureWindowAux::new().x(gx).y(gy).width(iw).height(ih),
        )?;
        let h = WindowHandle(u64::from(w));
        st.out.push(if resize {
            PlatformEvent::WindowResized(h, frame)
        } else {
            PlatformEvent::WindowMoved(h, frame)
        });
        Ok(())
    }

    fn on_map_request(&self, w: Window) -> XResult<()> {
        if self.st.borrow().wins.contains_key(&w) {
            // A window we hid asks to be shown again.
            self.ask_focus(w);
            return Ok(());
        }
        if !self.manage(w, false)? {
            // Not ours to manage (a dock, the desktop): just show it.
            self.conn.map_window(w)?;
            return Ok(());
        }
        // The reactor places the window first, so it appears already
        // tiled; one it sent to a hidden workspace is never mapped.
        self.st
            .borrow_mut()
            .wins
            .entry(w)
            .and_modify(|win| win.hidden = false);
        self.deliver();
        self.publish_clients()?;
        let show = {
            let mut st = self.st.borrow_mut();
            match st.wins.get_mut(&w) {
                Some(win) if !win.hidden => {
                    win.mapped = true;
                    true
                }
                _ => false,
            }
        };
        if show {
            self.conn.map_window(w)?;
            self.set_wm_state(w, STATE_NORMAL)?;
            // The core notes a fresh window as focused but never raises it.
            // Never over a screen locker (`held.rs`).
            self.conn
                .configure_window(w, &self.on_top(w, ConfigureWindowAux::new()))?;
            self.focus(w)?;
        }
        Ok(())
    }

    /// An app asks to enter or leave fullscreen (`action`: 0 remove,
    /// 1 add, 2 toggle). The core does it as its own `fullscreen`, so
    /// the layout knows; on top of that the window gets the whole
    /// monitor for as long as the app's state says fullscreen.
    fn on_fullscreen_request(&self, w: Window, action: u32) -> XResult<()> {
        let on = {
            let mut st = self.st.borrow_mut();
            let Some(win) = st.wins.get(&w) else {
                return Ok(());
            };
            let on = match action {
                0 => false,
                1 => true,
                _ => !win.fullscreen,
            };
            // Already so (a launcher or Ermine asking to remove what Tatami
            // took away when the newcomer arrived): nothing to do, and no
            // focus moved for it.
            if on == win.fullscreen {
                return Ok(());
            }
            let cmd = ["focus", "--window-id", &w.to_string(), ";", "fullscreen"]
                .into_iter()
                .chain([if on { "on" } else { "off" }])
                .map(str::to_string)
                .collect();
            st.out.push(PlatformEvent::Command(cmd));
            on
        };
        self.deliver();
        let frame = {
            let mut st = self.st.borrow_mut();
            let Some(win) = st.wins.get_mut(&w) else {
                return Ok(());
            };
            win.fullscreen = on;
            win.frame
        };
        if on {
            self.conn.change_property32(
                PropMode::REPLACE,
                w,
                self.atoms._NET_WM_STATE,
                AtomEnum::ATOM,
                &[self.atoms._NET_WM_STATE_FULLSCREEN],
            )?;
        } else {
            self.conn.delete_property(w, self.atoms._NET_WM_STATE)?;
        }
        // Apply the new state to the frame the core last chose (it may
        // not have changed: a lone tile is already as big as it gets).
        let hidden = self.st.borrow().wins.get(&w).is_none_or(|win| win.hidden);
        if !hidden {
            self.set_frame(w, frame).map_err(|e| {
                ReplyOrIdError::ConnectionError(std::io::Error::other(e.to_string()).into())
            })?;
        }
        Ok(())
    }

    fn ask_focus(&self, w: Window) {
        let mut st = self.st.borrow_mut();
        if st.wins.contains_key(&w) {
            st.out.push(PlatformEvent::Command(vec![
                "focus".into(),
                "--window-id".into(),
                w.to_string(),
            ]));
        }
    }

    fn on_configure_request(&self, e: &ConfigureRequestEvent) -> XResult<()> {
        let w = e.window;
        let mut st = self.st.borrow_mut();
        let Some(win) = st.wins.get_mut(&w) else {
            // Not managed (yet): the client decides.
            let aux = ConfigureWindowAux::from_configure_request(e);
            self.conn.configure_window(w, &aux)?;
            return Ok(());
        };
        if win.placed && !win.float_hint {
            // A tile: say where it is and leave it there (ICCCM 4.1.5).
            let (x, y, iw, ih) = geometry(&win.frame, (1, 1));
            let ev = ConfigureNotifyEvent {
                response_type: x11rb::protocol::xproto::CONFIGURE_NOTIFY_EVENT,
                sequence: 0,
                event: w,
                window: w,
                above_sibling: NONE,
                x: x as i16,
                y: y as i16,
                width: iw as u16,
                height: ih as u16,
                border_width: BORDER as u16,
                override_redirect: false,
            };
            self.conn
                .send_event(false, w, EventMask::STRUCTURE_NOTIFY, ev)?;
            return Ok(());
        }
        // A float (or a window the core has not placed): it may move and
        // size itself, with our border.
        let inner = |outer: f64| (outer as i64 - 2 * i64::from(BORDER)).max(1) as u16;
        let has = |f: ConfigWindow| e.value_mask.contains(f);
        let pick = |on: bool, new: i32, old: f64| if on { new } else { old as i32 };
        let x = pick(has(ConfigWindow::X), e.x.into(), win.frame.x);
        let y = pick(has(ConfigWindow::Y), e.y.into(), win.frame.y);
        let iw = if has(ConfigWindow::WIDTH) {
            e.width
        } else {
            inner(win.frame.w)
        };
        let ih = if has(ConfigWindow::HEIGHT) {
            e.height
        } else {
            inner(win.frame.h)
        };
        let frame = rect(x as i16, y as i16, iw, ih, BORDER);
        let moved = frame != win.frame;
        win.frame = frame;
        self.conn.configure_window(
            w,
            &ConfigureWindowAux::new()
                .x(x)
                .y(y)
                .width(u32::from(iw))
                .height(u32::from(ih))
                .border_width(BORDER),
        )?;
        if moved {
            st.out.push(PlatformEvent::WindowResized(
                WindowHandle(u64::from(w)),
                frame,
            ));
        }
        Ok(())
    }
}

/// How far short of a monitor's edges a frame may fall and still count
/// as filling it (the core's fullscreen keeps the outer gaps).
const FULLSCREEN_SLACK: f64 = 64.0;

/// The X focus is where the server puts it when the window holding it
/// goes (the root, PointerRoot or None), not on a window.
fn fell_to_root(focus: Window, root: Window) -> bool {
    /// `GetInputFocus`'s PointerRoot.
    const POINTER_ROOT: Window = 1;
    focus == root || focus == NONE || focus == POINTER_ROOT
}

/// ICCCM: a window without the input hint takes the keyboard; with it,
/// as it says.
fn accepts_input(hint: Option<bool>) -> bool {
    hint.unwrap_or(true)
}

/// The monitor `frame` (all but) fills, if any.
fn fills_a_monitor(frame: &Rect, mons: &[Rect]) -> Option<Rect> {
    let c = frame.center();
    mons.iter().copied().find(|m| {
        m.contains(c) && frame.w >= m.w - FULLSCREEN_SLACK && frame.h >= m.h - FULLSCREEN_SLACK
    })
}

fn whole_monitor(m: &Rect) -> ConfigureWindowAux {
    ConfigureWindowAux::new()
        .x(m.x.round() as i32)
        .y(m.y.round() as i32)
        .width(m.w.round().max(1.0) as u32)
        .height(m.h.round().max(1.0) as u32)
        .border_width(0)
}

fn other(e: impl std::fmt::Display) -> PlatformError {
    PlatformError::Other(e.to_string())
}

pub(crate) fn app_info(win: &Win) -> AppInfo {
    AppInfo {
        pid: win.pid,
        bundle_id: (!win.class.is_empty()).then(|| win.class.clone()),
        name: win.class.clone(),
        exe: std::fs::read_link(format!("/proc/{}/exe", win.pid)).ok(),
    }
}

/// A managed window as the core wants it. The role strings are the macOS
/// ones on purpose: they are how the core says "an ordinary window".
pub(crate) fn window_info(w: Window, win: &Win) -> WindowInfo {
    WindowInfo {
        handle: WindowHandle(u64::from(w)),
        pid: win.pid,
        title: win.title.clone(),
        role: "AXWindow".into(),
        subrole: "AXStandardWindow".into(),
        frame: win.frame,
        minimized: false,
        fullscreen: false,
        shape: shape(win),
    }
}

/// A window whose type or size hints make it a dialog says so in the
/// core's terms: fixed-size, with no zoom button.
pub(crate) fn shape(win: &Win) -> Shape {
    if win.float_hint {
        Shape {
            resizable: false,
            modal: false,
            zoomable: Some(false),
        }
    } else {
        Shape::document()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn geometry_takes_the_border_off_and_keeps_the_minimum() {
        let r = Rect::new(10.4, 20.6, 804.0, 604.0);
        assert_eq!(geometry(&r, (1, 1)), (10, 21, 800, 600));
        // A minimum larger than the tile wins; a degenerate rect is 1x1.
        assert_eq!(geometry(&r, (900, 100)), (10, 21, 900, 600));
        assert_eq!(geometry(&Rect::new(0.0, 0.0, 1.0, 1.0), (1, 1)).2, 1);
    }

    #[test]
    fn the_minimum_the_core_plans_with_includes_the_border() {
        assert_eq!(outer_min((1, 1)), None);
        assert_eq!(outer_min((0, 0)), None);
        let s = outer_min((700, 1)).unwrap();
        assert_eq!((s.w, s.h), (f64::from(700 + 2 * BORDER), 0.0));
        // What `set_frame` gives a tile planned at that minimum is the
        // minimum itself: the read-back matches and nothing is learned.
        let r = Rect::new(0.0, 0.0, s.w, 600.0);
        assert_eq!(geometry(&r, (700, 1)).2, 700);
    }

    #[test]
    fn a_frame_fills_a_monitor_up_to_the_gaps() {
        let mons = [
            Rect::new(0.0, 0.0, 2560.0, 1440.0),
            Rect::new(2560.0, 0.0, 2560.0, 1440.0),
        ];
        // The core's fullscreen: the monitor minus an 8 px outer gap.
        let fs = Rect::new(2568.0, 8.0, 2544.0, 1424.0);
        assert_eq!(fills_a_monitor(&fs, &mons), Some(mons[1]));
        // Half a monitor is a tile, not fullscreen.
        let tile = Rect::new(8.0, 8.0, 1268.0, 1424.0);
        assert_eq!(fills_a_monitor(&tile, &mons), None);
    }

    #[test]
    fn the_input_hint_is_honoured() {
        assert!(accepts_input(None), "no hint: takes the keyboard");
        assert!(accepts_input(Some(true)));
        assert!(!accepts_input(Some(false)), "input = False: never focused");
    }

    #[test]
    fn a_focus_the_server_reverted_is_not_on_a_window() {
        let root = 0x21f;
        assert!(fell_to_root(root, root), "RevertToParent of a top-level");
        assert!(fell_to_root(1, root), "RevertToPointerRoot");
        assert!(fell_to_root(NONE, root), "RevertToNone");
        assert!(!fell_to_root(0x60_0003, root), "a client's window");
    }

    #[test]
    fn rect_adds_the_border_back() {
        assert_eq!(
            rect(10, 21, 800, 600, BORDER),
            Rect::new(10.0, 21.0, 804.0, 604.0)
        );
    }
}
