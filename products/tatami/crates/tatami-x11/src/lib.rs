//! tatami-x11: the X11 implementation of `tatami_core::Platform`, on
//! x11rb's pure-Rust connection (no Xlib, no `unsafe`). A non-reparenting
//! window manager in dwm's manner: it holds the root window's
//! substructure redirect, and every window it manages is the client's own
//! top-level. Everything runs on the main loop's thread.

#![cfg(target_os = "linux")]
#![forbid(unsafe_code)]

mod cursor;
mod font;
mod held;
mod keys;
mod launch;
pub mod mainloop;
mod monitors;
mod overlay;
mod watchdog;
mod wm;

use std::collections::BTreeMap;
use std::os::fd::AsFd;
use std::rc::Rc;

use tatami_core::{
    AppInfo, EventSink, KeyScope, KeySink, LiveWindow, MenuItem, MonitorInfo, OverlayContent,
    Platform, PlatformError, Shape, WindowInfo,
};
use tatami_keymap::KeyName;
use tatami_protocol::{Point, Rect, WindowHandle};
use x11rb::NONE;
use x11rb::protocol::xproto::{ConnectionExt as _, Window};

use crate::mainloop::MainLoop;
use crate::wm::{Shared, app_info, shape, window_info};

pub struct X11Platform {
    sh: Rc<Shared>,
}

fn xid(w: WindowHandle) -> Window {
    w.0 as Window
}

impl X11Platform {
    /// Connect to `$DISPLAY`, become its window manager and hook the
    /// connection into `main_loop`. The windows already on the display
    /// are adopted before this returns.
    /// `commands` is the file where the command line of every app is
    /// kept, so a restore can start again what the session lost.
    pub fn new(main_loop: &MainLoop, commands: std::path::PathBuf) -> Result<Self, String> {
        let sh = Rc::new(Shared::connect(commands)?);
        let fd = sh
            .conn
            .stream()
            .as_fd()
            .try_clone_to_owned()
            .map_err(|e| format!("X11: {e}"))?;
        let weak = Rc::downgrade(&sh);
        main_loop.set_source(
            fd,
            Box::new(move || {
                if let Some(sh) = weak.upgrade() {
                    sh.pump();
                }
            }),
        );
        let ml = main_loop.clone();
        *sh.wake_at.borrow_mut() = Some(Box::new(move |at| ml.set_source_due(at)));
        watchdog::start(sh.conn.clone(), main_loop.heartbeat(), sh.rescued.clone());
        Ok(Self { sh })
    }

    pub fn set_event_sink(&mut self, sink: EventSink) {
        self.sh.set_sink(sink);
    }

    /// Events flow from the moment the connection is in the main loop;
    /// here for parity with the macOS platform.
    pub fn start_observing(&mut self) {}

    /// Where keys go. Which keys arrive is the reactor's call
    /// (`set_key_scope`); nothing needs installing, X has no tap.
    pub fn install_key_tap(&mut self, sink: KeySink) -> Result<(), PlatformError> {
        *self.sh.key_sink.borrow_mut() = Some(sink);
        Ok(())
    }
}

impl Platform for X11Platform {
    fn screens(&self) -> Vec<MonitorInfo> {
        self.sh.screens()
    }

    fn running_apps(&self) -> Vec<AppInfo> {
        let st = self.sh.st.borrow();
        let mut apps: BTreeMap<i32, AppInfo> = BTreeMap::new();
        for w in &st.order {
            let win = &st.wins[w];
            apps.entry(win.pid).or_insert_with(|| app_info(win));
        }
        apps.into_values().collect()
    }

    /// An app here is the windows of one pid, and the X server reports
    /// every window that goes: it is alive while it has one.
    fn app_alive(&self, pid: i32) -> bool {
        self.sh.st.borrow().wins.values().any(|w| w.pid == pid)
    }

    /// Nothing to cross-check: this is the window server's own client.
    /// Every window that goes is a `DestroyNotify`, and no app moves or
    /// hides a window without asking us. Empty means "cannot say", and
    /// the reactor's sweeps for ghosts stay out of it.
    fn live_windows(&self) -> Vec<LiveWindow> {
        Vec::new()
    }

    /// X has no fullscreen Space; an app's fullscreen is a frame here.
    fn window_fullscreen(&self, w: WindowHandle) -> Option<bool> {
        self.sh
            .st
            .borrow()
            .wins
            .contains_key(&xid(w))
            .then_some(false)
    }

    fn window_shape(&self, w: WindowHandle) -> Option<Shape> {
        self.sh.st.borrow().wins.get(&xid(w)).map(shape)
    }

    fn app_windows(&mut self, pid: i32) -> Vec<WindowInfo> {
        let st = self.sh.st.borrow();
        st.order
            .iter()
            .filter(|w| st.wins[w].pid == pid)
            .map(|&w| window_info(w, &st.wins[&w]))
            .collect()
    }

    fn window_frame(&self, w: WindowHandle) -> Option<Rect> {
        self.sh.st.borrow().wins.get(&xid(w)).map(|win| win.frame)
    }

    /// `WM_NORMAL_HINTS`' minimum, which `set_frame` holds the window to:
    /// the layout plans with it from the start instead of learning it
    /// from a clamped write and forgetting it every half minute.
    fn min_size(&self, w: WindowHandle) -> Option<tatami_protocol::Size> {
        let st = self.sh.st.borrow();
        st.wins.get(&xid(w)).and_then(|win| wm::outer_min(win.min))
    }

    fn set_window_frame(
        &self,
        w: WindowHandle,
        r: Rect,
        _order: tatami_core::SetOrder,
    ) -> Result<(), PlatformError> {
        self.sh.set_frame(xid(w), r)
    }

    fn raise(&self, w: WindowHandle) -> Result<(), PlatformError> {
        self.sh.raise(xid(w))
    }

    fn raise_echoes(&self) -> bool {
        false
    }

    /// Stacking and focus are separate things in X.
    fn lift(&self, w: WindowHandle) -> Result<(), PlatformError> {
        self.sh.lift(xid(w))
    }

    fn set_minimized(&self, _w: WindowHandle, _on: bool) -> Result<(), PlatformError> {
        Ok(())
    }

    /// A fullscreen window is stacked over its workspace here: a new
    /// window focused under it would take the keyboard unseen.
    fn fullscreen_gives_way(&self) -> bool {
        true
    }

    /// Nobody gives the keyboard to another window when the focused one
    /// goes: that is the window manager's job here.
    fn hands_focus_on(&self) -> bool {
        false
    }

    fn set_fullscreen(&self, _w: WindowHandle, _on: bool) -> Result<(), PlatformError> {
        Ok(())
    }

    fn close(&self, w: WindowHandle) -> Result<(), PlatformError> {
        self.sh.close(xid(w))
    }

    fn focused_window(&self) -> Option<WindowHandle> {
        self.sh
            .st
            .borrow()
            .focused
            .map(|w| WindowHandle(u64::from(w)))
    }

    fn app_focused_window(&self, pid: i32) -> Option<WindowHandle> {
        let st = self.sh.st.borrow();
        st.focused
            .filter(|w| st.wins.get(w).is_some_and(|win| win.pid == pid))
            .map(|w| WindowHandle(u64::from(w)))
    }

    fn observe_app(&mut self, _pid: i32) -> Result<(), PlatformError> {
        Ok(())
    }

    fn unobserve_app(&mut self, _pid: i32) {}

    /// The "bundle id" is a window class: run what last session's
    /// processes of that class were started with.
    fn launch(&self, bundle_id: &str) -> Result<(), PlatformError> {
        self.sh
            .commands
            .borrow_mut()
            .launch(bundle_id)
            .map_err(PlatformError::Other)
    }

    fn show_overlay(&mut self, content: Option<&OverlayContent>, monitor: &MonitorInfo) {
        self.sh
            .overlay
            .borrow_mut()
            .show(&self.sh, content, monitor);
    }

    fn mark_frame(&mut self, frame: Option<Rect>) {
        if let Err(e) = self.sh.overlay.borrow_mut().mark(&self.sh, frame) {
            tracing::debug!("outline: {e}");
        }
    }

    /// No bar: the text goes to the root window's name, where anything
    /// that wants it (`xprop -root WM_NAME`, a bar) can read it, and to
    /// a pill that is up only while it has something to say.
    fn set_status(&mut self, text: &str) {
        self.sh.set_status(text);
    }

    fn set_menu(&mut self, _items: &[MenuItem]) {}

    /// The window table is the server's own list (a window goes with its
    /// `DestroyNotify` or `UnmapNotify`), so `forget_window` has nothing
    /// to do here; the sheet's pixels and text caches age out.
    fn sweep_idle(&mut self, now: std::time::Instant, _managed: &[WindowHandle]) {
        self.sh.overlay.borrow_mut().sweep(now);
    }

    fn mouse_location(&self) -> Option<Point> {
        let p = self
            .sh
            .conn
            .query_pointer(self.sh.root)
            .ok()?
            .reply()
            .ok()?;
        Some(Point {
            x: f64::from(p.root_x),
            y: f64::from(p.root_y),
        })
    }

    /// Only tatami's own leader-drag moves a tile without the core asking
    /// (a tile's configure request is answered with where it already is),
    /// so "the user's hand" is that drag being under way. Its moves reach
    /// the reactor from inside `pump`, before the release ends it.
    fn mouse_down(&self) -> bool {
        self.sh.st.borrow().drag.is_some()
    }

    fn warp_mouse(&self, p: Point) {
        let _ = self.sh.conn.warp_pointer(
            NONE,
            self.sh.root,
            0,
            0,
            0,
            0,
            p.x.round() as i16,
            p.y.round() as i16,
        );
    }

    fn set_key_scope(&mut self, scope: &KeyScope, leader: tatami_keymap::Mods) {
        self.sh.keys.borrow_mut().leader = leader;
        if let Err(e) = self.sh.set_key_scope(scope) {
            tracing::warn!("keys: {e}");
        }
    }

    fn keyname(&self, keycode: u16) -> Option<KeyName> {
        tatami_keymap::keycode::evdev::keyname_from_keycode(keycode)
    }
}
