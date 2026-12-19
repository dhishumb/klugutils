//! The contract between the pure core and the macOS layer. The platform
//! crate implements `Platform` and pushes `PlatformEvent`s; nothing above
//! this line knows what an AXUIElement is.
//!
//! Coordinates are Accessibility coordinates (global, top-left origin).

use std::path::PathBuf;

use tatami_protocol::{Rect, Size, WindowHandle};

#[derive(Debug, Clone, PartialEq)]
pub struct MonitorInfo {
    /// Stable across reboots (`CGDisplayCreateUUIDFromDisplayID`).
    pub uuid: String,
    pub name: String,
    /// Full frame.
    pub frame: Rect,
    /// Frame minus menu bar and dock.
    pub visible: Rect,
    pub is_main: bool,
    /// The laptop's own panel (macOS `CGDisplayIsBuiltin`; X11 an output
    /// called `eDP…`, `LVDS…` or `DSI…`): `[workspaces] one_window_each =
    /// "laptop"` is in force while it is the only monitor.
    pub builtin: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AppInfo {
    pub pid: i32,
    pub bundle_id: Option<String>,
    pub name: String,
    pub exe: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WindowInfo {
    pub handle: WindowHandle,
    pub pid: i32,
    pub title: String,
    /// `AXWindow`, `AXSheet`, ...
    pub role: String,
    /// `AXStandardWindow`, `AXDialog`, `AXFloatingWindow`, ...
    pub subrole: String,
    pub frame: Rect,
    pub minimized: bool,
    /// macOS native fullscreen (`AXFullScreen`).
    pub fullscreen: bool,
    pub shape: Shape,
}

/// A window the window server has, and whether it is on screen: ordered
/// in on a Space being shown. A parked window is on screen; one whose app
/// is hidden, one put away without being closed (Teams' close button),
/// and every window behind a fullscreen Space are not.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LiveWindow {
    pub handle: WindowHandle,
    /// The owner; -1 when the window server does not say.
    pub pid: i32,
    /// Where the window server has the window, in AX coordinates; `None`
    /// when it does not say. Not the app's word: an app can answer a
    /// frame write, and the read after it, for a window it never moved.
    pub frame: Option<Rect>,
    pub on_screen: bool,
    /// On the normal window layer: not a menu, panel or overlay.
    pub normal: bool,
}

/// What a window says about its own shape: the evidence that it is a
/// dialog (a reminder, a permissions prompt, a settings sheet that calls
/// itself a standard window) rather than a document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Shape {
    /// `AXSize` is settable.
    pub resizable: bool,
    /// `AXModal`.
    pub modal: bool,
    /// The zoom button as the title bar shows it: `Some(true)` present and
    /// enabled, `Some(false)` disabled, or absent while the close button
    /// answers; `None` when Accessibility did not answer at all, as an app
    /// still launching does not.
    pub zoomable: Option<bool>,
}

impl Shape {
    /// An ordinary document window.
    pub fn document() -> Self {
        Self {
            resizable: true,
            modal: false,
            zoomable: Some(true),
        }
    }

    /// Modal, or fixed-size with no working zoom button. Either is the
    /// window's own word, backed by an answering Accessibility tree; a
    /// silent one proves nothing and the window tiles.
    pub fn dialog_like(&self) -> bool {
        self.modal || (!self.resizable && self.zoomable == Some(false))
    }
}

/// Order of AX attribute writes. Some apps clamp a size set before the
/// position or the other way round; `PosSizePos` is the retry order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetOrder {
    SizePos,
    PosSizePos,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Mods {
    pub alt: bool,
    pub shift: bool,
    pub ctrl: bool,
    pub cmd: bool,
}

impl Mods {
    pub fn any(self) -> bool {
        self.alt || self.shift || self.ctrl || self.cmd
    }
}

/// What the event tap saw. `keycode` is the hardware virtual keycode; the
/// keymap crate maps it to a key name, so Option-translated characters
/// (`alt+h` → `˙`) never matter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RawKeyEvent {
    Down {
        keycode: u16,
        mods: Mods,
        repeat: bool,
    },
    Up {
        keycode: u16,
        mods: Mods,
    },
    /// A modifier changed. `mods` is the new state.
    Flags {
        mods: Mods,
    },
}

/// Which keys the reactor wants to see next. macOS taps every key and
/// asks per key; a backend that must grab keys ahead of time (X11) grabs
/// exactly these, and is told whenever the answer changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyScope {
    /// Only these chords; every other key belongs to the focused app.
    Chords(Vec<tatami_keymap::KeyChord>),
    /// Every key: a mode, the overview, a prompt or a pinned sheet has
    /// the keyboard.
    All,
}

/// The answer the key waits for (on macOS, for a bounded time).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyDisposition {
    Pass,
    Swallow,
}

/// One of the session's comings and goings (`PlatformEvent::Session`).
/// Each "gone" has its "back"; a "back" also ends what it cannot outlast
/// (the screen unlocked means the displays and the Mac are awake).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionEvent {
    /// `com.apple.screenIsLocked`.
    Locked,
    /// `com.apple.screenIsUnlocked`.
    Unlocked,
    /// `NSWorkspaceWillSleepNotification`.
    Sleep,
    /// `NSWorkspaceDidWakeNotification`.
    Wake,
    /// `NSWorkspaceScreensDidSleepNotification`.
    ScreensSleep,
    /// `NSWorkspaceScreensDidWakeNotification`.
    ScreensWake,
    /// `com.apple.screensaver.didstart`.
    SaverStarted,
    /// `com.apple.screensaver.didstop`.
    SaverStopped,
    /// `NSWorkspaceSessionDidResignActiveNotification`: another user's
    /// session took the screen (fast user switching).
    SwitchedOut,
    /// `NSWorkspaceSessionDidBecomeActiveNotification`.
    SwitchedIn,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PlatformEvent {
    AppLaunched(AppInfo),
    AppTerminated(i32),
    AppActivated(i32),
    WindowCreated(WindowInfo),
    WindowDestroyed(WindowHandle),
    WindowFocused(WindowHandle),
    WindowMoved(WindowHandle, Rect),
    WindowResized(WindowHandle, Rect),
    WindowMinimized(WindowHandle, bool),
    TitleChanged(WindowHandle, String),
    /// Monitors added, removed or rearranged; call `Platform::screens`.
    ScreensChanged,
    /// The screen locked or unlocked, the Mac slept or woke, the displays
    /// slept or woke (macOS). Around these, macOS reports screens and
    /// focus it does not mean; the reactor holds both until it settles.
    Session(SessionEvent),
    /// Accessibility trust was granted (or lost).
    TrustChanged(bool),
    /// The user picked a menu item (or another platform UI) that maps to a
    /// command line, e.g. `["workspace", "3"]`. Routed like a CLI request.
    Command(Vec<String>),
}

impl PlatformEvent {
    /// The variant alone, for a log line: the payload can carry a title.
    pub fn kind(&self) -> &'static str {
        match self {
            PlatformEvent::AppLaunched(_) => "app-launched",
            PlatformEvent::AppTerminated(_) => "app-terminated",
            PlatformEvent::AppActivated(_) => "app-activated",
            PlatformEvent::WindowCreated(_) => "window-created",
            PlatformEvent::WindowDestroyed(_) => "window-destroyed",
            PlatformEvent::WindowFocused(_) => "window-focused",
            PlatformEvent::WindowMoved(..) => "window-moved",
            PlatformEvent::WindowResized(..) => "window-resized",
            PlatformEvent::WindowMinimized(..) => "window-minimized",
            PlatformEvent::TitleChanged(..) => "title-changed",
            PlatformEvent::ScreensChanged => "screens-changed",
            PlatformEvent::Session(_) => "session",
            PlatformEvent::TrustChanged(_) => "trust-changed",
            PlatformEvent::Command(_) => "command",
        }
    }
}

/// One row of the status item's menu. `command` is empty for a disabled
/// header row; `separator` rows have no title.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MenuItem {
    pub title: String,
    pub command: Vec<String>,
    pub checked: bool,
    pub separator: bool,
    /// Indent level for grouping (workspaces under a monitor header).
    pub indent: u8,
    /// A submenu; the row itself then has no command.
    pub children: Vec<MenuItem>,
}

impl MenuItem {
    pub fn separator() -> Self {
        Self {
            separator: true,
            ..Default::default()
        }
    }
    pub fn header(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            ..Default::default()
        }
    }
    pub fn action(title: impl Into<String>, command: &[&str]) -> Self {
        Self {
            title: title.into(),
            command: command.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        }
    }
}

/// Called on the main thread for every event.
pub type EventSink = Box<dyn FnMut(PlatformEvent)>;
/// Called on the main thread for every key while the key waits. Must be
/// fast and must not touch the platform. On macOS the tap is on a thread
/// of its own and gives up on a late answer: the key then goes to the
/// app and this is not called for it.
pub type KeySink = Box<dyn FnMut(RawKeyEvent) -> KeyDisposition>;

#[derive(Debug, Clone, PartialEq)]
pub struct OverlayRow {
    pub key: String,
    pub desc: String,
    /// A row that opens another level, drawn in the second accent.
    pub prefix: bool,
    /// A row to read past (an empty workspace in the overview), drawn
    /// dim; wins over `prefix`.
    pub dim: bool,
    /// Run when the row is clicked (as `PlatformEvent::Command`); empty =
    /// not clickable.
    pub command: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct OverlayContent {
    pub title: String,
    /// How to leave, shown dim on the right (`Esc  back`).
    pub exit_hint: String,
    pub rows: Vec<OverlayRow>,
    /// At most this many columns (`None`: as many as fit; for a list, as
    /// few as hold every row).
    pub columns: Option<usize>,
    /// Description cut-off in characters (`None`: the sheet's default).
    pub max_desc: Option<usize>,
    /// A list to read (the overview) rather than a sheet to glance at:
    /// no arrows between key and text, a fixed highlight column, up to
    /// half the screen.
    pub list: bool,
    /// The info sheet as bars and a header (`info::compose` lays it
    /// out). A backend that draws it ignores `rows`; one that does not
    /// (macOS) draws `rows`, which carry the same lines as text.
    pub info: Option<crate::info::InfoView>,
    /// The one-line sheet (holding the leader, a mode's keys): laid out
    /// at the width the backend has (`sheet::compose`), one page of it
    /// shown; `title`, `exit_hint` and `rows` are then not drawn.
    pub line: Option<tatami_help::SheetLine>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PlatformError {
    #[error("no such window")]
    NoWindow,
    #[error("no such app (pid {0})")]
    NoApp(i32),
    #[error("accessibility not trusted")]
    NotTrusted,
    #[error("ax error {0}")]
    Ax(i32),
    #[error("{0}")]
    Other(String),
}

/// `screens` with every uuid unique: a uuid two or more displays share
/// gets `#2`, `#3`… appended, left to right then top to bottom, so the
/// suffix is the same on every connection and a saved desk still matches.
/// Without it two identical monitors would be one to the reactor, and
/// every window of the pair would be laid out on whichever was listed
/// last.
pub fn distinct_screens(mut screens: Vec<MonitorInfo>) -> Vec<MonitorInfo> {
    let mut order: Vec<usize> = (0..screens.len()).collect();
    order.sort_by(|&a, &b| {
        let (fa, fb) = (&screens[a].frame, &screens[b].frame);
        fa.x.total_cmp(&fb.x).then(fa.y.total_cmp(&fb.y))
    });
    let mut seen: Vec<(String, usize)> = Vec::new();
    for i in order {
        let uuid = screens[i].uuid.clone();
        match seen.iter_mut().find(|(u, _)| *u == uuid) {
            Some((_, n)) => {
                *n += 1;
                let renamed = format!("{uuid}#{n}");
                tracing::warn!(
                    name = %screens[i].name,
                    "display shares its uuid {uuid} with another; known as {renamed}"
                );
                screens[i].uuid = renamed;
            }
            None => seen.push((uuid, 1)),
        }
    }
    screens
}

/// Everything the reactor needs from the OS. All calls happen on the main
/// thread. Implementations must never block for long: the event tap is
/// disabled by macOS if the main loop stalls.
pub trait Platform {
    /// The connected displays. Two identical displays can share a uuid
    /// (macOS derives it from the EDID, and some panels carry no serial);
    /// callers go through `distinct_screens`.
    fn screens(&self) -> Vec<MonitorInfo>;
    fn running_apps(&self) -> Vec<AppInfo>;
    /// Whether the process still exists. The terminate notification is
    /// not delivered for every quit (an app that re-execs itself, a quit
    /// and relaunch of the same bundle), and a window of a dead pid kept
    /// as a tile is a ghost that takes half the screen.
    fn app_alive(&self, pid: i32) -> bool;
    /// Every window the window server has, on any Space, minimized or
    /// not; empty when it cannot say. Chromium (Chrome, every Electron
    /// app) does not always send the destroy notification for a closed
    /// window, so the window server, which needs no Accessibility, is
    /// what says whether a window still exists.
    fn live_windows(&self) -> Vec<LiveWindow>;
    /// Whether the window is in macOS native fullscreen, asked of the
    /// window itself; `None` when it does not answer. Such a window is on
    /// a Space of its own, and its app's window list (current Space only)
    /// does not have it.
    fn window_fullscreen(&self, w: WindowHandle) -> Option<bool>;
    /// The window's shape as it reports it now; `None` for a window that
    /// is gone or an app that does not answer.
    fn window_shape(&self, w: WindowHandle) -> Option<Shape>;
    /// Windows of one app, in no particular order. Only windows worth
    /// managing are returned (role `AXWindow`); the reactor filters by subrole.
    fn app_windows(&mut self, pid: i32) -> Vec<WindowInfo>;
    fn window_frame(&self, w: WindowHandle) -> Option<Rect>;
    /// The smallest frame the window takes (0 in a dimension with none),
    /// where the platform knows it before any write and enforces it
    /// itself: X11's `WM_NORMAL_HINTS`, applied by the window manager.
    /// The layout plans with it from the first write and never forgets
    /// it. `None` (macOS): a minimum is learned from a refused write and
    /// asked again after `STUBBORN_FOR`, since an app's can change.
    fn min_size(&self, _w: WindowHandle) -> Option<Size> {
        None
    }
    fn set_window_frame(
        &self,
        w: WindowHandle,
        r: Rect,
        order: SetOrder,
    ) -> Result<(), PlatformError>;
    /// Activate the owning app, raise the window, make it main.
    fn raise(&self, w: WindowHandle) -> Result<(), PlatformError>;
    /// Whether a `raise` is answered by a `WindowFocused` for the
    /// window. macOS reports the focus it was asked for; an X window
    /// manager moves the focus itself and has nothing to hear back.
    fn raise_echoes(&self) -> bool {
        true
    }
    /// Bring the window above the others without meaning to focus it
    /// (an accordion's z-order). The default can only `raise`.
    fn lift(&self, w: WindowHandle) -> Result<(), PlatformError> {
        self.raise(w)
    }
    fn set_minimized(&self, w: WindowHandle, on: bool) -> Result<(), PlatformError>;
    /// Whether a new window that is tiled and focused on a workspace whose
    /// window is in Tatami's fullscreen takes that window out of
    /// fullscreen, so both are tiled and the newcomer is seen. X11: yes
    /// (the fullscreen window is stacked over the workspace, so the
    /// newcomer would get the keyboard under it, invisible). macOS: no,
    /// unchanged.
    fn fullscreen_gives_way(&self) -> bool {
        false
    }
    /// Whether the window system hands the focus on by itself when the
    /// focused window goes. macOS: yes (the app's next window, or the
    /// next app, and it says so). X11: nobody does; the window manager
    /// must, or the keyboard stays on the root and typing goes nowhere.
    fn hands_focus_on(&self) -> bool {
        true
    }
    /// Enter or leave macOS native fullscreen (`AXFullScreen`). The app
    /// animates to or from its Space; the frame events follow.
    fn set_fullscreen(&self, w: WindowHandle, on: bool) -> Result<(), PlatformError>;
    fn close(&self, w: WindowHandle) -> Result<(), PlatformError>;
    fn focused_window(&self) -> Option<WindowHandle>;
    /// The app's own focused window, asked of the app. For an app just
    /// activated it beats `focused_window`: while macOS slides a
    /// fullscreen Space in, the window server's front window is still
    /// the one the user left.
    fn app_focused_window(&self, pid: i32) -> Option<WindowHandle>;
    /// Start delivering `PlatformEvent`s for this app's windows.
    fn observe_app(&mut self, pid: i32) -> Result<(), PlatformError>;
    fn unobserve_app(&mut self, pid: i32);
    /// Launch (or do nothing if running) without activating.
    fn launch(&self, bundle_id: &str) -> Result<(), PlatformError>;
    /// `None` hides the which-key sheet.
    fn show_overlay(&mut self, content: Option<&OverlayContent>, monitor: &MonitorInfo);
    /// Outline one rectangle on screen (AX coordinates), the way Displays
    /// settings marks the display you picked: the overview's highlighted
    /// monitor or window. `None` takes the outline down.
    fn mark_frame(&mut self, frame: Option<Rect>);
    /// Menu bar status item text (shown next to the icon).
    fn set_status(&mut self, text: &str);
    /// Replace the status item's menu. Picking an item emits
    /// `PlatformEvent::Command(item.command)`.
    fn set_menu(&mut self, items: &[MenuItem]);
    /// Where the pointer is, in AX coordinates. "Where control is" when
    /// macOS cannot tell us which app has focus.
    fn mouse_location(&self) -> Option<tatami_protocol::Point>;
    /// Whether a mouse button is held now. A tile that moves while one is
    /// held is the user's drag; one that moves without is its app's own
    /// doing (`settle_drag` swaps only for the first).
    fn mouse_down(&self) -> bool;
    /// Move the pointer (AX coordinates). Keyboard focus crossing to another
    /// monitor brings the pointer along, so "act where the pointer is" and
    /// the keys agree.
    fn warp_mouse(&self, p: tatami_protocol::Point);
    /// The keys the reactor wants from now on; see `KeyScope`. `leader`
    /// comes along for a backend that also owns the mouse: leader+drag
    /// moves and resizes a window there.
    fn set_key_scope(&mut self, _scope: &KeyScope, _leader: tatami_keymap::Mods) {}
    /// The key a hardware keycode names. Keycodes are the platform's own
    /// (`kVK_*` on macOS, X keycodes on X11); the default is the macOS
    /// table, which is also what the fake speaks.
    fn keyname(&self, keycode: u16) -> Option<tatami_keymap::KeyName> {
        tatami_keymap::keycode::mac::keyname_from_keycode(keycode)
    }
    /// Whether the screen is locked now, asked of the system rather than
    /// learned from a notification; `None` when it cannot say. Asked on
    /// every app scan (`Reactor::session_poll`), so it must be cheap: a
    /// lock or unlock whose notification never came is taken from its
    /// change. X11: `None`.
    fn screen_locked(&self) -> Option<bool> {
        None
    }
    /// The core has forgotten `w` (destroyed, its app gone, no longer in
    /// the window server's list, closed on request): whatever the
    /// platform keeps for it can go. Chromium and Electron skip the
    /// destroy notification, so this is the only word a backend gets
    /// for those.
    fn forget_window(&mut self, _w: WindowHandle) {}
    /// The hourly sweep (`idle`): release what has gone unused for
    /// `idle::UNUSED_FOR`. `managed` are the windows the core still
    /// manages; nothing of theirs is dropped here.
    fn sweep_idle(&mut self, _now: std::time::Instant, _managed: &[WindowHandle]) {}
}
