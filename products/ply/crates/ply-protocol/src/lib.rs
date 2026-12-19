// Wire protocol between `ply` (client) and `plyd` (daemon).
//
// Frames are length-prefixed: 4-byte big-endian u32 length, then a postcard
// payload. Client and server send distinct enums (ClientMsg / ServerMsg) so
// they evolve independently.

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Bump on ANY change to `ClientMsg` / `ServerMsg` / `LayoutSnapshot`.
/// postcard encodes enum variants by index, so a daemon that doesn't know
/// a variant decodes garbage rather than failing cleanly — the handshake
/// is the only thing standing between an upgrade and a silently dead
/// window. History: 1 = v0.1.0–v1.0.0; 2 = VersionMismatch + cwds;
/// 3 = SendInputTo / Ack; 4 = windows (tabs), zoom, sync, break pane; 5 = SwapPane; 6 = floating panes; 7 = layout presets; 8 = stacked panes; 9 = SplitPaneIn;
/// 10 = per-tab pane lists in SessionInfo; 11 = MovePaneTo; 12 = sized and
/// sequenced pane output (PaneResized before every replay); 13 = UpgradeDaemon;
/// 14 = master layout (`WindowSnapshot::master`, `LayoutPreset::Master`,
/// PromotePane). 15 = dwm's nmaster (`WindowSnapshot::masters`,
/// IncMasters). 16 = `LayoutSnapshot::protocol`, and dwm tiling is the
/// default for a tab. 17 = `RunIn` / `ClosePaneById` / `Spawned` / `Raise`,
/// and per-pane cwd, process, idle and focus in `PaneSummary`. 18 =
/// `ClosePaneById`'s session and name checks, `StopDaemon`. 19 = `Store`
/// (the encrypted state: status, unlock, export, import, recover, seal).
/// 20 = `FocusPaneById`. 21 = `RunPlace::SplitAt`. 22 =
/// `PaneSummary::floating`. 23 = `RunSplit` (before / size) and
/// `RunPlace::Tab`'s tiling. 24 = `QueryHistory` / `History` (shell
/// history and directory frecency), `ClearHistory`. 25 =
/// `PaneSummary::started`. 26 = `SessionInfo::cols` / `rows`. 27 =
/// `RenameWindowIn` / `CloseWindowIn` (a tab of any session). 28 =
/// finished-task notices: `WindowFocus`, `Marks`, `Notice`. 29 =
/// `InspectPane` / `PaneState` and the replicas' `InspectReplica` /
/// `ReplicaState` (`ply inspect`). 30 = `NoticeKind::Quiet`. 31 =
/// `SessionInfo::focused_at`. 32 = `SendReport`. 33 = `Peek`.
pub const PROTOCOL_VERSION: u32 = 33;
pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PaneId(pub u64);

impl std::fmt::Display for PaneId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "pane#{}", self.0)
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum SplitDir {
    /// Horizontal split line ⇒ panes stacked vertically.
    Horizontal,
    /// Vertical split line ⇒ panes side-by-side.
    Vertical,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum FocusMove {
    Left,
    Down,
    Up,
    Right,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum TreeNode {
    Leaf(PaneId),
    Split {
        dir: SplitDir,
        ratio: f32,
        a: Box<TreeNode>,
        b: Box<TreeNode>,
    },
    /// Panes sharing one slot: only `panes[active]` shows its content,
    /// the others collapse to one-row title bars (zellij stacked panes).
    Stack {
        panes: Vec<PaneId>,
        active: usize,
    },
}

/// One window (tab) of a session: its own pane tree and focus.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowSnapshot {
    pub name: String,
    pub tree: TreeNode,
    pub focused: PaneId,
    /// A pane shown alone at full size (tmux `z`); the tree is intact.
    pub zoomed: Option<PaneId>,
    /// Keyboard input to any pane of this window is sent to all of them.
    pub sync: bool,
    /// Panes drawn above the tiled tree at their own cell rects.
    #[serde(default)]
    pub floating: Vec<FloatSnapshot>,
    /// Whether the floating layer is shown.
    #[serde(default)]
    pub floating_visible: bool,
    /// dwm-style tiling: the tree is kept in master shape (one pane on
    /// the left, the rest stacked on the right) across every change —
    /// new panes become the master, closing one re-tiles the rest.
    #[serde(default)]
    pub master: bool,
    /// How many panes the master column holds in dwm tiling (dwm's
    /// nmaster): the first `masters` panes of the order share the left
    /// column, the rest the right. 1 unless raised with `masters +`.
    #[serde(default = "one")]
    pub masters: u16,
}

fn one() -> u16 {
    1
}

/// tmux-style preset arrangements for a window's tiled panes.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum LayoutPreset {
    /// Side by side, equal widths.
    EvenHorizontal,
    /// Stacked, equal heights.
    EvenVertical,
    /// One big pane on the left, the rest stacked on the right.
    MainVertical,
    /// One big pane on top, the rest side by side below.
    MainHorizontal,
    /// A near-square grid.
    Tiled,
    /// Not a one-shot shape like the others: toggles the window's sticky
    /// dwm tiling (see `WindowSnapshot::master`). Appended last — postcard
    /// encodes variants by index.
    Master,
}

impl LayoutPreset {
    /// The one-shot shapes `layout next` cycles through.
    pub const ALL: [LayoutPreset; 5] = [
        LayoutPreset::EvenHorizontal,
        LayoutPreset::EvenVertical,
        LayoutPreset::MainVertical,
        LayoutPreset::MainHorizontal,
        LayoutPreset::Tiled,
    ];

    pub fn name(self) -> &'static str {
        match self {
            LayoutPreset::EvenHorizontal => "even-horizontal",
            LayoutPreset::EvenVertical => "even-vertical",
            LayoutPreset::MainVertical => "main-vertical",
            LayoutPreset::MainHorizontal => "main-horizontal",
            LayoutPreset::Tiled => "tiled",
            LayoutPreset::Master => "master",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        let s = s.to_ascii_lowercase().replace('_', "-");
        if s == "master" || s == "dwm" {
            return Some(LayoutPreset::Master);
        }
        Self::ALL.iter().copied().find(|p| p.name() == s)
    }

    /// The preset after this one, wrapping. `Master` is outside the
    /// cycle: `next` from it starts the one-shot shapes over.
    pub fn next(self) -> Self {
        match Self::ALL.iter().position(|p| *p == self) {
            Some(i) => Self::ALL[(i + 1) % Self::ALL.len()],
            None => Self::ALL[0],
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct FloatSnapshot {
    pub pane: PaneId,
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LayoutSnapshot {
    /// The active window's tree (kept for clients that don't do tabs).
    pub tree: TreeNode,
    pub focused: PaneId,
    /// Window rect the daemon laid panes out against (cell-space).
    pub cols: u16,
    pub rows: u16,
    /// User-set pane labels. Empty for panes the user hasn't named.
    #[serde(default)]
    pub pane_names: std::collections::HashMap<PaneId, String>,
    /// Working directory of each pane's foreground process at snapshot
    /// time, so a daemon restart respawns shells where they were.
    #[serde(default)]
    pub cwds: std::collections::HashMap<PaneId, String>,
    /// Every window of the session, in tab order. `tree` / `focused`
    /// above mirror `windows[active]`.
    #[serde(default)]
    pub windows: Vec<WindowSnapshot>,
    #[serde(default)]
    pub active: usize,
    /// The `PROTOCOL_VERSION` of the daemon that wrote this. A layout
    /// decoded from an older shape carries that shape's version. It
    /// lets a newer daemon apply, once, a default that didn't exist
    /// when the layout was saved — dwm tiling, from 16 — without
    /// mistaking a tab someone turned it off in for one that never had
    /// the choice.
    #[serde(default)]
    pub protocol: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Hello {
    pub version: String,
    pub protocol_version: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaneSummary {
    pub id: PaneId,
    /// Last OSC 2 window title from the shell (empty if never set).
    pub title: String,
    /// 1-based index inside its list at snapshot time (the session's flat
    /// list in `SessionInfo::panes`, the tab's list in `WindowSummary`).
    pub index: u32,
    /// Working directory of the pane's foreground process; for a session
    /// that is only on disk, the one saved with its layout. Empty when
    /// unknown.
    pub cwd: String,
    /// Name of the pane's foreground process (`zsh`, `nvim`, `cargo`).
    /// Empty when unknown or the session is only on disk.
    pub process: String,
    /// The pane's own shell has the terminal: it is sitting at a prompt,
    /// and typing into it starts a command rather than feeding one.
    pub idle: bool,
    /// The session's focused pane (its active tab's focus).
    pub focused: bool,
    /// The user-set label (`rename pane`); empty for none.
    pub name: String,
    /// In its tab's floating layer rather than the tiled tree; it can't be
    /// split (`RunPlace::SplitAt` refuses it).
    pub floating: bool,
    /// Unix seconds the pane's own process (its shell, or what `ply run`
    /// started) started, from the OS; 0 when unknown or only on disk. A
    /// hot-swap keeps it. `klug migrate` asks whether any shell from
    /// before the move is still alive, still holding `~/.ply` paths
    /// (`ply daemon shells --before`).
    pub started: u64,
}

/// One tab of a session as the session picker shows it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowSummary {
    /// 0-based position in tab order (what `FocusWindow` takes).
    pub index: u32,
    /// Tab name; the daemon defaults it to the 1-based index as text.
    pub name: String,
    /// The session's active tab.
    pub active: bool,
    pub panes: Vec<PaneSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionInfo {
    pub name: String,
    pub pane_count: u32,
    pub attached: bool,
    /// Every pane of the session, flat. Filled in for live sessions; empty
    /// for purely on-disk sessions the daemon hasn't loaded yet.
    pub panes: Vec<PaneSummary>,
    /// The same panes grouped by tab, in tab order. Empty from daemons
    /// older than protocol 10 — clients fall back to `panes`.
    #[serde(default)]
    pub windows: Vec<WindowSummary>,
    /// GUI windows attached to the session right now.
    pub clients: u32,
    /// Unix seconds of the last attach or keystroke since the daemon
    /// started; 0 when there has been none (or it is only on disk).
    pub last_used: u64,
    /// The session's grid. With several windows attached it is the
    /// smallest of them in each direction (tmux's rule), so a bigger
    /// window shows empty space past it; `ply ls` says so. 0 × 0 when it
    /// is only on disk.
    pub cols: u16,
    pub rows: u16,
    /// Unix milliseconds of the last time a window showing the session
    /// gained the keyboard focus (`WindowFocus`), the latest of its
    /// windows; 0 with no window on it, or none focused since the daemon
    /// started. The session with the highest is the one the user was
    /// last in: a launcher (Pluck) opens its tab there rather than a new
    /// window. Strictly increasing across the daemon, so two focus
    /// changes in one millisecond still order.
    pub focused_at: u64,
}

/// Where `ClientMsg::RunIn` puts the new pane.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum RunPlace {
    /// A new tab of its own. `master` overrides `[layout] tiling` for
    /// that tab: `Some(false)` makes a manually tiled tab, where later
    /// splits land exactly where they are asked to.
    Tab { master: Option<bool> },
    /// Split off the session's focused pane.
    Split(RunSplit),
    /// Split off `pane`, in whatever tab holds it. It must be in the
    /// `RunIn` session and, with `name`, carry that label (the checks of
    /// `ClosePaneById`), or nothing is created.
    SplitAt {
        split: RunSplit,
        pane: PaneId,
        name: Option<String>,
    },
}

/// How `ply run --split` cuts the pane it goes beside. In a dwm-tiled
/// tab the new pane joins the dwm order instead and all of this is
/// ignored, as `dir` always was there.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct RunSplit {
    pub dir: SplitDir,
    /// The new pane goes first: left of, or above, the pane it splits.
    pub before: bool,
    /// The new pane's share of the split, in percent (1–99); half when
    /// unset.
    pub size: Option<u8>,
}

impl RunSplit {
    /// A plain split: the new pane after, half the space.
    pub fn new(dir: SplitDir) -> Self {
        Self {
            dir,
            before: false,
            size: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ClientMsg {
    Hello(Hello),
    /// Attach to an existing session by name, or create one if missing.
    Attach {
        session: String,
        cols: u16,
        rows: u16,
    },
    SendInput {
        pane: PaneId,
        bytes: Vec<u8>,
    },
    /// Resize the *window* — the daemon redistributes the rect across panes.
    ResizeWindow {
        cols: u16,
        rows: u16,
    },
    SplitPane {
        from: PaneId,
        dir: SplitDir,
        /// Override the command run inside the new pane. `None` falls
        /// back to `$SHELL` like every existing call site expects;
        /// `Some(argv)` is used by the AI sidecar feature to spawn
        /// `ply-ai` (or any other helper) instead of a shell.
        #[serde(default)]
        cmd: Option<Vec<String>>,
        /// Extra env vars to set on the spawned process. Used by the
        /// AI sidecar to pass `PLY_AI_PROVIDER` / `PLY_AI_SEED` etc.
        /// to `ply-ai` without futzing with argv quoting.
        #[serde(default)]
        env: Vec<(String, String)>,
    },
    ClosePane {
        pane: PaneId,
    },
    FocusPane {
        pane: PaneId,
    },
    FocusMove(FocusMove),
    ResizeSplit {
        pane: PaneId,
        dir: SplitDir,
        /// Signed delta in ratio units (e.g. 0.05 = 5% wider for `pane`).
        delta: f32,
    },
    ListSessions,
    /// Rename a session by name. `old` may equal the currently-attached
    /// session (rename in place) or any other session managed by the daemon.
    /// Daemon replies with `ServerMsg::SessionRenamed` on success, or
    /// `ServerMsg::Error` if `old` doesn't exist or `new` already does.
    RenameSession {
        old: String,
        new: String,
    },
    /// Delete a session by name. Kills its shells, frees its panes, and
    /// removes the entry from on-disk state. If the deleted session is the
    /// one currently attached, the server replies with `SessionDeleted`
    /// and the client should fall back to attaching to another session
    /// (or `default`).
    DeleteSession {
        name: String,
    },
    /// Set a user-visible label on a pane. Empty string clears the label.
    RenamePane {
        pane: PaneId,
        name: String,
    },
    /// Wipe every session on the daemon. Kills all shells across every
    /// session, then clears on-disk state so the next attach starts
    /// from a clean slate. The currently-attached client receives a
    /// `SessionsCleared { kept }` so it can re-attach to `kept` (the
    /// freshly-created replacement for the session that was active
    /// when the chord fired) — without that, the GUI would be
    /// stranded on a dangling session name.
    ClearAllSessions,
    Detach,
    /// Type into a pane of a named session *without* attaching (so the
    /// session's size and focus are untouched). `pane` defaults to the
    /// session's focused pane. Used by `ply send` for scripting and by
    /// the AI sidecar to paste a proposed command. Daemon replies `Ack`
    /// or `Error`.
    SendInputTo {
        session: String,
        pane: Option<PaneId>,
        bytes: Vec<u8>,
    },
    /// Windows (tabs). Indices are 0-based positions in tab order; `None`
    /// means the active window.
    NewWindow,
    CloseWindow {
        index: Option<usize>,
    },
    FocusWindow {
        index: usize,
    },
    /// +1 / -1 with wraparound.
    CycleWindow {
        delta: i32,
    },
    RenameWindow {
        index: Option<usize>,
        name: String,
    },
    MoveWindow {
        index: Option<usize>,
        delta: i32,
    },
    /// Toggle showing one pane alone at full size. `None` = focused pane.
    ToggleZoom {
        pane: Option<PaneId>,
    },
    /// Toggle synchronized input for the active window.
    ToggleSync,
    /// Move a pane out of its window into a new window of its own.
    BreakPane {
        pane: PaneId,
    },
    /// Swap `pane` with its neighbour in `dir` (or the next pane in layout
    /// order when `None`); focus follows the pane.
    SwapPane {
        pane: PaneId,
        dir: Option<FocusMove>,
    },
    /// Show / hide the active window's floating layer.
    ToggleFloating,
    /// Move a tiled pane into the floating layer, or a floating pane back
    /// into the tree.
    FloatPane {
        pane: PaneId,
    },
    /// Spawn a shell as a new floating pane.
    NewFloatingPane,
    MoveFloat {
        pane: PaneId,
        dx: i16,
        dy: i16,
    },
    /// Rebuild the active window's tiled tree in a preset arrangement;
    /// `None` cycles to the next preset.
    ApplyLayout {
        preset: Option<LayoutPreset>,
    },
    /// Toggle: stack `pane` with its sibling (or join the sibling's
    /// stack), or, if it is already stacked, split it back out.
    StackPane {
        pane: PaneId,
    },
    /// Spawn a shell stacked on the focused pane.
    NewStackedPane,
    /// Make another member of the focused pane's stack active.
    StackCycle {
        delta: i32,
    },
    /// Split a pane of a named session with a command, without
    /// attaching (like `SendInputTo`). `from` defaults to the session's
    /// focused pane. Used by the AI sidecar to open viewer panes.
    /// Daemon replies `Ack` or `Error`.
    SplitPaneIn {
        session: String,
        from: Option<PaneId>,
        dir: SplitDir,
        cmd: Vec<String>,
        env: Vec<(String, String)>,
    },
    ResizeFloat {
        pane: PaneId,
        dw: i16,
        dh: i16,
    },
    /// Move `pane` into `window` of `session` — another tab of this
    /// session, or a tab of an entirely different one — keeping the
    /// process running. It is split into that window's focused pane.
    /// Naming the session by string rather than assuming "the one I'm
    /// attached to" is what lets the picker offer every session at once.
    ///
    /// Appended, not inserted: postcard encodes variants by index.
    MovePaneTo {
        pane: PaneId,
        session: String,
        window: usize,
    },
    /// Replace the daemon's code in place with the `plyd` on disk, keeping
    /// every shell running (same pid, same PTYs). The daemon replies
    /// `Error` when the file on disk is the one it is already running, or
    /// when the swap fails before the exec; otherwise `Ack`, and then this
    /// connection ends as the old image goes — reconnect and re-attach.
    UpgradeDaemon,
    /// dwm's zoom: make `pane` the master of its window. In a master-layout
    /// window the pane moves to the head of the order and the rest shift
    /// down; if it already is the master, the next pane takes its place.
    /// In any other window it swaps with the first pane of the tree.
    PromotePane {
        pane: PaneId,
    },
    /// dwm's incnmaster: grow or shrink the master column of the client's
    /// window by `delta` panes (never below one). The daemon replies
    /// `Error` when the window isn't in dwm tiling.
    IncMasters {
        delta: i32,
    },
    /// Run `cmd` in a new pane of `session` — a tab of its own or a split
    /// of the focused pane — without attaching (`ply run`). The command is
    /// spawned directly, not through a shell, in `cwd` (else the focused
    /// pane's). With `create` a missing session is made first: for a tab,
    /// one whose only tab is the command; for a split, its first tab a
    /// shell in `cwd` to split. Without it a missing session is an error
    /// and nothing is created. `title` labels the pane. The new pane takes the
    /// focus of every window attached to the session, and those windows
    /// are asked to come forward (`ServerMsg::Raise`). Replies `Spawned`.
    RunIn {
        session: String,
        create: bool,
        place: RunPlace,
        cwd: Option<String>,
        title: Option<String>,
        cmd: Vec<String>,
        env: Vec<(String, String)>,
    },
    /// Close the pane with this id, whichever session holds it (`ply
    /// close-pane`): SIGHUP to its foreground process group and to its own
    /// process, then SIGKILL if it is still there after a grace period.
    /// The pane goes when its process does. With `session` or `name` the
    /// pane must be in that session, or carry that label (`RunIn`'s
    /// `title`), or nothing is closed: a launcher's id from an earlier
    /// `ListSessions` can't hit some other pane. Replies `Ack` or `Error`.
    ClosePaneById {
        pane: PaneId,
        session: Option<String>,
        name: Option<String>,
    },
    /// Save every session and exit, as on SIGTERM (`ply daemon stop`).
    /// Without `force`, a daemon with any live pane refuses with `Error`
    /// and keeps running. Replies `Ack` before it goes.
    StopDaemon {
        force: bool,
    },
    /// `ply store …`: the encrypted state file and its key, which only the
    /// daemon ever touches. Replies `Store` or `Error`.
    Store(StoreOp),
    /// Bring `pane` to the front: its tab becomes the active one and the
    /// pane takes the focus in every window on its session, and those
    /// windows are raised (`ply focus-pane`). The same `session` / `name`
    /// checks as `ClosePaneById`; a mismatch changes nothing. Replies
    /// `Spawned` (for the pane that was already there) or `Error`.
    FocusPaneById {
        pane: PaneId,
        session: Option<String>,
        name: Option<String>,
    },
    /// The shell history the daemon keeps from every pane's prompt marks:
    /// commands newest first (one row per distinct command line, its
    /// latest run), or directories by frecency. `query` keeps the rows
    /// containing it, ignoring ASCII case; `limit` caps the reply. Empty
    /// when `[shell] history = false`. Replies `History`.
    QueryHistory {
        kind: HistoryKind,
        query: String,
        limit: u32,
    },
    /// Forget the shell history, on disk and not yet flushed (`clear
    /// history` in the palette). Sessions are untouched. Replies `Ack`.
    ClearHistory,
    /// Rename tab `index` (0-based) of `session`, which need not be the
    /// one this client is attached to, nor running: a saved session's
    /// layout is edited on disk without starting its shells. Clients
    /// attached to `session` get the new `Layout`. Replies `Ack` or
    /// `Error`; a refusal changes nothing.
    RenameWindowIn {
        session: String,
        index: usize,
        name: String,
    },
    /// Close tab `index` (0-based) of `session`, attached to or not,
    /// running or saved; its shells end as `CloseWindow`'s do. A
    /// session's only tab is refused (delete the session instead).
    /// Replies `Ack` or `Error`; a refusal changes nothing.
    CloseWindowIn {
        session: String,
        index: usize,
    },
    /// This window gained (`true`) or lost the keyboard focus. Sent after
    /// every `Attached` and on every change. The daemon counts a pane as
    /// looked at only while a focused window shows it: a pane that
    /// finishes a command or asks for attention while nobody is looking
    /// gets a mark (`ServerMsg::Marks`), and the marks of what a focused
    /// window shows are cleared. No reply.
    WindowFocus {
        focused: bool,
    },
    /// `ply inspect`: a pane's terminal state, from the daemon's term and
    /// from every attached window's replica of it. `pane` names it; with
    /// none, the focused pane of `session`, or of the only live session.
    /// Replies `PaneState` or `Error`. Reads only: no state changes.
    InspectPane {
        pane: Option<PaneId>,
        session: Option<String>,
    },
    /// A window's answer to `ServerMsg::InspectReplica`: its replica's
    /// `Term::inspect` lines for `pane`, empty when it has none. No reply.
    ReplicaState {
        req: u64,
        pane: PaneId,
        lines: Vec<(String, String)>,
    },
    /// A mouse or focus report (DEC 1000-1006, 1004) for exactly this
    /// pane, which asked for it. Unlike `SendInput` it never fans out
    /// across a tab with synchronized input: the other panes did not ask,
    /// and a shell prints such a report as text (`[<35;120;40M`). No
    /// reply (reports come hundreds a second while the mouse moves).
    SendReport {
        pane: PaneId,
        bytes: Vec<u8>,
    },
    /// The pane this window's peek shows (`None`: the peek closed): an
    /// overlay over the focused pane showing another pane of the session.
    /// While the window has the keyboard focus, plyd counts that pane as
    /// seen, as it does the panes of the tab on screen: its mark is
    /// cleared and a notice from it is held back. The pane is not
    /// focused, resized or shown in any layout. No reply.
    Peek {
        pane: Option<PaneId>,
    },
}

/// One window's replica, in `PaneStateReport`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReplicaReport {
    /// Which window, numbered in the order they answered (1 is first).
    pub window: u32,
    pub lines: Vec<(String, String)>,
}

/// The answer to `ClientMsg::InspectPane`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PaneStateReport {
    pub pane: PaneId,
    pub session: String,
    /// The daemon's own term: `Term::inspect`, `(name, value)` lines.
    pub daemon: Vec<(String, String)>,
    /// Each attached window that answered in time.
    pub replicas: Vec<ReplicaReport>,
    /// Windows on the session when the question went out.
    pub windows: u32,
    /// The pane printed something while the answers were collected, so a
    /// difference may be output still on its way to a window.
    pub output_moved: bool,
}

/// A pane's mark for something that happened while nobody was looking
/// at it. Cleared when a focused window shows the pane.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum Mark {
    /// A command finished with exit 0 (✓).
    Done,
    /// A command finished with any other exit (✗).
    Failed,
    /// The program rang the bell or sent a notification (`OSC 9`, `777`,
    /// `99`): it wants you (•).
    Attention,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct PaneMark {
    pub pane: PaneId,
    pub mark: Mark,
}

/// What `ServerMsg::Notice` tells a window to put on the desktop.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum NoticeKind {
    /// A command finished. `cmd` is empty when the shell didn't say.
    Done {
        exit: Option<i32>,
        secs: u64,
        cmd: String,
    },
    /// A program asked for attention: the bell (both empty) or a
    /// notification's own words.
    Attention { title: String, body: String },
    /// A program other than the shell at its prompt printed for `secs`
    /// and then went quiet: it has most likely finished and is waiting.
    /// `process` is the pane's foreground program; empty when unknown.
    Quiet { process: String, secs: u64 },
}

/// A desktop notice the daemon wants shown, with where it happened.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Notice {
    pub session: String,
    /// 0-based tab, and its name (the 1-based number when unnamed).
    pub tab: u32,
    pub tab_name: String,
    pub pane: PaneId,
    /// 1-based position of the pane in its tab.
    pub pane_index: u32,
    /// The user's label for the pane; empty for none.
    pub pane_name: String,
    pub kind: NoticeKind,
}

/// What `ClientMsg::QueryHistory` asks for.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum HistoryKind {
    /// Commands, newest first.
    Commands,
    /// Directories commands ran in (or `cd`'d to), best first by zoxide's
    /// frecency: visits × a weight for how recent the last one was.
    /// Directories that no longer exist are left out.
    Dirs,
}

/// One row of `ServerMsg::History`. For `HistoryKind::Dirs`, `cwd` is the
/// directory, `ts` its last visit, and `cmd` / `session` / `exit` are
/// empty.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HistoryItem {
    /// Unix seconds when the command finished.
    pub ts: u64,
    pub session: String,
    /// Where it ran (the shell's OSC 7 directory).
    pub cwd: String,
    pub cmd: String,
    pub exit: Option<i32>,
}

/// A passphrase or key on the wire. Its `Debug` never shows it, so a
/// logged `ClientMsg` can't leak one.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Secret(pub Vec<u8>);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret([redacted])")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum StoreOp {
    Status,
    /// Read the key again, this time letting the keychain ask.
    Unlock,
    /// Re-encrypt the state into `path` under a passphrase.
    Export {
        path: String,
        passphrase: Secret,
    },
    /// Replace the state with an export's; `replace` when it has data.
    Import {
        path: String,
        passphrase: Secret,
        replace: bool,
    },
    /// The state key, decrypted by the CLI from `db-key.age`.
    Recover {
        key: Secret,
    },
    /// Seal the key to the recovery recipient now.
    Seal,
    /// A consistent encrypted copy at `path` (`ply checkpoint`).
    Snapshot {
        path: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum StoreReply {
    Status(StoreStatus),
    /// Done; one line saying what happened.
    Done(String),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StoreStatus {
    /// "open", or "locked": the daemon is running with persistence off.
    pub state: String,
    pub reason: Option<String>,
    pub db: String,
    /// "keychain", "secret-service", "file" (Linux without one), "test".
    pub keystore: String,
    pub account: String,
    pub sessions: u32,
    /// "sealed" to the current recipient, "stale" (an old one, or no
    /// current one), or "none".
    pub recovery: String,
    pub recipient: Option<String>,
    pub sealed_to: Option<String>,
    pub blob: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ServerMsg {
    Hello(Hello),
    Attached {
        session: String,
        layout: LayoutSnapshot,
    },
    /// Per-pane replay sent after Attached so the client's parsers catch up.
    PaneReplay {
        pane: PaneId,
        bytes: Vec<u8>,
    },
    PaneOutput {
        pane: PaneId,
        bytes: Vec<u8>,
    },
    PaneExit {
        pane: PaneId,
        status: Option<i32>,
    },
    /// Layout changed (split/close/focus/resize). Replaces the prior layout.
    Layout(LayoutSnapshot),
    Sessions(Vec<SessionInfo>),
    SessionRenamed {
        old: String,
        new: String,
    },
    /// Sent in response to `ClientMsg::DeleteSession` after the daemon has
    /// killed the session's shells and removed it from on-disk state. The
    /// client uses this to drop the entry from its picker. Also sent,
    /// unasked, to every client attached to a session whose last shell
    /// exited, once the daemon has dropped it the same way: a window on
    /// that session closes.
    SessionDeleted {
        name: String,
    },
    /// Sent after `ClearAllSessions`. `kept` is the replacement
    /// session the daemon spun up for the still-attached client
    /// (using the same name it was on, so re-attach is seamless).
    SessionsCleared {
        kept: String,
    },
    Error(String),
    /// The daemon binary is a different release than the client. Sent in
    /// place of `Hello`; the daemon then persists and exits so the client
    /// can spawn one that matches its own version.
    VersionMismatch {
        daemon: String,
        client: String,
    },
    /// Generic success reply for request/response style messages.
    Ack,
    /// The daemon resized this pane's terminal. Sent at the exact point in
    /// the pane's output stream where the daemon applied it, so the
    /// client's replica wraps and clamps the bytes on either side the same
    /// way the daemon's did; the `Layout` that follows carries the same
    /// size. One also precedes every `PaneReplay`, so the replica is the
    /// shape the dump was rendered for.
    PaneResized {
        pane: PaneId,
        rows: u16,
        cols: u16,
    },
    /// Reply to `RunIn`: the pane it made, the 0-based tab it is in, and
    /// how many windows are attached to the session (none: the caller may
    /// want to open one). Also the reply to `FocusPaneById`, for the pane
    /// it focused.
    Spawned {
        session: String,
        pane: PaneId,
        window: u32,
        clients: u32,
    },
    /// Bring this window forward: something was just started in the
    /// session for the user to look at (`RunIn`).
    Raise,
    /// The answer to `ClientMsg::Store`.
    Store(StoreReply),
    /// The answer to `ClientMsg::QueryHistory`, saying which kind it
    /// answers so a reply can't land in the other picker.
    History {
        kind: HistoryKind,
        items: Vec<HistoryItem>,
    },
    /// Every pane mark the daemon holds, across all sessions, replacing
    /// the last set. Sent to each attached window after `Attached` and
    /// whenever a mark is set or cleared.
    Marks(Vec<PaneMark>),
    /// Show this on the desktop. Sent to one attached window only (the
    /// focused one, else the first), and only when `[notify]` wants a
    /// desktop notice for it and no focused window shows the pane.
    Notice(Notice),
    /// Answer with `ClientMsg::ReplicaState`: this window's replica of
    /// `pane`, for `ply inspect`. Sent in the pane's output stream at the
    /// point where the daemon read its own term, so the answer reflects
    /// the same bytes.
    InspectReplica {
        req: u64,
        pane: PaneId,
    },
    /// The answer to `ClientMsg::InspectPane`.
    PaneState(PaneStateReport),
}

#[derive(Debug, thiserror::Error)]
pub enum ProtocolError {
    #[error("serialization failed: {0}")]
    Serde(#[from] postcard::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("frame exceeds {MAX_FRAME_BYTES} bytes: {0}")]
    FrameTooLarge(usize),
    #[error("peer closed connection")]
    Closed,
}

pub fn encode<M: Serialize>(msg: &M) -> Result<Vec<u8>, ProtocolError> {
    let body = postcard::to_allocvec(msg)?;
    if body.len() > MAX_FRAME_BYTES {
        return Err(ProtocolError::FrameTooLarge(body.len()));
    }
    let mut frame = Vec::with_capacity(body.len() + 4);
    frame.extend_from_slice(&(body.len() as u32).to_be_bytes());
    frame.extend_from_slice(&body);
    Ok(frame)
}

pub fn decode<M: for<'de> Deserialize<'de>>(payload: &[u8]) -> Result<M, ProtocolError> {
    Ok(postcard::from_bytes(payload)?)
}

pub async fn write_frame<W, M>(w: &mut W, msg: &M) -> Result<(), ProtocolError>
where
    W: AsyncWriteExt + Unpin,
    M: Serialize,
{
    let frame = encode(msg)?;
    w.write_all(&frame).await?;
    w.flush().await?;
    Ok(())
}

pub async fn read_frame<R, M>(r: &mut R) -> Result<M, ProtocolError>
where
    R: AsyncReadExt + Unpin,
    M: for<'de> Deserialize<'de>,
{
    let mut len_buf = [0u8; 4];
    match r.read_exact(&mut len_buf).await {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
            return Err(ProtocolError::Closed);
        }
        Err(e) => return Err(e.into()),
    }
    let len = u32::from_be_bytes(len_buf) as usize;
    if len > MAX_FRAME_BYTES {
        return Err(ProtocolError::FrameTooLarge(len));
    }
    let mut body = vec![0u8; len];
    r.read_exact(&mut body).await?;
    decode(&body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_client_msg() {
        let msg = ClientMsg::SendInput {
            pane: PaneId(7),
            bytes: vec![b'h', b'i'],
        };
        let bytes = encode(&msg).unwrap();
        let back: ClientMsg = decode(&bytes[4..]).unwrap();
        match back {
            ClientMsg::SendInput { pane, bytes } => {
                assert_eq!(pane, PaneId(7));
                assert_eq!(bytes, b"hi");
            }
            _ => panic!("wrong variant"),
        }
    }

    /// postcard writes a variant as its index: the notice messages are
    /// appended after every older one, so an older one keeps its number.
    #[test]
    fn notice_messages_are_appended_and_roundtrip() {
        let index = |frame: Vec<u8>| frame[4];
        let close = ClientMsg::CloseWindowIn {
            session: "s".into(),
            index: 0,
        };
        let focus = ClientMsg::WindowFocus { focused: true };
        assert_eq!(
            index(encode(&focus).unwrap()),
            index(encode(&close).unwrap()) + 1
        );
        let history = ServerMsg::History {
            kind: HistoryKind::Dirs,
            items: Vec::new(),
        };
        assert_eq!(
            index(encode(&history).unwrap()),
            17,
            "History kept its place"
        );
        let marks = ServerMsg::Marks(vec![
            PaneMark {
                pane: PaneId(3),
                mark: Mark::Failed,
            },
            PaneMark {
                pane: PaneId(9),
                mark: Mark::Attention,
            },
        ]);
        assert_eq!(index(encode(&marks).unwrap()), 18);
        let notice = ServerMsg::Notice(Notice {
            session: "work".into(),
            tab: 1,
            tab_name: "2".into(),
            pane: PaneId(4),
            pane_index: 1,
            pane_name: String::new(),
            kind: NoticeKind::Done {
                exit: Some(1),
                secs: 192,
                cmd: "cargo test".into(),
            },
        });
        assert_eq!(index(encode(&notice).unwrap()), 19);
        // `Quiet` came after `Done` and `Attention`: appended, so the two
        // older kinds keep their indices.
        let quiet = ServerMsg::Notice(Notice {
            kind: NoticeKind::Quiet {
                process: "claude".into(),
                secs: 252,
            },
            ..match &notice {
                ServerMsg::Notice(n) => n.clone(),
                _ => unreachable!(),
            }
        });
        let frame = encode(&quiet).unwrap();
        let kind_at = frame.len() - 1 - "claude".len() - 1 - 2;
        assert_eq!(frame[kind_at], 2, "Quiet is the third NoticeKind");
        for msg in [marks, notice, quiet] {
            let frame = encode(&msg).unwrap();
            let back: ServerMsg = decode(&frame[4..]).unwrap();
            assert_eq!(format!("{back:?}"), format!("{msg:?}"));
        }
        let frame = encode(&focus).unwrap();
        let back: ClientMsg = decode(&frame[4..]).unwrap();
        assert!(matches!(back, ClientMsg::WindowFocus { focused: true }));
    }

    #[test]
    fn frame_length_matches_payload() {
        let msg = ClientMsg::ListSessions;
        let frame = encode(&msg).unwrap();
        let len = u32::from_be_bytes([frame[0], frame[1], frame[2], frame[3]]) as usize;
        assert_eq!(len + 4, frame.len());
    }
}
