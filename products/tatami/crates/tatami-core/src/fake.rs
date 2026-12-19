//! In-memory `Platform` for reactor tests. Apps can be told to misbehave
//! the way real ones do (ignore frames, enforce a minimum size, snap to a
//! character grid); every call is logged and the events a real system would
//! send back are queued for `take_events`.
//!
//! Interior mutability because several `Platform` methods take `&self`.

use std::cell::RefCell;

use tatami_protocol::{Rect, Size, WindowHandle};

use crate::platform::{
    AppInfo, LiveWindow, MenuItem, MonitorInfo, OverlayContent, Platform, PlatformError,
    PlatformEvent, SetOrder, Shape, WindowInfo,
};

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Behaviour {
    /// Every frame request is silently ignored.
    pub ignore_frames: bool,
    /// Sizes below this are bumped up to it.
    pub min_size: Option<Size>,
    /// `min_size` is declared up front (`Platform::min_size`), as X11's
    /// size hints are, instead of only being enforced.
    pub declares_min: bool,
    /// Sizes are floored to multiples of this (terminal cells).
    pub grid: Option<f64>,
    /// Sizes above this are cut to it, as macOS cuts a window to its
    /// screen.
    pub max_size: Option<Size>,
    /// This many frame writes fail with an AX error first, as an app still
    /// launching answers.
    pub error_writes: u8,
    /// This many frame reads answer nothing first.
    pub unreadable_frames: u8,
    /// This many frame writes and raises answer `NoWindow` first, as a
    /// live window's element does around a screen lock.
    pub invalid: u8,
    /// This many frame writes answer success and change nothing, as an
    /// app busy with something else does now and then.
    pub drop_writes: u8,
    /// A slow app: a write's position applies at once and its size this
    /// long after the write (on the fake's clock, `set_now`), as Teams,
    /// Zoom or a busy Outlook resize a window.
    pub size_after: Option<std::time::Duration>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum FakeCall {
    SetFrame {
        window: WindowHandle,
        rect: Rect,
        order: SetOrder,
    },
    Raise(WindowHandle),
    SetMinimized(WindowHandle, bool),
    SetFullscreen(WindowHandle, bool),
    Close(WindowHandle),
    Observe(i32),
    Unobserve(i32),
    Launch(String),
    /// Number of rows in the menu that was set.
    Menu(usize),
    /// Title of the overlay shown, `None` when hidden.
    Overlay(Option<String>),
    /// Uuid of the monitor a sheet was shown on.
    OverlayOn(String),
    /// Uuid of the monitor outlined, `None` when the outline came down.
    Mark(Option<Rect>),
    Status(String),
}

#[derive(Debug, Clone)]
struct FakeWindow {
    info: WindowInfo,
    behaviour: Behaviour,
    /// Its app hid it, or put it away without closing it.
    hidden: bool,
    /// The window server keeps it above the normal layer (a
    /// notification, a palette, a window kept on top).
    above: bool,
    /// A size still to apply, and when (`Behaviour::size_after`).
    pending_size: Option<(Size, std::time::Instant)>,
}

#[derive(Debug, Default)]
struct State {
    /// `Platform::fullscreen_gives_way`.
    gives_way: bool,
    /// `Platform::hands_focus_on` is false (X11's answer).
    no_successor: bool,
    screens: Vec<MonitorInfo>,
    apps: Vec<AppInfo>,
    windows: Vec<FakeWindow>,
    /// What `mouse_location` answers; `None` until `set_mouse`.
    mouse: Option<tatami_protocol::Point>,
    /// A mouse button is held (`mouse_down`).
    mouse_down: bool,
    /// The fake's clock, for `Behaviour::size_after`.
    now: Option<std::time::Instant>,
    key_scope: Option<crate::KeyScope>,
    observed: Vec<i32>,
    focused: Option<WindowHandle>,
    /// What an app says its focused window is, where it differs from
    /// `focused` (a fullscreen Space still sliding in).
    app_focused: Vec<(i32, WindowHandle)>,
    calls: Vec<FakeCall>,
    events: Vec<PlatformEvent>,
    next_pid: i32,
    next_handle: u64,
    /// How many times an app was asked for its windows.
    window_scans: usize,
    /// What `screen_locked` answers.
    locked: Option<bool>,
    /// Windows the core told us it forgot (`forget_window`), in order.
    forgotten: Vec<WindowHandle>,
    /// Each `sweep_idle`: when, and the windows the core still manages.
    sweeps: Vec<(std::time::Instant, Vec<WindowHandle>)>,
}

impl State {
    fn window(&mut self, w: WindowHandle) -> Result<&mut FakeWindow, PlatformError> {
        self.windows
            .iter_mut()
            .find(|x| x.info.handle == w)
            .ok_or(PlatformError::NoWindow)
    }

    /// Store a new frame and queue the move/resize events macOS would send.
    fn apply_frame(&mut self, w: WindowHandle, r: Rect) {
        let Ok(win) = self.window(w) else { return };
        let old = win.info.frame;
        win.info.frame = r;
        if (old.x, old.y) != (r.x, r.y) {
            self.events.push(PlatformEvent::WindowMoved(w, r));
        }
        if (old.w, old.h) != (r.w, r.h) {
            self.events.push(PlatformEvent::WindowResized(w, r));
        }
    }
}

/// What a window with `b` ends up with when asked for `req`.
fn accept(b: &Behaviour, cur: Rect, req: Rect) -> Rect {
    if b.ignore_frames {
        return cur;
    }
    let mut r = req;
    if let Some(g) = b.grid.filter(|g| *g > 0.0) {
        r.w = (r.w / g).floor() * g;
        r.h = (r.h / g).floor() * g;
    }
    if let Some(m) = b.min_size {
        r.w = r.w.max(m.w);
        r.h = r.h.max(m.h);
    }
    if let Some(m) = b.max_size {
        r.w = r.w.min(m.w);
        r.h = r.h.min(m.h);
    }
    r
}

#[derive(Debug, Default)]
pub struct FakePlatform {
    st: RefCell<State>,
}

impl FakePlatform {
    pub fn new(screens: Vec<MonitorInfo>) -> Self {
        let st = State {
            screens,
            next_pid: 100,
            next_handle: 1,
            ..State::default()
        };
        Self {
            st: RefCell::new(st),
        }
    }

    /// `Platform::fullscreen_gives_way` (X11's answer when on).
    pub fn set_fullscreen_gives_way(&self, on: bool) {
        self.st.borrow_mut().gives_way = on;
    }

    /// `Platform::hands_focus_on` (X11's answer when off).
    pub fn set_hands_focus_on(&self, on: bool) {
        self.st.borrow_mut().no_successor = !on;
    }

    /// What `Platform::screen_locked` answers (`None`: it cannot say).
    pub fn set_screen_locked(&self, locked: Option<bool>) {
        self.st.borrow_mut().locked = locked;
    }

    /// Queue a session event, as the observers would.
    pub fn session(&self, ev: crate::platform::SessionEvent) {
        self.st.borrow_mut().events.push(PlatformEvent::Session(ev));
    }

    pub fn set_mouse(&self, p: tatami_protocol::Point) {
        self.st.borrow_mut().mouse = Some(p);
    }

    pub fn set_screens(&self, screens: Vec<MonitorInfo>) {
        let mut st = self.st.borrow_mut();
        st.screens = screens;
        st.events.push(PlatformEvent::ScreensChanged);
    }

    pub fn add_app(&self, bundle_id: &str, name: &str) -> i32 {
        let mut st = self.st.borrow_mut();
        st.next_pid = st.next_pid.max(100) + 1;
        let pid = st.next_pid;
        let app = AppInfo {
            pid,
            bundle_id: Some(bundle_id.to_string()),
            name: name.to_string(),
            exe: None,
        };
        st.apps.push(app.clone());
        st.events.push(PlatformEvent::AppLaunched(app));
        pid
    }

    /// A standard window. `WindowCreated` is queued only once the app is
    /// observed, as with real AX notifications.
    pub fn add_window(&self, pid: i32, title: &str, frame: Rect) -> WindowHandle {
        self.add_window_with(pid, title, frame, Shape::document())
    }

    /// A window with the shape it reports: a dialog, or an app still
    /// launching that says its size is not settable.
    pub fn add_window_with(
        &self,
        pid: i32,
        title: &str,
        frame: Rect,
        shape: Shape,
    ) -> WindowHandle {
        let mut st = self.st.borrow_mut();
        st.next_handle = st.next_handle.max(1) + 1;
        let handle = WindowHandle(st.next_handle);
        let info = WindowInfo {
            handle,
            pid,
            title: title.to_string(),
            role: "AXWindow".into(),
            subrole: "AXStandardWindow".into(),
            frame,
            minimized: false,
            fullscreen: false,
            shape,
        };
        if st.observed.contains(&pid) {
            st.events.push(PlatformEvent::WindowCreated(info.clone()));
        }
        st.windows.push(FakeWindow {
            info,
            behaviour: Behaviour::default(),
            hidden: false,
            above: false,
            pending_size: None,
        });
        handle
    }

    /// The process dies without a terminate notification (a re-exec, a
    /// quit the workspace never reported): its windows go with it and
    /// every call about them fails.
    pub fn kill_app(&self, pid: i32) {
        let mut st = self.st.borrow_mut();
        st.apps.retain(|a| a.pid != pid);
        st.windows.retain(|w| w.info.pid != pid);
        st.observed.retain(|&p| p != pid);
    }

    /// The window is gone and nobody said so: every call about it fails.
    pub fn vanish_window(&self, w: WindowHandle) {
        self.st.borrow_mut().windows.retain(|x| x.info.handle != w);
    }

    /// The window closes on its own (user or app).
    pub fn remove_window(&self, w: WindowHandle) {
        let mut st = self.st.borrow_mut();
        let before = st.windows.len();
        st.windows.retain(|x| x.info.handle != w);
        if st.windows.len() != before {
            st.events.push(PlatformEvent::WindowDestroyed(w));
        }
    }

    pub fn set_behaviour(&self, w: WindowHandle, b: Behaviour) {
        if let Ok(win) = self.st.borrow_mut().window(w) {
            win.behaviour = b;
        }
    }

    /// The user drags or resizes a window.
    /// Mark a window fixed-size (its app refuses `AXSize` writes). Set it
    /// before the reactor adopts the window.
    /// The app changes its mind about a window's shape (it finished
    /// launching).
    pub fn set_shape(&self, w: WindowHandle, shape: Shape) {
        if let Ok(win) = self.st.borrow_mut().window(w) {
            win.info.shape = shape;
        }
    }

    /// The app hides the window (Cmd-H, a close button that only puts
    /// it away) or shows it again. No AX event says so.
    pub fn set_hidden(&self, w: WindowHandle, on: bool) {
        if let Ok(win) = self.st.borrow_mut().window(w) {
            win.hidden = on;
        }
    }

    /// The window is somewhere else and its app never says so: no event,
    /// and (`lie`) the app goes on answering with the frame it had.
    pub fn move_silently(&self, w: WindowHandle, r: Rect) {
        if let Ok(win) = self.st.borrow_mut().window(w) {
            win.info.frame = r;
        }
    }

    /// The user drags or resizes a window: the button is held during the
    /// change, and stays held until `set_mouse_down(false)` or an app's own
    /// change (`app_set_frame`).
    pub fn user_set_frame(&self, w: WindowHandle, r: Rect) {
        let mut st = self.st.borrow_mut();
        st.mouse_down = true;
        st.apply_frame(w, r);
    }

    /// The app moves or resizes its own window, no button held.
    pub fn app_set_frame(&self, w: WindowHandle, r: Rect) {
        let mut st = self.st.borrow_mut();
        st.mouse_down = false;
        st.apply_frame(w, r);
    }

    pub fn set_mouse_down(&self, on: bool) {
        self.st.borrow_mut().mouse_down = on;
    }

    /// Advance the fake's clock to `now`: a slow app's sizes that are due
    /// land, with their events.
    pub fn set_now(&self, now: std::time::Instant) {
        let mut st = self.st.borrow_mut();
        st.now = Some(now);
        let due: Vec<(WindowHandle, Size)> = st
            .windows
            .iter_mut()
            .filter_map(|w| match w.pending_size {
                Some((s, at)) if at <= now => {
                    w.pending_size = None;
                    Some((w.info.handle, s))
                }
                _ => None,
            })
            .collect();
        for (h, s) in due {
            let Ok(win) = st.window(h) else { continue };
            let f = win.info.frame;
            st.apply_frame(h, Rect::new(f.x, f.y, s.w, s.h));
        }
    }

    /// The window enters (or leaves) macOS native fullscreen, landing on
    /// `frame`; the move/resize events follow as they would from AX.
    pub fn set_native_fullscreen(&self, w: WindowHandle, on: bool, frame: Rect) {
        let mut st = self.st.borrow_mut();
        if let Ok(win) = st.window(w) {
            win.info.fullscreen = on;
        }
        st.apply_frame(w, frame);
    }

    /// The user brings an app forward to its window `w` on a native
    /// fullscreen Space (Cmd-Tab, the Dock): the app says `w` is its
    /// focused window, but while the Space slides in the window server's
    /// front window is still the old one.
    pub fn activate_mid_space_switch(&self, w: WindowHandle) {
        let mut st = self.st.borrow_mut();
        let Ok(win) = st.window(w) else { return };
        let pid = win.info.pid;
        st.app_focused.retain(|&(p, _)| p != pid);
        st.app_focused.push((pid, w));
        st.events.push(PlatformEvent::AppActivated(pid));
    }

    /// How many times an app was asked for its windows (`app_windows`).
    pub fn window_scans(&self) -> usize {
        self.st.borrow().window_scans
    }

    /// A window that is not a document (a floating panel, a popover):
    /// on screen, listed by its app, not one to tile.
    pub fn add_panel(&self, pid: i32, frame: Rect) -> WindowHandle {
        let h = self.add_window(pid, "panel", frame);
        let mut st = self.st.borrow_mut();
        if let Ok(w) = st.window(h) {
            w.info.subrole = "AXFloatingWindow".into();
        }
        for e in &mut st.events {
            if let PlatformEvent::WindowCreated(i) = e
                && i.handle == h
            {
                i.subrole = "AXFloatingWindow".into();
            }
        }
        h
    }

    /// A notification of the app's own: a standard window to
    /// Accessibility, small, kept above the normal layer by the window
    /// server (Teams' and Chrome's own toasts).
    pub fn add_toast(&self, pid: i32, frame: Rect) -> WindowHandle {
        let mut st = self.st.borrow_mut();
        st.next_handle = st.next_handle.max(1) + 1;
        let handle = WindowHandle(st.next_handle);
        let info = WindowInfo {
            handle,
            pid,
            title: "New message".into(),
            role: "AXWindow".into(),
            subrole: "AXStandardWindow".into(),
            frame,
            minimized: false,
            fullscreen: false,
            shape: Shape::document(),
        };
        if st.observed.contains(&pid) {
            st.events.push(PlatformEvent::WindowCreated(info.clone()));
        }
        st.windows.push(FakeWindow {
            info,
            behaviour: Behaviour::default(),
            hidden: false,
            above: true,
            pending_size: None,
        });
        handle
    }

    /// The frame the app accepted.
    pub fn frame(&self, w: WindowHandle) -> Option<Rect> {
        self.st
            .borrow()
            .windows
            .iter()
            .find(|x| x.info.handle == w)
            .map(|x| x.info.frame)
    }

    /// The keys the reactor last asked for.
    pub fn key_scope(&self) -> Option<crate::KeyScope> {
        self.st.borrow().key_scope.clone()
    }

    pub fn calls(&self) -> Vec<FakeCall> {
        self.st.borrow().calls.clone()
    }

    pub fn take_calls(&self) -> Vec<FakeCall> {
        std::mem::take(&mut self.st.borrow_mut().calls)
    }

    pub fn take_events(&self) -> Vec<PlatformEvent> {
        std::mem::take(&mut self.st.borrow_mut().events)
    }

    /// The windows `forget_window` was called for, oldest first.
    pub fn forgotten(&self) -> Vec<WindowHandle> {
        self.st.borrow().forgotten.clone()
    }

    /// The `sweep_idle` calls so far.
    pub fn sweeps(&self) -> Vec<(std::time::Instant, Vec<WindowHandle>)> {
        self.st.borrow().sweeps.clone()
    }
}

impl Platform for FakePlatform {
    fn fullscreen_gives_way(&self) -> bool {
        self.st.borrow().gives_way
    }

    fn hands_focus_on(&self) -> bool {
        !self.st.borrow().no_successor
    }

    fn screens(&self) -> Vec<MonitorInfo> {
        self.st.borrow().screens.clone()
    }

    fn running_apps(&self) -> Vec<AppInfo> {
        self.st.borrow().apps.clone()
    }

    fn app_alive(&self, pid: i32) -> bool {
        self.st.borrow().apps.iter().any(|a| a.pid == pid)
    }

    /// A native fullscreen window has its monitor's Space to itself:
    /// every other window touching that monitor, parked ones included,
    /// is off screen while it is shown.
    fn live_windows(&self) -> Vec<LiveWindow> {
        let st = self.st.borrow();
        let covered: Vec<Rect> = st
            .windows
            .iter()
            .filter(|w| w.info.fullscreen)
            .filter_map(|w| {
                let c = w.info.frame.center();
                st.screens.iter().find(|s| s.frame.contains(c))
            })
            .map(|s| s.frame)
            .collect();
        st.windows
            .iter()
            .map(|w| {
                let f = w.info.frame;
                let behind = !w.info.fullscreen
                    && covered.iter().any(|m| {
                        f.x < m.right() && m.x < f.right() && f.y < m.bottom() && m.y < f.bottom()
                    });
                LiveWindow {
                    handle: w.info.handle,
                    pid: w.info.pid,
                    frame: Some(f),
                    on_screen: !w.hidden && !w.info.minimized && !behind,
                    normal: !w.above,
                }
            })
            .collect()
    }

    fn window_fullscreen(&self, w: WindowHandle) -> Option<bool> {
        self.st
            .borrow_mut()
            .window(w)
            .ok()
            .map(|x| x.info.fullscreen)
    }

    fn window_shape(&self, w: WindowHandle) -> Option<Shape> {
        self.st.borrow_mut().window(w).ok().map(|x| x.info.shape)
    }

    /// Like `AXWindows`, only the windows on the Space being shown: a
    /// native fullscreen window, on a Space of its own, is not listed.
    fn app_windows(&mut self, pid: i32) -> Vec<WindowInfo> {
        let st = self.st.get_mut();
        st.window_scans += 1;
        st.windows
            .iter()
            .filter(|w| w.info.pid == pid && !w.info.fullscreen)
            .map(|w| w.info.clone())
            .collect()
    }

    fn window_frame(&self, w: WindowHandle) -> Option<Rect> {
        let mut st = self.st.borrow_mut();
        if let Ok(win) = st.window(w)
            && win.behaviour.unreadable_frames > 0
        {
            win.behaviour.unreadable_frames -= 1;
            return None;
        }
        drop(st);
        self.frame(w)
    }

    fn set_window_frame(
        &self,
        w: WindowHandle,
        r: Rect,
        order: SetOrder,
    ) -> Result<(), PlatformError> {
        let mut st = self.st.borrow_mut();
        st.calls.push(FakeCall::SetFrame {
            window: w,
            rect: r,
            order,
        });
        let win = st.window(w)?;
        if win.behaviour.invalid > 0 {
            win.behaviour.invalid -= 1;
            return Err(PlatformError::NoWindow);
        }
        // A window in native fullscreen refuses every frame write.
        if win.behaviour.error_writes > 0 || win.info.fullscreen {
            win.behaviour.error_writes = win.behaviour.error_writes.saturating_sub(1);
            return Err(PlatformError::Ax(-25204));
        }
        if win.behaviour.drop_writes > 0 {
            win.behaviour.drop_writes -= 1;
            return Ok(());
        }
        let (b, cur) = (win.behaviour, win.info.frame);
        let got = accept(&b, cur, r);
        if let (Some(d), Some(now)) = (b.size_after, st.now) {
            // The newest write's size is the one that lands.
            let win = st.window(w)?;
            win.pending_size =
                ((got.w, got.h) != (cur.w, cur.h)).then(|| (Size { w: got.w, h: got.h }, now + d));
            st.apply_frame(w, Rect::new(got.x, got.y, cur.w, cur.h));
            return Ok(());
        }
        st.apply_frame(w, got);
        Ok(())
    }

    fn raise(&self, w: WindowHandle) -> Result<(), PlatformError> {
        let mut st = self.st.borrow_mut();
        st.calls.push(FakeCall::Raise(w));
        let win = st.window(w)?;
        if win.behaviour.invalid > 0 {
            win.behaviour.invalid -= 1;
            return Err(PlatformError::NoWindow);
        }
        let pid = win.info.pid;
        st.app_focused.retain(|&(p, _)| p != pid);
        if st.focused != Some(w) {
            st.focused = Some(w);
            st.events.push(PlatformEvent::WindowFocused(w));
        }
        Ok(())
    }

    fn set_minimized(&self, w: WindowHandle, on: bool) -> Result<(), PlatformError> {
        let mut st = self.st.borrow_mut();
        st.calls.push(FakeCall::SetMinimized(w, on));
        let win = st.window(w)?;
        if win.info.minimized != on {
            win.info.minimized = on;
            st.events.push(PlatformEvent::WindowMinimized(w, on));
        }
        Ok(())
    }

    /// Leaving fullscreen the window lands back on the desktop, where
    /// it came from in a real app; here, a fixed frame inside it.
    fn set_fullscreen(&self, w: WindowHandle, on: bool) -> Result<(), PlatformError> {
        let mut st = self.st.borrow_mut();
        st.calls.push(FakeCall::SetFullscreen(w, on));
        let win = st.window(w)?;
        if win.behaviour.invalid > 0 {
            win.behaviour.invalid -= 1;
            return Err(PlatformError::NoWindow);
        }
        if win.info.fullscreen != on {
            win.info.fullscreen = on;
            let f = win.info.frame;
            if !on {
                st.apply_frame(w, Rect::new(f.x + 100.0, f.y + 100.0, 300.0, 300.0));
            }
        }
        Ok(())
    }

    fn close(&self, w: WindowHandle) -> Result<(), PlatformError> {
        self.st.borrow_mut().calls.push(FakeCall::Close(w));
        if self.frame(w).is_none() {
            return Err(PlatformError::NoWindow);
        }
        self.remove_window(w);
        let mut st = self.st.borrow_mut();
        if st.focused == Some(w) {
            st.focused = None;
        }
        Ok(())
    }

    fn focused_window(&self) -> Option<WindowHandle> {
        self.st.borrow().focused
    }

    fn app_focused_window(&self, pid: i32) -> Option<WindowHandle> {
        let st = self.st.borrow();
        st.app_focused
            .iter()
            .find(|&&(p, _)| p == pid)
            .map(|&(_, h)| h)
            .or_else(|| {
                st.focused.filter(|&h| {
                    st.windows
                        .iter()
                        .any(|x| x.info.handle == h && x.info.pid == pid)
                })
            })
    }

    fn observe_app(&mut self, pid: i32) -> Result<(), PlatformError> {
        let st = self.st.get_mut();
        st.calls.push(FakeCall::Observe(pid));
        if !st.apps.iter().any(|a| a.pid == pid) {
            return Err(PlatformError::NoApp(pid));
        }
        if !st.observed.contains(&pid) {
            st.observed.push(pid);
        }
        Ok(())
    }

    fn unobserve_app(&mut self, pid: i32) {
        let st = self.st.get_mut();
        st.calls.push(FakeCall::Unobserve(pid));
        st.observed.retain(|&p| p != pid);
    }

    fn launch(&self, bundle_id: &str) -> Result<(), PlatformError> {
        self.st
            .borrow_mut()
            .calls
            .push(FakeCall::Launch(bundle_id.to_string()));
        Ok(())
    }

    fn show_overlay(&mut self, content: Option<&OverlayContent>, monitor: &MonitorInfo) {
        let calls = &mut self.st.get_mut().calls;
        calls.push(FakeCall::Overlay(content.map(|c| c.title.clone())));
        if content.is_some() {
            calls.push(FakeCall::OverlayOn(monitor.uuid.clone()));
        }
    }

    fn mark_frame(&mut self, frame: Option<Rect>) {
        self.st.get_mut().calls.push(FakeCall::Mark(frame));
    }

    fn set_status(&mut self, text: &str) {
        self.st
            .get_mut()
            .calls
            .push(FakeCall::Status(text.to_string()));
    }

    fn set_menu(&mut self, items: &[MenuItem]) {
        self.st.get_mut().calls.push(FakeCall::Menu(items.len()));
    }

    fn mouse_location(&self) -> Option<tatami_protocol::Point> {
        self.st.borrow().mouse
    }

    fn mouse_down(&self) -> bool {
        self.st.borrow().mouse_down
    }

    fn min_size(&self, w: WindowHandle) -> Option<Size> {
        let st = self.st.borrow();
        let fw = st.windows.iter().find(|fw| fw.info.handle == w)?;
        fw.behaviour
            .declares_min
            .then_some(fw.behaviour.min_size)
            .flatten()
    }

    fn warp_mouse(&self, p: tatami_protocol::Point) {
        self.st.borrow_mut().mouse = Some(p);
    }

    fn screen_locked(&self) -> Option<bool> {
        self.st.borrow().locked
    }

    fn set_key_scope(&mut self, scope: &crate::KeyScope, _leader: tatami_keymap::Mods) {
        self.st.get_mut().key_scope = Some(scope.clone());
    }

    fn forget_window(&mut self, w: WindowHandle) {
        self.st.get_mut().forgotten.push(w);
    }

    fn sweep_idle(&mut self, now: std::time::Instant, managed: &[WindowHandle]) {
        self.st.get_mut().sweeps.push((now, managed.to_vec()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake() -> (FakePlatform, i32, WindowHandle) {
        let mut p = FakePlatform::new(Vec::new());
        let pid = p.add_app("com.example.term", "Term");
        p.observe_app(pid).unwrap();
        let w = p.add_window(pid, "shell", Rect::new(0.0, 0.0, 400.0, 300.0));
        (p, pid, w)
    }

    #[test]
    fn frames_follow_behaviour() {
        let (p, _, w) = fake();
        p.set_window_frame(w, Rect::new(10.0, 20.0, 500.0, 400.0), SetOrder::SizePos)
            .unwrap();
        assert_eq!(p.frame(w), Some(Rect::new(10.0, 20.0, 500.0, 400.0)));

        p.set_behaviour(
            w,
            Behaviour {
                grid: Some(8.0),
                min_size: Some(Size { w: 300.0, h: 0.0 }),
                ..Default::default()
            },
        );
        p.set_window_frame(w, Rect::new(0.0, 0.0, 205.0, 403.0), SetOrder::SizePos)
            .unwrap();
        assert_eq!(p.frame(w), Some(Rect::new(0.0, 0.0, 300.0, 400.0)));

        p.set_behaviour(
            w,
            Behaviour {
                ignore_frames: true,
                ..Default::default()
            },
        );
        p.set_window_frame(w, Rect::new(1.0, 1.0, 1.0, 1.0), SetOrder::PosSizePos)
            .unwrap();
        assert_eq!(p.frame(w), Some(Rect::new(0.0, 0.0, 300.0, 400.0)));
        assert_eq!(
            p.calls()
                .iter()
                .filter(|c| matches!(c, FakeCall::SetFrame { .. }))
                .count(),
            3
        );
    }

    #[test]
    fn events_mirror_what_macos_would_send() {
        let (mut p, pid, w) = fake();
        let ev = p.take_events();
        assert!(matches!(ev[0], PlatformEvent::AppLaunched(_)));
        assert!(matches!(&ev[1], PlatformEvent::WindowCreated(i) if i.handle == w));
        p.set_window_frame(w, Rect::new(5.0, 0.0, 400.0, 300.0), SetOrder::SizePos)
            .unwrap();
        assert_eq!(
            p.take_events(),
            vec![PlatformEvent::WindowMoved(
                w,
                Rect::new(5.0, 0.0, 400.0, 300.0)
            )]
        );
        p.raise(w).unwrap();
        assert_eq!(p.focused_window(), Some(w));
        p.close(w).unwrap();
        assert_eq!(
            p.take_events(),
            vec![
                PlatformEvent::WindowFocused(w),
                PlatformEvent::WindowDestroyed(w)
            ]
        );
        assert_eq!(p.close(w), Err(PlatformError::NoWindow));
        assert!(p.app_windows(pid).is_empty());
        assert_eq!(p.focused_window(), None);
        p.unobserve_app(pid);
        p.add_window(pid, "quiet", Rect::default());
        assert!(p.take_events().is_empty(), "unobserved apps emit nothing");
    }

    #[test]
    fn calls_are_logged_in_order() {
        let (mut p, pid, w) = fake();
        p.take_calls();
        p.set_minimized(w, true).unwrap();
        p.launch("com.example.mail").unwrap();
        p.set_status("1");
        assert_eq!(p.observe_app(9999), Err(PlatformError::NoApp(9999)));
        assert_eq!(
            p.take_calls(),
            vec![
                FakeCall::SetMinimized(w, true),
                FakeCall::Launch("com.example.mail".into()),
                FakeCall::Status("1".into()),
                FakeCall::Observe(9999),
            ]
        );
        assert!(p.app_windows(pid)[0].minimized);
    }
}
