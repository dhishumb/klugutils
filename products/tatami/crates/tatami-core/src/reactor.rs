//! The reactor: owns the platform and every piece of window-manager state,
//! and turns platform events, key presses, CLI requests and timer ticks into
//! platform calls plus a list of `Outcome`s for the daemon.
//!
//! Cost model. Every entry point is O(windows in the touched workspace); the
//! platform is read only when a decision needs it (a frame verify, an app's
//! windows on launch). Layout reuses one placement buffer, frame requests are
//! skipped when the window already sits where it should, and an echo of our
//! own move is recognised by `expected` and dropped without a relayout.
//!
//! Time comes in through every entry point (`now`) and is kept in
//! `self.now`; nothing here reads the clock, so tests are deterministic.

mod chooser;
mod commands;
mod help;
mod restore;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

use slotmap::SlotMap;
use tatami_config::Config;
use tatami_help::tables::{OverviewAct, overview_act};
use tatami_keymap::{KeyChord, KeyInput, KeyName, KeyState, Keymap, Level, OverlayChange};
use tatami_protocol::{
    Action, IpcEvent, Layout, MonitorTarget, Rect, Response, Size, WindowHandle,
};
use tatami_state::SavedState;

use crate::ids::{MonitorId, NodeId, WindowId, WorkspaceId};
use crate::info;
use crate::layout::{self, Gaps, Insets, Placement};
use crate::parking::{self, Corner};
use crate::platform::{
    AppInfo, KeyDisposition, KeyScope, LiveWindow, MenuItem, Mods, MonitorInfo, OverlayContent,
    OverlayRow, Platform, PlatformError, PlatformEvent, RawKeyEvent, SetOrder, WindowInfo,
    distinct_screens,
};
use crate::tree::Tree;
use crate::window::{Window, WindowKind};
use crate::workspace::{ModelKind, Switch, Workspace, WorkspaceModel, match_monitor_pattern};

use restore::RestoreSession;

/// What the daemon must do after a reactor step.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// `profile …` from a key or the menu; the daemon owns the files.
    Profile(tatami_protocol::ProfileCmd),

    /// Layout state changed; persist it (the daemon debounces).
    Dirty,
    Broadcast(IpcEvent),
    /// `exec-and-forget`: run through `/bin/sh -c`.
    Exec(String),
    Exit,
    ReloadConfig,
    /// `hot-swap`: hand over to the `tatamid` on disk (a new process).
    HotSwap,
    /// `edit-config`: the daemon writes the template if needed and opens
    /// the file with this command (`general.editor`; empty = TextEdit).
    EditConfig(String),
    /// `start-at-login on|off`: the daemon installs or removes the launchd
    /// agent and reports back with `set_start_at_login`.
    StartAtLogin(bool),
    /// `desk …` from a key or the menu; the daemon owns the files.
    Desk(tatami_protocol::DeskCmd),
    /// The set of monitors changed: `saved` is the layout the desk `from`
    /// had the moment before, for the daemon to file (`None` for a desk
    /// that was never filed and lasted under `DESK_FILE_AFTER`); `to` is
    /// the desk now present, whose saved layout the daemon restores if it
    /// has one. `spread`: monitors left (`[desks] fewer_monitors =
    /// "spread"`), so the restore puts windows its layout does not know
    /// into free workspaces (`restore_desk`).
    DeskChanged {
        from: String,
        saved: Option<Box<SavedState>>,
        to: String,
        spread: bool,
    },
    /// `info`: run this command (off the main thread) and hand its
    /// output back with `set_info_text`.
    Info(String),
    /// A monitor was named (`rename-monitor`): every given name, by
    /// uuid, for the daemon to write (`tatami_state::save_monitor_names`).
    MonitorNames(BTreeMap<String, String>),
    /// A rule to write into the config (`ctrl+p` on the overview): the
    /// daemon edits the file (`tatami_config::rules::add`, as `tatami rule
    /// add` does) and reloads it.
    Rule(tatami_config::rules::RuleSpec),
}

/// The `info` sheet while it is open. Closing it drops the history.
struct InfoSheet {
    /// The command's last output, row by row.
    rows: Vec<info::Row>,
    /// The command has answered since the sheet opened.
    answered: bool,
    /// Recent shares of the rows that keep a history line.
    history: info::History,
    /// When to run the command again; `None` while a run is out, or
    /// when it runs only once.
    next: Option<Instant>,
}

/// A run of the info command whose answer has not come this long after
/// it started is taken as lost (the daemon kills one at 5 s), so the
/// sheet asks again rather than wait for good.
const INFO_LOST: Duration = Duration::from_secs(15);
/// The least time between one run's answer and the next run, whatever
/// `refresh_ms` says: a slow command is not run back to back.
const INFO_REST: Duration = Duration::from_millis(250);

/// Frame-transaction verify delays after attempt 1, 2 and 3.
/// How long a failed key's message stays in the menu bar.
/// Apps that appear without an `AppLaunched` (not registered with
/// LaunchServices) are found by scanning the window server this often.
const APP_SCAN_EVERY: Duration = Duration::from_secs(3);
/// A hand-dragged tile is acted on this long after its last move event.
const DRAG_SETTLE: Duration = Duration::from_millis(200);
/// A dock brings its monitors up one at a time, over a second or more,
/// and macOS reports each as a screen change. Acting on every one made
/// each half-connected set a desk of its own, filed and restored in turn.
/// The last change this long ago is the one acted on.
const SCREENS_SETTLE: Duration = Duration::from_secs(2);
/// After the screen unlocks (or the Mac or its displays wake), screen
/// changes and focus switches are still held this long; then the screens
/// are read once and what was shown is put back (`session_settled`). A
/// monitor behind a dock goes dark at the lock and resyncs after the wake
/// in two to four seconds; with Touch ID the unlock can come within a
/// second of the wake, so a shorter wait read the laptop's screen alone,
/// took it for an undocking and spread every window. Five seconds covers
/// that resync with a margin. Longer costs more: until it ends, Cmd-Tab
/// to an app on a hidden workspace does not switch to it. A screen
/// report during the wait pushes its end to `SCREENS_SETTLE` after it,
/// and a Tatami key ends it at once (the user is there and acting).
const SESSION_SETTLE: Duration = Duration::from_secs(5);
/// The screen taken for locked this long, the system is asked on the
/// app scan whether it still is (`Platform::screen_locked`): an unlock
/// whose notification never came must not hold screens and focus for
/// good. Not at once: the lock notification can come before the system
/// says locked.
const LOCK_CHECK_AFTER: Duration = Duration::from_secs(10);
/// After a change of desk or a session settling, the layout is asserted
/// once more this long later, every give-up forgotten (`reassert`):
/// macOS moves the windows of a monitor that came or went, and apps
/// answer a display change by moving their own windows, for a second or
/// two after the change itself. A layout written before they were done
/// was left overlapping, with nothing asking again.
const REASSERT_AFTER: Duration = Duration::from_secs(3);
/// Parking attempts in a row (each one a rescan's three writes) a window
/// may refuse before it is minimised instead (`shelve`): it sat in front
/// of the workspace shown, asked every three seconds for good. It comes
/// back when its workspace is shown, so nothing is lost.
const HIDE_TRIES: u8 = 4;
/// A desk left sooner than this since it appeared is not filed unless it
/// has a file already: a dock whose HDMI lead goes in a moment after the
/// dock itself, or a monitor that blinks, is not a desk anyone arranged.
const DESK_FILE_AFTER: Duration = Duration::from_secs(60);
const FLASH_FOR: Duration = Duration::from_millis(2500);
/// How long the chooser (`new_window = "ask"`) waits for a key before it
/// goes by itself, the window staying where it was put; each of its own
/// keys starts the wait again. A program's further windows do not: the
/// chooser is gone this long after the last key at the latest.
const CHOOSER_FOR: Duration = Duration::from_secs(6);
/// A program whose every window left the chooser's workspace (a launcher
/// or splash window closing before the real one shows) keeps the chooser
/// this long for its next window, never past `CHOOSER_FOR`.
const CHOOSER_GRACE: Duration = Duration::from_secs(2);
/// No chooser this soon after the daemon started: login items, a restart
/// and a hot swap bring a burst of windows that nobody opened one by one.
const ASK_AFTER_START: Duration = Duration::from_secs(30);
/// How `own_workspace` found a window's workspace: one made for it, or
/// the empty one shown renamed for it (the chooser asks about both).
const OWN_MADE: &str = "made";
const OWN_RENAMED: &str = "the empty workspace shown, renamed";
/// An app still launching answers a frame write with an error. The write
/// is tried again on this clock; past the last try the window is left
/// where it is until the next layout writes again. It stays a tile
/// throughout: an error says the app is busy, not that the window is
/// fixed, and a window that floats is dead to the keys.
const ERROR_RETRY: [Duration; 3] = [
    Duration::from_millis(500),
    Duration::from_secs(2),
    Duration::from_secs(5),
];
/// A minimum learned from a write the window did not move for at all is
/// held this long, then tried once more: an app that ignored writes while
/// launching would otherwise keep its launch size as a minimum for the
/// window's life. Refused the same way again, or by a window that changed
/// size on the write, or one managed longer than this, a minimum is kept
/// (`Learned`).
const STUBBORN_FOR: Duration = Duration::from_secs(30);
/// A window floated on its own word (modal, or fixed-size with no zoom)
/// is asked again on every rescan for this long and tiled as soon as it
/// says otherwise: an app still launching can describe its main window
/// as a dialog, and a main window floating with the keys dead to it is
/// the thing tatami must never do.
const SHAPE_RECHECK_FOR: Duration = Duration::from_secs(10);
/// Rescans in a row a window must be off screen before it is taken for
/// hidden. An app shows a new window a moment after creating it, and a
/// Space switch takes a moment too; one look is not enough.
const HIDDEN_AFTER: u8 = 2;
/// How often a window in native fullscreen that a restore or a change of
/// desk wants on the desktop is asked to leave it. A try the app did not
/// answer (its element is invalid around a lock, which is when a laptop
/// arrives at another desk) is not counted.
const LEAVE_FULLSCREEN_TRIES: u8 = 5;
/// How long the overview's highlight rests on a window before its hidden
/// workspace is shown: long enough to arrow past, short enough to feel
/// like a glance.
const PEEK_AFTER: Duration = Duration::from_millis(150);
/// After our raise, a focus event for a parked sibling window within this
/// long is the app activating, not the user reaching for it. It is also
/// how long the echo of a raise is waited for (`raise_echo`): a raise
/// that echoes nothing (the window was already the app's key window)
/// must not swallow the user's own focus of that window later.
const RAISE_ECHO_FOR: Duration = Duration::from_secs(1);
/// Echoes waited for at most at once; past it the oldest goes. An
/// accordion raises every window of its workspace in one pass.
const RAISE_ECHO_CAP: usize = 32;
/// Read-back deadlines after each attempt. Short, because a window that is
/// going to refuse a size does so at once and every retry is a visible
/// twitch; a slow app (Electron) still gets three chances.
const VERIFY_AFTER: [Duration; 3] = [
    Duration::from_millis(40),
    Duration::from_millis(90),
    Duration::from_millis(250),
];
/// Before a window is taken to refuse a size, one more look this long
/// after the first write. A slow app (Teams, Zoom, Outlook while busy)
/// moves a window at once and resizes it hundreds of milliseconds later;
/// judged at 130 ms it was given its old size as a minimum, and the
/// layout overlapped its neighbours to make room for it.
const LATE_VERIFY: Duration = Duration::from_millis(800);
/// Transactions in a row that may end with a tile out of its slot before
/// the sweep stops asking again for that slot. One is a write the app
/// dropped, and the sweep's rewrite lands it; two is an app that ignores
/// writes, and asking every few seconds for ever would only churn.
const SLOT_TRIES: u8 = 2;
/// The most a window rounding its size to its own grid (a terminal's
/// cells) falls short of the size asked. A window that resized on a write
/// and stopped further short than this has a maximum (`Ceiling`).
const SNAP_AT_MOST: f64 = 64.0;
/// A frame request is skipped when the window is already this close.
const SKIP_EPS: f64 = 1.0;
/// A reported frame counts as the one we asked for within this.
const MATCH_EPS: f64 = 2.0;

/// A frame request awaiting verification.
#[derive(Debug, Clone, Copy)]
struct FrameTx {
    win: WindowId,
    target: Rect,
    /// The frame from before the latest write: what the window had when
    /// it was asked, then what each verify read back. A second write that
    /// changed no size from this is the sign of a minimum; the live
    /// `frame` is no measure, a move echo has already changed it.
    before: Rect,
    /// The frame from before the first write: whether the window changed
    /// size at all for this transaction (`Learned`).
    origin: Rect,
    /// 1-based.
    attempt: u8,
    /// Writes in a row that returned an AX error (`ERROR_RETRY`).
    errors: u8,
    /// When the first write went out (`LATE_VERIFY`).
    started: Instant,
    /// The last look before giving up is scheduled (`LATE_VERIFY`).
    late: bool,
    deadline: Instant,
}

/// A window plus where the reactor keeps it.
#[derive(Debug, Clone)]
struct Managed {
    w: Window,
    ws: WorkspaceId,
    /// Leaf in `ws`'s tree for tiled/fullscreen windows that are not minimized.
    leaf: Option<NodeId>,
    /// Floating window's frame from before it was parked.
    float_frame: Option<Rect>,
    /// The minimum its refusals taught (`w.stubborn` is kept in step).
    learned: Learned,
    /// When it was adopted: a window this young may belong to an app still
    /// launching, whose ignored writes prove nothing (`STUBBORN_FOR`).
    adopted_at: Instant,
    /// Floated on the window's own word; asked again until then.
    shape_until: Option<Instant>,
    /// Rescans in a row that found it off screen (`HIDDEN_AFTER`).
    off_screen: u8,
    /// Where the layout last put this tile (`sweep_misplaced` compares
    /// the window server's frame with it).
    slot: Option<Rect>,
    /// Transactions in a row that ended with the window out of `slot`
    /// (`SLOT_TRIES`); a new slot or a landing resets it.
    missed: u8,
    /// Its app errored on every write and the transaction gave up: its
    /// workspace is laid out again on the window's next frame or focus
    /// event, or on the next sweep, whichever comes first, so a window
    /// that becomes ready later still lands in its slot.
    relay: bool,
    /// Asked to leave native fullscreen: the tries left
    /// (`LEAVE_FULLSCREEN_TRIES`).
    unfull: u8,
    /// Its app made this tile cover its whole monitor itself, on the
    /// desktop's Space (`app_fullscreen`): it keeps its leaf, and no
    /// frame is written to it until it stops covering the monitor.
    app_full: bool,
    /// `app_full` was taken up in calm: not while the session was held
    /// and not while a change of desk was being asserted. Only such a
    /// hold survives `reassert`; one taken up while macOS was moving
    /// windows about is as likely its doing as the app's.
    app_full_calm: bool,
    /// When it was last focused and when it was adopted (`Reactor::seq`):
    /// which of a program's windows was in use last (`program_workspace`).
    focus_seq: u64,
    adopt_seq: u64,
    /// Parking attempts in a row it refused (`HIDE_TRIES`); the warning
    /// is said on the first, and the count when it ends.
    hide_tries: u8,
    /// Minimised by us because it would not hide (`shelve`): shown
    /// again with its workspace.
    shelved: bool,
}

/// The minimum a window's refusals taught, per dimension (0: none). Its
/// maximum is learned on the window itself (`Ceiling`).
///
/// A window asked for less than it took has a minimum. It is proven, and
/// kept for the window's life, when the window changed size on the write
/// (it answered and stopped at its minimum), when the window has been
/// managed `STUBBORN_FOR` already, or when the same refusal comes back
/// after a hold. A window that did not move at all, young, may only be an
/// app still launching that drops every write: that minimum is held for
/// `STUBBORN_FOR` and asked once more. Kept, it is asked again only when
/// the window is seen smaller than it (`relax`), which a minimum cannot.
/// Never on a clock: a relayout every half minute asking a size the
/// window refuses moved it and its neighbours back and forth for good.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Learned {
    min: tatami_protocol::Size,
    /// Unproven, held until `until`.
    soft: tatami_protocol::Size,
    until: Option<Instant>,
    /// The last held minimum, kept past its hold: the same refusal
    /// again proves it.
    last_soft: tatami_protocol::Size,
}

impl Learned {
    /// The minimum the layout plans for: proven, and held while it holds.
    fn min_now(&self) -> Option<tatami_protocol::Size> {
        let s = match self.until {
            Some(_) => tatami_protocol::Size {
                w: self.min.w.max(self.soft.w),
                h: self.min.h.max(self.soft.h),
            },
            None => self.min,
        };
        (s.w > 0.0 || s.h > 0.0).then_some(s)
    }
}

#[derive(Debug, Clone)]
struct Mon {
    info: MonitorInfo,
    corner: Corner,
}

/// Why the session is away, one flag per source (`SessionEvent`): the
/// screen can stay locked after the displays wake, and the displays can
/// sleep with the screen unlocked.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Away {
    locked: bool,
    asleep: bool,
    screens_asleep: bool,
    /// The screen saver is running.
    saver: bool,
    /// Another user's session has the screen (fast user switching).
    switched: bool,
}

impl Away {
    fn any(self) -> bool {
        self.locked || self.asleep || self.screens_asleep || self.saver || self.switched
    }
}

/// What was on screen when the session went away; put back once it has
/// settled (`session_settled`).
#[derive(Debug, Clone)]
struct BeforeAway {
    /// The monitors' uuids, sorted: the set a change is judged against.
    monitors: Vec<String>,
    /// What each monitor showed.
    shown: Vec<(MonitorId, WorkspaceId)>,
    focused: Option<WindowId>,
    focused_monitor: MonitorId,
}

#[derive(Debug, Clone)]
struct App {
    info: AppInfo,
    observed: bool,
}

/// A command's result before it becomes a `Response`.
#[derive(Debug, Default)]
struct Reply {
    text: String,
    data: Option<serde_json::Value>,
}

impl Reply {
    fn text(s: impl Into<String>) -> Self {
        Reply {
            text: s.into(),
            data: None,
        }
    }
}

type CmdResult = Result<Reply, String>;

pub struct Reactor<P: Platform> {
    p: P,
    cfg: Config,
    keymap: Keymap<Action>,
    keys: KeyState,
    gaps: Gaps,
    pad: f64,
    /// A master container's split until it is resized (`layout.master_ratio`).
    master_ratio: f64,
    /// A new window in a master layout becomes the master (`layout.attach`).
    attach_master: bool,
    now: Instant,

    tree: Tree,
    wins: SlotMap<WindowId, Managed>,
    by_handle: HashMap<WindowHandle, WindowId>,
    apps: HashMap<i32, App>,
    monitors: SlotMap<MonitorId, Mon>,
    /// Left to right by `frame.x`.
    order: Vec<MonitorId>,
    model: WorkspaceModel,
    workspaces: SlotMap<WorkspaceId, Workspace>,

    focused_monitor: MonitorId,
    focused: Option<WindowId>,
    prev_focused: Option<WindowId>,
    /// A `WindowFocused` for a handle we don't know yet (AX sends it before
    /// `WindowCreated`); applied when the window arrives.
    pending_focus: Option<WindowHandle>,
    /// Focus events our own z-order raises will echo, with when we
    /// raised: dropped once each, or after `RAISE_ECHO_FOR`, at most
    /// `RAISE_ECHO_CAP`.
    raise_echo: Vec<(WindowHandle, Instant)>,
    /// Windows on screen that we do not manage, as of the last sweep
    /// (`pick_up_missed`).
    unknown_seen: Vec<WindowHandle>,
    /// Unknown windows whose app was asked and did not give us a window
    /// to manage (a panel, a popover, a rule's `ignore`): not asked again.
    passed_over: Vec<WindowHandle>,
    /// Windows left to their apps because the window server keeps them
    /// above the normal layer (`adopt`): said in the log once each.
    left_alone: Vec<WindowHandle>,
    /// The window server's list, read once per step for `adopt`'s layer
    /// question (a start adopts every window at once); dropped in
    /// `finish`.
    live_cache: Option<Vec<LiveWindow>>,
    /// A window came or went while the overview was up: its list and
    /// its outline are redrawn in `finish`.
    overview_stale: bool,
    /// Our last raise: the app's pid, the window, and when. Activating an
    /// app for one window makes macOS report the app's previous key window
    /// first, and when that one is parked on a hidden workspace, taking
    /// the event as the user's wish would switch workspaces behind their
    /// back (`on_window_focused`).
    last_raise: Option<(i32, WindowId, Instant)>,

    txs: Vec<FrameTx>,
    restore: Option<RestoreSession>,
    next_spec: u32,

    key_queue: Vec<Action>,
    overlay_pending: Option<OverlayChange>,
    reported_mode: Option<String>,
    /// What the platform was last told to grab: (every key, the chooser,
    /// the hold sheet's step keys, the mode). `None` after a keymap
    /// change, so the next `finish` tells it again.
    key_scope: Option<(bool, bool, bool, Option<String>)>,
    /// The one-line sheet's page, counted by its step keys
    /// (`tatami_help::line::step_keys`) since it opened at `sheet_level`.
    sheet_step: isize,
    sheet_level: Option<Level>,
    status: String,
    menu: Vec<MenuItem>,
    status_dirty: bool,
    /// A short message in the status item (a key that failed), and when it expires.
    flash: Option<(String, Instant)>,
    /// The sheet is showing the desk overview instead of the keys.
    overview: bool,
    /// The overview's lines the highlight can rest on, in display order:
    /// every monitor header and the windows of the expanded monitors.
    overview_items: Vec<OverviewItem>,
    /// A window picked on the overview, focused on the next `drain`.
    overview_pick: Option<WindowId>,
    /// A workspace picked on the overview, shown on the next `drain`.
    overview_pick_ws: Option<WorkspaceId>,
    /// A window to move on the next `drain`, after the sheet is gone: to
    /// the workspace of this name (made when none has it), following it
    /// when the flag says so (`move_node_named`).
    overview_pick_move: Option<(WindowId, String, bool)>,
    /// The window `⇧Enter` is moving: the overview lists workspaces only,
    /// typing narrows them by name, Enter moves it there.
    overview_moving: Option<WindowId>,
    /// The move was asked for by `move-node-to-workspace --create`
    /// (`alt+shift+m`), not `⇧Enter` on the outline: the sheet opens where
    /// you are looking, Enter puts it away (following the window when
    /// this is `Some(true)`) and Esc cancels instead of going back.
    overview_move_asked: Option<bool>,
    /// Search text on the overview (`/` starts it); `None` = letters pick.
    overview_query: Option<String>,
    /// The highlighted item (index into `overview_items`).
    overview_sel: usize,
    /// Monitors the overview shows expanded (workspaces and windows).
    overview_open: Vec<MonitorId>,
    /// Monitors switched to show the highlighted window, with the
    /// workspace each was showing before; put back when the overview
    /// closes without a pick there.
    overview_peek: Vec<(MonitorId, WorkspaceId)>,
    /// The focused monitor before the first peek.
    overview_peek_focus: Option<MonitorId>,
    /// A peek raised a window over the focused one; closing without a
    /// pick raises the focused one back.
    overview_peek_raised: bool,
    /// When the highlight has rested long enough to peek.
    overview_peek_at: Option<Instant>,
    /// When the pending screen change is acted on (`SCREENS_SETTLE`).
    screens_at: Option<Instant>,
    /// The screen is locked, the Mac or its displays asleep (`on_session`).
    away: Away,
    /// When `away` last went from nothing to something.
    away_since: Option<Instant>,
    /// What was shown as the session went away; taken by `session_settled`.
    before_away: Option<BeforeAway>,
    /// The session is back and settling until then (`SESSION_SETTLE`).
    settle_until: Option<Instant>,
    /// A screen change came while away or settling: held, and the screens
    /// are read once when it settles.
    screens_held: bool,
    /// What `Platform::screen_locked` said on the last app scan: a lock
    /// or unlock is also taken from its change (`session_poll`).
    polled_locked: Option<bool>,
    /// When the layout is asserted once more after a change of desk or
    /// a session settling (`REASSERT_AFTER`).
    reassert_at: Option<Instant>,
    /// Windows a call just said no longer exist (`NoWindow`); forgotten
    /// in `finish`, after the pass that found them.
    gone: Vec<WindowId>,
    /// The picked window's monitor: its peek is kept, the rest undone.
    overview_keep: Option<MonitorId>,
    /// The key list is shown under the outline (`?`).
    overview_help: bool,
    /// The key help (`alt+/`) and what is typed to filter it.
    help_view: Option<crate::help::HelpView>,
    /// The topic the help opens on next (Here), set by the place it is
    /// opened from: a mode, the overview, or the chooser a modifier just
    /// put away. Taken by the next `help_sync`, dropped by any other key.
    help_here: Option<String>,
    /// A line of text being asked for on the sheet (a profile's name).
    prompt: Option<Prompt>,
    /// Where a program just opened should go (`new_window = "ask"`); up
    /// only while `overview` is, which draws it.
    chooser: Option<Chooser>,
    /// The chooser's answer, done on the next `drain`: the program, the
    /// workspace it was in, and where it goes.
    chooser_pick: Option<(String, WorkspaceId, ChooserPick)>,
    /// When this reactor started (`ASK_AFTER_START`).
    started: Instant,
    /// Stamps for `Managed::focus_seq` and `adopt_seq`.
    seq: u64,
    /// Names given to monitors (`rename-monitor`), by uuid: the identity
    /// a desk and a restore know a monitor by. Kept while a monitor is
    /// unplugged, so plugging it back finds its name.
    monitor_names: BTreeMap<String, String>,
    info: Option<InfoSheet>,
    /// When the info command's run that has not answered yet started.
    /// Kept across a close and reopen: there is one run at a time.
    info_run: Option<Instant>,
    /// A window moved without our asking, when to act on it, and whether
    /// a mouse button was down at any of its moves (the user's hand, not
    /// the app resizing itself).
    drag: Option<(WindowId, Instant, bool)>,
    /// Windows whose app refused a frame write outright; floated at the end of the step.
    /// Next window-server scan for apps NSWorkspace never told us about.
    next_app_scan: Instant,

    enabled: bool,
    trusted: bool,
    /// The launchd agent is installed (the daemon tells us; the menu shows it).
    start_at_login: bool,
    /// Saved desks (the daemon reads the files): which ones have a file.
    desks: Vec<tatami_state::DeskInfo>,
    /// When the present desk appeared (`DESK_FILE_AFTER`).
    desk_since: Instant,
    /// Named profiles, for the menu (the daemon reads the files).
    profiles: Vec<String>,
    dirty: bool,
    /// `[workspaces] one_window_each` is in force (`one_each_now`), as of
    /// the last start, screen change or reload: turning on spreads.
    one_each_on: bool,
    /// Rule names already said to match more than one running app
    /// (`say_ambiguous_names`).
    ambiguous_said: Vec<String>,
    out: Vec<Outcome>,
    scratch: Vec<Placement>,
    scratch_ids: Vec<WindowId>,
}

fn gaps_of(cfg: &Config) -> Gaps {
    let o = cfg.gaps.outer;
    Gaps {
        inner: f64::from(cfg.gaps.inner),
        outer: Insets {
            top: f64::from(o.top),
            bottom: f64::from(o.bottom),
            left: f64::from(o.left),
            right: f64::from(o.right),
        },
    }
}

fn model_kind(cfg: &Config) -> ModelKind {
    match cfg.workspaces.model {
        tatami_config::WorkspaceModel::PerMonitor => ModelKind::PerMonitor,
        tatami_config::WorkspaceModel::Shared => ModelKind::Shared,
    }
}

fn key_mods(m: Mods) -> tatami_keymap::Mods {
    tatami_keymap::Mods {
        alt: m.alt,
        shift: m.shift,
        ctrl: m.ctrl,
        cmd: m.cmd,
    }
}

/// Modifier words of a chord for the overlay title (`alt`, `ctrl alt`).
fn mods_words(m: tatami_keymap::Mods, out: &mut String) {
    for (on, w) in [(m.cmd, "cmd"), (m.ctrl, "ctrl"), (m.alt, "alt")] {
        if on {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(w);
        }
    }
}

fn chord_words(c: &KeyChord, out: &mut String) {
    let strip = c.mods.without(tatami_keymap::Mods::SHIFT);
    mods_words(strip, out);
    if !out.is_empty() {
        out.push(' ');
    }
    out.push_str(&c.display_relative(strip));
}

/// `frame` is where `target` asked, allowing for a size the app insists on.
/// Per dimension: a stubborn size records only the refused one (the other
/// is 0), and that one may sit at the insisted size while the other must
/// be the asked one. Both at once never matched a window that refused only
/// its width, so its own echo looked like the user dragging it.
fn satisfied(w: &Window, frame: &Rect, target: &Rect, eps: f64) -> bool {
    if frame.approx_eq(target, eps) {
        return true;
    }
    let ins = w.insists().unwrap_or_default();
    let c = &w.ceiling;
    if ins == tatami_protocol::Size::default() && *c == crate::window::Ceiling::default() {
        return false;
    }
    // Per dimension: as asked; at its minimum; at its maximum when asked
    // for more; or where it stopped short of this very size before.
    let fits = |got: f64, want: f64, insist: f64, max: f64, short: f64, short_of: f64| {
        (got - want).abs() <= eps
            || (insist > 0.0 && (got - insist).abs() <= eps)
            || (max > 0.0 && want > max && (got - max).abs() <= eps)
            || (short > 0.0 && (got - short).abs() <= eps && (want - short_of).abs() <= eps)
    };
    (frame.x - target.x).abs() <= eps
        && (frame.y - target.y).abs() <= eps
        && fits(frame.w, target.w, ins.w, c.max.w, c.short.w, c.short_of.w)
        && fits(frame.h, target.h, ins.h, c.max.h, c.short.h, c.short_of.h)
}

/// What a window seen at `r` proves wrong about its learned sizes: a
/// minimum it is now smaller than, a maximum it is now larger than, a stop
/// it is now past. Those are forgotten, so the next layout asks again
/// (a user's drag, an app resizing itself, a limit an app lifted).
/// Whether anything was forgotten.
fn relax(m: &mut Managed, r: Rect) -> bool {
    let before = (m.learned, m.w.ceiling);
    let e = MATCH_EPS;
    let l = &mut m.learned;
    for (seen, min, soft) in [
        (r.w, &mut l.min.w, &mut l.soft.w),
        (r.h, &mut l.min.h, &mut l.soft.h),
    ] {
        if *min > 0.0 && seen < *min - e {
            *min = 0.0;
        }
        if *soft > 0.0 && seen < *soft - e {
            *soft = 0.0;
        }
    }
    if l.soft == tatami_protocol::Size::default() {
        l.until = None;
    }
    let c = &mut m.w.ceiling;
    for (seen, max, short, short_of) in [
        (r.w, &mut c.max.w, &mut c.short.w, &mut c.short_of.w),
        (r.h, &mut c.max.h, &mut c.short.h, &mut c.short_of.h),
    ] {
        if *max > 0.0 && seen > *max + e {
            *max = 0.0;
        }
        if *short > 0.0 && seen > *short + e {
            *short = 0.0;
            *short_of = 0.0;
        }
    }
    m.w.stubborn = m.learned.min_now();
    (m.learned, m.w.ceiling) != before
}

/// Take in the minimum a refusal showed (`min`, per dimension, 0: none
/// refused there), for a write made from `origin`. See `Learned`.
fn learn_min(l: &mut Learned, min: Size, origin: Rect, now: Instant, old: bool) {
    let mut held = false;
    for (got, from, proven, soft, last) in [
        (min.w, origin.w, &mut l.min.w, &mut l.soft.w, l.last_soft.w),
        (min.h, origin.h, &mut l.min.h, &mut l.soft.h, l.last_soft.h),
    ] {
        if got <= 0.0 {
            continue;
        }
        let moved = (got - from).abs() > MATCH_EPS;
        let again = last > 0.0 && (got - last).abs() <= MATCH_EPS;
        if moved || old || again {
            *proven = got;
            *soft = 0.0;
        } else {
            *soft = got;
            held = true;
        }
    }
    if held {
        l.until = Some(now + STUBBORN_FOR);
    } else if l.soft == Size::default() {
        l.until = None;
    }
}

/// Take in where a window stopped short of the size asked (`short`, per
/// dimension, 0: none) when asked for `want` from `origin`. See `Ceiling`.
fn learn_short(c: &mut crate::window::Ceiling, short: Size, want: Rect, origin: Rect) {
    for (got, asked, from, max, s, s_of) in [
        (
            short.w,
            want.w,
            origin.w,
            &mut c.max.w,
            &mut c.short.w,
            &mut c.short_of.w,
        ),
        (
            short.h,
            want.h,
            origin.h,
            &mut c.max.h,
            &mut c.short.h,
            &mut c.short_of.h,
        ),
    ] {
        if got <= 0.0 {
            continue;
        }
        let moved = (got - from).abs() > MATCH_EPS;
        if (moved && asked - got > SNAP_AT_MOST)
            || (*s > 0.0 && (got - *s).abs() <= MATCH_EPS && (asked - *s_of).abs() > MATCH_EPS)
        {
            // It resized on the write and stopped further short than any
            // grid rounds, or it stopped at the same size for another
            // size asked: a maximum.
            *max = got;
            *s = 0.0;
            *s_of = 0.0;
        } else if *max > 0.0 && (got - *max).abs() <= MATCH_EPS {
            // At its known maximum already.
        } else {
            *s = got;
            *s_of = asked;
        }
    }
}

/// Workspace factory for `WorkspaceModel` callbacks.
fn creator<'a>(
    tree: &'a mut Tree,
    wss: &'a mut SlotMap<WorkspaceId, Workspace>,
    layout: Layout,
) -> impl FnMut(&str, MonitorId) -> WorkspaceId + 'a {
    move |name, m| {
        let root = tree.new_root(layout);
        wss.insert(Workspace::new(name, m, root))
    }
}

/// `r` re-centred inside `area` when its centre is outside, shrunk to fit.
/// A question on the sheet: `text` is typed with the keys the tap
/// captures, Enter runs `command` with the text as its last word, Esc
/// drops it. No dialog: a modal would hold the daemon's main thread, and
/// an activating window would steal focus from the app you are in.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Prompt {
    title: String,
    hint: String,
    text: String,
    command: Vec<String>,
    /// The answer is one word (a workspace's name): space types `-`.
    one_word: bool,
}

/// A line on the overview the highlight can rest on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum OverviewItem {
    Monitor(MonitorId),
    /// A workspace's line: Enter shows it, resting on it peeks.
    Workspace(WorkspaceId),
    Window(WindowId),
    /// A binding listed by a search: the chord in the mode (an index into
    /// `Keymap::modes`, `None` for a direct chord); Enter runs it.
    Key {
        mode: Option<usize>,
        chord: KeyChord,
    },
    /// While a window is being moved: the line that makes a workspace of
    /// the name typed (no workspace has it).
    NewWorkspace,
    /// The chooser's first line: the program stays where it was put.
    Keep,
    /// The chooser's line for a new workspace on this monitor.
    NewOn(MonitorId),
}

/// The question `new_window = "ask"` puts on the sheet after a program's
/// first window was given a workspace of its own: stay, go in beside the
/// windows of another workspace, or take a new one on another monitor.
/// It is about the program's launch, not one window: every window of
/// `app` in `ws` goes where it is sent (Zoom opens two or three at once).
#[derive(Clone, Debug)]
pub(crate) struct Chooser {
    /// `app_key` of the program.
    app: String,
    /// Its name as shown (`zoom.us`).
    label: String,
    /// The workspace made for it.
    ws: WorkspaceId,
    /// That workspace's name, for the first line.
    name: String,
    /// Gone by itself then (`CHOOSER_FOR` after the last key).
    until: Instant,
    /// The program has no window in `ws` any more: gone then unless one
    /// comes back (`CHOOSER_GRACE`).
    grace: Option<Instant>,
}

/// What the chooser's Enter asked for, done on the next `drain` (a key's
/// answer never waits on the platform).
#[derive(Clone, Copy, Debug)]
enum ChooserPick {
    /// In beside the windows of this workspace.
    Into(WorkspaceId),
    /// The program's workspace carried to this monitor.
    NewOn(MonitorId),
}

/// The longest name a monitor can be given, in characters.
const MONITOR_NAME_MAX: usize = 32;

/// A monitor's given name: what the sheet's prompt can type (letters,
/// digits, spaces, `-`, `_`), at most [`MONITOR_NAME_MAX`]. Empty is
/// allowed: it gives the monitor its own name back.
fn check_monitor_name(name: &str) -> Result<(), String> {
    if name.chars().count() > MONITOR_NAME_MAX {
        return Err(format!(
            "a monitor's name is at most {MONITOR_NAME_MAX} characters"
        ));
    }
    if let Some(c) = name
        .chars()
        .find(|c| !(c.is_alphanumeric() || matches!(c, ' ' | '-' | '_')))
    {
        return Err(format!("`{c}` cannot be in a monitor's name"));
    }
    Ok(())
}

/// Letters for the overview's windows: `a`…`z` then `A`…`Z`, less `q`,
/// which closes the highlighted window.
const OVERVIEW_LETTERS: &str = "abcdefghijklmnoprstuvwxyzABCDEFGHIJKLMNOPRSTUVWXYZ";

fn overview_letter(i: usize) -> Option<char> {
    OVERVIEW_LETTERS.chars().nth(i)
}

fn overview_index(c: char) -> Option<usize> {
    OVERVIEW_LETTERS.chars().position(|l| l == c)
}

/// A key row matches when a word of its text (chord, command, mode; `-`
/// and `+` split words too) starts with the query, or the text contains a
/// multi-word query (`workspace 3`). Windows match on any substring; keys
/// are short words, where `g` matching `toggle` is noise.
fn key_text_matches(text: &str, q: &str) -> bool {
    if q.contains(' ') {
        return text.contains(q);
    }
    text.split([' ', '-', '+']).any(|w| w.starts_with(q))
}

fn fit_into(r: Rect, area: &Rect) -> Rect {
    if area.contains(r.center()) {
        return r;
    }
    centered(r, area)
}

/// `r`'s size (shrunk to fit) centred in `area`.
fn centered(r: Rect, area: &Rect) -> Rect {
    let w = r.w.min(area.w);
    let h = r.h.min(area.h);
    Rect::new(
        area.x + (area.w - w) / 2.0,
        area.y + (area.h - h) / 2.0,
        w,
        h,
    )
}

impl<P: Platform> Reactor<P> {
    /// Reads screens/apps/windows from the platform, observes every regular
    /// app, adopts existing windows into workspace trees, un-parks any
    /// stray parked windows, and either lays everything out or, when
    /// `saved` is given, starts the restore session (which lays out once,
    /// so windows never see the interim layout; the caller decides whether
    /// `restore.enabled` applies). Does NOT install the key tap (daemon
    /// does).
    pub fn new(platform: P, config: Config, saved: Option<SavedState>, now: Instant) -> Self {
        Self::new_with(platform, config, saved, now, true)
    }

    /// `launch`: relaunch the saved layout's missing apps. A daemon
    /// adopting a hot-swap manifest passes `false`: the layout is
    /// milliseconds old, so an app not running was just quit.
    pub fn new_with(
        platform: P,
        config: Config,
        saved: Option<SavedState>,
        now: Instant,
        launch: bool,
    ) -> Self {
        let (keymap, _warnings) = config.keymap();
        let keys = KeyState::new(config.general.which_key_delay(), config.general.leader);
        let model = WorkspaceModel::new(model_kind(&config), config.workspaces.names.clone());
        let mut r = Reactor {
            p: platform,
            gaps: gaps_of(&config),
            pad: f64::from(config.layout.accordion_padding),
            master_ratio: f64::from(config.layout.master_ratio),
            attach_master: config.layout.attach == tatami_config::Attach::Master,
            cfg: config,
            keymap,
            keys,
            now,
            tree: Tree::new(),
            wins: SlotMap::with_key(),
            by_handle: HashMap::new(),
            apps: HashMap::new(),
            monitors: SlotMap::with_key(),
            order: Vec::new(),
            model,
            workspaces: SlotMap::with_key(),
            focused_monitor: MonitorId::default(),
            focused: None,
            prev_focused: None,
            pending_focus: None,
            raise_echo: Vec::new(),
            unknown_seen: Vec::new(),
            passed_over: Vec::new(),
            left_alone: Vec::new(),
            live_cache: None,
            overview_stale: false,
            last_raise: None,
            txs: Vec::new(),
            restore: None,
            next_spec: 0,
            key_queue: Vec::new(),
            overlay_pending: None,
            reported_mode: None,
            key_scope: None,
            sheet_step: 0,
            sheet_level: None,
            status: String::new(),
            menu: Vec::new(),
            status_dirty: true,
            enabled: true,
            trusted: true,
            dirty: false,
            flash: None,
            overview: false,
            overview_items: Vec::new(),
            overview_pick: None,
            overview_pick_ws: None,
            overview_pick_move: None,
            overview_moving: None,
            overview_move_asked: None,
            overview_query: None,
            overview_sel: 0,
            overview_open: Vec::new(),
            overview_peek: Vec::new(),
            overview_peek_focus: None,
            overview_peek_raised: false,
            overview_peek_at: None,
            screens_at: None,
            away: Away::default(),
            away_since: None,
            before_away: None,
            settle_until: None,
            screens_held: false,
            polled_locked: None,
            reassert_at: None,
            gone: Vec::new(),
            overview_keep: None,
            overview_help: false,
            help_view: None,
            help_here: None,
            prompt: None,
            chooser: None,
            chooser_pick: None,
            started: now,
            seq: 0,
            monitor_names: BTreeMap::new(),
            info: None,
            info_run: None,
            start_at_login: false,
            desks: Vec::new(),
            desk_since: now,
            profiles: Vec::new(),
            drag: None,
            next_app_scan: now + APP_SCAN_EVERY,
            out: Vec::new(),
            scratch: Vec::new(),
            scratch_ids: Vec::new(),
            one_each_on: false,
            ambiguous_said: Vec::new(),
        };
        let screens = distinct_screens(r.p.screens());
        r.sync_screens(screens);
        r.rescan();
        r.say_ambiguous_names();
        let focus =
            r.p.focused_window()
                .and_then(|h| r.by_handle.get(&h).copied())
                .or_else(|| r.default_focus());
        if let Some(id) = focus {
            r.note_focused(id);
        }
        let was_each = saved.as_ref().is_some_and(|s| s.one_window_each);
        // A layout saved on another desk (state.json from the office, a
        // start at home with no file for home yet): its empty workspaces
        // made by hand are that desk's, kept in its own file, and not
        // made here (`desk_strays`).
        let mut saved = saved;
        if let Some(s) = saved.as_mut()
            && s.desk_id() != r.desk_id()
        {
            let left = restore::drop_desk_strays(s, &r.protected_names());
            if !left.is_empty() {
                tracing::info!(
                    workspaces = %left.join(", "),
                    "start: the layout is another desk's; its empty workspaces made by hand stay with it"
                );
            }
        }
        if !saved.is_some_and(|s| {
            r.restore_inner(
                s,
                if launch {
                    restore::Await::Launch
                } else {
                    restore::Await::Nothing
                },
                false,
                false,
            )
        }) {
            r.relayout_all();
        }
        // One window each, turned on by this start (the last session ran
        // without it, or from before it): the windows already open go one
        // per workspace too. Already on, they stay as they were saved, two
        // put side by side on purpose included.
        r.one_each_on = r.one_each_now();
        let spread = if r.one_each_on && !was_each {
            r.spread_one_each_all("start")
        } else {
            0
        };
        // Nobody is subscribed yet; the first `drain` sets the status.
        r.out.clear();
        r.live_cache = None;
        r.dirty = spread > 0;
        r
    }

    pub fn platform(&mut self) -> &mut P {
        &mut self.p
    }

    /// The config in force (the daemon reads its own sections from it).
    pub fn config(&self) -> &Config {
        &self.cfg
    }

    pub fn trusted(&self) -> bool {
        self.trusted
    }

    /// Whether tatamid starts at login, as the daemon found it; shown in
    /// the menu.
    pub fn set_start_at_login(&mut self, on: bool) {
        if self.start_at_login != on {
            self.start_at_login = on;
            self.status_dirty = true;
        }
    }

    pub fn start_at_login(&self) -> bool {
        self.start_at_login
    }

    /// The saved desks; the daemon lists the files.
    pub fn set_desks(&mut self, desks: Vec<tatami_state::DeskInfo>) {
        if self.desks != desks {
            self.desks = desks;
            self.status_dirty = true;
        }
    }

    /// The named profiles, for the menu; the daemon lists the files.
    pub fn set_profiles(&mut self, names: Vec<String>) {
        if self.profiles != names {
            self.profiles = names;
            self.status_dirty = true;
        }
    }

    /// The desk present now: the id of the connected monitors' set.
    pub fn desk_id(&self) -> String {
        let uuids: Vec<&str> = self
            .monitors
            .values()
            .map(|m| m.info.uuid.as_str())
            .collect();
        tatami_state::desk_id_of(&uuids)
    }

    /// `3 monitors: A, B, C`, left to right.
    pub fn desk_name(&self) -> String {
        let names: Vec<&str> = self
            .order
            .iter()
            .map(|&m| self.monitors[m].info.name.as_str())
            .collect();
        tatami_state::desk_name(&names)
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn focused_monitor(&self) -> MonitorInfo {
        match self.monitors.get(self.focused_monitor) {
            Some(m) => m.info.clone(),
            None => MonitorInfo {
                uuid: String::new(),
                name: String::new(),
                frame: Rect::default(),
                visible: Rect::default(),
                is_main: true,
                builtin: false,
            },
        }
    }

    // ---- entry points ----------------------------------------------------

    pub fn on_platform_event(&mut self, ev: PlatformEvent, now: Instant) -> Vec<Outcome> {
        self.now = now;
        match ev {
            PlatformEvent::AppLaunched(info) => self.on_app_launched(info),
            PlatformEvent::AppTerminated(pid) => self.on_app_terminated(pid),
            PlatformEvent::AppActivated(pid) => {
                // The activated app's own answer first: brought forward to
                // a window on its fullscreen Space, for the third of a
                // second the Space takes to slide in the window server's
                // front window is still the one left behind, and taking
                // that for focus put the next chord on the wrong window.
                let ours = |h: &WindowHandle| self.by_handle.contains_key(h);
                let focused = self
                    .p
                    .app_focused_window(pid)
                    .filter(ours)
                    .or_else(|| self.p.focused_window());
                match focused {
                    Some(h) if self.by_handle.contains_key(&h) => self.on_window_focused(h),
                    _ => {
                        // An app we don't manage (or macOS can't tell us its
                        // window) took focus: an unknown app may have just
                        // appeared, and "where the user is" is the pointer.
                        if !self.apps.contains_key(&pid) {
                            self.rescan_new_apps();
                        }
                        if let Some(m) = self.monitor_under_mouse()
                            && m != self.focused_monitor
                        {
                            self.focused_monitor = m;
                            self.status_dirty = true;
                            self.broadcast_focus();
                        }
                    }
                }
            }
            PlatformEvent::WindowCreated(info) => {
                if !self.by_handle.contains_key(&info.handle) {
                    self.adopt(info, true);
                }
            }
            PlatformEvent::WindowDestroyed(h) => {
                if let Some(id) = self.by_handle.get(&h).copied() {
                    self.forget_window(id);
                }
            }
            PlatformEvent::WindowFocused(h) => self.on_window_focused(h),
            PlatformEvent::WindowMoved(h, r) | PlatformEvent::WindowResized(h, r) => {
                self.on_window_frame(h, r)
            }
            PlatformEvent::WindowMinimized(h, on) => self.on_minimized(h, on),
            PlatformEvent::TitleChanged(h, t) => {
                if let Some(id) = self.by_handle.get(&h).copied() {
                    self.wins[id].w.title = t;
                    if self.focused == Some(id) {
                        self.broadcast_focus();
                    }
                }
            }
            // Away or settling, a screen change is remembered, not acted
            // on: the screens are read once when the session settles.
            PlatformEvent::ScreensChanged if self.session_held() => {
                if !self.screens_held {
                    tracing::info!("session: a screen change while away or settling; held");
                }
                self.screens_held = true;
                if let Some(t) = self.settle_until.as_mut() {
                    *t = (*t).max(self.now + SCREENS_SETTLE);
                }
            }
            PlatformEvent::ScreensChanged => self.screens_at = Some(self.now + SCREENS_SETTLE),
            PlatformEvent::Session(ev) => self.on_session(ev),
            // A menu row may chain commands with a `;` word (`focus-monitor
            // 2 ; workspace 3`); the chain stops at the first failure.
            PlatformEvent::Command(args) => {
                for part in args.split(|a| a == ";") {
                    match Action::parse(part) {
                        Ok(a) => {
                            if let Err(e) = self.run_one(&a) {
                                tracing::warn!(?args, "menu command failed: {e}");
                                break;
                            }
                        }
                        Err(e) => {
                            tracing::warn!(?args, "menu command: {e}");
                            break;
                        }
                    }
                }
            }
            PlatformEvent::TrustChanged(on) => {
                let was = self.trusted;
                self.trusted = on;
                if !on {
                    let ch = self.keys.focus_lost();
                    self.set_overlay(ch);
                } else if !was && self.enabled {
                    // A restore that waited for trust gets its full
                    // timeout from now.
                    let d = self.now + Duration::from_secs(self.cfg.restore.timeout_s);
                    if let Some(s) = self.restore.as_mut() {
                        s.restart_clock(d);
                    }
                    self.rescan();
                    self.relayout_all();
                }
            }
        }
        self.finish()
    }

    /// Runs only the KeyState; queues resulting actions. A keystroke is
    /// waiting on the answer: never touches the platform.
    pub fn on_key(&mut self, raw: RawKeyEvent, now: Instant) -> KeyDisposition {
        // The chooser's own keys; any other puts it away and goes on.
        if self.chooser.is_some()
            && let Some(d) = self.chooser_key(&raw, now)
        {
            return d;
        }
        // The info sheet is something to read: any key puts it away.
        if self.info.is_some()
            && let RawKeyEvent::Down { .. } = raw
        {
            let ch = self.keys.enter_mode(None, now);
            self.set_overlay(ch);
            return KeyDisposition::Swallow;
        }
        if self.prompt.is_some()
            && let RawKeyEvent::Down { keycode, mods, .. } = raw
            && !mods.ctrl
            && !mods.cmd
        {
            return self.prompt_key(keycode, mods, now);
        }
        // Ctrl and cmd chords go on as usual over the overview, but for
        // its own ctrl+n / ctrl+r / ctrl+d (workspaces and monitors),
        // ctrl+p (always open this app here) and ctrl+o (the window alone
        // on a workspace of its own).
        if self.overview
            && let RawKeyEvent::Down { keycode, mods, .. } = raw
            && !mods.cmd
            && (!mods.ctrl
                || (!mods.alt
                    && !mods.shift
                    && matches!(
                        self.p.keyname(keycode),
                        Some(KeyName::Char('n' | 'r' | 'd' | 'p' | 'o'))
                    )))
        {
            return self.overview_key(keycode, mods, now);
        }
        if self.help_view.is_some()
            && let RawKeyEvent::Down { keycode, mods, .. } = raw
            && !mods.ctrl
            && !mods.cmd
            && let Some(d) = self.help_key(keycode, mods, now)
        {
            return d;
        }
        if let RawKeyEvent::Down { keycode, mods, .. } = raw
            && let Some(k) = self.p.keyname(keycode)
            && let Some(d) = self.sheet_key(KeyChord::new(k, key_mods(mods)), now)
        {
            return d;
        }
        let input = match raw {
            RawKeyEvent::Down {
                keycode,
                mods,
                repeat,
            } => match self.p.keyname(keycode) {
                Some(k) => KeyInput::Down {
                    chord: KeyChord::new(k, key_mods(mods)),
                    repeat,
                },
                None => return KeyDisposition::Pass,
            },
            RawKeyEvent::Up { keycode, mods } => match self.p.keyname(keycode) {
                Some(k) => KeyInput::Up(KeyChord::new(k, key_mods(mods))),
                None => return KeyDisposition::Pass,
            },
            RawKeyEvent::Flags { mods } => KeyInput::Flags(key_mods(mods)),
        };
        let d = self
            .keys
            .on_input(&self.keymap, input, now, tatami_config::mode_action);
        // Only our own chords: a key passed through is the user's typing,
        // and a trace log is no place for their passwords.
        if d.swallow {
            tracing::trace!(?raw, actions = ?d.actions, mode = ?self.keys.mode(), "key");
        }
        if d.actions.iter().any(|a| matches!(a, Action::Help)) {
            self.help_sync();
        } else if matches!(raw, RawKeyEvent::Down { .. }) {
            // Here is for the key that opens the help next, no other.
            self.help_here = None;
        }
        self.key_queue
            .extend(d.actions.into_iter().filter(|a| !a.is_mode_change()));
        self.set_overlay(d.overlay);
        if d.swallow {
            KeyDisposition::Swallow
        } else {
            KeyDisposition::Pass
        }
    }

    /// Executes queued key actions and applies pending overlay/status changes.
    pub fn drain(&mut self, now: Instant) -> Vec<Outcome> {
        self.now = now;
        if !self.key_queue.is_empty() {
            // A Tatami key: the user is at an unlocked screen and acting,
            // so whatever the session's notifications said, it is back and
            // settled before the key runs.
            if self.session_held() {
                if self.away.any() {
                    tracing::warn!(away = ?self.away, "session: a key while taken for away; taking it as back");
                    self.away = Away::default();
                }
                tracing::info!("session: a key ends the settling");
                self.settle_until = None;
                self.session_settled();
            }
            self.follow_mouse();
        }
        if let Some(id) = self.overview_pick.take()
            && self.wins.contains_key(id)
        {
            self.focus_by_key(id);
        }
        if let Some(ws) = self.overview_pick_ws.take()
            && self.workspaces.contains_key(ws)
        {
            self.show_ws_by_key(ws);
        }
        if let Some((w, name, follow)) = self.overview_pick_move.take()
            && self.wins.contains_key(w)
            && let Err(e) = self.move_node_named(w, &name, follow)
        {
            self.flash = Some((e, self.now + FLASH_FOR));
            self.status_dirty = true;
        }
        self.chooser_run();
        let mut q = std::mem::take(&mut self.key_queue);
        for a in &q {
            if let Err(e) = self.run_one(a) {
                tracing::info!(action = ?a, "key action failed: {e}");
                self.flash = Some((e, self.now + FLASH_FOR));
                self.status_dirty = true;
            }
        }
        q.clear();
        if self.key_queue.is_empty() {
            self.key_queue = q;
        }
        self.finish()
    }

    /// Parse + run a CLI request. `subscribe` is handled by the daemon.
    pub fn handle_request(&mut self, args: &[String], now: Instant) -> (Response, Vec<Outcome>) {
        self.now = now;
        self.follow_mouse();
        let resp = match Action::parse(args) {
            Err(e) => Response::err(0, e.to_string()),
            Ok(a) => match self.run_one(&a) {
                Ok(Reply {
                    text,
                    data: Some(d),
                }) => Response::with_data(0, text, d),
                Ok(Reply { text, data: None }) => Response::ok(0, text),
                Err(e) => Response::err(0, e),
            },
        };
        (resp, self.finish())
    }

    /// Run actions in order, stopping at the first failure.
    pub fn run_actions(
        &mut self,
        actions: &[Action],
        now: Instant,
    ) -> (Result<String, String>, Vec<Outcome>) {
        self.now = now;
        let mut text = String::new();
        let mut res = Ok(());
        for a in actions {
            match self.run_one(a) {
                Ok(r) => {
                    if !r.text.is_empty() {
                        if !text.is_empty() {
                            text.push('\n');
                        }
                        text.push_str(&r.text);
                    }
                }
                Err(e) => {
                    res = Err(e);
                    break;
                }
            }
        }
        (res.map(|()| text), self.finish())
    }

    /// The hourly sweep (`idle`): echoes nobody will send, and whatever
    /// the platform has not used for a day. Nothing on screen changes.
    pub fn sweep_idle(&mut self, now: Instant) {
        self.now = now;
        self.expire_echoes();
        let managed: Vec<WindowHandle> = self.wins.values().map(|m| m.w.handle).collect();
        self.p.sweep_idle(now, &managed);
    }

    /// Which-key clock, frame-transaction verify, restore deadlines.
    pub fn on_timer(&mut self, now: Instant) -> Vec<Outcome> {
        self.now = now;
        if let Some(ch) = self.keys.tick(now) {
            self.set_overlay(ch);
        }
        self.verify_frames();
        self.expire_restore();
        if now >= self.next_app_scan {
            self.next_app_scan = now + APP_SCAN_EVERY;
            self.rescan_new_apps();
            self.session_poll();
        }
        self.settle_drag();
        if self.screens_at.is_some_and(|t| t <= now) {
            self.screens_at = None;
            self.on_screens_changed();
        }
        if !self.away.any() && self.settle_until.is_some_and(|t| t <= now) {
            self.settle_until = None;
            self.session_settled();
        }
        // Held, it waits: the settle asserts the layout itself.
        if !self.session_held() && self.reassert_at.is_some_and(|t| t <= now) {
            self.reassert_at = None;
            self.reassert("once more, after the apps moved their windows");
        }
        self.expire_stubborn();
        if self.overview_peek_at.is_some_and(|t| t <= now) {
            self.overview_peek_at = None;
            self.overview_peek();
        }
        self.chooser_tick();
        if self.flash.as_ref().is_some_and(|(_, until)| *until <= now) {
            self.flash = None;
            self.status_dirty = true;
        }
        if let Some(i) = self.info.as_mut() {
            if self
                .info_run
                .is_some_and(|t| now.saturating_duration_since(t) >= INFO_LOST)
            {
                tracing::warn!("info: no answer from the command; asking again");
                self.info_run = None;
                i.next = Some(now);
            }
            if i.next.is_some_and(|t| t <= now) {
                i.next = None;
                self.info_run_command(now);
            }
        }
        self.finish()
    }

    /// `info`: open the sheet and ask the daemon to run the command, or
    /// close it if it is open.
    pub(super) fn info_toggle(&mut self) -> Result<(), String> {
        if self.info.is_some() {
            let ch = self.keys.enter_mode(None, self.now);
            self.set_overlay(ch);
            return Ok(());
        }
        if self.cfg.info.command.trim().is_empty() {
            return Err("info: no command; set `command` under [info] in the config".to_string());
        }
        self.overview = false;
        self.prompt = None;
        self.info = Some(InfoSheet {
            rows: Vec::new(),
            answered: false,
            history: info::History::default(),
            next: None,
        });
        self.info_run_command(self.now);
        let ch = self.keys.pin();
        self.set_overlay(ch);
        self.set_overlay(OverlayChange::Show(Level::Top));
        Ok(())
    }

    /// Ask the daemon to run the info command, unless a run is already
    /// out (its answer will do): one run at a time, however often the
    /// sheet is opened or however slow the command is.
    fn info_run_command(&mut self, now: Instant) {
        if self
            .info_run
            .is_none_or(|t| now.saturating_duration_since(t) >= INFO_LOST)
        {
            self.info_run = Some(now);
            let cmd = self.cfg.info.command.trim().to_string();
            self.out.push(Outcome::Info(cmd));
        }
    }

    /// The info command's output: one row per line, `label<TAB>value`
    /// (`info::parse`). Shown if the sheet is still open; the next run is
    /// due `refresh_ms` after this one started, but never sooner than
    /// `INFO_REST` from now.
    pub fn set_info_text(&mut self, text: &str, now: Instant) -> Vec<Outcome> {
        self.now = now;
        let started = self.info_run.take().unwrap_or(now);
        let every = self.cfg.info.refresh_ms;
        if let Some(i) = self.info.as_mut() {
            i.rows = info::parse(text);
            i.answered = true;
            i.history.record(&i.rows, now);
            i.next =
                (every > 0).then(|| (started + Duration::from_millis(every)).max(now + INFO_REST));
            self.set_overlay(OverlayChange::Show(Level::Top));
        }
        self.finish()
    }

    fn info_content(&self, info: &InfoSheet) -> OverlayContent {
        let mut view = info::view(&info.rows, &info.history);
        let rows: Vec<(String, String)> = if info.rows.is_empty() {
            let say = if info.answered {
                "the command printed nothing"
            } else {
                "…"
            };
            view.plain = vec![(String::new(), say.to_string())];
            view.plain.clone()
        } else {
            info.rows
                .iter()
                .map(|r| (r.label.clone(), r.value.clone()))
                .collect()
        };
        OverlayContent {
            title: "info".into(),
            exit_hint: "any key  close".into(),
            rows: rows
                .into_iter()
                .map(|(key, desc)| OverlayRow {
                    dim: false,
                    key,
                    desc,
                    prefix: false,
                    command: Vec::new(),
                })
                .collect(),
            columns: Some(1),
            max_desc: Some(100),
            list: true,
            info: Some(view),
            line: None,
        }
    }

    /// Whether a frame transaction is still being verified.
    pub fn tx_pending(&self) -> bool {
        !self.txs.is_empty()
    }

    pub fn next_due(&self) -> Option<Instant> {
        let tx = self.txs.iter().map(|t| t.deadline).min();
        // No restore clock without trust (`expire_restore` would not act
        // on it, and a due-but-ignored deadline would spin the timer).
        let rs = self
            .restore
            .as_ref()
            .filter(|_| self.trusted)
            .and_then(|s| s.next_deadline());
        let fl = self.flash.as_ref().map(|(_, t)| *t);
        let dr = self.drag.map(|(_, t, _)| t);
        let pk = self.overview_peek_at;
        // While the sheet is open: its next run, or giving up on the one out.
        let info = self.info.as_ref().and_then(|i| {
            let lost = self.info_run.map(|t| t + INFO_LOST);
            i.next.into_iter().chain(lost).min()
        });
        [
            self.keys.due(),
            tx,
            rs,
            fl,
            dr,
            pk,
            info,
            self.screens_at,
            self.chooser_due(),
            self.settle_until.filter(|_| !self.away.any()),
            self.reassert_at.filter(|_| !self.session_held()),
            self.wins.values().filter_map(|m| m.learned.until).min(),
            Some(self.next_app_scan),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// Rebuild keymap/KeyState, gaps, relayout all.
    pub fn reload_config(&mut self, config: Config, now: Instant) -> Vec<Outcome> {
        self.now = now;
        let (km, _warnings) = config.keymap();
        self.keymap = km;
        self.key_scope = None;
        self.keys
            .reconfigure(config.general.which_key_delay(), config.general.leader);
        if let Some(m) = self.keys.mode()
            && !self.keymap.has_mode(m)
        {
            let ch = self.keys.enter_mode(None, now);
            self.set_overlay(ch);
        }
        if model_kind(&config) != self.model.kind() {
            tracing::warn!("workspaces.model changes take effect on restart");
        }
        self.model.set_names(config.workspaces.names.clone());
        self.gaps = gaps_of(&config);
        self.pad = f64::from(config.layout.accordion_padding);
        self.master_ratio = f64::from(config.layout.master_ratio);
        self.attach_master = config.layout.attach == tatami_config::Attach::Master;
        self.cfg = config;
        // Takes effect for the next window; nothing is spread on a reload
        // (`spread-workspaces` does that on purpose).
        self.one_each_on = self.one_each_now();
        self.say_ambiguous_names();
        self.resolve_forced();
        self.relayout_all();
        self.status_dirty = true;
        self.finish()
    }

    /// After a failed handover: whatever the other daemon moved before
    /// it gave up, put back.
    pub fn resume(&mut self, now: Instant) -> Vec<Outcome> {
        self.now = now;
        self.rescan();
        self.relayout_all();
        self.finish()
    }

    /// Un-park everything, hide overlay/status.
    pub fn shutdown(&mut self) -> Vec<Outcome> {
        self.unpark_all();
        let mon = self.focused_monitor();
        self.p.show_overlay(None, &mon);
        self.p.set_status("");
        self.status.clear();
        std::mem::take(&mut self.out)
    }

    /// Say `msg` in the status for `for_` (a config that did not load:
    /// on X11 the daemon is the session, and its log is not where anyone
    /// looks when their keys stop doing what they say).
    pub fn flash(&mut self, msg: String, now: Instant, for_: Duration) {
        self.flash = Some((msg, now + for_));
        self.status_dirty = true;
    }

    /// `off`: un-park all and stop managing (events are still tracked);
    /// `on`: re-adopt and relayout.
    pub fn set_enabled(&mut self, on: bool) {
        if on == self.enabled {
            return;
        }
        if on {
            self.enabled = true;
            self.rescan();
            self.relayout_all();
        } else {
            self.unpark_all();
            self.txs.clear();
            self.enabled = false;
        }
        self.status_dirty = true;
    }

    // ---- bookkeeping -------------------------------------------------------

    fn set_overlay(&mut self, ch: OverlayChange) {
        if ch != OverlayChange::Keep {
            self.overlay_pending = Some(ch);
        }
    }

    fn emit(&mut self, ev: IpcEvent) {
        self.out.push(Outcome::Broadcast(ev));
    }

    /// Apply deferred overlay/status/mode changes and hand back outcomes.
    fn finish(&mut self) -> Vec<Outcome> {
        self.live_cache = None;
        // Only a close the user asked for puts a window here: the one
        // call whose `NoWindow` means what it says.
        while let Some(id) = self.gone.pop() {
            if let Some(m) = self.wins.get(id) {
                tracing::info!(app = %m.w.app_label(), window = ?m.w.handle, "window no longer exists; forgetting it");
                self.forget_window(id);
            }
        }
        self.overview_refresh();
        if let Some(ch) = self.overlay_pending.take() {
            self.apply_overlay(ch);
        }
        self.chooser_check();
        if self.keys.mode() != self.reported_mode.as_deref() {
            self.reported_mode = self.keys.mode().map(str::to_string);
            let mode = self.reported_mode.clone();
            self.emit(IpcEvent::ModeChanged { mode });
            self.status_dirty = true;
        }
        if self.status_dirty {
            self.status_dirty = false;
            let text = self.status_text();
            if text != self.status {
                self.p.set_status(&text);
                self.status = text;
            }
            let menu = self.menu_items();
            if menu != self.menu {
                self.p.set_menu(&menu);
                self.menu = menu;
            }
        }
        self.sync_key_scope();
        if std::mem::take(&mut self.dirty) {
            self.out.push(Outcome::Dirty);
        }
        std::mem::take(&mut self.out)
    }

    /// Tell the platform which keys to deliver, when that changed: every
    /// key while something has the keyboard (a swallowing mode, the
    /// overview, a prompt, a pinned sheet), otherwise only bound chords.
    fn sync_key_scope(&mut self) {
        let mode = self.keys.mode();
        let passthrough = mode.is_some_and(|m| self.keymap.is_passthrough(m));
        // The chooser is drawn on the overview's sheet but takes only its
        // own keys: the rest are the user's typing (`chooser_key`).
        let chooser = self.chooser.is_some() && self.overview;
        let all = self.prompt.is_some()
            || (self.overview && !chooser)
            || (mode.is_some() && !passthrough)
            || (mode.is_none() && self.keys.pinned());
        // While the leader's sheet is up its step keys are wanted too:
        // keys the keymap leaves unbound, grabbed only then.
        let steps = !all && !chooser && mode.is_none() && self.keys.sheet_visible();
        if self.key_scope.as_ref().is_some_and(|(a, c, s, m)| {
            *a == all && *c == chooser && *s == steps && m.as_deref() == mode
        }) {
            return;
        }
        let leader = self.keys.leader();
        let scope = if all {
            KeyScope::All
        } else if chooser {
            let mut chords: Vec<KeyChord> = self
                .keymap
                .direct()
                .iter()
                .map(|(c, _)| *c)
                .filter(|c| c.mods.contains(leader))
                .collect();
            for k in [
                KeyName::Up,
                KeyName::Down,
                KeyName::Tab,
                KeyName::Enter,
                KeyName::Escape,
            ] {
                chords.push(KeyChord::new(k, tatami_keymap::Mods::NONE));
            }
            chords.push(KeyChord::new(KeyName::Tab, tatami_keymap::Mods::SHIFT));
            KeyScope::Chords(chords)
        } else if let Some(mm) = mode.and_then(|m| self.keymap.mode(m)) {
            // A mode key answers with or without the leader still held.
            let mut chords = Vec::with_capacity(2 * mm.len());
            for (c, _) in mm.iter() {
                chords.push(*c);
                chords.push(KeyChord::new(
                    c.key,
                    if c.mods.contains(leader) {
                        c.mods.without(leader)
                    } else {
                        c.mods.union(leader)
                    },
                ));
            }
            KeyScope::Chords(chords)
        } else {
            let mut chords: Vec<KeyChord> = self
                .keymap
                .direct()
                .iter()
                .map(|(c, _)| *c)
                .filter(|c| c.mods.contains(leader))
                .collect();
            if steps
                && let Some((next, prev)) = tatami_help::line::step_keys(&self.keymap, &Level::Top)
            {
                chords.extend([next, prev]);
            }
            KeyScope::Chords(chords)
        };
        self.key_scope = Some((all, chooser, steps, mode.map(str::to_string)));
        self.p.set_key_scope(&scope, leader);
    }

    /// The status item's menu: every monitor's workspaces (the visible one
    /// checked, the focused monitor marked), then the service actions.
    fn menu_items(&self) -> Vec<MenuItem> {
        let mut rows = Vec::new();
        let mut mons: Vec<(MonitorId, &MonitorInfo)> =
            self.monitors.iter().map(|(id, m)| (id, &m.info)).collect();
        mons.sort_by(|a, b| a.1.frame.x.total_cmp(&b.1.frame.x));
        for (id, info) in mons {
            let mark = if id == self.focused_monitor {
                " ◆"
            } else {
                ""
            };
            let label = self.monitor_names.get(&info.uuid).unwrap_or(&info.name);
            rows.push(MenuItem::header(format!("{label}{mark}")));
            // The row switches the monitor it is listed under, not the
            // focused one: the menu bar is on one monitor and the pointer
            // sits there while the menu is open. Its index is the one
            // `focus-monitor N` and `list-monitors` use.
            let idx = self
                .order
                .iter()
                .position(|&m| m == id)
                .map_or(1, |i| i + 1)
                .to_string();
            let visible = self.model.visible_on(id);
            for ws in self.model.workspaces_on(id) {
                let Some(name) = self.model.name_of(ws) else {
                    continue;
                };
                let n = self.ws_windows(ws).len();
                let title = if n == 1 {
                    format!("{name}  (1 window)")
                } else {
                    format!("{name}  ({n} windows)")
                };
                let mut item =
                    MenuItem::action(title, &["focus-monitor", &idx, ";", "workspace", name]);
                item.checked = visible == Some(ws);
                item.indent = 1;
                rows.push(item);
            }
        }
        // On the monitor under the pointer, which is the one the menu
        // opened on; the name is asked on the sheet.
        rows.push(MenuItem::action("New workspace…", &["workspace-new"]));
        rows.push(MenuItem::action("Rename workspace…", &["rename-workspace"]));
        rows.push(MenuItem::separator());
        // Profiles: the named layouts the user saved. Desks (one layout
        // per set of monitors) switch by themselves and are not listed; a
        // dock that lit its monitors one by one once filled this menu
        // with sets that never existed.
        rows.push(MenuItem::header("Profiles"));
        let (auto, named): (Vec<&String>, Vec<&String>) =
            self.profiles.iter().partition(|n| tatami_state::is_auto(n));
        for name in &named {
            let mut item = MenuItem::action(name.to_string(), &["profile", "restore", name]);
            item.indent = 1;
            rows.push(item);
        }
        // The ones saved on their own, by time, in a submenu of their
        // own so eight of them do not crowd out the ones you named.
        if !auto.is_empty() {
            let mut sub = MenuItem::header("Automatic");
            sub.indent = 1;
            sub.children = auto
                .iter()
                .map(|n| {
                    let label = tatami_state::auto_label(n).unwrap_or_else(|| n.to_string());
                    MenuItem::action(label, &["profile", "restore", n])
                })
                .collect();
            rows.push(sub);
        }
        rows.push(MenuItem::action("Save profile…", &["profile", "save-as"]));
        if !named.is_empty() {
            let mut del = MenuItem::header("Delete profile");
            del.children = named
                .iter()
                .map(|n| MenuItem::action(n.to_string(), &["profile", "delete", n]))
                .collect();
            rows.push(del);
        }
        rows.push(MenuItem::separator());
        if let Some(m) = self.keys.mode() {
            rows.push(MenuItem::action(
                format!("Leave {m} mode"),
                &["mode", "normal"],
            ));
        }
        rows.push(MenuItem::action("Show keys", &["help"]));
        rows.push(MenuItem::action("Balance sizes", &["balance-sizes"]));
        rows.push(MenuItem::action(
            "Flatten workspace",
            &["flatten-workspace-tree"],
        ));
        let mut en = MenuItem::action("Tiling enabled", &["enable", "toggle"]);
        en.checked = self.enabled;
        rows.push(en);
        rows.push(MenuItem::separator());
        rows.push(MenuItem::action("Reload config", &["reload-config"]));
        rows.push(MenuItem::action("Edit config…", &["edit-config"]));
        rows.push(MenuItem::separator());
        let mut login = MenuItem::action("Start at login", &["start-at-login", "toggle"]);
        login.checked = self.start_at_login;
        rows.push(login);
        rows.push(MenuItem::action(
            "Hot-swap to the installed build",
            &["hot-swap"],
        ));
        rows.push(MenuItem::action("Quit tatami", &["quit"]));
        rows
    }

    fn status_text(&self) -> String {
        let ws = self
            .model
            .visible_on(self.focused_monitor)
            .and_then(|w| self.model.name_of(w))
            .unwrap_or("");
        let mut s = format!("[{ws}]");
        if let Some(m) = self.keys.mode() {
            s.push(' ');
            s.push_str(&m.to_uppercase());
        }
        if let Some(r) = &self.restore {
            s.push_str(&format!(" restore {}/{}", r.pending(), r.total));
        }
        if !self.enabled {
            s.push_str(" off");
        }
        if let Some((msg, _)) = &self.flash {
            s.push_str(" · ");
            s.push_str(msg);
        }
        s
    }

    fn leader_words(&self) -> String {
        let mut s = String::new();
        mods_words(self.keys.leader(), &mut s);
        s
    }

    /// A key while the overview is up: an outline, walked with the arrows.
    /// `↑`/`↓` move the highlight over monitor headers, workspaces and
    /// windows, `→` shows the highlighted monitor's windows and `←` hides
    /// them (from a workspace or window too), Enter shows the workspace or
    /// focuses the window (or toggles the monitor); a letter picks its
    /// window directly, `1`-`9` expand monitor N. `ctrl+n` (or `+`) makes a
    /// workspace on the highlighted monitor, `ctrl+r` (`=`) renames the
    /// highlighted monitor or workspace (or the window's) and `ctrl+d`
    /// (`-`) deletes the workspace when empty; `⇧Enter` on a window
    /// moves it to a workspace picked by name (`overview_move_key`). `/`
    /// (or space) starts a search over every monitor and over the keymap;
    /// typing filters, Backspace edits, Enter on a key row runs that
    /// binding. Esc closes; any other key closes it and goes on as a
    /// normal key.
    fn overview_key(&mut self, keycode: u16, mods: Mods, now: Instant) -> KeyDisposition {
        if self.overview_moving.is_some() {
            return self.overview_move_key(keycode, mods, now);
        }
        let key = self.p.keyname(keycode);
        let close = |r: &mut Self| {
            let ch = r.keys.enter_mode(None, now);
            r.set_overlay(ch);
        };
        let redraw = |r: &mut Self| r.overview_redraw();
        let rebuild = |r: &mut Self, keep: Option<OverviewItem>| r.overview_rebuild(keep);
        let current = self.overview_items.get(self.overview_sel).copied();
        let on_window = match current {
            Some(OverviewItem::Window(w)) if mods.shift => Some(w),
            _ => None,
        };
        // The workspace a rename or delete acts on: the highlighted one, or
        // the highlighted window's.
        let on_ws = match current {
            Some(OverviewItem::Workspace(ws)) => Some(ws),
            Some(OverviewItem::Window(w)) => self.wins.get(w).map(|m| m.ws),
            _ => None,
        };
        let searching = self.overview_query.is_some();
        let Some(key) = key else {
            if searching {
                return KeyDisposition::Swallow;
            }
            close(self);
            return KeyDisposition::Pass;
        };
        // The leader's help chord opens the help on the overview's keys.
        let chord = KeyChord::new(key, key_mods(mods));
        if self.is_help_chord(&chord) {
            self.help_from(tatami_help::Place::Overview, chord, now);
            return KeyDisposition::Swallow;
        }
        let highlighted_window = matches!(current, Some(OverviewItem::Window(_)));
        // What the key does comes from the table the `?` list prints
        // (`tatami_help::tables::OVERVIEW_TRIGGERS`): the two cannot
        // disagree.
        match overview_act(key, key_mods(mods), searching, highlighted_window) {
            OverviewAct::Close => {
                close(self);
                KeyDisposition::Swallow
            }
            // `q` (no window gets that letter) or shift+⌫ closes the
            // highlighted window; shift acts on it as the chords do on the
            // focused one: ←/→ send it to the monitor beside, Enter moves
            // it to a workspace picked by name.
            OverviewAct::CloseWindow => {
                if let Some(OverviewItem::Window(w)) = current {
                    self.overview_close(w);
                }
                KeyDisposition::Swallow
            }
            OverviewAct::SendMonitor => {
                if let Some(w) = on_window {
                    let step = if key == KeyName::Right { 1 } else { -1 };
                    self.overview_send_monitor(w, step);
                }
                KeyDisposition::Swallow
            }
            OverviewAct::MoveToWorkspace => {
                self.overview_moving = on_window;
                self.overview_query = Some(String::new());
                let here = on_window
                    .and_then(|w| self.wins.get(w))
                    .map(|m| OverviewItem::Workspace(m.ws));
                rebuild(self, here);
                KeyDisposition::Swallow
            }
            // ctrl+n a new workspace on the highlighted monitor (named on
            // the sheet), ctrl+r renames the highlighted line (a monitor,
            // a workspace, or a window's workspace), ctrl+d deletes the
            // workspace when empty. Ctrl, because every plain letter but
            // `q` picks a window wherever the highlight is, and while
            // searching it is text. `+`, `=` and `-` (1.11.0) do the same
            // outside a search.
            OverviewAct::NewWorkspace => {
                self.overview_ws_new(current);
                KeyDisposition::Swallow
            }
            OverviewAct::Rename => {
                self.overview_rename(current, on_ws);
                KeyDisposition::Swallow
            }
            OverviewAct::Delete => {
                self.overview_ws_delete(on_ws);
                KeyDisposition::Swallow
            }
            // ctrl+p pins the highlighted window's app to its workspace:
            // the same rule `tatami rule add` writes, without an app id or
            // the config file.
            OverviewAct::Pin => {
                self.overview_pin(current);
                KeyDisposition::Swallow
            }
            // ctrl+o: the highlighted window alone on a workspace of its
            // app's name, as alt+shift+w does for the focused one; the
            // list stays, the highlight on the window where it went.
            OverviewAct::OwnWorkspace => {
                let said = match current {
                    Some(OverviewItem::Window(w)) if self.wins.contains_key(w) => {
                        self.move_to_own_ws(w, false).err()
                    }
                    _ => Some("ctrl+o: highlight a window first".to_string()),
                };
                if let Some(msg) = said {
                    self.flash = Some((msg, self.now + FLASH_FOR));
                    self.status_dirty = true;
                }
                KeyDisposition::Swallow
            }
            OverviewAct::Expand => {
                let m = match current {
                    Some(OverviewItem::Monitor(m)) => Some(m),
                    Some(OverviewItem::Workspace(ws)) => Some(self.ws_monitor(ws)),
                    _ => None,
                };
                if let Some(m) = m
                    && !self.overview_open.contains(&m)
                {
                    self.overview_open.push(m);
                    rebuild(self, current);
                }
                KeyDisposition::Swallow
            }
            OverviewAct::Collapse => {
                let m = match current {
                    Some(OverviewItem::Monitor(m)) => Some(m),
                    Some(OverviewItem::Workspace(ws)) => Some(self.ws_monitor(ws)),
                    Some(OverviewItem::Window(w)) => Some(self.ws_monitor(self.wins[w].ws)),
                    Some(
                        OverviewItem::Key { .. }
                        | OverviewItem::NewWorkspace
                        | OverviewItem::Keep
                        | OverviewItem::NewOn(_),
                    )
                    | None => None,
                };
                if let Some(m) = m {
                    self.overview_open.retain(|&o| o != m);
                    rebuild(self, Some(OverviewItem::Monitor(m)));
                }
                KeyDisposition::Swallow
            }
            OverviewAct::OpenMonitor => {
                let n = match key {
                    KeyName::Char(d) => (d as usize).saturating_sub('1' as usize),
                    _ => 0,
                };
                if let Some(&m) = self.monitors_left_to_right().get(n) {
                    if !self.overview_open.contains(&m) {
                        self.overview_open.push(m);
                    }
                    rebuild(self, Some(OverviewItem::Monitor(m)));
                }
                KeyDisposition::Swallow
            }
            // Letters mode. `?` shows the keys; the sheet is otherwise a
            // list, not a legend.
            OverviewAct::ToggleKeys => {
                self.overview_help = !self.overview_help;
                redraw(self);
                KeyDisposition::Swallow
            }
            OverviewAct::Search => {
                self.overview_query = Some(String::new());
                rebuild(self, None);
                KeyDisposition::Swallow
            }
            OverviewAct::Pick => {
                let picked = match key {
                    KeyName::Char(c) => overview_index(c).and_then(|i| {
                        self.overview_items
                            .iter()
                            .filter_map(|it| match it {
                                OverviewItem::Window(w) => Some(*w),
                                _ => None,
                            })
                            .nth(i)
                    }),
                    _ => None,
                };
                if let Some(id) = picked {
                    self.overview_keep = Some(self.ws_monitor(self.wins[id].ws));
                }
                close(self);
                match picked {
                    Some(id) => {
                        self.overview_pick = Some(id);
                        KeyDisposition::Swallow
                    }
                    None => KeyDisposition::Pass,
                }
            }
            // Either mode: ↑/↓ move the highlight, Enter acts on it.
            OverviewAct::Go => {
                match current {
                    Some(OverviewItem::Window(w)) => {
                        self.overview_keep = Some(self.ws_monitor(self.wins[w].ws));
                        close(self);
                        self.overview_pick = Some(w);
                    }
                    Some(OverviewItem::Workspace(ws)) => {
                        self.overview_keep = Some(self.ws_monitor(ws));
                        close(self);
                        self.overview_pick_ws = Some(ws);
                    }
                    Some(OverviewItem::Monitor(m)) => {
                        if self.overview_open.contains(&m) {
                            self.overview_open.retain(|&o| o != m);
                        } else {
                            self.overview_open.push(m);
                        }
                        rebuild(self, current);
                    }
                    // The binding runs as if its chord had been pressed:
                    // the queue takes the whole list, mode changes
                    // included, and `drain` runs it after the sheet is gone.
                    Some(OverviewItem::Key { mode, chord }) => {
                        let actions = self.overview_binding(mode, &chord);
                        close(self);
                        self.key_queue.extend(actions);
                    }
                    // Only listed while a window is being moved, or by
                    // the chooser (its own keys answer there).
                    Some(
                        OverviewItem::NewWorkspace | OverviewItem::Keep | OverviewItem::NewOn(_),
                    )
                    | None => close(self),
                }
                KeyDisposition::Swallow
            }
            OverviewAct::Edit => {
                if self.overview_query.as_mut().and_then(String::pop).is_none() {
                    self.overview_query = None;
                }
                rebuild(self, None);
                if self.overview_query.is_none() {
                    self.overview_sel = self.overview_focused_index();
                    redraw(self);
                }
                KeyDisposition::Swallow
            }
            OverviewAct::Down => {
                self.overview_step(1);
                KeyDisposition::Swallow
            }
            OverviewAct::Up => {
                self.overview_step(-1);
                KeyDisposition::Swallow
            }
            OverviewAct::Text => {
                let c = match key {
                    KeyName::Char(c) if mods.shift => c.to_ascii_uppercase(),
                    KeyName::Char(c) => c,
                    _ => ' ',
                };
                if let Some(q) = self.overview_query.as_mut() {
                    q.push(c);
                }
                rebuild(self, None);
                KeyDisposition::Swallow
            }
            OverviewAct::Ignore => KeyDisposition::Swallow,
            OverviewAct::Leave => {
                close(self);
                KeyDisposition::Pass
            }
        }
    }

    /// A new workspace on the monitor of the overview's highlighted line;
    /// the sheet then asks its name.
    fn overview_ws_new(&mut self, current: Option<OverviewItem>) {
        let m = self.overview_item_monitor(current);
        self.overview_leave();
        if let Err(e) = self.workspace_new(m, None) {
            self.flash = Some((e, self.now + FLASH_FOR));
            self.status_dirty = true;
        }
    }

    /// Ask a new name for the highlighted line on the sheet: a monitor's
    /// header names the monitor, else `ws` (the workspace or the window's).
    fn overview_rename(&mut self, current: Option<OverviewItem>, ws: Option<WorkspaceId>) {
        if let Some(OverviewItem::Monitor(m)) = current {
            self.overview_leave();
            self.monitor_rename_prompt(m);
        } else if let Some(ws) = ws {
            self.overview_leave();
            self.rename_prompt(ws);
        }
    }

    /// `ctrl+p` on the overview: from now on the highlighted window's app
    /// opens its new windows on the workspace that window is on. The
    /// daemon writes the rule into the config (`Outcome::Rule`) and the
    /// reload puts it in force; what it says is flashed. The app is named
    /// by its plain name (`chrome` for Google Chrome, as `app_workspace`
    /// names its workspaces), or by its id when the name has no word in
    /// it. The list stays open: several can be pinned in a row.
    fn overview_pin(&mut self, current: Option<OverviewItem>) {
        let say = |r: &mut Self, msg: String| {
            r.flash = Some((msg, r.now + FLASH_FOR));
            r.status_dirty = true;
        };
        let Some(OverviewItem::Window(w)) = current else {
            say(self, "ctrl+p: highlight a window first".to_string());
            return;
        };
        let Some(m) = self.wins.get(w) else { return };
        let (app, bundle) = (m.w.app_name.clone(), m.w.bundle_id.clone());
        let ws = self.ws_name(m.ws).to_string();
        let base = app_ws_base(&app);
        let name = if tatami_config::app_matches(&base, bundle.as_deref(), &app) {
            base
        } else if let Some(b) = bundle {
            b
        } else {
            say(self, format!("ctrl+p: {app} has no name a rule can use"));
            return;
        };
        let spec = tatami_config::rules::RuleSpec {
            workspace: (tatami_config::app_workspace_name(&name) != ws).then(|| ws.clone()),
            app: name,
            follow: false,
        };
        tracing::info!(app = %spec.app, workspace = %ws, "overview: pin the app to its workspace");
        say(self, format!("{}: new windows open on {ws}", spec.app));
        self.out.push(Outcome::Rule(spec));
    }

    /// Delete `ws` if it may go (empty, not its monitor's only one); the
    /// refusal is flashed in the menu bar and the list stays.
    fn overview_ws_delete(&mut self, ws: Option<WorkspaceId>) {
        let Some(ws) = ws else { return };
        let m = self.ws_monitor(ws);
        match self.workspace_delete(ws) {
            Ok(_) => self.overview_rebuild(Some(OverviewItem::Monitor(m))),
            Err(e) => {
                self.flash = Some((e, self.now + FLASH_FOR));
                self.status_dirty = true;
            }
        }
    }

    /// Move the highlight `by` lines, wrapping.
    fn overview_step(&mut self, by: isize) {
        let n = self.overview_items.len() as isize;
        if n > 0 {
            self.overview_sel = (self.overview_sel as isize + by).rem_euclid(n) as usize;
        }
        self.overview_redraw();
    }

    /// The monitor an overview line belongs to (the focused one for a key
    /// row or nothing).
    fn overview_item_monitor(&self, item: Option<OverviewItem>) -> MonitorId {
        match item {
            Some(OverviewItem::Monitor(m)) => m,
            Some(OverviewItem::Workspace(ws)) => self.ws_monitor(ws),
            Some(OverviewItem::Window(w)) => self
                .wins
                .get(w)
                .map_or(self.focused_monitor, |m| self.ws_monitor(m.ws)),
            Some(OverviewItem::NewWorkspace) => self
                .overview_moving
                .and_then(|w| self.wins.get(w))
                .map_or(self.focused_monitor, |m| self.ws_monitor(m.ws)),
            Some(OverviewItem::NewOn(m)) => m,
            Some(OverviewItem::Key { .. } | OverviewItem::Keep) | None => self.focused_monitor,
        }
    }

    /// Put the overview away for the sheet to ask something (a name):
    /// peeks undone, nothing picked.
    fn overview_leave(&mut self) {
        self.overview_unpeek(None);
        self.overview = false;
        self.overview_peek_at = None;
        self.overview_keep = None;
        self.overview_moving = None;
        self.overview_move_asked = None;
        self.overview_query = None;
    }

    /// A key while a window is being moved (`⇧Enter` on the outline, or
    /// `alt+shift+m`): the list is the workspaces, typing narrows them by
    /// name, ↑/↓ pick, Enter moves the window to the highlighted one. A
    /// name no workspace has heads the list as a line of its own, so
    /// Enter on what you typed makes that workspace (kept, on the
    /// window's monitor) and moves the window there. From the outline
    /// the window goes without you and Esc goes back to the outline;
    /// asked for by the command, the sheet goes away, you go along when
    /// it says so, and Esc cancels.
    fn overview_move_key(&mut self, keycode: u16, mods: Mods, now: Instant) -> KeyDisposition {
        let Some(w) = self.overview_moving else {
            return KeyDisposition::Swallow;
        };
        let asked = self.overview_move_asked;
        let close = |r: &mut Self| {
            r.overview_moving = None;
            r.overview_move_asked = None;
            r.overview_query = None;
            let ch = r.keys.enter_mode(None, now);
            r.set_overlay(ch);
        };
        if !self.wins.contains_key(w) {
            if asked.is_some() {
                close(self);
            } else {
                self.overview_moving = None;
                self.overview_query = None;
                self.overview_rebuild(None);
            }
            return KeyDisposition::Swallow;
        }
        let typed = |r: &Self| r.overview_query.as_deref().unwrap_or("").trim().to_string();
        match self.p.keyname(keycode) {
            Some(KeyName::Escape) if asked.is_some() => close(self),
            Some(KeyName::Escape) => {
                self.overview_moving = None;
                self.overview_query = None;
                self.overview_rebuild(Some(OverviewItem::Window(w)));
            }
            Some(KeyName::Enter) => {
                let text = typed(self);
                let current = self.overview_items.get(self.overview_sel).copied();
                let name = match current {
                    Some(OverviewItem::Workspace(ws)) => Ok(self.ws_name(ws).to_string()),
                    _ if !text.is_empty() => {
                        tatami_protocol::check_workspace_name(&text).map(|()| text)
                    }
                    _ => Err("no workspace to move it to".to_string()),
                };
                match (name, asked) {
                    // The move runs in `drain`, after the sheet is gone.
                    (Ok(name), Some(follow)) => {
                        close(self);
                        self.overview_pick_move = Some((w, name, follow));
                    }
                    (Ok(name), None) => {
                        let m = self.ws_monitor(self.wins[w].ws);
                        let to = match self.model.find(&name) {
                            Some(ws) => Ok(ws),
                            None => self.new_ws(m, &name, true),
                        };
                        match to {
                            Ok(ws) => {
                                self.overview_moving = None;
                                self.overview_query = None;
                                self.overview_send(w, ws);
                            }
                            Err(e) => {
                                self.flash = Some((e, self.now + FLASH_FOR));
                                self.status_dirty = true;
                            }
                        }
                    }
                    // Why is on the list already; the menu bar says it too.
                    (Err(e), _) => {
                        self.flash = Some((e, self.now + FLASH_FOR));
                        self.status_dirty = true;
                    }
                }
            }
            Some(KeyName::Down) | Some(KeyName::Tab) if !mods.shift => self.overview_step(1),
            Some(KeyName::Up) | Some(KeyName::Tab) => self.overview_step(-1),
            Some(KeyName::Backspace) => {
                if let Some(q) = self.overview_query.as_mut() {
                    q.pop();
                }
                self.overview_move_rebuild();
            }
            Some(KeyName::Space) => {
                if let Some(q) = self.overview_query.as_mut()
                    && !q.is_empty()
                {
                    q.push('-');
                }
                self.overview_move_rebuild();
            }
            // The chord that asked (`alt+shift+m`) still held, repeating:
            // not text.
            Some(KeyName::Char(_)) if mods.alt => {}
            Some(KeyName::Char(c)) => {
                let c = if mods.shift {
                    c.to_ascii_uppercase()
                } else {
                    c
                };
                if let Some(q) = self.overview_query.as_mut() {
                    q.push(c);
                }
                self.overview_move_rebuild();
            }
            _ => {}
        }
        KeyDisposition::Swallow
    }

    /// `alt+shift+m` (`move-node-to-workspace --create` without a name):
    /// the moving list of `⇧Enter`, for window `w`, on its own.
    pub(super) fn move_ask(&mut self, w: WindowId, follow: bool) {
        self.chooser_close("a move took the sheet");
        self.prompt = None;
        self.overview = true;
        self.overview_moving = Some(w);
        self.overview_move_asked = Some(follow);
        self.overview_query = Some(String::new());
        let here = self.wins.get(w).map(|m| OverviewItem::Workspace(m.ws));
        self.overview_items = self.overview_rows().1;
        self.overview_sel = here
            .and_then(|k| self.overview_items.iter().position(|&i| i == k))
            .unwrap_or(0);
        let ch = self.keys.pin();
        self.set_overlay(ch);
        self.set_overlay(OverlayChange::Show(Level::Top));
    }

    /// Move `w` to the workspace called `name`, made when no workspace
    /// has it: kept and on `w`'s monitor, as `workspace-new <name>` makes
    /// one. Returns whether it was made.
    pub(super) fn move_node_named(
        &mut self,
        w: WindowId,
        name: &str,
        follow: bool,
    ) -> Result<bool, String> {
        let (to, made) = match self.model.find(name) {
            Some(ws) => (ws, false),
            None => {
                let m = self.ws_monitor(self.wins[w].ws);
                let ws = self.new_ws(m, name, true)?;
                tracing::info!(workspace = %name, monitor = %self.mon_uuid(m), "workspace made for a window");
                (ws, true)
            }
        };
        self.move_node(w, to, follow)?;
        Ok(made)
    }

    /// The moving list after its text changed: the highlight on the
    /// workspace called exactly that, else on the first line (the one
    /// that makes a workspace of that name, when it is a name).
    fn overview_move_rebuild(&mut self) {
        let exact = self
            .overview_query
            .as_deref()
            .and_then(|q| self.model.find(q.trim()))
            .map(OverviewItem::Workspace);
        self.overview_rebuild(exact);
    }

    /// A window came or went while the overview was up: the list is
    /// built again and drawn, and so is the outline on the desk. Before,
    /// a window that went (a notification dismissed, a window closed
    /// with `q`) stayed listed and outlined on screen until a key, the
    /// outline a border around nothing. The highlight stays on its line
    /// while that is listed, else goes to the focused one; a window
    /// being moved that went ends the move.
    fn overview_refresh(&mut self) {
        if !std::mem::take(&mut self.overview_stale) || !self.overview {
            return;
        }
        if let Some(w) = self.overview_moving
            && !self.wins.contains_key(w)
        {
            self.overview_moving = None;
            self.overview_query = None;
            if self.overview_move_asked.take().is_some() {
                // Asked for by its key, the sheet was only the question.
                self.overview = false;
                let ch = self.keys.enter_mode(None, self.now);
                self.set_overlay(ch);
                return;
            }
        }
        let keep = self
            .overview_items
            .get(self.overview_sel)
            .copied()
            .filter(|i| match *i {
                OverviewItem::Window(w) => self.wins.contains_key(w),
                OverviewItem::Workspace(ws) => self.workspaces.contains_key(ws),
                OverviewItem::Monitor(m) => self.monitors.contains_key(m),
                _ => true,
            });
        self.overview_items = self.overview_rows().1;
        let at = keep.and_then(|k| self.overview_items.iter().position(|&i| i == k));
        self.overview_sel = at.unwrap_or_else(|| self.overview_focused_index());
        self.set_overlay(OverlayChange::Show(Level::Top));
        if at.is_none() {
            // A new line under the highlight: it peeks as a moved one does.
            self.overview_peek_at = Some(self.now + PEEK_AFTER);
        }
    }

    fn overview_redraw(&mut self) {
        self.set_overlay(OverlayChange::Show(Level::Top));
        self.overview_peek_at = Some(self.now + PEEK_AFTER);
    }

    /// The lines changed: rebuild the items and keep the highlight on
    /// `keep` where it is still listed, else on the first line.
    fn overview_rebuild(&mut self, keep: Option<OverviewItem>) {
        self.overview_items = self.overview_rows().1;
        self.overview_sel = keep
            .and_then(|k| self.overview_items.iter().position(|&i| i == k))
            .unwrap_or(0);
        self.overview_redraw();
    }

    /// Close the highlighted window; the list stays, its highlight falling
    /// back to the focused line once the window is gone.
    fn overview_close(&mut self, w: WindowId) {
        if let Some(h) = self.wins.get(w).map(|m| m.w.handle)
            && let Err(e) = self.p.close(h)
        {
            if matches!(e, PlatformError::NoWindow) {
                // Already gone (AX -25212): a ghost. Forgetting it is the
                // close the user asked for.
                self.gone.push(w);
            } else {
                tracing::info!(window = ?h, "overview: close failed: {e}");
                self.flash = Some((format!("close: {e}"), self.now + FLASH_FOR));
                self.status_dirty = true;
            }
        }
        self.overview_rebuild(None);
    }

    /// Move `w` to `to` without following it; the list shows where it
    /// went, that monitor expanded, highlight on the window.
    fn overview_send(&mut self, w: WindowId, to: WorkspaceId) {
        if let Err(e) = self.move_node(w, to, false) {
            tracing::info!("overview: move failed: {e}");
        }
        self.overview_moved(w);
    }

    /// The list after `w` was sent somewhere: that monitor expanded, the
    /// highlight on the window.
    fn overview_moved(&mut self, w: WindowId) {
        if let Some(m) = self.wins.get(w).map(|m| self.ws_monitor(m.ws))
            && !self.overview_open.contains(&m)
        {
            self.overview_open.push(m);
        }
        self.overview_rebuild(Some(OverviewItem::Window(w)));
    }

    /// To the visible workspace of the monitor `step` places to the right
    /// (left for -1), wrapping.
    fn overview_send_monitor(&mut self, w: WindowId, step: isize) {
        let mons = self.monitors_left_to_right();
        let Some(ws) = self.wins.get(w).map(|m| m.ws) else {
            return;
        };
        let here = self.ws_monitor(ws);
        let n = mons.len() as isize;
        let Some(i) = mons.iter().position(|&m| m == here) else {
            return;
        };
        if n < 2 {
            return;
        }
        let j = ((i as isize + step).rem_euclid(n)) as usize;
        if let Some(to) = self.visible_ws(mons[j]) {
            self.overview_send(w, to);
        }
    }

    /// The highlight has rested on a window: show its workspace on its
    /// monitor, remembering what that monitor showed before, and bring
    /// the window to the front (a float behind a tile is otherwise only
    /// an outline). Focus in the model stays where it was; the raise's
    /// echo is swallowed.
    fn overview_peek(&mut self) {
        if !self.overview
            || self.prompt.is_some()
            || self.overview_moving.is_some()
            || self.chooser.is_some()
        {
            return;
        }
        // A workspace's line peeks at the workspace, with no window raised.
        let (ws, win) = match self.overview_items.get(self.overview_sel).copied() {
            Some(OverviewItem::Workspace(ws)) if self.workspaces.contains_key(ws) => (ws, None),
            Some(OverviewItem::Window(w)) => match self
                .wins
                .get(w)
                .map(|m| (m.ws, m.w.handle, m.w.pid, m.w.minimized))
            {
                Some((ws, h, pid, minimized)) => (ws, Some((w, h, pid, minimized))),
                None => return,
            },
            _ => return,
        };
        if !self.model.is_visible(ws) {
            let m = self.ws_monitor(ws);
            if self.overview_peek_focus.is_none() {
                self.overview_peek_focus = Some(self.focused_monitor);
            }
            if !self.overview_peek.iter().any(|&(pm, _)| pm == m)
                && let Some(was) = self.visible_ws(m)
            {
                self.overview_peek.push((m, was));
            }
            let sw = self.model.switch(m, ws);
            self.apply_switch(sw, false);
        }
        if let Some((w, h, pid, minimized)) = win
            && self.focused != Some(w)
            && !minimized
            && self.raise_h(h)
        {
            self.expect_echo(h);
            self.last_raise = Some((pid, w, self.now));
            self.overview_peek_raised = true;
        }
        self.set_overlay(OverlayChange::Show(Level::Top));
    }

    /// Put every peeked monitor back on the workspace it was showing,
    /// except `keep` (the picked window's monitor), and the focused
    /// monitor where it was.
    fn overview_unpeek(&mut self, keep: Option<MonitorId>) {
        for (m, was) in std::mem::take(&mut self.overview_peek) {
            if Some(m) == keep || !self.workspaces.contains_key(was) || self.model.is_visible(was) {
                continue;
            }
            let sw = self.model.switch(m, was);
            self.apply_switch(sw, false);
        }
        if let Some(f) = self.overview_peek_focus.take()
            && keep.is_none()
            && self.monitors.contains_key(f)
        {
            self.focused_monitor = f;
            self.status_dirty = true;
        }
        // The window that was in front comes back in front.
        if std::mem::take(&mut self.overview_peek_raised)
            && keep.is_none()
            && let Some(f) = self.focused
            && let Some(m) = self.wins.get(f)
            && self.model.is_visible(m.ws)
            && !m.w.minimized
        {
            let h = m.w.handle;
            if self.raise_h(h) {
                self.expect_echo(h);
            }
        }
    }

    /// What a key row's binding does, as a list to queue.
    fn overview_binding(&self, mode: Option<usize>, chord: &KeyChord) -> Vec<Action> {
        let found = match mode {
            None => self.keymap.lookup_direct(chord),
            Some(i) => self
                .keymap
                .modes()
                .get(i)
                .and_then(|m| self.keymap.lookup_mode(m, chord)),
        };
        found.map(<[Action]>::to_vec).unwrap_or_default()
    }

    /// The bindings a search for `q` (lowercase) turns up, direct chords
    /// first then each mode's: the chord as you would press it (`alt+s u`
    /// for a key inside a mode), what it does, and where it lives. A
    /// match is on the start of any of those words (`key_text_matches`),
    /// so `service` lists the whole `alt+s` mode, `swap` finds `hot-swap`
    /// and `h` the keys on `h`, while a letter inside a word stays quiet.
    /// `Esc`/`Enter` → normal in every mode is chrome and left out.
    fn overview_keys(&self, q: &str) -> Vec<(String, String, Option<usize>, KeyChord)> {
        let modes = self.keymap.modes();
        let mut out = Vec::new();
        for (mode, chord, actions) in self.keymap.bindings() {
            if actions.iter().all(|a| matches!(a, Action::Normal)) {
                continue;
            }
            let mode_i = mode.and_then(|m| modes.iter().position(|n| n == m));
            if mode.is_some() && mode_i.is_none() {
                continue;
            }
            let mut words = String::new();
            if let Some(m) = mode {
                let path = self.keymap.mode_path(m);
                if path.is_empty() {
                    // A mode nothing binds (entered from the CLI).
                    words.push('+');
                    words.push_str(m);
                    words.push(' ');
                }
                for c in path {
                    words.push_str(&c.display_relative(tatami_keymap::Mods::NONE));
                    words.push(' ');
                }
            }
            words.push_str(&chord.display_relative(tatami_keymap::Mods::NONE));
            let desc = self.keymap.describe(actions);
            let mut hay = format!("{words} {desc} {}", mode.unwrap_or(""));
            for a in actions {
                hay.push(' ');
                hay.push_str(&tatami_config::command_words(a));
            }
            if key_text_matches(&hay.to_lowercase(), q) {
                out.push((words, desc, mode_i, *chord));
            }
        }
        out
    }

    /// Open a prompt on the sheet; Enter runs `command` plus the text.
    pub(super) fn prompt_show(
        &mut self,
        title: &str,
        hint: &str,
        command: &[&str],
        one_word: bool,
    ) {
        self.chooser_close("a question took the sheet");
        self.overview = false;
        self.prompt = Some(Prompt {
            title: title.into(),
            hint: hint.into(),
            text: String::new(),
            command: command.iter().map(|s| s.to_string()).collect(),
            one_word,
        });
        let ch = self.keys.pin();
        self.set_overlay(ch);
        self.overview_redraw();
    }

    /// A key while a prompt is up: letters, digits, `-`, `_` and space
    /// are the text (shift makes capitals), Backspace edits, Enter runs
    /// the command with a non-empty text, Esc cancels. Everything else is
    /// swallowed: the sheet has the keyboard until it is answered.
    fn prompt_key(&mut self, keycode: u16, mods: Mods, now: Instant) -> KeyDisposition {
        let close = |r: &mut Self| {
            r.prompt = None;
            let ch = r.keys.enter_mode(None, now);
            r.set_overlay(ch);
        };
        match self.p.keyname(keycode) {
            Some(KeyName::Escape) => close(self),
            Some(KeyName::Enter) => {
                let Some(p) = self.prompt.as_ref() else {
                    return KeyDisposition::Swallow;
                };
                let text = p.text.trim().to_string();
                // A monitor's name may be emptied (its own name back) and
                // a bad one is said on the sheet, as a workspace's below.
                let monitor = (p.command.first().map(String::as_str) == Some("rename-monitor"))
                    .then(|| p.command.get(1))
                    .flatten()
                    .and_then(|u| self.order.iter().copied().find(|&m| self.mon_uuid(m) == *u));
                if text.is_empty() && monitor.is_none() {
                    return KeyDisposition::Swallow;
                }
                if let Some(m) = monitor
                    && let Some(e) = self.monitor_name_problem(m, &text)
                {
                    if let Some(p) = self.prompt.as_mut() {
                        p.hint = e;
                    }
                    self.set_overlay(OverlayChange::Show(Level::Top));
                    return KeyDisposition::Swallow;
                }
                // A workspace's name: a clash or a bad name is said on the
                // sheet, which stays for another try.
                if p.one_word {
                    let renaming = p.command.get(1).cloned();
                    let problem =
                        tatami_protocol::check_workspace_name(&text)
                            .err()
                            .or_else(|| {
                                self.model
                                    .find(&text)
                                    .filter(|&ws| renaming.as_deref() != Some(self.ws_name(ws)))
                                    .map(|_| format!("there is already a workspace called {text}"))
                            });
                    if let Some(e) = problem {
                        if let Some(p) = self.prompt.as_mut() {
                            p.hint = e;
                        }
                        self.set_overlay(OverlayChange::Show(Level::Top));
                        return KeyDisposition::Swallow;
                    }
                }
                let Some(p) = self.prompt.as_ref() else {
                    return KeyDisposition::Swallow;
                };
                let mut argv = p.command.clone();
                argv.push(text);
                match Action::parse(&argv) {
                    Ok(a) => self.key_queue.push(a),
                    Err(e) => tracing::warn!("prompt: {e}"),
                }
                close(self);
            }
            Some(KeyName::Backspace) => {
                if let Some(p) = self.prompt.as_mut() {
                    p.text.pop();
                }
                self.set_overlay(OverlayChange::Show(Level::Top));
            }
            Some(KeyName::Space) => {
                if let Some(p) = self.prompt.as_mut()
                    && !p.text.is_empty()
                {
                    p.text.push(if p.one_word { '-' } else { ' ' });
                }
                self.set_overlay(OverlayChange::Show(Level::Top));
            }
            Some(KeyName::Char(c)) if c.is_ascii_alphanumeric() || c == '-' || c == '_' => {
                let c = if mods.shift {
                    c.to_ascii_uppercase()
                } else {
                    c
                };
                if let Some(p) = self.prompt.as_mut() {
                    p.text.push(c);
                }
                self.set_overlay(OverlayChange::Show(Level::Top));
            }
            _ => {}
        }
        KeyDisposition::Swallow
    }

    fn prompt_content(&self, p: &Prompt) -> OverlayContent {
        OverlayContent {
            title: format!("{}: {}▏", p.title, p.text),
            exit_hint: if p.one_word {
                "Enter  name it  ·  Esc  leave it"
            } else {
                "Enter  save  ·  Esc  cancel"
            }
            .into(),
            rows: vec![OverlayRow {
                dim: false,
                key: String::new(),
                desc: p.hint.clone(),
                prefix: true,
                command: Vec::new(),
            }],
            columns: Some(1),
            max_desc: Some(80),
            list: true,
            info: None,
            line: None,
        }
    }

    /// The list while `w` is being moved: each monitor's workspaces whose
    /// name contains the typed text, the window's own marked; when no
    /// workspace is called exactly that, a line saying Enter makes it.
    fn overview_move_rows(&self, w: WindowId) -> (Vec<OverlayRow>, Vec<OverviewItem>) {
        let mut rows = Vec::new();
        let mut items = Vec::new();
        let typed = self.overview_query.as_deref().unwrap_or("").trim();
        let q = typed.to_lowercase();
        let from = self.wins.get(w).map(|m| m.ws);
        let line = |desc: String, prefix: bool| OverlayRow {
            dim: false,
            key: String::new(),
            desc,
            prefix,
            command: Vec::new(),
        };
        // Nothing typed yet: what typing does. A name no workspace has:
        // first, Enter makes it on the window's monitor. Not a name: why,
        // on the same line.
        if typed.is_empty() {
            rows.push(line(
                "  type a name: a workspace's, or a new one to make it".into(),
                true,
            ));
        } else if self.model.find(typed).is_none() {
            let m = from.map_or(self.focused_monitor, |ws| self.ws_monitor(ws));
            let mon = self.mon_label(m);
            match tatami_protocol::check_workspace_name(typed) {
                Ok(()) => {
                    let sel = if items.len() == self.overview_sel {
                        "▶ "
                    } else {
                        "  "
                    };
                    rows.push(line(
                        format!("  {sel}new workspace {typed} on {mon}"),
                        false,
                    ));
                    items.push(OverviewItem::NewWorkspace);
                }
                Err(e) => rows.push(line(format!("  {e}"), true)),
            }
        }
        for (i, &m) in self.monitors_left_to_right().iter().enumerate() {
            if !self.monitors.contains_key(m) {
                continue;
            }
            let names: Vec<(WorkspaceId, &str)> = self
                .model
                .workspaces_on(m)
                .into_iter()
                .filter_map(|ws| self.model.name_of(ws).map(|n| (ws, n)))
                .filter(|(_, n)| q.is_empty() || n.to_lowercase().contains(&q))
                .collect();
            if names.is_empty() {
                continue;
            }
            if !rows.is_empty() {
                rows.push(line(String::new(), true));
            }
            rows.push(line(format!("  {}  {}", i + 1, self.mon_label(m)), true));
            for (ws, name) in names {
                let sel = if items.len() == self.overview_sel {
                    "▶ "
                } else {
                    "  "
                };
                let here = if Some(ws) == from { "  (here)" } else { "" };
                rows.push(line(format!("  {sel}{name}{here}"), false));
                items.push(OverviewItem::Workspace(ws));
            }
        }
        (rows, items)
    }

    /// The desk as an outline: every monitor (left to right) as a header,
    /// under it its workspaces by name (the shown one starred), and under
    /// each workspace of an expanded monitor one lettered row per window;
    /// a collapsed monitor lists its workspaces with their window counts.
    /// While searching every monitor is searched: matching windows are
    /// listed under their workspace, a workspace whose name matches is a
    /// line of its own, and a `keys` section below lists the bindings the
    /// text matches. Returns the rows and the items the highlight can rest
    /// on, in order. While a window is being moved (`⇧Enter`) the list is
    /// the workspaces alone (`overview_move_rows`).
    fn overview_rows(&self) -> (Vec<OverlayRow>, Vec<OverviewItem>) {
        if let Some(c) = &self.chooser {
            return self.chooser_rows(c);
        }
        if let Some(w) = self.overview_moving {
            return self.overview_move_rows(w);
        }
        let mons = self.monitors_left_to_right();
        let query = self.overview_query.as_deref().map(str::to_lowercase);
        let searching = query.is_some();
        let mut rows = Vec::new();
        let mut items: Vec<OverviewItem> = Vec::new();
        let mut letters = 0usize;
        let line = |key: &str, desc: String, command: Vec<String>, prefix: bool| OverlayRow {
            dim: false,
            key: key.into(),
            desc,
            prefix,
            command,
        };
        for (i, &id) in mons.iter().enumerate() {
            if !self.monitors.contains_key(id) {
                continue;
            }
            let open = searching || self.overview_open.contains(&id);
            let count: usize = self
                .model
                .workspaces_on(id)
                .into_iter()
                .map(|ws| self.ws_windows(ws).len())
                .sum();
            let here = if id == self.focused_monitor {
                " ◆"
            } else {
                ""
            };
            // Headers are items only outside a search; a click expands.
            let sel = if !searching && items.len() == self.overview_sel {
                "▶ "
            } else {
                "  "
            };
            if !searching {
                items.push(OverviewItem::Monitor(id));
            }
            let header_at = rows.len();
            // A blank line between monitors (not above the first one a
            // search lists); the marker column is fixed so nothing shifts
            // as the highlight moves.
            if !rows.is_empty() {
                rows.push(line("", String::new(), Vec::new(), true));
            }
            // The count stands in for the windows a collapsed monitor
            // does not list; an open one lists them.
            let count = if open {
                String::new()
            } else {
                format!("  ({count})")
            };
            rows.push(line(
                if open { "▾" } else { "▸" },
                format!("{sel}{}  {}{count}{here}", i + 1, self.mon_label(id)),
                vec!["overview".into(), (i + 1).to_string()],
                true,
            ));
            let visible = self.model.visible_on(id);
            let mut any_on_monitor = false;
            // Workspaces with windows first, the empty ones after them,
            // each kind in the model's order: the empty ones (a name made
            // at another desk, one waiting for its app) are not what you
            // look through the list for.
            let (full, empty): (Vec<WorkspaceId>, Vec<WorkspaceId>) = self
                .model
                .workspaces_on(id)
                .into_iter()
                .partition(|&ws| !self.ws_windows(ws).is_empty());
            for ws in full.into_iter().chain(empty) {
                let Some(name) = self.model.name_of(ws) else {
                    continue;
                };
                let n = self.ws_windows(ws).len();
                // Searching, a workspace is a line to pick only when its
                // name matches; else it heads its matching windows.
                let named = query
                    .as_deref()
                    .is_some_and(|q| !q.is_empty() && name.to_lowercase().contains(q));
                let pickable = !searching || named;
                let mark = if visible == Some(ws) { " *" } else { "" };
                // A collapsed monitor lists no windows, so its workspace
                // lines say which programs are on them (`Google Chrome ×2,
                // Plyterm`); an open one lists the windows below.
                let windows = if n == 0 {
                    "  (empty)".to_string()
                } else if open {
                    String::new()
                } else {
                    format!("  {}", self.ws_programs(ws))
                };
                let sel = if pickable && items.len() == self.overview_sel {
                    "▶ "
                } else {
                    "  "
                };
                let mut head = line(
                    "",
                    format!("  {sel}{name}{mark}{windows}"),
                    vec!["workspace".into(), name.to_string()],
                    true,
                );
                head.dim = n == 0;
                let mut ws_rows = vec![head];
                if pickable {
                    items.push(OverviewItem::Workspace(ws));
                }
                let mut any = false;
                for w in self.ws_windows(ws).into_iter().filter(|_| open) {
                    let m = &self.wins[w];
                    if let Some(q) = &query
                        && !q.is_empty()
                        && !named
                        && !format!(
                            "{} {} {} {}",
                            m.w.app_name,
                            m.w.title,
                            name,
                            self.mon_label(id)
                        )
                        .to_lowercase()
                        .contains(q.as_str())
                    {
                        continue;
                    }
                    let selected = items.len() == self.overview_sel;
                    let key = if searching {
                        String::new()
                    } else {
                        overview_letter(letters)
                            .map(String::from)
                            .unwrap_or_default()
                    };
                    letters += 1;
                    let sel = if selected { "    ▶ " } else { "      " };
                    let float = if m.w.kind == WindowKind::Floating {
                        "~ "
                    } else {
                        ""
                    };
                    let desc = if m.w.title.is_empty() || m.w.title == m.w.app_name {
                        format!("{sel}{float}{}", m.w.app_name)
                    } else {
                        format!("{sel}{float}{} — {}", m.w.app_name, m.w.title)
                    };
                    ws_rows.push(line(
                        &key,
                        desc,
                        vec![
                            "focus".into(),
                            "--window-id".into(),
                            m.w.handle.0.to_string(),
                        ],
                        false,
                    ));
                    items.push(OverviewItem::Window(w));
                    any = true;
                }
                // While searching, a workspace with no match has no line.
                if any || named || !searching {
                    rows.extend(ws_rows);
                    any_on_monitor = true;
                }
            }
            // Nor does a monitor with none.
            if searching && !any_on_monitor {
                rows.truncate(header_at);
            }
        }
        if self.overview_help && !searching {
            let line = |key: &str, desc: &str| OverlayRow {
                dim: false,
                key: key.into(),
                desc: desc.into(),
                prefix: true,
                command: Vec::new(),
            };
            // The table `overview_key` reads, and the key to every key.
            let mut keys = tatami_help::tables::overview_rows();
            if let Some(k) = tatami_help::help_chord(&self.keymap) {
                keys.push((k.to_string(), "every key, by topic".into()));
            }
            let w = keys.iter().map(|k| k.0.chars().count()).max().unwrap_or(0);
            rows.push(line("", ""));
            rows.push(line("", "  keys"));
            for (k, d) in keys {
                rows.push(line("", &format!("   {k:<w$}  {d}")));
            }
        }
        // The keymap, once there is text to match: an empty search is the
        // whole desk, not every key as well (`alt+/` is the key sheet).
        if let Some(q) = query.as_deref().filter(|q| !q.is_empty()) {
            let keys = self.overview_keys(q);
            let width = keys.iter().map(|k| k.0.chars().count()).max();
            if let Some(width) = width {
                if !rows.is_empty() {
                    rows.push(OverlayRow {
                        dim: false,
                        key: String::new(),
                        desc: String::new(),
                        prefix: true,
                        command: Vec::new(),
                    });
                }
                rows.push(OverlayRow {
                    dim: false,
                    key: "▾".into(),
                    desc: format!("  keys  ({})", keys.len()),
                    prefix: true,
                    command: Vec::new(),
                });
                for (words, desc, mode_i, chord) in keys {
                    let sel = if items.len() == self.overview_sel {
                        "  ▶ "
                    } else {
                        "    "
                    };
                    let mut command = vec![
                        "trigger-binding".to_string(),
                        chord.display_relative(tatami_keymap::Mods::NONE),
                    ];
                    if let Some(m) = mode_i.and_then(|i| self.keymap.modes().get(i)) {
                        command.push("--mode".into());
                        command.push(m.clone());
                    }
                    rows.push(OverlayRow {
                        dim: false,
                        key: String::new(),
                        desc: format!("{sel}{words:<width$}  {desc}"),
                        prefix: false,
                        command,
                    });
                    items.push(OverviewItem::Key {
                        mode: mode_i,
                        chord,
                    });
                }
            }
        }
        (rows, items)
    }

    /// Opens the overview (or keeps it open) with `expand` expanded, the
    /// highlight on `select` when it is listed, else on the focused window
    /// or monitor.
    pub(super) fn overview_show(&mut self, expand: MonitorId, select: Option<OverviewItem>) {
        self.chooser_close("the overview took the sheet");
        self.overview = true;
        self.overview_query = None;
        if !self.overview_open.contains(&expand) {
            self.overview_open.push(expand);
        }
        self.overview_items = self.overview_rows().1;
        self.overview_sel = select
            .and_then(|s| self.overview_items.iter().position(|&i| i == s))
            .unwrap_or_else(|| self.overview_focused_index());
        let ch = self.keys.pin();
        self.set_overlay(ch);
        self.set_overlay(OverlayChange::Show(Level::Top));
    }

    /// The monitor `general.overview_monitor` names: `main`, `pointer`,
    /// `focused`, a number or part of a name. Unknown → the main display.
    fn overview_monitor(&self) -> Option<MonitorId> {
        let main = || {
            self.monitors
                .iter()
                .find(|(_, m)| m.info.is_main)
                .map(|(i, _)| i)
        };
        match self.cfg.general.overview_monitor.trim() {
            "" | "main" => main(),
            "pointer" => self.monitor_under_mouse().or_else(main),
            "focused" => Some(self.focused_monitor),
            pat => self
                .resolve_monitor(&MonitorTarget::Pattern(pat.to_string()), false)
                .ok()
                .or_else(main),
        }
    }

    /// Where the highlight starts: the focused window's row, else the
    /// focused monitor's shown workspace, else its header, else the first
    /// line.
    pub(super) fn overview_focused_index(&self) -> usize {
        let win = self.focused.map(OverviewItem::Window);
        let ws = self
            .visible_ws(self.focused_monitor)
            .map(OverviewItem::Workspace);
        let mon = OverviewItem::Monitor(self.focused_monitor);
        let at = |want: Option<OverviewItem>| {
            want.and_then(|w| self.overview_items.iter().position(|&i| i == w))
        };
        at(win)
            .or_else(|| at(ws))
            .or_else(|| at(Some(mon)))
            .unwrap_or(0)
    }

    /// Monitor ids ordered by their x position, the order of the overview
    /// and of `focus-monitor next`.
    fn monitors_left_to_right(&self) -> Vec<MonitorId> {
        let mut mons: Vec<(MonitorId, f64)> = self
            .monitors
            .iter()
            .map(|(id, m)| (id, m.info.frame.x))
            .collect();
        mons.sort_by(|a, b| a.1.total_cmp(&b.1));
        mons.into_iter().map(|(id, _)| id).collect()
    }

    fn overview_content(&self) -> OverlayContent {
        if let Some(c) = &self.chooser {
            return self.chooser_content(c);
        }
        let (rows, items) = self.overview_rows();
        let moving = self
            .overview_moving
            .and_then(|w| self.wins.get(w))
            .map(|m| m.w.app_name.as_str());
        let title = match (&self.overview_query, moving) {
            (q, Some(app)) => format!("move {app} to workspace: {}▏", q.as_deref().unwrap_or("")),
            (None, None) => "desk".to_string(),
            (Some(q), None) => format!(
                "search: {q}  ({} match{})",
                items.len(),
                if items.len() == 1 { "" } else { "es" }
            ),
        };
        let exit_hint = if moving.is_some() && self.overview_move_asked.is_some() {
            "↑↓ Enter  move  ·  Esc  cancel".to_string()
        } else if moving.is_some() {
            "↑↓ Enter  move  ·  Esc  back".to_string()
        } else {
            // From the table `overview_key` reads: `Enter go  / search
            // ? keys`.
            tatami_help::tables::hint_text(&tatami_help::tables::overview_hint(
                self.overview_query.is_some(),
                self.overview_help,
            ))
        };
        OverlayContent {
            title,
            exit_hint,
            rows,
            columns: Some(1),
            max_desc: Some(60),
            list: true,
            info: None,
            line: None,
        }
    }

    fn overlay_content(&self, level: &Level) -> OverlayContent {
        let leader = self.leader_words();
        let (title, exit_hint) = match level {
            Level::Top => (leader.clone(), format!("release {leader}  close")),
            Level::Mode(m) => {
                let mut t = String::new();
                for c in self.keymap.mode_path(m) {
                    if !t.is_empty() {
                        t.push(' ');
                    }
                    chord_words(&c, &mut t);
                }
                if !t.is_empty() {
                    t.push_str("  ");
                }
                t.push_str(m);
                (t, "Esc  back".to_string())
            }
        };
        // One line, from the help's topics: the backend lays it out at
        // its width and shows page `sheet_step` (`sheet::compose_line`).
        let keys = tatami_help::keys(&self.keymap, &leader);
        let line = match level {
            Level::Top => tatami_help::line::hold_line(&self.keymap, &keys, self.sheet_step),
            Level::Mode(m) => tatami_help::line::mode_line(&self.keymap, &keys, m, self.sheet_step),
        };
        OverlayContent {
            title,
            exit_hint,
            rows: Vec::new(),
            columns: None,
            max_desc: None,
            list: false,
            info: None,
            line: Some(line),
        }
    }

    fn apply_overlay(&mut self, ch: OverlayChange) {
        // The one-line sheet starts on its first page whenever it opens
        // or its level changes.
        match &ch {
            OverlayChange::Hide => {
                self.sheet_step = 0;
                self.sheet_level = None;
            }
            OverlayChange::Show(level) if self.sheet_level.as_ref() != Some(level) => {
                self.sheet_step = 0;
                self.sheet_level = Some(level.clone());
            }
            _ => {}
        }
        let content = match ch {
            OverlayChange::Keep => return,
            OverlayChange::Hide => {
                if self.overview {
                    let keep = self.overview_keep.take();
                    self.overview_unpeek(keep);
                }
                self.overview = false;
                self.overview_peek_at = None;
                self.overview_keep = None;
                self.overview_moving = None;
                self.overview_move_asked = None;
                self.chooser = None;
                self.prompt = None;
                self.info = None;
                self.help_view = None;
                None
            }
            OverlayChange::Show(_) if self.info.is_some() => {
                self.info.as_ref().map(|i| self.info_content(i))
            }
            OverlayChange::Show(_) if self.prompt.is_some() => {
                self.prompt.as_ref().map(|p| self.prompt_content(p))
            }
            OverlayChange::Show(_) if self.overview => Some(self.overview_content()),
            OverlayChange::Show(_) if self.help_view.is_some() => {
                self.help_view.as_ref().map(crate::help::HelpView::content)
            }
            OverlayChange::Show(level) => Some(self.overlay_content(&level)),
        };
        // The sheet goes where the user is looking: the monitor under the
        // pointer, else the focused window's monitor.
        let fallback;
        let under_mouse = self.monitor_under_mouse();
        // The overview is the desk's map: it opens where the config says
        // (`general.overview_monitor`, default the main display), wherever
        // the pointer is.
        // A move asked for by its key is a question, asked where you are.
        // So is the chooser, on the monitor in use.
        let target =
            if self.overview && self.overview_move_asked.is_none() && self.chooser.is_none() {
                self.overview_monitor().or(under_mouse)
            } else {
                under_mouse
            };
        let mon = match self.monitors.get(target.unwrap_or(self.focused_monitor)) {
            Some(m) => &m.info,
            None => {
                fallback = self.focused_monitor();
                &fallback
            }
        };
        self.p.show_overlay(content.as_ref(), mon);
        // The overview's highlight is also shown on the desk itself: an
        // outline around the monitor or window it is on, so the list and
        // the room agree.
        let mark = if content.is_some() && self.overview && self.prompt.is_none() {
            self.overview_marked()
        } else {
            None
        };
        self.p.mark_frame(mark);
    }

    /// What the overview's highlight is on: a header's monitor, a window
    /// where it shows, or the window's monitor while its workspace is
    /// still hidden. A key row is on nothing.
    fn overview_marked(&self) -> Option<Rect> {
        let (_, items) = self.overview_rows();
        let mon = |m: MonitorId| self.monitors.get(m).map(|m| m.info.frame);
        match items.get(self.overview_sel)? {
            OverviewItem::Monitor(m) => mon(*m),
            OverviewItem::Workspace(ws) => mon(self.ws_monitor(*ws)),
            OverviewItem::Window(w) => {
                let m = self.wins.get(*w)?;
                if self.model.is_visible(m.ws) && !m.w.minimized {
                    Some(m.w.expected.unwrap_or(m.w.frame))
                } else {
                    mon(self.ws_monitor(m.ws))
                }
            }
            OverviewItem::NewWorkspace => {
                let w = self.overview_moving.and_then(|w| self.wins.get(w))?;
                mon(self.ws_monitor(w.ws))
            }
            OverviewItem::Keep => {
                let c = self.chooser.as_ref()?;
                mon(self.ws_monitor(c.ws))
            }
            OverviewItem::NewOn(m) => mon(*m),
            OverviewItem::Key { .. } => None,
        }
    }

    fn model_name(&self) -> &'static str {
        match self.model.kind() {
            ModelKind::PerMonitor => "per-monitor",
            ModelKind::Shared => "shared",
        }
    }

    fn ws_name(&self, ws: WorkspaceId) -> &str {
        self.model
            .name_of(ws)
            .or_else(|| self.workspaces.get(ws).map(|w| w.name.as_str()))
            .unwrap_or("")
    }

    fn ws_monitor(&self, ws: WorkspaceId) -> MonitorId {
        self.model
            .monitor_of(ws)
            .or_else(|| self.workspaces.get(ws).map(|w| w.monitor))
            .unwrap_or(self.focused_monitor)
    }

    fn mon_uuid(&self, m: MonitorId) -> String {
        self.monitors
            .get(m)
            .map(|m| m.info.uuid.clone())
            .unwrap_or_default()
    }

    /// A monitor as it is shown: the name it was given, else its own
    /// (`DELL U2720Q`). Empty for a monitor that is gone.
    fn mon_label(&self, m: MonitorId) -> &str {
        self.monitors.get(m).map_or("", |mon| {
            self.monitor_names
                .get(&mon.info.uuid)
                .map_or(mon.info.name.as_str(), String::as_str)
        })
    }

    /// The names given to monitors, by uuid, as the daemon read them from
    /// its file at start.
    pub fn set_monitor_names(&mut self, names: BTreeMap<String, String>) {
        self.monitor_names = names
            .into_iter()
            .filter(|(_, n)| check_monitor_name(n).is_ok() && !n.is_empty())
            .collect();
        self.status_dirty = true;
    }

    /// Ask a name for `m` on the sheet.
    pub(super) fn monitor_rename_prompt(&mut self, m: MonitorId) {
        let Some(mon) = self.monitors.get(m) else {
            return;
        };
        let uuid = mon.info.uuid.clone();
        let own = mon.info.name.clone();
        let label = self.mon_label(m).to_string();
        self.prompt_show(
            &format!("Name monitor {label}"),
            &format!(
                "up to {MONITOR_NAME_MAX} letters, digits, spaces, - or _; Enter on nothing goes back to {own}; Esc keeps {label}"
            ),
            &["rename-monitor", &uuid],
            false,
        );
    }

    /// Why `to` cannot be `m`'s name: not a name, or another monitor's
    /// (given, or its own while plugged in). Empty is fine: it clears.
    fn monitor_name_problem(&self, m: MonitorId, to: &str) -> Option<String> {
        if let Err(e) = check_monitor_name(to) {
            return Some(e);
        }
        if to.is_empty() {
            return None;
        }
        let uuid = self.mon_uuid(m);
        let low = to.to_lowercase();
        let given = self
            .monitor_names
            .iter()
            .any(|(u, n)| *u != uuid && n.to_lowercase() == low);
        let own = self.order.iter().any(|&o| {
            o != m
                && self
                    .monitors
                    .get(o)
                    .is_some_and(|mon| mon.info.name.to_lowercase() == low)
        });
        (given || own).then(|| format!("another monitor is called {to}"))
    }

    /// Call `m` `to` from now on; an empty `to` gives it its own name back.
    pub(super) fn monitor_rename(&mut self, m: MonitorId, to: &str) -> Result<String, String> {
        let to = to.trim();
        if let Some(e) = self.monitor_name_problem(m, to) {
            return Err(e);
        }
        let Some(mon) = self.monitors.get(m) else {
            return Err("no such monitor".into());
        };
        let (uuid, own) = (mon.info.uuid.clone(), mon.info.name.clone());
        let from = self.mon_label(m).to_string();
        let msg = if to.is_empty() {
            self.monitor_names.remove(&uuid);
            format!("monitor {from} is {own} again")
        } else {
            self.monitor_names.insert(uuid.clone(), to.to_string());
            format!("monitor {from} is now {to}")
        };
        tracing::info!(uuid = %uuid, from = %from, to = %to, "monitor renamed");
        self.out
            .push(Outcome::MonitorNames(self.monitor_names.clone()));
        self.status_dirty = true;
        if self.overview {
            self.overview_redraw();
        }
        Ok(msg)
    }

    fn visible_ws(&self, m: MonitorId) -> Option<WorkspaceId> {
        self.model.visible_on(m)
    }

    /// The names tatami gives the workspaces a spread makes (`own-workspace`
    /// names its own after the app): `[workspaces] names`, else `1`…`9`. Names
    /// are unique across the desk, so a name in use on another monitor is
    /// not free for this one.
    fn auto_names(&self) -> Vec<String> {
        if self.cfg.workspaces.names.is_empty() {
            (1..=9).map(|n| n.to_string()).collect()
        } else {
            self.cfg.workspaces.names.clone()
        }
    }

    /// A workspace of its own for a window of `app` that opened on `m`
    /// (`new_window = "own-workspace"`), named after the app as one
    /// window each names them (`app_ws_base`: `chrome`, then `chrome-2`),
    /// so the overview says what is where. In order:
    /// - an empty workspace called exactly the app's name, made by hand
    ///   or not, is the window's (the `chrome` you made before Chrome was
    ///   open). For a window that just appeared it is taken wherever it
    ///   is; one a scan finds (a start) takes it only on its own monitor;
    /// - the workspace shown on `m` when it holds nothing and Tatami made
    ///   it (a monitor's first, never used) is renamed for the app rather
    ///   than left behind empty, as the numbered scheme reused it;
    /// - else a new one, hidden and not kept: it goes when it is left
    ///   empty.
    ///
    /// Returns it and how it was found, for the log. `moving`: windows
    /// being placed, which still name the workspace they sit on.
    fn own_workspace(
        &mut self,
        m: MonitorId,
        app: &str,
        fresh: bool,
        moving: &[WindowId],
    ) -> Option<(WorkspaceId, &'static str)> {
        let base = app_ws_base(app);
        if let Some(ws) = self.model.find(&base)
            && self.ws_empty(ws, moving)
            && (fresh || self.ws_monitor(ws) == m)
        {
            let how = if self.ws_monitor(ws) == m {
                "an empty workspace of the app's name"
            } else {
                "an empty workspace of the app's name on another monitor"
            };
            return Some((ws, how));
        }
        let name = std::iter::once(base.clone())
            .chain((2u32..).map(|i| format!("{base}-{i}")))
            .find(|n| self.model.find(n).is_none())?;
        if let Some(shown) = self.visible_ws(m)
            && self.ws_free(shown, moving)
            && !self
                .protected_names()
                .iter()
                .any(|n| n == self.ws_name(shown))
            && self.rename_auto(shown, &name)
        {
            return Some((shown, OWN_RENAMED));
        }
        match self.new_ws(m, &name, false) {
            Ok(ws) => Some((ws, OWN_MADE)),
            Err(e) => {
                tracing::warn!(workspace = %name, "own workspace: {e}");
                None
            }
        }
    }

    /// Whether the window server keeps `h` on the normal window layer,
    /// where documents are: `Some(false)` for one above it, `None` when
    /// it does not list the window (not ordered in yet) or cannot say
    /// (X11 answers with an empty list). The list is read once a step.
    fn on_normal_layer(&mut self, h: WindowHandle) -> Option<bool> {
        if self.live_cache.is_none() {
            self.live_cache = Some(self.p.live_windows());
        }
        self.live_cache
            .as_ref()?
            .iter()
            .find(|l| l.handle == h)
            .map(|l| l.normal)
    }

    /// The programs on `ws` for its overview line, in the order of its
    /// windows, a count after a name with more than one window:
    /// `Google Chrome ×2, Plyterm`. The sheet cuts a line too long.
    fn ws_programs(&self, ws: WorkspaceId) -> String {
        let mut apps: Vec<(&str, usize)> = Vec::new();
        for id in self.ws_windows(ws) {
            let name = self.wins[id].w.app_name.as_str();
            match apps.iter_mut().find(|a| a.0 == name) {
                Some(a) => a.1 += 1,
                None => apps.push((name, 1)),
            }
        }
        apps.iter()
            .map(|&(a, n)| {
                let a = if a.is_empty() { "?" } else { a };
                if n > 1 {
                    format!("{a} ×{n}")
                } else {
                    a.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// `ws` holds nothing at all: no window (in any state), no tile, no
    /// float, no placeholder a restore is waiting to fill. Unlike
    /// `ws_free`, one made or named by hand can be empty too.
    fn ws_empty(&self, ws: WorkspaceId, moving: &[WindowId]) -> bool {
        let Some(w) = self.workspaces.get(ws) else {
            return false;
        };
        self.tree.children(w.root).is_empty()
            && w.floating.is_empty()
            && !self.restore.as_ref().is_some_and(|s| s.holds(ws))
            && !self
                .wins
                .iter()
                .any(|(id, m)| m.ws == ws && !moving.contains(&id))
    }

    /// Give a workspace Tatami made a new name it chose, still not kept
    /// (unlike a rename by hand). Whether it took.
    fn rename_auto(&mut self, ws: WorkspaceId, to: &str) -> bool {
        let from = self.ws_name(ws).to_string();
        if self.model.rename(ws, to).is_err() {
            return false;
        }
        if let Some(w) = self.workspaces.get_mut(ws) {
            w.name = to.to_string();
        }
        self.status_dirty = true;
        self.dirty = true;
        if self.model.is_visible(ws) {
            let monitor = self.mon_uuid(self.ws_monitor(ws));
            self.emit(IpcEvent::WorkspaceChanged {
                monitor,
                workspace: to.to_string(),
                prev: Some(from),
            });
        }
        true
    }

    /// `[workspaces] one_window_each` applies: `always`, or `laptop` while
    /// the only monitor is the laptop's own panel.
    pub(super) fn one_each_now(&self) -> bool {
        match self.cfg.workspaces.one_window_each {
            tatami_config::OneWindowEach::Never => false,
            tatami_config::OneWindowEach::Always => true,
            tatami_config::OneWindowEach::Laptop => {
                self.monitors.len() == 1 && self.monitors.values().all(|m| m.info.builtin)
            }
        }
    }

    /// A new workspace on `m` for one window of `app`, named after the app
    /// (`chrome`, then `chrome-2`, …; `app_ws_base`), hidden and not
    /// kept: it goes when its last window does.
    fn app_workspace(&mut self, m: MonitorId, app: &str) -> Option<WorkspaceId> {
        let base = app_ws_base(app);
        let name = std::iter::once(base.clone())
            .chain((2u32..).map(|i| format!("{base}-{i}")))
            .find(|n| self.model.find(n).is_none())?;
        match self.new_ws(m, &name, false) {
            Ok(ws) => Some(ws),
            Err(e) => {
                tracing::warn!(workspace = %name, "one window each: {e}");
                None
            }
        }
    }

    /// `move-node-to-own-workspace` (`alt+shift+w`, `ctrl+o` on the
    /// overview): `id` alone on a workspace of its own, found exactly as
    /// `new_window = "own-workspace"` finds one for a new window
    /// (`own_workspace`): an empty workspace called the app's name
    /// (`chrome`, one you made included) wherever it is, else a new one
    /// on the window's monitor (`chrome`, then `chrome-2`), hidden until
    /// shown and not kept, so it goes with the window. `follow` (the
    /// chord) shows it on its monitor with the window focused; the
    /// overview sends it as `⇧←`/`⇧→` do and keeps the list, the
    /// highlight on the window. The workspace left is laid out again; one
    /// it leaves empty goes as any other (`move_node`). A move that fails
    /// (a native fullscreen window that will not leave it) leaves no new
    /// workspace behind.
    ///
    /// The point is a window seen whole, so a float is tiled on the way
    /// (the user's call: its own word no longer counts, as `alt+t`), and
    /// a float already alone is tiled where it is. Any other window
    /// already alone where it is (no other window in sight there) is left
    /// be and that is said, as is one out of sight (minimised, hidden): it
    /// has no tile to move, and `attach` would give it one. Our fullscreen
    /// becomes the workspace's one tile, a native fullscreen one is asked
    /// out of it and joins as a tile, as `move-node-to-workspace` takes
    /// them. Returns what to say.
    pub(super) fn move_to_own_ws(&mut self, id: WindowId, follow: bool) -> Result<String, String> {
        let m = &self.wins[id];
        let (from, app, kind) = (m.ws, m.w.app_name.clone(), m.w.kind);
        let shown = if app.is_empty() { "the window" } else { &app }.to_string();
        if m.w.away() {
            return Err(format!("{shown} is minimised or hidden: nothing to move"));
        }
        if kind == WindowKind::Unmanaged {
            return Err(format!("{shown} is not a window Tatami lays out"));
        }
        let alone = !self
            .wins
            .iter()
            .any(|(o, x)| o != id && x.ws == from && !x.w.away());
        if kind == WindowKind::Floating {
            self.apply_layout_arg(id, tatami_protocol::LayoutArg::Tiling);
            self.relayout(from);
            self.dirty = true;
        }
        if alone {
            let msg = if kind == WindowKind::Floating {
                format!("{shown} tiled: alone on {} already", self.ws_name(from))
            } else {
                format!("{shown} is already alone on {}", self.ws_name(from))
            };
            self.flash = Some((msg.clone(), self.now + FLASH_FOR));
            self.status_dirty = true;
            return Ok(msg);
        }
        let mon = self.ws_monitor(from);
        let (to, how) = self
            .own_workspace(mon, &app, true, &[id])
            .ok_or_else(|| format!("no workspace could be made for {shown}"))?;
        let name = self.ws_name(to).to_string();
        let at = self.ws_monitor(to);
        tracing::info!(app = %self.wins[id].w.app_label(), workspace = %name, monitor = %self.mon_uuid(at), how, "a window to a workspace of its own");
        if follow {
            // Shown on its own monitor, wherever the pointer is.
            self.focused_monitor = at;
        }
        if let Err(e) = self.move_node(id, to, follow) {
            // A workspace made for it, still empty, goes.
            self.gc();
            if !follow {
                self.overview_rebuild(None);
            }
            return Err(e);
        }
        if !follow {
            self.overview_moved(id);
        }
        Ok(format!(
            "{shown} to workspace {name} on {}",
            self.mon_label(at)
        ))
    }

    /// One window each on `m`: every workspace not made or named by hand
    /// keeps one tile (the focused window, else the workspace's focused
    /// one, else its first) and each other tile goes to a workspace of its
    /// own named after its app (`app_workspace`), hidden. Floating windows
    /// stay where they are, and so does focus. Returns how many moved.
    pub(super) fn spread_one_each(&mut self, m: MonitorId) -> usize {
        let mut n = 0;
        for ws in self.model.workspaces_on(m) {
            if self.model.is_kept(ws) {
                continue;
            }
            let tiles: Vec<WindowId> = self
                .ws_windows(ws)
                .into_iter()
                .filter(|&id| self.wins[id].leaf.is_some())
                .collect();
            if tiles.len() < 2 {
                continue;
            }
            let keep = self
                .focused
                .filter(|f| tiles.contains(f))
                .or_else(|| {
                    self.workspaces[ws]
                        .focused
                        .and_then(|l| self.tree.window_of(l))
                        .filter(|k| tiles.contains(k))
                })
                .unwrap_or(tiles[0]);
            for id in tiles.into_iter().filter(|&t| t != keep) {
                let app = self.wins[id].w.app_name.clone();
                let Some(to) = self.app_workspace(m, &app) else {
                    continue;
                };
                self.detach(id);
                self.attach(id, to, false);
                n += 1;
            }
            self.relayout(ws);
        }
        if n > 0 {
            self.dirty = true;
            self.status_dirty = true;
        }
        n
    }

    /// `spread_one_each` on every monitor; logs why.
    pub(super) fn spread_one_each_all(&mut self, why: &str) -> usize {
        let mut n = 0;
        for m in self.order.clone() {
            n += self.spread_one_each(m);
        }
        tracing::info!(windows = n, "{why}: one window each");
        n
    }

    /// A rule's workspace for a window that just appeared, made on `m`
    /// because no workspace has the name yet. Kept, as one made by hand
    /// is: its windows are together on purpose, so no spread splits them
    /// and it is there for the app's next window.
    fn rule_ws_make(&mut self, m: MonitorId, name: &str) -> Option<WorkspaceId> {
        match self.new_ws(m, name, true) {
            Ok(ws) => {
                tracing::info!(workspace = %name, monitor = %self.mon_uuid(m), "rule: workspace made");
                Some(ws)
            }
            Err(e) => {
                tracing::warn!(workspace = %name, "rule: no workspace: {e}");
                None
            }
        }
    }

    /// The workspace called `name`, wherever it is, or a new one on `m`
    /// (not kept: it goes when left empty).
    fn create_ws(&mut self, m: MonitorId, name: &str) -> Option<WorkspaceId> {
        let layout = self.cfg.layout.default;
        self.model.resolve(
            m,
            &tatami_protocol::WorkspaceTarget::Name(name.to_string()),
            false,
            &mut creator(&mut self.tree, &mut self.workspaces, layout),
        )
    }

    /// A new workspace called `name` on `m`, hidden; refused when the name
    /// is taken or is not a name.
    fn new_ws(&mut self, m: MonitorId, name: &str, kept: bool) -> Result<WorkspaceId, String> {
        let layout = self.cfg.layout.default;
        let ws = self.model.create(
            m,
            name,
            kept,
            &mut creator(&mut self.tree, &mut self.workspaces, layout),
        )?;
        self.dirty = true;
        self.status_dirty = true;
        Ok(ws)
    }

    /// `workspace-new`: a workspace of its own on `m`, kept, and shown
    /// there at once. Without a name it is called by the lowest free
    /// number and the sheet asks for a name (Esc keeps the number).
    pub(super) fn workspace_new(
        &mut self,
        m: MonitorId,
        name: Option<&str>,
    ) -> Result<WorkspaceId, String> {
        let (name, ask) = match name {
            Some(n) => (n.to_string(), false),
            None => (self.model.free_number(), true),
        };
        let ws = self.new_ws(m, &name, true)?;
        tracing::info!(workspace = %name, monitor = %self.mon_uuid(m), "workspace made");
        let sw = self.model.switch(m, ws);
        self.apply_switch(sw, true);
        self.pointer_to(m, None);
        if ask {
            self.rename_prompt(ws);
        }
        Ok(ws)
    }

    /// Ask on the sheet for `ws`'s name; Enter runs `rename-workspace`.
    pub(super) fn rename_prompt(&mut self, ws: WorkspaceId) {
        let name = self.ws_name(ws).to_string();
        let mon = self.mon_label(self.ws_monitor(ws)).to_string();
        self.prompt_show(
            &format!("Name workspace {name}"),
            &format!(
                "on {mon}: one word, no two workspaces alike (space types -); Esc keeps {name}"
            ),
            &["rename-workspace", &name],
            true,
        );
    }

    /// Call `ws` `to` from now on; a workspace you name is kept.
    pub(super) fn workspace_rename(&mut self, ws: WorkspaceId, to: &str) -> Result<String, String> {
        let from = self.ws_name(ws).to_string();
        self.model.rename(ws, to)?;
        self.model.set_kept(ws, true);
        if let Some(w) = self.workspaces.get_mut(ws) {
            w.name = to.to_string();
        }
        self.status_dirty = true;
        self.dirty = true;
        if from == to {
            return Ok(format!("workspace {to} is kept"));
        }
        tracing::info!(from = %from, to = %to, "workspace renamed");
        if self.model.is_visible(ws) {
            // The name a status bar shows for that monitor changed.
            let monitor = self.mon_uuid(self.ws_monitor(ws));
            self.emit(IpcEvent::WorkspaceChanged {
                monitor,
                workspace: to.to_string(),
                prev: Some(from.clone()),
            });
        }
        Ok(format!("workspace {from} is now {to}"))
    }

    /// Delete `ws`, which must hold no window: one with windows is
    /// refused (move or close them first), and so is a monitor's only
    /// workspace. A shown one gives its monitor back to the workspace
    /// shown before it there, else the first other one.
    pub(super) fn workspace_delete(&mut self, ws: WorkspaceId) -> Result<String, String> {
        let name = self.ws_name(ws).to_string();
        let n = self.wins.values().filter(|m| m.ws == ws).count();
        match n {
            0 => {}
            1 => return Err(format!("{name} has a window; move or close it first")),
            n => return Err(format!("{name} has {n} windows; move or close them first")),
        }
        if self.restore.as_ref().is_some_and(|s| s.holds(ws)) {
            return Err(format!(
                "{name} is waiting for windows a restore is bringing back"
            ));
        }
        let m = self.ws_monitor(ws);
        if self.model.is_visible(ws) {
            let other = self
                .model
                .back_and_forth(m)
                .or_else(|| self.model.workspaces_on(m).into_iter().find(|&o| o != ws));
            let Some(other) = other else {
                let mon = self.mon_label(m);
                return Err(format!("{name} is the only workspace on {mon}"));
            };
            let sw = self.model.switch(m, other);
            let focus = m == self.focused_monitor;
            self.apply_switch(sw, focus);
        }
        self.model.remove(ws);
        if let Some(w) = self.workspaces.remove(ws) {
            self.tree.remove_root(w.root);
        }
        tracing::info!(workspace = %name, "workspace deleted");
        self.status_dirty = true;
        self.dirty = true;
        Ok(format!("deleted workspace {name}"))
    }

    /// Show `ws` on its monitor, focus what it had focused, and bring the
    /// pointer along: a pick on the overview, as a letter brings a window.
    fn show_ws_by_key(&mut self, ws: WorkspaceId) {
        let sw = self.model.switch(self.focused_monitor, ws);
        if sw.noop {
            self.focus_ws(ws);
        } else {
            self.apply_switch(sw, true);
        }
        let m = self.ws_monitor(ws);
        self.pointer_to(m, None);
    }

    /// The first rule that matches: the user's, then `app_workspaces`,
    /// then the built-ins (`Config::rule_for`).
    fn rule_for(
        &self,
        bundle: Option<&str>,
        app: &str,
        title: &str,
    ) -> Option<std::borrow::Cow<'_, tatami_config::Rule>> {
        self.cfg.rule_for(bundle, app, title)
    }

    /// Where a rule sends window `id`: the workspace its rule names, when
    /// one of that name exists (a restore's question; a window that just
    /// appeared makes it in `adopt`).
    fn rule_workspace(&self, id: WindowId) -> Option<WorkspaceId> {
        let w = &self.wins.get(id)?.w;
        let rule = self.rule_for(w.bundle_id.as_deref(), &w.app_name, &w.title)?;
        self.model.find(rule.workspace.as_deref()?)
    }

    // ---- monitors ----------------------------------------------------------

    /// The monitor containing `r`'s centre, else one it touches, else focused.
    fn monitor_for_rect(&self, r: &Rect) -> MonitorId {
        let c = r.center();
        self.order
            .iter()
            .find(|&&m| self.monitors[m].info.frame.contains(c))
            .or_else(|| {
                self.order
                    .iter()
                    .find(|&&m| self.monitors[m].info.frame.intersects(r))
            })
            .copied()
            .unwrap_or(self.focused_monitor)
    }

    fn reorder_monitors(&mut self) {
        let mut order: Vec<MonitorId> = self.monitors.keys().collect();
        order.sort_by(|a, b| {
            let (fa, fb) = (&self.monitors[*a].info.frame, &self.monitors[*b].info.frame);
            fa.x.total_cmp(&fb.x).then(fa.y.total_cmp(&fb.y))
        });
        self.order = order;
        let frames: Vec<Rect> = self.monitors.values().map(|m| m.info.frame).collect();
        for m in self.monitors.values_mut() {
            m.corner = parking::parking_corner(&m.info.frame, &frames);
        }
        self.resolve_forced();
    }

    fn resolve_forced(&mut self) {
        let list: Vec<(MonitorId, &MonitorInfo)> = self
            .order
            .iter()
            .map(|&m| (m, &self.monitors[m].info))
            .collect();
        let mut forced = Vec::new();
        for (name, pats) in &self.cfg.workspaces.monitor_force_assignment {
            if let Some(m) = pats
                .iter()
                .find_map(|p| match_monitor_pattern(p, &list, &self.order))
            {
                forced.push((name.clone(), m));
            }
        }
        self.model.set_forced(forced);
    }

    /// Read `screens()`, match by uuid, add new monitors, drop vanished ones
    /// (their workspaces move, whole and hidden, to a remaining monitor;
    /// names are unique, so nothing merges). Returns the monitors that
    /// took in a workspace with tiles (`spread_monitor`).
    fn sync_screens(&mut self, screens: Vec<MonitorInfo>) -> Vec<MonitorId> {
        let mut received = Vec::new();
        if screens.is_empty() {
            // Display sleep or a reconfiguration in flight; keep what we have.
            return received;
        }
        let mut added = Vec::new();
        let mut seen = Vec::with_capacity(screens.len());
        for info in screens {
            match self
                .monitors
                .iter_mut()
                .find(|(_, m)| m.info.uuid == info.uuid)
            {
                Some((id, m)) => {
                    m.info = info;
                    seen.push(id);
                }
                None => {
                    let id = self.monitors.insert(Mon {
                        info,
                        corner: Corner::BottomRight,
                    });
                    seen.push(id);
                    added.push(id);
                }
            }
        }
        // The monitors that left, left to right as they stood.
        let mut gone: Vec<(f64, MonitorId)> = self
            .monitors
            .iter()
            .filter(|(id, _)| !seen.contains(id))
            .map(|(id, m)| (m.info.frame.x, id))
            .collect();
        gone.sort_by(|a, b| a.0.total_cmp(&b.0));
        for &(_, id) in &gone {
            self.monitors.remove(id);
        }
        self.reorder_monitors();
        let layout = self.cfg.layout.default;
        let arrived: Vec<MonitorId> = self
            .order
            .iter()
            .copied()
            .filter(|m| added.contains(m))
            .collect();
        for &id in &arrived {
            self.model.add_monitor(
                id,
                &mut creator(&mut self.tree, &mut self.workspaces, layout),
            );
        }
        // A dock swap: the monitors that left and the ones that arrived in
        // the same change pair up left to right, so a laptop carried from
        // one desk to another spreads its workspaces across the new
        // monitors instead of piling them all onto the leftmost screen,
        // which at home is the laptop's own. Any left over fold there.
        let fallback = self.order[0];
        for (i, (_, id)) in gone.into_iter().enumerate() {
            let paired = arrived.get(i).copied();
            let into = paired.unwrap_or(fallback);
            let shown = self.model.visible_on(id);
            for ws in self.model.remove_monitor(id, into) {
                if let Some(w) = self.workspaces.get_mut(ws) {
                    w.monitor = into;
                }
                if self.has_tiles(ws) && !received.contains(&into) {
                    received.push(into);
                }
            }
            // A monitor that took another's place shows what that one
            // showed, in place of the empty workspace it arrived with
            // (gone with the next gc); the relayout below parks and shows.
            if let (Some(to), Some(ws)) = (paired, shown) {
                let _ = self.model.switch(to, ws);
            }
        }
        if !self.monitors.contains_key(self.focused_monitor) {
            self.focused_monitor = self
                .order
                .iter()
                .copied()
                .find(|&m| self.monitors[m].info.is_main)
                .unwrap_or(fallback);
        }
        received
    }

    /// `ws` holds at least one tiled window.
    fn has_tiles(&self, ws: WorkspaceId) -> bool {
        self.wins.values().any(|m| m.ws == ws && m.leaf.is_some())
    }

    /// The same monitors, each with the same name, frame, visible frame
    /// and main flag it has now.
    fn screens_unchanged(&self, screens: &[MonitorInfo]) -> bool {
        screens.len() == self.monitors.len()
            && screens
                .iter()
                .all(|s| self.monitors.values().any(|m| m.info == *s))
    }

    // ---- the session: lock, sleep, wake ------------------------------------

    /// Away, or back and not settled yet: screen changes are held, a
    /// focus event does not switch workspaces, and so one window each
    /// cannot turn on (it turns on only from a screen change).
    fn session_held(&self) -> bool {
        self.away.any() || self.settle_until.is_some()
    }

    /// The monitors, left to right, as a log line names them.
    fn monitors_text(&self) -> String {
        let v: Vec<String> = self
            .order
            .iter()
            .map(|&m| format!("{} ({})", self.monitors[m].info.name, self.mon_uuid(m)))
            .collect();
        v.join(", ")
    }

    /// What each monitor shows, as a log line names it.
    fn shown_text(&self, shown: &[(MonitorId, WorkspaceId)]) -> String {
        let v: Vec<String> = shown
            .iter()
            .filter(|(m, ws)| self.monitors.contains_key(*m) && self.workspaces.contains_key(*ws))
            .map(|&(m, ws)| format!("{}: {}", self.mon_label(m), self.ws_name(ws)))
            .collect();
        v.join(", ")
    }

    fn shown_now(&self) -> Vec<(MonitorId, WorkspaceId)> {
        self.order
            .iter()
            .filter_map(|&m| self.model.visible_on(m).map(|ws| (m, ws)))
            .collect()
    }

    fn uuids_sorted(&self) -> Vec<String> {
        let mut v: Vec<String> = self.order.iter().map(|&m| self.mon_uuid(m)).collect();
        v.sort();
        v
    }

    /// The screen locked or unlocked, the Mac or its displays slept or
    /// woke. Both likely causes of a desk found rearranged after an
    /// unlock happen in that window: macOS reports the laptop's screen
    /// alone while an external monitor resyncs (one window each turned on
    /// and spread everything), and apps raise their own windows as the
    /// session comes back (a focus event on a parked window switched its
    /// workspace in). So going away notes what is shown and holds screen
    /// changes and those switches; coming back holds them `SESSION_SETTLE`
    /// longer, then `session_settled` reads the screens once and puts back
    /// what was shown.
    fn on_session(&mut self, ev: crate::platform::SessionEvent) {
        use crate::platform::SessionEvent as S;
        let was = self.away;
        match ev {
            S::Locked => self.away.locked = true,
            S::Sleep => self.away.asleep = true,
            S::ScreensSleep => self.away.screens_asleep = true,
            // A coming back also ends what it cannot outlast: displays
            // awake mean the Mac is, an unlocked screen means both are.
            S::Wake => self.away.asleep = false,
            S::ScreensWake => {
                self.away.screens_asleep = false;
                self.away.asleep = false;
            }
            S::SaverStarted => self.away.saver = true,
            S::SaverStopped => self.away.saver = false,
            S::SwitchedOut => self.away.switched = true,
            S::SwitchedIn => self.away.switched = false,
            S::Unlocked => self.away = Away::default(),
        }
        let back = matches!(
            ev,
            S::Unlocked | S::Wake | S::ScreensWake | S::SaverStopped | S::SwitchedIn
        );
        if self.away.any() && !was.any() {
            self.away_since = Some(self.now);
            // Gone again while settling: what was shown before the first
            // going is the truer picture, and is kept.
            let settling = self.settle_until.take().is_some();
            if !settling || self.before_away.is_none() {
                self.before_away = Some(BeforeAway {
                    monitors: self.uuids_sorted(),
                    shown: self.shown_now(),
                    focused: self.focused,
                    focused_monitor: self.focused_monitor,
                });
            }
            // A change already waiting its 2 s is held with the rest.
            if self.screens_at.take().is_some() {
                self.screens_held = true;
            }
            let shown = self.shown_text(&self.shown_now());
            let focus = self
                .focused
                .and_then(|f| self.wins.get(f))
                .map(|m| m.w.app_label().to_string())
                .unwrap_or_else(|| "none".into());
            tracing::info!(
                event = ?ev,
                away = ?self.away,
                monitors = %self.monitors_text(),
                shown = %shown,
                focus = %focus,
                "session: away; holding screen changes and focus switches"
            );
        } else if !self.away.any() && (was.any() || (back && self.settle_until.is_none())) {
            // Back. A coming back with no going seen (the daemon started
            // while locked, a missed notification) settles all the same:
            // it is when macOS churns screens and focus.
            if self.before_away.is_none() {
                self.before_away = Some(BeforeAway {
                    monitors: self.uuids_sorted(),
                    shown: self.shown_now(),
                    focused: self.focused,
                    focused_monitor: self.focused_monitor,
                });
            }
            self.away_since = None;
            self.settle_until = Some(self.now + SESSION_SETTLE);
            tracing::info!(
                event = ?ev,
                seen_going = was.any(),
                settle_ms = SESSION_SETTLE.as_millis() as u64,
                "session: back; settling before reading the screens"
            );
        } else {
            tracing::info!(event = ?ev, away = ?self.away, "session: noted");
        }
    }

    /// On every app scan. The lock is asked of the system, so a lock or
    /// unlock is noticed whether or not its notification came: 1.14.0's
    /// notifications never reached a daemon at work, and a whole unlock
    /// ran unheld (focus events switched workspaces, a window was taken
    /// for its app's full screen). Only a change is acted on, and only
    /// one the notifications did not already report: around a real lock
    /// the system's flag can lag the notification by a moment either
    /// way. While away for `LOCK_CHECK_AFTER`, a wake or an unlock whose
    /// notification was missed must not hold screens and focus for good:
    /// the clock does not run while the Mac sleeps, so a sleep this old
    /// on it is one that ended (or never began).
    fn session_poll(&mut self) {
        use crate::platform::SessionEvent as S;
        let locked = self.p.screen_locked();
        let before = std::mem::replace(&mut self.polled_locked, locked);
        match locked {
            Some(true) if before != Some(true) && !self.away.locked => {
                tracing::warn!(
                    "session: the system says locked though no lock was reported; taking it as locked"
                );
                self.on_session(S::Locked);
            }
            Some(false) if before == Some(true) && self.away.locked => {
                tracing::warn!(
                    "session: the system says unlocked though no unlock was reported; taking it as unlocked"
                );
                self.on_session(S::Unlocked);
            }
            _ => {}
        }
        if self
            .away_since
            .is_none_or(|t| self.now.duration_since(t) < LOCK_CHECK_AFTER)
        {
            return;
        }
        if self.away.asleep {
            tracing::warn!("session: awake though no wake was reported; taking it as awake");
            self.on_session(S::Wake);
        }
        if self.away.locked && locked == Some(false) {
            tracing::warn!(
                "session: the system says unlocked though no unlock was reported; taking it as unlocked"
            );
            self.on_session(S::Unlocked);
        }
    }

    /// The session has settled: read the screens once. A different set
    /// of monitors from the one before is a real change and is acted on
    /// as any screen change is; the same set (a lock, a wake) puts back
    /// what each monitor showed and the focused window, without a
    /// workspace switch of its own.
    fn session_settled(&mut self) {
        let held = std::mem::take(&mut self.screens_held);
        let Some(before) = self.before_away.take() else {
            if held {
                self.on_screens_changed();
            }
            return;
        };
        let screens = distinct_screens(self.p.screens());
        let mut after: Vec<String> = screens.iter().map(|s| s.uuid.clone()).collect();
        after.sort();
        tracing::info!(
            before = %before.monitors.join(", "),
            after = %after.join(", "),
            changes_held = held,
            "session: settled; the monitors before and after"
        );
        if !screens.is_empty() && after != before.monitors {
            tracing::info!("session: the monitors changed while away; acting on it");
            self.apply_screens(screens);
            return;
        }
        if screens.is_empty() {
            tracing::info!("session: no screens reported; keeping the monitors as they were");
        } else if !self.screens_unchanged(&screens) {
            // The same monitors, arranged or sized anew.
            self.apply_screens(screens);
        }
        self.put_back(before);
        // What was learned while the session was away (a minimum from a
        // write the app could not answer, a window taken for its app's
        // full screen while macOS moved it) is not believed; and once
        // more later, when the apps have moved their windows.
        self.reassert("the session is back");
        self.reassert_at = Some(self.now + REASSERT_AFTER);
    }

    /// Lay every workspace out again from what the window server says,
    /// with every give-up forgotten: a minimum held but not proven
    /// (`Learned`; a proven one is the app's and stays), a
    /// slot given up on (`missed`, `relay`), a hide given up on, and a
    /// hold for an app's own full screen unless it was taken up in calm
    /// and the window still covers its own monitor. A window its app
    /// then puts back over its monitor is held again on that event. Run
    /// when the session settles and after a change of desk, and once
    /// more `REASSERT_AFTER` later: windows left overlapping after an
    /// unlock or a dock had nothing that would ever ask again.
    fn reassert(&mut self, why: &str) {
        if !self.enabled {
            return;
        }
        let live = self.p.live_windows();
        let mut freed = 0usize;
        let mut kept = 0usize;
        let mut forgot = 0usize;
        let ids: Vec<WindowId> = self.wins.keys().collect();
        for id in ids {
            let busy = self.txs.iter().any(|t| t.win == id) || self.drag.is_some_and(|d| d.0 == id);
            let h = self.wins[id].w.handle;
            let at = live
                .iter()
                .find(|l| l.handle == h && l.on_screen)
                .and_then(|l| l.frame);
            let ws = self.wins[id].ws;
            let whole = self.monitors.get(self.ws_monitor(ws)).map(|m| m.info.frame);
            let shown = self.model.is_visible(ws);
            let m = &mut self.wins[id];
            if !busy && let Some(at) = at {
                m.w.frame = at;
                m.w.expected = None;
            }
            if m.app_full {
                let covers = whole.is_some_and(|w| m.w.frame.approx_eq(&w, MATCH_EPS));
                if m.app_full_calm && covers && shown {
                    kept += 1;
                } else {
                    tracing::info!(app = %m.w.app_label(), window = ?m.w.handle, calm = m.app_full_calm, covers, "no longer taking the window for its app's full screen; tiling it again");
                    m.app_full = false;
                    freed += 1;
                }
            }
            if m.learned.until.is_some() {
                forgot += 1;
            }
            m.learned.until = None;
            m.learned.soft = Size::default();
            m.learned.last_soft = Size::default();
            m.w.stubborn = m.learned.min_now();
            m.missed = 0;
            m.relay = false;
            m.hide_tries = 0;
        }
        self.relayout_all();
        tracing::info!(
            freed_from_full_screen = freed,
            kept_full_screen = kept,
            minimums_forgotten = forgot,
            shown = %self.shown_text(&self.shown_now()),
            "layout: laid out again with every give-up forgotten ({why})"
        );
    }

    /// Show again what each monitor showed before the session went away,
    /// lay out the shown workspaces and park the rest, and give the focus
    /// back to the window that had it if it is in sight.
    fn put_back(&mut self, before: BeforeAway) {
        let mut changed = Vec::new();
        for &(m, ws) in &before.shown {
            if !self.monitors.contains_key(m)
                || !self.workspaces.contains_key(ws)
                || self.model.monitor_of(ws) != Some(m)
                || self.model.visible_on(m) == Some(ws)
            {
                continue;
            }
            let was = self
                .model
                .visible_on(m)
                .map(|w| self.ws_name(w).to_string())
                .unwrap_or_default();
            changed.push(format!(
                "{}: {} (was {was})",
                self.mon_label(m),
                self.ws_name(ws)
            ));
            let sw = self.model.switch(m, ws);
            self.apply_switch(sw, false);
        }
        if self.monitors.contains_key(before.focused_monitor) {
            self.focused_monitor = before.focused_monitor;
        }
        // The focus: back on the window that had it. Not when nothing had
        // to be switched back and the window the system has focused is one
        // in sight: that is a click since the unlock as likely as an app's
        // doing, and taking it away would be the theft this guards against.
        let mut focus = String::from("unchanged");
        let target = before.focused.filter(|&id| {
            self.wins.get(id).is_some_and(|m| {
                self.model.is_visible(m.ws) && m.w.kind != WindowKind::NativeFullscreen
            })
        });
        let os = self
            .p
            .focused_window()
            .and_then(|h| self.by_handle.get(&h).copied())
            .filter(|&id| self.model.is_visible(self.wins[id].ws) && !self.wins[id].w.hidden);
        match (target, os) {
            (Some(t), Some(o)) if t == o => {
                if self.note_focused(t) {
                    self.relayout(self.wins[t].ws);
                }
            }
            (_, Some(o)) if changed.is_empty() => {
                focus = format!("left on {} (in sight)", self.wins[o].w.app_label());
                if self.note_focused(o) {
                    self.relayout(self.wins[o].ws);
                }
            }
            (Some(t), _) => {
                focus = self.wins[t].w.app_label().to_string();
                self.focus_window(t);
            }
            (None, _) => {}
        }
        self.relayout_all();
        self.status_dirty = true;
        tracing::info!(
            shown = %self.shown_text(&self.shown_now()),
            switched = %if changed.is_empty() { "none".to_string() } else { changed.join(", ") },
            focus = %focus,
            "session: put back what was shown before"
        );
    }

    fn on_screens_changed(&mut self) {
        // One snapshot for the whole pass. Locking and unlocking the
        // screen reports screen changes too, with no screens at all and
        // then the same ones as before, while the windows' AX elements
        // are still invalid; laying everything out again on those did
        // nothing but fail writes. Nothing changed, nothing to do.
        let screens = distinct_screens(self.p.screens());
        if screens.is_empty() {
            tracing::info!("screens: none reported; keeping the monitors as they were");
            return;
        }
        if self.screens_unchanged(&screens) {
            tracing::debug!("screens: unchanged");
            return;
        }
        self.apply_screens(screens);
    }

    /// Act on a set of screens that is not the one we have.
    fn apply_screens(&mut self, screens: Vec<MonitorInfo>) {
        // Leaving a desk: hand its layout to the daemon before the
        // vanished monitor's workspaces are folded into the rest, so what
        // is filed is the arrangement as it was, not the fallback.
        let before = self.desk_id();
        let now_present: Vec<&str> = screens.iter().map(|s| s.uuid.as_str()).collect();
        let changing = tatami_state::desk_id_of(&now_present) != before;
        // Empty workspaces made or named by hand belong to the desk they
        // were made on (`desk_strays`): they stay behind in its file.
        let strays = if changing {
            self.desk_strays()
        } else {
            Vec::new()
        };
        // Filed when it has a file to bring up to date, or stood long
        // enough to have been arranged, or has workspaces to leave in it:
        // unfiled, they would be lost rather than left behind.
        let filing = changing
            && (self.desks.iter().any(|d| d.id == before)
                || self.now.duration_since(self.desk_since) >= DESK_FILE_AFTER
                || !strays.is_empty());
        let saved = filing.then(|| Box::new(self.snapshot()));
        if changing {
            self.desk_since = self.now;
            // Another desk: a window on a fullscreen Space of a monitor
            // that left is somewhere only Mission Control finds. Each
            // comes back to the desktop, onto its workspace, where the
            // keys reach it; the desk's saved layout, if it has one,
            // then gives it its slot.
            let natives: Vec<WindowId> = self
                .wins
                .iter()
                .filter(|(_, m)| m.w.kind == WindowKind::NativeFullscreen)
                .map(|(id, _)| id)
                .collect();
            for id in natives {
                self.leave_fullscreen(id);
            }
        }
        // Fewer monitors: the workspaces of the ones that left move to the
        // rest whole (names are unique; nothing merges), and a laptop on
        // its own would show a big monitor's row of tiles squeezed onto
        // its screen. Where tiles arrived, the tiles of every workspace
        // tatami made on its own go one per workspace instead, saved desk
        // or not; a workspace made or named by hand stays whole (its
        // windows are together on purpose: a rule's, the user's). A
        // saved desk's restore then puts back the windows it knows and
        // spreads the rest the same way (`spread`).
        let spread = changing
            && screens.len() < self.monitors.len()
            && self.cfg.desks.fewer_monitors == tatami_config::FewerMonitors::Spread;
        let received = self.sync_screens(screens);
        // Filed with the desk left (`saved` above) and back with it when
        // it returns (its restore makes them again, kept); not shown here.
        let left_behind = self.drop_strays(&strays);
        let mut spread_on = Vec::new();
        // One window each in force now: the laptop alone after the last
        // other monitor left (or `always`). Turning on spreads every
        // monitor's windows one per workspace, by app name; already on, a
        // fold's tiles are spread the same way, not into numbered
        // workspaces. Workspaces made or named by hand stay whole either
        // way. Turning off (a monitor plugged in) merges nothing back.
        let was_each = self.one_each_on;
        self.one_each_on = self.one_each_now();
        if self.one_each_on {
            let on = if !was_each {
                self.order.clone()
            } else if spread {
                received
            } else {
                Vec::new()
            };
            for m in on {
                let n = self.spread_one_each(m);
                tracing::info!(monitor = %self.mon_uuid(m), windows = n, "screens: one window each");
                spread_on.push(m);
            }
        } else if spread {
            for m in received {
                let n = self.spread_monitor(m);
                tracing::info!(monitor = %self.mon_uuid(m), windows = n, "screens: spread the folded tiles");
                spread_on.push(m);
            }
        }
        // The window you were in came along hidden: its workspace is the
        // one shown, so the keys and your eyes are on the same window.
        if let Some(ws) = self.focused.and_then(|f| self.wins.get(f)).map(|m| m.ws)
            && !self.model.is_visible(ws)
            && self.enabled
        {
            let m = self.ws_monitor(ws);
            let sw = self.model.switch(m, ws);
            self.apply_switch(sw, false);
        }
        // A desk never saved has nothing for the daemon to hand back; it
        // starts the way the config says a window should.
        let has_file = self.desks.iter().any(|d| d.id == self.desk_id());
        let mut own = false;
        if changing && !self.one_each_on && !has_file {
            own = self.spread_unsaved_desk(&spread_on);
        }
        if let Some(id) = self.focused {
            self.focused_monitor = self.ws_monitor(self.wins[id].ws);
        }
        // Laid out with every give-up forgotten, and once more when the
        // apps have moved their windows for the new monitors.
        self.reassert("the monitors changed");
        self.reassert_at = Some(self.now + REASSERT_AFTER);
        if changing {
            // The one line that says what this change of desk did, kept
            // a day in the log (`logtrim`): the evidence of a dock that
            // went wrong was gone by the time anyone looked.
            let mut decided: Vec<String> = Vec::new();
            if !spread_on.is_empty() {
                decided.push(format!(
                    "{} on {} monitor(s)",
                    if self.one_each_on {
                        "one window each"
                    } else {
                        "spread the folded tiles"
                    },
                    spread_on.len()
                ));
            }
            if own {
                decided.push("each app its own workspace".into());
            }
            if !left_behind.is_empty() {
                decided.push(format!(
                    "left with the desk it was made on: {}",
                    left_behind.join(", ")
                ));
            }
            decided.push(if has_file {
                "its saved layout is restored next".into()
            } else {
                "no saved layout for it".into()
            });
            tracing::info!(
                from = %before,
                to = %self.desk_id(),
                monitors = %self.monitors_text(),
                "desk change decided: {}",
                decided.join("; ")
            );
        }
        // Rare, and the one record of what a desk looked like when a
        // report comes in from another set of monitors.
        let listing: Vec<String> = self
            .order
            .iter()
            .enumerate()
            .map(|(i, &m)| {
                let info = &self.monitors[m].info;
                let f = &info.frame;
                format!(
                    "{} {} {}x{}{:+}{:+} {}",
                    i + 1,
                    info.name,
                    f.w,
                    f.h,
                    f.x,
                    f.y,
                    info.uuid
                )
            })
            .collect();
        tracing::info!("screens: {}", listing.join("; "));
        let monitors = self.order.iter().map(|&m| self.mon_uuid(m)).collect();
        self.emit(IpcEvent::MonitorsChanged { monitors });
        self.gc();
        self.status_dirty = true;
        self.dirty = true;
        if changing {
            let to = self.desk_id();
            tracing::info!(
                to = %self.desk_name(),
                filed = saved.is_some(),
                "desk changed"
            );
            self.out.push(Outcome::DeskChanged {
                from: before,
                saved,
                to,
                spread,
            });
        }
    }

    /// The workspaces that belong to the desk present and to no other: made
    /// or named by hand (`kept`), holding nothing at all (no window in any
    /// state, no restore placeholder), and not named by the config
    /// (`protected_names`: `persistent`, a rule's or an `app_workspaces`
    /// workspace, which are the same everywhere). On a change of desk they
    /// stay in the file of the desk they were made on instead of following
    /// the laptop: a `chat` made at the office is an empty line in the
    /// overview at home. One that holds a window always travels with it.
    fn desk_strays(&self) -> Vec<WorkspaceId> {
        let protected = self.protected_names();
        self.model
            .all()
            .into_iter()
            .filter(|&ws| {
                self.model.is_kept(ws)
                    && self.ws_empty(ws, &[])
                    && !protected.iter().any(|n| n == self.ws_name(ws))
            })
            .collect()
    }

    /// Forget `strays` (`desk_strays`, taken before the change), each
    /// still empty; a monitor showing one shows another of its own (the
    /// one shown before, else any not going), else a new one. Not laid
    /// out. Returns the names dropped.
    fn drop_strays(&mut self, strays: &[WorkspaceId]) -> Vec<String> {
        let mut names = Vec::new();
        for &ws in strays {
            if !self.workspaces.contains_key(ws) || !self.ws_empty(ws, &[]) {
                continue;
            }
            if self.model.is_visible(ws) {
                let m = self.ws_monitor(ws);
                let other = self
                    .model
                    .back_and_forth(m)
                    .filter(|o| !strays.contains(o))
                    .or_else(|| {
                        self.model
                            .workspaces_on(m)
                            .into_iter()
                            .find(|o| *o != ws && !strays.contains(o))
                    });
                if let Some(o) = other {
                    // Visibility only; the relayout after the change of
                    // desk parks and shows.
                    let _ = self.model.switch(m, o);
                    if let Some(w) = self.workspaces.get_mut(o) {
                        w.monitor = m;
                    }
                }
            }
            names.push(self.ws_name(ws).to_string());
            let layout = self.cfg.layout.default;
            let shown = self.model.remove_shown(
                ws,
                &mut creator(&mut self.tree, &mut self.workspaces, layout),
            );
            if let Some(r) = shown
                && let Some(m) = self.model.monitor_of(r)
                && let Some(w) = self.workspaces.get_mut(r)
            {
                w.monitor = m;
            }
            if let Some(w) = self.workspaces.remove(ws) {
                self.tree.remove_root(w.root);
            }
        }
        if !names.is_empty() {
            tracing::info!(
                workspaces = %names.join(", "),
                "desk: empty workspaces made by hand stay with the desk they were made on"
            );
            self.overview_stale = true;
            self.status_dirty = true;
            self.dirty = true;
        }
        names
    }

    /// No workspace tatami made on `m` keeps more than one tile: each
    /// extra goes to a free workspace of its own, the one focused there
    /// (else the first) staying. When the extras outnumber the free
    /// workspaces, every such tile on `m` is grouped by app instead, one
    /// app per workspace. Floating windows stay, and so does every window
    /// of a workspace made or named by hand. The focused window's
    /// workspace is shown. Returns how many tiles moved. Does not lay out
    /// the workspaces that kept theirs.
    fn spread_monitor(&mut self, m: MonitorId) -> usize {
        let mut extras = Vec::new();
        let mut all = Vec::new();
        for ws in self.model.workspaces_on(m) {
            if self.model.is_kept(ws) {
                continue;
            }
            let tiles: Vec<WindowId> = self
                .ws_windows(ws)
                .into_iter()
                .filter(|&id| self.wins[id].leaf.is_some())
                .collect();
            if tiles.len() > 1 {
                let keep = self.workspaces[ws]
                    .focused
                    .and_then(|l| self.tree.window_of(l))
                    .filter(|k| tiles.contains(k))
                    .unwrap_or(tiles[0]);
                extras.extend(tiles.iter().copied().filter(|&t| t != keep));
            }
            all.extend(tiles);
        }
        if extras.is_empty() {
            return 0;
        }
        let moving = if extras.len() <= self.free_names(m, &extras) {
            extras
        } else {
            all
        };
        for &id in &moving {
            self.detach(id);
        }
        let n = moving.len();
        self.place_spread(m, moving);
        let focused_here = self
            .focused
            .and_then(|f| self.wins.get(f))
            .map(|w| w.ws)
            .filter(|&ws| self.ws_monitor(ws) == m);
        let show = focused_here.or_else(|| {
            let vis = self.visible_ws(m).filter(|&ws| self.has_tiles(ws));
            vis.or_else(|| {
                self.model
                    .workspaces_on(m)
                    .into_iter()
                    .find(|&ws| self.has_tiles(ws))
            })
        });
        if let Some(ws) = show
            && !self.model.is_visible(ws)
        {
            let sw = self.model.switch(m, ws);
            self.apply_switch(sw, false);
        }
        self.dirty = true;
        n
    }

    /// Put detached tiles `ids`, all of monitor `m`, into `m`'s free
    /// workspaces (`free_workspace`): one each when they all fit, else one
    /// app's windows per workspace. Past the free ones the rest share the
    /// visible workspace. Does not lay out.
    fn place_spread(&mut self, m: MonitorId, ids: Vec<WindowId>) {
        let groups: Vec<Vec<WindowId>> = if ids.len() <= self.free_names(m, &ids) {
            ids.iter().map(|&id| vec![id]).collect()
        } else {
            let mut by_app: Vec<(String, Vec<WindowId>)> = Vec::new();
            for &id in &ids {
                let key = app_key(&self.wins[id].w);
                match by_app.iter_mut().find(|g| g.0 == key) {
                    Some(g) => g.1.push(id),
                    None => by_app.push((key, vec![id])),
                }
            }
            by_app.into_iter().map(|g| g.1).collect()
        };
        for group in groups {
            // Past the free ones, the visible one; never into a workspace
            // made or named by hand, which holds what it holds on purpose.
            let to = self
                .free_workspace(m, &ids)
                .or_else(|| self.visible_ws(m).filter(|&v| !self.model.is_kept(v)));
            for id in group {
                // Never left out of every tree: with no workspace to go
                // to, back to the one it came from.
                let ws = to.unwrap_or(self.wins[id].ws);
                self.attach(id, ws, false);
            }
        }
    }

    /// `ws` holds nothing: no tile, no placeholder for a window a restore
    /// is waiting for, no float, and no window other than those in
    /// `moving` (detached for a spread, they still name the workspace
    /// they left).
    fn ws_free(&self, ws: WorkspaceId, moving: &[WindowId]) -> bool {
        let Some(w) = self.workspaces.get(ws) else {
            return false;
        };
        !self.model.is_kept(ws)
            && self.tree.children(w.root).is_empty()
            && w.floating.is_empty()
            && !self.restore.as_ref().is_some_and(|s| s.holds(ws))
            && !self
                .wins
                .iter()
                .any(|(id, m)| m.ws == ws && !moving.contains(&id))
    }

    /// `ws` has nothing to show: like `ws_free`, except that a window
    /// out of sight (minimised, or hidden or put away by its app) does
    /// not count. Such a window still names the workspace, which `gc`
    /// therefore keeps for its return. One minimised by Tatami because it
    /// would not hide (`shelved`) is shown with its workspace and counts.
    fn ws_vacant(&self, ws: WorkspaceId) -> bool {
        let Some(w) = self.workspaces.get(ws) else {
            return false;
        };
        !self.model.is_kept(ws)
            && self.tree.children(w.root).is_empty()
            && w.floating.is_empty()
            && !self.restore.as_ref().is_some_and(|s| s.holds(ws))
            && self
                .wins
                .values()
                .all(|m| m.ws != ws || (m.w.away() && !m.shelved))
    }

    /// How many of `auto_names` are free on `m` (`ws_free`) or not taken
    /// by any workspace yet.
    fn free_names(&self, m: MonitorId, moving: &[WindowId]) -> usize {
        self.auto_names()
            .iter()
            .filter(|name| match self.model.find(name) {
                Some(ws) => self.ws_monitor(ws) == m && self.ws_free(ws, moving),
                None => true,
            })
            .count()
    }

    /// The first of `auto_names` that is free on `m` (`ws_free`), made
    /// when no workspace has the name yet.
    fn free_workspace(&mut self, m: MonitorId, moving: &[WindowId]) -> Option<WorkspaceId> {
        for name in &self.auto_names() {
            match self.model.find(name) {
                Some(ws) if self.ws_monitor(ws) == m && self.ws_free(ws, moving) => {
                    return Some(ws);
                }
                Some(_) => continue,
                None => match self.create_ws(m, name) {
                    Some(ws) if self.ws_monitor(ws) == m => return Some(ws),
                    _ => continue,
                },
            }
        }
        None
    }

    /// Arriving on a desk never saved, with `new_window = "own"`: on each
    /// monitor every app gets a workspace of its own, its windows tiled
    /// together there, as macOS groups windows by app. The fold alone
    /// piles the vanished monitors' windows into one workspace by name,
    /// and a laptop on its own would show them all at once; one per
    /// window would run past nine. Floating windows stay; past the named
    /// workspaces the rest share the visible one. A monitor whose
    /// workspaces already hold one app each is left alone, and so is one
    /// in `spread` (a fold just put its tiles one per workspace).
    /// Returns whether any monitor's windows were regrouped.
    fn spread_unsaved_desk(&mut self, spread: &[MonitorId]) -> bool {
        if !self.own_mode() {
            return false;
        }
        let mut moved = false;
        for m in self.order.clone() {
            if spread.contains(&m) {
                continue;
            }
            // Apps in order of first appearance, each with its windows.
            // A workspace made or named by hand keeps what it holds.
            let mut groups: Vec<(String, Vec<WindowId>)> = Vec::new();
            let mut tidy = true;
            for ws in self.model.workspaces_on(m) {
                if self.model.is_kept(ws) {
                    continue;
                }
                let mut apps_here: Vec<String> = Vec::new();
                for id in self.ws_windows(ws) {
                    if self.wins[id].leaf.is_none() {
                        continue;
                    }
                    let key = app_key(&self.wins[id].w);
                    match groups.iter_mut().find(|g| g.0 == key) {
                        Some(g) => {
                            // Seen in an earlier workspace: the app is split.
                            tidy &= g.1.iter().all(|&o| self.wins[o].ws == ws);
                            g.1.push(id);
                        }
                        None => groups.push((key.clone(), vec![id])),
                    }
                    if !apps_here.contains(&key) {
                        apps_here.push(key);
                    }
                }
                tidy &= apps_here.len() <= 1;
            }
            if tidy {
                continue;
            }
            moved = true;
            for g in &groups {
                for &id in &g.1 {
                    self.detach(id);
                }
            }
            let mut show = None;
            let moving: Vec<WindowId> = groups.iter().flat_map(|g| g.1.clone()).collect();
            for (_, ids) in groups {
                let app = self.wins[ids[0]].w.app_name.clone();
                let Some(ws) = self
                    .own_workspace(m, &app, false, &moving)
                    .map(|(ws, _)| ws)
                    .or_else(|| self.visible_ws(m).filter(|&v| !self.model.is_kept(v)))
                else {
                    // Nowhere free: back where each came from.
                    for id in ids {
                        let ws = self.wins[id].ws;
                        self.attach(id, ws, false);
                    }
                    continue;
                };
                for id in ids {
                    self.attach(id, ws, false);
                    if self.focused == Some(id) || show.is_none() {
                        show = Some(ws);
                    }
                }
            }
            if let Some(ws) = show
                && !self.model.is_visible(ws)
            {
                let sw = self.model.switch(m, ws);
                self.apply_switch(sw, false);
            }
        }
        moved
    }

    // ---- apps and adoption -------------------------------------------------

    fn observe(&mut self, info: AppInfo) {
        let pid = info.pid;
        let ok = self.p.observe_app(pid).is_ok();
        let app = self.apps.entry(pid).or_insert(App {
            info,
            observed: false,
        });
        app.observed |= ok;
    }

    /// Observe every running app and adopt windows we don't know yet, left to
    /// right so initial tiles keep their on-screen order.
    /// Control is where the pointer is. Before a key chord or command runs,
    /// the monitor under the mouse becomes the focused monitor, and if the
    /// focused window is elsewhere, that monitor's own focused (or first)
    /// window takes over without being raised. macOS's own idea of focus is
    /// unreliable here (stale app records, floating utility windows), and
    /// this is also what the user expects on a four-monitor desk.
    fn follow_mouse(&mut self) {
        let Some(m) = self.monitor_under_mouse() else {
            return;
        };
        let on_it = self
            .focused
            .and_then(|f| self.wins.get(f))
            .is_some_and(|w| self.ws_monitor(w.ws) == m);
        if on_it {
            return;
        }
        if self.focused_monitor != m {
            self.focused_monitor = m;
            self.status_dirty = true;
        }
        let pick = self.model.visible_on(m).and_then(|ws| {
            self.workspaces[ws]
                .focused
                .and_then(|l| self.tree.window_of(l))
                .or_else(|| self.ws_windows(ws).into_iter().next())
        });
        match pick {
            Some(id) => {
                self.note_focused(id);
            }
            None => {
                self.focused = None;
                self.broadcast_focus();
            }
        }
    }

    /// A hand-dragged tile has come to rest. Dropped on another monitor it
    /// moves there; dropped over a sibling tile the two swap; otherwise it
    /// snaps back. (Resizing by hand also ends here and snaps back.) A
    /// floating window dropped on another monitor joins the workspace
    /// showing there and is otherwise left alone: a float that kept its
    /// old workspace was hidden with it, and shown again fitted into the
    /// old monitor.
    fn settle_drag(&mut self) {
        let Some((id, at, by_hand)) = self.drag else {
            return;
        };
        if at > self.now {
            return;
        }
        self.drag = None;
        let Some(m) = self.wins.get(id) else {
            return;
        };
        let floating = m.w.kind == WindowKind::Floating;
        if !m.w.kind.in_tree() && !floating {
            return;
        }
        let (ws, c) = (m.ws, m.w.frame.center());
        let home = self.ws_monitor(ws);
        let there = self
            .monitors
            .iter()
            .find(|(_, mon)| mon.info.frame.contains(c))
            .map(|(i, _)| i);
        if let Some(tm) = there
            && tm != home
            && let Some(to) = self.visible_ws(tm)
        {
            if floating {
                // Already where the user put it; only its workspace follows.
                self.detach(id);
                self.attach(id, to, false);
                self.dirty = true;
                self.gc();
            } else if let Err(e) = self.move_node(id, to, true) {
                tracing::debug!("drag to monitor: {e}");
                self.relayout(ws);
            }
            return;
        }
        if floating {
            return;
        }
        // Only the user's own drag swaps tiles. An app resizing its own
        // window over a neighbour (Teams opening a meeting, Zoom changing
        // views) swapped them, and the layout seemed to shuffle by itself.
        if !by_hand {
            tracing::debug!(app = %self.wins[id].w.app_label(), window = ?self.wins[id].w.handle, "app moved its own tile; laying it out again");
            self.relayout(ws);
            return;
        }
        let other = self.ws_windows(ws).into_iter().find(|&o| {
            o != id && {
                let w = &self.wins[o];
                w.leaf.is_some() && w.w.expected.unwrap_or(w.w.frame).contains(c)
            }
        });
        if let Some(o) = other
            && let (Some(a), Some(b)) = (self.wins[id].leaf, self.wins[o].leaf)
        {
            self.tree.swap_leaves(a, b);
        }
        self.relayout(ws);
    }

    /// The monitor containing the pointer.
    fn monitor_under_mouse(&self) -> Option<MonitorId> {
        let p = self.p.mouse_location()?;
        self.monitors
            .iter()
            .find(|(_, m)| m.info.frame.contains(p))
            .map(|(id, _)| id)
    }

    /// Observe and adopt only apps we have not seen; cheap enough to run
    /// every few seconds (one window-server query, AX only for new pids).
    /// Forget apps whose process is gone. The terminate notification is
    /// not delivered for every quit, and the rescans only ever add.
    fn sweep_dead_apps(&mut self) {
        let mut pids: Vec<i32> = self.apps.keys().copied().collect();
        pids.extend(self.wins.values().map(|m| m.w.pid));
        pids.sort_unstable();
        pids.dedup();
        for pid in pids {
            if !self.p.app_alive(pid) {
                let name = self
                    .apps
                    .get(&pid)
                    .map(|a| {
                        a.info
                            .bundle_id
                            .clone()
                            .unwrap_or_else(|| a.info.name.clone())
                    })
                    .unwrap_or_default();
                tracing::info!(pid, app = %name, "app is gone without a terminate notification; forgetting its windows");
                self.on_app_terminated(pid);
            }
        }
    }

    /// A managed window the window server no longer has is gone, whatever
    /// its app said. Chromium (Chrome, and every Electron app: Bruno, VS
    /// Code, Teams) closes windows without the destroy notification often
    /// enough that a tile stayed for a window that was not there. The
    /// window server needs no Accessibility, so a lock does not blind it;
    /// still, a list with none of our windows in it is one that is not
    /// answering about us, and is not believed.
    fn sweep_vanished_windows(&mut self) {
        let live = self.p.live_windows();
        if live.is_empty() {
            return;
        }
        self.pick_up_missed(&live);
        self.left_alone
            .retain(|h| live.iter().any(|l| l.handle == *h));
        let ours: Vec<(WindowId, WindowHandle)> =
            self.wins.iter().map(|(id, m)| (id, m.w.handle)).collect();
        let listed = |h: WindowHandle| live.iter().any(|l| l.handle == h);
        if !ours.iter().any(|&(_, h)| listed(h)) {
            return;
        }
        for (id, h) in ours {
            if !listed(h) {
                let m = &self.wins[id].w;
                tracing::info!(app = %m.app_label(), window = ?m.handle, "the window server no longer has the window; forgetting it");
                self.forget_window(id);
            }
        }
        self.sweep_hidden_windows(&live);
        self.sweep_misplaced(&live);
        self.sweep_native_fullscreen();
    }

    /// A window on screen that we never managed, of an app we observe, is
    /// one whose create event never came (Outlook showing its Inbox
    /// again) or one a scan could not see (`AXWindows` lists the current
    /// Space only, so a scan from a fullscreen Space misses the desktop).
    /// Nothing else would ever look for it again. Seen on two sweeps in a
    /// row (a create event may still be on its way), its app is asked for
    /// its windows; what that does not turn into a window of ours is not
    /// asked about again.
    fn pick_up_missed(&mut self, live: &[LiveWindow]) {
        let unknown: Vec<(WindowHandle, i32)> = live
            .iter()
            .filter(|l| l.on_screen && l.normal && !self.by_handle.contains_key(&l.handle))
            .filter(|l| self.apps.get(&l.pid).is_some_and(|a| a.observed))
            .map(|l| (l.handle, l.pid))
            .collect();
        self.passed_over
            .retain(|h| live.iter().any(|l| l.handle == *h));
        let mut ask: Vec<i32> = Vec::new();
        for &(h, pid) in &unknown {
            if self.unknown_seen.contains(&h)
                && !self.passed_over.contains(&h)
                && !ask.contains(&pid)
            {
                ask.push(pid);
            }
        }
        self.unknown_seen = unknown.iter().map(|u| u.0).collect();
        if ask.is_empty() {
            return;
        }
        let mut touched: Vec<WorkspaceId> = Vec::new();
        for &pid in &ask {
            for info in self.p.app_windows(pid) {
                if self.by_handle.contains_key(&info.handle) {
                    continue;
                }
                let h = info.handle;
                self.adopt(info, false);
                if let Some(&id) = self.by_handle.get(&h) {
                    let m = &self.wins[id];
                    tracing::info!(app = %m.w.app_label(), window = ?h, "a window nobody announced is on screen; managing it");
                    if !touched.contains(&m.ws) {
                        touched.push(m.ws);
                    }
                }
            }
        }
        for &(h, pid) in &unknown {
            if ask.contains(&pid)
                && !self.by_handle.contains_key(&h)
                && !self.passed_over.contains(&h)
            {
                self.passed_over.push(h);
            }
        }
        for ws in touched {
            self.relayout(ws);
        }
    }

    /// A window its app hid (Cmd-H) or put away without closing it (Teams'
    /// close button) stays in the window server's list, off screen, and
    /// kept as a tile it was a hole in the layout that nobody could see
    /// into. Off screen on `HIDDEN_AFTER` rescans in a row it leaves the
    /// layout, as a minimized window does; back on screen it rejoins.
    /// Believed only for a monitor where another window of ours is on
    /// screen (a parked one counts): behind a fullscreen Space, or around
    /// a lock, every window is off screen and none of them is hidden. A
    /// window covering a whole monitor may be a fullscreen Space's own and
    /// is no such evidence.
    fn sweep_hidden_windows(&mut self, live: &[LiveWindow]) {
        let on = |h: WindowHandle| live.iter().any(|l| l.handle == h && l.on_screen);
        let mut answering: Vec<MonitorId> = Vec::new();
        for m in self.wins.values() {
            let mon = self.ws_monitor(m.ws);
            if m.w.kind != WindowKind::NativeFullscreen
                && !m.w.minimized
                && on(m.w.handle)
                && !self.covers_monitor(&m.w.frame)
                && !answering.contains(&mon)
            {
                answering.push(mon);
            }
        }
        let ids: Vec<WindowId> = self.wins.keys().collect();
        for id in ids {
            let mon = self.ws_monitor(self.wins[id].ws);
            let m = &mut self.wins[id];
            if m.shelved && m.w.minimized {
                // Minimised by `shelve`: an app that said yes and left the
                // window on screen gets it back as a tile of its hidden
                // workspace, asked to hide as before, never minimised again.
                if !on(m.w.handle) {
                    m.off_screen = 0;
                    continue;
                }
                m.off_screen = m.off_screen.saturating_add(1);
                if m.off_screen >= HIDDEN_AFTER {
                    m.off_screen = 0;
                    tracing::info!(app = %m.w.app_label(), window = ?m.w.handle, "the window said it was minimised and is still on screen; asking it to hide again");
                    self.set_away(id, |w| w.minimized = false);
                }
                continue;
            }
            if m.w.minimized || !(m.w.kind.in_tree() || m.w.kind == WindowKind::Floating) {
                m.off_screen = 0;
                continue;
            }
            if on(m.w.handle) {
                m.off_screen = 0;
                if m.w.hidden {
                    tracing::info!(app = %m.w.app_label(), window = ?m.w.handle, "a hidden window is back on screen; tiling it again");
                    self.set_away(id, |w| w.hidden = false);
                }
                continue;
            }
            if m.w.hidden || !answering.contains(&mon) {
                continue;
            }
            m.off_screen = m.off_screen.saturating_add(1);
            if m.off_screen >= HIDDEN_AFTER {
                tracing::info!(app = %m.w.app_label(), window = ?m.w.handle, "window is on no screen (its app hid it); taking it out of the layout");
                self.set_away(id, |w| w.hidden = true);
            }
        }
    }

    /// A window on screen where its workspace says it is not: in view
    /// with its workspace hidden, or parked with its workspace showing.
    /// Everything else here believes the app: a frame write that
    /// answered success, the frame read back after it, the move events.
    /// An app that says it moved a window and did not, or moves one back
    /// without an event, left it in front of the workspace switched to
    /// (Chrome over one of two tiles, the other tile raised beside it)
    /// until the next switch. The window server's own frame settles it,
    /// on every rescan, and the workspace is laid out again from what is
    /// true. Windows with a write still being checked, or in the user's
    /// hand, are left to that.
    fn sweep_misplaced(&mut self, live: &[LiveWindow]) {
        if !self.enabled {
            return;
        }
        let mons: Vec<Rect> = self.monitors.values().map(|m| m.info.frame).collect();
        let mut again: Vec<WorkspaceId> = Vec::new();
        for l in live.iter().filter(|l| l.on_screen) {
            let (Some(at), Some(&id)) = (l.frame, self.by_handle.get(&l.handle)) else {
                continue;
            };
            let m = &self.wins[id];
            if m.w.away()
                || !(m.w.kind.in_tree() || m.w.kind == WindowKind::Floating)
                || self.txs.iter().any(|t| t.win == id)
                || self.drag.is_some_and(|d| d.0 == id)
            {
                continue;
            }
            // Its app's own full screen, on the way in, still, or out:
            // never "out of its slot". The event that says so can be
            // missed, or swallowed by a write in flight.
            if self.app_fullscreen(id, at) {
                continue;
            }
            let m = &self.wins[id];
            let shown = self.model.is_visible(m.ws);
            if parking::is_parked(&at, &mons) != shown {
                // Hidden and parked, or shown and in view. A tile on show
                // must still be in its slot: an app that resizes its own
                // window sends no event for it at times (Teams, Zoom), and
                // a write it errored on until it gave up (`relay`) is
                // asked again here.
                let off = m.missed < SLOT_TRIES
                    && m.slot.is_some_and(|s| !satisfied(&m.w, &at, &s, MATCH_EPS));
                if !(shown && m.w.kind.in_tree() && (off || m.relay)) {
                    continue;
                }
                if !at.approx_eq(&m.w.frame, MATCH_EPS) {
                    tracing::info!(
                        app = %m.w.app_label(),
                        window = ?m.w.handle,
                        at = ?at,
                        believed = ?m.w.frame,
                        "tile is out of its slot; laying its workspace out again"
                    );
                }
            } else if !at.approx_eq(&m.w.expected.unwrap_or(m.w.frame), MATCH_EPS) {
                // Where we put it and still wrong: a hide that was given up
                // on, asked again here without a word. Anywhere else is news.
                tracing::info!(
                    app = %m.w.app_label(),
                    window = ?m.w.handle,
                    at = ?at,
                    believed = ?m.w.frame,
                    shown,
                    "window is not where its app said; laying its workspace out again"
                );
            }
            let m = &mut self.wins[id];
            m.w.frame = at;
            m.w.expected = None;
            if !again.contains(&m.ws) {
                again.push(m.ws);
            }
        }
        for ws in again {
            self.relayout(ws);
        }
    }

    /// Ask a window in native fullscreen back onto the desktop (a
    /// restore, a change of desk). Its Space does not survive a change of
    /// monitors in any place the user finds again, and a layout cannot
    /// hold a window that is not on the desktop; back on it, the window
    /// takes the slot kept for it (`check_native_fullscreen`).
    fn leave_fullscreen(&mut self, id: WindowId) {
        let m = &mut self.wins[id];
        if m.w.kind != WindowKind::NativeFullscreen {
            return;
        }
        m.unfull = LEAVE_FULLSCREEN_TRIES;
        self.ask_out_of_fullscreen(id);
    }

    fn ask_out_of_fullscreen(&mut self, id: WindowId) {
        let m = &mut self.wins[id];
        match self.p.set_fullscreen(m.w.handle, false) {
            Ok(()) => {
                tracing::info!(app = %m.w.app_label(), window = ?m.w.handle, "asked the window out of native fullscreen");
                m.unfull = m.unfull.saturating_sub(1);
            }
            Err(e) => {
                tracing::debug!(app = %m.w.app_label(), window = ?m.w.handle, "cannot leave fullscreen yet: {e}");
                // A window that answers and still refuses will not be
                // talked round; one that does not answer is behind a
                // lock, and is asked for as long as that lasts.
                if self.p.window_fullscreen(m.w.handle).is_some() {
                    m.unfull = m.unfull.saturating_sub(1);
                }
            }
        }
    }

    /// A frame event is the usual sign of native fullscreen coming or
    /// going, but one can be missed (it arrives while a write of ours is
    /// in flight, or the app sends none); a tile filling its whole monitor,
    /// and every window already in fullscreen, are asked again here.
    fn sweep_native_fullscreen(&mut self) {
        let due: Vec<WindowId> = self
            .wins
            .iter()
            .filter(|(_, m)| {
                m.w.kind == WindowKind::NativeFullscreen
                    || (m.w.kind.in_tree() && !m.w.away() && self.covers_monitor(&m.w.frame))
            })
            .map(|(id, _)| id)
            .collect();
        for id in due {
            self.check_native_fullscreen(id);
            // Still there, and wanted on the desktop: asked again, and
            // past the last try the slot kept for it is given up.
            if self.wins[id].w.kind != WindowKind::NativeFullscreen {
                continue;
            }
            if self.wins[id].unfull > 0 {
                self.ask_out_of_fullscreen(id);
            } else {
                self.drop_held(id);
            }
        }
    }

    /// `r` is some monitor's whole frame, menu bar and all: what a native
    /// fullscreen window looks like. A tile does only when it is alone on
    /// a monitor with no menu bar and no gaps.
    fn covers_monitor(&self, r: &Rect) -> bool {
        self.monitors
            .values()
            .any(|m| m.info.frame.approx_eq(r, MATCH_EPS))
    }

    /// A tile its app has made cover a whole monitor itself, menu bar
    /// and all, without macOS's fullscreen: Ply's own full screen
    /// (Control-Command-F) is a borderless window the size of the
    /// monitor on the desktop's Space, with `AXFullScreen` false. Laid
    /// out again, its position write landed and its size write failed:
    /// the window sat one outer gap off the corner, and the write was
    /// retried for as long as it stayed so. Such a tile keeps its leaf,
    /// and the layout around it, but is written no frame until its
    /// frame leaves the monitor; then it is laid out in its slot at
    /// once. Only the app's doing counts: a slot of ours can be a whole
    /// monitor (no menu bar or Dock, no outer gap), and the user's own
    /// drag is a drag. Returns whether `at` was dealt with here: the
    /// tile went into its app's full screen, is still in it, or has
    /// just left it and was laid out again.
    ///
    /// Only the monitor its workspace is on counts: macOS moves the
    /// windows of a monitor that comes or goes, and one it left on the
    /// whole of another monitor was taken for its app's full screen and
    /// never written again, over the tiles laid out beneath it. Nor does
    /// a frame the window had before a write of ours still in flight
    /// (an event that comes late, from where we moved it from).
    fn app_fullscreen(&mut self, id: WindowId, at: Rect) -> bool {
        let m = &self.wins[id];
        let ws = m.ws;
        if !m.w.kind.in_tree() || m.w.away() || !self.model.is_visible(ws) {
            return false;
        }
        let covers = self
            .monitors
            .get(self.ws_monitor(ws))
            .is_some_and(|mon| mon.info.frame.approx_eq(&at, MATCH_EPS));
        if m.app_full {
            let m = &mut self.wins[id];
            m.w.frame = at;
            m.w.expected = None;
            if !covers {
                tracing::info!(app = %m.w.app_label(), window = ?m.w.handle, ?at, "window left its app's full screen; tiling it again");
                m.app_full = false;
                self.relayout(ws);
            }
            return true;
        }
        if !covers
            || m.slot.is_none_or(|s| s.approx_eq(&at, MATCH_EPS))
            || self
                .txs
                .iter()
                .any(|t| t.win == id && t.before.approx_eq(&at, MATCH_EPS))
            || self.p.mouse_down()
            || self.p.window_fullscreen(m.w.handle) != Some(false)
        {
            return false;
        }
        let calm = !self.session_held() && self.reassert_at.is_none();
        tracing::info!(app = %m.w.app_label(), window = ?m.w.handle, ?at, calm, "its app made the window cover its monitor; leaving it there until it stops");
        let m = &mut self.wins[id];
        m.app_full = true;
        m.app_full_calm = calm;
        m.w.frame = at;
        m.w.expected = None;
        m.relay = false;
        m.missed = 0;
        self.txs.retain(|t| t.win != id);
        true
    }

    /// Windows floated on their own word are asked again; one that no
    /// longer calls itself a dialog is tiled.
    fn recheck_shapes(&mut self) {
        let now = self.now;
        let due: Vec<(WindowId, WindowHandle)> = self
            .wins
            .iter()
            .filter(|(_, m)| m.shape_until.is_some())
            .map(|(id, m)| (id, m.w.handle))
            .collect();
        for (id, h) in due {
            let m = &mut self.wins[id];
            if m.w.kind != WindowKind::Floating || m.shape_until.is_some_and(|t| t <= now) {
                m.shape_until = None;
                continue;
            }
            if self.p.window_shape(h).is_some_and(|s| !s.dialog_like()) {
                let m = &mut self.wins[id];
                m.shape_until = None;
                tracing::info!(app = %m.w.app_label(), window = ?m.w.handle, "window no longer calls itself a dialog; tiling it");
                if self.apply_layout_arg(id, tatami_protocol::LayoutArg::Tiling) {
                    let ws = self.wins[id].ws;
                    self.relayout(ws);
                    self.dirty = true;
                }
            }
        }
    }

    fn rescan_new_apps(&mut self) {
        self.sweep_dead_apps();
        self.sweep_vanished_windows();
        self.recheck_shapes();
        let new: Vec<AppInfo> = self
            .p
            .running_apps()
            .into_iter()
            .filter(|a| !self.apps.get(&a.pid).is_some_and(|x| x.observed))
            .collect();
        for app in new {
            self.on_app_launched(app);
        }
    }

    fn rescan(&mut self) {
        let mut infos: Vec<WindowInfo> = Vec::new();
        for app in self.p.running_apps() {
            let pid = app.pid;
            if !self.apps.get(&pid).is_some_and(|a| a.observed) {
                self.observe(app);
            }
            infos.extend(
                self.p
                    .app_windows(pid)
                    .into_iter()
                    .filter(|w| !self.by_handle.contains_key(&w.handle)),
            );
        }
        infos.sort_by(|a, b| {
            let (ma, mb) = (
                self.monitor_for_rect(&a.frame),
                self.monitor_for_rect(&b.frame),
            );
            let ia = self.order.iter().position(|&m| m == ma);
            let ib = self.order.iter().position(|&m| m == mb);
            ia.cmp(&ib)
                .then(a.frame.x.total_cmp(&b.frame.x))
                .then(a.frame.y.total_cmp(&b.frame.y))
                .then(a.handle.cmp(&b.handle))
        });
        for info in infos {
            self.adopt(info, false);
        }
    }

    fn on_app_launched(&mut self, info: AppInfo) {
        // A relaunch of a bundle whose quit was never reported: its old
        // pid is dead and its old windows are ghosts.
        self.sweep_dead_apps();
        let pid = info.pid;
        self.observe(info);
        self.say_ambiguous_names();
        for w in self.p.app_windows(pid) {
            if !self.by_handle.contains_key(&w.handle) {
                self.adopt(w, true);
            }
        }
    }

    /// A plain app name of the rules (`app_workspaces`, a rule's `app`)
    /// that matches two running apps sends both to one workspace: said
    /// in the log, once per name for the daemon's life (`tatami rule
    /// list` says it too).
    fn say_ambiguous_names(&mut self) {
        let apps: Vec<(Option<&str>, &str)> = self
            .apps
            .values()
            .map(|a| (a.info.bundle_id.as_deref(), a.info.name.as_str()))
            .collect();
        let found: Vec<(String, Vec<String>)> = self
            .cfg
            .ambiguous_app_names(&apps)
            .into_iter()
            .filter(|(n, _)| !self.ambiguous_said.iter().any(|s| s == n))
            .map(|(n, hit)| (n.to_string(), hit))
            .collect();
        for (name, hit) in found {
            tracing::warn!(
                name = %name,
                apps = %hit.join(", "),
                "rules: this name matches more than one running app; all of them go to its workspace (a longer name picks one)"
            );
            self.ambiguous_said.push(name);
        }
    }

    fn on_app_terminated(&mut self, pid: i32) {
        let gone: Vec<WindowId> = self
            .wins
            .iter()
            .filter(|(_, m)| m.w.pid == pid)
            .map(|(id, _)| id)
            .collect();
        for id in gone {
            self.forget_window(id);
        }
        if self.apps.remove(&pid).is_some_and(|a| a.observed) {
            self.p.unobserve_app(pid);
        }
    }

    fn app_info(&mut self, pid: i32) -> AppInfo {
        if let Some(a) = self.apps.get(&pid) {
            return a.info.clone();
        }
        let info = self
            .p
            .running_apps()
            .into_iter()
            .find(|a| a.pid == pid)
            .unwrap_or(AppInfo {
                pid,
                bundle_id: None,
                name: String::new(),
                exe: None,
            });
        self.apps.insert(
            pid,
            App {
                info: info.clone(),
                observed: true,
            },
        );
        info
    }

    /// Decide whether and how to manage a window: `(kind, rule workspace)`.
    /// What a window is to us and the workspace a rule sends it to. Every
    /// standard window is a tile unless a rule floats it: what its app
    /// says about its size while launching is not trusted (a window that
    /// floats is dead to the keys), and a size it insists on is learned
    /// from the frame writes.
    /// What to do with a window: its kind, a rule's workspace, whether
    /// it floats on its own word rather than a rule's, and whether the
    /// rule follows it (`follow`).
    fn classify(
        &self,
        info: &WindowInfo,
        app: &AppInfo,
    ) -> Option<(WindowKind, Option<String>, bool, bool)> {
        if info.role != "AXWindow" {
            return None;
        }
        let rule = self.rule_for(app.bundle_id.as_deref(), &app.name, &info.title);
        let rule = rule.as_deref();
        if rule.is_some_and(|r| r.ignore) {
            return None;
        }
        let standard = info.subrole == "AXStandardWindow";
        let dialog = info.subrole == "AXDialog" && rule.is_some();
        if !standard && !dialog {
            return None;
        }
        // A window that names itself a dialog floats unless a rule names
        // it: a rule is the user's word and makes its own call.
        let on_word = rule.is_none() && info.shape.dialog_like();
        let kind = if info.fullscreen {
            WindowKind::NativeFullscreen
        } else if rule.is_some_and(|r| r.float) || on_word {
            WindowKind::Floating
        } else {
            WindowKind::Tiled
        };
        Some((
            kind,
            rule.and_then(|r| r.workspace.clone()),
            on_word && kind == WindowKind::Floating,
            rule.is_some_and(|r| r.follow),
        ))
    }

    /// Start managing a window. `fresh`: it just appeared (inserted after the
    /// focused leaf, focused, laid out now); otherwise it is appended and the
    /// caller lays out.
    fn adopt(&mut self, info: WindowInfo, fresh: bool) {
        let app = self.app_info(info.pid);
        let Some((kind, rule_ws, on_word, follow)) = self.classify(&info, &app) else {
            return;
        };
        // A window the window server keeps above the normal layer is not
        // a document: a notification (Teams' and Chrome's own toasts call
        // themselves standard windows), a palette, a window kept on top.
        // Tiled it filled a tile, and given a workspace of its own it took
        // the screen and left an empty one behind when dismissed. It is
        // left where its app put it, above everything, unmanaged. A
        // window the list does not have yet says nothing (silence is no
        // evidence) and is managed as before.
        if kind != WindowKind::NativeFullscreen && self.on_normal_layer(info.handle) == Some(false)
        {
            if !self.left_alone.contains(&info.handle) {
                self.left_alone.push(info.handle);
                tracing::info!(
                    app = %app.bundle_id.as_deref().unwrap_or(&app.name),
                    subrole = %info.subrole,
                    size = %format!("{:.0}x{:.0}", info.frame.w, info.frame.h),
                    "not managed: the window is above the normal window layer (a notification, a palette, a window kept on top); left to its app, no tile and no workspace"
                );
            }
            return;
        }
        let m = self.monitor_for_rect(&info.frame);
        // A rule's workspace takes the window, wherever it is, quietly:
        // nothing is switched to it unless the rule says `follow`. A
        // window that just appeared makes the workspace when no workspace
        // has the name yet (on the monitor it opened on, kept); one a scan
        // finds (a start, a hot swap) does not, and stays where it opened
        // as if no rule had named one.
        let rule_ws = rule_ws.and_then(|n| match self.model.find(&n) {
            Some(ws) => Some(ws),
            None if fresh => self.rule_ws_make(m, &n),
            None => None,
        });
        let follow = follow && fresh && rule_ws.is_some() && !info.minimized;
        // One window each: a new tile gets a workspace of its own named
        // after its app, shown below. A float (a dialog, a rule's) stays
        // on the workspace in front, and a rule's workspace wins.
        let each = fresh
            && kind == WindowKind::Tiled
            && rule_ws.is_none()
            && !info.minimized
            && self.one_each_on;
        let own_mode = self.own_mode();
        let ask_mode = self.cfg.workspaces.new_window == tatami_config::NewWindow::Ask;
        let own = !each && kind == WindowKind::Tiled && rule_ws.is_none() && own_mode;
        // `ask`: a window of a program that already has one joins the
        // program's workspace (`program_workspace`), without a chooser:
        // a link opening a Chrome window goes where Chrome is.
        let joins = if ask_mode && own && fresh {
            self.program_workspace(&app)
        } else {
            None
        };
        let mine = if each {
            self.app_workspace(m, &app.name)
        } else {
            None
        };
        // Said once per window while own workspaces are on: given one
        // (where and how) or declined one (why), so the log answers "why
        // did that get a workspace". App, subrole and size, never the
        // title.
        let say = |given: Option<(&str, &str)>, why: &str| {
            let (app, subrole) = (app.bundle_id.as_deref().unwrap_or(&app.name), &info.subrole);
            let size = format!("{:.0}x{:.0}", info.frame.w, info.frame.h);
            match given {
                Some((ws, how)) => {
                    tracing::info!(%app, %subrole, %size, workspace = %ws, how, "own workspace: given")
                }
                None => {
                    tracing::info!(%app, %subrole, %size, reason = why, "own workspace: declined")
                }
            }
        };
        if own_mode && !own {
            say(
                None,
                if rule_ws.is_some() {
                    "a rule's workspace"
                } else if each {
                    "one window each names it"
                } else if kind == WindowKind::NativeFullscreen {
                    "in native full screen"
                } else {
                    "it floats (a dialog or a rule's float)"
                },
            );
        }
        // A window in a restore's slot needs no workspace of its own, so
        // own placement waits for the slot below; until then the window
        // sits on the shown workspace. A minimised window or one in
        // native full screen never meets the slot here and is placed now.
        let away = info.minimized || kind == WindowKind::NativeFullscreen;
        let mut own_ws = None;
        if own && away {
            // Minimised: placed quietly, nothing is switched to it.
            let placed = match joins {
                Some(j) => Some((j, "the program's workspace")),
                None => self.own_workspace(m, &app.name, fresh, &[]),
            };
            if let Some((o, how)) = placed {
                say(Some((self.ws_name(o), how)), "");
                own_ws = Some(o);
            }
        }
        let ws = match rule_ws.or(mine).or(own_ws) {
            Some(ws) => ws,
            None => match self
                .visible_ws(m)
                .or_else(|| self.visible_ws(self.focused_monitor))
            {
                Some(ws) => ws,
                None => return,
            },
        };
        let handle = info.handle;
        let mut w = Window::new(&info, &app, kind);
        w.declared_min = self.p.min_size(handle);
        let id = self.wins.insert(Managed {
            w,
            ws,
            leaf: None,
            float_frame: None,
            learned: Learned::default(),
            adopted_at: self.now,
            shape_until: on_word.then(|| self.now + SHAPE_RECHECK_FOR),
            off_screen: 0,
            slot: None,
            missed: 0,
            relay: false,
            unfull: 0,
            app_full: false,
            app_full_calm: false,
            hide_tries: 0,
            shelved: false,
            focus_seq: 0,
            adopt_seq: self.seq + 1,
        });
        self.seq += 1;
        self.by_handle.insert(handle, id);
        self.dirty = true;
        self.overview_stale = true;
        if info.minimized || kind == WindowKind::NativeFullscreen {
            return;
        }
        // A saved slot wins however the window turned up: a rescan after
        // trust arrives finds every window at once, and each one belongs
        // in its slot, not on the next empty workspace.
        if self.try_restore_slot(id) {
            // The workspace made for it is not needed.
            if mine.is_some() {
                self.gc();
            }
            if own {
                say(None, "a restore's saved slot");
            }
            return;
        }
        // A window that just appeared gets its workspace on the monitor in
        // use (`monitor_in_use`), not wherever macOS happened to open it;
        // one a scan finds stays on its own monitor.
        let at = if fresh { self.monitor_in_use() } else { m };
        // Whether the chooser may ask about this window (`ask`): it was
        // given a workspace made for it, not the program's or one you
        // made and named after the app (you chose that place already).
        let mut askable = false;
        let joined = own && joins.is_some();
        let ws = if let (true, Some(j)) = (own, joins) {
            say(Some((self.ws_name(j), "the program's workspace")), "");
            self.wins[id].ws = j;
            j
        } else if own {
            match self.own_workspace(at, &app.name, fresh, &[id]) {
                Some((o, how)) => {
                    say(Some((self.ws_name(o), how)), "");
                    self.wins[id].ws = o;
                    own_ws = Some(o);
                    askable = how == OWN_MADE || how == OWN_RENAMED;
                    o
                }
                None => ws,
            }
        } else {
            ws
        };
        // A floating window a rule sent to another monitor's workspace
        // goes with it, at the same place on that monitor.
        if kind == WindowKind::Floating
            && self.ws_monitor(ws) != m
            && let Err(e) = self.carry_float(id, m, ws)
        {
            tracing::debug!("rule placement: {e}");
        }
        self.attach(id, ws, fresh);
        // A fresh window on its own workspace: show it, like the app
        // intended when it opened the window. An empty workspace of the
        // app's name on another monitor is shown there, as a rule that
        // follows its windows shows its workspace: the window went to the
        // place you made for the app, and you go with it.
        if fresh
            && (own_ws.is_some() || mine.is_some() || joined)
            && self.enabled
            && !self.model.is_visible(ws)
        {
            let sw = self.model.switch(self.ws_monitor(ws), ws);
            self.apply_switch(sw, false);
            if joined {
                // Shown for this window: should the app's activation
                // report one of its parked windows first (CLAUDE.md, our
                // own raise), that echo is not taken as a wish to go there.
                self.last_raise = Some((self.wins[id].w.pid, id, self.now));
            }
        } else if fresh && joined && self.enabled {
            // Shown already, on its monitor: the keys go where it is.
            self.focused_monitor = self.ws_monitor(ws);
        }
        // A rule that follows its windows shows the rule's workspace, on
        // the monitor it is on (it may have been moved to another).
        if follow && self.enabled && !self.model.is_visible(ws) {
            let to = self.ws_monitor(ws);
            tracing::info!(
                app = %self.wins[id].w.app_label(),
                workspace = %self.ws_name(ws),
                "rule: following the new window"
            );
            let sw = self.model.switch(to, ws);
            self.apply_switch(sw, false);
        }
        // A floating window parked by a daemon that was killed is still off
        // in a corner; tiled strays come back through the layout, floating
        // ones need pulling in by hand.
        if kind == WindowKind::Floating && self.model.is_visible(ws) {
            let mons: Vec<Rect> = self.monitors.values().map(|m| m.info.frame).collect();
            let f = self.wins[id].w.frame;
            if parking::is_parked(&f, &mons) {
                let area = self
                    .monitors
                    .get(self.ws_monitor(ws))
                    .map(|m| m.info.visible)
                    .unwrap_or(f);
                self.request_frame(id, centered(f, &area));
            }
        }
        let focus_now = self.pending_focus.take_if(|h| *h == handle).is_some()
            || (fresh && self.visible_ws(self.focused_monitor) == Some(ws))
            || (follow && self.model.is_visible(ws));
        if fresh && focus_now && kind == WindowKind::Tiled && self.p.fullscreen_gives_way() {
            self.fullscreen_gives_way(ws, id);
        }
        if fresh {
            if focus_now {
                self.note_focused(id);
            }
            self.relayout(ws);
        }
        if ask_mode && fresh && askable {
            self.chooser_offer(id, ws);
        }
    }

    /// A new tiled window `newcomer` takes the focus on `ws`: a window of
    /// `ws` in Tatami's fullscreen leaves it (`Platform::fullscreen_gives_way`),
    /// so the layout tiles both and the newcomer is not focused underneath
    /// it. Dialogs (floating), windows on another workspace or monitor and
    /// windows that do not take the focus never get here.
    fn fullscreen_gives_way(&mut self, ws: WorkspaceId, newcomer: WindowId) {
        let Some(fs) = self.workspaces.get(ws).and_then(|w| w.fullscreen) else {
            return;
        };
        if fs == newcomer {
            return;
        }
        self.workspaces[ws].fullscreen = None;
        let m = &mut self.wins[fs];
        m.w.kind = WindowKind::Tiled;
        tracing::info!(
            app = %m.w.app_label(),
            window = ?m.w.handle,
            "a new window on its workspace: out of fullscreen, both tiled"
        );
    }

    /// Put a window into `ws`: tiled after the focused leaf (or appended),
    /// floating onto the list. Does not lay out.
    fn attach(&mut self, id: WindowId, ws: WorkspaceId, after_focused: bool) {
        let Some(w) = self.workspaces.get_mut(ws) else {
            return;
        };
        let m = &mut self.wins[id];
        m.ws = ws;
        if m.w.kind == WindowKind::Fullscreen {
            m.w.kind = WindowKind::Tiled;
        }
        match m.w.kind {
            WindowKind::Tiled => {
                let after = if after_focused { w.focused } else { None };
                // dwm's attach: in a master layout the newcomer is the
                // master and the old master heads the stack.
                let master = after
                    .map(|f| self.tree.container_of(f))
                    .filter(|&c| self.attach_master && self.tree.layout_of(c).is_master());
                let leaf = match master {
                    Some(c) => self.tree.insert_window_first(c, id),
                    None => self.tree.insert_window(w.root, after, id),
                };
                m.leaf = Some(leaf);
                if after_focused {
                    w.prev_focused = w.focused;
                    w.focused = Some(leaf);
                    self.tree.note_focus(leaf);
                } else if w.focused.is_none() {
                    w.focused = Some(leaf);
                }
            }
            WindowKind::Floating if !w.floating.contains(&id) => w.floating.push(id),
            _ => {}
        }
        if !self.model.is_visible(ws) {
            self.park(id);
        }
    }

    /// Take a window out of its workspace's tree / floating list. Fixes the
    /// workspace's focus pointer; returns the window that should take over
    /// focus inside that workspace.
    fn detach(&mut self, id: WindowId) -> Option<WindowId> {
        let m = &mut self.wins[id];
        let ws = m.ws;
        let leaf = m.leaf.take();
        let w = self.workspaces.get_mut(ws)?;
        if w.fullscreen == Some(id) {
            w.fullscreen = None;
            m.w.kind = WindowKind::Tiled;
        }
        let mut next = None;
        if let Some(leaf) = leaf {
            let nl = self
                .tree
                .dfs_next(leaf, true, false)
                .or_else(|| self.tree.dfs_next(leaf, false, false));
            next = nl.and_then(|l| self.tree.window_of(l));
            let root = self.tree.root_of(leaf);
            self.tree.remove_leaf(leaf);
            self.tree.normalize(root);
            if w.focused == Some(leaf) {
                w.focused = nl.filter(|&l| self.tree.window_of(l).is_some());
            }
            if w.prev_focused == Some(leaf) {
                w.prev_focused = None;
            }
        }
        w.floating.retain(|&f| f != id);
        next.or_else(|| w.floating.first().copied())
    }

    fn forget_window(&mut self, id: WindowId) {
        self.drop_held(id);
        let ws = self.wins[id].ws;
        let was_focused = self.focused == Some(id);
        let next = self.detach(id);
        let m = self.wins.remove(id).expect("live window");
        self.by_handle.remove(&m.w.handle);
        self.raise_echo.retain(|&(h, _)| h != m.w.handle);
        self.p.forget_window(m.w.handle);
        self.txs.retain(|t| t.win != id);
        if self.prev_focused == Some(id) {
            self.prev_focused = None;
        }
        if self.focused == Some(id) {
            self.hand_focus_on(ws, next);
        }
        self.relayout(ws);
        self.dirty = true;
        self.overview_stale = true;
        self.leave_emptied(ws, was_focused, None);
        self.gc();
    }

    /// The focused window of `ws` went (closed, hidden by its app,
    /// minimised): focus is no longer on it. macOS usually announces the
    /// successor first; if it hasn't, hand focus to the tree neighbour
    /// `next`. X11 announces nothing, and a float (a dialog, a launcher's
    /// panel) has no tree neighbour: the window focused before it takes
    /// the keyboard back, as it would under dwm. With nobody to take it,
    /// nothing is focused, and that is said.
    fn hand_focus_on(&mut self, ws: WorkspaceId, next: Option<WindowId>) {
        self.focused = None;
        let next = next.filter(|_| self.model.is_visible(ws)).or_else(|| {
            (!self.p.hands_focus_on())
                .then(|| self.successor(ws))
                .flatten()
        });
        match next {
            Some(n) => self.focus_window(n),
            None => self.broadcast_focus(),
        }
    }

    /// Names no empty workspace is deleted for: `persistent`, and every
    /// workspace a rule or an `app_workspaces` entry sends windows to
    /// (the app's next window goes there).
    fn protected_names(&self) -> Vec<String> {
        let mut v = self.cfg.workspaces.persistent.clone();
        v.extend(
            self.cfg
                .rules_in_effect()
                .filter_map(|r| r.workspace.clone()),
        );
        v.extend(
            self.cfg
                .workspaces
                .app_workspaces
                .iter()
                .map(|a| tatami_config::app_workspace_name(a)),
        );
        v
    }

    /// The shown workspace `ws` just lost its last window (closed, or
    /// moved away): its monitor shows another and `ws` goes (`gc`), so
    /// a workspace made for one program does not outlive it as an empty
    /// screen. Shown instead: `prefer` (where a moved window went, on the
    /// same monitor), else the workspace shown before it, else the first
    /// other one with windows; focused when the window that went had the
    /// focus. `ws` stays when it is made or named by hand (`kept`), has
    /// a `protected_names` name, holds a restore's placeholder, is the
    /// only workspace on its monitor, or there is nothing else to show;
    /// and nothing is switched while the session is held, a restore is
    /// under way or a change of desk is being asserted: windows come and
    /// go then without anyone asking, and the screen must not flap.
    /// Nothing is renumbered: the others keep their names, and switching
    /// to the gone one by name (`tatami workspace 3`) makes it afresh,
    /// empty.
    fn leave_emptied(&mut self, ws: WorkspaceId, was_focused: bool, prefer: Option<WorkspaceId>) {
        if !self.enabled
            || !self.workspaces.contains_key(ws)
            || !self.model.is_visible(ws)
            || !self.ws_vacant(ws)
            || self.session_held()
            || self.restore.is_some()
            || self.reassert_at.is_some()
            || self.protected_names().iter().any(|n| n == self.ws_name(ws))
        {
            return;
        }
        let m = self.ws_monitor(ws);
        let others: Vec<WorkspaceId> = self
            .model
            .workspaces_on(m)
            .into_iter()
            .filter(|&o| o != ws)
            .collect();
        let to = prefer
            .filter(|p| others.contains(p))
            .or_else(|| self.model.back_and_forth(m).filter(|b| others.contains(b)))
            .or_else(|| {
                others
                    .iter()
                    .copied()
                    .find(|&o| !self.ws_windows(o).is_empty())
            });
        let Some(to) = to else {
            return;
        };
        tracing::info!(
            from = %self.ws_name(ws),
            to = %self.ws_name(to),
            "workspace: its last window went; showing another and letting it go"
        );
        let sw = self.model.switch(m, to);
        self.apply_switch(sw, was_focused || self.focused.is_none());
    }

    fn on_minimized(&mut self, h: WindowHandle, on: bool) {
        let Some(id) = self.by_handle.get(&h).copied() else {
            return;
        };
        if !on {
            // Brought back from the Dock by hand: no longer ours to show.
            self.wins[id].shelved = false;
        }
        self.set_away(id, |w| w.minimized = on);
    }

    /// Change what keeps a window out of sight (`f` sets `minimized` or
    /// `hidden`). Going out of sight it leaves its workspace's layout;
    /// coming back it takes its slot if a restore is waiting for it, and
    /// otherwise rejoins after the focused window.
    fn set_away(&mut self, id: WindowId, f: impl FnOnce(&mut Window)) {
        let was = self.wins[id].w.away();
        f(&mut self.wins[id].w);
        let on = self.wins[id].w.away();
        if was == on {
            return;
        }
        let ws = self.wins[id].ws;
        self.overview_stale = true;
        if on {
            // Out of sight is gone from the screen: focus does not stay
            // on it, and a workspace it leaves with nothing in view gives
            // way as a closed window's does (it stays, hidden, for the
            // window's return). Teams' close button and a notification an
            // app puts away rather than closes left the workspace made
            // for them shown, empty, with the focus on nothing visible.
            let was_focused = self.focused == Some(id);
            let next = self.detach(id);
            if was_focused {
                self.hand_focus_on(ws, next);
            }
            self.relayout(ws);
            self.leave_emptied(ws, was_focused, None);
        } else if !self.try_restore_slot(id) {
            let ws = if self.workspaces.contains_key(ws) {
                ws
            } else {
                match self.visible_ws(self.focused_monitor) {
                    Some(w) => w,
                    None => return,
                }
            };
            self.attach(id, ws, true);
            self.relayout(ws);
        }
        self.dirty = true;
    }

    // ---- focus ---------------------------------------------------------------

    fn broadcast_focus(&mut self) {
        let (window, app, title) = match self.focused.and_then(|id| self.wins.get(id)) {
            Some(m) => (
                Some(m.w.handle),
                Some(m.w.app_name.clone()),
                Some(m.w.title.clone()),
            ),
            None => (None, None, None),
        };
        let monitor = self.mon_uuid(self.focused_monitor);
        self.emit(IpcEvent::FocusChanged {
            window,
            app,
            title,
            monitor,
        });
        self.status_dirty = true;
    }

    /// Record `id` as focused (state only). Returns whether its workspace
    /// needs a relayout because an accordion's raised child changed.
    fn note_focused(&mut self, id: WindowId) -> bool {
        self.seq += 1;
        self.wins[id].focus_seq = self.seq;
        let m = &self.wins[id];
        let (ws, leaf) = (m.ws, m.leaf);
        let native = m.w.kind == WindowKind::NativeFullscreen;
        if let Some(w) = self.workspaces.get_mut(ws) {
            w.native = native.then_some(id);
        }
        let mut relayout = false;
        if let (Some(leaf), Some(w)) = (leaf, self.workspaces.get_mut(ws))
            && w.focused != Some(leaf)
        {
            w.prev_focused = w.focused;
            w.focused = Some(leaf);
            self.tree.note_focus(leaf);
            relayout = self.has_accordion_above(leaf);
        }
        let mon = self.ws_monitor(ws);
        if self.focused != Some(id) || self.focused_monitor != mon {
            if self.focused != Some(id) {
                self.prev_focused = self.focused;
            }
            self.focused = Some(id);
            self.focused_monitor = mon;
            self.broadcast_focus();
        }
        relayout
    }

    fn has_accordion_above(&self, leaf: NodeId) -> bool {
        let mut cur = self.tree.parent(leaf);
        while let Some(p) = cur {
            if self.tree.layout_of(p).is_accordion() {
                return true;
            }
            cur = self.tree.parent(p);
        }
        false
    }

    /// Who takes the keyboard when the focused window of `ws` went with
    /// no tree neighbour (`Platform::hands_focus_on` false): the window
    /// focused before it, if it is on screen, else the first window of
    /// `ws` if that is on screen.
    fn successor(&self, ws: WorkspaceId) -> Option<WindowId> {
        self.prev_focused
            .filter(|&p| {
                self.wins
                    .get(p)
                    .is_some_and(|m| self.model.is_visible(m.ws))
            })
            .or_else(|| {
                self.model
                    .is_visible(ws)
                    .then(|| self.ws_windows(ws).into_iter().next())
                    .flatten()
            })
    }

    /// Focus a window: show its workspace, record, raise.
    /// Something for the direction keys to start from when macOS has not
    /// told us what is focused: the first window of the focused monitor's
    /// visible workspace, else any window at all.
    pub(crate) fn default_focus(&self) -> Option<WindowId> {
        let ws = self.model.visible_on(self.focused_monitor)?;
        self.ws_windows(ws)
            .into_iter()
            .next()
            .or_else(|| self.wins.keys().next())
    }

    fn focus_window(&mut self, id: WindowId) {
        let ws = self.wins[id].ws;
        if !self.model.is_visible(ws) {
            let sw = self.model.switch(self.focused_monitor, ws);
            self.apply_switch(sw, false);
        }
        let relayout = self.note_focused(id);
        self.raise_h(self.wins[id].w.handle);
        self.last_raise = Some((self.wins[id].w.pid, id, self.now));
        if relayout {
            self.relayout(ws);
        }
    }

    /// `focus_window` for a key or a pick: the pointer comes along to the
    /// window's monitor (`mouse_follows_focus`), so the next chord acts
    /// where focus went. Focus that macOS reports on its own, a window
    /// that appeared, a close handing focus on, never moves the pointer:
    /// that is the user's hand, not ours.
    fn focus_by_key(&mut self, id: WindowId) {
        self.focus_window(id);
        if let Some(m) = self.wins.get(id) {
            let (ws, frame) = (m.ws, m.w.expected.unwrap_or(m.w.frame));
            self.pointer_to(self.ws_monitor(ws), Some(frame));
        }
    }

    /// Bring the pointer to monitor `m` (into `around`, else the monitor's
    /// middle) when it is elsewhere, so that "act where the pointer is"
    /// follows keyboard focus across monitors.
    fn pointer_to(&mut self, m: MonitorId, around: Option<Rect>) {
        if !self.cfg.general.mouse_follows_focus || self.monitor_under_mouse() == Some(m) {
            return;
        }
        let Some(mon) = self.monitors.get(m) else {
            return;
        };
        let c = around.unwrap_or(mon.info.visible).center();
        self.p.warp_mouse(c);
    }

    /// Focus what `ws` last had focused, or clear focus if it is empty.
    /// A window in native fullscreen counts: switched away from, it was
    /// left on its Space while the workspace's tiles came forward on
    /// every return, and only the mouse found it again.
    fn focus_ws(&mut self, ws: WorkspaceId) {
        let Some(w) = self.workspaces.get(ws) else {
            return;
        };
        let native = w.native.filter(|&n| {
            self.wins
                .get(n)
                .is_some_and(|m| m.ws == ws && m.w.kind == WindowKind::NativeFullscreen)
        });
        match native.or_else(|| self.ws_target(ws)) {
            Some(id) => self.focus_window(id),
            None => {
                self.focused_monitor = self.ws_monitor(ws);
                if self.focused.take().is_some() {
                    self.prev_focused = None;
                }
                self.broadcast_focus();
            }
        }
    }

    /// The window `ws` last had focused, else its first tile, else its
    /// first float.
    pub(crate) fn ws_target(&self, ws: WorkspaceId) -> Option<WindowId> {
        let w = self.workspaces.get(ws)?;
        w.focused
            .and_then(|l| self.tree.window_of(l))
            .or_else(|| {
                self.tree
                    .leaves(w.root)
                    .into_iter()
                    .find_map(|l| self.tree.window_of(l))
            })
            .or_else(|| w.floating.first().copied())
    }

    fn on_window_focused(&mut self, h: WindowHandle) {
        self.expire_echoes();
        if let Some(i) = self.raise_echo.iter().position(|&(x, _)| x == h) {
            self.raise_echo.remove(i);
            return;
        }
        let Some(id) = self.by_handle.get(&h).copied() else {
            self.pending_focus = Some(h);
            return;
        };
        let ws = self.wins[id].ws;
        // A native fullscreen window is on a Space of its own, not on its
        // workspace: focus is recorded, so the keys start from it, but no
        // workspace is switched for it.
        if self.wins[id].w.kind == WindowKind::NativeFullscreen {
            self.note_focused(id);
            return;
        }
        if !self.wins[id].w.kind.in_tree() && self.wins[id].w.kind != WindowKind::Floating {
            return;
        }
        // Focus reaching a window taken for hidden: its app is showing it
        // again (Cmd-Tab to a hidden app, Teams reopened from the Dock).
        if self.wins[id].w.hidden {
            self.wins[id].off_screen = 0;
            self.set_away(id, |w| w.hidden = false);
        }
        if self.enabled && !self.model.is_visible(ws) {
            // Away or settling: the session coming back activates apps
            // and raises their windows on its own (Teams over Chrome), so
            // the event is not the user reaching for the window. Nothing
            // is switched and the focus is not taken; `put_back` restores
            // what was focused.
            if self.session_held() {
                tracing::info!(
                    app = %self.wins[id].w.app_label(),
                    window = ?self.wins[id].w.handle,
                    workspace = %self.ws_name(ws),
                    "session: focus reached a hidden window while away or settling; not switching"
                );
                return;
            }
            // A parked window of the app we just raised another window of:
            // the activation's side effect (the app's old key window
            // surfaces first), not the user. Re-assert what they asked
            // for instead of switching that workspace in.
            if let Some((pid, intended, at)) = self.last_raise
                && pid == self.wins[id].w.pid
                && intended != id
                && self.now.duration_since(at) < RAISE_ECHO_FOR
                && let Some(w) = self.wins.get(intended)
            {
                tracing::debug!(app = %w.w.app_label(), "ignoring a parked window's focus echo after our raise");
                let h = w.w.handle;
                if self.raise_h(h) {
                    self.expect_echo(h);
                }
                return;
            }
            // Cmd-tab or a click in the Dock reached a parked window; so
            // does an app raising its own window (a link opening in the
            // browser, a call starting). Either way the user is now
            // looking for it.
            tracing::info!(
                app = %self.wins[id].w.app_label(),
                window = ?self.wins[id].w.handle,
                workspace = %self.ws_name(ws),
                "focus reached a hidden window; showing its workspace"
            );
            let sw = self.model.switch(self.focused_monitor, ws);
            self.apply_switch(sw, false);
        }
        // An app that errored on every write answers focus once it is
        // ready: lay it out then (`relay`).
        let relay = std::mem::take(&mut self.wins[id].relay) && self.wins[id].w.kind.in_tree();
        if self.note_focused(id) || relay {
            self.relayout(ws);
        }
    }

    // ---- workspaces ------------------------------------------------------------

    /// Act on a `Switch`: park the hidden, lay out the shown, focus the
    /// target (when `focus`), broadcast, gc.
    fn apply_switch(&mut self, sw: Switch, focus: bool) {
        if sw.noop {
            return;
        }
        let prev = sw.hide.first().map(|&w| self.ws_name(w).to_string());
        for &h in &sw.hide {
            self.relayout(h);
        }
        for &s in &sw.show {
            if let Some(w) = self.workspaces.get_mut(s) {
                w.monitor = self.model.monitor_of(s).unwrap_or(w.monitor);
            }
            self.relayout(s);
        }
        self.focused_monitor = sw.focus_monitor;
        if focus {
            self.focus_ws(sw.target);
        }
        // A switch of ours while the session is held (a command, a follow
        // rule; focus events switch nothing then) is wanted: what is put
        // back when it settles is this, not what the lock found.
        if self.before_away.is_some() {
            let (shown, focused) = (self.shown_now(), self.focused);
            if let Some(b) = self.before_away.as_mut() {
                b.shown = shown;
                b.focused_monitor = sw.focus_monitor;
                if focus {
                    b.focused = focused;
                }
            }
        }
        let workspace = self
            .visible_ws(sw.focus_monitor)
            .map(|w| self.ws_name(w).to_string())
            .unwrap_or_default();
        let monitor = self.mon_uuid(sw.focus_monitor);
        self.emit(IpcEvent::WorkspaceChanged {
            monitor,
            workspace,
            prev,
        });
        self.status_dirty = true;
        self.dirty = true;
        self.gc();
    }

    fn gc(&mut self) {
        let keep = self.protected_names();
        let (tree, wss, wins) = (&self.tree, &self.workspaces, &self.wins);
        let dead = self.model.gc(
            |id| {
                wss.get(id).is_none_or(|w| {
                    tree.children(w.root).is_empty()
                        && w.floating.is_empty()
                        && !wins.values().any(|m| m.ws == id)
                })
            },
            &keep,
        );
        for d in dead {
            if let Some(w) = self.workspaces.remove(d) {
                self.tree.remove_root(w.root);
            }
        }
    }

    // ---- layout and frame transactions -----------------------------------------

    fn relayout_all(&mut self) {
        let all: Vec<WorkspaceId> = self.workspaces.keys().collect();
        for ws in all {
            self.relayout(ws);
        }
    }

    /// Lay out a visible workspace, or park a hidden one.
    fn relayout(&mut self, ws: WorkspaceId) {
        if !self.enabled {
            return;
        }
        if !self.workspaces.contains_key(ws) || !self.monitors.contains_key(self.ws_monitor(ws)) {
            return;
        }
        if !self.model.is_visible(ws) {
            self.park_ws(ws);
            return;
        }
        // Minimised because it would not hide: shown with its workspace.
        // Coming back it rejoins the layout, which lays this out again.
        let shelved: Vec<WindowId> = self
            .wins
            .iter()
            .filter(|(_, m)| m.shelved && m.ws == ws)
            .map(|(id, _)| id)
            .collect();
        if !shelved.is_empty() {
            for id in shelved {
                self.unshelve(id);
            }
        }
        let Some(w) = self.workspaces.get(ws) else {
            return;
        };
        let Some(mon) = self.monitors.get(self.ws_monitor(ws)) else {
            return;
        };
        let (root, focus_leaf, fs) = (w.root, w.focused, w.fullscreen);
        let (area, whole) = (mon.info.visible, mon.info.frame);
        let mut out = std::mem::take(&mut self.scratch);
        out.clear();
        // A window that has refused a size, or whose platform declared a
        // minimum, gets at least that size from the layout itself, and no
        // more than a maximum it has shown; weights are never touched for
        // it.
        let wins = &self.wins;
        let min = |w: WindowId| wins.get(w).and_then(|m| m.w.insists());
        let max = |w: WindowId| wins.get(w).and_then(|m| m.w.max());
        let params = layout::Params {
            area,
            gaps: &self.gaps,
            focused: focus_leaf,
            accordion_padding: self.pad,
            master_ratio: self.master_ratio,
            min: &min,
            max: &max,
        };
        layout::compute(&self.tree, root, &params, &mut out);
        let mut changed = false;
        let mut overlapping = false;
        for p in &out {
            let rect = if Some(p.window) == fs {
                layout::fullscreen_rect(area, &self.gaps, false)
            } else {
                p.rect
            };
            overlapping |= p.z > 0;
            // The size it takes, in the slot's corner: asked for more, a
            // window with a maximum would be asked again on every layout.
            let rect = self.wins.get(p.window).map_or(rect, |m| m.w.fit(rect));
            let mut target = rect;
            if let Some(m) = self.wins.get_mut(p.window) {
                if m.slot != Some(rect) {
                    m.slot = Some(rect);
                    m.missed = 0;
                }
                m.relay = false;
                if m.app_full {
                    // Its app's full screen: the slot is kept for later,
                    // and the window stays on the whole monitor. Written
                    // only when it is parked, back from a hidden
                    // workspace; anywhere else it has left it.
                    let cur = m.w.expected.unwrap_or(m.w.frame);
                    if cur.approx_eq(&whole, MATCH_EPS) {
                        continue;
                    }
                    let mons: Vec<Rect> = self.monitors.values().map(|m| m.info.frame).collect();
                    if parking::is_parked(&cur, &mons) {
                        target = whole;
                    } else {
                        tracing::info!(app = %m.w.app_label(), window = ?m.w.handle, "window no longer covers its monitor; tiling it again");
                        m.app_full = false;
                    }
                }
            }
            changed |= self.request_frame(p.window, target);
        }
        let mut i = 0;
        while let Some(&id) = self.workspaces[ws].floating.get(i) {
            if let Some(f) = self.wins[id].float_frame.take() {
                changed |= self.request_frame(
                    id,
                    fit_into(f, &mon_frame(&self.monitors, self.ws_monitor(ws))),
                );
            }
            i += 1;
        }
        let focused_here = self
            .focused
            .filter(|&f| self.wins.get(f).is_some_and(|m| m.ws == ws));
        if changed && let Some(f) = focused_here {
            if overlapping {
                // Accordion z-order: back to front, the focused one last.
                out.sort_by_key(|p| std::cmp::Reverse(p.z));
                for p in out.iter().filter(|p| p.z > 0 && p.window != f) {
                    let h = self.wins[p.window].w.handle;
                    match self.p.lift(h) {
                        Ok(()) => self.expect_echo(h),
                        Err(e) => tracing::debug!(window = ?h, "lift failed: {e}"),
                    }
                }
            }
            if overlapping || fs.is_some() {
                self.raise_h(self.wins[fs.unwrap_or(f)].w.handle);
            }
        }
        self.scratch = out;
    }

    /// Ask for `rect` unless the window is (or is already asked to be) there,
    /// and start a verify transaction. A window with a known minimum is
    /// checked once, not retried: the write is not worth a visible stutter,
    /// but one the app dropped must not stand as done (`expected` would
    /// skip every later write of the same slot).
    fn request_frame(&mut self, id: WindowId, rect: Rect) -> bool {
        let mons: Vec<Rect> = self.monitors.values().map(|m| m.info.frame).collect();
        let m = &mut self.wins[id];
        if m.hide_tries > 0 && !parking::is_parked(&rect, &mons) {
            // Its workspace is shown: the refusal to hide is over.
            tracing::info!(app = %m.w.app_label(), window = ?m.w.handle, tries = m.hide_tries, "window that would not hide is shown with its workspace again");
            m.hide_tries = 0;
        }
        let cur = m.w.expected.unwrap_or(m.w.frame);
        if satisfied(&m.w, &cur, &rect, SKIP_EPS) {
            return false;
        }
        let before = m.w.frame;
        m.w.expected = Some(rect);
        // Hiding a window or showing it again is always retried: one that
        // stays put covers the workspace switched to, or leaves a hole in it.
        let parking = parking::is_parked(&rect, &mons) || parking::is_parked(&cur, &mons);
        let m = &mut self.wins[id];
        // A declared minimum is enforced by the platform itself, so its
        // writes land as asked: one check is all they need too.
        let stubborn = !parking && (m.w.insists().is_some() || m.w.ceiling != Default::default());
        let t0 = Instant::now();
        // Position first, then size, then position again: an app that clamps
        // the window to the screen (Chrome) would otherwise refuse a grow from
        // the old position, and the retry 60 ms later shows as a two-step.
        let errored = match self
            .p
            .set_window_frame(m.w.handle, rect, SetOrder::PosSizePos)
        {
            Ok(()) => false,
            Err(e) => {
                // The app is busy (launching, usually), or the element is
                // invalid for the moment (every window's is, around a
                // lock): try again later. An error from a write of ours
                // says nothing about whether the window exists; a window
                // taken for gone on one stayed on screen, unmanaged, and
                // the keys were dead to it.
                tracing::debug!(app = %m.w.app_label(), window = ?m.w.handle, "frame write failed ({e}); retrying");
                true
            }
        };
        tracing::trace!(
            handle = m.w.handle.0,
            ?rect,
            took_us = t0.elapsed().as_micros() as u64,
            "set frame"
        );
        let tx = FrameTx {
            win: id,
            target: rect,
            before,
            origin: before,
            // A known minimum: this is the last attempt, so the one
            // verify ends it.
            attempt: if stubborn && !errored {
                VERIFY_AFTER.len() as u8
            } else {
                1
            },
            errors: u8::from(errored),
            started: self.now,
            late: false,
            deadline: self.now
                + if errored {
                    ERROR_RETRY[0]
                } else {
                    VERIFY_AFTER[0]
                },
        };
        match self.txs.iter_mut().find(|t| t.win == id) {
            Some(t) => *t = tx,
            None => self.txs.push(tx),
        }
        true
    }

    /// Raise through the platform. The platform never activates an app
    /// for a window whose element is invalid (a document app woken with
    /// no windows opens a new one), and the window is kept: the element
    /// of a live window is invalid around a lock too, and only a destroy
    /// event, a dead process or a close the user asked for says gone.
    /// A raise of ours will come back as a `WindowFocused`, where the
    /// platform reports those: that one is not the user's doing.
    fn expect_echo(&mut self, h: WindowHandle) {
        if self.p.raise_echoes() {
            self.expire_echoes();
            if self.raise_echo.len() >= RAISE_ECHO_CAP {
                self.raise_echo.remove(0);
            }
            self.raise_echo.push((h, self.now));
        }
    }

    /// An echo not heard within `RAISE_ECHO_FOR` is not coming: the
    /// raise reached a window that was already the app's key window.
    fn expire_echoes(&mut self) {
        let now = self.now;
        self.raise_echo
            .retain(|&(_, at)| now.saturating_duration_since(at) < RAISE_ECHO_FOR);
    }

    fn raise_h(&mut self, h: WindowHandle) -> bool {
        match self.p.raise(h) {
            Ok(()) => true,
            Err(e) => {
                tracing::debug!(window = ?h, "raise failed: {e}");
                false
            }
        }
    }

    /// Minimums held `STUBBORN_FOR` without proof are dropped and their
    /// workspaces laid out again, so the size is asked for once more; a
    /// proven minimum stays.
    fn expire_stubborn(&mut self) {
        let now = self.now;
        let mut again: Vec<WorkspaceId> = Vec::new();
        for m in self.wins.values_mut() {
            if m.learned.until.is_some_and(|t| t <= now) {
                m.learned.until = None;
                m.learned.last_soft = m.learned.soft;
                m.learned.soft = Size::default();
                m.w.stubborn = m.learned.min_now();
                // Asked for while the minimum held, the slot may be one
                // the window never reached; kept, the expectation would
                // skip the write that asks again.
                m.w.expected = None;
                if !again.contains(&m.ws) {
                    again.push(m.ws);
                }
            }
        }
        for ws in again {
            self.relayout(ws);
        }
    }

    /// Verify due transactions: done, retry with `PosSizePos`, or give up and
    /// remember the size the app insists on.
    fn verify_frames(&mut self) {
        let now = self.now;
        let mons: Vec<Rect> = self.monitors.values().map(|m| m.info.frame).collect();
        let mut regrow: Vec<WorkspaceId> = Vec::new();
        let mut shelve: Vec<WindowId> = Vec::new();
        let mut i = 0;
        while i < self.txs.len() {
            let tx = self.txs[i];
            if tx.deadline > now {
                i += 1;
                continue;
            }
            let Some(m) = self.wins.get_mut(tx.win) else {
                self.txs.swap_remove(i);
                continue;
            };
            let Some(actual) = self.p.window_frame(m.w.handle) else {
                // Unreadable (the app is busy, or the window is going):
                // nothing is known, so nothing is expected. Left set, the
                // expectation made every later layout believe this frame
                // had been asked for and skip the write; a window whose
                // unpark fell here stayed parked until a restart.
                m.w.expected = None;
                self.txs.swap_remove(i);
                continue;
            };
            // An app at its minimum size answers two writes with the same
            // size and the right position; a third try would only add a
            // visible stutter. Measured against what the window had before
            // this write, not against `frame`, which a move echo of this
            // very write has already updated.
            let clamped = tx.attempt >= 2
                && (actual.x - tx.target.x).abs() <= MATCH_EPS
                && (actual.y - tx.target.y).abs() <= MATCH_EPS
                && (actual.w - tx.before.w).abs() <= MATCH_EPS
                && (actual.h - tx.before.h).abs() <= MATCH_EPS;
            let hid = parking::is_parked(&tx.target, &mons) && parking::is_parked(&actual, &mons);
            if hid && m.hide_tries > 0 {
                tracing::info!(app = %m.w.app_label(), window = ?m.w.handle, tries = m.hide_tries, "window hid after refusing to");
                m.hide_tries = 0;
            }
            if satisfied(&m.w, &actual, &tx.target, MATCH_EPS) {
                m.w.frame = actual;
                m.w.expected = None;
                m.missed = 0;
                self.txs.swap_remove(i);
            } else if hid {
                // A parking write asks for the window's own size off the
                // edge of its monitor, and macOS clamps a window taller
                // than that screen (a laptop after undocking) to fit. That
                // says nothing about what the app accepts; the window is
                // hidden, so wherever it landed is fine. A window that did
                // not land parked at all is not hidden, and is asked again
                // like any other: taken as done, it stayed in front of the
                // workspace switched to until the next switch.
                m.w.frame = actual;
                m.w.expected = None;
                self.txs.swap_remove(i);
            } else if tx.errors > 0 {
                // The last write errored: the app is busy. A slower clock,
                // and past its end the window is left where it is, still
                // a tile; its next frame or focus event, or the next
                // sweep, lays it out again (`relay`). Nothing about its
                // size is learned from an error.
                if usize::from(tx.errors) < ERROR_RETRY.len() {
                    let res = self
                        .p
                        .set_window_frame(m.w.handle, tx.target, SetOrder::PosSizePos);
                    let t = &mut self.txs[i];
                    match res {
                        Ok(()) => {
                            t.errors = 0;
                            t.attempt = 1;
                            t.before = actual;
                            t.started = now;
                            t.deadline = now + VERIFY_AFTER[0];
                        }
                        Err(_) => {
                            t.errors += 1;
                            t.deadline = now + ERROR_RETRY[usize::from(t.errors) - 1];
                        }
                    }
                    i += 1;
                } else {
                    tracing::warn!(
                        app = %m.w.app_label(),
                        window = ?m.w.handle,
                        "app errors on every frame write; laying it out again on its next event"
                    );
                    m.w.frame = actual;
                    m.w.expected = None;
                    m.relay = true;
                    self.txs.swap_remove(i);
                }
            } else if !tx.late && usize::from(tx.attempt) < VERIFY_AFTER.len() && !clamped {
                let res = self
                    .p
                    .set_window_frame(m.w.handle, tx.target, SetOrder::PosSizePos);
                let t = &mut self.txs[i];
                t.before = actual;
                match res {
                    Ok(()) => {
                        t.deadline = now + VERIFY_AFTER[usize::from(t.attempt)];
                        t.attempt += 1;
                    }
                    Err(_) => {
                        t.errors = 1;
                        t.deadline = now + ERROR_RETRY[0];
                    }
                }
                i += 1;
            } else if parking::is_parked(&tx.target, &mons) {
                // Three writes and still on screen. Nothing about its size
                // is learned from a parking write; the sweep asks again on
                // every rescan. Said once per window until it hides or is
                // shown (the count is said then), and past `HIDE_TRIES`
                // it is minimised instead (`shelve`).
                m.hide_tries = m.hide_tries.saturating_add(1);
                if m.hide_tries == 1 {
                    tracing::warn!(
                        app = %m.w.app_label(),
                        window = ?m.w.handle,
                        got = ?actual,
                        "window will not hide; asking again on every rescan"
                    );
                } else {
                    tracing::debug!(app = %m.w.app_label(), window = ?m.w.handle, tries = m.hide_tries, "window still will not hide");
                }
                if m.hide_tries >= HIDE_TRIES && !m.shelved {
                    shelve.push(tx.win);
                }
                m.w.frame = actual;
                m.w.expected = None;
                self.txs.swap_remove(i);
            } else if !tx.late {
                // About to give up: one more look, later, without a write.
                // A slow app finishes a resize long after it moved.
                let t = &mut self.txs[i];
                t.late = true;
                t.deadline = (tx.started + LATE_VERIFY).max(now);
                i += 1;
            } else {
                // Only a refused dimension teaches anything; the other one
                // was accepted and must stay free to change (a column of
                // two). Larger than asked is a minimum, smaller a stop
                // short (`Ceiling`).
                let over = |got: f64, want: f64| {
                    if got - want > MATCH_EPS { got } else { 0.0 }
                };
                let under = |got: f64, want: f64| {
                    if want - got > MATCH_EPS { got } else { 0.0 }
                };
                let min = Size {
                    w: over(actual.w, tx.target.w),
                    h: over(actual.h, tx.target.h),
                };
                let short = Size {
                    w: under(actual.w, tx.target.w),
                    h: under(actual.h, tx.target.h),
                };
                m.w.frame = actual;
                m.w.expected = None;
                self.txs.swap_remove(i);
                if min == Size::default() && short == Size::default() {
                    m.missed = m.missed.saturating_add(1);
                    // The size landed and the position did not: nothing
                    // about a size, and a window marked stubborn for it
                    // would have its next writes checked only once. Left
                    // to the next layout or the sweep.
                    tracing::debug!(app = %m.w.app_label(), window = ?m.w.handle, got = ?actual, "window did not move");
                    continue;
                }
                let was = (m.learned, m.w.ceiling, m.w.stubborn, m.w.max());
                let old = now.saturating_duration_since(m.adopted_at) >= STUBBORN_FOR;
                learn_min(&mut m.learned, min, tx.origin, now, old);
                learn_short(&mut m.w.ceiling, short, tx.target, tx.origin);
                m.w.stubborn = m.learned.min_now();
                // Said once per new minimum or maximum; a stop short (a
                // terminal's cells, maybe) and the same refusal again are
                // only debug.
                if (m.w.stubborn, m.w.max()) != (was.2, was.3) {
                    tracing::warn!(
                        app = %m.w.app_label(),
                        window = ?m.w.handle,
                        wanted = ?tx.target,
                        got = ?actual,
                        min = ?m.learned.min_now(),
                        max = ?m.w.max(),
                        held = m.learned.until.is_some(),
                        "window refuses its frame; keeping its size"
                    );
                } else {
                    tracing::debug!(app = %m.w.app_label(), window = ?m.w.handle, "still refuses its frame");
                }
                // The layout changes only for a new minimum or maximum;
                // the same one again would only write this window again,
                // and a window that ignores every write would be written
                // for ever. A stop short changes no layout: that size is
                // only not asked for again.
                if (m.w.stubborn, m.w.max()) != (was.2, was.3) && !regrow.contains(&m.ws) {
                    regrow.push(m.ws);
                }
                // At its insisted size in the right place is in its slot;
                // anywhere else is a miss (`SLOT_TRIES`).
                if !satisfied(&m.w, &actual, &tx.target, MATCH_EPS) {
                    m.missed = m.missed.saturating_add(1);
                }
            }
        }
        for ws in regrow {
            self.relayout(ws);
        }
        for id in shelve {
            self.shelve(id);
        }
    }

    /// A window that would not hide `HIDE_TRIES` times in a row is
    /// minimised instead: in front of the workspace shown it covered
    /// tiles for as long as its app refused, asked every rescan. Floating
    /// it onto the shown workspace would have kept it in front; minimised
    /// it is out of the way, still in the Dock, still on its own
    /// workspace, and shown again with it (`unshelve`). Its slot closes
    /// up meanwhile, as any minimised window's does. Its app may refuse
    /// this too: then it stays and is asked to hide as before.
    fn shelve(&mut self, id: WindowId) {
        let Some(m) = self.wins.get_mut(id) else {
            return;
        };
        if self.model.is_visible(m.ws) || m.w.away() {
            return;
        }
        m.shelved = true;
        let (h, tries) = (m.w.handle, m.hide_tries);
        match self.p.set_minimized(h, true) {
            Ok(()) => {
                let m = &self.wins[id];
                tracing::info!(app = %m.w.app_label(), window = ?h, tries, "window would not hide; minimised it until its workspace is shown");
                // Taken as minimised now, not on the echo: an app that
                // says yes and does nothing would otherwise be asked to
                // hide for good. Its frame is checked by the sweep.
                self.set_away(id, |w| w.minimized = true);
            }
            Err(e) => {
                let m = &self.wins[id];
                tracing::info!(app = %m.w.app_label(), window = ?h, tries, "window would not hide and cannot be minimised ({e}); asking it to hide again");
            }
        }
    }

    /// Shown again with its workspace: a window `shelve` minimised.
    fn unshelve(&mut self, id: WindowId) {
        let m = &mut self.wins[id];
        m.shelved = false;
        m.hide_tries = 0;
        if !m.w.minimized {
            return;
        }
        let h = m.w.handle;
        match self.p.set_minimized(h, false) {
            Ok(()) => {
                tracing::info!(app = %self.wins[id].w.app_label(), window = ?h, "its workspace is shown; un-minimised the window that would not hide");
                self.set_away(id, |w| w.minimized = false);
            }
            Err(e) => {
                tracing::debug!(window = ?h, "un-minimise failed: {e}");
            }
        }
    }

    fn on_window_frame(&mut self, h: WindowHandle, r: Rect) {
        let Some(id) = self.by_handle.get(&h).copied() else {
            return;
        };
        let m = &mut self.wins[id];
        if let Some(e) = m.w.expected
            && satisfied(&m.w, &r, &e, MATCH_EPS)
        {
            m.w.frame = r;
            m.w.expected = None;
            if m.hide_tries > 0 {
                let mons: Vec<Rect> = self.monitors.values().map(|m| m.info.frame).collect();
                let m = &mut self.wins[id];
                if parking::is_parked(&r, &mons) {
                    tracing::info!(app = %m.w.app_label(), window = ?m.w.handle, tries = m.hide_tries, "window hid after refusing to");
                    m.hide_tries = 0;
                }
            }
            self.txs.retain(|t| t.win != id);
            return;
        }
        let in_flight = self.txs.iter().any(|t| t.win == id);
        let unchanged = m.w.frame.approx_eq(&r, MATCH_EPS);
        m.w.frame = r;
        let kind = m.w.kind;
        // Seen at a size its learned limits say it cannot take: they were
        // wrong, or its app changed them. Not while parked (macOS cuts a
        // window to a small screen) and not in a full screen of any kind.
        if matches!(kind, WindowKind::Tiled | WindowKind::Floating)
            && !m.app_full
            && (m.w.stubborn.is_some() || m.w.ceiling != Default::default())
        {
            let mons: Vec<Rect> = self.monitors.values().map(|m| m.info.frame).collect();
            let m = &mut self.wins[id];
            if !parking::is_parked(&r, &mons) && relax(m, r) {
                tracing::info!(app = %m.w.app_label(), window = ?m.w.handle, at = ?r, "window took a size its learned limits ruled out; forgetting them");
            }
        }
        if !self.enabled {
            return;
        }
        // Into native fullscreen: asked before the in-flight check, since a
        // write of ours to a window going fullscreen is answered only with
        // errors and its transaction would swallow the one event that
        // says so.
        if kind.in_tree() && self.covers_monitor(&r) && self.check_native_fullscreen(id) {
            return;
        }
        // Into or out of its app's own full screen: before the in-flight
        // check for the same reason, and the error retries of a write
        // the app refuses would otherwise run on.
        if kind.in_tree() && self.app_fullscreen(id, r) {
            return;
        }
        let m = &mut self.wins[id];
        if in_flight || (unchanged && m.w.expected.is_none()) {
            return;
        }
        m.w.expected = None;
        let ws = m.ws;
        if kind.in_tree() && std::mem::take(&mut m.relay) {
            // Its app errored on every write until now, and this event
            // says it answers again: into its slot, not taken for a drag.
            self.relayout(ws);
            return;
        }
        // Asked on every move: a drag's last events can arrive after the
        // button is up, and one held move is enough.
        let by_hand = self.p.mouse_down() || self.drag.is_some_and(|d| d.0 == id && d.2);
        match kind {
            WindowKind::NativeFullscreen => {
                self.check_native_fullscreen(id);
            }
            WindowKind::Tiled | WindowKind::Fullscreen => {
                // The user is dragging or resizing a tiled window, or its
                // app is. Decide once it settles (see `settle_drag`), not
                // on every move event, or the window fights the pointer.
                self.drag = Some((id, self.now + DRAG_SETTLE, by_hand));
            }
            WindowKind::Floating => {
                if self.model.is_visible(ws) {
                    // Carried to another monitor it changes workspace once
                    // it comes to rest (`settle_drag`); otherwise a float
                    // goes where the user puts it.
                    self.drag = Some((id, self.now + DRAG_SETTLE, by_hand));
                } else {
                    self.relayout(ws);
                }
            }
            WindowKind::Unmanaged => {}
        }
    }

    /// Re-read the window's native-fullscreen flag (only when its frame hints
    /// at a change) and move it in or out of the tree. Returns whether it is
    /// now in native fullscreen. Asked of the window itself: in fullscreen
    /// it is on a Space of its own, which its app's window list does not
    /// show from the desktop, and looked up there it was never found; the
    /// window stayed a tile the size of the monitor, an empty hole on the
    /// desktop, with the other tiles squeezed beside it.
    fn check_native_fullscreen(&mut self, id: WindowId) -> bool {
        let Some(full) = self.p.window_fullscreen(self.wins[id].w.handle) else {
            return false;
        };
        let ws = self.wins[id].ws;
        let was = self.wins[id].w.kind == WindowKind::NativeFullscreen;
        if full && !was {
            tracing::info!(app = %self.wins[id].w.app_label(), window = ?self.wins[id].w.handle, "window went native fullscreen; leaving it to macOS");
            self.detach(id);
            let m = &mut self.wins[id];
            m.w.kind = WindowKind::NativeFullscreen;
            m.app_full = false;
            m.w.expected = None;
            self.txs.retain(|t| t.win != id);
            // Fullscreen on the window in use: the workspace's front now.
            if self.focused == Some(id)
                && let Some(w) = self.workspaces.get_mut(ws)
            {
                w.native = Some(id);
            }
            self.relayout(ws);
            self.dirty = true;
        } else if !full && was {
            let m = &mut self.wins[id];
            m.w.kind = WindowKind::Tiled;
            m.unfull = 0;
            // The slot a restore kept for it, else beside the focused tile.
            if !self.try_restore_slot(id) {
                self.attach(id, ws, true);
                self.relayout(ws);
            }
            self.dirty = true;
        }
        full
    }

    // ---- parking -------------------------------------------------------------

    fn park(&mut self, id: WindowId) {
        let m = &mut self.wins[id];
        if m.w.minimized || !(m.w.kind.in_tree() || m.w.kind == WindowKind::Floating) {
            return;
        }
        let Some(mon) = self
            .monitors
            .get(self.model.monitor_of(m.ws).unwrap_or(self.focused_monitor))
        else {
            return;
        };
        if m.w.kind == WindowKind::Floating && m.float_frame.is_none() {
            m.float_frame = Some(m.w.expected.unwrap_or(m.w.frame));
        }
        let size = m
            .float_frame
            .unwrap_or(m.w.expected.unwrap_or(m.w.frame))
            .size();
        let rect = parking::parking_rect(&mon.info.frame, mon.corner, size);
        self.request_frame(id, rect);
    }

    fn park_ws(&mut self, ws: WorkspaceId) {
        let mut ids = std::mem::take(&mut self.scratch_ids);
        ids.clear();
        let w = &self.workspaces[ws];
        self.tree.for_each_leaf(w.root, &mut |l| {
            if let Some(id) = self.tree.window_of(l) {
                ids.push(id);
            }
        });
        ids.extend_from_slice(&w.floating);
        for &id in &ids {
            self.park(id);
        }
        self.scratch_ids = ids;
    }

    /// Bring every parked window back on screen (disable, quit).
    fn unpark_all(&mut self) {
        let mons: Vec<Rect> = self.monitors.values().map(|m| m.info.frame).collect();
        let ids: Vec<WindowId> = self.wins.keys().collect();
        for id in ids {
            let ws = self.wins[id].ws;
            let hidden = !self.model.is_visible(ws);
            let m = &mut self.wins[id];
            if m.shelved && m.w.minimized {
                // Minimised in place of a hide (`shelve`): un-minimised as
                // a parked window is un-parked.
                m.shelved = false;
                let _ = self.p.set_minimized(m.w.handle, false);
                continue;
            }
            if m.w.minimized || !(m.w.kind.in_tree() || m.w.kind == WindowKind::Floating) {
                continue;
            }
            let cur = m.w.expected.unwrap_or(m.w.frame);
            if !hidden && !parking::is_parked(&cur, &mons) {
                continue;
            }
            let area = self
                .monitors
                .get(self.model.monitor_of(ws).unwrap_or(self.focused_monitor))
                .map(|mon| mon.info.visible)
                .unwrap_or(cur);
            let rect = match m.float_frame.take() {
                Some(f) => fit_into(f, &area),
                None => centered(cur, &area),
            };
            let _ = self.p.set_window_frame(m.w.handle, rect, SetOrder::SizePos);
            m.w.frame = rect;
            m.w.expected = None;
        }
        self.txs.clear();
    }
}

fn mon_frame(mons: &SlotMap<MonitorId, Mon>, m: MonitorId) -> Rect {
    mons.get(m).map(|m| m.info.frame).unwrap_or_default()
}

/// What "the same app" means for grouping: the bundle id, else the
/// process.
/// What a workspace made for one window of `app` is called before a
/// number is added: the app's last word that is not a number, lowercased,
/// what is in brackets left out (`Google Chrome` → `chrome`, `Visual
/// Studio Code` → `code`, `Microsoft Teams (work or school)` → `teams`),
/// as letters, digits, `-` and `_` (what the sheet's prompt can type),
/// at most 24 characters so `-NN` still fits a name.
fn app_ws_base(app: &str) -> String {
    let plain = app.split(['(', '[']).next().unwrap_or(app);
    let words: Vec<&str> = plain.split_whitespace().collect();
    let word = words
        .iter()
        .rev()
        .find(|w| !w.chars().all(|c| c.is_ascii_digit()))
        .or(words.last())
        .copied()
        .unwrap_or("");
    let mut s = String::new();
    for c in word.chars().flat_map(char::to_lowercase) {
        let c = if c.is_alphanumeric() || c == '_' {
            c
        } else {
            '-'
        };
        if c == '-' && (s.is_empty() || s.ends_with('-')) {
            continue;
        }
        s.push(c);
        if s.chars().count() >= 24 {
            break;
        }
    }
    while s.ends_with('-') {
        s.pop();
    }
    if s.is_empty() {
        s.push_str("window");
    }
    if tatami_protocol::check_workspace_name(&s).is_err() {
        s.push_str("-app");
    }
    s
}

fn app_key(w: &Window) -> String {
    w.bundle_id
        .clone()
        .unwrap_or_else(|| format!("pid:{}", w.pid))
}
