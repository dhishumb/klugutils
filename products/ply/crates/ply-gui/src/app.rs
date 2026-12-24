use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::sidebar::{Group, Sidebar};
use crate::tabflash::{TabFlash, Whereabouts};
use crate::whichkey::WhichKey;

use notify_debouncer_mini::{DebounceEventResult, Debouncer, new_debouncer, notify::RecursiveMode};

use arboard::Clipboard;
use ply_core::input::{
    Key, KeyEncoding, Mods, MouseButton, MouseEventKind, key_to_bytes, mouse_to_bytes_sgr,
    mouse_to_bytes_x10,
};
use ply_mux::PaneTree;
use ply_protocol::{
    ClientMsg, HistoryKind, LayoutSnapshot, PaneId, ServerMsg, SplitDir, StoreOp, StoreReply,
};
use ply_term::MouseMode;
use ply_term::Term;
use tokio::sync::mpsc::UnboundedSender;
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalPosition;
use winit::event::{ElementState, MouseButton as WMouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::ModifiersState;
use winit::window::{Window, WindowId};

use crate::copy_mode::{CopyState, Outcome as CopyOutcome, copy_key};
use crate::input_map::translate_key;
use crate::render::{
    FinderKindHint, FinderOverlay, HelpCategory, HelpOverlay, HelpRow, PaletteOverlay, PaneRender,
    PeekOverlay, PeekView, Renderer, WhichKeyOverlay, WindowRender,
};
use crate::selection::{CellPos, Selection};
use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;

use ply_finder::{Finder, RankedMatch, SearchHit};
use ply_palette::{Action, Direction as PDir, Palette};

use crate::keymap::{KeyChord, Keymap};

pub const INITIAL_COLS: u16 = 100;
pub const INITIAL_ROWS: u16 = 32;
const PIXEL_LINES_PER_TICK: f32 = 18.0;
/// Divider move per ⌘-arrow press, as a fraction of the parent split.
/// 2% is a couple of cells on a full-width split — nudge, not lurch.
const RESIZE_STEP: f32 = 0.02;

/// Decoded RGBA buffer for a Kitty graphics protocol image, ready for
/// the renderer to upload to a wgpu texture and draw at `(place_row,
/// place_col)`. Kept on `State` keyed by `(pane, id)`.
#[derive(Debug, Clone)]
pub struct DecodedImage {
    pub width: u32,
    pub height: u32,
    /// `width * height * 4` bytes, row-major, top-to-bottom.
    pub rgba: Vec<u8>,
    pub place_row: u16,
    pub place_col: u16,
    /// `c=` / `r=` from the protocol: requested display size in cells.
    /// Zero means "use the image's native pixel size mapped 1:1 to the
    /// surface". chafa and `kitty +kitten icat` always set these so
    /// the image lands on a predictable cell rect.
    pub cells_w: u16,
    pub cells_h: u16,
    /// `z=` from the protocol: relative stacking order when multiple
    /// images overlap (higher draws on top). Negative is allowed.
    pub z_index: i32,
    /// `X=` / `Y=` sub-cell pixel offsets — shift the draw position by
    /// this many pixels inside the placement cell.
    pub offset_x: u32,
    pub offset_y: u32,
    /// `a=t` transmissions store the RGBA without displaying it; a
    /// later `a=p` flips this to `false` and supplies fresh placement
    /// coordinates. Renderer skips hidden entries when building draws
    /// and coverage.
    pub hidden: bool,
    /// Monotonic insertion sequence — used for FIFO eviction when total
    /// decoded-image RGBA exceeds `IMAGE_BYTE_BUDGET`. Older entries
    /// (lowest seq) get dropped first.
    pub insertion_seq: u64,
}

/// Soft cap on the total RGBA bytes held in `decoded_images`. Beyond
/// this, the oldest hidden entries get evicted first, then the oldest
/// visible ones. 256 MiB is comfortable for a handful of full-screen
/// images plus the typical chafa/icat thumbnail workload, and well
/// under the per-process address space we want to keep clear for
/// scrollback + the wgpu atlas.
const IMAGE_BYTE_BUDGET: usize = 256 * 1024 * 1024;

/// Hand a URL to the OS.
fn open_url(url: &str) {
    #[cfg(target_os = "macos")]
    let prog = "open";
    #[cfg(not(target_os = "macos"))]
    let prog = "xdg-open";
    if let Err(e) = std::process::Command::new(prog)
        .arg(url)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        tracing::warn!(error = %e, url, "open url failed");
    }
}

/// Keep a float's rect inside the window (mirrors the daemon's rule).
fn clamp_float(r: ply_mux::Rect, win: ply_mux::Rect) -> ply_mux::Rect {
    let w = r.w.clamp(4, win.w.max(4));
    let h = r.h.clamp(2, win.h.max(2));
    let x = r.x.min(win.w.saturating_sub(w));
    let y = r.y.min(win.h.saturating_sub(h));
    ply_mux::Rect::new(win.x + x, win.y + y, w, h)
}

/// The whole slot of a stack showing `content`: the content plus the
/// title bars of the stack's `members`, which sit directly above and
/// below it.
fn stack_slot(
    content: ply_mux::Rect,
    bars: &[ply_mux::StackBar],
    members: &[ply_protocol::PaneId],
) -> ply_mux::Rect {
    let (mut y0, mut y1) = (content.y, content.y + content.h);
    for b in bars.iter().filter(|b| members.contains(&b.pane)) {
        y0 = y0.min(b.rect.y);
        y1 = y1.max(b.rect.y + b.rect.h);
    }
    ply_mux::Rect::new(content.x, y0, content.w, y1 - y0)
}

fn cursor_style_from_config(c: &ply_config::Cursor) -> ply_term::CursorStyle {
    use ply_term::CursorShape as S;
    ply_term::CursorStyle {
        shape: match c.shape {
            ply_config::CursorShape::Block => S::Block,
            ply_config::CursorShape::Bar => S::Bar,
            ply_config::CursorShape::Underline => S::Underline,
        },
        blink: c.blink,
    }
}

/// The window's copy of a pane's terminal: the theme's colours and the
/// configured cursor. Its history is `ply_term::SCROLLBACK_ROWS`, as
/// plyd's is; no config sets it.
fn new_replica(
    rows: u16,
    cols: u16,
    (fg, bg, cursor): ([u8; 3], [u8; 3], [u8; 3]),
    default_cursor: ply_term::CursorStyle,
) -> Term {
    let mut t = Term::new(rows, cols);
    t.set_palette_colors(fg, bg, cursor);
    t.set_default_cursor_style(default_cursor);
    t
}

/// `PLY_LATENCY=1` — per-frame / per-keystroke timing lines. Read once;
/// `std::env::var_os` takes the process env lock and this sits on the
/// output and frame hot paths.
fn latency_trace() -> bool {
    static V: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *V.get_or_init(|| std::env::var_os("PLY_LATENCY").is_some())
}

/// `PLY_DUMP_PTY=1` — hex-dump every PTY chunk. Read once, as above.
fn dump_pty() -> bool {
    static V: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *V.get_or_init(|| std::env::var_os("PLY_DUMP_PTY").is_some())
}

#[derive(Debug)]
pub enum UserEvent {
    Server(ServerMsg),
    /// The palette's `unlock`, answered on a connection of its own (the
    /// window's stays free for keys while the keychain dialog is up):
    /// plyd's line, or why not.
    Unlocked(Result<String, String>),
    /// `restart now`'s check that the plyd it would start can read the
    /// state key: its line, or why not. Nothing has been stopped yet.
    RestartChecked(Result<String, String>),
    /// The palette's `inspect`, answered on a connection of its own (plyd
    /// asks this window for its replica over the main one meanwhile): the
    /// report and its count of differences, or why not.
    Inspected(Result<(String, usize), String>),
    /// The daemon hung up and the client is reconnecting (a daemon
    /// upgrade, most often).
    Reconnecting,
    /// The client gave up reconnecting to the daemon. In a remote window
    /// also why it never got through (another release, no plyd there,
    /// ssh's own error).
    Disconnected(String),
    /// A remote window's reconnect attempt failed, and why; it tries
    /// again.
    RemoteRetry(String),
    /// A remote window's host answered, with no plyd serving there (it is
    /// restarting, most likely), and why; it waits for one a while.
    RemoteWaiting(String),
    /// What one `[remote] hosts` entry said to the ⌘o opening numbered
    /// `opening` (`RemoteListing`), within its bound.
    RemoteListed {
        opening: u64,
        host: String,
        heard: crate::sidebar::Heard,
    },
    /// The daemon answered a reconnect as release `version` (after a
    /// hot-swap, most often). `lost`: it wouldn't serve this window, and
    /// why. Either way the window may follow it (`follow`).
    DaemonBuild {
        version: String,
        lost: Option<String>,
    },
    /// Background file-walker result. Wakes the picker so it can swap in the
    /// real file list. `cwd` identifies which walk this is for; if the user
    /// has moved on (closed the picker, opened a different dir) we discard.
    FilesScanned {
        cwd: std::path::PathBuf,
        items: Vec<String>,
        truncated: bool,
    },
    /// Background ripgrep result. Only applied if `query` still matches the
    /// picker's current input (so a stale slow search doesn't clobber the
    /// view after the user kept typing).
    RgScanned {
        cwd: std::path::PathBuf,
        query: String,
        hits: Vec<SearchHit>,
    },
    /// A Kitty graphics protocol image finished decoding on a rayon worker
    /// thread. RGBA is laid out as `width * height * 4` bytes, row-major,
    /// top-to-bottom. The renderer side keys it by `(pane, id)` and
    /// places the quad at `(place_row, place_col)`.
    ImageDecoded {
        pane: PaneId,
        id: u32,
        width: u32,
        height: u32,
        place_row: u16,
        place_col: u16,
        cells_w: u16,
        cells_h: u16,
        z_index: i32,
        offset_x: u32,
        offset_y: u32,
        rgba: Vec<u8>,
        /// `false` for `a=t` transmissions — the image lands in
        /// `decoded_images` with `hidden = true` so a later `a=p` can
        /// place it without re-decoding.
        display: bool,
    },
    /// A Kitty graphics decode failed (bad base64, malformed PNG, etc.).
    /// Logged once at warn level so the user knows nothing rendered;
    /// nothing else happens.
    ImageDecodeFailed {
        pane: PaneId,
        id: u32,
        reason: String,
    },
    /// The user saved `~/.ply/config.toml`. The debounced watcher in
    /// State posts this; the handler re-reads the file via
    /// `ply_config::load` and re-applies theme / font / cursor / mouse
    /// settings live. Transparent ↔ opaque transitions (bg_opacity
    /// crossing 1.0) still require a relaunch — winit can't flip the
    /// transparent flag after window creation — so we just log a warn
    /// when that happens.
    ConfigReload,
    /// `ply window heal` (SIGUSR2, caught by `heal::start`): put the
    /// window right whatever it believes about itself.
    Heal,
    /// The window is shown: enter the fullscreen a re-exec carried
    /// (`State::pending_fullscreen`).
    EnterCarriedFullscreen,
    /// Plyterm's notification center answered (macOS): permission, a
    /// refused banner, a click (`notify::Notifier::event`).
    #[cfg(target_os = "macos")]
    Notice(crate::notify::NoticeEvent),
}

/// How long a daemon refusal stays on the tab bar (or its popup).
const NOTICE_TTL: Duration = Duration::from_secs(6);

/// A key the hint takes for itself (`App::hint_key`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HintKey {
    Next,
    Prev,
    Help,
}

/// The which-key sheet's notion of where it is; a change between two
/// key presses is what re-arms or pins it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum WkLevel {
    /// Terminal mode, no key mode: the ⌘-held level.
    Top,
    Mode(String),
    Copy,
    Search,
    Confirm,
    /// A mode with its own chrome (help, palette, finder, rename).
    None,
}

#[derive(Debug)]
#[allow(clippy::large_enum_variant)]
enum Mode {
    Terminal,
    /// Full-screen help overlay listing every multiplexer chord. `query`
    /// filters the visible entries; type to search, Esc closes.
    Help {
        query: String,
        /// First visible body row; clamped by the renderer each frame.
        scroll: usize,
        /// Sidebar category shown while `query` is empty.
        category: usize,
        /// Selected search hit while `query` is non-empty.
        cursor: usize,
    },
    Palette {
        buffer: Palette,
        error: Option<String>,
    },
    Finder(FinderState),
    /// Single-line inline editor for renaming a pane or a tab, seeded
    /// with its current name. Same popup chrome as the picker's inline
    /// rename. `error` is a refusal shown in place of the footer; the
    /// editor stays open so the user can fix the name.
    Rename {
        target: RenameTarget,
        input: String,
        cursor: usize,
        error: Option<String>,
    },
    /// Vim-style "normal mode" overlay: cursor lives on the grid, hjkl
    /// moves it, `v` starts a visual selection, `y` yanks it to the
    /// system clipboard, Esc bails out. Browsing scrollback / picking
    /// text for later AI prompts without touching the mouse.
    Copy(CopyState),
    /// Incremental scrollback search in the focused pane.
    Search(SearchState),
    /// A y / n question on the which-key sheet: before a destructive
    /// server-wide action, or when a pane asks to read the clipboard.
    /// The title row carries the question (`State::confirm_title`);
    /// Esc / `n` says no.
    Confirm(ConfirmAction),
    /// Another pane of the session over this one, live, or the picker
    /// of them (`crate::peek`). Every key is the peek's; only its send
    /// field reaches a pane, that pane alone.
    Peek(crate::peek::Peek),
}

#[derive(Debug, Clone)]
struct SearchState {
    pane: PaneId,
    query: String,
    /// `(abs_row, col, len)` oldest first.
    matches: Vec<(u64, u16, u16)>,
    current: Option<usize>,
}

impl SearchState {
    /// Recompute matches and pick the nearest one at or above the viewport
    /// bottom, then scroll to it.
    fn refresh(&mut self, t: &mut Term) {
        self.matches = t.find(&self.query);
        let bottom = t.viewport_top_abs() + t.size().0 as u64;
        self.current = self
            .matches
            .iter()
            .rposition(|(abs, _, _)| *abs < bottom)
            .or(if self.matches.is_empty() {
                None
            } else {
                Some(0)
            });
        self.show(t);
    }

    fn step(&mut self, t: &mut Term, delta: i32) {
        if self.matches.is_empty() {
            return;
        }
        let n = self.matches.len() as i32;
        let cur = self.current.map(|c| c as i32).unwrap_or(n - 1);
        self.current = Some(((cur + delta).rem_euclid(n)) as usize);
        self.show(t);
    }

    /// Scroll so the current match is visible (a few rows from the top).
    fn show(&self, t: &mut Term) {
        let Some(i) = self.current else {
            return;
        };
        let (abs, _, _) = self.matches[i];
        let top = t.viewport_top_abs();
        let rows = t.size().0 as u64;
        if abs < top || abs >= top + rows {
            t.scroll_to_abs_row(abs.saturating_sub(2).max(t.oldest_abs_row()));
        }
    }

    /// Viewport-relative highlights for the renderer.
    fn highlights(&self, t: &Term) -> Vec<(u16, u16, u16, bool)> {
        let top = t.viewport_top_abs();
        let rows = t.size().0 as u64;
        self.matches
            .iter()
            .enumerate()
            .filter(|(_, (abs, _, _))| *abs >= top && *abs < top + rows)
            .map(|(i, (abs, col, len))| ((abs - top) as u16, *col, *len, Some(i) == self.current))
            .collect()
    }
}

/// What a `Mode::Confirm` question is about, and so what yes does.
#[derive(Debug, Clone, Copy)]
enum ConfirmAction {
    /// `ClientMsg::ClearAllSessions`; Enter or `y`.
    ClearAllSessions,
    /// The OSC 52 read prompt for the queries `osc52_gate` holds. Only
    /// `y` allows, and not in the first `CLIPBOARD_PROMPT_ARM` after
    /// `opened`: the prompt appears while the user may be typing, and a
    /// `y` or Enter meant for the shell must not hand over the clipboard.
    ClipboardRead { opened: Instant },
}

/// How long a fresh clipboard prompt ignores `y`. Keys typed ahead of
/// it are a few tens of ms apart; reading the prompt takes longer.
const CLIPBOARD_PROMPT_ARM: Duration = Duration::from_millis(400);

/// Active mouse-drag on a split divider. `pane_in_a` is the first leaf of
/// the parent split's `a` subtree — passing it to `PaneTree::resize` makes
/// positive `delta` widen `a` (i.e. drag right/down). `parent_axis_px` is
/// the pixel extent of the parent split along the resize axis; we convert
/// cursor displacement to a ratio by dividing by it. `accumulated` tracks
/// the total ratio delta already sent so we can emit incremental updates.
#[derive(Debug, Clone, Copy)]
struct DividerDrag {
    pane_in_a: PaneId,
    dir: SplitDir,
    start_cursor_px: f32,
    parent_axis_px: f32,
    accumulated: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FinderKind {
    Files,
    Ripgrep,
    /// Where the focused pane goes: every session and its tabs (`move
    /// pane to`). Choosing a session to go to is the sidebar's job.
    MovePane,
    /// Theme picker: presets + every Ghostty theme, previewed live.
    Themes,
    /// Font picker: every installed monospace family, previewed live.
    Fonts,
    /// The daemon's shell history, newest first; Enter types a command.
    History,
    /// Directories by frecency; Enter `cd`s the focused pane there.
    Dirs,
    /// Hosts to open a remote window on (`remote`): `keys` are the names,
    /// `items` the same plus one last row, "connect to <typed>", shown
    /// while what is typed names none of them.
    Remote,
}

/// One row of a sessions ▸ tabs tree (the sidebar, the move-pane
/// picker): a session, or one of its tabs.
#[derive(Debug, Clone, Copy)]
pub(crate) enum SessionRowKind {
    /// Index of the session.
    Session(usize),
    /// `(session_idx, tab_idx)`.
    Tab(usize, usize),
}

#[derive(Debug, Clone)]
enum RenameTarget {
    /// Rename a pane — we already know its PaneId from the layout.
    Pane(PaneId),
    /// Rename a tab of the *attached* session by 0-based index (the
    /// daemon's RenameWindow only addresses the current session).
    Tab(usize),
}

impl FinderKind {
    fn label(self) -> &'static str {
        match self {
            FinderKind::Files => "files",
            FinderKind::Ripgrep => "rg",
            FinderKind::MovePane => "move pane to",
            FinderKind::Themes => "theme",
            FinderKind::Fonts => "font",
            FinderKind::History => "history",
            FinderKind::Dirs => "dirs",
            FinderKind::Remote => "remote",
        }
    }
}

#[derive(Debug)]
struct FinderState {
    kind: FinderKind,
    cwd: std::path::PathBuf,
    input: String,
    cursor: usize,
    /// Shared so a cached file walk can be handed to a new picker without
    /// copying 50k strings.
    items: Arc<Vec<String>>,
    /// Parallel to `items` when in Ripgrep mode (used to recover line numbers).
    hits: Vec<SearchHit>,
    /// The MovePane kind: the session list its rows index.
    sessions: Vec<ply_protocol::SessionInfo>,
    /// Parallel to `items` for the MovePane kind: whether each row is a
    /// session or one of its tabs.
    rows: Vec<SessionRowKind>,
    /// Parallel to `items` for the MovePane, History and Dirs kinds: what
    /// a typed query is matched against — for MovePane the session or tab
    /// name, without the markers the display text carries.
    keys: Vec<String>,
    matches: Vec<RankedMatch>,
    selected: usize,
    /// Whether we're awaiting an asynchronous data fetch (e.g. ListSessions).
    pending: bool,
    /// Preview text for the highlighted item, keyed by its item index so
    /// it is only re-read when the highlight moves.
    preview: Option<(usize, String)>,
    /// The MovePane kind's pane: Enter moves it to the highlighted session
    /// or tab and leaves you where you are.
    move_pane: Option<PaneId>,
    /// Parallel to `items` for the History and Dirs kinds: the rows the
    /// daemon sent.
    history: Vec<ply_protocol::HistoryItem>,
}

const FINDER_VISIBLE_ROWS: usize = 10;
const RIPGREP_MAX_RESULTS: usize = 200;
/// Distinct commands the history picker asks for. The daemon keeps 50 000
/// runs; past the newest ten thousand different lines is past what a
/// fuzzy list is for.
const HISTORY_PICKER_ROWS: u32 = 10_000;
const DIRS_PICKER_ROWS: u32 = 1_000;

impl FinderState {
    fn new_files(cwd: std::path::PathBuf, items: Arc<Vec<String>>) -> Self {
        let matches = (0..items.len())
            .map(|index| RankedMatch { index, score: 0 })
            .collect();
        Self {
            kind: FinderKind::Files,
            cwd,
            input: String::new(),
            cursor: 0,
            items,
            hits: Vec::new(),
            sessions: Vec::new(),
            rows: Vec::new(),
            keys: Vec::new(),
            matches,
            selected: 0,
            pending: false,
            preview: None,
            move_pane: None,
            history: Vec::new(),
        }
    }

    fn new_ripgrep(cwd: std::path::PathBuf) -> Self {
        Self {
            kind: FinderKind::Ripgrep,
            cwd,
            input: String::new(),
            cursor: 0,
            items: Arc::new(Vec::new()),
            hits: Vec::new(),
            sessions: Vec::new(),
            rows: Vec::new(),
            keys: Vec::new(),
            matches: Vec::new(),
            selected: 0,
            pending: false,
            preview: None,
            move_pane: None,
            history: Vec::new(),
        }
    }

    /// A plain list of names: the theme and font pickers.
    fn new_list(kind: FinderKind, names: Vec<String>) -> Self {
        Self {
            kind,
            cwd: std::path::PathBuf::new(),
            input: String::new(),
            cursor: 0,
            items: Arc::new(names),
            hits: Vec::new(),
            sessions: Vec::new(),
            rows: Vec::new(),
            keys: Vec::new(),
            matches: Vec::new(),
            selected: 0,
            pending: false,
            preview: None,
            move_pane: None,
            history: Vec::new(),
        }
    }

    /// The `remote` host picker: `hosts` in the order given, then a slot
    /// for "connect to <typed>".
    fn new_remote(hosts: Vec<String>) -> Self {
        let mut items = hosts.clone();
        items.push(String::new());
        Self {
            keys: hosts,
            ..Self::new_list(FinderKind::Remote, items)
        }
    }

    /// The host the `remote` picker's highlighted row names: one of its
    /// hosts, or what is typed on the "connect to" row.
    fn remote_pick(&self) -> Option<String> {
        let idx = self.matches.get(self.selected)?.index;
        match self.keys.get(idx) {
            Some(h) => Some(h.clone()),
            None => Some(self.input.trim().to_string()).filter(|t| !t.is_empty()),
        }
    }

    /// The history or directory picker, waiting for the daemon's rows.
    fn new_history(kind: FinderKind) -> Self {
        Self {
            kind,
            pending: true,
            ..Self::new_list(kind, Vec::new())
        }
    }

    /// Fill the History / Dirs picker from the daemon's reply: what each
    /// row shows (`items`) and what a query matches (`keys`: the command,
    /// or the directory as shown).
    fn set_history(&mut self, rows: Vec<ply_protocol::HistoryItem>) {
        let mut items = Vec::with_capacity(rows.len());
        self.keys.clear();
        for r in &rows {
            match self.kind {
                FinderKind::History => {
                    items.push(history_row_text(r));
                    self.keys.push(r.cmd.clone());
                }
                _ => {
                    let dir = display_path(std::path::Path::new(&r.cwd));
                    self.keys.push(dir.clone());
                    items.push(dir);
                }
            }
        }
        self.items = Arc::new(items);
        self.history = rows;
        self.pending = false;
        self.preview = None;
    }

    /// "Where should this pane go?": every session and its tabs, once
    /// the daemon's session list arrives.
    fn new_move_pane(pane: PaneId) -> Self {
        Self {
            move_pane: Some(pane),
            pending: true,
            ..Self::new_list(FinderKind::MovePane, Vec::new())
        }
    }

    fn rerank(&mut self, finder: &mut Finder) {
        self.selected = 0;
        match self.kind {
            FinderKind::Files | FinderKind::Themes | FinderKind::Fonts => {
                self.matches = finder.rank(&self.items, &self.input);
            }
            // The daemon's order (newest first, best frecency first) is the
            // tie-break, so typing narrows the list without reshuffling it.
            FinderKind::History | FinderKind::Dirs => {
                self.matches = finder.rank_in_order(&self.keys, &self.input);
            }
            FinderKind::MovePane => {
                (self.matches, self.selected) =
                    session_matches(&self.rows, &self.keys, &self.input, finder);
            }
            // The order given (`[remote] hosts` first), narrowed; a typed
            // name that is none of them is offered last, as typed.
            FinderKind::Remote => {
                self.matches = finder.rank_in_order(&self.keys, &self.input);
                let typed = self.input.trim();
                let slot = self.keys.len();
                if !typed.is_empty() && !self.keys.iter().any(|k| k == typed) {
                    Arc::make_mut(&mut self.items)[slot] = format!("connect to {typed}");
                    self.matches.push(RankedMatch {
                        index: slot,
                        score: 0,
                    });
                }
            }
            FinderKind::Ripgrep => {
                // Synchronous part: re-rank existing hits against any fuzzy
                // refinement. The expensive ripgrep walk happens off-thread
                // — see `State::spawn_rg_search` and `UserEvent::RgScanned`.
                let mut parts = self.input.splitn(2, ' ');
                let _pattern = parts.next().unwrap_or("");
                let filter = parts.next().unwrap_or("").trim();
                if filter.is_empty() {
                    self.matches = (0..self.items.len())
                        .map(|i| RankedMatch { index: i, score: 0 })
                        .collect();
                } else {
                    self.matches = finder.rank(&self.items, filter);
                }
                if self.input.trim().is_empty() {
                    self.items = Arc::new(Vec::new());
                    self.hits.clear();
                    self.matches.clear();
                }
            }
        }
    }

    /// Make sure `preview` describes the highlighted item (files: the
    /// first lines; ripgrep: lines around the hit). Cheap and synchronous:
    /// at most 64 KiB of one file per highlight move.
    fn ensure_preview(&mut self) {
        let Some(idx) = self.matches.get(self.selected).map(|m| m.index) else {
            self.preview = None;
            return;
        };
        if self.preview.as_ref().map(|(i, _)| *i) == Some(idx) {
            return;
        }
        const MAX_BYTES: u64 = 64 * 1024;
        let read = |path: &std::path::Path| -> Option<String> {
            let f = std::fs::File::open(path).ok()?;
            let mut take = std::io::Read::take(f, MAX_BYTES);
            let mut buf = Vec::new();
            std::io::Read::read_to_end(&mut take, &mut buf).ok()?;
            if buf.contains(&0) {
                return Some("(binary file)".into());
            }
            Some(String::from_utf8_lossy(&buf).into_owned())
        };
        let clip = |l: &str| -> String { l.chars().take(160).collect() };
        let text = match self.kind {
            FinderKind::Files => {
                let path = self.cwd.join(&self.items[idx]);
                read(&path).map(|t| t.lines().take(24).map(clip).collect::<Vec<_>>().join("\n"))
            }
            FinderKind::Ripgrep => self.hits.get(idx).and_then(|hit| {
                let path = self.cwd.join(&hit.path);
                let text = read(&path)?;
                let line = hit.line.max(1) as usize;
                let start = line.saturating_sub(11).max(1);
                Some(
                    text.lines()
                        .enumerate()
                        .skip(start - 1)
                        .take(22)
                        .map(|(i, l)| {
                            let n = i + 1;
                            let mark = if n == line { "▶" } else { " " };
                            format!("{mark}{n:>5}  {}", clip(l))
                        })
                        .collect::<Vec<_>>()
                        .join("\n"),
                )
            }),
            FinderKind::History => self.history.get(idx).map(history_preview),
            // The whole window previews the theme / font; no side column.
            FinderKind::MovePane
            | FinderKind::Themes
            | FinderKind::Fonts
            | FinderKind::Dirs
            | FinderKind::Remote => None,
        };
        self.preview = text.map(|t| (idx, t));
    }

    fn move_up(&mut self) {
        if self.selected > 0 {
            self.selected -= 1;
        }
    }

    fn move_down(&mut self) {
        if self.selected + 1 < self.matches.len() {
            self.selected += 1;
        }
    }

    /// The move-pane picker's rows: every session and each of its tabs,
    /// by name and nothing else. `self.items[i]` is the display text for
    /// `self.rows[i]` and `self.keys[i]` what a query matches.
    fn rebuild_session_rows(&mut self) {
        self.rows.clear();
        self.keys.clear();
        let mut items: Vec<String> = Vec::new();
        for (si, s) in self.sessions.iter().enumerate() {
            self.rows.push(SessionRowKind::Session(si));
            items.push(s.name.clone());
            self.keys.push(s.name.clone());
            for (wi, w) in s.windows.iter().enumerate() {
                self.rows.push(SessionRowKind::Tab(si, wi));
                let tab = tab_label(wi, &w.name);
                items.push(format!("    ▸ {tab}"));
                self.keys.push(tab);
            }
        }
        self.items = Arc::new(items);
    }

    /// Build the (visible slice, position within slice) pair shown in the overlay.
    fn visible_window(&self) -> (Vec<&str>, usize) {
        if self.matches.is_empty() {
            return (Vec::new(), 0);
        }
        // Center the selected row in a FINDER_VISIBLE_ROWS-tall window where
        // possible.
        let half = FINDER_VISIBLE_ROWS / 2;
        let start = self.selected.saturating_sub(half);
        let end = (start + FINDER_VISIBLE_ROWS).min(self.matches.len());
        let start = end.saturating_sub(FINDER_VISIBLE_ROWS);
        let visible: Vec<&str> = self.matches[start..end]
            .iter()
            .map(|m| self.items[m.index].as_str())
            .collect();
        let pos = self.selected - start;
        (visible, pos)
    }
}

pub struct App {
    state: Option<State>,
    commands: UnboundedSender<ClientMsg>,
    config: Arc<ply_config::Config>,
    /// Event proxy for waking the main thread from background workers
    /// (currently: the file-walker scanning ⌘P file lists).
    proxy: winit::event_loop::EventLoopProxy<UserEvent>,
    /// This process re-executed itself to follow the daemon: on the first
    /// attach, focus the pane the old image had focused (if it said).
    follow_restore: Option<Option<PaneId>>,
    /// A remote window: the host it shows, as the window names it.
    remote: Option<String>,
    /// A remote window's way to have its client try again now.
    remote_poke: Option<Arc<tokio::sync::Notify>>,
}

struct State {
    window: Arc<Window>,
    /// A remote window (`ply attach --host`): the host it shows. It never
    /// touches this machine's plyd, session records or, for a pane, disk.
    remote: Option<String>,
    /// A remote window that lost its link and is getting it back: the
    /// notice saying so goes when it is attached again.
    remote_down: bool,
    /// Tells a remote window's client to try again now.
    remote_poke: Option<Arc<tokio::sync::Notify>>,
    renderer: Renderer,
    panes: HashMap<PaneId, Term>,
    tree: Option<PaneTree>,
    focused_pane: Option<PaneId>,
    layout_cols: u16,
    layout_rows: u16,

    mods: ModifiersState,
    cursor_px: PhysicalPosition<f64>,
    pixel_scroll_accum: f32,

    left_pressed: bool,
    /// A button press that was forwarded to an application with mouse
    /// reporting on: `(pane, button)`. While set, motion is reported as a
    /// drag to that pane and the release goes there too, even if the
    /// cursor has left the pane. Cleared on release.
    mouse_report: Option<(PaneId, MouseButton)>,
    /// Last cell we reported motion for, so we send one event per cell
    /// crossed rather than one per pixel.
    mouse_last_cell: Option<(PaneId, u16, u16)>,
    selection: Option<Selection>,
    clipboard: Option<Clipboard>,
    /// Master toggle for mouse-driven UI (drag-select + copy, double/
    /// triple-click word/line, click-to-focus, drag-resize). Mirrors
    /// `cfg.mouse.enabled` so handlers can short-circuit without
    /// touching Config every event. Scroll wheel + SGR mouse forwarding
    /// stay always-on regardless.
    mouse_enabled: bool,
    /// Last-click tracking for double/triple-click detection. Tuple is
    /// (instant, pane, col, row, count) — count saturates at 3.
    last_click: Option<(Instant, PaneId, u16, u16, u8)>,
    /// Active divider drag. Set when left-mouse-down lands on a split
    /// divider; consumed by CursorMoved (which sends incremental
    /// `ResizeSplit`) and cleared on Released.
    resize_drag: Option<DividerDrag>,
    /// Path the watcher is observing. Stashed so the reload handler
    /// reads from the same place the watcher fires on, even if
    /// `default_path()` were to change between calls.
    config_path: PathBuf,
    /// Background opacity at startup. Remembered so the reload handler
    /// can warn when the user crosses the transparent ↔ opaque
    /// threshold (winit can't toggle that flag post-creation).
    startup_bg_opacity: f32,
    /// Keep the debouncer alive for the lifetime of State; dropping it
    /// stops the watcher. Field is read-via-Drop only.
    #[allow(dead_code)]
    config_watcher: Option<Debouncer<notify_debouncer_mini::notify::RecommendedWatcher>>,

    focused: bool,
    blink_anchor: Instant,
    last_blink_on: bool,
    blink_half_period_ms: u128,
    bell_flash_until: Option<Instant>,
    bell_visual: bool,
    bell_audible: bool,
    /// Every pane mark plyd holds (`ServerMsg::Marks`), for the tabs, the
    /// sidebar and the badge; shown only while `notify.enabled`.
    marks: crate::marks::Marks,
    /// `[notify]`, as the config file has it now.
    notify: ply_config::Notify,
    /// Puts `ServerMsg::Notice` on the desktop.
    notifier: crate::notify::Notifier,
    /// The notices this window draws itself, top right, and the ones it
    /// was given, for `last notice`.
    toasts: crate::toast::Toasts,
    /// The left button went down on a toast: its release is the toast's
    /// too, not a selection's or a program's.
    toast_press: bool,
    /// Applied to every new parser; see `new_replica`.
    default_cursor: ply_term::CursorStyle,

    mode: Mode,
    finder_matcher: Finder,
    /// AI sidecar pane → the pane it was opened from; the origin's
    /// terminal context is written for the sidecar to read.
    ai_origin: HashMap<PaneId, PaneId>,
    /// Origin recorded at ⌘i time, attributed to the newcomer pane.
    pending_ai_origin: Option<PaneId>,
    /// Last time a context file was written per origin pane.
    ctx_written_at: HashMap<PaneId, Instant>,
    /// Windows (tabs) of the attached session, from the last layout.
    windows: Vec<ply_protocol::WindowSnapshot>,
    active_window: usize,
    /// The last `ServerMsg::Error`, shown on the title strip until the
    /// instant given — a few seconds. A refused move ("tab 2 would close
    /// and lose its floating panes") is useless in a log file the user
    /// isn't reading. `None` stays up: the connection to the daemon is
    /// gone for good and nothing else on screen says so.
    notice: Option<(String, Option<Instant>)>,
    /// Active window's zoomed pane and sync flag.
    zoomed: Option<PaneId>,
    sync_on: bool,
    /// The active tab keeps itself in dwm master shape (MASTER chip).
    master_on: bool,
    /// Its master column's pane count (dwm's nmaster), shown on the chip
    /// when it isn't one.
    masters: u16,
    /// Active window's floating panes (window-cell rects) and layer state.
    floats: Vec<(PaneId, ply_mux::Rect)>,
    floating_visible: bool,
    /// Chord → action table (preset + config overrides).
    keymap: Keymap,
    /// `[keys] preset` name, reported to the AI sidecar.
    keymap_preset: String,
    /// The theme currently applied (config, `theme <name>`, or picker).
    current_theme: ply_config::Theme,
    /// Theme to restore if the picker is cancelled.
    theme_before_picker: Option<ply_config::Theme>,
    /// Name last previewed by the picker, so moving within the same
    /// highlight doesn't re-read the theme file.
    theme_previewed: Option<String>,
    /// The font on screen: family (empty = platform monospace), size in
    /// points and line height in logical px. Changed by `font …`, the
    /// picker, ⌘= / ⌘- and config reloads.
    font_family: String,
    font_size: f32,
    font_line_height: f32,
    /// ⌘= / ⌘- in points on top of the config file's size, for this run
    /// only; a reload keeps it, `font reset` and `font size <n>` clear it.
    font_zoom: f32,
    /// Family to restore if the font picker is cancelled.
    font_before_picker: Option<String>,
    font_previewed: Option<String>,
    /// Active zellij-style key mode; `None` = normal.
    key_mode: Option<String>,
    quit_requested: bool,
    /// Quitting for `restart now`: the window comes straight back, so it
    /// keeps its line in `open_windows`.
    restarting: bool,
    /// Quitting because plyd ended the session (its last shell exited):
    /// the line stays too (`open_windows::forget_on_exit`).
    session_ended: bool,
    /// Whether plyd's saved sessions are open or locked, from its own
    /// word (`locked`): the band that says so, and when to ask again.
    store: crate::locked::StoreWatch,
    /// `restart now` is waiting on the new plyd's key check; nothing has
    /// been stopped yet.
    restart_checking: bool,
    /// Last ⌘e file walk: (cwd, when, items). See the ⌘e chord.
    walk_cache: Option<(std::path::PathBuf, Instant, Arc<Vec<String>>)>,
    /// Ripgrep runs are debounced (typing `foobar` used to launch six full
    /// recursive greps) and cancelled when a newer query supersedes them.
    rg_due: Option<Instant>,
    rg_gen: Arc<std::sync::atomic::AtomicU64>,
    osc_sniffer: crate::osc52::Sniffer,
    /// `[clipboard] osc52_read`: whether a pane's clipboard query gets
    /// the clipboard, and the queries held while the prompt is up.
    osc52_gate: crate::osc52::ReadGate,
    decorations_on: bool,
    /// `[window] titlebar`: how the title bar is dressed when it is on.
    titlebar: ply_config::Titlebar,
    last_input_at: Option<Instant>,
    /// The key hint's clock; its content comes from the keymap and the
    /// current mode each frame (`crate::hint`).
    which_key: WhichKey,
    /// The hint's page, for the level it was turned on (`Tab`, ⌘.);
    /// any other level starts on its first page.
    hint_page: (Option<WkLevel>, usize),
    /// `[keys] option_space = "escape"`: Option+Space sends `ESC SP`
    /// instead of a plain space (`KeyEncoding::alt_space_escape`).
    option_space_escape: bool,
    /// `probe keys`: the next keys are described in the notice band
    /// instead of being sent (`crate::key_probe`).
    key_probe: Option<crate::key_probe::KeyProbe>,
    /// ⌘ is down and nothing has been pressed with it yet — the top
    /// level of the sheet is pending. Cleared by the first key, so the
    /// release of ⌘ after `⌘p` does not close the panes level.
    super_solo: bool,
    /// With the tab bar hidden: the popup that names the session and
    /// its tabs for a moment after you move between them.
    tab_flash: TabFlash,
    /// With `tab_bar = "sidebar"`: the ⌘t / ⌘s group's sessions ▸ tabs
    /// list, open exactly while one of those groups is (`sync_sidebar`).
    /// It is also the session picker: the `sessions` action (⌘o) opens it
    /// on the sessions group, searching, whatever `tab_bar` says.
    sidebar: Option<Sidebar>,
    /// The `sessions` action opened the sidebar: it shows even with
    /// another `tab_bar`, until its group closes.
    sidebar_pinned: bool,
    /// Start the sidebar's search when `sync_sidebar` next has one up.
    sidebar_search: bool,
    /// ⌘o's remote rows: what each `[remote] hosts` entry said to this
    /// opening. Held only while that sidebar is up; dropped with it.
    remote_listing: Option<crate::sidebar::RemoteListing>,
    /// Numbers ⌘o's openings, so a late answer to a closed one is
    /// dropped.
    remote_openings: u64,
    /// A tab action asked the sidebar a question, opened its edit field
    /// or closed a tab: the rest of the key's binding (its "normal") waits.
    sidebar_hold: bool,
    /// When the open sidebar last asked for the session list: it polls,
    /// so a tab's program and busy state are live while it is up.
    sidebar_polled: Option<Instant>,
    /// `[window] fullscreen`: what the fullscreen action does on macOS.
    fullscreen: ply_config::Fullscreen,
    /// The window's geometry from just before the fullscreen action (or a
    /// carried fullscreen) put it in; carried across a re-exec so the
    /// window that follows can go back to it.
    fullscreen_before: Option<crate::follow::Geometry>,
    /// X11, a fullscreen restored after a re-exec: where to put the window
    /// when it next leaves. winit, which never saw it go in, would put it
    /// at the screen's corner (its `restore_position` is taken while the
    /// window is already fullscreen). A tiling window manager ignores it.
    leave_to: Option<crate::follow::Geometry>,
    /// A carried fullscreen to enter once the window is shown (macOS,
    /// Wayland, or X11 when the state couldn't be set before mapping).
    pending_fullscreen: Option<FullscreenStep>,
    /// X11, a carried fullscreen set before mapping: the request to send
    /// once shown, for a window manager that doesn't read it at map.
    ask_fullscreen_when_shown: Option<crate::wm_state::MappedFullscreen>,
    /// The last key press, so a layout change can tell whether you
    /// caused it (and gets the popup) or something else did.
    last_key_at: Option<Instant>,
    /// Resolved theme fg/bg/cursor; replayed into every newly-spawned Term so
    /// it can answer OSC 10/11/12 color queries from `bat`/`less`/`nvim`.
    fg_rgb: [u8; 3],
    bg_rgb: [u8; 3],
    cursor_rgb: [u8; 3],
    /// Name of the session this window is currently attached to. Set from
    /// `ServerMsg::Attached`. Drives `:rename` (and any future palette
    /// commands that operate on the current session).
    current_session: Option<String>,
    /// All sessions the daemon knows about. Kept current via
    /// `ServerMsg::Sessions` (re-requested on startup + after each
    /// lifecycle event). Drives the top-strip session tab bar.
    sessions: Vec<ply_protocol::SessionInfo>,
    /// User-set pane labels (from `ClientMsg::RenamePane` round-trips).
    pane_names: HashMap<PaneId, String>,
    /// Vim-mode diff staging. Press `d` in copy mode with a selection to
    /// stage the selection text as a file path. After two are staged,
    /// ply injects `delta --side-by-side $f1 $f2` into the focused pane
    /// and clears the stage. Holds at most 2 entries.
    pending_diff_files: Vec<String>,
    /// Decoded Kitty graphics protocol images, keyed by `(pane, id)`.
    /// Populated when a rayon worker finishes base64 + PNG decode and
    /// fires `UserEvent::ImageDecoded`. The renderer reads this map per
    /// frame to upload textures + draw the quads. Entries with
    /// `hidden = true` are kept around (for `a=p` replay) but skipped
    /// by the renderer.
    decoded_images: HashMap<(PaneId, u32), DecodedImage>,
    /// Pane ids that are running `ply-ai` instead of `$SHELL`. Used
    /// to make `⌘i` a toggle: if any AI pane already exists in the
    /// window, the chord closes it; otherwise it opens a new one.
    /// Populated lazily from `pending_ai_splits` as Layout updates
    /// surface newly-spawned pane ids.
    ai_panes: std::collections::HashSet<PaneId>,
    /// FIFO queue of AI splits we've sent but not yet matched to a
    /// concrete `PaneId`. Each entry is consumed when a Layout arrives
    /// containing a new pane id we haven't seen — that pane is the
    /// one our most-recent AI split produced.
    pending_ai_splits: usize,
    /// Monotonic counter stamped into each `DecodedImage.insertion_seq`
    /// so the LRU pass can evict the oldest entries when total RGBA
    /// exceeds `IMAGE_BYTE_BUDGET`.
    image_seq: u64,
    /// Running sum of `rgba.len()` across `decoded_images`. Maintained
    /// by `insert_decoded_image` and the eviction paths so we don't
    /// recompute it every frame.
    image_bytes_total: usize,
    commands: UnboundedSender<ClientMsg>,
    /// Used by background workers (file walker) to wake the main thread.
    proxy: winit::event_loop::EventLoopProxy<UserEvent>,
    /// Window is created hidden so the macOS maximize animation isn't
    /// visible (the focus border would otherwise grow with the window).
    /// We flip this on after the first frame at a stable inner_size so the
    /// window appears already-painted.
    window_shown: bool,
    /// Previous frame's inner_size + a small "stable" counter. When the
    /// size matches the previous frame for `stable_size_target` frames in
    /// a row, the maximize animation is done and we can show the window.
    last_inner_size: Option<winit::dpi::PhysicalSize<u32>>,
    stable_size_frames: u8,
    /// When the window was created. Used as a fallback "show no later than"
    /// deadline — without an `Attach` driving redraws, the stable-size
    /// counter may never reach its threshold and the window would stay
    /// invisible forever. After this deadline we force-show.
    window_created_at: Instant,
    /// When `heal_surface_size` last compared the window with the
    /// surface; it runs again every `SURFACE_CHECK`.
    surface_checked: Instant,
    /// When `sweep` last let go of what a day went without using; it
    /// runs again every `age::SWEEP_EVERY`.
    swept: Instant,
    /// The pane plyd was last told the peek shows (`ClientMsg::Peek`),
    /// so it hears each change once (`sync_peek`).
    peek_told: Option<PaneId>,
    /// Lines the peek sent that plyd hasn't answered yet: their `Ack` or
    /// `Error` is the peek's, not the sidebar's.
    peek_waiting: usize,
    /// When this window first saw each pane's current mark, and when
    /// each pane last printed: the peek's picker order. One instant per
    /// live pane of the session; a pane's go with it.
    mark_at: HashMap<PaneId, Instant>,
    pane_active: HashMap<PaneId, Instant>,
}

/// How often an idle window checks that its surface still matches its
/// size. On X11 a window was seen drawing at its old half-monitor width
/// for minutes after dwm had resized it back to the full monitor, until
/// the next resize; this bounds that to a few seconds whatever the cause.
/// The check is one geometry query, not a frame.
const SURFACE_CHECK: Duration = Duration::from_secs(5);

/// Whether a key event is the user typing into this window. winit's X11
/// backend makes up a press (`is_synthetic`) for every key that is down
/// whenever the window gains focus, which happens each time a password
/// prompt (gcr-prompter) takes and releases its keyboard grab: the Return
/// that closed the prompt arrived in the shell as an empty command, and a
/// key held through a grab that kept breaking was typed once per regrab.
/// The keys were pressed for some other window; they are not ours.
fn is_typed_press(state: ElementState, is_synthetic: bool) -> bool {
    state == ElementState::Pressed && !is_synthetic
}

/// Whether plyd's `SessionDeleted` ends this window: it names the session
/// the window is on. plyd sends that unasked when the session's last shell
/// exited (`exit` in its only pane) and it dropped the session; the window
/// stayed open on the dead pane, empty and deaf, before. Any other name is
/// a sidebar delete answered, which never names the window's own session
/// (`sidebar::refusal`), and a window still choosing has none to lose.
fn session_end_closes_window(current: Option<&str>, deleted: &str) -> bool {
    current == Some(deleted)
}

/// Whether the surface was configured for a size other than the
/// window's. `Renderer::resize` stores at least 1×1, so compare the same.
fn surface_out_of_step(configured: (u32, u32), window: winit::dpi::PhysicalSize<u32>) -> bool {
    configured != (window.width.max(1), window.height.max(1))
}

/// Whether `heal_surface_size` reconfigures. Forced (`ply window heal`) it
/// does even at the size it already has: the sizes are what the window
/// believes, and a window that looks wedged may be wrong about them, or
/// hold a swapchain that fits on paper and doesn't present.
fn surface_heal_due(
    force: bool,
    configured: (u32, u32),
    window: winit::dpi::PhysicalSize<u32>,
) -> bool {
    force || surface_out_of_step(configured, window)
}

impl App {
    pub fn new(
        commands: UnboundedSender<ClientMsg>,
        config: Arc<ply_config::Config>,
        proxy: winit::event_loop::EventLoopProxy<UserEvent>,
        remote: Option<(String, Arc<tokio::sync::Notify>)>,
    ) -> Self {
        let inherited = crate::follow::inherited();
        let (remote, remote_poke) = remote.unzip();
        Self {
            state: None,
            commands,
            config,
            proxy,
            follow_restore: inherited.is_follow().then(|| inherited.pane.map(PaneId)),
            remote,
            remote_poke,
        }
    }

    /// Re-execute on the build the daemon switched to, with this window's
    /// session, geometry and focus; or say why not. Returns only if the
    /// window stays.
    fn follow_daemon(&mut self, version: &str, lost: Option<String>) {
        let Some(state) = self.state.as_mut() else {
            return;
        };
        // Another machine's daemon: no build of it here to follow onto.
        // The client never says this for a remote window; be sure.
        if state.remote.is_some() {
            tracing::warn!(%version, "remote window: not following a daemon build");
            return;
        }
        let why_not = match crate::follow::plan(version) {
            crate::follow::Plan::Stay => None,
            crate::follow::Plan::Behind(why) => Some(why),
            crate::follow::Plan::Go { path, key } => {
                let w = &state.window;
                let size = w.inner_size();
                let geometry = crate::follow::Geometry {
                    width: size.width,
                    height: size.height,
                    maximized: w.is_maximized(),
                    position: w.outer_position().ok().map(|p| (p.x, p.y)),
                };
                // Fullscreen as it really is (X11: the window manager's
                // word), with where it was before, if this process saw.
                let fullscreen = state
                    .fullscreen_now()
                    .map(|kind| crate::follow::Fullscreen {
                        kind,
                        before: state.fullscreen_before,
                    });
                tracing::info!(%version, ?path, ?fullscreen, "following plyd onto its new build");
                let w = &state.window;
                let err = crate::follow::exec(
                    &path,
                    &key,
                    state.current_session.as_deref(),
                    Some(geometry),
                    state.focused_pane.map(|p| p.0),
                    w.has_focus(),
                    fullscreen,
                );
                tracing::error!(error = %err, ?path, "re-executing the window failed");
                Some(format!(
                    "couldn't switch this window to ply {version} ({err})"
                ))
            }
        };
        match (lost, why_not) {
            (Some(lost), why) => {
                tracing::error!(%lost, "daemon disconnected");
                let why = why.map(|w| format!("; {w}")).unwrap_or_default();
                state.notice = Some((
                    format!("lost plyd ({lost}){why} — quit and reopen plyterm"),
                    None,
                ));
            }
            (None, Some(why)) => {
                tracing::warn!(%why, "window stays on its build");
                state.notice = Some((format!("{why} — reopen plyterm to match"), None));
            }
            (None, None) => return,
        }
        state.window.request_redraw();
    }
}

fn blink_state(anchor: Instant, half_period_ms: u128) -> bool {
    (anchor.elapsed().as_millis() / half_period_ms).is_multiple_of(2)
}

fn bytes_to_hex(b: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(b.len() * 3);
    for byte in b {
        write!(&mut out, "{:02x} ", byte).ok();
    }
    out
}

fn bytes_printable(b: &[u8]) -> String {
    let mut out = String::with_capacity(b.len() * 2);
    for &byte in b {
        match byte {
            0x1b => out.push('⎋'),
            0x0a => out.push_str("\\n"),
            0x0d => out.push_str("\\r"),
            0x07 => out.push_str("\\a"),
            0x08 => out.push_str("\\b"),
            0x09 => out.push_str("\\t"),
            c if c.is_ascii_graphic() || c == b' ' => out.push(c as char),
            c => {
                use std::fmt::Write;
                write!(&mut out, "<{:02x}>", c).ok();
            }
        }
    }
    out
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.state.is_some() {
            return;
        }

        let font_size = self.config.font.size;
        let line_height = self.config.font.line_height;
        let want_transparent = self.config.theme.bg_opacity < 1.0;
        // Start hidden so the macOS maximize animation isn't visible. The
        // Attach + Layout events drive redraws and `draw_frame` flips the
        // window to visible after inner_size has been stable for a few
        // frames.
        let mut attrs = Window::default_attributes()
            .with_title(crate::remote::window_title(self.remote.as_deref()))
            .with_transparent(want_transparent)
            .with_decorations(self.config.window.decorations)
            .with_maximized(self.config.window.maximized)
            .with_visible(false);
        // Following the daemon: the window the old image had, where it
        // was, keyboard focus included or not.
        let inherited = crate::follow::inherited();
        // A fullscreen window comes back fullscreen; how depends on where.
        let restore = restore_plan(
            inherited.fullscreen.map(|f| f.kind),
            crate::wm_state::platform(event_loop),
            inherited.active == Some(true),
        );
        let fullscreen_before = inherited.fullscreen.and_then(|f| f.before);
        let follow_geometry = creation_geometry(inherited.geometry, restore, fullscreen_before);
        if let Some(active) = inherited.active {
            attrs = attrs.with_active(active);
        }
        // Bake the ply icon into the binary so the window has its own
        // identity in the OS title bar / taskbar / Cmd-Tab switcher.
        // On macOS this doesn't change the dock icon (that needs a
        // `.app` bundle or an NSApplication call) but it does mean
        // the small icon in the window title chrome is ply's flame.
        // On Linux WMs this is the taskbar icon directly.
        if let Some(icon) = load_window_icon() {
            attrs = attrs.with_window_icon(Some(icon));
        }
        // Only pin an initial size when we're NOT maximizing — on macOS the
        // combination of `with_maximized(true)` + `with_inner_size(small)`
        // can leave the window logically large but the inner_size stuck at
        // the small value, which then propagates as the PTY size and pins
        // neovim/emacs into a narrow corner band of the screen.
        if let Some(g) = follow_geometry {
            attrs = attrs.with_maximized(g.maximized);
            if !g.maximized {
                attrs = attrs.with_inner_size(winit::dpi::PhysicalSize::new(g.width, g.height));
            }
            if let Some((x, y)) = g.position {
                attrs = attrs.with_position(winit::dpi::PhysicalPosition::new(x, y));
            }
        } else if !self.config.window.maximized {
            attrs = attrs.with_inner_size(winit::dpi::LogicalSize::new(
                self.config.window.cols as f32 * (font_size * 0.6),
                self.config.window.rows as f32 * line_height,
            ));
        }
        let window = match event_loop.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(e) => {
                tracing::error!(error = %e, "failed to create window");
                event_loop.exit();
                return;
            }
        };
        let mut pending_fullscreen = None;
        let mut ask_fullscreen_when_shown = None;
        let mut leave_to = None;
        let restored = match restore {
            Restore::Nothing => false,
            Restore::MapFullscreen => {
                let maximized = fullscreen_before.is_some_and(|g| g.maximized);
                if let Some(m) = crate::wm_state::x11_map_fullscreen(&window, maximized) {
                    tracing::info!("fullscreen carried: the window maps fullscreen");
                    ask_fullscreen_when_shown = Some(m);
                } else {
                    // Not set before mapping (no answer from the X server in
                    // time): winit's call once shown, as the key makes it.
                    tracing::info!("fullscreen carried: entered once the window is shown");
                    pending_fullscreen = Some(FullscreenStep::EnterNative);
                }
                leave_to = fullscreen_before.filter(|g| !g.maximized);
                true
            }
            Restore::AfterShown(step) => {
                tracing::info!(
                    ?step,
                    "fullscreen carried: entered once the window is shown"
                );
                pending_fullscreen = Some(step);
                true
            }
        };
        if want_transparent && self.config.window.blur > 0 {
            crate::macos::set_background_blur(&window, self.config.window.blur);
        }
        let lights_in_strip = self.config.window.decorations
            && self.config.window.titlebar == ply_config::Titlebar::Transparent;
        if lights_in_strip {
            crate::macos::set_transparent_titlebar(&window, true);
        }

        let theme: crate::palette::ThemeColors = (&self.config.theme).into();
        let mut renderer = match pollster::block_on(Renderer::new(
            window.clone(),
            font_size,
            line_height,
            self.config.font.family.as_deref().unwrap_or(""),
            theme,
        )) {
            Ok(r) => r,
            Err(e) => {
                tracing::error!(error = ?e, "failed to init renderer");
                event_loop.exit();
                return;
            }
        };
        renderer.set_padding(self.config.window.padding, self.config.window.padding_y);
        renderer.set_tab_bar(self.config.window.tab_bar);
        if lights_in_strip && let Some((left, top)) = crate::macos::titlebar_inset(&window) {
            renderer.set_chrome_inset(left, top);
        }
        crate::render::set_ligatures(self.config.font.ligatures);

        let clipboard = Clipboard::new()
            .map_err(|e| tracing::warn!(error = %e, "clipboard unavailable"))
            .ok();

        // File-watch the config path so saves can be applied live. The
        // debouncer collapses editor write-then-rename into one event so
        // we don't double-apply on each save. Watching the parent dir
        // (non-recursive) is robust to atomic-rename saves where the file
        // briefly doesn't exist; the closure filters to just our path.
        let cfg_path = ply_config::default_path();
        let watcher = {
            let proxy = self.proxy.clone();
            let target = cfg_path.clone();
            let res = new_debouncer(
                Duration::from_millis(300),
                move |res: DebounceEventResult| {
                    if let Ok(events) = res
                        && events.iter().any(|e| e.path == target)
                    {
                        let _ = proxy.send_event(UserEvent::ConfigReload);
                    }
                },
            );
            match res {
                Ok(mut d) => {
                    let watch_dir = cfg_path
                        .parent()
                        .map(|p| p.to_path_buf())
                        .unwrap_or_else(|| PathBuf::from("."));
                    if let Err(e) = d.watcher().watch(&watch_dir, RecursiveMode::NonRecursive) {
                        tracing::warn!(error = %e, ?watch_dir, "config watch failed");
                        None
                    } else {
                        tracing::info!(?watch_dir, "config hot-reload watcher active");
                        Some(d)
                    }
                }
                Err(e) => {
                    tracing::warn!(error = %e, "couldn't start config debouncer");
                    None
                }
            }
        };

        self.state = Some(State {
            window,
            remote: self.remote.clone(),
            remote_down: false,
            remote_poke: self.remote_poke.clone(),
            renderer,
            panes: HashMap::new(),
            tree: None,
            focused_pane: None,
            layout_cols: INITIAL_COLS,
            layout_rows: INITIAL_ROWS,
            mods: ModifiersState::empty(),
            cursor_px: PhysicalPosition::new(0.0, 0.0),
            pixel_scroll_accum: 0.0,
            left_pressed: false,
            mouse_report: None,
            mouse_last_cell: None,
            selection: None,
            clipboard,
            mouse_enabled: self.config.mouse.enabled,
            last_click: None,
            resize_drag: None,
            config_path: cfg_path,
            startup_bg_opacity: self.config.theme.bg_opacity,
            config_watcher: watcher,
            focused: true,
            blink_anchor: Instant::now(),
            last_blink_on: true,
            blink_half_period_ms: self.config.cursor.blink_ms as u128,
            bell_flash_until: None,
            bell_visual: self.config.bell.visual,
            bell_audible: self.config.bell.audible,
            marks: crate::marks::Marks::new(),
            notify: self.config.notify.clone(),
            notifier: {
                let notifier = crate::notify::Notifier::system();
                // In Plyterm.app, notices are Plyterm's own banners; what
                // the center says back comes in as `UserEvent::Notice`.
                #[cfg(target_os = "macos")]
                let notifier = {
                    let proxy = self.proxy.clone();
                    notifier.with_plyterm_banners(Arc::new(move |ev| {
                        let _ = proxy.send_event(UserEvent::Notice(ev));
                    }))
                };
                notifier
            },
            toasts: crate::toast::Toasts::new(),
            toast_press: false,
            default_cursor: cursor_style_from_config(&self.config.cursor),
            mode: Mode::Terminal,
            finder_matcher: Finder::new(),
            ai_origin: HashMap::new(),
            pending_ai_origin: None,
            ctx_written_at: HashMap::new(),
            windows: Vec::new(),
            active_window: 0,
            notice: None,
            zoomed: None,
            sync_on: false,
            master_on: false,
            masters: 1,
            floats: Vec::new(),
            floating_visible: false,
            keymap: Keymap::from_config(&self.config.keys),
            keymap_preset: self.config.keys.preset.clone(),
            current_theme: self.config.theme.clone(),
            theme_before_picker: None,
            theme_previewed: None,
            font_family: self.config.font.family.clone().unwrap_or_default(),
            font_size: self.config.font.size,
            font_line_height: self.config.font.line_height,
            font_zoom: 0.0,
            font_before_picker: None,
            font_previewed: None,
            key_mode: None,
            quit_requested: false,
            restarting: false,
            session_ended: false,
            store: crate::locked::StoreWatch::default(),
            restart_checking: false,
            walk_cache: None,
            rg_due: None,
            rg_gen: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            osc_sniffer: crate::osc52::Sniffer::new(),
            osc52_gate: crate::osc52::ReadGate::new(self.config.clipboard.osc52_read),
            decorations_on: self.config.window.decorations,
            titlebar: self.config.window.titlebar,
            last_input_at: None,
            which_key: WhichKey::new(Duration::from_millis(self.config.keys.which_key_delay_ms)),
            hint_page: (None, 0),
            option_space_escape: self.config.keys.option_space_escape,
            key_probe: None,
            super_solo: false,
            tab_flash: TabFlash::new(crate::tabflash::FLASH_TTL),
            sidebar: None,
            sidebar_pinned: false,
            sidebar_search: false,
            remote_listing: None,
            remote_openings: 0,
            sidebar_hold: false,
            sidebar_polled: None,
            fullscreen: self.config.window.fullscreen,
            fullscreen_before: fullscreen_before.filter(|_| restored),
            leave_to,
            pending_fullscreen,
            ask_fullscreen_when_shown,
            last_key_at: None,
            fg_rgb: self.config.theme.fg,
            bg_rgb: self.config.theme.bg,
            cursor_rgb: self.config.theme.cursor,
            current_session: None,
            sessions: Vec::new(),
            pane_names: HashMap::new(),
            pending_diff_files: Vec::new(),
            decoded_images: HashMap::new(),
            image_seq: 0,
            image_bytes_total: 0,
            ai_panes: std::collections::HashSet::new(),
            pending_ai_splits: 0,
            commands: self.commands.clone(),
            proxy: self.proxy.clone(),
            window_shown: false,
            last_inner_size: None,
            stable_size_frames: 0,
            window_created_at: Instant::now(),
            surface_checked: Instant::now(),
            swept: Instant::now(),
            peek_told: None,
            peek_waiting: 0,
            mark_at: HashMap::new(),
            pane_active: HashMap::new(),
        });

        // Send the actual grid dimensions to the daemon as soon as the
        // renderer knows them. On macOS, `with_maximized(true)` doesn't
        // always trigger a `WindowEvent::Resized`, which would leave the
        // PTY stuck at `INITIAL_COLS × INITIAL_ROWS`. Without this, neovim
        // and emacs launched inside the maximized window paint themselves
        // into a tiny corner band.
        //
        // We also forcibly re-query window.inner_size() here and push it
        // into the renderer — on macOS, `with_maximized(true)` can leave
        // the renderer's surface config holding the pre-maximization size
        // even after the OS has actually resized the NSWindow. Without
        // this resync, `grid_size_with_hint` returns the small startup
        // dims and the proactive ResizeWindow just re-tells the daemon
        // the wrong size.
        if let Some(state) = self.state.as_mut() {
            let actual = state.window.inner_size();
            state.renderer.resize(actual);
            let (cols, rows) = state.renderer.grid_size();
            let _ = self.commands.send(ClientMsg::ResizeWindow { cols, rows });
        }
        // Populate the top-strip session tab bar. The reply comes back
        // as `ServerMsg::Sessions(list)`; we cache it on State and
        // re-request after any session lifecycle event (Attach /
        // Renamed / Cleared) so the tabs stay in sync without the
        // daemon needing a push channel.
        let _ = self.commands.send(ClientMsg::ListSessions);
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        if let UserEvent::DaemonBuild { version, lost } = event {
            self.follow_daemon(&version, lost);
            return;
        }
        let Some(state) = self.state.as_mut() else {
            return;
        };
        match event {
            UserEvent::Server(ServerMsg::Attached { session, layout }) => {
                // Persist so the next launch attaches here by default
                // instead of always falling back to "default". Not a
                // remote window's: those name another machine's sessions,
                // and a local `ply` would make one of the same name here.
                if state.remote.is_none() {
                    save_last_session(&session);
                }
                // And that this window is on it, for the windows macOS
                // relaunches after a restart. A reconnect to the same
                // session changes nothing. Local windows only, as above.
                if state.remote.is_none()
                    && state.current_session.as_deref() != Some(session.as_str())
                {
                    crate::open_windows::claim(
                        &crate::open_windows::record_path(),
                        std::process::id(),
                        &session,
                    );
                }
                // Back on the remote host: the reconnecting notice goes.
                if std::mem::take(&mut state.remote_down) {
                    state.notice = None;
                }
                // A clipboard answer was for the session it was given in;
                // a reconnect to the same one (hot-swap) keeps it. What
                // was held is refused by name, since `SendInput` only
                // reaches the session we are now attached to.
                if let Some(old) = state.current_session.clone().filter(|s| *s != session) {
                    for (p, sel) in state.osc52_gate.new_session() {
                        let _ = state.commands.send(ClientMsg::SendInputTo {
                            session: old.clone(),
                            pane: Some(p),
                            bytes: crate::osc52::query_reply(&sel, ""),
                        });
                    }
                    state.close_stale_clipboard_prompt();
                }
                // The peek is of this session's panes: another one's
                // attach closes it. Either way the connection is new and
                // plyd has heard of no peek on it.
                if state.current_session.as_deref() != Some(session.as_str()) {
                    state.close_peek();
                    state.mark_at.clear();
                    state.pane_active.clear();
                }
                state.peek_told = None;
                state.peek_waiting = 0;
                state.current_session = Some(session);
                state.apply_layout(layout);
                state.sync_peek();
                // A new connection (a swap, a restart) starts unfocused
                // as far as plyd knows.
                let _ = state.commands.send(ClientMsg::WindowFocus {
                    focused: state.window.has_focus(),
                });
                // Refresh the tab bar — Attach may have just created a
                // brand-new session that's not in our cached list, and
                // even if the name was known the daemon's attached/
                // pane_count fields just changed.
                let _ = self.commands.send(ClientMsg::ListSessions);
                // Whether its saved sessions are open: a daemon that came
                // up locked shows one fresh session, which reads as every
                // other one gone unless the window says otherwise. Every
                // attach, so a restarted or swapped daemon is asked too.
                state.ask_store();
                // Tell the daemon our actual window grid size so it can re-lay out.
                let (cols, rows) = state.renderer.grid_size();
                if cols != state.layout_cols || rows != state.layout_rows {
                    let _ = state.commands.send(ClientMsg::ResizeWindow { cols, rows });
                }
                // The first attach after following the daemon: the pane
                // the old image had focused, if it is still there.
                if let Some(pane) = self.follow_restore.take() {
                    // A pane that has gone since is refused, changing nothing.
                    if let Some(pane) = pane {
                        let _ = state.commands.send(ClientMsg::FocusPane { pane });
                    }
                    state.notice = Some((
                        format!(
                            "plyd switched builds: this window followed it to ply {} — every shell kept",
                            env!("CARGO_PKG_VERSION")
                        ),
                        Some(Instant::now() + NOTICE_TTL),
                    ));
                }
                state.window.request_redraw();
            }
            UserEvent::Server(ServerMsg::Layout(layout)) => {
                state.apply_layout(layout);
                state.sync_sidebar();
                state.window.request_redraw();
            }
            UserEvent::Server(ServerMsg::PaneReplay { pane, bytes }) => {
                // A replay is a complete re-render from the daemon's own
                // terminal state (attach, or a resync after we fell
                // behind), so start from a blank parser rather than
                // layering it onto whatever we had.
                let (rows, cols) = state
                    .panes
                    .get(&pane)
                    .map(|t| t.size())
                    .unwrap_or((state.layout_rows, state.layout_cols));
                let (fg, bg, cur) = (state.fg_rgb, state.bg_rgb, state.cursor_rgb);
                let mut t = new_replica(rows, cols, (fg, bg, cur), state.default_cursor);
                t.feed(&bytes);
                state.panes.insert(pane, t);
                state.decoded_images.retain(|(p, _), _| *p != pane);
                // Don't sniff replays for OSC 52 — those were already handled
                // when the daemon first received them, and re-firing them on
                // reattach would unexpectedly clobber the clipboard.
                state.window.request_redraw();
            }
            UserEvent::Server(ServerMsg::PaneResized { pane, rows, cols }) => {
                // The daemon's own term just took this size, and this
                // message sits in the pane's stream exactly where it did,
                // so the replica wraps what follows the same way. This is
                // the one place a replica is resized: a Layout can arrive
                // after a further resize and would put the replica a step
                // ahead of the bytes still in flight.
                let (fg, bg, cur) = (state.fg_rgb, state.bg_rgb, state.cursor_rgb);
                let default_cursor = state.default_cursor;
                let parser = state
                    .panes
                    .entry(pane)
                    .or_insert_with(|| new_replica(rows, cols, (fg, bg, cur), default_cursor));
                parser.resize(rows, cols);
                state.window.request_redraw();
            }
            UserEvent::Server(ServerMsg::PaneOutput { pane, bytes }) => {
                let rows = state.layout_rows;
                let cols = state.layout_cols;
                let (fg, bg, cur) = (state.fg_rgb, state.bg_rgb, state.cursor_rgb);
                let default_cursor = state.default_cursor;
                let parser = state
                    .panes
                    .entry(pane)
                    .or_insert_with(|| new_replica(rows, cols, (fg, bg, cur), default_cursor));
                if dump_pty() {
                    tracing::info!(
                        bytes_hex = %bytes_to_hex(&bytes),
                        bytes_str = %bytes_printable(&bytes),
                        "pty bytes"
                    );
                }
                if latency_trace()
                    && let Some(t) = state.last_input_at.take()
                {
                    let rt_us = t.elapsed().as_micros();
                    tracing::info!(rt_us = rt_us as u64, "rx output (round-trip)");
                }
                parser.feed(&bytes);
                state.pane_active.insert(pane, Instant::now());
                // Drain any Kitty graphics protocol images this batch just
                // finalised, and dispatch base64+PNG decode to a rayon
                // worker. Heavy work stays off the GUI thread; the worker
                // sends `UserEvent::ImageDecoded` back when done.
                //
                // `a=d` (delete) sidesteps the decoder entirely — its
                // payload is empty and we just need to evict whatever
                // entries the spec calls out:
                //   * `d=A` / `d=a` (default) — all images in this pane
                //   * `d=I` / `d=i`           — only the image with id == i
                //   * other specs (`p`, `q`, `x`, `y`, `z`, `c`, ...) —
                //     not yet modelled; treat as "no-op" so a buggy
                //     emitter doesn't accidentally clear the whole pane.
                let images = parser.drain_kitty_images();
                if !images.is_empty() {
                    let proxy = state.proxy.clone();
                    for img in images {
                        match img.action {
                            b'd' => {
                                // Delete — evict matching entries from
                                // the cache (which doubles as the
                                // a=p replay store).
                                let removed: Vec<(PaneId, u32)> = match img.delete_spec {
                                    b'I' | b'i' if img.id != 0 => {
                                        if state.decoded_images.contains_key(&(pane, img.id)) {
                                            vec![(pane, img.id)]
                                        } else {
                                            Vec::new()
                                        }
                                    }
                                    0 | b'A' | b'a' => state
                                        .decoded_images
                                        .keys()
                                        .filter(|(p, _)| *p == pane)
                                        .copied()
                                        .collect(),
                                    _ => {
                                        tracing::debug!(
                                            spec = img.delete_spec,
                                            "kitty delete: spec not implemented, ignoring"
                                        );
                                        Vec::new()
                                    }
                                };
                                for key in removed {
                                    if let Some(d) = state.decoded_images.remove(&key) {
                                        state.image_bytes_total =
                                            state.image_bytes_total.saturating_sub(d.rgba.len());
                                    }
                                }
                                state.window.request_redraw();
                                continue;
                            }
                            b'p' => {
                                // Place a previously-transmitted image
                                // at a new location. Reuses the cached
                                // RGBA — no decode needed.
                                if let Some(existing) =
                                    state.decoded_images.get_mut(&(pane, img.id))
                                {
                                    existing.place_row = img.place_row;
                                    existing.place_col = img.place_col;
                                    existing.offset_x = img.offset_x;
                                    existing.offset_y = img.offset_y;
                                    if img.cells_w != 0 {
                                        existing.cells_w = img.cells_w;
                                    }
                                    if img.cells_h != 0 {
                                        existing.cells_h = img.cells_h;
                                    }
                                    existing.z_index = img.z_index;
                                    existing.hidden = false;
                                    state.window.request_redraw();
                                } else {
                                    tracing::debug!(
                                        pane = pane.0,
                                        id = img.id,
                                        "kitty a=p: no image with that id"
                                    );
                                }
                                continue;
                            }
                            _ => {}
                        }
                        let proxy = proxy.clone();
                        let display = img.action != b't';
                        rayon::spawn(move || decode_kitty_image(pane, img, display, proxy));
                    }
                }
                if parser.take_bells() > 0 {
                    if state.bell_visual {
                        state.bell_flash_until =
                            Some(Instant::now() + std::time::Duration::from_millis(120));
                    }
                    if state.bell_audible {
                        crate::macos::beep();
                    }
                }
                // Echo any DA / DSR / OSC color responses back to the PTY so
                // programs that issued queries (bat, less, neovim) get answers.
                let responses = parser.take_responses();
                if !responses.is_empty() {
                    let _ = state.commands.send(reply_msg(
                        state.current_session.as_ref(),
                        pane,
                        responses,
                    ));
                }
                if dump_pty() {
                    let (rows, cols) = parser.size();
                    let (cr, cc) = parser.cursor();
                    tracing::info!(rows, cols, cursor_row = cr, cursor_col = cc, "after feed");
                }
                // Title from OSC 0/2 is captured by the parser but we don't
                // surface it in the window chrome — the window is always titled
                // "ply". Hiding the shell-emitted PWD path was an explicit
                // preference.
                for ev in state.osc_sniffer.feed(&bytes) {
                    match ev {
                        crate::osc52::Event::Set(text) => {
                            if let Some(cb) = state.clipboard.as_mut()
                                && let Err(e) = cb.set_text(text)
                            {
                                tracing::warn!(error = %e, "OSC 52 clipboard set failed");
                            }
                        }
                        crate::osc52::Event::Query(sel) => {
                            // Read side (nvim's provider pastes this way).
                            match state.osc52_gate.query(pane, sel.clone()) {
                                crate::osc52::Step::Answer(allow) => {
                                    state.answer_clipboard_query(pane, &sel, allow)
                                }
                                crate::osc52::Step::Ask => {
                                    // The prompt names the foreground
                                    // program; the cached session list
                                    // may predate it.
                                    let _ = state.commands.send(ClientMsg::ListSessions);
                                    state.maybe_open_clipboard_prompt();
                                }
                                crate::osc52::Step::Held => {}
                            }
                        }
                    }
                }
                // Sidecar context follows the origin pane's prompts.
                state.maybe_refresh_context(pane);
                state.window.request_redraw();
            }
            UserEvent::Server(ServerMsg::PaneExit { pane, .. }) => {
                state.panes.remove(&pane);
                state.pane_active.remove(&pane);
                state.mark_at.remove(&pane);
                // A peek at it has nothing left to show.
                if matches!(&state.mode, Mode::Peek(p) if p.pane() == Some(pane)) {
                    state.close_peek();
                    state.notice = Some((
                        "the peeked pane closed".into(),
                        Some(Instant::now() + NOTICE_TTL),
                    ));
                }
                state.osc52_gate.forget_pane(pane);
                state.close_stale_clipboard_prompt();
                let dropped: Vec<(PaneId, u32)> = state
                    .decoded_images
                    .keys()
                    .filter(|(p, _)| *p == pane)
                    .copied()
                    .collect();
                for key in dropped {
                    if let Some(d) = state.decoded_images.remove(&key) {
                        state.image_bytes_total =
                            state.image_bytes_total.saturating_sub(d.rgba.len());
                    }
                }
                state.renderer.drop_pane(pane);
                state.window.request_redraw();
            }
            UserEvent::Server(ServerMsg::Sessions(list)) => {
                // Always cache the session list: the sidebar and the
                // strip read it, and the move-pane picker is waiting on it.
                let list = normalize_session_tabs(list);
                state.sessions = list.clone();
                state.sync_sidebar();
                state.window.request_redraw();
                if let Mode::Finder(fs) = &mut state.mode
                    && fs.kind == FinderKind::MovePane
                {
                    fs.sessions = list;
                    fs.pending = false;
                    fs.rebuild_session_rows();
                    fs.rerank(&mut state.finder_matcher);
                }
            }
            UserEvent::Server(ServerMsg::History { kind, items }) => {
                // Only into the picker that asked: a reply that arrives
                // after it closed, or for the other kind, is dropped.
                let want = match kind {
                    HistoryKind::Commands => FinderKind::History,
                    HistoryKind::Dirs => FinderKind::Dirs,
                };
                if let Mode::Finder(fs) = &mut state.mode
                    && fs.kind == want
                    && fs.pending
                {
                    fs.set_history(items);
                    fs.rerank(&mut state.finder_matcher);
                    state.window.request_redraw();
                }
            }
            UserEvent::Server(ServerMsg::SessionsCleared { kept }) => {
                // Daemon wiped every session and made a fresh one for
                // us under `kept` (same name we were on). Drop client
                // state so the imminent Attached snapshot rebuilds
                // from scratch. The actual layout arrives in the
                // next Attached frame.
                tracing::info!(session = %kept, "daemon cleared all sessions");
                state.panes.clear();
                state.pane_names.clear();
                // Same name, new session: every pane that asked for the
                // clipboard is dead, and the answer was for them.
                state.osc52_gate.new_session();
                state.close_stale_clipboard_prompt();
                // Re-fetch the session list so the tab bar reflects
                // the single surviving session (Attached's follow-up
                // ListSessions will also refresh this, but doing it
                // here avoids a moment of stale tabs).
                state.sessions.clear();
                let _ = self.commands.send(ClientMsg::ListSessions);
                state.decoded_images.clear();
                state.image_bytes_total = 0;
                state.ai_panes.clear();
                state.pending_ai_splits = 0;
                state.focused_pane = None;
                state.selection = None;
                state.window.request_redraw();
            }
            UserEvent::Server(ServerMsg::SessionRenamed { old, new }) => {
                if state.current_session.as_deref() == Some(old.as_str()) {
                    state.current_session = Some(new.clone());
                    // A remote window's session is not in this machine's
                    // record.
                    if state.remote.is_none() {
                        crate::open_windows::claim(
                            &crate::open_windows::record_path(),
                            std::process::id(),
                            &new,
                        );
                    }
                }
                // Patch the cached session list in place so the tab
                // bar doesn't flicker waiting for a fresh ListSessions
                // round-trip.
                for s in state.sessions.iter_mut() {
                    if s.name == old {
                        s.name = new.clone();
                    }
                }
                state.sync_sidebar();
                if let Some(sb) = state.sidebar.as_mut() {
                    sb.settled();
                }
                state.window.request_redraw();
            }
            // The sidebar's Backspace, answered: drop the row now rather
            // than wait for the list, and ask for the list anyway.
            UserEvent::Server(ServerMsg::SessionDeleted { name }) => {
                // The normal quit path (`exiting`), keeping the window's
                // line: this may be a logout killing the shells first.
                if session_end_closes_window(state.current_session.as_deref(), &name) {
                    tracing::info!(session = %name, "session ended; closing the window");
                    state.session_ended = true;
                    state.quit_requested = true;
                    return;
                }
                state.sessions.retain(|s| s.name != name);
                let _ = self.commands.send(ClientMsg::ListSessions);
                state.sync_sidebar();
                state.window.request_redraw();
            }
            UserEvent::Server(ServerMsg::Error(e)) => {
                tracing::error!(error = %e, "server error");
                // A refusal of what the sidebar just sent shows at its
                // foot (a rename's field reopens with it), where the eyes
                // are; of a line the peek sent, in the peek; anything
                // else on the title strip.
                if state.peek_waiting > 0 {
                    state.peek_waiting -= 1;
                    if let Mode::Peek(crate::peek::Peek::Show(v)) = &mut state.mode {
                        v.note = Some(crate::peek::Note {
                            text: format!("not sent: {e}"),
                            refused: true,
                        });
                    } else {
                        state.notice = Some((e, Some(Instant::now() + NOTICE_TTL)));
                    }
                } else if state.sidebar.as_mut().is_some_and(|sb| sb.refused(&e)) {
                    state.which_key.pin();
                } else {
                    state.notice = Some((e, Some(Instant::now() + NOTICE_TTL)));
                }
                state.window.request_redraw();
            }
            UserEvent::Server(ServerMsg::Ack) => {
                // A peek's line arrived: nothing the sidebar asked for.
                if state.peek_waiting > 0 {
                    state.peek_waiting -= 1;
                } else if let Some(sb) = state.sidebar.as_mut() {
                    sb.settled();
                }
            }
            // `ply run` started something here for the user to watch. A
            // `PLY_NO_FOCUS` scratch window never takes the keyboard.
            UserEvent::Server(ServerMsg::Marks(marks)) => {
                let marks: crate::marks::Marks =
                    marks.into_iter().map(|m| (m.pane, m.mark)).collect();
                // A mark that went was seen, in this window or another
                // focused one: so was its toast.
                let old = std::mem::replace(&mut state.marks, marks);
                let marks = &state.marks;
                // The peek's picker puts the newest mark first.
                let now = Instant::now();
                state.mark_at.retain(|p, _| marks.contains_key(p));
                for (p, m) in marks.iter() {
                    if old.get(p) != Some(m) {
                        state.mark_at.insert(*p, now);
                    }
                }
                state
                    .toasts
                    .seen(|p| old.contains_key(&p) && !marks.contains_key(&p));
                state.sync_sidebar();
                state.window.request_redraw();
            }
            // In front, the window draws the notice itself, unless it is
            // about the tab on screen; behind, it goes on the desktop and
            // waits as a toast for the user to come back
            // (`notify::deliver`).
            UserEvent::Server(ServerMsg::Notice(n)) => {
                use crate::notify::{Delivery, Looking};
                let now = Instant::now();
                let looking = Looking::of(state.focused, state.on_shown_tab(n.pane));
                let how = crate::notify::deliver(looking, &state.notify);
                if how != Delivery::Nothing {
                    state.toasts.remember(n.pane);
                }
                if matches!(how, Delivery::Desktop | Delivery::DesktopAndQueue) {
                    state.notifier.notify(&n, &state.notify, now);
                }
                if matches!(
                    how,
                    Delivery::Toast | Delivery::DesktopAndQueue | Delivery::Queue
                ) && state
                    .toasts
                    .push(&n, state.notify.toast, state.focused, now)
                {
                    state.window.request_redraw();
                }
            }
            // A banner clicked: its pane to the front, as `ply
            // focus-pane` does (plyd raises the windows on its session).
            // On a connection of its own, off this thread.
            #[cfg(target_os = "macos")]
            UserEvent::Notice(ev) => {
                if let Some(pane) = state.notifier.event(ev, Instant::now()) {
                    go_to_pane(pane, state.remote.as_ref().map(|_| &state.commands));
                }
            }
            UserEvent::Server(ServerMsg::Raise) => {
                if std::env::var_os("PLY_NO_FOCUS").is_none() {
                    state.window.set_minimized(false);
                    state.window.focus_window();
                }
                state.window.request_redraw();
            }
            // The window's own `ask_store`, answered.
            UserEvent::Server(ServerMsg::Store(StoreReply::Status(st))) => {
                match state.store.heard(&st) {
                    crate::locked::Change::Opened => {
                        tracing::info!(
                            sessions = st.sessions,
                            "plyd's saved sessions are open again"
                        );
                        state.notice = Some((
                            crate::locked::opened_notice(st.sessions),
                            Some(Instant::now() + NOTICE_TTL),
                        ));
                        // They are listed now: the sidebar and the strip.
                        let _ = self.commands.send(ClientMsg::ListSessions);
                    }
                    crate::locked::Change::Locked => {
                        tracing::warn!(reason = ?st.reason, "plyd's saved sessions are locked");
                    }
                    crate::locked::Change::None => {}
                }
                // Redraws only when the band changes (the sidebar's foot
                // reads the same state each frame it is up).
                state.sync_banner();
            }
            UserEvent::Unlocked(result) => {
                tracing::info!(?result, "unlock answered");
                state.store.set_unlocking(false);
                let text = match result {
                    Ok(line) => format!("unlock: {line}"),
                    Err(e) => format!("unlock: {e}"),
                };
                state.notice = Some((text, Some(Instant::now() + NOTICE_TTL * 2)));
                // Whatever it said, plyd's word on the state settles the
                // band (and an open state lists the saved sessions).
                state.ask_store();
                state.sync_banner();
            }
            UserEvent::RestartChecked(result) => {
                state.restart_checking = false;
                match result {
                    Ok(line) => {
                        tracing::info!(%line, "restart now: the new plyd reads the state key");
                        if let Some(e) = state.restart_now() {
                            state.notice = Some((e, Some(Instant::now() + NOTICE_TTL)));
                        }
                    }
                    Err(why) => {
                        tracing::warn!(%why, "restart now: not restarting");
                        state.notice = Some((
                            crate::restart::refused(&why),
                            Some(Instant::now() + crate::restart::REFUSED_TTL),
                        ));
                    }
                }
                state.window.request_redraw();
            }
            UserEvent::Server(ServerMsg::InspectReplica { req, pane }) => {
                // `ply inspect`: this window's replica of the pane, read
                // and nothing else. The lines hold the cursor and prompt
                // rows, so they go to plyd only, never to the log.
                let lines = state
                    .panes
                    .get(&pane)
                    .map(|t| t.inspect())
                    .unwrap_or_default();
                let _ = state
                    .commands
                    .send(ClientMsg::ReplicaState { req, pane, lines });
            }
            UserEvent::Inspected(result) => {
                let text = match result {
                    Ok((report, diffs)) => {
                        state.copy_text_to_clipboard(report);
                        match diffs {
                            0 => "pane state copied to the clipboard: plyd and the window agree"
                                .to_string(),
                            n => format!(
                                "pane state copied to the clipboard: {n} difference(s) between plyd and a window"
                            ),
                        }
                    }
                    Err(e) => format!("inspect: {e}"),
                };
                state.notice = Some((text, Some(Instant::now() + NOTICE_TTL * 2)));
                state.window.request_redraw();
            }
            UserEvent::Server(_) | UserEvent::DaemonBuild { .. } => {}
            UserEvent::Reconnecting => {
                state.notice = Some(match &state.remote {
                    // The link dropped (a laptop asleep, a network
                    // change): the remote shells keep running, and the
                    // notice stays until the window is back on them.
                    Some(host) => {
                        state.remote_down = true;
                        (crate::remote::reconnecting(host, None), None)
                    }
                    // Usually a daemon upgrade: the same plyd answers
                    // again in a moment, every shell still running.
                    None => (
                        "plyd restarting — reconnecting…".into(),
                        Some(Instant::now() + NOTICE_TTL),
                    ),
                });
                state.window.request_redraw();
            }
            UserEvent::RemoteRetry(why) => {
                if let Some(host) = &state.remote {
                    state.remote_down = true;
                    state.notice = Some((crate::remote::reconnecting(host, Some(&why)), None));
                    state.window.request_redraw();
                }
            }
            UserEvent::RemoteWaiting(why) => {
                if let Some(host) = &state.remote {
                    state.remote_down = true;
                    state.notice = Some((crate::remote::waiting(host, &why), None));
                    state.window.request_redraw();
                }
            }
            UserEvent::RemoteListed {
                opening,
                host,
                heard,
            } => {
                if state.remote_heard(opening, &host, heard) {
                    state.sync_sidebar();
                    state.window.request_redraw();
                }
            }
            UserEvent::Disconnected(reason) => {
                // The client gave up reconnecting, or a remote window
                // never got through. Keep the window (its last screen may
                // still be worth reading) and say so.
                tracing::error!(%reason, "daemon disconnected");
                let _ = event_loop;
                state.remote_down = false;
                let text = match &state.remote {
                    Some(host) => crate::remote::lost(host, &reason),
                    None => format!("lost plyd ({reason}) — quit and reopen plyterm"),
                };
                state.notice = Some((text, None));
                state.window.request_redraw();
            }
            UserEvent::FilesScanned {
                cwd,
                items,
                truncated,
            } => {
                if let Mode::Finder(fs) = &mut state.mode {
                    // Make sure this result is for the picker the user is
                    // still looking at — otherwise discard.
                    if fs.kind == FinderKind::Files && fs.cwd == cwd && fs.pending {
                        let items = Arc::new(items);
                        state.walk_cache = Some((cwd.clone(), Instant::now(), items.clone()));
                        fs.items = items;
                        fs.pending = false;
                        if truncated {
                            tracing::warn!(
                                ?cwd,
                                "file walker truncated at 50k entries — large dir"
                            );
                        }
                        fs.rerank(&mut state.finder_matcher);
                        state.window.request_redraw();
                    }
                }
            }
            UserEvent::RgScanned { cwd, query, hits } => {
                if let Mode::Finder(fs) = &mut state.mode {
                    // Drop the result if the user kept typing past this
                    // query, switched dirs, or closed the picker.
                    if fs.kind != FinderKind::Ripgrep || fs.cwd != cwd {
                        return;
                    }
                    let current_pattern = fs.input.split(' ').next().unwrap_or("").trim();
                    if current_pattern != query {
                        return;
                    }
                    fs.items = Arc::new(hits.iter().map(|h| h.display()).collect());
                    fs.hits = hits;
                    fs.pending = false;
                    fs.rerank(&mut state.finder_matcher);
                    state.window.request_redraw();
                }
            }
            UserEvent::ImageDecoded {
                pane,
                id,
                width,
                height,
                place_row,
                place_col,
                cells_w,
                cells_h,
                z_index,
                offset_x,
                offset_y,
                rgba,
                display: is_visible,
            } => {
                tracing::info!(
                    pane = pane.0,
                    id,
                    width,
                    height,
                    cells_w,
                    cells_h,
                    visible = is_visible,
                    "kitty image decoded"
                );
                state.insert_decoded_image(
                    pane,
                    id,
                    DecodedImage {
                        width,
                        height,
                        rgba,
                        place_row,
                        place_col,
                        cells_w,
                        cells_h,
                        z_index,
                        offset_x,
                        offset_y,
                        hidden: !is_visible,
                        insertion_seq: 0, // overwritten by insert helper
                    },
                );
                state.window.request_redraw();
            }
            UserEvent::ImageDecodeFailed { pane, id, reason } => {
                tracing::warn!(pane = pane.0, id, %reason, "kitty image decode failed");
            }
            UserEvent::ConfigReload => {
                state.reload_config();
            }
            UserEvent::Heal => state.heal_on_request(),
            UserEvent::EnterCarriedFullscreen => {
                if let Some(step) = state.pending_fullscreen.take() {
                    let winit_on = state.window.fullscreen().is_some();
                    state.take_fullscreen_step(step, native_calls(step, winit_on));
                }
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let Some(state) = self.state.as_mut() else {
            return;
        };

        match event {
            WindowEvent::CloseRequested => event_loop.exit(),

            WindowEvent::Resized(size) => {
                // A window too small to hold a terminal (a display going
                // away on lock or sleep reports zero or a sliver, a
                // minimise) is not a size the shells should hear about:
                // every TUI would rewrap itself into nonsense, and the
                // reflow to a column or two evicts the scrollback, so the
                // pane came back from a lock half blank. The real size
                // follows.
                if let Some((cols, rows)) = state.renderer.usable_grid(size) {
                    state.renderer.resize(size);
                    let _ = state.commands.send(ClientMsg::ResizeWindow { cols, rows });
                    state.window.request_redraw();
                }
            }

            WindowEvent::Focused(f) => {
                state.focused = f;
                // plyd marks what finishes in panes no focused window
                // shows, and clears what one does.
                let _ = state.commands.send(ClientMsg::WindowFocus { focused: f });
                if f {
                    // What came while Plyterm was in the background shows
                    // now, but not for the tab on screen: that the user
                    // is looking at.
                    let tab = state.shown_tab_panes();
                    state.toasts.back_in_front(
                        state.notify.toast,
                        |p| tab.contains(&p),
                        Instant::now(),
                    );
                    state.blink_anchor = Instant::now();
                    state.poke_remote();
                    // Whatever happened while another client had the
                    // keyboard, a resize included, we draw at the
                    // window's size from here.
                    state.heal_surface_size("focus in", false);
                } else {
                    state.drop_held_input();
                }
                if let Some(pane) = state.focused_pane {
                    state.send_focus_report(pane, f);
                }
                state.window.request_redraw();
            }

            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                state.renderer.set_scale_factor(scale_factor as f32);
                let (cols, rows) = state.renderer.grid_size();
                let _ = state.commands.send(ClientMsg::ResizeWindow { cols, rows });
                state.window.request_redraw();
            }

            WindowEvent::ModifiersChanged(mods) => {
                let was = state.mods.super_key();
                state.mods = mods.state();
                let now = state.mods.super_key();
                // ⌘ alone is the top of the which-key sheet: hold it and
                // the direct chords appear; let go with nothing pressed and
                // they leave. A key in between (⌘p) hands the sheet to that
                // level, and releasing ⌘ then means nothing.
                if now && !was && matches!(state.mode, Mode::Terminal) && state.key_mode.is_none() {
                    state.super_solo = true;
                    // A fresh hold starts on the hint's first page.
                    if !state.which_key.visible() {
                        state.hint_page = (None, 0);
                    }
                    state.which_key.arm(Instant::now());
                } else if was && !now {
                    if state.super_solo && state.key_mode.is_none() && !state.which_key.pinned() {
                        state.which_key.clear();
                        state.window.request_redraw();
                    }
                    state.super_solo = false;
                }
            }

            WindowEvent::KeyboardInput {
                event,
                is_synthetic,
                ..
            } => {
                if !is_typed_press(event.state, is_synthetic) {
                    return;
                }
                if is_quit_chord(&event, state.mods) {
                    event_loop.exit();
                    return;
                }
                // A remote window whose link is down: someone is here,
                // try now (the client holds it to once a second).
                state.poke_remote();
                state.handle_key(event);
            }

            WindowEvent::CursorMoved { position, .. } => {
                state.cursor_px = position;
                // The peek is keys only: the mouse reaches no pane under
                // it. A release still goes through, so a press from
                // before it opened doesn't stick.
                if state.peeking() {
                    return;
                }
                // Divider drag takes priority over selection-extend. The
                // drag handler quantizes sub-pixel deltas and sends
                // incremental `ResizeSplit` messages; the daemon's
                // layout reply triggers the redraw.
                if state.resize_drag.is_some() {
                    state.handle_divider_drag(position.x as f32, position.y as f32);
                    return;
                }
                if state.report_mouse_motion(position.x as f32, position.y as f32) {
                    return;
                }
                if state.left_pressed
                    && let Some(rel) =
                        state.pane_relative_cell(position.x as f32, position.y as f32)
                    && Some(rel.0) == state.focused_pane
                    && let Some(sel) = state.selection.as_mut()
                {
                    sel.extend(CellPos::new(rel.1, rel.2));
                    state.window.request_redraw();
                }
            }

            WindowEvent::MouseInput {
                state: bstate,
                button: wbutton @ (WMouseButton::Middle | WMouseButton::Right),
                ..
            } => {
                let button = if matches!(wbutton, WMouseButton::Middle) {
                    MouseButton::Middle
                } else {
                    MouseButton::Right
                };
                match bstate {
                    ElementState::Pressed if state.peeking() => {}
                    ElementState::Pressed => {
                        let px = state.cursor_px.x as f32;
                        let py = state.cursor_px.y as f32;
                        let reported = state.report_mouse_press(button, px, py);
                        // X11's middle click: a press the pane didn't
                        // take (no mouse mode, or Shift held) pastes the
                        // primary selection, as every X terminal does.
                        #[cfg(target_os = "linux")]
                        if !reported && matches!(wbutton, WMouseButton::Middle) {
                            state.paste_primary();
                        }
                        #[cfg(not(target_os = "linux"))]
                        let _ = reported;
                    }
                    ElementState::Released => {
                        state.report_mouse_release(button);
                    }
                }
            }

            WindowEvent::MouseInput {
                state: bstate,
                button: WMouseButton::Left,
                ..
            } => match bstate {
                ElementState::Pressed => {
                    if !state.mouse_enabled || state.peeking() {
                        return;
                    }
                    state.left_pressed = true;
                    let px = state.cursor_px.x as f32;
                    let py = state.cursor_px.y as f32;

                    // A toast is on top of everything in the grid: a
                    // click on one goes to its pane, on its hint line
                    // takes them all down. Outside them the click is
                    // the panes' as ever.
                    if let Some(hit) = state.renderer.toast_at(px, py) {
                        match hit {
                            crate::render::ToastHit::Pane(pane) => {
                                state.toasts.dismiss(pane);
                                go_to_pane(pane, state.remote.as_ref().map(|_| &state.commands));
                            }
                            crate::render::ToastHit::Dismiss => {
                                state.toasts.dismiss_all();
                            }
                        }
                        state.left_pressed = false;
                        state.toast_press = true;
                        state.window.request_redraw();
                        return;
                    }

                    // Session-tab click: topmost UI element, so check
                    // before any pane / divider hit-test. Sending Attach
                    // for the currently-attached session is harmless
                    // (the daemon just replies with the same layout),
                    // so we don't bother filtering that case.
                    if let Some(index) = state
                        .renderer
                        .tab_at(px, py)
                        .and_then(|n| n.parse::<usize>().ok())
                    {
                        let _ = state.commands.send(ClientMsg::FocusWindow { index });
                        state.left_pressed = false;
                        return;
                    }

                    // The rest of the strip drags the window: it is the
                    // title bar when the lights share it, and the only
                    // handle a borderless window has. With the bar
                    // hidden or at the bottom, the band the lights sit
                    // in still does.
                    if state.renderer.drags_window(py) {
                        let _ = state.window.drag_window();
                        state.left_pressed = false;
                        return;
                    }

                    // A click on a collapsed stack member's title bar
                    // brings that pane to the front.
                    if let Some(pane) = state.stack_bar_hit(px, py) {
                        let _ = state.commands.send(ClientMsg::FocusPane { pane });
                        state.left_pressed = false;
                        return;
                    }
                    // Divider drag has priority over selection: if the
                    // cursor is sitting on a split boundary, start a
                    // resize instead of beginning a selection.
                    if let Some(drag) = state.divider_hit(px, py) {
                        state.resize_drag = Some(drag);
                        return;
                    }

                    // An application that asked for mouse reporting gets
                    // the click instead of ply's selection — unless Shift
                    // is held, which is the universal "let me select
                    // anyway" override.
                    // ⌘-click opens links and file:line references.
                    if state.mods.super_key() && state.open_target_at(px, py) {
                        state.left_pressed = false;
                        return;
                    }
                    if state.report_mouse_press(MouseButton::Left, px, py) {
                        return;
                    }

                    let Some((pane_id, col, row)) = state.pane_relative_cell(px, py) else {
                        return;
                    };
                    if Some(pane_id) != state.focused_pane {
                        let _ = state.commands.send(ClientMsg::FocusPane { pane: pane_id });
                    }

                    // Click-count tracking. Two consecutive clicks on
                    // the same cell within DOUBLE_CLICK_MS promote to
                    // word (2×) or whole-line (3×) selection. Anything
                    // else resets to a single-cell drag-start.
                    const DOUBLE_CLICK_MS: u128 = 400;
                    let now = Instant::now();
                    let count = match state.last_click {
                        Some((t, p, c, r, n))
                            if p == pane_id
                                && c == col
                                && r == row
                                && now.duration_since(t).as_millis() <= DOUBLE_CLICK_MS
                                && n < 3 =>
                        {
                            n + 1
                        }
                        _ => 1,
                    };
                    state.last_click = Some((now, pane_id, col, row, count));

                    state.selection = match count {
                        2 => state
                            .word_selection_at(pane_id, col, row)
                            .or_else(|| Some(Selection::new(CellPos::new(col, row)))),
                        3 => state
                            .line_selection_at(pane_id, row)
                            .or_else(|| Some(Selection::new(CellPos::new(col, row)))),
                        _ => Some(Selection::new(CellPos::new(col, row))),
                    };
                    state.window.request_redraw();
                }
                ElementState::Released => {
                    state.left_pressed = false;
                    if std::mem::take(&mut state.toast_press) {
                        return;
                    }
                    if state.report_mouse_release(MouseButton::Left) {
                        return;
                    }
                    // End an in-progress divider drag, if any. Cleared
                    // unconditionally — gating happens at press time, so
                    // by the time we get here resize_drag is either Some
                    // (because mouse_enabled was on at press) or None.
                    state.resize_drag = None;
                    if let Some(sel) = state.selection {
                        if sel.is_empty() {
                            state.selection = None;
                            state.window.request_redraw();
                        } else if state.mouse_enabled {
                            // Copy-on-release (Ghostty/iTerm default).
                            // Selection stays painted so the user can
                            // still see what they grabbed; Cmd-C and the
                            // existing copy-mode chords keep working.
                            state.copy_selection_to_clipboard();
                        }
                    }
                }
            },

            WindowEvent::MouseWheel { .. } if state.peeking() => {}
            WindowEvent::MouseWheel { delta, .. } => {
                let lines = match delta {
                    MouseScrollDelta::LineDelta(_x, y) => y,
                    MouseScrollDelta::PixelDelta(p) => {
                        state.pixel_scroll_accum += p.y as f32;
                        let n = (state.pixel_scroll_accum / PIXEL_LINES_PER_TICK).trunc();
                        state.pixel_scroll_accum -= n * PIXEL_LINES_PER_TICK;
                        n
                    }
                };
                let count = lines.abs() as u32;
                if count == 0 {
                    return;
                }
                let up = lines > 0.0;
                state.handle_wheel(up, count);
            }

            WindowEvent::RedrawRequested => {
                state.draw_frame();
            }

            _ => {}
        }
    }

    /// The last thing the window does: closing it, ⌘Q, `quit` and a
    /// logout all end here (AppKit's terminate runs it too). Only the user
    /// closing the window forgets its session; one ended by a logout or a
    /// restart is what the relaunched windows come back on.
    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        let restarting = self.state.as_ref().is_some_and(|s| s.restarting);
        let ended = self.state.as_ref().is_some_and(|s| s.session_ended);
        // A remote window was never in this machine's record.
        if self.remote.is_none()
            && crate::open_windows::forget_on_exit(
                restarting,
                ended,
                crate::macos::session_is_ending(),
            )
        {
            crate::open_windows::release(&crate::open_windows::record_path(), std::process::id());
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let Some(state) = self.state.as_mut() else {
            return;
        };
        if state.quit_requested {
            event_loop.exit();
            return;
        }
        let now = Instant::now();
        // Earliest of every timer we run; `None` = sleep until an event.
        let mut wake: Option<Instant> = None;
        let want = |t: Instant, wake: &mut Option<Instant>| {
            *wake = Some(wake.map_or(t, |w| w.min(t)));
        };

        // A program that sent BSU (DEC 2026) and then stalled must not
        // leave its pane frozen: release anything held past the timeout,
        // and make sure we wake up to check even with no other events.
        let mut released = false;
        let mut sync_pending = false;
        for t in state.panes.values_mut() {
            released |= t.flush_expired_sync();
            sync_pending |= t.synchronized();
        }
        if released {
            state.window.request_redraw();
        }
        if sync_pending {
            want(now + std::time::Duration::from_millis(1100), &mut wake);
        }

        // A window drawing at a size it no longer is gets put right within
        // `SURFACE_CHECK`, even if no event ever says so.
        if now >= state.surface_checked + SURFACE_CHECK {
            state.surface_checked = now;
            state.heal_surface_size("periodic check", false);
        }
        want(state.surface_checked + SURFACE_CHECK, &mut wake);

        // What nothing has used for a day goes (`age`).
        if now >= state.swept + crate::age::SWEEP_EVERY {
            state.swept = now;
            state.sweep(now);
        }
        want(state.swept + crate::age::SWEEP_EVERY, &mut wake);

        // Debounced ripgrep: start the search once the input has been
        // still for the debounce window.
        if let Some(due) = state.rg_due {
            if now >= due {
                state.rg_due = None;
                state.spawn_rg_search_if_needed();
            } else {
                want(due, &mut wake);
            }
        }

        // The which-key sheet opens when its idle clock runs out, and a
        // daemon notice on the title strip leaves after a few seconds,
        // and so does the hidden bar's tab popup.
        if state.which_key.tick(now) {
            state.window.request_redraw();
        }
        if let Some(due) = state.which_key.due() {
            want(due, &mut wake);
        }
        if state.tab_flash.tick(now) {
            state.window.request_redraw();
        }
        if let Some(due) = state.tab_flash.due() {
            want(due, &mut wake);
        }
        // The open sidebar shows each tab's program and asks before
        // closing a busy one: ask for the list again while it is up, so
        // neither is stale.
        if state.sidebar.is_some() {
            let due = state.sidebar_polled.map_or(now, |t| t + SIDEBAR_POLL);
            if now >= due {
                let _ = state.commands.send(ClientMsg::ListSessions);
                state.sidebar_polled = Some(now);
                want(now + SIDEBAR_POLL, &mut wake);
            } else {
                want(due, &mut wake);
            }
        } else {
            state.sidebar_polled = None;
        }
        // Until plyd says its saved sessions are open, ask it again every
        // couple of seconds: an unlock from anywhere (another window, `ply
        // store unlock` in a terminal) takes the band down here too.
        // Attached only: before that there is nobody to ask.
        if state.current_session.is_some()
            && let Some(due) = state.store.due(now)
        {
            if now >= due {
                state.ask_store();
                want(now + crate::locked::POLL, &mut wake);
            } else {
                want(due, &mut wake);
            }
        }
        if let Some(probe) = &state.key_probe {
            if now >= probe.deadline() {
                state.key_probe = None;
                state.notice = Some((
                    "key probe ended (no key for a while)".into(),
                    Some(now + NOTICE_TTL),
                ));
                state.window.request_redraw();
            } else {
                want(probe.deadline(), &mut wake);
            }
        }
        // A timed toast goes at its time; one that stays costs no wake-up.
        if state.toasts.tick(now) {
            state.window.request_redraw();
        }
        if let Some(due) = state.toasts.due() {
            want(due, &mut wake);
        }
        if let Some((_, Some(gone))) = state.notice {
            if now >= gone {
                state.notice = None;
                state.window.request_redraw();
            } else {
                want(gone, &mut wake);
            }
        }

        // Only run the blink timer when something on screen actually
        // blinks: the focused pane's cursor (DECSCUSR steady cursors — nvim,
        // most TUIs — don't), or an overlay's own caret. Otherwise an idle
        // window used to redraw twice a second for nothing.
        let wants_blink = match &state.mode {
            Mode::Terminal | Mode::Copy(_) => state
                .focused_pane
                .and_then(|p| state.panes.get(&p))
                .map(|t| t.cursor_style().blink && t.cursor_visible())
                .unwrap_or(false),
            _ => true,
        };
        if state.focused && wants_blink {
            let now_blink = blink_state(state.blink_anchor, state.blink_half_period_ms);
            if now_blink != state.last_blink_on {
                state.window.request_redraw();
            }
            // Next wake-up exactly at the next blink toggle.
            let elapsed_ms = state.blink_anchor.elapsed().as_millis();
            let half_ms = state.blink_half_period_ms.max(1);
            let next_count = (elapsed_ms / half_ms) + 1;
            let next = state.blink_anchor
                + std::time::Duration::from_millis((next_count * half_ms) as u64);
            want(next, &mut wake);
        }

        event_loop.set_control_flow(match wake {
            Some(t) => winit::event_loop::ControlFlow::WaitUntil(t),
            None => winit::event_loop::ControlFlow::Wait,
        });
    }
}

/// Bring `pane` to the front, wherever it is, as `ply focus-pane` does
/// (plyd switches its window to the pane's tab and raises the windows on
/// its session): a banner or a toast clicked, `last notice`. On a
/// connection of its own, off this thread — but a remote window's pane is
/// another machine's, so its request goes on the window's own connection
/// (`remote`), never to this machine's plyd.
fn go_to_pane(pane: PaneId, remote: Option<&UnboundedSender<ClientMsg>>) {
    if let Some(commands) = remote {
        let _ = commands.send(ClientMsg::FocusPaneById {
            pane,
            session: None,
            name: None,
        });
        return;
    }
    std::thread::spawn(move || {
        let msg = ClientMsg::FocusPaneById {
            pane,
            session: None,
            name: None,
        };
        if let Err(e) = crate::cli::request_existing(msg, Duration::from_secs(3)) {
            tracing::debug!(error = %e, "notice: pane not focused");
        }
    });
}

/// A mouse or focus report, for the pane it belongs to only. Up to 3.29.1
/// these went out as `SendInput`, which a synchronized tab types into
/// every pane: a shell beside a mouse-reporting program printed each
/// mouse move as text (`[<35;120;40M`).
fn report_msg(pane: PaneId, bytes: Vec<u8>) -> ClientMsg {
    ClientMsg::SendReport { pane, bytes }
}

/// The focus report (DEC 1004) a pane that asked for it gets.
fn focus_report(focused: bool) -> &'static [u8] {
    if focused { b"\x1b[I" } else { b"\x1b[O" }
}

/// A terminal's answer to its own query (DA, DSR, colours, OSC 52), for
/// exactly the pane that asked. Not `SendInput`: in a tab with
/// synchronized input that types into every pane, so one pane's clipboard
/// answer would land in the others too, ssh panes included.
fn reply_msg(session: Option<&String>, pane: PaneId, bytes: Vec<u8>) -> ClientMsg {
    match session {
        Some(session) => ClientMsg::SendInputTo {
            session: session.clone(),
            pane: Some(pane),
            bytes,
        },
        None => ClientMsg::SendInput { pane, bytes },
    }
}

impl State {
    /// Insert (or replace) a decoded image in `decoded_images`. Stamps
    /// `insertion_seq`, updates `image_bytes_total`, and evicts the
    /// oldest entries (hidden first, then visible) when total RGBA
    /// exceeds `IMAGE_BYTE_BUDGET`.
    fn insert_decoded_image(&mut self, pane: PaneId, id: u32, mut img: DecodedImage) {
        self.image_seq = self.image_seq.wrapping_add(1);
        img.insertion_seq = self.image_seq;
        let new_bytes = img.rgba.len();
        if let Some(prev) = self.decoded_images.insert((pane, id), img) {
            self.image_bytes_total = self.image_bytes_total.saturating_sub(prev.rgba.len());
        }
        self.image_bytes_total = self.image_bytes_total.saturating_add(new_bytes);
        self.evict_to_image_budget();
    }

    /// FIFO-evict from `decoded_images` until total RGBA is back under
    /// `IMAGE_BYTE_BUDGET`. Hidden entries (`a=t` only, no current
    /// placement) get evicted before visible ones so we don't kill
    /// what the user is currently looking at unless we're truly
    /// over budget.
    fn evict_to_image_budget(&mut self) {
        if self.image_bytes_total <= IMAGE_BYTE_BUDGET {
            return;
        }
        // Collect candidates: hidden first (by oldest seq), then
        // visible (by oldest seq). Stop adding once we'd be under
        // budget, then drop them all in one pass.
        let mut hidden: Vec<((PaneId, u32), u64, usize)> = self
            .decoded_images
            .iter()
            .filter(|(_, d)| d.hidden)
            .map(|(k, d)| (*k, d.insertion_seq, d.rgba.len()))
            .collect();
        hidden.sort_by_key(|(_, seq, _)| *seq);
        let mut visible: Vec<((PaneId, u32), u64, usize)> = self
            .decoded_images
            .iter()
            .filter(|(_, d)| !d.hidden)
            .map(|(k, d)| (*k, d.insertion_seq, d.rgba.len()))
            .collect();
        visible.sort_by_key(|(_, seq, _)| *seq);

        let mut remaining = self.image_bytes_total;
        let mut victims: Vec<(PaneId, u32)> = Vec::new();
        for (k, _, bytes) in hidden.into_iter().chain(visible) {
            if remaining <= IMAGE_BYTE_BUDGET {
                break;
            }
            victims.push(k);
            remaining = remaining.saturating_sub(bytes);
        }
        for k in &victims {
            if let Some(d) = self.decoded_images.remove(k) {
                self.image_bytes_total = self.image_bytes_total.saturating_sub(d.rgba.len());
            }
        }
        if !victims.is_empty() {
            tracing::info!(
                evicted = victims.len(),
                bytes_total = self.image_bytes_total,
                budget = IMAGE_BYTE_BUDGET,
                "kitty image LRU eviction"
            );
        }
    }

    fn apply_layout(&mut self, snapshot: LayoutSnapshot) {
        // Authoritative pane-name map from the daemon.
        self.pane_names = snapshot.pane_names.clone();
        let tree = ply_mux::from_wire(&snapshot.tree);
        // Parsers for every pane in every window stay alive (output keeps
        // flowing to hidden tabs), but only the active window is laid out.
        let mut all_leaves: Vec<PaneId> = if snapshot.windows.is_empty() {
            ply_mux::leaves(&tree)
        } else {
            snapshot
                .windows
                .iter()
                .flat_map(|w| {
                    let mut v = ply_mux::leaves(&ply_mux::from_wire(&w.tree));
                    v.extend(w.floating.iter().map(|f| f.pane));
                    v
                })
                .collect()
        };
        all_leaves.sort();
        all_leaves.dedup();
        let active = snapshot.windows.get(snapshot.active);
        self.zoomed = active.and_then(|w| w.zoomed);
        self.sync_on = active.map(|w| w.sync).unwrap_or(false);
        self.master_on = active.map(|w| w.master).unwrap_or(false);
        self.masters = active.map(|w| w.masters).unwrap_or(1);
        self.floats = active
            .map(|w| {
                w.floating
                    .iter()
                    .map(|f| (f.pane, ply_mux::Rect::new(f.x, f.y, f.w, f.h)))
                    .collect()
            })
            .unwrap_or_default();
        self.floating_visible = active.map(|w| w.floating_visible).unwrap_or(false);
        self.windows = snapshot.windows.clone();
        self.active_window = snapshot.active;
        // A hidden bar names where you landed for a moment, if a key of
        // yours took you there. A drawn bar says it already, and its
        // flash would only cost a wake-up to clear.
        if !self.renderer.tab_bar().strip() {
            let now = Instant::now();
            let by_user = self
                .last_key_at
                .is_some_and(|t| now.duration_since(t) < crate::tabflash::CAUSE_WINDOW);
            let at = Whereabouts {
                session: self.current_session.clone(),
                active: self.active_window,
                tabs: self.windows.len(),
            };
            self.tab_flash.observe(now, at, by_user);
        }
        let leaves = ply_mux::leaves(&tree);

        // Identify pane ids new to us in this layout BEFORE we update
        // `self.panes`. If we sent AI splits moments ago, the
        // newly-appearing pane ids are theirs; record them so `⌘i`
        // can toggle them closed later. Drop AI bookkeeping for ids
        // no longer in the tree in the same pass.
        let known: std::collections::HashSet<PaneId> = self.panes.keys().copied().collect();
        let mut newcomers: Vec<PaneId> = leaves
            .iter()
            .copied()
            .filter(|id| !known.contains(id))
            .collect();
        // Most-recent (highest id) consumed first — matches daemon
        // pane-id allocation, which is monotonic.
        newcomers.sort();
        while self.pending_ai_splits > 0 {
            let Some(id) = newcomers.pop() else { break };
            self.ai_panes.insert(id);
            if let Some(origin) = self.pending_ai_origin {
                self.ai_origin.insert(id, origin);
            }
            self.pending_ai_splits -= 1;
        }
        self.pending_ai_origin = None;
        self.ai_panes.retain(|id| all_leaves.contains(id));
        self.ai_origin
            .retain(|ai, origin| all_leaves.contains(ai) && all_leaves.contains(origin));
        let rect = ply_mux::Rect::new(0, 0, snapshot.cols, snapshot.rows);
        let mut layout = match self.zoomed {
            Some(z) if leaves.contains(&z) => vec![(z, rect)],
            _ => tree.layout(rect),
        };
        if self.floating_visible {
            layout.extend(self.floats.iter().map(|(p, r)| (*p, clamp_float(*r, rect))));
        }

        // Make sure every laid-out pane has a parser. Its size is the
        // daemon's call — `PaneResized` lands in the pane's output stream
        // at the point the daemon resized — so the rect here only seeds a
        // parser we have not heard about yet; resizing to it as well
        // would race the bytes still in flight at the previous size.
        for (id, r) in &layout {
            let rows = r.h.max(1);
            let cols = r.w.max(1);
            let fg = self.fg_rgb;
            let bg = self.bg_rgb;
            let cur = self.cursor_rgb;
            let default_cursor = self.default_cursor;
            self.panes
                .entry(*id)
                .or_insert_with(|| new_replica(rows, cols, (fg, bg, cur), default_cursor));
        }
        // Drop parsers + renderer buffers for panes no longer in the tree.
        let stale: Vec<PaneId> = self
            .panes
            .keys()
            .copied()
            .filter(|id| !all_leaves.contains(id))
            .collect();
        for id in &stale {
            self.renderer.drop_pane(*id);
        }
        self.panes.retain(|id, _| all_leaves.contains(id));
        self.decoded_images
            .retain(|(p, _), _| all_leaves.contains(p));

        self.tree = Some(tree);
        let new_focus = snapshot.focused;
        if Some(new_focus) != self.focused_pane {
            self.selection = None;
            if self.focused {
                if let Some(old) = self.focused_pane {
                    self.send_focus_report(old, false);
                }
                self.send_focus_report(new_focus, true);
            }
        }
        self.focused_pane = Some(new_focus);
        self.layout_cols = snapshot.cols;
        self.layout_rows = snapshot.rows;
        self.toasts_seen();
    }

    /// The toasts of the tab this window shows while it has the keyboard
    /// go: arriving on a tab, by any means, is looking at it. The whole
    /// tab, not just the panes on screen: a toast about a pane behind a
    /// zoom names the tab the user is on, and that is what they read.
    fn toasts_seen(&mut self) {
        if !self.focused || !self.toasts.showing() {
            return;
        }
        let tab = self.shown_tab_panes();
        if self.toasts.seen(|p| tab.contains(&p)) {
            self.window.request_redraw();
        }
    }

    /// Every pane of the tab this window shows (`tab_panes`).
    fn shown_tab_panes(&self) -> Vec<PaneId> {
        tab_panes(self.tree.as_ref(), &self.floats)
    }

    /// Is `pane` one of the tab this window shows?
    fn on_shown_tab(&self, pane: PaneId) -> bool {
        self.shown_tab_panes().contains(&pane)
    }

    /// Let go of what the window kept for convenience and nobody used in
    /// `age::UNUSED_FOR` (see `age`). What is on screen stays, and so do
    /// the panes' terminals: their scrollback is the user's, and plyd
    /// can only hand back part of it.
    fn sweep(&mut self, now: Instant) {
        // The daily font and atlas rebuild waits for a pause in typing.
        let idle = self
            .last_key_at
            .is_none_or(|t| now.saturating_duration_since(t) >= SWEEP_IDLE);
        match self.renderer.sweep(now, idle) {
            crate::render::Swept::Rebuilt => self.window.request_redraw(),
            crate::render::Swept::Waiting => {
                self.swept = now
                    .checked_sub(crate::age::SWEEP_EVERY - SWEEP_IDLE)
                    .unwrap_or(now);
            }
            crate::render::Swept::Done => {}
        }
        sweep_app_caches(
            now,
            &mut self.walk_cache,
            &mut self.ctx_written_at,
            &mut self.toasts,
        );
        // The peek's order is kept per live pane; one that went without
        // a word from plyd (a lost connection) goes here.
        let panes = &self.panes;
        self.pane_active.retain(|p, _| panes.contains_key(p));
        self.mark_at.retain(|p, _| panes.contains_key(p));
    }

    fn draw_frame(&mut self) {
        // Nothing to draw before the first attach — except a remote
        // window that never got one: its notice says why (another
        // release, no plyd there, ssh's error), on an empty window.
        if self.tree.is_none() && !(self.remote.is_some() && self.notice.is_some()) {
            return;
        }
        if let Mode::Finder(fs) = &mut self.mode {
            fs.ensure_preview();
        }
        let layout = self.current_layout();
        let focused_pane = self.focused_pane;

        let copy_cursor = match (&self.mode, self.focused_pane) {
            (Mode::Copy(cs), Some(p)) => self.panes.get(&p).and_then(|t| cs.view_cursor(t)),
            _ => None,
        };
        let search_hl: Vec<(u16, u16, u16, bool)> = match &self.mode {
            Mode::Search(st) => self
                .panes
                .get(&st.pane)
                .map(|t| st.highlights(t))
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        let search_pane = match &self.mode {
            Mode::Search(st) => Some(st.pane),
            _ => None,
        };
        let bars = self.stack_bars();
        let mut panes: Vec<PaneRender> = Vec::with_capacity(layout.len());
        for (id, r) in layout.iter() {
            let Some(parser) = self.panes.get(id) else {
                continue;
            };
            let is_focused = Some(*id) == focused_pane;
            let floating = self.is_float(*id);
            let slot_rect = match self.tree.as_ref().and_then(|t| t.stack_of(*id)) {
                Some((members, _)) if !floating => stack_slot(*r, &bars, members),
                _ => *r,
            };
            panes.push(PaneRender {
                id: *id,
                cell_rect: *r,
                slot_rect,
                term: parser,
                selection: if is_focused {
                    self.selection.as_ref()
                } else {
                    None
                },
                is_focused,
                name: self.pane_names.get(id).map(|s| s.as_str()),
                copy_cursor: if is_focused { copy_cursor } else { None },
                highlights: if search_pane == Some(*id) {
                    &search_hl
                } else {
                    &[]
                },
                floating,
            });
        }

        let blink_on = blink_state(self.blink_anchor, self.blink_half_period_ms);
        self.last_blink_on = blink_on;
        let overlay = match &self.mode {
            Mode::Palette { buffer, error } => Some(PaletteOverlay {
                text: buffer.text(),
                cursor_col: buffer.cursor_col(),
                error: error.as_deref(),
            }),
            _ => None,
        };
        let finder_location: Option<String> = match &self.mode {
            Mode::Finder(fs) if fs.kind == FinderKind::Files || fs.kind == FinderKind::Ripgrep => {
                Some(display_path(&fs.cwd))
            }
            _ => None,
        };
        let finder_overlay = match &self.mode {
            Mode::Rename {
                target,
                input,
                cursor,
                error,
            } => {
                let (kind_label, kind, footer) = match target {
                    RenameTarget::Pane(_) => (
                        "rename pane",
                        "pane",
                        "Enter save · Esc cancel · empty value clears the label",
                    ),
                    RenameTarget::Tab(_) => ("rename tab", "tab", "Enter rename tab · Esc cancel"),
                };
                Some(FinderOverlay {
                    kind: FinderKindHint::Rename,
                    kind_label,
                    input: input.as_str(),
                    cursor_col: input[..*cursor].chars().count(),
                    visible: Vec::new(),
                    selected_visible: 0,
                    total_matches: 0,
                    total_items: 0,
                    rename_kind: Some(kind),
                    footer: Some(error.as_deref().unwrap_or(footer)),
                    pending: false,
                    location: None,
                    preview: None,
                })
            }
            Mode::Finder(fs) => {
                let (visible, selected_visible) = fs.visible_window();
                let footer = match fs.kind {
                    FinderKind::MovePane => Some("Enter move the pane here · Esc cancel"),
                    FinderKind::Files | FinderKind::Ripgrep => Some("Enter open · Esc close"),
                    FinderKind::Themes | FinderKind::Fonts => {
                        Some("↑↓ preview live · Enter keep (saved to config.toml) · Esc revert")
                    }
                    FinderKind::History => {
                        Some("Enter type it at the prompt · ⇧Enter run it · Esc close")
                    }
                    FinderKind::Dirs => Some("Enter cd the pane there · Esc close"),
                    FinderKind::Remote => {
                        Some("Enter open a window on it, over ssh · type a host · Esc close")
                    }
                };
                let kind_hint = match fs.kind {
                    FinderKind::Files => FinderKindHint::Files,
                    FinderKind::Ripgrep => FinderKindHint::Ripgrep,
                    FinderKind::MovePane => FinderKindHint::MovePane,
                    FinderKind::Themes => FinderKindHint::Themes,
                    FinderKind::Fonts => FinderKindHint::Fonts,
                    FinderKind::History => FinderKindHint::History,
                    FinderKind::Dirs => FinderKindHint::Dirs,
                    // Plain names, as the theme and font pickers show them.
                    FinderKind::Remote => FinderKindHint::Themes,
                };
                Some(FinderOverlay {
                    kind: kind_hint,
                    kind_label: fs.kind.label(),
                    input: fs.input.as_str(),
                    cursor_col: fs.input[..fs.cursor].chars().count(),
                    visible,
                    selected_visible,
                    total_matches: fs.matches.len(),
                    // The host picker's last item is the "connect to" slot.
                    total_items: match fs.kind {
                        FinderKind::Remote => fs.keys.len(),
                        _ => fs.items.len(),
                    },
                    rename_kind: None,
                    footer,
                    pending: fs.pending,
                    location: finder_location.as_deref(),
                    preview: fs.preview.as_ref().map(|(_, t)| t.as_str()),
                })
            }
            _ => None,
        };
        let now = Instant::now();
        let bell_flash = self
            .bell_flash_until
            .map(|until| now < until)
            .unwrap_or(false);
        // The which-key sheet: what the pending prefix can do from here.
        // Key modes read the keymap; the built-in modes (copy, search,
        // confirm) carry their own key lists, and search/confirm use the
        // title row for the thing you must see — the query, the warning.
        // The tab sidebar takes the ⌘t / ⌘s group's which-key sheet's
        // place (and its clock): its foot lists the same letters.
        let sidebar_up = self
            .sidebar
            .as_ref()
            .filter(|_| self.which_key.visible() && matches!(self.mode, Mode::Terminal));
        let sb_title: String;
        let sb_items: Vec<crate::render::SidebarItem>;
        let sb_foot: Vec<crate::sidebar::FootLine>;
        let sidebar_overlay = match (sidebar_up, self.key_mode.as_deref()) {
            (Some(sb), Some(m)) => {
                let path = self.keymap.mode_path(m).join(" ");
                sb_title = if path.is_empty() {
                    m.to_string()
                } else {
                    format!("{path}  {m}")
                };
                let selected = sb.selected();
                let edit = sb.edit_field();
                sb_items = sb
                    .shown()
                    .enumerate()
                    .map(|(i, r)| crate::render::SidebarItem {
                        tab: r.tab,
                        name: &r.name,
                        current: r.current,
                        process: &r.process,
                        running: r.running,
                        edit: edit.filter(|_| i == selected),
                        marks: &r.marks,
                        remote: r.remote.is_some(),
                    })
                    .collect();
                sb_foot = {
                    let mut foot = sb.foot(&self.sidebar_foot_keys(m));
                    // The list has only what is running while the saved
                    // sessions are locked: say so first, or the missing
                    // ones read as deleted. (How many can't be known
                    // without the key: the database is encrypted whole.)
                    let palette = self.keymap.key_for(None, |a| *a == Action::Palette);
                    if let Some(line) = self.store.sidebar_line(palette.as_deref()) {
                        foot.insert(0, crate::sidebar::FootLine::Prompt(line));
                    }
                    foot
                };
                Some(crate::render::SidebarOverlay {
                    title: &sb_title,
                    query: sb.query(),
                    items: &sb_items,
                    selected,
                    foot: &sb_foot,
                })
            }
            _ => None,
        };
        // The key hint: one row of what the keys do from this level
        // (`crate::hint`), on the page `Tab` / ⌘. turned to.
        let wk_segs: Vec<(String, crate::hint::Style)>;
        let hint = (self.which_key.visible() && sidebar_overlay.is_none())
            .then(|| self.hint_row())
            .flatten();
        let which_key_overlay = match hint {
            Some(page) => {
                wk_segs = page.segs;
                Some(WhichKeyOverlay { segs: &wk_segs })
            }
            None => None,
        };
        let notice_label = self
            .notice
            .as_ref()
            .filter(|(_, until)| until.is_none_or(|u| Instant::now() < u))
            .map(|(m, _)| m.as_str());
        let help_view: crate::help::HelpView;
        let help_categories: Vec<HelpCategory>;
        let help_rows: Vec<HelpRow>;
        let help_overlay = if let Mode::Help {
            query,
            scroll,
            category,
            cursor,
        } = &self.mode
        {
            // Built from the live keymap (preset + overrides) each frame
            // it shows, so it says what the keys do now.
            let help = crate::help::build(&self.keymap);
            help_view = crate::help::view(&help, query, *category, &mut self.finder_matcher);
            help_categories = help_view.categories.iter().map(HelpCategory::of).collect();
            help_rows = help_view
                .rows
                .iter()
                .map(|r| HelpRow::of(r, &help_view, !query.is_empty()))
                .collect();
            Some(HelpOverlay {
                query: query.as_str(),
                categories: &help_categories,
                selected: help_view.selected,
                rows: &help_rows,
                total: help_view.total,
                scroll: *scroll,
                cursor: *cursor,
            })
        } else {
            None
        };
        let render_start = Instant::now();
        let tabs: Vec<crate::render::TabLabel> = self
            .windows
            .iter()
            .enumerate()
            .map(|(i, w)| crate::render::TabLabel {
                name: w.name.clone(),
                active: i == self.active_window,
                mark: if self.notify.enabled {
                    crate::marks::worst(&crate::marks::tab_panes(w), &self.marks)
                } else {
                    None
                },
            })
            .collect();
        let stack_bars: Vec<crate::render::StackBarRender> = self
            .stack_bars()
            .into_iter()
            .map(|b| crate::render::StackBarRender {
                rect: b.rect,
                label: match self.pane_names.get(&b.pane).filter(|n| !n.is_empty()) {
                    Some(n) => format!("▸ {n}"),
                    None => format!("▸ pane {}", b.pane.0),
                },
                position: format!("{}/{}", b.index + 1, b.len),
            })
            .collect();
        // Every mark, wherever it is: the corner badge counts them.
        let all_marks = if self.notify.enabled {
            crate::marks::Tally::of(self.marks.keys(), &self.marks).parts()
        } else {
            Vec::new()
        };
        let toasts: Vec<crate::render::ToastView> = self
            .toasts
            .shown()
            .map(|t| crate::render::ToastView {
                pane: t.pane,
                title: &t.text.title,
                place: &t.text.place,
                body: &t.text.body,
                tone: t.tone,
            })
            .collect();
        // A remote window's host leads the strip: `work:main`.
        let session_label =
            crate::remote::session_label(self.remote.as_deref(), self.current_session.as_deref());
        let window_render = WindowRender {
            toasts: &toasts,
            marks: &all_marks,
            session: session_label.as_deref(),
            tabs: &tabs,
            sync: self.sync_on,
            master: self.master_on,
            masters: self.masters,
            zoomed: self.zoomed.is_some(),
            diff_staged: self.pending_diff_files.first().map(|s| s.as_str()),
            key_mode: self.key_mode.as_deref(),
            stack_bars: &stack_bars,
            notice: notice_label,
            // The sidebar lists the tabs itself; a flash under it would
            // say it twice.
            tab_popup: sidebar_overlay.is_none()
                && crate::tabflash::shows_tabs(
                    self.tab_flash.visible(now),
                    self.key_mode.as_deref().filter(|_| {
                        which_key_overlay.is_some() && matches!(self.mode, Mode::Terminal)
                    }),
                ),
            sticky_mode: self
                .key_mode
                .as_deref()
                .is_some_and(|m| self.keymap.is_sticky(m)),
            sidebar: sidebar_overlay,
        };
        let peek_overlay = match &self.mode {
            Mode::Peek(p) => peek_overlay(
                p,
                &self.panes,
                &self.peek_candidates(),
                self.renderer.grid_size(),
            ),
            _ => None,
        };
        if let Err(e) = self.renderer.render(
            &panes,
            window_render,
            overlay,
            finder_overlay,
            which_key_overlay,
            help_overlay,
            peek_overlay,
            &self.decoded_images,
            self.focused,
            blink_on,
            bell_flash,
        ) {
            tracing::warn!(error = ?e, "render failed");
            // A skipped frame (surface reconfigured / acquire timeout)
            // leaves stale pixels on screen; try again shortly.
            self.window.request_redraw();
        }
        // The swapchain says it no longer fits the window: find out now
        // rather than at the next periodic check. A suboptimal frame at
        // the right size changes nothing, so this can't loop.
        if self.renderer.take_suboptimal() {
            self.heal_surface_size("suboptimal frame", false);
        }
        if latency_trace() {
            tracing::info!(
                render_us = render_start.elapsed().as_micros() as u64,
                "frame"
            );
        }
        // Show the window once its inner_size has been stable for a few
        // frames — that's when the macOS maximize animation is done. The
        // window started invisible (see `resumed()`) so the user never sees
        // the focus border expand from a small initial frame; instead the
        // window appears already painted at its final size. The 3-frame
        // threshold is small enough to keep startup snappy but large enough
        // to absorb a stray Resized arriving late.
        if !self.window_shown {
            let now_size = self.window.inner_size();
            if Some(now_size) == self.last_inner_size {
                self.stable_size_frames = self.stable_size_frames.saturating_add(1);
            } else {
                self.stable_size_frames = 0;
                self.last_inner_size = Some(now_size);
            }
            // Show as soon as the size has settled OR a hard 400 ms safety
            // deadline expires. The deadline matters for picker-on-launch:
            // there's no Attach driving redraws, so without a fallback the
            // window can sit invisible forever waiting for stable frames.
            let stable = self.stable_size_frames >= 3;
            let timed_out =
                self.window_created_at.elapsed() >= std::time::Duration::from_millis(400);
            if stable || timed_out {
                self.window.set_visible(true);
                self.window_shown = true;
                if let Some(m) = self.ask_fullscreen_when_shown.take() {
                    crate::wm_state::x11_ask_fullscreen(&self.window, m);
                }
                // A carried fullscreen, entered from the event loop as a key
                // press is, not from inside this frame.
                if self.pending_fullscreen.is_some() {
                    let _ = self.proxy.send_event(UserEvent::EnterCarriedFullscreen);
                }
            } else {
                // Keep redrawing so we converge on a stable size quickly
                // instead of waiting on external events.
                self.window.request_redraw();
            }
        }
        // Schedule a redraw when the flash is about to end so we actually
        // un-paint the border.
        if bell_flash {
            self.window.request_redraw();
        }
    }

    /// If the picker is in Ripgrep mode, kick off (or re-kick) a background
    /// ripgrep walk for the current input's "pattern" half. Marks the picker
    /// as pending so the popup shows "scanning…" until results arrive. Stale
    /// results are dropped by `UserEvent::RgScanned` based on the query
    /// string match.
    /// Debounced entry point from the key handler: the search itself
    /// starts from `about_to_wait` once the input has been still for a
    /// moment. Marks the picker pending right away so the UI says so.
    fn schedule_rg_search(&mut self) {
        let Mode::Finder(fs) = &mut self.mode else {
            return;
        };
        if fs.kind != FinderKind::Ripgrep {
            return;
        }
        let has_pattern = !fs.input.split(' ').next().unwrap_or("").trim().is_empty();
        fs.pending = has_pattern;
        self.rg_due = if has_pattern {
            Some(Instant::now() + std::time::Duration::from_millis(80))
        } else {
            None
        };
    }

    fn spawn_rg_search_if_needed(&mut self) {
        let Mode::Finder(fs) = &mut self.mode else {
            return;
        };
        if fs.kind != FinderKind::Ripgrep {
            return;
        }
        let mut parts = fs.input.splitn(2, ' ');
        let pattern = parts.next().unwrap_or("").trim().to_string();
        if pattern.is_empty() {
            // Nothing to search — leave the picker empty and not pending.
            fs.pending = false;
            return;
        }
        fs.pending = true;
        let cwd = fs.cwd.clone();
        let proxy = self.proxy.clone();
        let query = pattern.clone();
        let generation = self.rg_gen.clone();
        let mine = generation.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        std::thread::Builder::new()
            .name("ply-rg".into())
            .spawn(move || {
                let cancelled = || generation.load(std::sync::atomic::Ordering::SeqCst) != mine;
                let hits = ply_finder::search(&cwd, &query, RIPGREP_MAX_RESULTS, &cancelled);
                if cancelled() {
                    return;
                }
                let _ = proxy.send_event(UserEvent::RgScanned { cwd, query, hits });
            })
            .ok();
    }

    /// Enter in the inline rename editor. A pane's empty name clears its
    /// label; a tab can't be nameless, so that is refused here
    /// (with the editor still open) rather than bounced by the daemon.
    fn commit_rename(&self, target: &RenameTarget, input: &str) -> Result<(), String> {
        let name = input.trim().to_string();
        match target {
            RenameTarget::Pane(pane) => {
                let _ = self
                    .commands
                    .send(ClientMsg::RenamePane { pane: *pane, name });
            }
            RenameTarget::Tab(index) => {
                if name.is_empty() {
                    return Err("tab name cannot be empty".into());
                }
                let _ = self.commands.send(ClientMsg::RenameWindow {
                    index: Some(*index),
                    name,
                });
            }
        }
        Ok(())
    }

    /// Is the window in macOS's overlay (simple) fullscreen?
    fn overlay_on(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            use winit::platform::macos::WindowExtMacOS;
            self.window.simple_fullscreen()
        }
        #[cfg(not(target_os = "macos"))]
        false
    }

    /// The fullscreen the window is really in, for a re-exec to carry: on
    /// X11 by the window manager's word, elsewhere winit's.
    fn fullscreen_now(&self) -> Option<crate::follow::FullscreenKind> {
        carried_kind(
            crate::wm_state::x11_state(&self.window).map(|s| s.fullscreen),
            self.window.fullscreen().is_some(),
            self.overlay_on(),
        )
    }

    /// Take the window `step` by `calls` (`native_calls`), macOS's overlay
    /// for an overlay step, and re-sync the renderer. The fullscreen key
    /// comes through here, and so does a carried fullscreen entered once
    /// the window is shown, so it is entered just as the key enters it.
    fn take_fullscreen_step(&mut self, step: FullscreenStep, calls: &[bool]) {
        for &on in calls {
            self.window
                .set_fullscreen(on.then_some(winit::window::Fullscreen::Borderless(None)));
        }
        match step {
            FullscreenStep::EnterNative => {}
            // After winit's own restore, which would put a window it never
            // saw go in at the screen's corner (X11 only; see `leave_to`).
            FullscreenStep::ExitNative => {
                if let Some(g) = self.leave_to.take() {
                    let _ = self
                        .window
                        .request_inner_size(winit::dpi::PhysicalSize::new(g.width, g.height));
                    if let Some((x, y)) = g.position {
                        self.window
                            .set_outer_position(winit::dpi::PhysicalPosition::new(x, y));
                    }
                }
            }
            FullscreenStep::EnterOverlay | FullscreenStep::ExitOverlay => {
                #[cfg(target_os = "macos")]
                {
                    use winit::platform::macos::WindowExtMacOS;
                    self.window
                        .set_simple_fullscreen(step == FullscreenStep::EnterOverlay);
                }
            }
        }
        // As for the decorations: the frame changed, and macOS
        // doesn't always say so. Re-sync the renderer and the grid.
        let size = self.window.inner_size();
        self.renderer.resize(size);
        let (cols, rows) = self.renderer.grid_size();
        let _ = self.commands.send(ClientMsg::ResizeWindow { cols, rows });
    }

    /// Translate a parsed palette command into protocol messages. Returns
    /// `None` on success or `Some(err)` if the command can't run in this
    /// context (e.g. `:rename` without a focused pane or known session).
    /// Run one action. Returns an error string for the palette to show.
    fn run_action(&mut self, action: Action) -> Option<String> {
        // A remote window: no restarting or upgrading another machine's
        // daemon from here, and nothing that reads this machine's disk
        // for a pane whose files are on the other one.
        if let Some(why) = self
            .remote
            .as_deref()
            .and_then(|host| crate::remote::refusal(&action, host))
        {
            return Some(why);
        }
        let pane = self.focused_pane;
        let need_pane = |p: Option<PaneId>| p.ok_or_else(|| "no focused pane".to_string());
        match action {
            Action::Attach(target) => {
                let (name, session) = crate::remote::attach_target(&target);
                return Some(self.open_remote("attach", &name, session.as_deref()));
            }
            Action::Remote(Some(target)) => {
                let (name, session) = crate::remote::remote_target(&target);
                return Some(self.open_remote("remote", &name, session.as_deref()));
            }
            // The hosts this window knows of, to pick one: `[remote] hosts`
            // first, then `~/.ssh/config`'s (read, never connected to).
            // A name typed that is in neither is offered as it is.
            Action::Remote(None) => {
                let cfg = ply_config::load(&self.config_path);
                let ssh = crate::remote::ssh_config_path()
                    .map(|p| crate::remote::ssh_config_hosts(&p))
                    .unwrap_or_default();
                let hosts = crate::remote::picker_hosts(&cfg.remote, &ssh);
                let mut fs = FinderState::new_remote(hosts);
                fs.rerank(&mut self.finder_matcher);
                self.mode = Mode::Finder(fs);
                self.blink_anchor = Instant::now();
            }
            Action::SplitRight | Action::SplitDown => {
                let from = match need_pane(pane) {
                    Ok(p) => p,
                    Err(e) => return Some(e),
                };
                let dir = ply_palette::split_dir(&action).unwrap_or(SplitDir::Vertical);
                let _ = self.commands.send(ClientMsg::SplitPane {
                    from,
                    dir,
                    cmd: None,
                    env: Vec::new(),
                });
            }
            Action::NewPane => {
                let from = match need_pane(pane) {
                    Ok(p) => p,
                    Err(e) => return Some(e),
                };
                // Split along the longer side so panes stay roughly square.
                let dir = self
                    .pane_rect(from)
                    .map(|r| {
                        let w_px = r.w as f32 * self.renderer.cell_width();
                        let h_px = r.h as f32 * self.renderer.line_height();
                        if w_px >= h_px {
                            SplitDir::Vertical
                        } else {
                            SplitDir::Horizontal
                        }
                    })
                    .unwrap_or(SplitDir::Vertical);
                let _ = self.commands.send(ClientMsg::SplitPane {
                    from,
                    dir,
                    cmd: None,
                    env: Vec::new(),
                });
            }
            Action::ClosePane => {
                let p = match need_pane(pane) {
                    Ok(p) => p,
                    Err(e) => return Some(e),
                };
                let _ = self.commands.send(ClientMsg::ClosePane { pane: p });
            }
            Action::Focus(dir) => {
                let _ = self.commands.send(ClientMsg::FocusMove(dir.into()));
            }
            Action::FocusNext => {
                if let Some(next) = self.next_pane_in_layout() {
                    let _ = self.commands.send(ClientMsg::FocusPane { pane: next });
                }
            }
            Action::Resize(dir) => {
                let p = match need_pane(pane) {
                    Ok(p) => p,
                    Err(e) => return Some(e),
                };
                let (sdir, delta) = match dir {
                    PDir::Left => (SplitDir::Vertical, -RESIZE_STEP),
                    PDir::Right => (SplitDir::Vertical, RESIZE_STEP),
                    PDir::Up => (SplitDir::Horizontal, -RESIZE_STEP),
                    PDir::Down => (SplitDir::Horizontal, RESIZE_STEP),
                };
                let _ = self.commands.send(ClientMsg::ResizeSplit {
                    pane: p,
                    dir: sdir,
                    delta,
                });
            }
            Action::ResizeGrow | Action::ResizeShrink => {
                let p = match need_pane(pane) {
                    Ok(p) => p,
                    Err(e) => return Some(e),
                };
                let sign = if action == Action::ResizeGrow {
                    1.0
                } else {
                    -1.0
                };
                for sdir in [SplitDir::Vertical, SplitDir::Horizontal] {
                    let _ = self.commands.send(ClientMsg::ResizeSplit {
                        pane: p,
                        dir: sdir,
                        delta: sign * RESIZE_STEP,
                    });
                }
            }
            Action::RenamePane => {
                let p = match need_pane(pane) {
                    Ok(p) => p,
                    Err(e) => return Some(e),
                };
                let existing = self.pane_names.get(&p).cloned().unwrap_or_default();
                let cursor = existing.len();
                self.mode = Mode::Rename {
                    target: RenameTarget::Pane(p),
                    input: existing,
                    cursor,
                    error: None,
                };
            }
            Action::RenameSession(new) => {
                let Some(old) = self.current_session.clone() else {
                    return Some("not attached to a session".into());
                };
                if new.trim().is_empty() {
                    return Some("new name cannot be empty".into());
                }
                let _ = self.commands.send(ClientMsg::RenameSession { old, new });
            }
            Action::NewSession(name) => {
                if name.trim().is_empty() {
                    return Some("session name cannot be empty".into());
                }
                let (cols, rows) = self.renderer.grid_size();
                let _ = self.commands.send(ClientMsg::Attach {
                    session: name,
                    cols,
                    rows,
                });
            }
            Action::CopyMode => {
                let p = match need_pane(pane) {
                    Ok(p) => p,
                    Err(e) => return Some(e),
                };
                let t = self.panes.get(&p)?;
                self.mode = Mode::Copy(CopyState::enter(t));
            }
            Action::WhichKey => {
                // Open the hint for this level now and hold it until a key
                // resolves it — Esc, or the chord you were looking for.
                // Pressed again while it shows (⌘ still held: ⌘Tab is the
                // app switcher), it turns the page; past the last, closes.
                if self.which_key.visible() {
                    let n = self.hint_pages().len();
                    let i = self.hint_index(n.max(1));
                    if i + 1 >= n {
                        self.which_key.clear();
                        self.hint_page = (None, 0);
                    } else {
                        self.hint_page = (Some(self.which_key_level()), i + 1);
                        self.which_key.pin();
                    }
                } else {
                    self.hint_page = (None, 0);
                    self.which_key.pin();
                }
            }
            Action::Palette => {
                self.mode = Mode::Palette {
                    buffer: Palette::new(),
                    error: None,
                };
            }
            Action::Files => self.open_file_picker(),
            Action::Ripgrep => {
                let cwd = self.pane_cwd();
                self.mode = Mode::Finder(FinderState::new_ripgrep(cwd));
                self.blink_anchor = Instant::now();
            }
            Action::Sessions => {
                // The sidebar is the session picker: its sessions group,
                // up at once and searching. `sync_sidebar` (run after
                // every key) opens it and asks for a fresh session list.
                let Some(mode) = sessions_group_mode(&self.keymap, self.key_mode.as_deref()) else {
                    return Some("no sessions group in this keymap".into());
                };
                self.key_mode = Some(mode);
                self.sidebar_pinned = true;
                self.sidebar_search = true;
                self.which_key.pin();
            }
            Action::MovePaneTo => {
                let p = match need_pane(pane) {
                    Ok(p) => p,
                    Err(e) => return Some(e),
                };
                let _ = self.commands.send(ClientMsg::ListSessions);
                self.mode = Mode::Finder(FinderState::new_move_pane(p));
                self.blink_anchor = Instant::now();
            }
            Action::Diff(args) => {
                let p = match need_pane(pane) {
                    Ok(p) => p,
                    Err(e) => return Some(e),
                };
                self.open_diff_pane(p, &args);
            }
            Action::StackPane => {
                let p = match need_pane(pane) {
                    Ok(p) => p,
                    Err(e) => return Some(e),
                };
                let _ = self.commands.send(ClientMsg::StackPane { pane: p });
            }
            Action::NewStackedPane => {
                let _ = self.commands.send(ClientMsg::NewStackedPane);
            }
            Action::StackNext => {
                let _ = self.commands.send(ClientMsg::StackCycle { delta: 1 });
            }
            Action::StackPrev => {
                let _ = self.commands.send(ClientMsg::StackCycle { delta: -1 });
            }
            Action::Themes => {
                self.theme_before_picker = Some(self.current_theme.clone());
                self.theme_previewed = None;
                let mut fs = FinderState::new_list(FinderKind::Themes, ply_config::theme_names());
                fs.rerank(&mut self.finder_matcher);
                self.mode = Mode::Finder(fs);
                self.blink_anchor = Instant::now();
            }
            Action::Fonts => {
                let names: Vec<String> = crate::render::monospace_families()
                    .into_iter()
                    // `.SF NS Mono` and friends: faces macOS keeps to itself.
                    .filter(|n| !n.starts_with('.'))
                    .collect();
                if names.is_empty() {
                    return Some("no monospace fonts found".into());
                }
                self.font_before_picker = Some(self.font_family.clone());
                self.font_previewed = None;
                let mut fs = FinderState::new_list(FinderKind::Fonts, names);
                fs.rerank(&mut self.finder_matcher);
                // Start on the font in use, so ↑↓ step away from it.
                if let Some(i) = fs
                    .matches
                    .iter()
                    .position(|m| fs.items[m.index] == self.font_family)
                {
                    fs.selected = i;
                }
                self.mode = Mode::Finder(fs);
                self.blink_anchor = Instant::now();
            }
            Action::Font(family) => {
                if !crate::render::family_usable(&family) {
                    return Some(format!(
                        "font {family:?} is not installed; `fonts` lists what is"
                    ));
                }
                self.apply_font(&family, self.font_size, self.font_line_height);
                let saved = ply_config::save_font_family(&self.config_path, &family);
                self.save_choice(format!("font {family}"), saved);
            }
            Action::FontSize(change) => {
                use ply_palette::FontSize;
                match change {
                    FontSize::Set(tenths) => {
                        let size = (tenths as f32 / 10.0).clamp(6.0, 72.0);
                        self.font_zoom = 0.0;
                        self.set_font_size(size);
                        let saved = ply_config::save_font_size(&self.config_path, size);
                        self.save_choice(format!("font size {size}"), saved);
                    }
                    FontSize::Step(points) => {
                        let size = (self.font_size + points as f32).clamp(6.0, 72.0);
                        self.font_zoom += size - self.font_size;
                        self.set_font_size(size);
                    }
                    FontSize::Reset => {
                        self.font_zoom = 0.0;
                        let cfg = ply_config::load(&self.config_path).font;
                        let family = cfg.family.unwrap_or_default();
                        self.apply_font(&family, cfg.size, cfg.line_height);
                    }
                }
            }
            Action::ToggleDecorations => {
                // Read the zoom state first: once the title bar is gone
                // macOS no longer reports the frame as zoomed, so asking
                // afterwards would lose it.
                let was_maximized = self.window.is_maximized();
                self.decorations_on = !self.decorations_on;
                self.window.set_decorations(self.decorations_on);
                self.apply_titlebar();
                // macOS keeps the old frame when the decorations change,
                // leaving dead space where the title bar used to be.
                // Re-zoom so the content reclaims the full screen rect.
                if was_maximized {
                    self.window.set_maximized(false);
                    self.window.set_maximized(true);
                }
                // macOS doesn't always fire Resized when only the
                // decorations toggle; re-sync the renderer + PTY grid.
                let size = self.window.inner_size();
                self.renderer.resize(size);
                let (cols, rows) = self.renderer.grid_size();
                let _ = self.commands.send(ClientMsg::ResizeWindow { cols, rows });
            }
            Action::ToggleMaximize => {
                let now_maxed = !self.window.is_maximized();
                self.window.set_maximized(now_maxed);
            }
            // `fullscreen = "native"`: the green button's fullscreen, a
            // Space of its own with only black behind a see-through
            // window. `"overlay"` (macOS): the whole screen, menu bar
            // included, in the current Space, the desktop still showing
            // through.
            Action::ToggleFullscreen => {
                // On X11 the window manager's word, not winit's copy: another
                // program may have taken the window out of fullscreen (or put
                // it in) since winit last asked. Off X11, `None`: winit's word.
                let winit_on = self.window.fullscreen().is_some();
                let real = crate::wm_state::x11_state(&self.window);
                let real_on = real.map(|s| s.fullscreen);
                if real_on.is_some_and(|on| on != winit_on) {
                    tracing::info!(
                        winit_on,
                        real_on = ?real_on,
                        "fullscreen: the window manager changed it behind winit's back"
                    );
                }
                let (step, calls) = fullscreen_plan(
                    self.fullscreen,
                    cfg!(target_os = "macos"),
                    winit_on,
                    real_on,
                    self.overlay_on(),
                );
                // Where it was, for a re-exec while it is in. On X11 from the
                // answer already had: `is_maximized` there is an unbounded
                // round trip on winit's connection.
                if matches!(
                    step,
                    FullscreenStep::EnterNative | FullscreenStep::EnterOverlay
                ) {
                    let maximized = match real {
                        Some(s) => s.maximized,
                        None => {
                            !crate::wm_state::is_x11(&self.window) && self.window.is_maximized()
                        }
                    };
                    self.fullscreen_before = Some(geometry_of(&self.window, maximized));
                    self.leave_to = None;
                } else {
                    self.fullscreen_before = None;
                }
                self.take_fullscreen_step(step, calls);
            }
            Action::ClearAllSessions => {
                self.mode = Mode::Confirm(ConfirmAction::ClearAllSessions);
            }
            Action::AiRight | Action::AiDown => {
                let from = match need_pane(pane) {
                    Ok(p) => p,
                    Err(e) => return Some(e),
                };
                if let Some(victim) = self.find_ai_pane_to_close() {
                    let _ = self.commands.send(ClientMsg::ClosePane { pane: victim });
                    self.ai_panes.remove(&victim);
                } else {
                    let dir = if action == Action::AiDown {
                        SplitDir::Horizontal
                    } else {
                        SplitDir::Vertical
                    };
                    let seed = self.copy_mode_selection_text();
                    self.send_ai_split(from, dir, seed, None);
                }
            }
            Action::Help => {
                self.mode = Mode::Help {
                    query: String::new(),
                    scroll: 0,
                    category: 0,
                    cursor: 0,
                };
            }
            Action::Copy => self.copy_selection_to_clipboard(),
            Action::Paste => self.paste_from_clipboard(),
            Action::Quit => self.quit_requested = true,
            Action::Restart => {
                return Some(
                    "restarts plyterm and every shell (layout and scrollback return) — type `restart now` to go"
                        .into(),
                );
            }
            Action::RestartNow => {
                // Nothing is stopped until the plyd that would start has
                // shown it can read the state key (`RestartChecked`): a
                // cold start that can't comes up with every saved session
                // locked. The check may sit on the keychain's dialog, so
                // it runs off this thread, bounded; keys keep working.
                if self.restart_checking {
                    self.notice = Some((
                        crate::restart::STILL_CHECKING.into(),
                        Some(Instant::now() + NOTICE_TTL),
                    ));
                    return None;
                }
                self.restart_checking = true;
                let proxy = self.proxy.clone();
                std::thread::spawn(move || {
                    let r = crate::restart::check_key(
                        &crate::client::plyd_path(),
                        crate::restart::QUIET_CHECK,
                        crate::restart::CHECK_KEY_WITHIN,
                    );
                    let _ = proxy.send_event(UserEvent::RestartChecked(r));
                });
                self.notice = Some((
                    crate::restart::CHECKING.into(),
                    Some(Instant::now() + crate::restart::CHECK_KEY_WITHIN + NOTICE_TTL),
                ));
            }
            // The way past a check that said no, on purpose: the new plyd
            // then comes up locked, and every window says so and can
            // `unlock` (nothing saved is lost or written over meanwhile).
            Action::RestartAnyway => return self.restart_now(),
            Action::InspectPane => {
                let Some(pane) = self.focused_pane else {
                    return Some("no pane to inspect".into());
                };
                // Off this thread, on its own connection: plyd asks this
                // window for its replica over the main one, which the
                // event loop must be free to answer.
                let proxy = self.proxy.clone();
                std::thread::spawn(move || {
                    let r = crate::cli::inspect_report(Some(pane), None)
                        .map(|r| crate::inspect::format_report(&r))
                        .map_err(|e| format!("{e:#}"));
                    let _ = proxy.send_event(UserEvent::Inspected(r));
                });
                self.notice = Some((
                    "inspecting the pane…".into(),
                    Some(Instant::now() + NOTICE_TTL),
                ));
            }
            Action::ProbeKeys => {
                let probe = crate::key_probe::KeyProbe::new(Instant::now());
                self.notice = Some((probe.band(), Some(probe.deadline())));
                self.key_probe = Some(probe);
                self.window.request_redraw();
            }
            Action::Peek(None) => self.open_peek(None),
            Action::Peek(Some(name)) => match crate::peek::in_tab(&self.peek_candidates(), &name) {
                Some(pane) => self.open_peek(Some(pane)),
                None => return Some(format!("no other pane in a tab called {name}")),
            },
            Action::PeekNewest => match crate::peek::newest_marked(&self.peek_candidates()) {
                Some(pane) => self.open_peek(Some(pane)),
                None => return Some("no pane has a mark: nothing is waiting".into()),
            },
            Action::LastNotice => match self.toasts.go_back(Instant::now()) {
                Some(pane) => {
                    if self.toasts.dismiss(pane) {
                        self.window.request_redraw();
                    }
                    go_to_pane(pane, self.remote.as_ref().map(|_| &self.commands));
                }
                None => return Some("no notices yet".into()),
            },
            Action::Notify(on) => {
                // This window at once; plyd reads the file within seconds
                // (and every other window when its watcher fires).
                self.notify.enabled = on;
                if !on {
                    self.toasts.clear();
                }
                self.sync_sidebar();
                let saved = ply_config::save_notify_enabled(&self.config_path, on);
                let what = if on {
                    "notices on: marks and desktop notices for what finishes out of sight"
                } else {
                    "notices off"
                };
                self.save_choice(what.into(), saved);
                self.window.request_redraw();
            }
            Action::Unlock => {
                if self.store.unlocking() {
                    self.notice = Some((
                        "already unlocking: answer the prompt if one is up".into(),
                        Some(Instant::now() + NOTICE_TTL),
                    ));
                    return None;
                }
                self.store.set_unlocking(true);
                self.sync_banner();
                // Its own connection, off this thread: the daemon answers
                // only once the keychain does, which may be a dialog the
                // user hasn't looked at yet, and typing must go on.
                let proxy = self.proxy.clone();
                std::thread::spawn(move || {
                    let r = crate::cli::unlock_within(crate::cli::UNLOCK_WITHIN)
                        .map_err(|e| format!("{e:#}"));
                    let _ = proxy.send_event(UserEvent::Unlocked(r));
                });
                // Locked, the band says what is happening; open, this does.
                if !self.store.is_locked() {
                    self.notice = Some((
                        crate::locked::checking_key_line().into(),
                        Some(Instant::now() + crate::cli::UNLOCK_WITHIN + NOTICE_TTL),
                    ));
                }
            }
            Action::Upgrade => {
                // The daemon answers "already current" (shown as a
                // notice) or swaps itself; then this window loses the
                // connection for a moment and reattaches on its own.
                let _ = self.commands.send(ClientMsg::UpgradeDaemon);
                return Some("switching plyd to the installed build — shells keep running".into());
            }
            Action::ScrollUp
            | Action::ScrollDown
            | Action::ScrollPageUp
            | Action::ScrollPageDown
            | Action::ScrollHalfUp
            | Action::ScrollHalfDown
            | Action::ScrollBottom => {
                let p = match need_pane(pane) {
                    Ok(p) => p,
                    Err(e) => return Some(e),
                };
                if let Some(t) = self.panes.get_mut(&p) {
                    let rows = t.size().0.max(2);
                    match action {
                        Action::ScrollUp => {
                            t.scroll_history_up(1);
                        }
                        Action::ScrollDown => {
                            t.scroll_history_down(1);
                        }
                        Action::ScrollPageUp => {
                            t.scroll_history_up(rows - 1);
                        }
                        Action::ScrollPageDown => {
                            t.scroll_history_down(rows - 1);
                        }
                        Action::ScrollHalfUp => {
                            t.scroll_history_up(rows / 2);
                        }
                        Action::ScrollHalfDown => {
                            t.scroll_history_down(rows / 2);
                        }
                        _ => t.snap_to_bottom(),
                    }
                }
            }
            Action::Mode(m) => {
                if m == "normal" || self.key_mode.as_deref() == Some(m.as_str()) {
                    // The chord that entered a mode leaves it again.
                    self.key_mode = None;
                } else if self.keymap.has_mode(&m) {
                    self.key_mode = Some(m);
                } else {
                    return Some(format!("no key mode named {m}"));
                }
            }
            Action::NewTab => {
                let _ = self.commands.send(ClientMsg::NewWindow);
            }
            // The sidebar is up: the highlighted row, not the active tab.
            Action::CloseTab | Action::RenameTab | Action::MoveTab(_) if self.sidebar.is_some() => {
                if let Some(o) = sidebar_tab_action(&action, self.sidebar.as_mut()) {
                    // A question, an edit field, a refusal or a closed
                    // tab keeps the group (and so the sidebar) up: the
                    // rest of the binding, its "normal", waits
                    // (`dispatch_keymap`, `Sidebar::holds`).
                    self.sidebar_hold = self.sidebar.as_ref().is_some_and(|sb| sb.holds());
                    self.apply_sidebar_outcome(o);
                }
            }
            Action::CloseTab => {
                if let Some(msg) = active_tab_msg(&action) {
                    let _ = self.commands.send(msg);
                }
            }
            Action::NextTab => {
                let _ = self.commands.send(ClientMsg::CycleWindow { delta: 1 });
            }
            Action::PrevTab => {
                let _ = self.commands.send(ClientMsg::CycleWindow { delta: -1 });
            }
            Action::GoToTab(n) => {
                let index = n.saturating_sub(1) as usize;
                if index >= self.windows.len() {
                    return Some(format!("no tab {n}"));
                }
                let _ = self.commands.send(ClientMsg::FocusWindow { index });
            }
            Action::RenameTab => {
                // The pane editor, not a palette prefilled with `rename tab
                // `: that left backspace eating the command, showed no
                // current name, and ran the name through the command parser.
                let index = self.active_window;
                let Some(w) = self.windows.get(index) else {
                    return Some("no tab to rename".into());
                };
                let input = editable_tab_name(index, &w.name);
                let cursor = input.len();
                self.mode = Mode::Rename {
                    target: RenameTarget::Tab(index),
                    input,
                    cursor,
                    error: None,
                };
            }
            Action::SetTabName(name) => {
                if name.trim().is_empty() {
                    return Some("tab name cannot be empty".into());
                }
                let _ = self
                    .commands
                    .send(ClientMsg::RenameWindow { index: None, name });
            }
            Action::ToggleSync => {
                let _ = self.commands.send(ClientMsg::ToggleSync);
            }
            Action::Zoom => {
                let _ = self.commands.send(ClientMsg::ToggleZoom { pane: None });
            }
            Action::BreakPane => {
                let p = match need_pane(pane) {
                    Ok(p) => p,
                    Err(e) => return Some(e),
                };
                let _ = self.commands.send(ClientMsg::BreakPane { pane: p });
            }
            Action::MoveTab(_) => {
                if let Some(msg) = active_tab_msg(&action) {
                    let _ = self.commands.send(msg);
                }
            }
            Action::MovePane(dir) => {
                let p = match need_pane(pane) {
                    Ok(p) => p,
                    Err(e) => return Some(e),
                };
                let _ = self.commands.send(ClientMsg::SwapPane {
                    pane: p,
                    dir: dir.map(Into::into),
                });
            }
            Action::Theme(name) => {
                let Some(mut theme) = ply_config::resolve_theme(&name) else {
                    return Some(format!(
                        "unknown theme {name}; `themes` lists every built-in and Ghostty \
                         theme, or give a file path / a file in ~/.ply/themes"
                    ));
                };
                // Imported themes don't carry opacity; keep the current one.
                theme.bg_opacity = self.startup_bg_opacity;
                self.apply_theme(&theme);
                let saved = ply_config::save_theme_preset(&self.config_path, &name);
                self.save_choice(format!("theme {name}"), saved);
            }
            Action::Layout(name) => {
                let preset = if name == "next" {
                    None
                } else {
                    match ply_protocol::LayoutPreset::parse(&name) {
                        Some(p) => Some(p),
                        None => return Some(format!("unknown layout {name}")),
                    }
                };
                let _ = self.commands.send(ClientMsg::ApplyLayout { preset });
            }
            Action::Search => {
                let p = match need_pane(pane) {
                    Ok(p) => p,
                    Err(e) => return Some(e),
                };
                self.mode = Mode::Search(SearchState {
                    pane: p,
                    query: String::new(),
                    matches: Vec::new(),
                    current: None,
                });
            }
            Action::ToggleFloating => {
                let _ = self.commands.send(ClientMsg::ToggleFloating);
            }
            Action::FloatPane => {
                let p = match need_pane(pane) {
                    Ok(p) => p,
                    Err(e) => return Some(e),
                };
                let _ = self.commands.send(ClientMsg::FloatPane { pane: p });
            }
            Action::Promote => {
                let p = match need_pane(pane) {
                    Ok(p) => p,
                    Err(e) => return Some(e),
                };
                let _ = self.commands.send(ClientMsg::PromotePane { pane: p });
            }
            Action::Masters(delta) => {
                let _ = self.commands.send(ClientMsg::IncMasters { delta });
            }
            Action::NewFloatingPane => {
                let _ = self.commands.send(ClientMsg::NewFloatingPane);
            }
            Action::MoveFloat(dir) => {
                let p = match need_pane(pane) {
                    Ok(p) => p,
                    Err(e) => return Some(e),
                };
                let (dx, dy) = match dir {
                    PDir::Left => (-4, 0),
                    PDir::Right => (4, 0),
                    PDir::Up => (0, -2),
                    PDir::Down => (0, 2),
                };
                let _ = self.commands.send(ClientMsg::MoveFloat { pane: p, dx, dy });
            }
            Action::ResizeFloatGrow | Action::ResizeFloatShrink => {
                let p = match need_pane(pane) {
                    Ok(p) => p,
                    Err(e) => return Some(e),
                };
                let s: i16 = if action == Action::ResizeFloatGrow {
                    1
                } else {
                    -1
                };
                let _ = self.commands.send(ClientMsg::ResizeFloat {
                    pane: p,
                    dw: 4 * s,
                    dh: 2 * s,
                });
            }
            Action::PromptPrev | Action::PromptNext => {
                let p = match need_pane(pane) {
                    Ok(p) => p,
                    Err(e) => return Some(e),
                };
                let dir: i8 = if action == Action::PromptPrev { -1 } else { 1 };
                if let Some(t) = self.panes.get_mut(&p) {
                    if !t.has_prompt_marks() {
                        return Some("no prompt marks (shell integration not active)".into());
                    }
                    t.jump_prompt(dir);
                }
            }
            Action::CopyLastOutput => {
                let p = match need_pane(pane) {
                    Ok(p) => p,
                    Err(e) => return Some(e),
                };
                let text = self.panes.get(&p).and_then(|t| t.last_command_output());
                match text {
                    Some(t) if !t.trim().is_empty() => self.set_clipboard_text(t),
                    _ => return Some("no command output to copy".into()),
                }
            }
            Action::History | Action::Dirs => {
                if !ply_config::load(&self.config_path).shell.history {
                    return Some(
                        "shell history is off ([shell] history = false in config.toml)".into(),
                    );
                }
                let (kind, finder, limit) = if action == Action::History {
                    (
                        HistoryKind::Commands,
                        FinderKind::History,
                        HISTORY_PICKER_ROWS,
                    )
                } else {
                    (HistoryKind::Dirs, FinderKind::Dirs, DIRS_PICKER_ROWS)
                };
                let _ = self.commands.send(ClientMsg::QueryHistory {
                    kind,
                    query: String::new(),
                    limit,
                });
                self.mode = Mode::Finder(FinderState::new_history(finder));
                self.blink_anchor = Instant::now();
            }
            Action::ClearHistory => {
                let _ = self.commands.send(ClientMsg::ClearHistory);
                self.notice = Some((
                    "shell history cleared".into(),
                    Some(Instant::now() + NOTICE_TTL),
                ));
            }
            Action::FixLast => {
                let from = match need_pane(pane) {
                    Ok(p) => p,
                    Err(e) => return Some(e),
                };
                match self.panes.get(&from).map(fix_last_seed) {
                    Some(Ok(seed)) => {
                        // A fresh sidecar, since the ask goes out as its
                        // first turn. One at a time, as ⌘i keeps it: two
                        // would append to the same session history, and
                        // closing one loses nothing — the new one resumes
                        // that history.
                        for victim in std::mem::take(&mut self.ai_panes) {
                            let _ = self.commands.send(ClientMsg::ClosePane { pane: victim });
                        }
                        self.send_ai_split(
                            from,
                            SplitDir::Horizontal,
                            Some(seed),
                            Some(FIX_LAST_ASK.into()),
                        );
                    }
                    Some(Err(e)) => return Some(e),
                    None => return Some("no pane to fix".into()),
                }
            }
            Action::Nop => {}
        }
        None
    }

    /// Enter in the history / directory picker: type the highlighted
    /// command (or a `cd` to the directory) at the focused pane's prompt.
    /// `Some(why)` when it wouldn't — see `picker_input`.
    fn type_history_pick(&self, fs: &FinderState, run: bool) -> Option<String> {
        let idx = fs.matches.get(fs.selected)?.index;
        let row = fs.history.get(idx)?;
        let Some(pane) = self.focused_pane else {
            return Some("no focused pane".into());
        };
        let t = self.panes.get(&pane)?;
        let pick = match fs.kind {
            FinderKind::Dirs => Pick::Cd(&row.cwd),
            _ => Pick::Command { cmd: &row.cmd, run },
        };
        match picker_input(t, pick) {
            Ok(bytes) => {
                let _ = self.commands.send(ClientMsg::SendInput { pane, bytes });
                None
            }
            Err(e) => Some(e),
        }
    }

    /// Type a shell command into a pane — only if the pane's shell is at a
    /// prompt (OSC 133) and the program exists, so we never feed a command
    /// line into whatever TUI happens to be running there.
    fn type_command(&mut self, pane: PaneId, program: &str, cmd: String) {
        // The program would be looked for on this machine's PATH.
        if self.refuse_local_disk(program) {
            return;
        }
        if !ply_finder::which_on_path(program) {
            tracing::warn!(program, "not on PATH; not typing command");
            return;
        }
        if let Some(t) = self.panes.get(&pane)
            && !t.at_prompt()
        {
            tracing::warn!(program, "pane is not at a shell prompt; not typing command");
            return;
        }
        let _ = self.commands.send(ClientMsg::SendInput {
            pane,
            bytes: cmd.into_bytes(),
        });
    }

    /// Split `from` with a pane showing a diff (delta / bat / less),
    /// side by side when there's room. The pane closes with the pager.
    fn open_diff_pane(&mut self, from: PaneId, args: &[String]) {
        // Its arguments are checked against this machine's disk.
        if self.refuse_local_disk("diff") {
            return;
        }
        let cwd = self
            .panes
            .get(&from)
            .and_then(|t| t.cwd())
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
        let src = ply_finder::diff::source_from_args(args, &cwd);
        let rect = self.pane_rect(from);
        // Split the long way: a wide pane gets the viewer to its right.
        let dir = match rect {
            Some(r) if r.w >= r.h * 3 => SplitDir::Vertical,
            _ => SplitDir::Horizontal,
        };
        let new_w = match (dir, rect) {
            (SplitDir::Vertical, Some(r)) => r.w / 2,
            (_, Some(r)) => r.w,
            _ => self.layout_cols,
        };
        let cmd = ply_finder::diff::viewer_argv(&src, new_w >= 140);
        let _ = self.commands.send(ClientMsg::SplitPane {
            from,
            dir,
            cmd: Some(cmd),
            env: vec![],
        });
    }

    /// A remote window whose link is down: ask the client to try now
    /// rather than at its next scheduled try.
    fn poke_remote(&self) {
        if self.remote_down
            && let Some(p) = &self.remote_poke
        {
            p.notify_one();
        }
    }

    /// In a remote window, say that `what` would read this machine's disk
    /// (or PATH) for a pane whose files are on the other one, and return
    /// true: the caller does nothing.
    fn refuse_local_disk(&mut self, what: &str) -> bool {
        if self.remote.is_none() {
            return false;
        }
        self.notice = Some((
            format!("{what}: {}", crate::remote::NOT_HERE),
            Some(Instant::now() + NOTICE_TTL),
        ));
        self.window.request_redraw();
        true
    }

    /// Where the sidecar reads a pane's terminal context from.
    /// Write the current key bindings and palette command list for the
    /// AI sidecar to `run/keymap.txt` in ply's folder (`~/.ply/run` before
    /// a migrate).
    fn write_keymap_file(&self) -> Option<std::path::PathBuf> {
        let path = ply_config::paths::home()?.join("run").join("keymap.txt");
        // The ⌘? help as text: what you can type (the palette and every
        // command it takes), the shared keys, then Ply's keys per group.
        let mut out = format!("Keymap preset: {}\n\n", self.keymap_preset);
        out.push_str(&crate::help::build(&self.keymap).render(usize::MAX));
        ply_config::private::write(&path, out).ok()?;
        Some(path)
    }

    fn context_path(pane: PaneId) -> Option<std::path::PathBuf> {
        Some(
            ply_config::paths::home()?
                .join("run")
                .join(format!("ctx-{}.txt", pane.0)),
        )
    }

    /// Write `pane`'s cwd, last command result and recent screen text for
    /// its AI sidecar. Plain text, sections marked; it only leaves the
    /// machine if the sidecar's provider is remote.
    fn write_context_file(&mut self, pane: PaneId) -> Option<std::path::PathBuf> {
        let path = Self::context_path(pane)?;
        let t = self.panes.get(&pane)?;
        let mut out = String::new();
        if let Some(cwd) = t.cwd() {
            out.push_str(&format!("cwd: {cwd}\n"));
        }
        if let Some(cmd) = t.last_command() {
            out.push_str(&format!("last command: {cmd}\n"));
        }
        if let Some(code) = t.last_exit_status() {
            out.push_str(&format!("last command exit status: {code}\n"));
        }
        if let Some(output) = t.last_command_output() {
            let trimmed = output.trim_end();
            if !trimmed.is_empty() {
                let tail: String = if trimmed.len() > 6000 {
                    let cut = trimmed.len() - 6000;
                    let start = trimmed
                        .char_indices()
                        .map(|(i, _)| i)
                        .find(|i| *i >= cut)
                        .unwrap_or(0);
                    format!("…{}", &trimmed[start..])
                } else {
                    trimmed.to_string()
                };
                out.push_str("--- last command output ---\n");
                out.push_str(&tail);
                out.push('\n');
            }
        }
        let (rows, cols) = t.size();
        let mut lines: Vec<String> = Vec::new();
        for r in 0..rows {
            let line: String = (0..cols)
                .filter_map(|c| t.cell(r, c))
                .filter(|c| !c.is_wide_continuation())
                .map(|c| {
                    if c.ch.is_empty() {
                        " ".to_string()
                    } else {
                        c.ch.clone()
                    }
                })
                .collect();
            lines.push(line.trim_end().to_string());
        }
        while lines.last().map(|l| l.is_empty()).unwrap_or(false) {
            lines.pop();
        }
        let keep = lines.len().saturating_sub(40);
        out.push_str("--- screen (last lines) ---\n");
        for l in &lines[keep..] {
            out.push_str(l);
            out.push('\n');
        }
        if let Err(e) = ply_config::private::write(&path, out) {
            tracing::warn!(error = %e, ?path, "write ai context");
            return None;
        }
        self.ctx_written_at.insert(pane, Instant::now());
        Some(path)
    }

    /// Refresh the context file for `pane` if a sidecar depends on it and
    /// the shell is at a prompt (so the last command has finished).
    fn maybe_refresh_context(&mut self, pane: PaneId) {
        if !self.ai_origin.values().any(|o| *o == pane) {
            return;
        }
        let at_prompt = self
            .panes
            .get(&pane)
            .map(|t| t.at_prompt())
            .unwrap_or(false);
        if !at_prompt {
            return;
        }
        let recent = self
            .ctx_written_at
            .get(&pane)
            .map(|t| t.elapsed() < std::time::Duration::from_millis(500))
            .unwrap_or(false);
        if !recent {
            self.write_context_file(pane);
        }
    }

    /// Apply a theme live: renderer colours, and the parsers' idea of the
    /// default fg/bg/cursor (for OSC 10/11/12 replies).
    /// Apply the theme under the picker's highlight, if it changed.
    fn preview_highlighted_theme(&mut self) {
        let name = match &self.mode {
            Mode::Finder(fs) if fs.kind == FinderKind::Themes => fs
                .matches
                .get(fs.selected)
                .and_then(|m| fs.items.get(m.index))
                .cloned(),
            _ => return,
        };
        let Some(name) = name else {
            return;
        };
        if self.theme_previewed.as_deref() == Some(name.as_str()) {
            return;
        }
        if let Some(mut t) = ply_config::resolve_theme(&name) {
            t.bg_opacity = self.startup_bg_opacity;
            self.apply_theme(&t);
            self.theme_previewed = Some(name);
        }
    }

    /// Leave the theme picker: keep the previewed theme, written to the
    /// config file so it is there next launch, or put the old one back.
    fn end_theme_picker(&mut self, keep: bool) {
        let previewed = self.theme_previewed.take();
        let before = self.theme_before_picker.take();
        match (keep, previewed, before) {
            (true, Some(name), _) => {
                let saved = ply_config::save_theme_preset(&self.config_path, &name);
                self.save_choice(format!("theme {name}"), saved);
            }
            (false, _, Some(t)) => self.apply_theme(&t),
            _ => {}
        }
    }

    /// The name under the font picker's highlight, if it changed.
    fn highlighted_font(&self) -> Option<String> {
        match &self.mode {
            Mode::Finder(fs) if fs.kind == FinderKind::Fonts => fs
                .matches
                .get(fs.selected)
                .and_then(|m| fs.items.get(m.index))
                .filter(|name| self.font_previewed.as_deref() != Some(name.as_str()))
                .cloned(),
            _ => None,
        }
    }

    /// Put the font under the picker's highlight on the whole window.
    fn preview_highlighted_font(&mut self) {
        if let Some(name) = self.highlighted_font() {
            self.apply_font(&name, self.font_size, self.font_line_height);
            self.font_previewed = Some(name);
        }
    }

    /// Leave the font picker: keep the previewed family, written to the
    /// config file, or put the old one back.
    fn end_font_picker(&mut self, keep: bool) {
        let previewed = self.font_previewed.take();
        let before = self.font_before_picker.take();
        match (keep, previewed, before) {
            (true, Some(name), _) => {
                let saved = ply_config::save_font_family(&self.config_path, &name);
                self.save_choice(format!("font {name}"), saved);
            }
            (false, Some(_), Some(family)) => {
                self.apply_font(&family, self.font_size, self.font_line_height)
            }
            _ => {}
        }
    }

    /// Put `family` at `size` pt / `line_height` px on screen: the
    /// renderer, then the daemon, whose grid changed with the cell size.
    fn apply_font(&mut self, family: &str, size: f32, line_height: f32) {
        self.renderer.set_font(size, line_height, family);
        self.font_family = family.to_string();
        self.font_size = size;
        self.font_line_height = line_height;
        let (cols, rows) = self.renderer.grid_size();
        let _ = self.commands.send(ClientMsg::ResizeWindow { cols, rows });
        self.window.request_redraw();
    }

    /// Resize the font in place, rows scaling with it.
    fn set_font_size(&mut self, size: f32) {
        let line_height = (self.font_line_height * size / self.font_size * 2.0).round() / 2.0;
        let family = self.font_family.clone();
        self.apply_font(&family, size, line_height);
    }

    /// The config file's font with the session zoom (⌘= / ⌘-) on top.
    fn zoomed_font(&self, cfg: &ply_config::Font) -> (f32, f32) {
        if self.font_zoom == 0.0 {
            return (cfg.size, cfg.line_height);
        }
        let size = (cfg.size + self.font_zoom).clamp(6.0, 72.0);
        let line_height = (cfg.line_height * size / cfg.size * 2.0).round() / 2.0;
        (size, line_height)
    }

    /// Quit through the normal path so the window's own shutdown runs;
    /// the helper waits for it, then stops the daemon and opens the app
    /// again.
    fn restart_now(&mut self) -> Option<String> {
        // The helper stops this machine's plyd: never from a remote
        // window (`run_action` refuses first; this is the last word).
        if let Some(host) = &self.remote {
            return crate::remote::refusal(&Action::RestartNow, host);
        }
        if let Err(e) = crate::restart::spawn_helper() {
            return Some(format!("restart failed: {e}"));
        }
        self.restarting = true;
        self.quit_requested = true;
        None
    }

    /// Ask plyd whether its saved sessions are open; the answer comes
    /// back as `ServerMsg::Store` on this window's connection.
    fn ask_store(&mut self) {
        let _ = self.commands.send(ClientMsg::Store(StoreOp::Status));
        self.store.asked(Instant::now());
    }

    /// Put the locked-sessions band up, change it or take it down, as the
    /// store says. It takes a row of its own, so the grid on the daemon is
    /// resized when it comes or goes.
    fn sync_banner(&mut self) {
        let palette = self.keymap.key_for(None, |a| *a == Action::Palette);
        let text = self.store.banner(palette.as_deref());
        let before = self.renderer.grid_size();
        // The same answer every poll while locked changes nothing: no
        // frame for it, so an idle locked window costs what an open one does.
        if !self.renderer.set_banner(text) {
            return;
        }
        let after = self.renderer.grid_size();
        if after != before {
            let (cols, rows) = after;
            let _ = self.commands.send(ClientMsg::ResizeWindow { cols, rows });
        }
        self.window.request_redraw();
    }

    /// Say on the title strip whether a picked theme / font reached the
    /// config file. Either way it is on screen; the watcher reloads a
    /// written file, which re-applies what is already there.
    fn save_choice(&mut self, what: String, result: Result<(), ply_config::ConfigError>) {
        let path = self.config_path.display().to_string();
        let path = match std::env::var("HOME") {
            Ok(home) if !home.is_empty() => path.replacen(&home, "~", 1),
            _ => path,
        };
        let text = match result {
            Ok(()) => format!("{what} · saved to {path}"),
            Err(e) => format!("{what} · this run only: could not write {path}: {e}"),
        };
        self.notice = Some((text, Some(Instant::now() + NOTICE_TTL)));
    }

    fn apply_theme(&mut self, theme: &ply_config::Theme) {
        self.current_theme = theme.clone();
        let colors: crate::palette::ThemeColors = theme.into();
        self.renderer.set_theme(colors);
        self.fg_rgb = theme.fg;
        self.bg_rgb = theme.bg;
        self.cursor_rgb = theme.cursor;
        for t in self.panes.values_mut() {
            t.set_palette_colors(theme.fg, theme.bg, theme.cursor);
        }
        self.window.request_redraw();
    }

    fn set_clipboard_text(&mut self, text: String) {
        if let Some(cb) = self.clipboard.as_mut()
            && let Err(e) = cb.set_text(text)
        {
            tracing::warn!(error = %e, "clipboard set failed");
        }
    }

    /// Working directory to use for pickers: what the focused shell
    /// reported via OSC 7, else the GUI process's own cwd. Both are this
    /// machine's: a remote window never gets here (its pickers are
    /// refused first, `refuse_local_disk`), and its new panes and tabs
    /// take their directory from the remote plyd, which knows each pane's.
    fn pane_cwd(&self) -> std::path::PathBuf {
        debug_assert!(self.remote.is_none(), "a local path for a remote pane");
        self.focused_pane
            .and_then(|p| self.panes.get(&p))
            .and_then(|t| t.cwd().map(std::path::PathBuf::from))
            .filter(|p| p.is_dir())
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| ".".into()))
    }

    /// ⌘-click: open an OSC 8 hyperlink, or a `path[:line]` token, under
    /// the cursor. Returns true if something was opened.
    fn open_target_at(&mut self, px: f32, py: f32) -> bool {
        let Some((pane, col, row)) = self.pane_relative_cell(px, py) else {
            return false;
        };
        let Some(t) = self.panes.get(&pane) else {
            return false;
        };
        if let Some(url) = t.link_at(row, col).map(|s| s.to_string()) {
            open_url(&url);
            return true;
        }
        // Whitespace-delimited token around the click.
        let (_, cols) = t.size();
        let line: Vec<String> = (0..cols)
            .map(|c| {
                t.cell(row, c)
                    .map(|c| {
                        if c.ch.is_empty() {
                            " ".to_string()
                        } else {
                            c.ch.clone()
                        }
                    })
                    .unwrap_or_else(|| " ".to_string())
            })
            .collect();
        let is_ws = |s: &str| s.trim().is_empty();
        let col = col as usize;
        if col >= line.len() || is_ws(&line[col]) {
            return false;
        }
        let mut a = col;
        while a > 0 && !is_ws(&line[a - 1]) {
            a -= 1;
        }
        let mut b = col;
        while b + 1 < line.len() && !is_ws(&line[b + 1]) {
            b += 1;
        }
        let token: String = line[a..=b].concat();
        let token = token
            .trim_matches(|c: char| matches!(c, '(' | ')' | '[' | ']' | ',' | ';' | '"' | '\''));
        if token.starts_with("http://") || token.starts_with("https://") {
            open_url(token);
            return true;
        }
        // path[:line[:col]]
        let mut parts = token.splitn(3, ':');
        let path = parts.next().unwrap_or("").to_string();
        let line_no = parts.next().and_then(|l| l.parse::<u64>().ok());
        if path.is_empty() {
            return false;
        }
        // The path is the remote pane's; whether it exists would be asked
        // of this machine's disk. Links above still open here.
        if self.remote.is_some() {
            return self.refuse_local_disk("open path");
        }
        let cwd = t.cwd().map(std::path::PathBuf::from);
        let resolved = if path.starts_with('/') {
            std::path::PathBuf::from(&path)
        } else if let Some(c) = cwd {
            c.join(&path)
        } else {
            std::path::PathBuf::from(&path)
        };
        if !resolved.exists() {
            return false;
        }
        if !t.at_prompt() {
            tracing::info!(%path, "not at a prompt; not opening in $EDITOR");
            return false;
        }
        let shown = resolved.to_string_lossy().into_owned();
        self.open_via_editor_at(&shown, line_no.unwrap_or(1));
        true
    }

    /// What is on screen right now: the zoomed pane alone, or the active
    /// window's tree laid out over the grid.
    fn current_layout(&self) -> Vec<(PaneId, ply_mux::Rect)> {
        let Some(tree) = self.tree.as_ref() else {
            return Vec::new();
        };
        let rect = ply_mux::Rect::new(0, 0, self.layout_cols, self.layout_rows);
        let mut v = match self.zoomed {
            Some(z) if ply_mux::leaves(tree).contains(&z) => vec![(z, rect)],
            _ => tree.layout(rect),
        };
        if self.floating_visible {
            v.extend(self.floats.iter().map(|(p, r)| (*p, clamp_float(*r, rect))));
        }
        v
    }

    /// Title bars of collapsed stack members (none when zoomed).
    fn stack_bars(&self) -> Vec<ply_mux::StackBar> {
        let Some(tree) = self.tree.as_ref() else {
            return Vec::new();
        };
        if self.zoomed.is_some() {
            return Vec::new();
        }
        let rect = ply_mux::Rect::new(0, 0, self.layout_cols, self.layout_rows);
        ply_mux::stack_bars(tree, rect)
    }

    /// The collapsed stack member whose title bar is under the cursor.
    fn stack_bar_hit(&self, px: f32, py: f32) -> Option<PaneId> {
        let (gcol, grow) = self.renderer.cell_at(px, py);
        // Floats sit on top of everything: a bar under a float isn't hit.
        if self.floating_visible
            && self.current_layout().iter().any(|(id, r)| {
                self.is_float(*id)
                    && gcol >= r.x
                    && gcol < r.x + r.w
                    && grow >= r.y
                    && grow < r.y + r.h
            })
        {
            return None;
        }
        self.stack_bars()
            .into_iter()
            .find(|b| gcol >= b.rect.x && gcol < b.rect.x + b.rect.w && grow == b.rect.y)
            .map(|b| b.pane)
    }

    fn is_float(&self, id: PaneId) -> bool {
        self.floating_visible && self.floats.iter().any(|(p, _)| *p == id)
    }

    /// Cell rect of a pane in the current layout.
    fn pane_rect(&self, id: PaneId) -> Option<ply_mux::Rect> {
        self.current_layout()
            .into_iter()
            .find(|(p, _)| *p == id)
            .map(|(_, r)| r)
    }

    /// The pane after the focused one in layout order (wrapping).
    fn next_pane_in_layout(&self) -> Option<PaneId> {
        let ids: Vec<PaneId> = self.current_layout().into_iter().map(|(p, _)| p).collect();
        let cur = self.focused_pane?;
        let idx = ids.iter().position(|p| *p == cur)?;
        ids.get((idx + 1) % ids.len()).copied()
    }

    /// ⌘p: open the file picker, reusing a walk from the last minute.
    fn open_file_picker(&mut self) {
        if self.refuse_local_disk("open file") {
            return;
        }
        let cwd = self.pane_cwd();
        if let Some((ccwd, at, items)) = &self.walk_cache
            && *ccwd == cwd
            && at.elapsed() < WALK_REUSE
        {
            self.mode = Mode::Finder(FinderState::new_files(cwd, items.clone()));
            self.blink_anchor = Instant::now();
            return;
        }
        let mut fs = FinderState::new_files(cwd.clone(), Arc::new(Vec::new()));
        fs.pending = true;
        self.mode = Mode::Finder(fs);
        self.blink_anchor = Instant::now();
        let proxy = self.proxy.clone();
        let worker_cwd = cwd.clone();
        std::thread::Builder::new()
            .name("ply-walker".into())
            .spawn(move || {
                const MAX: usize = 50_000;
                let mut items = ply_finder::walk_files(&worker_cwd);
                let truncated = items.len() > MAX;
                if truncated {
                    items.truncate(MAX);
                }
                let _ = proxy.send_event(UserEvent::FilesScanned {
                    cwd: worker_cwd,
                    items,
                    truncated,
                });
            })
            .ok();
    }

    /// Key-binding dispatch for terminal mode. Returns true if the event
    /// was consumed (bound, or swallowed by an active key mode).
    fn dispatch_keymap(&mut self, event: &winit::event::KeyEvent) -> bool {
        let Some(chord) = KeyChord::from_event(event, self.mods) else {
            return false;
        };
        let actions: Option<Vec<Action>> = self
            .keymap
            .lookup(self.key_mode.as_deref(), &chord)
            .map(|a| a.to_vec());
        match actions {
            Some(acts) => {
                for a in acts {
                    if let Some(err) = self.run_action(a) {
                        tracing::info!(%err, "action");
                    }
                    // The sidebar asked a question, opened an edit field
                    // or closed a tab: the group stays for the next key,
                    // so the binding's trailing "normal" doesn't run.
                    if std::mem::take(&mut self.sidebar_hold) {
                        break;
                    }
                }
                true
            }
            None => match &self.key_mode {
                // In a mode, unbound keys don't reach the shell.
                Some(m) => !self.keymap.is_passthrough(m),
                None => false,
            },
        }
    }

    /// Every key press goes through here so the which-key sheet follows
    /// the prefix: a key that moves to another level re-arms it (an open
    /// sheet just changes content), one that resolves the prefix closes
    /// it, and the built-in modes that need their title visible at once
    /// pin it.
    fn handle_key(&mut self, event: winit::event::KeyEvent) {
        use winit::keyboard::{Key as WKey, NamedKey};

        // A key with ⌘ down is a chord, not a held ⌘: whatever it does,
        // releasing ⌘ afterwards should not close the sheet.
        self.super_solo = false;
        self.last_key_at = Some(Instant::now());
        if self.key_probe.is_some() {
            self.probe_key(&event);
            return;
        }
        if self.which_key.pinned()
            && matches!(self.mode, Mode::Terminal)
            && self.key_mode.is_none()
            && matches!(event.logical_key, WKey::Named(NamedKey::Escape))
        {
            self.which_key.clear();
            self.window.request_redraw();
            self.maybe_open_clipboard_prompt();
            return;
        }
        // Esc takes the newest toast down when nothing of Ply's own wants
        // it, and is not typed: the pane may be Claude Code, where Esc
        // stops the work. One press, one toast (`dismiss_newest`).
        if self.toasts.showing() && self.esc_dismisses_toasts(&event) {
            self.toasts.dismiss_newest();
            self.window.request_redraw();
            return;
        }
        // Tab / ⇧Tab turn the hint's page and `?` opens the full list,
        // where the level leaves those keys free. Turning a page shows
        // the hint if its clock hadn't yet, and holds it.
        if let Some(k) = self.hint_key(&event) {
            match k {
                HintKey::Help => self.open_help_here(),
                HintKey::Next | HintKey::Prev => {
                    if self.which_key.visible() {
                        self.turn_hint(k == HintKey::Next);
                    }
                    self.which_key.pin();
                }
            }
            self.window.request_redraw();
            return;
        }
        let before = self.which_key_level();
        if !self.sidebar_key(&event) {
            self.handle_key_inner(event);
        }
        // Whatever the key did to the peek, plyd hears which pane it
        // shows now.
        self.sync_peek();
        self.sync_sidebar();
        let after = self.which_key_level();
        if after != before {
            self.hint_page = (None, 0);
        }
        match after {
            WkLevel::Top | WkLevel::None => self.which_key.clear(),
            WkLevel::Search | WkLevel::Confirm => {
                if after != before {
                    self.which_key.pin();
                }
            }
            // A sticky key mode (resize, move) keeps its sheet up until
            // Esc: the keys repeat and the sheet is what says so.
            WkLevel::Mode(_) => {
                if after != before {
                    self.which_key.arm(Instant::now());
                }
            }
            // Copy mode shows its keys once, on entry; the first move
            // takes the sheet down again, or it would sit over the rows
            // the cursor is heading for.
            WkLevel::Copy => {
                if after != before {
                    self.which_key.arm(Instant::now());
                } else {
                    self.which_key.clear();
                }
            }
        }
        // A query that arrived mid-palette, mid-chord or under another
        // question gets its prompt once the user is back at the terminal.
        self.maybe_open_clipboard_prompt();
    }

    /// Is this key a plain Esc that only the toasts would take
    /// (`toast::esc_dismisses`)?
    fn esc_dismisses_toasts(&self, event: &winit::event::KeyEvent) -> bool {
        use winit::keyboard::{Key as WKey, NamedKey};
        let plain_esc =
            matches!(event.logical_key, WKey::Named(NamedKey::Escape)) && self.mods.is_empty();
        crate::toast::esc_dismisses(crate::toast::EscContext {
            plain_esc,
            at_terminal: matches!(self.mode, Mode::Terminal),
            key_group: self.key_mode.is_some(),
            hint_held: self.which_key.pinned(),
            bound: plain_esc
                && KeyChord::from_event(event, self.mods)
                    .is_some_and(|c| self.keymap.lookup(None, &c).is_some()),
            toasts_showing: self.toasts.showing(),
        })
    }

    /// `probe keys`: say what this key would do — a Ply binding, or the
    /// bytes the focused pane would get, in its encoding — and send
    /// nothing. Esc ends the probe; so do `MAX_KEYS` keys. Not logged.
    fn probe_key(&mut self, event: &winit::event::KeyEvent) {
        use winit::keyboard::{Key as WKey, NamedKey};
        let now = Instant::now();
        if matches!(event.logical_key, WKey::Named(NamedKey::Escape)) && self.mods.is_empty() {
            self.key_probe = None;
            self.notice = Some(("key probe ended".into(), Some(now + NOTICE_TTL)));
            self.window.request_redraw();
            return;
        }
        let enc = self.focused_key_encoding();
        let logical = crate::input_map::logical_key(event, self.mods);
        // What `handle_key_inner` would do with it in the terminal: the
        // copy / paste chords and the keymap first, then the encoder.
        let binding = if is_copy_chord(event, self.mods) {
            Some("copy".to_string())
        } else if is_paste_chord(event, self.mods) {
            Some("paste".to_string())
        } else {
            KeyChord::from_event(event, self.mods).and_then(|chord| {
                self.keymap
                    .lookup(self.key_mode.as_deref(), &chord)
                    .map(|acts| {
                        acts.iter()
                            .map(|a| a.label())
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
            })
        };
        let outcome = match binding {
            Some(label) => crate::key_probe::Outcome::Binding(label),
            None => match crate::input_map::translate_logical(&logical, self.mods, enc) {
                Some(bytes) => crate::key_probe::Outcome::Bytes(bytes),
                None => crate::key_probe::Outcome::Nothing,
            },
        };
        let line = crate::key_probe::line(&logical, self.mods, &outcome, enc);
        let Some(probe) = self.key_probe.as_mut() else {
            return;
        };
        let done = probe.record(now, line);
        let band = probe.band();
        if done {
            self.key_probe = None;
            self.notice = Some((
                format!("{band}   (probe ended)"),
                Some(now + NOTICE_TTL * 3),
            ));
        } else {
            self.notice = Some((band, Some(probe.deadline())));
        }
        self.window.request_redraw();
    }

    /// Reply to an OSC 52 query: the clipboard if `allow`, otherwise an
    /// empty one, which is what a terminal without OSC 52 reads looks
    /// like. Always a reply, so the program that asked never hangs.
    fn answer_clipboard_query(&mut self, pane: PaneId, selection: &str, allow: bool) {
        let text = if allow {
            self.clipboard
                .as_mut()
                .and_then(|cb| cb.get_text().ok())
                .unwrap_or_default()
        } else {
            String::new()
        };
        let reply = crate::osc52::query_reply(selection, &text);
        let _ = self
            .commands
            .send(reply_msg(self.current_session.as_ref(), pane, reply));
    }

    /// Put the clipboard prompt up if a query is waiting on it and the
    /// window is free to ask: not over the palette, a finder, another
    /// question, or a ⌘ group waiting for its letter, which would eat
    /// the key. Called again after every key, so a deferred one follows.
    fn maybe_open_clipboard_prompt(&mut self) {
        if self.osc52_gate.asker().is_none()
            || !matches!(self.mode, Mode::Terminal)
            || self.key_mode.is_some()
        {
            return;
        }
        self.mode = Mode::Confirm(ConfirmAction::ClipboardRead {
            opened: Instant::now(),
        });
        self.which_key.pin();
        self.window.request_redraw();
    }

    /// Take the clipboard prompt down once nobody is waiting on it (the
    /// asking panes closed, or the session changed under it).
    fn close_stale_clipboard_prompt(&mut self) {
        if matches!(
            self.mode,
            Mode::Confirm(ConfirmAction::ClipboardRead { .. })
        ) && self.osc52_gate.asker().is_none()
        {
            self.mode = Mode::Terminal;
            self.which_key.clear();
            self.window.request_redraw();
        }
    }

    fn peeking(&self) -> bool {
        matches!(self.mode, Mode::Peek(_))
    }

    /// Open the peek: on `pane`, or on its picker.
    fn open_peek(&mut self, pane: Option<PaneId>) {
        use crate::peek::{Peek, Picker, View};
        // Fresh programs and directories for the rows and the title.
        let _ = self.commands.send(ClientMsg::ListSessions);
        self.mode = Mode::Peek(match pane {
            Some(p) => Peek::Show(View::new(p)),
            None => Peek::Pick(Picker::default()),
        });
        self.sync_peek();
    }

    /// Close the peek, if it is open; nothing of it is kept.
    fn close_peek(&mut self) {
        if self.peeking() {
            self.mode = Mode::Terminal;
        }
        self.sync_peek();
    }

    /// Tell plyd which pane the peek shows, when that changed: a focused
    /// window's peek counts as looking at it (its mark clears, its
    /// notices are held back as for a pane on screen).
    fn sync_peek(&mut self) {
        let showing = match &self.mode {
            Mode::Peek(p) => p.pane(),
            _ => None,
        };
        if showing != self.peek_told {
            self.peek_told = showing;
            let _ = self.commands.send(ClientMsg::Peek { pane: showing });
        }
    }

    /// The send field's line: to the peeked pane alone, by name, never
    /// `SendInput` (which a synchronized tab copies into every pane of
    /// the focused one). Its `Ack` or `Error` is the peek's.
    fn peek_send(&mut self, pane: PaneId, bytes: Vec<u8>) {
        let Some(session) = self.current_session.clone() else {
            return;
        };
        self.peek_waiting += 1;
        let _ = self.commands.send(peek_send_msg(session, pane, bytes));
    }

    /// The session's panes the peek offers, best first (`peek::order`):
    /// every tab's, never the focused one.
    fn peek_candidates(&self) -> Vec<crate::peek::Candidate> {
        let info = self
            .sessions
            .iter()
            .find(|s| Some(s.name.as_str()) == self.current_session.as_deref());
        let summary = |p: PaneId| info.and_then(|s| s.panes.iter().find(|x| x.id == p));
        let mut v = Vec::new();
        for (tab, w) in self.windows.iter().enumerate() {
            let tab_name = peek_tab_name(tab, &w.name);
            for pane in crate::marks::tab_panes(w) {
                let Some(term) = self.panes.get(&pane) else {
                    continue;
                };
                let s = summary(pane);
                let label = self
                    .pane_names
                    .get(&pane)
                    .cloned()
                    .or_else(|| s.map(|s| s.name.clone()))
                    .filter(|n| !n.is_empty());
                let cwd = s
                    .map(|s| s.cwd.clone())
                    .filter(|c| !c.is_empty())
                    .or_else(|| term.cwd().map(str::to_string))
                    .unwrap_or_default();
                v.push(crate::peek::Candidate {
                    pane,
                    tab,
                    tab_name: tab_name.clone(),
                    process: s.map(|s| s.process.clone()).unwrap_or_default(),
                    title: label.unwrap_or_else(|| term.title().to_string()),
                    cwd: home_short(&cwd),
                    mark: self
                        .marks
                        .get(&pane)
                        .copied()
                        .filter(|_| self.notify.enabled),
                    marked_at: self.mark_at.get(&pane).copied(),
                    active_at: self.pane_active.get(&pane).copied(),
                });
            }
        }
        crate::peek::order(v, self.focused_pane)
    }

    /// The crop the peek shows of its pane, if it shows one.
    fn peek_crop(&self, peek: &crate::peek::Peek) -> Option<crate::peek::Crop> {
        let crate::peek::Peek::Show(v) = peek else {
            return None;
        };
        let term = self.panes.get(&v.pane)?;
        Some(peek_geometry(term, v, self.renderer.grid_size()).1)
    }

    /// The question on a `Mode::Confirm` sheet's title row.
    fn confirm_title(&self, action: ConfirmAction) -> String {
        match action {
            ConfirmAction::ClearAllSessions => {
                "clear ALL sessions on the server? this kills every shell.".to_string()
            }
            ConfirmAction::ClipboardRead { .. } => {
                let who = match self.osc52_gate.asker() {
                    Some(pane) => {
                        let summary = self
                            .sessions
                            .iter()
                            .find(|s| Some(s.name.as_str()) == self.current_session.as_deref())
                            .and_then(|s| s.panes.iter().find(|p| p.id == pane));
                        pane_identity(
                            pane,
                            self.pane_names.get(&pane).map(|s| s.as_str()),
                            summary,
                            self.panes.get(&pane).map(|t| t.title()),
                        )
                    }
                    None => "a pane".to_string(),
                };
                format!("{who} wants to read your clipboard. allow for this session?")
            }
        }
    }

    /// Open, refresh or close the tab sidebar to match where the keys
    /// are: open while a ⌘t / ⌘s group is (with `tab_bar = "sidebar"`),
    /// its rows following the session list and the layout. Opening asks
    /// the daemon for a fresh session list; the cached one may predate
    /// another window's new tab.
    fn sync_sidebar(&mut self) {
        let want = sidebar_group(
            self.renderer.tab_bar(),
            self.sidebar_pinned,
            matches!(self.mode, Mode::Terminal),
            self.key_mode.as_deref(),
        );
        let Some(group) = want else {
            self.sidebar = None;
            self.sidebar_pinned = false;
            self.sidebar_search = false;
            // What the hosts said goes with the picker; an answer still
            // on its way is dropped when it lands (another opening).
            self.remote_listing = None;
            return;
        };
        // ⌘o asks each `[remote] hosts` entry once per opening; ⌘s and
        // ⌘t, which open the same tree as a list of this plyd's, don't.
        if self.sidebar.as_ref().is_none_or(|sb| sb.group() != group) {
            self.remote_listing = None;
        }
        if self.sidebar_search && self.remote_listing.is_none() {
            self.start_remote_listing();
        }
        let names: Vec<String> = self.windows.iter().map(|w| w.name.clone()).collect();
        let mut rows = crate::sidebar::build_rows(
            &self.sessions,
            self.current_session.as_deref(),
            &names,
            self.active_window,
        );
        if self.notify.enabled {
            let live: Vec<Vec<PaneId>> = self.windows.iter().map(crate::marks::tab_panes).collect();
            crate::sidebar::mark_rows(
                &mut rows,
                &self.sessions,
                self.current_session.as_deref(),
                &live,
                &self.marks,
            );
        }
        if let Some(l) = &self.remote_listing {
            rows.extend(l.rows());
        }
        let sb = match self.sidebar.as_mut() {
            Some(sb) if sb.group() == group => {
                sb.set_rows(rows, &mut self.finder_matcher);
                sb
            }
            _ => {
                let _ = self.commands.send(ClientMsg::ListSessions);
                self.sidebar
                    .insert(Sidebar::new(group, rows, &mut self.finder_matcher))
            }
        };
        if std::mem::take(&mut self.sidebar_search) {
            sb.search(&mut self.finder_matcher);
        }
    }

    /// ⌘o just opened: ask each `[remote] hosts` entry for its sessions,
    /// each on a thread of its own within `REMOTE_LIST_WITHIN`, through
    /// the bridge. Only the config's hosts — never `~/.ssh/config`'s,
    /// which would be an ssh to every machine the user ever named. No
    /// hosts, no threads.
    fn start_remote_listing(&mut self) {
        let cfg = ply_config::load(&self.config_path);
        if cfg.remote.hosts.is_empty() {
            return;
        }
        self.remote_openings += 1;
        let opening = self.remote_openings;
        let listing = crate::sidebar::RemoteListing::new(opening, cfg.remote.hosts.keys().cloned());
        for name in listing.names() {
            let host = name.to_string();
            let proxy = self.proxy.clone();
            let told = move |heard| {
                let _ = proxy.send_event(UserEvent::RemoteListed {
                    opening,
                    host,
                    heard,
                });
            };
            match crate::remote::resolve(name, &cfg.remote) {
                Ok(h) => {
                    let ssh = crate::client::Ssh::new(h);
                    let within = crate::client::REMOTE_LIST_WITHIN;
                    let told = move |l| told(crate::sidebar::Heard::of(l));
                    if let Err(e) = crate::client::spawn_list(ssh, within, told) {
                        tracing::warn!(%e, "can't ask a remote host for its sessions");
                    }
                }
                Err(why) => told(crate::sidebar::Heard::Unreachable(why)),
            }
        }
        self.remote_listing = Some(listing);
    }

    /// A host answered ⌘o: kept if it is this opening's. Whether the
    /// rows changed.
    fn remote_heard(&mut self, opening: u64, host: &str, heard: crate::sidebar::Heard) -> bool {
        self.remote_listing
            .as_mut()
            .is_some_and(|l| l.heard(opening, host, heard))
    }

    /// Give a key to the open sidebar first. Returns whether it took it;
    /// a key it passes goes to the keymap as before. A key it takes puts
    /// the sidebar on screen at once, without the which-key delay.
    fn sidebar_key(&mut self, event: &winit::event::KeyEvent) -> bool {
        use crate::sidebar::Key;
        use winit::keyboard::{Key as WKey, NamedKey};
        let Some(confirming) = self.sidebar.as_ref().map(|sb| sb.confirming()) else {
            return false;
        };
        if !matches!(self.mode, Mode::Terminal) {
            return false;
        }
        // A modifier on its own is no key: the one held for the next
        // key must not answer the delete question.
        if let WKey::Named(
            NamedKey::Shift
            | NamedKey::Control
            | NamedKey::Alt
            | NamedKey::AltGraph
            | NamedKey::Super
            | NamedKey::Meta
            | NamedKey::Hyper
            | NamedKey::Fn
            | NamedKey::CapsLock,
        ) = &event.logical_key
        {
            return false;
        }
        // A chord with ⌘ or Ctrl is never the sidebar's, except as the
        // "no" to the delete question, which any other key is.
        let key = if self.mods.super_key() || self.mods.control_key() {
            Key::Other
        } else {
            match &event.logical_key {
                WKey::Named(NamedKey::ArrowUp) => Key::Up,
                WKey::Named(NamedKey::ArrowDown) => Key::Down,
                WKey::Named(NamedKey::Enter) => Key::Enter,
                WKey::Named(NamedKey::Escape) => Key::Esc,
                WKey::Named(NamedKey::Backspace) => Key::Backspace,
                WKey::Named(NamedKey::Delete) => Key::Delete,
                WKey::Named(NamedKey::Space) => Key::Char(' '),
                WKey::Character(s) => match s.chars().next() {
                    Some(c) if !c.is_control() && s.chars().count() == 1 => Key::Char(c),
                    _ => Key::Other,
                },
                _ => Key::Other,
            }
        };
        // The edit field takes every key: Enter and Esc are the sidebar's,
        // the rest edit as every one-line field does (`edit_line`).
        if self.sidebar.as_ref().is_some_and(|sb| sb.renaming())
            && !matches!(key, Key::Enter | Key::Esc)
        {
            let mods = self.mods;
            if let Some(sb) = self.sidebar.as_mut() {
                sb.edit_with(|text, cursor| {
                    edit_line(text, cursor, &event.logical_key, mods) == LineEdit::Changed
                });
            }
            self.which_key.pin();
            self.window.request_redraw();
            return true;
        }
        if key == Key::Other && !confirming {
            return false;
        }
        let bound = KeyChord::from_event(event, self.mods)
            .is_some_and(|c| self.keymap.lookup(self.key_mode.as_deref(), &c).is_some());
        let Some(sb) = self.sidebar.as_mut() else {
            return false;
        };
        let outcome = sb.key(key, bound, &mut self.finder_matcher);
        self.apply_sidebar_outcome(outcome)
    }

    /// Carry out what the sidebar decided. Returns whether the key was
    /// taken (anything but `Pass`).
    fn apply_sidebar_outcome(&mut self, outcome: crate::sidebar::Outcome) -> bool {
        use crate::sidebar::Outcome;
        if let Some(msg) = sidebar_msg(&outcome) {
            let _ = self.commands.send(msg);
        }
        match outcome {
            Outcome::Pass => false,
            Outcome::Jump(t) => {
                // The window's own session needs only the tab (and none
                // when it is the one you are on: ⌘t Enter at speed);
                // another is an attach first.
                let mine = self.current_session.as_deref() == Some(t.session.as_str());
                if !mine {
                    let (cols, rows) = self.renderer.grid_size();
                    let _ = self.commands.send(ClientMsg::Attach {
                        session: t.session,
                        cols,
                        rows,
                    });
                }
                if let Some(index) = t.tab.filter(|&i| !mine || i != self.active_window) {
                    let _ = self.commands.send(ClientMsg::FocusWindow { index });
                }
                self.key_mode = None;
                self.window.request_redraw();
                true
            }
            // Another computer's session: a new window on it, and this
            // one leaves the picker as a jump would.
            Outcome::OpenRemote { host, session } => {
                let said = self.open_remote("remote", &host, session.as_deref());
                self.notice = Some((said, Some(Instant::now() + NOTICE_TTL)));
                self.key_mode = None;
                self.window.request_redraw();
                true
            }
            // Sent above. The sidebar stays up (a deleted session's row
            // goes with plyd's `SessionDeleted`, a closed tab's with the
            // new layout or list), on screen at once.
            Outcome::Handled
            | Outcome::Delete(_)
            | Outcome::Close(_)
            | Outcome::RenameTab(..)
            | Outcome::RenameSession { .. }
            | Outcome::Move { .. } => {
                if !matches!(outcome, Outcome::Handled) {
                    // Another session's tabs live in the list, not the
                    // layout: ask for it now rather than at the next poll.
                    let _ = self.commands.send(ClientMsg::ListSessions);
                }
                self.which_key.pin();
                self.window.request_redraw();
                true
            }
        }
    }

    /// The keys the sidebar's foot names, as this group binds them: the
    /// group's own key for each tab action, else the sidebar's letter
    /// where the group leaves it free.
    fn sidebar_foot_keys(&self, mode: &str) -> crate::sidebar::FootKeys {
        let km = &self.keymap;
        let bound = |a: &dyn Fn(&Action) -> bool| km.key_for(Some(mode), a);
        let free = |c: &str| (!self.group_binds(c)).then(|| c.to_string());
        let moves = bound(&|a| *a == Action::MoveTab(PDir::Left))
            .zip(bound(&|a| *a == Action::MoveTab(PDir::Right)))
            .map(|(l, r)| format!("{l} {r}"));
        crate::sidebar::FootKeys {
            close: bound(&|a| *a == Action::CloseTab)
                .or_else(|| free("x"))
                .unwrap_or_else(|| "Backspace".to_string()),
            rename: bound(&|a| *a == Action::RenameTab).or_else(|| free("r")),
            moves,
            new_tab: bound(&|a| *a == Action::NewTab),
            go_tab: bound(&|a| *a == Action::GoToTab(1)).map(|_| "1-9".to_string()),
            search: !self.group_binds("/"),
        }
    }

    /// Whether the group's keymap binds `chord` (`"j"`, `"down"`): the
    /// sidebar leaves those keys to it, and its footer says so.
    fn group_binds(&self, chord: &str) -> bool {
        KeyChord::parse(chord)
            .is_some_and(|c| self.keymap.lookup(self.key_mode.as_deref(), &c).is_some())
    }

    /// Where the which-key sheet would look for its content right now.
    fn which_key_level(&self) -> WkLevel {
        match &self.mode {
            Mode::Terminal => match &self.key_mode {
                Some(m) => WkLevel::Mode(m.clone()),
                None => WkLevel::Top,
            },
            Mode::Copy(_) => WkLevel::Copy,
            Mode::Search(_) => WkLevel::Search,
            Mode::Confirm(_) => WkLevel::Confirm,
            _ => WkLevel::None,
        }
    }

    /// What the key hint says about where the keys are now: the keymap's
    /// level, or a built-in mode's table.
    fn hint_level(&self) -> Option<crate::hint::Level> {
        use crate::hint::{builtin_level, keymap_level};
        Some(match &self.mode {
            Mode::Terminal => keymap_level(
                &self.keymap,
                self.key_mode.as_deref(),
                self.which_key.pinned(),
            ),
            Mode::Copy(_) => builtin_level(
                &crate::help::COPY_MODE,
                "copy mode".into(),
                None,
                crate::hint::COPY_FOOTER,
                true,
            ),
            Mode::Search(st) => {
                let count = match st.current {
                    Some(i) => format!("({}/{})", i + 1, st.matches.len()),
                    None if st.query.is_empty() => String::new(),
                    None => "(no matches)".into(),
                };
                let title = format!("search: {}  {count}", st.query);
                let short = format!("search {count}");
                // `?` and every other character is the query here.
                builtin_level(
                    &crate::help::SEARCH_MODE,
                    title.trim_end().to_string(),
                    Some(short.trim_end().to_string()),
                    "Esc close",
                    false,
                )
            }
            Mode::Confirm(action) => {
                let (table, short, footer) = match action {
                    ConfirmAction::ClearAllSessions => (
                        &crate::help::CONFIRM_CLEAR,
                        "clear ALL sessions?",
                        "Esc cancel",
                    ),
                    ConfirmAction::ClipboardRead { .. } => (
                        &crate::help::CONFIRM_CLIPBOARD,
                        "clipboard read?",
                        "Esc deny",
                    ),
                };
                // A question is answered, not looked up: no `?`.
                builtin_level(
                    table,
                    self.confirm_title(*action),
                    Some(short.into()),
                    footer,
                    false,
                )
            }
            _ => return None,
        })
    }

    fn hint_pages(&self) -> Vec<crate::hint::Page> {
        self.hint_level()
            .map(|l| crate::hint::pages(&l, self.renderer.hint_cols()))
            .unwrap_or_default()
    }

    /// The page shown of `n`: the one turned to, if it was turned on this
    /// level, else the first.
    fn hint_index(&self, n: usize) -> usize {
        match &self.hint_page {
            (Some(at), i) if *at == self.which_key_level() && n > 0 => i % n,
            _ => 0,
        }
    }

    /// The hint's row this frame.
    fn hint_row(&self) -> Option<crate::hint::Page> {
        let mut pages = self.hint_pages();
        if pages.is_empty() {
            return None;
        }
        let i = self.hint_index(pages.len());
        Some(pages.swap_remove(i))
    }

    fn turn_hint(&mut self, forward: bool) {
        let n = self.hint_pages().len().max(1);
        let i = self.hint_index(n);
        let next = if forward {
            (i + 1) % n
        } else {
            (i + n - 1) % n
        };
        self.hint_page = (Some(self.which_key_level()), next);
    }

    /// The keys the hint takes for itself: `Tab` / `⇧Tab` turn its page,
    /// `?` opens the full list on this level's keys. Only where they mean
    /// nothing else: a key mode that leaves them free (`hint::mode_paging`),
    /// the ⌘ level once the hint is pinned (⌘ let go, so plain keys would
    /// otherwise go to the shell — while ⌘ is held ⌘Tab is the app
    /// switcher and ⌘. turns the page), and the built-in modes, which
    /// take neither (the search types `?`; a confirm wants an answer).
    fn hint_key(&self, event: &winit::event::KeyEvent) -> Option<HintKey> {
        let chord = KeyChord::from_event(event, self.mods)?;
        let tab = KeyChord::parse("tab")?;
        let back = KeyChord::parse("shift+tab")?;
        let ask = KeyChord::parse("?")?;
        let (next, prev, help) = match &self.mode {
            Mode::Terminal => match self.key_mode.as_deref() {
                // The tabs / sessions sidebar has its own keys.
                Some(_) if self.sidebar.is_some() => return None,
                Some(m) => {
                    let (next, prev) = crate::hint::mode_paging(&self.keymap, m);
                    (next, prev, crate::hint::mode_help_key(&self.keymap, m))
                }
                None if self.which_key.pinned() => (Some(tab), Some(back), Some(ask)),
                None => return None,
            },
            Mode::Copy(_) => (Some(tab), Some(back), Some(ask)),
            Mode::Search(_) | Mode::Confirm(_) => (Some(tab), Some(back), None),
            _ => return None,
        };
        if Some(chord) == next {
            Some(HintKey::Next)
        } else if Some(chord) == prev {
            Some(HintKey::Prev)
        } else if Some(chord) == help {
            Some(HintKey::Help)
        } else {
            None
        }
    }

    /// `?` from a level: the full key list, its filter empty, opened on
    /// this level's own group (Kludge's "Here") — copy mode's keys from
    /// copy mode, `go`'s from ⌘g. The level is left, as any key that
    /// does something leaves it.
    fn open_help_here(&mut self) {
        let group = match self.which_key_level() {
            WkLevel::Mode(m) => Some(m),
            WkLevel::Copy => Some(crate::help::COPY_MODE.name.to_string()),
            WkLevel::Search => Some(crate::help::SEARCH_MODE.name.to_string()),
            _ => None,
        };
        let help = crate::help::build(&self.keymap);
        let category = crate::help::scope(&help, group.as_deref());
        self.key_mode = None;
        self.which_key.clear();
        self.hint_page = (None, 0);
        self.mode = Mode::Help {
            query: String::new(),
            scroll: 0,
            category,
            cursor: 0,
        };
    }

    fn handle_key_inner(&mut self, event: winit::event::KeyEvent) {
        use winit::keyboard::{Key as WKey, NamedKey};

        match std::mem::replace(&mut self.mode, Mode::Terminal) {
            Mode::Terminal => {
                if is_copy_chord(&event, self.mods) {
                    self.copy_selection_to_clipboard();
                    return;
                }
                if is_paste_chord(&event, self.mods) {
                    self.paste_from_clipboard();
                    return;
                }
                if self.dispatch_keymap(&event) {
                    self.window.request_redraw();
                    return;
                }
                let enc = self.focused_key_encoding();
                if let Some(bytes) = translate_key(&event, self.mods, enc) {
                    if let Some(pane) = self.focused_pane {
                        if latency_trace() {
                            tracing::info!(
                                t_us = Instant::now().elapsed().as_micros() as u64,
                                bytes = bytes.len(),
                                "tx input"
                            );
                            self.last_input_at = Some(Instant::now());
                        }
                        let _ = self.commands.send(ClientMsg::SendInput { pane, bytes });
                        // Snap any scrollback view back to live — the user is
                        // actively interacting and expects to see the prompt.
                        if let Some(p) = self.panes.get_mut(&pane) {
                            p.snap_to_bottom();
                        }
                    }
                    self.blink_anchor = Instant::now();
                    if self.selection.is_some() {
                        self.selection = None;
                        self.window.request_redraw();
                    }
                }
            }

            Mode::Copy(mut cs) => {
                let Some(pane_id) = self.focused_pane else {
                    self.mode = Mode::Terminal;
                    self.window.request_redraw();
                    return;
                };
                let rows = self.panes.get(&pane_id).map(|t| t.size().0).unwrap_or(1);
                let ctrl = self.mods.control_key();
                // With Ctrl held macOS can report a control character;
                // the bare key is what `ctrl+v` / `ctrl+u` name.
                let key = if ctrl {
                    event.key_without_modifiers()
                } else {
                    event.logical_key.clone()
                };
                // Every key goes through one table, selection or not: a
                // motion moves the cursor, and with a selection up the
                // cursor is the end that moves.
                let outcome = match (copy_key(&key, ctrl, rows), self.panes.get_mut(&pane_id)) {
                    (Some(k), Some(t)) => cs.key(t, k),
                    _ => CopyOutcome::Stay,
                };
                let mut exit = false;
                let mut stage_diff = false;
                let mut stage_trash = false;
                match outcome {
                    CopyOutcome::Stay => {}
                    CopyOutcome::Leave => exit = true,
                    CopyOutcome::Yank(text) => {
                        self.copy_text_to_clipboard(text);
                        exit = true;
                    }
                    // Stage a file path for `delta`. Uses the visual
                    // selection if there is one, otherwise grabs the
                    // whitespace-delimited word under the cursor (so you
                    // can just point and press, no `v…motion` dance
                    // required for a path).
                    CopyOutcome::StageDiff => stage_diff = true,
                    // Trash the file path at the cursor (or selection) via
                    // `gtrash put`. Fires immediately, exits copy mode.
                    CopyOutcome::Trash => stage_trash = true,
                    // Cancel a diff stage when the user picked the wrong
                    // first file. Clears the pending list and drops the
                    // visual marker in the title strip.
                    CopyOutcome::CancelDiff => self.pending_diff_files.clear(),
                }
                // Shell-quote a path for safe injection — wraps in single
                // quotes and escapes embedded single quotes as `'\''`.
                let shell_quote = |p: &str| format!("'{}'", p.replace('\'', r"'\''"));
                // Extract the staged text — visual selection if there is
                // one, otherwise the whitespace-delimited word under the
                // cursor. Returns None if neither yields a non-empty path.
                let staged_text = |cs: &CopyState, parser: &ply_term::Term| -> Option<String> {
                    if let Some(t) = cs.selection_text(parser) {
                        let t = t.trim().to_string();
                        if !t.is_empty() {
                            return Some(t);
                        }
                    }
                    let (col, row) = cs.view_cursor(parser)?;
                    word_at_cursor(parser, row, col)
                };
                if stage_diff {
                    if let Some(parser) = self.panes.get(&pane_id)
                        && let Some(text) = staged_text(&cs, parser)
                    {
                        self.pending_diff_files.push(text);
                    }
                    if self.pending_diff_files.len() >= 2 {
                        let f1 = self.pending_diff_files.remove(0);
                        let f2 = self.pending_diff_files.remove(0);
                        self.pending_diff_files.clear();
                        // A viewer pane beside this one (delta side by side
                        // when installed, else bat / less) — nothing is
                        // typed into the shell, so it works mid-TUI too.
                        self.open_diff_pane(pane_id, &[f1, f2]);
                        // Drop selection + exit copy mode; the user is back
                        // in normal terminal flow with the diff scrolling in.
                        self.selection = None;
                        exit = true;
                    } else {
                        // Clear visual selection but keep cursor parked so
                        // the user can navigate to the second file without
                        // re-entering copy mode.
                        cs.anchor = None;
                    }
                }
                if stage_trash
                    && let Some(parser) = self.panes.get(&pane_id)
                    && let Some(text) = staged_text(&cs, parser)
                {
                    let cmd = format!("gtrash put {}\r", shell_quote(&text));
                    self.type_command(pane_id, "gtrash", cmd);
                    self.selection = None;
                    exit = true;
                }
                if exit {
                    // Leaving copy mode goes back to the live screen, the
                    // way typing into the pane does.
                    self.selection = None;
                    if let Some(t) = self.panes.get_mut(&pane_id) {
                        t.snap_to_bottom();
                    }
                    self.mode = Mode::Terminal;
                } else {
                    self.selection = self.panes.get(&pane_id).and_then(|t| cs.view_selection(t));
                    self.mode = Mode::Copy(cs);
                }
                self.blink_anchor = Instant::now();
                self.window.request_redraw();
            }

            Mode::Peek(mut peek) => {
                let key = if is_paste_chord(&event, self.mods) {
                    match self.clipboard.as_mut().map(|cb| cb.get_text()) {
                        Some(Ok(text)) => crate::peek::Key::Paste(text),
                        _ => crate::peek::Key::Other,
                    }
                } else {
                    peek_key(&event.logical_key, self.mods)
                };
                let ordered = self.peek_candidates();
                let limits = self.peek_crop(&peek).map(|c| c.limits).unwrap_or_default();
                match crate::peek::key(&mut peek, key, &ordered, limits) {
                    crate::peek::Outcome::Close => {
                        self.mode = Mode::Terminal;
                    }
                    crate::peek::Outcome::Go(pane) => {
                        // Its tab and its focus, on this window's own
                        // connection, as a click on its tab would.
                        let _ = self.commands.send(ClientMsg::FocusPane { pane });
                        self.mode = Mode::Terminal;
                    }
                    crate::peek::Outcome::Send { pane, bytes } => {
                        self.mode = Mode::Peek(peek);
                        self.peek_send(pane, bytes);
                    }
                    crate::peek::Outcome::Show(_) | crate::peek::Outcome::Stay => {
                        self.mode = Mode::Peek(peek);
                    }
                }
                self.blink_anchor = Instant::now();
                self.window.request_redraw();
            }

            Mode::Rename {
                target,
                mut input,
                mut cursor,
                mut error,
            } => {
                let mut done = false;
                match &event.logical_key {
                    WKey::Named(NamedKey::Escape) => done = true,
                    WKey::Named(NamedKey::Enter) => match self.commit_rename(&target, &input) {
                        Ok(()) => done = true,
                        Err(e) => error = Some(e),
                    },
                    key => {
                        if edit_line(&mut input, &mut cursor, key, self.mods) != LineEdit::Ignored {
                            error = None;
                        }
                    }
                }
                self.mode = if done {
                    Mode::Terminal
                } else {
                    Mode::Rename {
                        target,
                        input,
                        cursor,
                        error,
                    }
                };
                self.blink_anchor = Instant::now();
                self.window.request_redraw();
            }

            Mode::Help {
                mut query,
                mut scroll,
                mut category,
                mut cursor,
            } => {
                // Type to fuzzy-search; Esc clears the query, then closes
                // (klugutils' one help: every product's Esc does that).
                // Browsing: ↑↓/←→/Tab walk
                // the sidebar, PgUp/PgDn scroll the category. Searching:
                // ↑↓ move the result cursor, PgUp/PgDn jump a page of hits.
                // Ctrl/⌘ + j k d u mirror the arrows/pages. Bounds come from
                // the renderer's last layout pass.
                let max = self.renderer.help_scroll_max;
                let page = self.renderer.help_page_rows.max(1);
                let hits = self.renderer.help_hit_count;
                let ncat = self.help_category_count().max(1);
                let ctrl_or_cmd = self.mods.control_key() || self.mods.super_key();
                let shift = self.mods.shift_key();
                let searching = !query.is_empty();
                let mut close = false;
                // One "down"/"up" step, in whichever list is active.
                let step = |down: bool,
                            n: usize,
                            category: &mut usize,
                            scroll: &mut usize,
                            cursor: &mut usize| {
                    if searching {
                        *cursor = if down {
                            (*cursor + n).min(hits.saturating_sub(1))
                        } else {
                            cursor.saturating_sub(n)
                        };
                    } else if n == 1 {
                        *category = if down {
                            (*category + 1) % ncat
                        } else {
                            (*category + ncat - 1) % ncat
                        };
                        *scroll = 0;
                    } else {
                        *scroll = if down {
                            (*scroll + n).min(max)
                        } else {
                            scroll.saturating_sub(n)
                        };
                    }
                };
                match &event.logical_key {
                    WKey::Named(NamedKey::Escape) if searching => {
                        query.clear();
                        scroll = 0;
                        cursor = 0;
                    }
                    WKey::Named(NamedKey::Escape) => close = true,
                    WKey::Named(NamedKey::Backspace) => {
                        query.pop();
                        scroll = 0;
                        cursor = 0;
                    }
                    WKey::Named(NamedKey::Space) => query.push(' '),
                    WKey::Named(NamedKey::ArrowRight) => {
                        category = (category + 1) % ncat;
                        scroll = 0;
                    }
                    WKey::Named(NamedKey::ArrowLeft) => {
                        category = (category + ncat - 1) % ncat;
                        scroll = 0;
                    }
                    WKey::Named(NamedKey::Tab) => {
                        category = if shift {
                            (category + ncat - 1) % ncat
                        } else {
                            (category + 1) % ncat
                        };
                        scroll = 0;
                    }
                    WKey::Named(NamedKey::ArrowDown) => {
                        step(true, 1, &mut category, &mut scroll, &mut cursor)
                    }
                    WKey::Named(NamedKey::ArrowUp) => {
                        step(false, 1, &mut category, &mut scroll, &mut cursor)
                    }
                    WKey::Named(NamedKey::PageDown) => {
                        step(true, page, &mut category, &mut scroll, &mut cursor)
                    }
                    WKey::Named(NamedKey::PageUp) => {
                        step(false, page, &mut category, &mut scroll, &mut cursor)
                    }
                    WKey::Named(NamedKey::Home) => {
                        scroll = 0;
                        cursor = 0;
                    }
                    WKey::Named(NamedKey::End) => {
                        scroll = max;
                        cursor = hits.saturating_sub(1);
                    }
                    WKey::Character(s) if ctrl_or_cmd => match s.as_str() {
                        "j" => step(true, 1, &mut category, &mut scroll, &mut cursor),
                        "k" => step(false, 1, &mut category, &mut scroll, &mut cursor),
                        "d" => step(true, page, &mut category, &mut scroll, &mut cursor),
                        "u" => step(false, page, &mut category, &mut scroll, &mut cursor),
                        _ => {}
                    },
                    WKey::Character(s) => {
                        let mut typed = false;
                        for c in s.chars() {
                            if !c.is_control() {
                                query.push(c);
                                typed = true;
                            }
                        }
                        if typed {
                            scroll = 0;
                            cursor = 0;
                        }
                    }
                    _ => {}
                }
                self.mode = if close {
                    Mode::Terminal
                } else {
                    Mode::Help {
                        query,
                        scroll,
                        category,
                        cursor,
                    }
                };
                self.window.request_redraw();
            }

            Mode::Finder(mut fs) => {
                match &event.logical_key {
                    WKey::Named(NamedKey::Escape) => {
                        match fs.kind {
                            FinderKind::Themes => self.end_theme_picker(false),
                            FinderKind::Fonts => self.end_font_picker(false),
                            _ => {}
                        }
                        self.mode = Mode::Terminal;
                    }
                    WKey::Named(NamedKey::Enter) => {
                        if matches!(fs.kind, FinderKind::History | FinderKind::Dirs) {
                            // ⇧Enter runs the command rather than leaving
                            // it on the line to edit.
                            if let Some(e) = self.type_history_pick(&fs, self.mods.shift_key()) {
                                self.notice = Some((e, Some(Instant::now() + NOTICE_TTL)));
                            }
                            self.mode = Mode::Terminal;
                        } else if fs.kind == FinderKind::Remote {
                            if let Some(host) = fs.remote_pick() {
                                let said = self.open_remote("remote", &host, None);
                                self.notice = Some((said, Some(Instant::now() + NOTICE_TTL)));
                            }
                            self.mode = Mode::Terminal;
                        } else {
                            self.dispatch_finder_selection(&fs);
                            match fs.kind {
                                FinderKind::Themes => self.end_theme_picker(true),
                                FinderKind::Fonts => self.end_font_picker(true),
                                _ => {}
                            }
                            self.mode = Mode::Terminal;
                        }
                    }
                    WKey::Named(NamedKey::ArrowUp) => {
                        fs.move_up();
                        self.mode = Mode::Finder(fs);
                    }
                    WKey::Named(NamedKey::ArrowDown) => {
                        fs.move_down();
                        self.mode = Mode::Finder(fs);
                    }
                    key => {
                        let edit = edit_line(&mut fs.input, &mut fs.cursor, key, self.mods);
                        if edit == LineEdit::Changed {
                            fs.rerank(&mut self.finder_matcher);
                        }
                        self.mode = Mode::Finder(fs);
                        if edit == LineEdit::Changed {
                            self.schedule_rg_search();
                        }
                    }
                }
                self.preview_highlighted_theme();
                self.preview_highlighted_font();
                self.blink_anchor = Instant::now();
                self.window.request_redraw();
            }

            Mode::Palette {
                mut buffer,
                error: _,
            } => {
                let mut redraw = true;
                match &event.logical_key {
                    WKey::Named(NamedKey::Escape) => {
                        self.mode = Mode::Terminal;
                    }
                    WKey::Named(NamedKey::Enter) => {
                        let result = buffer.submit();
                        match result {
                            Ok(cmd) => {
                                // The mode is Terminal going in (taken
                                // above), so after a successful action it
                                // is either still that or whatever the
                                // action opened: the theme / font / file
                                // picker, the help, a key mode. Setting
                                // Terminal here closed those on the spot,
                                // which made `themes` and `help` typed in
                                // the palette do nothing.
                                if let Some(err) = self.run_action(cmd) {
                                    self.mode = Mode::Palette {
                                        buffer,
                                        error: Some(err),
                                    };
                                }
                            }
                            Err(e) => {
                                self.mode = Mode::Palette {
                                    buffer,
                                    error: Some(e.to_string()),
                                };
                            }
                        }
                    }
                    WKey::Named(NamedKey::Backspace) => {
                        buffer.backspace();
                        self.mode = Mode::Palette {
                            buffer,
                            error: None,
                        };
                    }
                    WKey::Named(NamedKey::ArrowLeft) => {
                        buffer.move_left();
                        self.mode = Mode::Palette {
                            buffer,
                            error: None,
                        };
                    }
                    WKey::Named(NamedKey::ArrowRight) => {
                        buffer.move_right();
                        self.mode = Mode::Palette {
                            buffer,
                            error: None,
                        };
                    }
                    WKey::Named(NamedKey::Home) => {
                        buffer.move_home();
                        self.mode = Mode::Palette {
                            buffer,
                            error: None,
                        };
                    }
                    WKey::Named(NamedKey::End) => {
                        buffer.move_end();
                        self.mode = Mode::Palette {
                            buffer,
                            error: None,
                        };
                    }
                    WKey::Character(s) => {
                        for c in s.chars() {
                            buffer.insert_char(c);
                        }
                        self.mode = Mode::Palette {
                            buffer,
                            error: None,
                        };
                    }
                    WKey::Named(NamedKey::Space) => {
                        buffer.insert_char(' ');
                        self.mode = Mode::Palette {
                            buffer,
                            error: None,
                        };
                    }
                    _ => {
                        self.mode = Mode::Palette {
                            buffer,
                            error: None,
                        };
                        redraw = false;
                    }
                }
                if redraw {
                    self.blink_anchor = Instant::now();
                    self.window.request_redraw();
                }
            }
            Mode::Search(mut st) => {
                let shift = self.mods.shift_key();
                let mut close = false;
                let mut changed = false;
                match &event.logical_key {
                    WKey::Named(NamedKey::Escape) => close = true,
                    WKey::Named(NamedKey::Enter) | WKey::Named(NamedKey::ArrowDown) if !shift => {
                        // Older match (toward history).
                        if let Some(t) = self.panes.get_mut(&st.pane) {
                            st.step(t, -1);
                        }
                    }
                    WKey::Named(NamedKey::Enter) | WKey::Named(NamedKey::ArrowUp) => {
                        if let Some(t) = self.panes.get_mut(&st.pane) {
                            st.step(t, 1);
                        }
                    }
                    WKey::Named(NamedKey::Backspace) => {
                        st.query.pop();
                        changed = true;
                    }
                    WKey::Named(NamedKey::Space) => {
                        st.query.push(' ');
                        changed = true;
                    }
                    WKey::Character(c) if !self.mods.super_key() && !self.mods.control_key() => {
                        st.query.push_str(c);
                        changed = true;
                    }
                    _ => {}
                }
                if changed && let Some(t) = self.panes.get_mut(&st.pane) {
                    st.refresh(t);
                }
                self.mode = if close {
                    Mode::Terminal
                } else {
                    Mode::Search(st)
                };
                self.blink_anchor = Instant::now();
                self.window.request_redraw();
            }
            Mode::Confirm(on_confirm) => {
                match confirm_verdict(on_confirm, &event.logical_key, Instant::now()) {
                    Some(accept) => {
                        match on_confirm {
                            ConfirmAction::ClearAllSessions if accept => {
                                let _ = self.commands.send(ClientMsg::ClearAllSessions);
                            }
                            ConfirmAction::ClearAllSessions => {}
                            ConfirmAction::ClipboardRead { .. } => {
                                for (pane, sel) in self.osc52_gate.decide(accept) {
                                    self.answer_clipboard_query(pane, &sel, accept);
                                }
                            }
                        }
                        self.mode = Mode::Terminal;
                        self.window.request_redraw();
                    }
                    // Keep the modal up for anything that wasn't an answer.
                    None => self.mode = Mode::Confirm(on_confirm),
                }
            }
        }
    }

    /// Given a physical pixel position, find (pane_id, pane-relative col, row).
    fn pane_relative_cell(&self, px: f32, py: f32) -> Option<(PaneId, u16, u16)> {
        let (gcol, grow) = self.renderer.cell_at(px, py);
        let layout = self.current_layout();
        // Floats come last in the layout and sit on top: test them first.
        for (id, r) in layout.iter().rev() {
            if gcol >= r.x && gcol < r.x + r.w && grow >= r.y && grow < r.y + r.h {
                return Some((*id, gcol - r.x, grow - r.y));
            }
        }
        None
    }

    /// A new window attached to `name`'s plyd over ssh (`ply attach
    /// --host`), on `session` if given: the palette's `remote` and
    /// `attach`, the host picker, ⌘o's remote rows. Everything that can be
    /// refused is refused here, said in this window; the new one says
    /// itself why it couldn't connect (`remote::lost`).
    fn open_remote(&self, word: &str, name: &str, session: Option<&str>) -> String {
        let cfg = ply_config::load(&self.config_path);
        let (host, args) = match crate::remote::window_args(name, session, &cfg.remote) {
            Ok(x) => x,
            Err(e) => return format!("{word}: {e}"),
        };
        match crate::launch_window(&args) {
            Ok(()) => match session {
                Some(s) => format!("opening a window on {} · {}…", host.label, s.trim()),
                None => format!("opening a window on {}…", host.label),
            },
            Err(e) => format!("{word}: {e:#}"),
        }
    }

    fn dispatch_finder_selection(&self, fs: &FinderState) {
        let Some(idx) = fs.matches.get(fs.selected).map(|m| m.index) else {
            return;
        };
        match fs.kind {
            // Already applied live by the preview; Enter just keeps it.
            // History and Dirs type into a pane (`type_history_pick`).
            // The host picker opens its window on Enter (`open_remote`).
            FinderKind::Themes
            | FinderKind::Fonts
            | FinderKind::History
            | FinderKind::Dirs
            | FinderKind::Remote => {}
            FinderKind::Files => {
                if let Some(path) = fs.items.get(idx) {
                    self.open_via_editor(path);
                }
            }
            FinderKind::Ripgrep => {
                if let Some(hit) = fs.hits.get(idx) {
                    self.open_via_editor_at(&hit.path, hit.line);
                }
            }
            // "Move this pane where?": the highlighted row names a
            // destination tab, the pane goes there with whatever it is
            // running, and you stay put.
            FinderKind::MovePane => {
                let Some(moving) = fs.move_pane else {
                    return;
                };
                let dest = match fs.rows.get(idx).copied() {
                    Some(SessionRowKind::Session(si)) => fs.sessions.get(si).and_then(|info| {
                        // No tab picked, so the session's active one. For
                        // the session this window is attached to that
                        // means *this client's* active tab — the daemon's
                        // `active` is whichever tab any client touched
                        // last — and the pane being moved is the focused
                        // one, so it is already there: nothing to send.
                        let mine = Some(info.name.as_str()) == self.current_session.as_deref();
                        if mine {
                            None
                        } else {
                            let wi = info.windows.iter().position(|w| w.active).unwrap_or(0);
                            Some((info.name.clone(), wi))
                        }
                    }),
                    Some(SessionRowKind::Tab(si, wi)) => {
                        fs.sessions.get(si).map(|info| (info.name.clone(), wi))
                    }
                    None => None,
                };
                if let Some((session, window)) = dest {
                    let _ = self.commands.send(ClientMsg::MovePaneTo {
                        pane: moving,
                        session,
                        window,
                    });
                }
            }
        }
    }

    /// Send `$EDITOR <path>\n` to the focused pane (defaults to `vi`).
    fn open_via_editor(&self, path: &str) {
        let Some(pane) = self.focused_pane else {
            return;
        };
        let editor = std::env::var("EDITOR").unwrap_or_else(|_| "vi".into());
        let escaped = path.replace('\'', "'\\''");
        let line = format!("{editor} '{escaped}'\n");
        let _ = self.commands.send(ClientMsg::SendInput {
            pane,
            bytes: line.into_bytes(),
        });
    }

    /// Send `$EDITOR +<line> <path>\n` to the focused pane.
    fn open_via_editor_at(&self, path: &str, line: u64) {
        let Some(pane) = self.focused_pane else {
            return;
        };
        let editor = std::env::var("EDITOR").unwrap_or_else(|_| "vi".into());
        let escaped = path.replace('\'', "'\\''");
        let cmd = format!("{editor} +{line} '{escaped}'\n");
        let _ = self.commands.send(ClientMsg::SendInput {
            pane,
            bytes: cmd.into_bytes(),
        });
    }

    /// Read the system clipboard and send to the focused pane, wrapping in
    /// bracketed paste (\x1b[200~ … \x1b[201~) when the focused parser has
    /// DEC mode 2004 enabled.
    fn current_mods(&self) -> Mods {
        Mods {
            ctrl: self.mods.control_key(),
            alt: self.mods.alt_key(),
            shift: self.mods.shift_key(),
        }
    }

    /// Encode a mouse event for `pane` in whichever flavour its
    /// application negotiated and send it. Returns false if the pane
    /// isn't reporting the mouse at all.
    fn send_mouse(
        &self,
        pane: PaneId,
        button: MouseButton,
        kind: MouseEventKind,
        col: u16,
        row: u16,
    ) -> bool {
        let Some(t) = self.panes.get(&pane) else {
            return false;
        };
        let mode = t.mouse_mode();
        if mode == MouseMode::Off {
            return false;
        }
        // X10 (DEC 9) is presses only.
        if mode == MouseMode::X10 && kind != MouseEventKind::Press {
            return true;
        }
        let mods = self.current_mods();
        let bytes = if t.mouse_sgr() {
            mouse_to_bytes_sgr(button, kind, col, row, mods)
        } else {
            mouse_to_bytes_x10(button, kind, col, row, mods)
        };
        // A report for this pane only, never the whole synchronized tab: the
        // other panes did not ask for mouse reports and would print them.
        let _ = self.commands.send(report_msg(pane, bytes));
        true
    }

    /// Forward a button press to the application under the cursor if it
    /// asked for mouse reporting and Shift isn't held. Focuses that pane
    /// first, the way tmux does. Returns true if the press was consumed.
    fn report_mouse_press(&mut self, button: MouseButton, px: f32, py: f32) -> bool {
        if self.mods.shift_key() {
            return false;
        }
        let Some((pane, col, row)) = self.pane_relative_cell(px, py) else {
            return false;
        };
        if !self.send_mouse(pane, button, MouseEventKind::Press, col, row) {
            return false;
        }
        if Some(pane) != self.focused_pane {
            let _ = self.commands.send(ClientMsg::FocusPane { pane });
        }
        self.mouse_report = Some((pane, button));
        self.mouse_last_cell = Some((pane, col, row));
        true
    }

    /// The window lost the keyboard: to another window, or to a client
    /// that grabbed it (a password prompt grabs keyboard and pointer).
    /// Every release from here on goes to that client, so nothing held now
    /// may stay held: no modifier, no drag, no button an app was told is
    /// down.
    fn drop_held_input(&mut self) {
        self.mods = ModifiersState::empty();
        self.super_solo = false;
        if self.key_mode.is_none() {
            self.which_key.clear();
        }
        self.left_pressed = false;
        self.resize_drag = None;
        if let Some((_, button)) = self.mouse_report {
            self.report_mouse_release(button);
        }
    }

    /// Reconfigure the surface if it was set up for a size the window no
    /// longer is (a `Resized` missed or not acted on), or always when
    /// `force`d, tell the daemon the grid, and draw. Sizes too small to be
    /// a terminal are left alone, as `WindowEvent::Resized` leaves them.
    fn heal_surface_size(&mut self, why: &'static str, force: bool) {
        let actual = self.window.inner_size();
        let configured = self.renderer.surface_size();
        if !surface_heal_due(force, configured, actual) {
            return;
        }
        let Some((cols, rows)) = self.renderer.usable_grid(actual) else {
            return;
        };
        tracing::warn!(
            why,
            ?configured,
            window = ?(actual.width, actual.height),
            "surface out of step with the window; reconfiguring"
        );
        self.renderer.reconfigure(actual);
        let _ = self.commands.send(ClientMsg::ResizeWindow { cols, rows });
        self.window.request_redraw();
    }

    /// `ply window heal`, from outside the window: whatever it thinks of
    /// its size, its keys and its mode, start again from what is true.
    /// Reconfigure the surface at the window's size, let go of anything
    /// held, leave a key mode and its which-key sheet (a window that looks
    /// deaf may only be waiting for a group's second key), and draw.
    fn heal_on_request(&mut self) {
        tracing::warn!("ply window heal: reconfiguring, letting go of held input");
        self.key_mode = None;
        self.which_key.clear();
        self.drop_held_input();
        self.heal_surface_size("ply window heal", true);
        self.surface_checked = Instant::now();
        self.window.request_redraw();
    }

    /// Release goes to the pane that got the press, at the cursor's
    /// current cell clamped into that pane. Returns true if consumed.
    fn report_mouse_release(&mut self, button: MouseButton) -> bool {
        let Some((pane, pressed)) = self.mouse_report else {
            return false;
        };
        if pressed != button {
            return false;
        }
        self.mouse_report = None;
        let (col, row) = self.cell_in_pane(pane, self.cursor_px.x as f32, self.cursor_px.y as f32);
        self.send_mouse(pane, button, MouseEventKind::Release, col, row);
        self.mouse_last_cell = None;
        true
    }

    /// Motion: a drag to the pressed pane (DEC 1002 / 1003), or bare
    /// motion to the pane under the cursor (DEC 1003 only). One event per
    /// cell crossed. Returns true if the motion belonged to an app.
    fn report_mouse_motion(&mut self, px: f32, py: f32) -> bool {
        if let Some((pane, button)) = self.mouse_report {
            let (col, row) = self.cell_in_pane(pane, px, py);
            if self.mouse_last_cell == Some((pane, col, row)) {
                return true;
            }
            let wants_drag = self
                .panes
                .get(&pane)
                .map(|t| {
                    matches!(
                        t.mouse_mode(),
                        MouseMode::ButtonMotion | MouseMode::AnyMotion
                    )
                })
                .unwrap_or(false);
            if wants_drag {
                self.send_mouse(pane, button, MouseEventKind::Drag, col, row);
            }
            self.mouse_last_cell = Some((pane, col, row));
            return true;
        }
        if self.mods.shift_key() {
            return false;
        }
        let Some((pane, col, row)) = self.pane_relative_cell(px, py) else {
            return false;
        };
        let any_motion = self
            .panes
            .get(&pane)
            .map(|t| t.mouse_mode() == MouseMode::AnyMotion)
            .unwrap_or(false);
        if !any_motion {
            return false;
        }
        if self.mouse_last_cell != Some((pane, col, row)) {
            // No button held: SGR reports motion as button 35 (3 + 32).
            // Our encoder derives 32 from the kind; use Left+Move for the
            // conventional value apps expect.
            self.send_mouse(pane, MouseButton::Left, MouseEventKind::Move, col, row);
            self.mouse_last_cell = Some((pane, col, row));
        }
        true
    }

    /// Cell coordinates of a pixel position relative to `pane`, clamped
    /// into the pane's rect (so drags that leave the pane keep reporting
    /// its edge cell, like xterm).
    fn cell_in_pane(&self, pane: PaneId, px: f32, py: f32) -> (u16, u16) {
        let (gcol, grow) = self.renderer.cell_at(px, py);
        for (id, r) in self.current_layout() {
            if id == pane {
                let c = gcol.clamp(r.x, r.x + r.w.saturating_sub(1)) - r.x;
                let rr = grow.clamp(r.y, r.y + r.h.saturating_sub(1)) - r.y;
                return (c, rr);
            }
        }
        (0, 0)
    }

    /// How keys should be encoded for the focused pane right now: DECCKM
    /// and the Kitty keyboard protocol flags its parser has recorded.
    fn focused_key_encoding(&self) -> KeyEncoding {
        self.focused_pane
            .and_then(|p| self.panes.get(&p))
            .map(|t| KeyEncoding {
                app_cursor: t.app_cursor(),
                kitty_flags: t.kitty_keyboard_flags(),
                alt_space_escape: self.option_space_escape,
            })
            .unwrap_or(KeyEncoding {
                alt_space_escape: self.option_space_escape,
                ..KeyEncoding::default()
            })
    }

    /// DEC 1004 focus reporting: `CSI I` on focus in, `CSI O` on focus
    /// out, only if the pane's application asked for it. nvim's autoread
    /// and lazygit's refresh-on-focus depend on this.
    fn send_focus_report(&self, pane: PaneId, focused: bool) {
        let Some(t) = self.panes.get(&pane) else {
            return;
        };
        if !t.focus_reporting() {
            return;
        }
        let _ = self
            .commands
            .send(report_msg(pane, focus_report(focused).to_vec()));
    }

    fn paste_from_clipboard(&mut self) {
        let Some(cb) = self.clipboard.as_mut() else {
            return;
        };
        match cb.get_text() {
            Ok(t) => self.paste_text(t),
            Err(e) => tracing::warn!(error = %e, "clipboard get failed"),
        }
    }

    /// The X11 primary selection (what was last selected, anywhere),
    /// pasted by a middle click.
    #[cfg(target_os = "linux")]
    fn paste_primary(&mut self) {
        use arboard::{GetExtLinux, LinuxClipboardKind};
        let Some(cb) = self.clipboard.as_mut() else {
            return;
        };
        match cb.get().clipboard(LinuxClipboardKind::Primary).text() {
            Ok(t) => self.paste_text(t),
            Err(e) => tracing::debug!(error = %e, "no primary selection to paste"),
        }
    }

    fn paste_text(&mut self, text: String) {
        let Some(pane) = self.focused_pane else {
            return;
        };
        let Some(parser) = self.panes.get(&pane) else {
            return;
        };
        let bracketed = parser.bracketed_paste();
        let bytes = if bracketed {
            // A pasted `ESC [ 2 0 1 ~` would end the paste early and let
            // the rest run as keystrokes; strip it like other terminals.
            let text = text.replace("\x1b[201~", "");
            let mut out = Vec::with_capacity(text.len() + 12);
            out.extend_from_slice(b"\x1b[200~");
            out.extend_from_slice(text.as_bytes());
            out.extend_from_slice(b"\x1b[201~");
            out
        } else {
            text.into_bytes()
        };
        let _ = self.commands.send(ClientMsg::SendInput { pane, bytes });
    }

    /// Extract the current visible-selection text when copy-mode has an
    /// active anchor — used to seed an AI pane with whatever the user
    /// last highlighted. Returns `None` when there's no selection.
    fn copy_mode_selection_text(&self) -> Option<String> {
        let pane_id = self.focused_pane?;
        let parser = self.panes.get(&pane_id)?;
        // In copy mode the selection can run past the view; read all of it.
        let text = match &self.mode {
            Mode::Copy(cs) => cs.selection_text(parser)?,
            _ => {
                let sel = self.selection.as_ref()?;
                if sel.is_empty() {
                    return None;
                }
                sel.to_text(parser)
            }
        };
        if text.trim().is_empty() {
            None
        } else {
            Some(text)
        }
    }

    /// Pick which AI pane the `⌘i` toggle should close. Prefers an AI
    /// pane in the focused window — falling back to any AI pane we
    /// know about — so the chord feels local to where the user is
    /// looking.
    fn find_ai_pane_to_close(&self) -> Option<PaneId> {
        if self.ai_panes.is_empty() {
            return None;
        }
        if let Some(focus) = self.focused_pane
            && self.ai_panes.contains(&focus)
        {
            return Some(focus);
        }
        // Otherwise close the most-recently-spawned AI pane (highest
        // id under the daemon's monotonic id allocation).
        self.ai_panes.iter().copied().max()
    }

    /// Send a `SplitPane` request with `ply-ai` as the spawned command.
    /// Resolves the binary path so the daemon doesn't depend on
    /// `$PATH` matching the GUI's PATH — useful in dev builds where
    /// the binary lives in `target/...` next to the running GUI.
    /// Tags the spawn with the attached session name so ply-ai can
    /// persist chat history per session.
    /// `ask`, when set, is sent as the first turn without waiting for the
    /// user to type one (`fix last`); the seed rides along as its context.
    fn send_ai_split(
        &mut self,
        from: PaneId,
        dir: SplitDir,
        seed: Option<String>,
        ask: Option<String>,
    ) {
        // The binary is found here and its context files are written
        // here; a remote daemon would run neither.
        if self.refuse_local_disk("ai") {
            return;
        }
        let bin = ai_binary_path();
        let mut env: Vec<(String, String)> = Vec::new();
        if let Some(s) = seed {
            env.push(("PLY_AI_SEED".into(), s));
        }
        if let Some(a) = ask {
            env.push(("PLY_AI_ASK".into(), a));
        }
        // ply-ai reads `PLY_AI_SESSION` to scope its on-disk history
        // file. Match the attached session so reopening the sidecar
        // resumes the same conversation; fall back to `default` so an
        // unattached client still gets persistent history.
        let session_tag = self
            .current_session
            .clone()
            .unwrap_or_else(|| "default".into());
        env.push(("PLY_AI_SESSION".into(), session_tag));
        // Terminal context for the sidecar: written now and refreshed at
        // each prompt of the origin pane.
        env.push(("PLY_AI_ORIGIN_PANE".into(), from.0.to_string()));
        if let Some(path) = self.write_context_file(from) {
            env.push(("PLY_AI_CONTEXT".into(), path.to_string_lossy().into_owned()));
        }
        // Self-knowledge: the live keymap (preset + overrides) and the
        // palette commands, so the sidecar answers "how do I…" from
        // this user's actual bindings.
        if let Some(path) = self.write_keymap_file() {
            env.push(("PLY_AI_KEYMAP".into(), path.to_string_lossy().into_owned()));
        }
        self.pending_ai_origin = Some(from);
        let _ = self.commands.send(ClientMsg::SplitPane {
            from,
            dir,
            cmd: Some(vec![bin]),
            env,
        });
        // The daemon allocates the new pane id and reports it back via
        // the next Layout. Bump a pending counter so `apply_layout`
        // can attribute the newcomer to our AI bucket.
        self.pending_ai_splits = self.pending_ai_splits.saturating_add(1);
    }

    /// Expand a click at (col,row) into a word-bounded selection. A
    /// "word" here is the maximal run of non-whitespace cells that
    /// includes (col,row). Returns `None` if the click landed on
    /// whitespace (the caller falls back to a single-cell selection).
    fn word_selection_at(&self, pane: PaneId, col: u16, row: u16) -> Option<Selection> {
        let term = self.panes.get(&pane)?;
        let (_rows, cols) = term.size();
        if cols == 0 {
            return None;
        }
        let is_ws = |c: u16| -> bool {
            match term.cell(row, c) {
                Some(cell) => {
                    let s = cell.contents();
                    s.is_empty() || s.chars().all(|ch| ch.is_whitespace())
                }
                None => true,
            }
        };
        if is_ws(col) {
            return None;
        }
        let mut lo = col;
        while lo > 0 && !is_ws(lo - 1) {
            lo -= 1;
        }
        let mut hi = col;
        while hi + 1 < cols && !is_ws(hi + 1) {
            hi += 1;
        }
        let mut sel = Selection::new(CellPos::new(lo, row));
        sel.extend(CellPos::new(hi, row));
        Some(sel)
    }

    /// Expand a click at row `row` into a full-line selection covering
    /// every column from 0 through the last non-blank cell on that row.
    /// Returns `None` if the row is blank (caller falls back to a
    /// single-cell selection at the click point).
    fn line_selection_at(&self, pane: PaneId, row: u16) -> Option<Selection> {
        let term = self.panes.get(&pane)?;
        let (_rows, cols) = term.size();
        if cols == 0 {
            return None;
        }
        let mut last: Option<u16> = None;
        for c in 0..cols {
            if let Some(cell) = term.cell(row, c) {
                let s = cell.contents();
                if !(s.is_empty() || s.chars().all(|ch| ch.is_whitespace())) {
                    last = Some(c);
                }
            }
        }
        let last = last?;
        let mut sel = Selection::new(CellPos::new(0, row));
        sel.extend(CellPos::new(last, row));
        Some(sel)
    }

    /// Hit-test the cursor against split dividers. Walks the pane tree;
    /// at each internal node the divider sits at the boundary between
    /// the `a` and `b` subtrees. We treat anything within `tol_cells`
    /// of that boundary along the perpendicular axis (and inside the
    /// parent rect along the parallel axis) as a divider hit. Returns
    /// the first match found in pre-order, which is also the
    /// shallowest (matters when nested splits stack their dividers).
    fn divider_hit(&self, px: f32, py: f32) -> Option<DividerDrag> {
        let tree = self.tree.as_ref()?;
        let (gcol, grow) = self.renderer.cell_at(px, py);
        let rect = ply_mux::Rect::new(0, 0, self.layout_cols, self.layout_rows);
        const TOL_CELLS: u16 = 1;

        fn first_leaf(tree: &PaneTree) -> PaneId {
            match tree {
                PaneTree::Leaf(id) => *id,
                PaneTree::Split { a, .. } => first_leaf(a),
                PaneTree::Stack { panes, active } => panes[*active],
            }
        }

        fn rec(
            tree: &PaneTree,
            rect: ply_mux::Rect,
            gcol: u16,
            grow: u16,
            tol: u16,
            cell_width: f32,
            line_height: f32,
        ) -> Option<DividerDrag> {
            match tree {
                PaneTree::Leaf(_) | PaneTree::Stack { .. } => None,
                PaneTree::Split { dir, ratio, a, b } => {
                    let (ra, _rb) = ply_mux::split_rect(rect, *dir, *ratio);
                    let pane_in_a = first_leaf(a);
                    let hit = match dir {
                        SplitDir::Vertical => {
                            // Side-by-side: divider is the vertical
                            // line at `rect.x + ra.w`, spanning the
                            // parent's full height. `grow` must be
                            // inside the parent; `gcol` must be within
                            // `tol` of the boundary.
                            let bx = rect.x + ra.w;
                            let in_band = gcol + tol >= bx && gcol < bx + tol;
                            let in_extent = grow >= rect.y && grow < rect.y + rect.h;
                            if in_band && in_extent {
                                Some(DividerDrag {
                                    pane_in_a,
                                    dir: *dir,
                                    start_cursor_px: 0.0,
                                    parent_axis_px: rect.w as f32 * cell_width,
                                    accumulated: 0.0,
                                })
                            } else {
                                None
                            }
                        }
                        SplitDir::Horizontal => {
                            // Stacked: divider is the horizontal line
                            // at `rect.y + ra.h`.
                            let by = rect.y + ra.h;
                            let in_band = grow + tol >= by && grow < by + tol;
                            let in_extent = gcol >= rect.x && gcol < rect.x + rect.w;
                            if in_band && in_extent {
                                Some(DividerDrag {
                                    pane_in_a,
                                    dir: *dir,
                                    start_cursor_px: 0.0,
                                    parent_axis_px: rect.h as f32 * line_height,
                                    accumulated: 0.0,
                                })
                            } else {
                                None
                            }
                        }
                    };
                    if hit.is_some() {
                        return hit;
                    }
                    let (ra, rb) = ply_mux::split_rect(rect, *dir, *ratio);
                    rec(a, ra, gcol, grow, tol, cell_width, line_height)
                        .or_else(|| rec(b, rb, gcol, grow, tol, cell_width, line_height))
                }
            }
        }

        let mut drag = rec(
            tree,
            rect,
            gcol,
            grow,
            TOL_CELLS,
            self.renderer.cell_width(),
            self.renderer.line_height(),
        )?;
        // Stamp the press-time cursor position on the relevant axis so
        // CursorMoved can compute incremental ratio deltas.
        drag.start_cursor_px = match drag.dir {
            SplitDir::Vertical => px,
            SplitDir::Horizontal => py,
        };
        Some(drag)
    }

    /// Advance an in-progress divider drag. Computes the total cursor
    /// displacement along the resize axis, converts it to a ratio of
    /// the parent split's pixel extent, and sends an *incremental*
    /// `ResizeSplit` to the daemon (the difference between this frame
    /// and the previous frame's ratio). Cumulative tracking lives in
    /// `DividerDrag.accumulated`.
    fn handle_divider_drag(&mut self, px: f32, py: f32) {
        let Some(mut drag) = self.resize_drag else {
            return;
        };
        if drag.parent_axis_px <= f32::EPSILON {
            return;
        }
        let now_px = match drag.dir {
            SplitDir::Vertical => px,
            SplitDir::Horizontal => py,
        };
        let total_delta = (now_px - drag.start_cursor_px) / drag.parent_axis_px;
        let incremental = total_delta - drag.accumulated;
        // Quantize to a small step so we don't flood the daemon with
        // sub-pixel updates that the tree.resize clamp would round
        // back to the same ratio.
        if incremental.abs() < 0.002 {
            return;
        }
        drag.accumulated = total_delta;
        self.resize_drag = Some(drag);
        let _ = self.commands.send(ClientMsg::ResizeSplit {
            pane: drag.pane_in_a,
            dir: drag.dir,
            delta: incremental,
        });
    }

    /// Dress the title bar for the current decorations state. With
    /// `titlebar = "transparent"` the traffic lights float over our own
    /// canvas and the strip moves aside for them; otherwise, or with no
    /// title bar at all, the strip has the top edge to itself.
    fn apply_titlebar(&mut self) {
        let on = self.decorations_on && self.titlebar == ply_config::Titlebar::Transparent;
        crate::macos::set_transparent_titlebar(&self.window, on);
        let (left, top) = if on {
            crate::macos::titlebar_inset(&self.window).unwrap_or((0.0, 0.0))
        } else {
            (0.0, 0.0)
        };
        self.renderer.set_chrome_inset(left, top);
    }

    /// Re-read `~/.ply/config.toml` and apply the changes live. Called
    /// by `UserEvent::ConfigReload` (which is in turn posted by the
    /// debounced file watcher set up in `App::resumed`). Per-knob
    /// behavior:
    ///
    /// - theme colors / opacity → renderer + state caches.
    /// - font size / line height → renderer rebuild + ResizeWindow ping
    ///   so the daemon redraws PTYs at the new grid.
    /// - cursor.blink_ms → state blink anchor.
    /// - mouse.enabled → state toggle (also clears any in-progress
    ///   click/drag so disabling mid-interaction doesn't strand state).
    /// - window.decorations → live via winit's `set_decorations`.
    /// - window.tab_bar → live; the grid gains or loses the strip's rows
    ///   (none for hidden ↔ sidebar, both overlays).
    /// - bg_opacity crossing 1.0 ↔ <1.0 → can't toggle live (winit
    ///   can't flip the transparent flag after window creation); we
    ///   log a warn so the user knows a restart is needed for that
    ///   specific transition.
    fn reload_config(&mut self) {
        let cfg = ply_config::load(&self.config_path);

        let theme: crate::palette::ThemeColors = (&cfg.theme).into();
        self.renderer.set_theme(theme);
        self.fg_rgb = cfg.theme.fg;
        self.bg_rgb = cfg.theme.bg;
        self.cursor_rgb = cfg.theme.cursor;

        let was_transparent = self.startup_bg_opacity < 1.0;
        let is_transparent = cfg.theme.bg_opacity < 1.0;
        if was_transparent != is_transparent {
            tracing::warn!(
                startup = self.startup_bg_opacity,
                now = cfg.theme.bg_opacity,
                "bg_opacity crossed the 1.0 (transparent ↔ opaque) \
                 threshold — winit can't toggle this post-creation; \
                 restart ply for the new window mode to take effect."
            );
        }

        let (size, line_height) = self.zoomed_font(&cfg.font);
        let family = cfg.font.family.clone().unwrap_or_default();
        self.apply_font(&family, size, line_height);

        self.blink_half_period_ms = cfg.cursor.blink_ms as u128;
        self.bell_visual = cfg.bell.visual;
        self.bell_audible = cfg.bell.audible;
        if self.notify != cfg.notify {
            self.notify = cfg.notify.clone();
            // `notify off` hides the marks at once; on shows them again.
            self.sync_sidebar();
            if (!self.notify.enabled || self.notify.toast == ply_config::ToastMode::Off)
                && self.toasts.clear()
            {
                self.window.request_redraw();
            }
        }
        self.default_cursor = cursor_style_from_config(&cfg.cursor);
        for t in self.panes.values_mut() {
            t.set_default_cursor_style(self.default_cursor);
        }
        // Padding moves the grid's edges: compared below, with the tab bar.
        let grid_before = self.renderer.grid_size();
        self.renderer
            .set_padding(cfg.window.padding, cfg.window.padding_y);
        crate::render::set_ligatures(cfg.font.ligatures);
        self.keymap = Keymap::from_config(&cfg.keys);
        self.which_key
            .set_delay(Duration::from_millis(cfg.keys.which_key_delay_ms));
        self.option_space_escape = cfg.keys.option_space_escape;
        if let Some(m) = &self.key_mode
            && !self.keymap.has_mode(m)
        {
            self.key_mode = None;
        }

        self.mouse_enabled = cfg.mouse.enabled;
        if !cfg.mouse.enabled {
            self.left_pressed = false;
            self.selection = None;
            self.resize_drag = None;
            self.last_click = None;
        }

        let chrome_changed =
            cfg.window.decorations != self.decorations_on || cfg.window.titlebar != self.titlebar;
        if cfg.window.decorations != self.decorations_on {
            self.window.set_decorations(cfg.window.decorations);
            self.decorations_on = cfg.window.decorations;
        }
        self.titlebar = cfg.window.titlebar;
        self.fullscreen = cfg.window.fullscreen;
        if chrome_changed {
            self.apply_titlebar();
        }
        // Moving or hiding the tab bar gives the grid a strip's worth of
        // rows, or takes them; hidden ↔ sidebar changes neither, the
        // sidebar being an overlay.
        self.renderer.set_tab_bar(cfg.window.tab_bar);
        // The band names the palette's key, which a new keymap may move.
        let palette = self.keymap.key_for(None, |a| *a == Action::Palette);
        let _ = self
            .renderer
            .set_banner(self.store.banner(palette.as_deref()));
        self.sync_sidebar();
        if chrome_changed || self.renderer.grid_size() != grid_before {
            let (cols, rows) = self.renderer.grid_size();
            let _ = self.commands.send(ClientMsg::ResizeWindow { cols, rows });
        }
        if is_transparent {
            crate::macos::set_background_blur(&self.window, cfg.window.blur);
        }

        self.window.request_redraw();
        tracing::info!(path = ?self.config_path, "config reloaded");
    }

    fn copy_selection_to_clipboard(&mut self) {
        let Some(sel) = &self.selection else {
            return;
        };
        if sel.is_empty() {
            return;
        }
        let Some(pane_id) = self.focused_pane else {
            return;
        };
        let Some(parser) = self.panes.get(&pane_id) else {
            return;
        };
        let text = sel.to_text(parser);
        // X11: a selection is also the primary selection, so a middle
        // click here or in any other X client pastes it.
        #[cfg(target_os = "linux")]
        if let Some(cb) = self.clipboard.as_mut() {
            use arboard::{LinuxClipboardKind, SetExtLinux};
            if let Err(e) = cb
                .set()
                .clipboard(LinuxClipboardKind::Primary)
                .text(text.clone())
            {
                tracing::warn!(error = %e, "primary selection set failed");
            }
        }
        self.copy_text_to_clipboard(text);
    }

    fn copy_text_to_clipboard(&mut self, text: String) {
        if let Some(cb) = self.clipboard.as_mut()
            && let Err(e) = cb.set_text(text)
        {
            tracing::warn!(error = %e, "clipboard set failed");
        }
    }

    /// Either scroll local history or forward to the PTY, depending on the
    /// focused pane's mouse mode.
    /// Number of sidebar categories in the help modal: its sections and
    /// their groups (`help::categories`).
    fn help_category_count(&self) -> usize {
        crate::help::categories(&crate::help::build(&self.keymap)).len()
    }

    fn handle_wheel(&mut self, up: bool, count: u32) {
        // The help modal eats the wheel while it's open.
        if let Mode::Help {
            query,
            scroll,
            cursor,
            ..
        } = &mut self.mode
        {
            // Searching: the wheel moves the result cursor (the list
            // follows it). Browsing: it scrolls the category body.
            let n = count as usize;
            if !query.is_empty() {
                let hits = self.renderer.help_hit_count;
                *cursor = if up {
                    cursor.saturating_sub(n)
                } else {
                    (*cursor + n).min(hits.saturating_sub(1))
                };
            } else {
                let max = self.renderer.help_scroll_max;
                *scroll = if up {
                    scroll.saturating_sub(n)
                } else {
                    (*scroll + n).min(max)
                };
            }
            self.window.request_redraw();
            return;
        }
        let Some(pane_id) = self.focused_pane else {
            return;
        };
        let mouse_on = match self.panes.get(&pane_id) {
            Some(p) => p.mouse_enabled(),
            None => false,
        };
        if !mouse_on {
            if let Some(p) = self.panes.get_mut(&pane_id) {
                if up {
                    p.scroll_history_up(count as u16);
                } else {
                    p.scroll_history_down(count as u16);
                }
            }
            self.window.request_redraw();
            return;
        }
        self.send_scroll(up, count);
    }

    fn send_scroll(&mut self, up: bool, count: u32) {
        let Some(pane_id) = self.focused_pane else {
            return;
        };
        let Some(parser) = self.panes.get(&pane_id) else {
            return;
        };
        let mouse_on = parser.mouse_enabled();
        let sgr = parser.mouse_sgr();

        let (col, row) = self
            .pane_relative_cell(self.cursor_px.x as f32, self.cursor_px.y as f32)
            .map(|(_, c, r)| (c, r))
            .unwrap_or((0, 0));

        let mods = Mods {
            ctrl: self.mods.control_key(),
            alt: self.mods.alt_key(),
            shift: self.mods.shift_key(),
        };
        let button = if up {
            MouseButton::WheelUp
        } else {
            MouseButton::WheelDown
        };
        let bytes_per_tick: Vec<u8> = if mouse_on && sgr {
            mouse_to_bytes_sgr(button, MouseEventKind::Press, col, row, mods)
        } else if mouse_on {
            mouse_to_bytes_x10(button, MouseEventKind::Press, col, row, mods)
        } else {
            let key = if up { Key::Up } else { Key::Down };
            key_to_bytes(&key, Mods::default(), self.focused_key_encoding())
        };
        let mut payload = Vec::with_capacity(bytes_per_tick.len() * count as usize);
        for _ in 0..count {
            payload.extend_from_slice(&bytes_per_tick);
        }
        let _ = self.commands.send(ClientMsg::SendInput {
            pane: pane_id,
            bytes: payload,
        });
    }
}

fn is_quit_chord(event: &winit::event::KeyEvent, mods: ModifiersState) -> bool {
    use winit::keyboard::Key as WKey;
    let is_q = matches!(&event.logical_key, WKey::Character(s) if s.eq_ignore_ascii_case("q"));
    if !is_q {
        return false;
    }
    // Cmd+Q (macOS) or Ctrl+Shift+Q (cross-platform).
    mods.super_key() || (mods.control_key() && mods.shift_key())
}

fn is_copy_chord(event: &winit::event::KeyEvent, mods: ModifiersState) -> bool {
    is_clipboard_chord(event, mods, "c")
}

fn is_paste_chord(event: &winit::event::KeyEvent, mods: ModifiersState) -> bool {
    is_clipboard_chord(event, mods, "v")
}

fn is_clipboard_chord(event: &winit::event::KeyEvent, mods: ModifiersState, key: &str) -> bool {
    use winit::keyboard::Key as WKey;
    let matches_key =
        matches!(&event.logical_key, WKey::Character(s) if s.eq_ignore_ascii_case(key));
    if !matches_key {
        return false;
    }
    let ctrl_shift = mods.control_key() && mods.shift_key();
    let cmd = mods.super_key();
    ctrl_shift || cmd
}

/// Render a filesystem path in a friendly shorthand: `$HOME/foo` becomes
/// `~/foo`. Used in the picker's "in <location>" line so paths don't blow
/// out the popup width when the user is deep in their home tree.
fn display_path(p: &std::path::Path) -> String {
    if let Some(home) = std::env::var_os("HOME") {
        let home = std::path::Path::new(&home);
        if let Ok(rest) = p.strip_prefix(home) {
            if rest.as_os_str().is_empty() {
                return "~".to_string();
            }
            return format!("~/{}", rest.display());
        }
    }
    p.display().to_string()
}

/// Load the ply app icon (baked into the binary at compile time) into
/// a `winit::window::Icon`. Returns `None` if decoding fails — the
/// window just falls back to the platform default, which is a degraded
/// experience but never a launch blocker.
fn load_window_icon() -> Option<winit::window::Icon> {
    // 256×256 is the largest size winit will use on most platforms;
    // baking the smallest sufficient PNG keeps the binary slim.
    const ICON_PNG: &[u8] = include_bytes!("../../../assets/plyterm-256.png");
    let img = image::load_from_memory(ICON_PNG).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    winit::window::Icon::from_rgba(img.into_raw(), w, h).ok()
}

/// Resolve the absolute path to the `ply-ai` binary. Precedence:
///   1. `$PLY_AI_BIN` — explicit override (used in tests / installs
///      that put ply-ai somewhere unusual).
///   2. A `ply-ai` next to the current ply executable — covers
///      `cargo run` dev builds where both binaries land in
///      `target/debug/`.
///   3. The literal string `"ply-ai"` — relies on `$PATH` lookup at
///      `spawn_command` time. Used for installed builds.
fn ai_binary_path() -> String {
    if let Ok(v) = std::env::var("PLY_AI_BIN")
        && !v.is_empty()
    {
        return v;
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join("ply-ai");
        if sibling.exists() {
            return sibling.to_string_lossy().into_owned();
        }
    }
    "ply-ai".to_string()
}

/// Return the whitespace-delimited token at (row, col) in the focused
/// pane's grid. Used as the implicit selection in copy-mode commands that
/// take a path (`d` for delta, `t` for gtrash). Returns `None` if the
/// cursor sits on whitespace or off-grid.
fn word_at_cursor(parser: &ply_term::Term, row: u16, col: u16) -> Option<String> {
    let (_rows, cols) = parser.size();
    let char_at = |c: u16| -> Option<char> {
        parser
            .cell(row, c)
            .and_then(|cell| cell.contents().chars().next())
    };
    let is_word = |c: char| !c.is_whitespace();
    let cursor_ch = char_at(col)?;
    if !is_word(cursor_ch) {
        return None;
    }
    let mut start = col;
    while start > 0 {
        let prev = start - 1;
        match char_at(prev) {
            Some(c) if is_word(c) => start = prev,
            _ => break,
        }
    }
    let mut end = col;
    while end + 1 < cols {
        match char_at(end + 1) {
            Some(c) if is_word(c) => end += 1,
            _ => break,
        }
    }
    let mut out = String::new();
    for c in start..=end {
        if let Some(ch) = char_at(c) {
            out.push(ch);
        }
    }
    if out.is_empty() { None } else { Some(out) }
}

/// Decode a Kitty graphics protocol image off the main thread. Runs on a
/// rayon worker. Base64-decodes the payload, then PNG/JPEG-decodes (or
/// accepts raw RGB/RGBA), and sends the resulting RGBA buffer back to
/// the GUI thread via `proxy.send_event(UserEvent::ImageDecoded)`.
/// Failures are reported via `UserEvent::ImageDecodeFailed` and logged on
/// the GUI side at warn level.
fn decode_kitty_image(
    pane: PaneId,
    img: ply_term::KittyImage,
    display: bool,
    proxy: winit::event_loop::EventLoopProxy<UserEvent>,
) {
    use base64::Engine as _;
    let ply_term::KittyImage {
        id,
        payload,
        format,
        raw_width,
        raw_height,
        place_row,
        place_col,
        cells_w,
        cells_h,
        z_index,
        offset_x,
        offset_y,
        ..
    } = img;
    // The spec mandates base64 over the wire — even the "raw RGB(A)" formats.
    let raw = match base64::engine::general_purpose::STANDARD.decode(&payload) {
        Ok(b) => b,
        Err(e) => {
            let _ = proxy.send_event(UserEvent::ImageDecodeFailed {
                pane,
                id,
                reason: format!("base64: {e}"),
            });
            return;
        }
    };
    let (width, height, rgba) = match format {
        ply_term::KittyFormat::Png => match image::load_from_memory(&raw) {
            Ok(img) => {
                let rgba = img.to_rgba8();
                (rgba.width(), rgba.height(), rgba.into_raw())
            }
            Err(e) => {
                let _ = proxy.send_event(UserEvent::ImageDecodeFailed {
                    pane,
                    id,
                    reason: format!("png: {e}"),
                });
                return;
            }
        },
        ply_term::KittyFormat::Rgba => {
            if raw_width == 0 || raw_height == 0 {
                let _ = proxy.send_event(UserEvent::ImageDecodeFailed {
                    pane,
                    id,
                    reason: "rgba transmission missing s=/v= dims".into(),
                });
                return;
            }
            (raw_width, raw_height, raw)
        }
        ply_term::KittyFormat::Rgb => {
            if raw_width == 0 || raw_height == 0 {
                let _ = proxy.send_event(UserEvent::ImageDecodeFailed {
                    pane,
                    id,
                    reason: "rgb transmission missing s=/v= dims".into(),
                });
                return;
            }
            // Expand RGB → RGBA so the renderer's textured-quad pipeline
            // only has to deal with one pixel format.
            let mut rgba = Vec::with_capacity(raw.len() / 3 * 4);
            for triple in raw.as_chunks::<3>().0 {
                rgba.extend_from_slice(triple);
                rgba.push(0xff);
            }
            (raw_width, raw_height, rgba)
        }
    };
    let _ = proxy.send_event(UserEvent::ImageDecoded {
        pane,
        id,
        width,
        height,
        place_row,
        place_col,
        cells_w,
        cells_h,
        z_index,
        offset_x,
        offset_y,
        rgba,
        display,
    });
}

/// Atomically remember which session this window is attached to so the
/// next ply launch can reattach to the same one instead of always picking
/// "default". Best-effort — failures are logged and ignored.
fn save_last_session(name: &str) {
    let path = crate::last_session_path();
    if let Err(e) = ply_config::private::write(&path, name) {
        tracing::warn!(error = %e, ?path, "couldn't persist last_session");
    }
}

/// The key mode the `sessions` action opens the sidebar in: the sessions
/// group you are already in (zellij's `Ctrl+o w`), else the keymap's
/// own — ply's `sessions`, which the zellij preset inherits. `None` for a
/// keymap with neither: a mode it doesn't define could not be left.
fn sessions_group_mode(keymap: &Keymap, current: Option<&str>) -> Option<String> {
    if let Some(m) = current
        && Group::of(m) == Some(Group::Sessions)
    {
        return Some(m.to_string());
    }
    ["sessions", "session"]
        .into_iter()
        .find(|m| keymap.has_mode(m))
        .map(str::to_string)
}

/// A tab action while the sidebar is up acts on its highlighted row, not
/// on the tab the window is in: `close tab` closes it (or asks first),
/// `rename tab` opens its edit field, `move tab` moves it. `None` for
/// any other action, or with the sidebar down, where the action does
/// what it always did. Retargeting the action rather than a key holds
/// in every preset and for any key it is bound to.
fn sidebar_tab_action(
    action: &Action,
    sb: Option<&mut Sidebar>,
) -> Option<crate::sidebar::Outcome> {
    let sb = sb?;
    Some(match action {
        Action::CloseTab => sb.close(),
        Action::RenameTab => sb.rename(),
        Action::MoveTab(dir) => sb.move_tab(tab_delta(*dir) as isize),
        _ => return None,
    })
}

/// Places a `move tab` action moves the tab.
fn tab_delta(dir: PDir) -> i32 {
    match dir {
        PDir::Left | PDir::Up => -1,
        PDir::Right | PDir::Down => 1,
    }
}

/// What the sidebar's decision sends plyd. This window's own tabs take
/// the indexed messages it always had; another session's go through the
/// `…In` messages, which name the session.
fn sidebar_msg(outcome: &crate::sidebar::Outcome) -> Option<ClientMsg> {
    use crate::sidebar::Outcome;
    Some(match outcome.clone() {
        Outcome::Delete(name) => ClientMsg::DeleteSession { name },
        Outcome::Close(t) if t.mine => ClientMsg::CloseWindow {
            index: Some(t.index),
        },
        Outcome::Close(t) => ClientMsg::CloseWindowIn {
            session: t.session,
            index: t.index,
        },
        Outcome::RenameTab(t, name) if t.mine => ClientMsg::RenameWindow {
            index: Some(t.index),
            name,
        },
        Outcome::RenameTab(t, name) => ClientMsg::RenameWindowIn {
            session: t.session,
            index: t.index,
            name,
        },
        Outcome::RenameSession { old, new } => ClientMsg::RenameSession { old, new },
        Outcome::Move { index, delta } => ClientMsg::MoveWindow {
            index: Some(index),
            delta: delta as i32,
        },
        Outcome::Pass | Outcome::Handled | Outcome::Jump(_) | Outcome::OpenRemote { .. } => {
            return None;
        }
    })
}

/// What `close tab` and `move tab` send with the sidebar down: the tab
/// the window is in (`index: None`), as they always did.
fn active_tab_msg(action: &Action) -> Option<ClientMsg> {
    match action {
        Action::CloseTab => Some(ClientMsg::CloseWindow { index: None }),
        Action::MoveTab(dir) => Some(ClientMsg::MoveWindow {
            index: None,
            delta: tab_delta(*dir),
        }),
        _ => None,
    }
}

/// How often the open sidebar asks for the session list.
const SIDEBAR_POLL: Duration = Duration::from_secs(1);

/// What the fullscreen action does next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FullscreenStep {
    EnterNative,
    ExitNative,
    /// macOS's simple fullscreen: the whole screen in this Space.
    EnterOverlay,
    ExitOverlay,
}

/// The fullscreen action: out of whichever fullscreen the window is in
/// (the config may have changed since it went in), else into the one
/// `[window] fullscreen` names. Overlay is macOS's; elsewhere it is the
/// native call.
fn fullscreen_step(
    mode: ply_config::Fullscreen,
    macos: bool,
    native_on: bool,
    overlay_on: bool,
) -> FullscreenStep {
    if native_on {
        FullscreenStep::ExitNative
    } else if overlay_on {
        FullscreenStep::ExitOverlay
    } else if macos && mode == ply_config::Fullscreen::Overlay {
        FullscreenStep::EnterOverlay
    } else {
        FullscreenStep::EnterNative
    }
}

/// The fullscreen action, whole: the step, from the window manager's word
/// (`real_on`, X11 only) where there is one and winit's (`winit_on`) where
/// not, and the `set_fullscreen` calls that make it.
fn fullscreen_plan(
    mode: ply_config::Fullscreen,
    macos: bool,
    winit_on: bool,
    real_on: Option<bool>,
    overlay_on: bool,
) -> (FullscreenStep, &'static [bool]) {
    let step = fullscreen_step(mode, macos, real_on.unwrap_or(winit_on), overlay_on);
    (step, native_calls(step, winit_on))
}

/// The fullscreen a re-exec carries: the one the window is in, native
/// first, as the fullscreen action leaves them (`fullscreen_step`). On X11
/// by the window manager's word (`real_on`), so a window someone else took
/// out comes back out, and one someone else put in comes back in.
fn carried_kind(
    real_on: Option<bool>,
    winit_on: bool,
    overlay_on: bool,
) -> Option<crate::follow::FullscreenKind> {
    if real_on.unwrap_or(winit_on) {
        Some(crate::follow::FullscreenKind::Native)
    } else if overlay_on {
        Some(crate::follow::FullscreenKind::Overlay)
    } else {
        None
    }
}

/// How a carried fullscreen comes back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Restore {
    Nothing,
    /// X11: the state is set before the window maps and asked for once it
    /// is shown, neither taking the keyboard (`wm_state`); winit's call
    /// once shown if the X server couldn't be asked in time.
    MapFullscreen,
    /// Enter it once the window is shown, by the key's own path
    /// (`take_fullscreen_step`): macOS can't overlay a window not yet on a
    /// screen (winit expects one), and its native fullscreen is a Space
    /// change.
    AfterShown(FullscreenStep),
}

/// `kind`: what the old window was in. `active`: it had the keyboard.
/// Only a window that had the keyboard comes back fullscreen. Going
/// fullscreen moves the keyboard to the window on some window managers
/// (Tatami focuses the window it is asked to make fullscreen), switches
/// Space or the menu bar on macOS, and winit's X11 call takes it outright:
/// a window that didn't have it comes back as a window instead, and the
/// key puts it in. Overlay is macOS's alone; anywhere else it is native.
fn restore_plan(
    kind: Option<crate::follow::FullscreenKind>,
    platform: crate::wm_state::Platform,
    active: bool,
) -> Restore {
    use crate::follow::FullscreenKind::{Native, Overlay};
    use crate::wm_state::Platform;
    match (kind, platform) {
        (None, _) | (Some(_), Platform::Other) => Restore::Nothing,
        (Some(_), _) if !active => Restore::Nothing,
        (Some(_), Platform::X11) => Restore::MapFullscreen,
        (Some(_), Platform::Wayland) => Restore::AfterShown(FullscreenStep::EnterNative),
        (Some(Native), Platform::MacOs) => Restore::AfterShown(FullscreenStep::EnterNative),
        (Some(Overlay), Platform::MacOs) => Restore::AfterShown(FullscreenStep::EnterOverlay),
    }
}

/// The geometry the new window is made with. Entered once shown, it is
/// made where it was before it went fullscreen, so that is where leaving
/// takes it (macOS and Wayland keep the frame they had). Otherwise the
/// geometry carried, as always: on X11 the screen-sized frame of the
/// fullscreen window, so it maps at the size it will have and the shells
/// are not resized twice; `leave_to` covers the way out.
fn creation_geometry(
    carried: Option<crate::follow::Geometry>,
    restore: Restore,
    before: Option<crate::follow::Geometry>,
) -> Option<crate::follow::Geometry> {
    match (restore, before) {
        (Restore::AfterShown(_), Some(b)) => Some(b),
        _ => carried,
    }
}

/// The window's size and place now, as a re-exec carries them.
fn geometry_of(window: &Window, maximized: bool) -> crate::follow::Geometry {
    let size = window.inner_size();
    crate::follow::Geometry {
        width: size.width,
        height: size.height,
        maximized,
        position: window.outer_position().ok().map(|p| (p.x, p.y)),
    }
}

/// The `set_fullscreen` calls (`true`: borderless, `false`: none) that take
/// the window `step` when winit believes it is fullscreen (`winit_on`).
/// winit drops a call that matches what it believes (`set_fullscreen_inner`
/// returns early when old == new), so where its belief is stale (`step`
/// was chosen from the window manager's word) the first call only brings
/// winit's copy round (a no-op request to the window manager, which is
/// already there), and the second is the one that acts. Where they agree,
/// as they always do off X11, it is the one call it always was.
fn native_calls(step: FullscreenStep, winit_on: bool) -> &'static [bool] {
    match (step, winit_on) {
        (FullscreenStep::EnterNative, false) => &[true],
        (FullscreenStep::EnterNative, true) => &[false, true],
        (FullscreenStep::ExitNative, true) => &[false],
        (FullscreenStep::ExitNative, false) => &[true, false],
        (FullscreenStep::EnterOverlay | FullscreenStep::ExitOverlay, _) => &[],
    }
}

/// Which group's sidebar should be up: the ⌘t / ⌘s group being in, at
/// the terminal (not under a picker or the palette), with `tab_bar =
/// "sidebar"` — or with any tab bar when the `sessions` action opened it.
fn sidebar_group(
    tab_bar: ply_config::TabBar,
    pinned: bool,
    at_terminal: bool,
    key_mode: Option<&str>,
) -> Option<Group> {
    let allowed = tab_bar == ply_config::TabBar::Sidebar || pinned;
    (allowed && at_terminal)
        .then(|| key_mode.and_then(Group::of))
        .flatten()
}

/// Which rows of a sessions ▸ tabs tree (the sidebar, the move-pane
/// picker) to show, and which to highlight first.
///
/// With no query it is the whole tree. A query matches session and tab
/// names, and lists the hits in tree order under their session (a
/// session hit brings its tabs along, so typing a session's name lists
/// what is in it). The best match is highlighted. `*` is accepted as a
/// wildcard; the matcher is fuzzy, so it already means "anything here".
///
/// Fuzzy means the letters must come in order, so "klugde" finds nothing
/// in "kludge". Two neighbouring letters swapped is the commonest slip, so
/// when the query finds nothing, each such swap is tried instead.
pub(crate) fn session_matches(
    rows: &[SessionRowKind],
    keys: &[String],
    query: &str,
    finder: &mut Finder,
) -> (Vec<RankedMatch>, usize) {
    let session_of = |r: &SessionRowKind| match *r {
        SessionRowKind::Session(si) | SessionRowKind::Tab(si, _) => si,
    };
    let query = query.replace('*', "");
    if query.trim().is_empty() {
        let matches = (0..rows.len())
            .map(|index| RankedMatch { index, score: 0 })
            .collect();
        return (matches, 0);
    }
    let mut score: Vec<Option<u32>> = vec![None; rows.len()];
    let mut rank = |q: &str, score: &mut Vec<Option<u32>>| {
        for m in finder.rank(keys, q) {
            let s = &mut score[m.index];
            *s = Some(s.map_or(m.score, |old| old.max(m.score)));
        }
    };
    rank(&query, &mut score);
    if score.iter().all(Option::is_none) {
        let chars: Vec<char> = query.chars().collect();
        for i in 1..chars.len() {
            if chars[i - 1] != chars[i] {
                let mut swapped = chars.clone();
                swapped.swap(i - 1, i);
                rank(&swapped.iter().collect::<String>(), &mut score);
            }
        }
    }
    // A hit keeps its session's header on screen, and a session hit
    // keeps its tabs.
    let mut keep: Vec<bool> = score.iter().map(Option::is_some).collect();
    let mut session_row = HashMap::new();
    for (i, r) in rows.iter().enumerate() {
        match *r {
            SessionRowKind::Session(si) => {
                session_row.entry(si).or_insert(i);
            }
            SessionRowKind::Tab(si, _) => {
                if session_row.get(&si).is_some_and(|&h| score[h].is_some()) {
                    keep[i] = true;
                }
            }
        }
        if score[i].is_some()
            && let Some(&h) = session_row.get(&session_of(r))
        {
            keep[h] = true;
        }
    }
    let matches: Vec<RankedMatch> = (0..rows.len())
        .filter(|&i| keep[i])
        .map(|index| RankedMatch {
            index,
            score: score[index].unwrap_or(0),
        })
        .collect();
    // The best hit, the first of equals; a kept parent is not a hit.
    let mut best: Option<(usize, u32)> = None;
    for (pos, m) in matches.iter().enumerate() {
        if let Some(s) = score[m.index]
            && best.is_none_or(|(_, b)| s > b)
        {
            best = Some((pos, s));
        }
    }
    (matches, best.map_or(0, |(pos, _)| pos))
}

/// What the peek's send field sends: `bytes` typed into `pane` of
/// `session` and no other (`SendInputTo`). `SendInput` would be copied
/// into every pane of a synchronized tab.
fn peek_send_msg(session: String, pane: PaneId, bytes: Vec<u8>) -> ClientMsg {
    ClientMsg::SendInputTo {
        session,
        pane: Some(pane),
        bytes,
    }
}

/// A tab as the peek names it: its name, or `tab 3` for one plyd
/// numbered by default.
fn peek_tab_name(index: usize, name: &str) -> String {
    if name.is_empty() || name == (index + 1).to_string() {
        format!("tab {}", index + 1)
    } else {
        name.to_string()
    }
}

/// `path` with the home directory as `~`, for the peek's title.
fn home_short(path: &str) -> String {
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() && path.starts_with(&home) => {
            let rest = &path[home.len()..];
            if rest.is_empty() || rest.starts_with('/') {
                format!("~{rest}")
            } else {
                path.to_string()
            }
        }
        _ => path.to_string(),
    }
}

/// The peek's panel for the pane `v` shows, and the crop of its replica
/// the panel's screen holds, in a grid of `grid` (cols, rows).
fn peek_geometry(
    term: &Term,
    v: &crate::peek::View,
    (grid_cols, grid_rows): (u16, u16),
) -> (crate::peek::Layout, crate::peek::Crop) {
    let (rows, cols) = term.size();
    let layout = crate::peek::view_layout(grid_cols, grid_rows, rows, cols);
    let crop = crate::peek::crop(
        term.abs_rows(),
        (rows, cols),
        (layout.screen.h, layout.screen.w),
        v.up,
        v.left,
    );
    (layout, crop)
}

/// The peek as the renderer draws it this frame: the picker's card, or
/// the pane's panel with its replica borrowed (never copied or resized).
fn peek_overlay<'a>(
    peek: &crate::peek::Peek,
    panes: &'a HashMap<PaneId, Term>,
    ordered: &[crate::peek::Candidate],
    grid: (u16, u16),
) -> Option<PeekOverlay<'a>> {
    use crate::peek::Peek;
    match peek {
        Peek::Pick(p) => {
            let rows = crate::peek::filter(ordered, &p.query.text);
            let layout = crate::peek::picker_layout(grid.0, grid.1, rows.len());
            let card = crate::peek::picker_card(p, &rows, &layout);
            Some(PeekOverlay {
                layout,
                card,
                view: None,
            })
        }
        Peek::Show(v) => {
            let term = panes.get(&v.pane)?;
            let (layout, crop) = peek_geometry(term, v, grid);
            let who = ordered.iter().find(|c| c.pane == v.pane);
            let card = crate::peek::view_card(v, who, &crop, &layout);
            Some(PeekOverlay {
                layout,
                card,
                view: Some(PeekView {
                    pane: v.pane,
                    term,
                    crop,
                }),
            })
        }
    }
}

/// A key as the peek reads it (`peek::Key`). A character typed with ⌘
/// or Ctrl held is a chord, not text, and does nothing there; ⌥ and ⌘
/// arrows move by words and to the ends, as in the other fields.
fn peek_key(key: &winit::keyboard::Key, mods: ModifiersState) -> crate::peek::Key {
    use crate::peek::Key as P;
    use winit::keyboard::{Key as WKey, NamedKey};
    let chord = mods.super_key() || mods.control_key();
    match key {
        WKey::Named(NamedKey::Escape) => P::Esc,
        WKey::Named(NamedKey::Enter) => P::Enter,
        WKey::Named(NamedKey::Tab) if mods.shift_key() => P::BackTab,
        WKey::Named(NamedKey::Tab) => P::Tab,
        WKey::Named(NamedKey::ArrowUp) => P::Up,
        WKey::Named(NamedKey::ArrowDown) => P::Down,
        WKey::Named(NamedKey::ArrowLeft) if mods.super_key() => P::Home,
        WKey::Named(NamedKey::ArrowRight) if mods.super_key() => P::End,
        WKey::Named(NamedKey::ArrowLeft) if mods.alt_key() => P::WordLeft,
        WKey::Named(NamedKey::ArrowRight) if mods.alt_key() => P::WordRight,
        WKey::Named(NamedKey::ArrowLeft) => P::Left,
        WKey::Named(NamedKey::ArrowRight) => P::Right,
        WKey::Named(NamedKey::PageUp) => P::PageUp,
        WKey::Named(NamedKey::PageDown) => P::PageDown,
        WKey::Named(NamedKey::Home) => P::Home,
        WKey::Named(NamedKey::End) => P::End,
        WKey::Named(NamedKey::Backspace) => P::Backspace,
        WKey::Named(NamedKey::Delete) => P::Delete,
        WKey::Named(NamedKey::Space) if !chord => P::Char(' '),
        // One key, one character: a dead key's or an input method's
        // several arrive as a paste of them.
        WKey::Character(s) if !chord => {
            let mut chars = s.chars().filter(|c| !c.is_control());
            match (chars.next(), chars.next()) {
                (Some(c), None) => P::Char(c),
                (Some(_), Some(_)) => P::Paste(s.to_string()),
                _ => P::Other,
            }
        }
        _ => P::Other,
    }
}

/// What a key did to a one-line editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LineEdit {
    Ignored,
    Moved,
    Changed,
}

/// One-line editing shared by the rename editor and the finder's input:
/// `text` with a byte `cursor`. ←/→ move a character, ⌥←/⌥→ a word,
/// ⌘←/⌘→ and Home/End to the ends; Backspace and forward Delete take
/// the character on their side. A character typed with ⌘ or Ctrl held
/// is a chord, not text, and control characters never go in.
fn edit_line(
    text: &mut String,
    cursor: &mut usize,
    key: &winit::keyboard::Key,
    mods: ModifiersState,
) -> LineEdit {
    use winit::keyboard::{Key as WKey, NamedKey};
    let chord = mods.super_key() || mods.control_key();
    let at = (*cursor).min(text.len());
    match key {
        WKey::Named(NamedKey::ArrowLeft) => {
            *cursor = if mods.super_key() {
                0
            } else if mods.alt_key() {
                prev_word(text, at)
            } else {
                prev_char(text, at)
            };
            LineEdit::Moved
        }
        WKey::Named(NamedKey::ArrowRight) => {
            *cursor = if mods.super_key() {
                text.len()
            } else if mods.alt_key() {
                next_word(text, at)
            } else {
                next_char(text, at)
            };
            LineEdit::Moved
        }
        WKey::Named(NamedKey::Home) => {
            *cursor = 0;
            LineEdit::Moved
        }
        WKey::Named(NamedKey::End) => {
            *cursor = text.len();
            LineEdit::Moved
        }
        WKey::Named(NamedKey::Backspace) => {
            if at == 0 {
                return LineEdit::Moved;
            }
            let from = if mods.alt_key() {
                prev_word(text, at)
            } else {
                prev_char(text, at)
            };
            text.replace_range(from..at, "");
            *cursor = from;
            LineEdit::Changed
        }
        WKey::Named(NamedKey::Delete) => {
            if at >= text.len() {
                return LineEdit::Moved;
            }
            let to = if mods.alt_key() {
                next_word(text, at)
            } else {
                next_char(text, at)
            };
            text.replace_range(at..to, "");
            *cursor = at;
            LineEdit::Changed
        }
        WKey::Named(NamedKey::Space) if !chord => {
            text.insert(at, ' ');
            *cursor = at + 1;
            LineEdit::Changed
        }
        WKey::Character(s) if !chord => {
            let mut buf = [0u8; 4];
            let mut c_at = at;
            for c in s.chars().filter(|c| !c.is_control()) {
                let enc = c.encode_utf8(&mut buf);
                text.insert_str(c_at, enc);
                c_at += enc.len();
            }
            *cursor = c_at;
            if c_at == at {
                LineEdit::Ignored
            } else {
                LineEdit::Changed
            }
        }
        _ => LineEdit::Ignored,
    }
}

fn prev_char(text: &str, at: usize) -> usize {
    text[..at]
        .char_indices()
        .last()
        .map(|(i, _)| i)
        .unwrap_or(0)
}

fn next_char(text: &str, at: usize) -> usize {
    text[at..]
        .chars()
        .next()
        .map(|c| at + c.len_utf8())
        .unwrap_or(text.len())
}

/// Back over any spaces, then over the word before them.
fn prev_word(text: &str, at: usize) -> usize {
    let head = &text[..at];
    let trimmed = head.trim_end_matches(' ');
    trimmed.rfind(' ').map(|i| i + 1).unwrap_or(0)
}

/// Forward over any spaces, then to the end of the word after them.
fn next_word(text: &str, at: usize) -> usize {
    let tail = &text[at..];
    let skipped = tail.len() - tail.trim_start_matches(' ').len();
    let rest = &tail[skipped..];
    at + skipped + rest.find(' ').unwrap_or(rest.len())
}

/// What the tab rename editor starts with: the tab's name, or nothing for
/// an unnamed tab — its name is the daemon's index placeholder, and
/// seeding "3" would only make the user delete it first.
fn editable_tab_name(wi: usize, name: &str) -> String {
    if name.is_empty() || name == (wi + 1).to_string() {
        String::new()
    } else {
        name.to_string()
    }
}

/// A pause in typing this long lets the sweep rebuild fonts and atlas;
/// while keys come faster it looks again after the same time.
const SWEEP_IDLE: std::time::Duration = std::time::Duration::from_secs(5);

/// How long the file picker reuses its last walk.
const WALK_REUSE: std::time::Duration = std::time::Duration::from_secs(60);

/// The window's own small caches, swept (`App::sweep`): the file
/// picker's last walk (reused for `WALK_REUSE`, then only memory: a big
/// repository's is tens of MB), when each pane's AI context file was
/// last written (only the last 500 ms matter), and toasts and notices a
/// day old.
fn sweep_app_caches(
    now: Instant,
    walk_cache: &mut Option<(std::path::PathBuf, Instant, Arc<Vec<String>>)>,
    ctx_written_at: &mut HashMap<PaneId, Instant>,
    toasts: &mut crate::toast::Toasts,
) {
    if walk_cache
        .as_ref()
        .is_some_and(|(_, at, _)| now.saturating_duration_since(*at) >= WALK_REUSE)
    {
        *walk_cache = None;
    }
    ctx_written_at.retain(|_, at| !crate::age::stale(*at, now));
    toasts.sweep(now);
}

/// Every pane of a tab, on screen or not: the tree's leaves (a zoom's
/// hidden ones and collapsed stack members included) and its floats,
/// their layer up or not. What "the tab the user is on" means for a
/// toast, where `current_layout` is only what is drawn.
fn tab_panes(tree: Option<&PaneTree>, floats: &[(PaneId, ply_mux::Rect)]) -> Vec<PaneId> {
    let mut v = tree.map(ply_mux::leaves).unwrap_or_default();
    v.extend(floats.iter().map(|(p, _)| *p));
    v
}

/// A tab's name, or "Tab 3" for an unnamed one (the daemon names them by
/// index).
pub(crate) fn tab_label(wi: usize, name: &str) -> String {
    if name.is_empty() || name == (wi + 1).to_string() {
        format!("Tab {}", wi + 1)
    } else {
        name.to_string()
    }
}

/// Daemons older than protocol 10 send panes without tabs; show them as
/// one tab so the picker's session → tab → pane shape holds.
fn normalize_session_tabs(
    mut list: Vec<ply_protocol::SessionInfo>,
) -> Vec<ply_protocol::SessionInfo> {
    for s in &mut list {
        if s.windows.is_empty() && !s.panes.is_empty() {
            s.windows.push(ply_protocol::WindowSummary {
                index: 0,
                name: String::new(),
                active: true,
                panes: s.panes.clone(),
            });
        }
    }
    list
}

/// How much of a failed command's output `fix last` sends: the tail is
/// where the error is, and the seed travels in an environment variable.
const FIX_LAST_MAX_LINES: usize = 200;

/// The first turn `fix last` sends; the seed is its context.
const FIX_LAST_ASK: &str =
    "This command failed. Reply with only the corrected command in one shell code block.";

/// The context `fix last` hands the AI pane for the focused pane's last
/// command, or the toast that says why there's nothing to send. It
/// refuses without OSC 133 marks (no way to know what ran), while a
/// command is still running (the marks describe that one), and when the
/// last command succeeded.
/// What the history and directory pickers type.
#[derive(Debug, Clone, Copy)]
enum Pick<'a> {
    /// A command from the history; `run` adds the Enter.
    Command { cmd: &'a str, run: bool },
    /// `cd` there, and Enter.
    Cd(&'a str),
}

/// The bytes a history / directory pick sends to pane `t`, or why it sends
/// none. Only into a shell sitting at its prompt by its own OSC 133 marks:
/// a pane with no marks could be running anything (vim, ssh, a REPL), and
/// one between `C` and `D` is running a command that would read the line.
///
/// It starts with ^U, so the pick replaces whatever was half-typed on the
/// line (zsh keeps it on the kill ring: ^Y brings it back) instead of
/// being appended to it and run as one garbled command. The text goes as a
/// bracketed paste, so a multi-line command arrives as one edit and its
/// newlines don't run it line by line.
fn picker_input(t: &Term, pick: Pick<'_>) -> Result<Vec<u8>, String> {
    if !t.has_prompt_marks() {
        return Err("this pane has no shell integration; not typing into it".into());
    }
    if !t.at_prompt() {
        return Err("a command is running in this pane; not typing into it".into());
    }
    let (text, enter) = match pick {
        Pick::Command { cmd, run } => (cmd.to_string(), run),
        Pick::Cd(dir) => (format!("cd -- {}", sh_single_quote(dir)), true),
    };
    let mut out = vec![0x15];
    if t.bracketed_paste() {
        out.extend_from_slice(b"\x1b[200~");
        out.extend_from_slice(text.replace("\x1b[201~", "").as_bytes());
        out.extend_from_slice(b"\x1b[201~");
    } else if text.chars().any(char::is_control) {
        return Err("the shell isn't taking pastes; not typing a multi-line command".into());
    } else {
        out.extend_from_slice(text.as_bytes());
    }
    if enter {
        out.push(b'\r');
    }
    Ok(out)
}

/// `s` as one zsh (or any POSIX shell) word: single quotes, each `'` in it
/// closed, escaped and reopened.
fn sh_single_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// One history picker row: the command on one line, then (after an em
/// space the row styler splits on) a `✗ <status>` badge for a failure and
/// the directory it ran in.
fn history_row_text(r: &ply_protocol::HistoryItem) -> String {
    let mut cmd: String = r
        .cmd
        .chars()
        .map(|c| match c {
            '\n' => '↵',
            '\u{2003}' => ' ',
            c if c.is_control() => ' ',
            c => c,
        })
        .take(160)
        .collect();
    if r.cmd.chars().count() > 160 {
        cmd.push('…');
    }
    let badge = match r.exit {
        Some(code) if code != 0 => format!("✗ {code}  "),
        _ => String::new(),
    };
    let dir = display_path(std::path::Path::new(&r.cwd));
    format!("{cmd}\u{2003}{badge}{dir}")
}

/// The history picker's side column: the whole command, where and when.
fn history_preview(r: &ply_protocol::HistoryItem) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let ago = match now.saturating_sub(r.ts) {
        s if s < 60 => "just now".to_string(),
        s if s < 3600 => format!("{} min ago", s / 60),
        s if s < 86_400 => format!("{} h ago", s / 3600),
        s => format!("{} d ago", s / 86_400),
    };
    let status = match r.exit {
        Some(0) => "ok".to_string(),
        Some(code) => format!("exit {code}"),
        None => "no status".to_string(),
    };
    format!(
        "{}\n\nin {}\n{status} · {ago} · session {}",
        r.cmd,
        display_path(std::path::Path::new(&r.cwd)),
        r.session
    )
}

fn fix_last_seed(t: &Term) -> Result<String, String> {
    if !t.has_prompt_marks() {
        return Err("no prompt marks (shell integration not active)".into());
    }
    if !t.at_prompt() {
        return Err("a command is still running — fix it once it ends".into());
    }
    let code = match t.last_exit_status() {
        Some(0) => return Err("nothing to fix — the last command succeeded".into()),
        Some(c) => c,
        None => return Err("nothing to fix — no command has finished yet".into()),
    };
    let mut out = String::new();
    match t.last_command() {
        Some(cmd) => out.push_str(&format!("command: {cmd}\n")),
        // A shell without cmdline_url: the output alone still helps.
        None => out.push_str("command: (not reported by the shell)\n"),
    }
    out.push_str(&format!("exit status: {code}\n"));
    if let Some(cwd) = t.cwd() {
        out.push_str(&format!("cwd: {cwd}\n"));
    }
    let output = t.last_command_output().unwrap_or_default();
    let lines: Vec<&str> = output.trim_end().lines().collect();
    let tail = &lines[lines.len().saturating_sub(FIX_LAST_MAX_LINES)..];
    if lines.len() > tail.len() {
        out.push_str(&format!(
            "output (last {} of {} lines):\n",
            tail.len(),
            lines.len()
        ));
    } else {
        out.push_str("output:\n");
    }
    for l in tail {
        out.push_str(l);
        out.push('\n');
    }
    Ok(out)
}

/// A key's answer to a `Mode::Confirm` question: `Some(true)` yes,
/// `Some(false)` no, `None` not an answer (the question stays up). Esc
/// and `n` always say no. The clipboard prompt takes only `y`, and not
/// in its first `CLIPBOARD_PROMPT_ARM`, because it opens on its own
/// while the user may be typing into a shell.
fn confirm_verdict(
    action: ConfirmAction,
    key: &winit::keyboard::Key,
    now: Instant,
) -> Option<bool> {
    use winit::keyboard::{Key as WKey, NamedKey};
    let is_char = |want: char| {
        matches!(
            key,
            WKey::Character(s) if s.chars().next().is_some_and(|c| c.eq_ignore_ascii_case(&want))
        )
    };
    if matches!(key, WKey::Named(NamedKey::Escape)) || is_char('n') {
        return Some(false);
    }
    let yes = match action {
        ConfirmAction::ClearAllSessions => {
            is_char('y') || matches!(key, WKey::Named(NamedKey::Enter))
        }
        ConfirmAction::ClipboardRead { opened } => {
            is_char('y') && now.saturating_duration_since(opened) >= CLIPBOARD_PROMPT_ARM
        }
    };
    yes.then_some(true)
}

/// A pane as the clipboard prompt names it: its label or number, then
/// what runs in it and its title. Over ssh the program is `ssh` and the
/// title, set by the remote shell, usually names the host. `summary` is
/// the session list's row for it, only as fresh as the last
/// `ListSessions`, so the live terminal title wins over the row's copy.
fn pane_identity(
    id: PaneId,
    name: Option<&str>,
    summary: Option<&ply_protocol::PaneSummary>,
    live_title: Option<&str>,
) -> String {
    let name = name
        .filter(|n| !n.is_empty())
        .or_else(|| summary.map(|s| s.name.as_str()).filter(|n| !n.is_empty()));
    let label = match (name, summary) {
        (Some(n), _) => format!("pane “{n}”"),
        (None, Some(s)) => format!("pane {}", s.index),
        (None, None) => format!("pane {}", id.0),
    };
    let title = live_title
        .filter(|t| !t.is_empty())
        .or_else(|| summary.map(|s| s.title.as_str()));
    let mut about: Vec<String> = Vec::new();
    if let Some(p) = summary
        .map(|s| s.process.as_str())
        .filter(|p| !p.is_empty())
    {
        about.push(p.to_string());
    }
    if let Some(t) = title.filter(|t| !t.is_empty() && !about.iter().any(|a| a == t)) {
        // The title is the program's to set and can be long; the sheet's
        // title row is one line.
        let short: String = t.chars().take(48).collect();
        about.push(if short.len() < t.len() {
            format!("{short}…")
        } else {
            short
        });
    }
    if about.is_empty() {
        label
    } else {
        format!("{label} ({})", about.join(" · "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_windows_small_caches_let_go_of_what_went_unused() {
        let t0 = Instant::now();
        let hour = std::time::Duration::from_secs(3600);
        let mut walk = Some((PathBuf::from("/repo"), t0, Arc::new(vec!["a".to_string()])));
        let mut ctx: HashMap<PaneId, Instant> = HashMap::new();
        ctx.insert(PaneId(1), t0);
        ctx.insert(PaneId(2), t0 + 20 * hour);
        let mut toasts = crate::toast::Toasts::new();
        // Within its reuse window the walk stays; past it, it is only
        // memory and goes at the next sweep.
        sweep_app_caches(t0 + WALK_REUSE / 2, &mut walk, &mut ctx, &mut toasts);
        assert!(walk.is_some());
        sweep_app_caches(t0 + 25 * hour, &mut walk, &mut ctx, &mut toasts);
        assert!(walk.is_none());
        assert!(!ctx.contains_key(&PaneId(1)), "written 25 h ago");
        assert!(ctx.contains_key(&PaneId(2)), "written 5 h ago");
    }

    /// A stack's slot is its content and its title bars, so the
    /// dividers go round the bars too; another stack's bars stay out.
    #[test]
    fn a_stacks_slot_takes_in_its_title_bars() {
        use ply_mux::{PaneTree, Rect};
        let (a, b, c) = (PaneId(1), PaneId(2), PaneId(3));
        // a | (b over c, stacked with c showing)
        let mut t = PaneTree::single(a);
        assert!(t.split(a, b, ply_protocol::SplitDir::Vertical));
        assert!(t.split(b, c, ply_protocol::SplitDir::Horizontal));
        assert!(t.stack_with_sibling(c));
        let full = Rect::new(0, 0, 80, 24);
        let bars = ply_mux::stack_bars(&t, full);
        let layout = t.layout(full);
        let (_, content) = *layout.iter().find(|(id, _)| *id == c).unwrap();
        assert_eq!(content, Rect::new(40, 1, 40, 23), "one bar above");
        let (members, _) = t.stack_of(c).unwrap();
        assert_eq!(
            stack_slot(content, &bars, members),
            Rect::new(40, 0, 40, 24)
        );
        // `a` is no stack's: its bars are none of these.
        assert_eq!(
            stack_slot(Rect::new(0, 0, 40, 24), &bars, &[a]),
            Rect::new(0, 0, 40, 24)
        );
    }

    /// The tab a toast is about is the whole tab: a collapsed stack
    /// member and a float (its layer up or not) are on it though not
    /// drawn, so a notice from one is about the tab the user is on.
    #[test]
    fn the_tab_the_user_is_on_is_every_pane_of_it() {
        use ply_mux::{PaneTree, Rect};
        let (a, b, c, f) = (PaneId(1), PaneId(2), PaneId(3), PaneId(9));
        let mut t = PaneTree::single(a);
        assert!(t.split(a, b, ply_protocol::SplitDir::Vertical));
        assert!(t.split(b, c, ply_protocol::SplitDir::Horizontal));
        assert!(t.stack_with_sibling(c));
        let drawn: Vec<PaneId> = t
            .layout(Rect::new(0, 0, 80, 24))
            .into_iter()
            .map(|(p, _)| p)
            .collect();
        let hidden = if drawn.contains(&b) { c } else { b };
        assert!(!drawn.contains(&hidden), "one stack member is not drawn");
        let mut on_tab = tab_panes(Some(&t), &[(f, Rect::new(10, 5, 20, 8))]);
        on_tab.sort();
        assert_eq!(on_tab, [a, b, c, f]);
        assert!(tab_panes(None, &[]).is_empty());
    }

    #[test]
    fn focus_in_key_presses_are_not_typed() {
        // A real press types; the presses X11 winit makes up for keys
        // held when focus comes back (a prompt's grab ending) do not, nor
        // does any release.
        assert!(is_typed_press(ElementState::Pressed, false));
        assert!(!is_typed_press(ElementState::Pressed, true));
        assert!(!is_typed_press(ElementState::Released, false));
        assert!(!is_typed_press(ElementState::Released, true));
    }

    #[test]
    fn a_window_closes_when_its_own_session_ends() {
        // Its own session gone (the last shell exited): the window goes,
        // rather than sit on the dead pane.
        assert!(session_end_closes_window(Some("work"), "work"));
        // Another session deleted from the sidebar: the window stays.
        assert!(!session_end_closes_window(Some("work"), "scratch"));
        // A window still at the picker is on no session.
        assert!(!session_end_closes_window(None, "work"));
    }

    #[test]
    fn surface_out_of_step_with_the_window() {
        use winit::dpi::PhysicalSize;
        // The X11 case: configured for half the monitor, window back to
        // all of it.
        assert!(surface_out_of_step(
            (1278, 1417),
            PhysicalSize::new(2558, 1417)
        ));
        assert!(surface_out_of_step(
            (2558, 1417),
            PhysicalSize::new(2558, 1400)
        ));
        assert!(!surface_out_of_step(
            (2558, 1417),
            PhysicalSize::new(2558, 1417)
        ));
        // `Renderer::resize` stores 1×1 for a zero size: that's in step.
        assert!(!surface_out_of_step((1, 1), PhysicalSize::new(0, 0)));
    }

    #[test]
    fn a_heal_on_request_reconfigures_even_at_the_same_size() {
        use winit::dpi::PhysicalSize;
        let size = PhysicalSize::new(2558, 1417);
        // The periodic check leaves a surface that fits alone…
        assert!(!surface_heal_due(false, (2558, 1417), size));
        assert!(surface_heal_due(false, (1278, 1417), size));
        // …`ply window heal` reconfigures it anyway, and the renderer
        // takes a same-size request as a configure due.
        assert!(surface_heal_due(true, (2558, 1417), size));
        assert_eq!(
            crate::render::surface_configure((2558, 1417), size, true),
            Some((2558, 1417))
        );
        assert_eq!(
            crate::render::surface_configure((2558, 1417), size, false),
            None
        );
        assert_eq!(
            crate::render::surface_configure((1278, 1417), size, false),
            Some((2558, 1417))
        );
        assert_eq!(
            crate::render::surface_configure((1, 1), PhysicalSize::new(0, 0), true),
            Some((1, 1))
        );
    }

    /// A pane whose shell ran `cmd` (reported via cmdline_url), printed
    /// `n` numbered lines and exited with `code`, then drew a new prompt.
    fn ran(cmd: &str, n: usize, code: i32) -> Term {
        let mut t = Term::new(10, 40);
        t.feed(b"\x1b]133;A\x1b\\$ \x1b]133;B\x1b\\x\r\n");
        t.feed(format!("\x1b]133;C;cmdline_url={cmd}\x1b\\").as_bytes());
        for i in 0..n {
            t.feed(format!("out {i}\r\n").as_bytes());
        }
        t.feed(format!("\x1b]133;D;{code}\x1b\\\x1b]133;A\x1b\\$ ").as_bytes());
        t
    }

    #[test]
    fn fix_last_seeds_the_command_status_and_output_tail() {
        let seed = fix_last_seed(&ran("git%20psuh%20origin", 500, 1)).unwrap();
        assert!(seed.contains("command: git psuh origin\n"), "{seed}");
        assert!(seed.contains("exit status: 1\n"), "{seed}");
        assert!(seed.contains("output (last 200 of 500 lines):\n"), "{seed}");
        let outs: Vec<&str> = seed.lines().filter(|l| l.starts_with("out ")).collect();
        assert_eq!(outs.len(), FIX_LAST_MAX_LINES);
        assert_eq!(outs.first(), Some(&"out 300"));
        assert_eq!(outs.last(), Some(&"out 499"));
        // A short output goes whole, without the "last N of M" note.
        let seed = fix_last_seed(&ran("make", 3, 2)).unwrap();
        assert!(seed.contains("output:\nout 0\nout 1\nout 2\n"), "{seed}");
    }

    #[test]
    fn fix_last_refuses_when_there_is_nothing_to_fix() {
        // Success: the action returns this toast before any AI pane spawns.
        let e = fix_last_seed(&ran("ls", 2, 0)).unwrap_err();
        assert!(e.contains("nothing to fix"), "{e}");
        // No shell integration: no way to know what ran.
        let mut t = Term::new(4, 20);
        t.feed(b"$ false\r\n$ ");
        assert!(fix_last_seed(&t).unwrap_err().contains("no prompt marks"));
        // Still running: the marks describe the running command.
        let mut t = ran("false", 1, 1);
        t.feed(b"\x1b]133;B\x1b\\sleep 9\x1b]133;C;cmdline_url=sleep%209\x1b\\");
        assert!(fix_last_seed(&t).unwrap_err().contains("still running"));
    }

    /// A shell sitting at its prompt (`A`, input mark `B`), bracketed paste
    /// on as zle turns it on, after one finished command.
    fn at_prompt() -> Term {
        let mut t = ran("true", 0, 0);
        t.feed(b"\x1b]133;B\x1b\\\x1b[?2004h");
        t
    }

    /// Plan test 9: a pick types only into a shell at its prompt. A pane
    /// running `sleep 30` gets nothing and the reason comes back as the
    /// toast; so does a pane without prompt marks, which could be running
    /// anything.
    #[test]
    fn history_pick_types_only_at_a_prompt() {
        let mut busy = at_prompt();
        busy.feed(b"sleep 30\r\n\x1b]133;C;cmdline_url=sleep%2030\x1b\\");
        for pick in [
            Pick::Command {
                cmd: "ls",
                run: true,
            },
            Pick::Cd("/tmp"),
        ] {
            let e = picker_input(&busy, pick).unwrap_err();
            assert!(e.contains("running"), "{e}");
        }
        let mut bare = Term::new(4, 20);
        bare.feed(b"$ ");
        let e = picker_input(
            &bare,
            Pick::Command {
                cmd: "ls",
                run: false,
            },
        )
        .unwrap_err();
        assert!(e.contains("no shell integration"), "{e}");

        // At the prompt: ^U, the text as one paste, and Enter only when
        // asked (⇧Enter) or for a cd.
        let t = at_prompt();
        assert_eq!(
            picker_input(
                &t,
                Pick::Command {
                    cmd: "make\ntest",
                    run: false
                }
            )
            .unwrap(),
            b"\x15\x1b[200~make\ntest\x1b[201~"
        );
        assert_eq!(
            picker_input(
                &t,
                Pick::Command {
                    cmd: "ls",
                    run: true
                }
            )
            .unwrap(),
            b"\x15\x1b[200~ls\x1b[201~\r"
        );
        assert_eq!(
            picker_input(&t, Pick::Cd("/tmp/it's here")).unwrap(),
            b"\x15\x1b[200~cd -- '/tmp/it'\\''s here'\x1b[201~\r"
        );
        // Without bracketed paste a one-line pick goes as plain keys; a
        // multi-line one would run line by line, so it doesn't go at all.
        let mut plain = ran("true", 0, 0);
        assert_eq!(
            picker_input(&plain, Pick::Cd("/a b")).unwrap(),
            b"\x15cd -- '/a b'\r"
        );
        plain.feed(b"\x1b[?2004l");
        assert!(
            picker_input(
                &plain,
                Pick::Command {
                    cmd: "a\nb",
                    run: false
                }
            )
            .is_err()
        );
    }

    /// `'` closes the quote, an escaped `'`, reopens: what zsh reads back
    /// is the directory exactly.
    #[test]
    fn sh_single_quote_survives_zsh() {
        let dir = "/tmp/a 'b' $HOME `x` \\ \"q\"";
        assert_eq!(sh_single_quote("plain"), "'plain'");
        let zsh = ["/bin/zsh", "/usr/bin/zsh"]
            .into_iter()
            .find(|p| std::path::Path::new(p).exists());
        let Some(zsh) = zsh else { return };
        let out = std::process::Command::new(zsh)
            .args(["-f", "-c"])
            .arg(format!("print -rn -- {}", sh_single_quote(dir)))
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), dir);
    }

    #[test]
    fn history_rows_show_command_badge_and_dir() {
        let item = |cmd: &str, exit| ply_protocol::HistoryItem {
            ts: 1,
            session: "s".into(),
            cwd: "/var/tmp".into(),
            cmd: cmd.into(),
            exit,
        };
        assert_eq!(
            history_row_text(&item("make test", Some(2))),
            "make test\u{2003}✗ 2  /var/tmp"
        );
        assert_eq!(
            history_row_text(&item("for x in a b\ndo echo $x; done", Some(0))),
            "for x in a b↵do echo $x; done\u{2003}/var/tmp"
        );
        // The picker keeps the daemon's newest-first order as it filters.
        let mut fs = FinderState::new_history(FinderKind::History);
        fs.set_history(vec![item("git push", Some(0)), item("git pull", Some(1))]);
        fs.input = "git".into();
        fs.rerank(&mut Finder::new());
        let order: Vec<usize> = fs.matches.iter().map(|m| m.index).collect();
        assert_eq!(order, [0, 1]);
        assert!(!fs.pending);
    }

    /// The history pickers are things you type into: the help's Type
    /// section names them with the chords the keymap really binds.
    #[test]
    fn help_types_into_the_history_pickers() {
        let help = crate::help::build(&Keymap::preset("ply"));
        let typed: Vec<&str> = help
            .rows()
            .into_iter()
            .filter(|r| r.section == klug_help::Section::Type)
            .map(|r| r.keys.as_str())
            .collect();
        assert!(typed.contains(&"cmd+g r"), "{typed:?}");
        assert!(typed.contains(&"cmd+g d"), "{typed:?}");
    }

    #[test]
    fn clipboard_prompt_takes_only_a_deliberate_y() {
        use winit::keyboard::{Key, NamedKey, SmolStr};
        let opened = Instant::now();
        let ask = ConfirmAction::ClipboardRead { opened };
        let later = opened + CLIPBOARD_PROMPT_ARM;
        let ch = |c: &str| Key::Character(SmolStr::new(c));
        assert_eq!(confirm_verdict(ask, &ch("y"), later), Some(true));
        assert_eq!(confirm_verdict(ask, &ch("Y"), later), Some(true));
        // A `y` typed for the shell just as the prompt opened is not one.
        assert_eq!(confirm_verdict(ask, &ch("y"), opened), None);
        // Nor is Enter, which ends every command line.
        assert_eq!(
            confirm_verdict(ask, &Key::Named(NamedKey::Enter), later),
            None
        );
        assert_eq!(confirm_verdict(ask, &ch("x"), later), None);
        // No needs no deliberation.
        assert_eq!(confirm_verdict(ask, &ch("n"), opened), Some(false));
        assert_eq!(
            confirm_verdict(ask, &Key::Named(NamedKey::Escape), opened),
            Some(false)
        );
        // The destructive confirm is as it was.
        let clear = ConfirmAction::ClearAllSessions;
        assert_eq!(
            confirm_verdict(clear, &Key::Named(NamedKey::Enter), opened),
            Some(true)
        );
        assert_eq!(confirm_verdict(clear, &ch("y"), opened), Some(true));
        assert_eq!(confirm_verdict(clear, &ch("n"), opened), Some(false));
    }

    #[test]
    fn clipboard_prompt_names_the_asking_pane() {
        let mut row = session("s", &[("1", &["zsh", "vg@box: ~/src"])], 0).panes[1].clone();
        row.process = "ssh".into();
        // The program and the host the remote shell put in the title.
        assert_eq!(
            pane_identity(row.id, None, Some(&row), Some("vg@box: ~/src")),
            "pane 2 (ssh · vg@box: ~/src)"
        );
        // The live title is newer than the session list's.
        assert_eq!(
            pane_identity(row.id, None, Some(&row), Some("vg@other: ~")),
            "pane 2 (ssh · vg@other: ~)"
        );
        // A label the user gave it; a title that only repeats the program.
        assert_eq!(
            pane_identity(row.id, Some("prod"), Some(&row), Some("ssh")),
            "pane “prod” (ssh)"
        );
        // A pane the session list hasn't caught up with yet.
        assert_eq!(pane_identity(PaneId(7), None, None, None), "pane 7");
        let long = "x".repeat(80);
        assert_eq!(
            pane_identity(PaneId(7), None, None, Some(&long)),
            format!("pane 7 ({}…)", "x".repeat(48))
        );
    }

    fn session(name: &str, tabs: &[(&str, &[&str])], first_id: u64) -> ply_protocol::SessionInfo {
        let mut id = first_id;
        let windows: Vec<ply_protocol::WindowSummary> = tabs
            .iter()
            .enumerate()
            .map(|(wi, (tab, titles))| ply_protocol::WindowSummary {
                index: wi as u32,
                name: tab.to_string(),
                active: wi == 0,
                panes: titles
                    .iter()
                    .enumerate()
                    .map(|(pi, title)| {
                        id += 1;
                        ply_protocol::PaneSummary {
                            id: PaneId(id),
                            title: title.to_string(),
                            index: pi as u32 + 1,
                            cwd: String::new(),
                            process: String::new(),
                            idle: false,
                            focused: false,
                            name: String::new(),
                            floating: false,
                            started: 0,
                        }
                    })
                    .collect(),
            })
            .collect();
        let panes: Vec<_> = windows.iter().flat_map(|w| w.panes.clone()).collect();
        ply_protocol::SessionInfo {
            name: name.into(),
            pane_count: panes.len() as u32,
            attached: false,
            panes,
            windows,
            clients: 0,
            last_used: 0,
            cols: 0,
            rows: 0,
            focused_at: 0,
        }
    }

    fn shown(fs: &FinderState) -> Vec<String> {
        fs.matches
            .iter()
            .map(|m| fs.items[m.index].trim().to_string())
            .collect()
    }

    /// The row under the move-pane picker's highlight.
    fn picked(fs: &FinderState) -> Option<SessionRowKind> {
        fs.rows.get(fs.matches.get(fs.selected)?.index).copied()
    }

    fn move_picker(sessions: Vec<ply_protocol::SessionInfo>) -> FinderState {
        let mut fs = FinderState::new_move_pane(PaneId(99));
        fs.sessions = sessions;
        fs.rebuild_session_rows();
        fs
    }

    #[test]
    fn a_move_pane_query_searches_every_tab() {
        let mut fs = move_picker(vec![
            session("main", &[("1", &["zsh"]), ("edit", &["nvim", "zsh"])], 0),
            session("work", &[("logs", &["docker compose up"])], 10),
        ]);
        let mut finder = Finder::new();
        fs.rerank(&mut finder);
        // No query: every session and tab, by name and nothing else.
        assert_eq!(shown(&fs), ["main", "▸ Tab 1", "▸ edit", "work", "▸ logs"]);
        assert_eq!(fs.items.len(), 5, "no pane rows: a pane goes to a tab");

        // A tab in another session, shown under it and highlighted.
        fs.input = "logs".into();
        fs.rerank(&mut finder);
        assert_eq!(shown(&fs), ["work", "▸ logs"]);
        assert!(matches!(picked(&fs), Some(SessionRowKind::Tab(1, 0))));

        // A session's name lists its tabs.
        fs.input = "main".into();
        fs.rerank(&mut finder);
        assert_eq!(shown(&fs), ["main", "▸ Tab 1", "▸ edit"]);
        assert!(matches!(picked(&fs), Some(SessionRowKind::Session(0))));

        // What a pane runs is not a name to search by.
        fs.input = "docker".into();
        fs.rerank(&mut finder);
        assert!(shown(&fs).is_empty());

        fs.input.clear();
        fs.rerank(&mut finder);
        assert_eq!(fs.matches.len(), 5);
        assert_eq!(FinderKind::MovePane.label(), "move pane to");
    }

    #[test]
    fn a_move_pane_query_forgives_two_letters_swapped() {
        let mut fs = move_picker(vec![
            session(
                "claude-dev",
                &[("kludge", &["✳ Terminal crash"]), ("signals", &["zsh"])],
                0,
            ),
            session("editor", &[("flowsmith", &["nvim"])], 10),
        ]);
        let mut finder = Finder::new();
        fs.input = "klugde".into();
        fs.rerank(&mut finder);
        assert_eq!(shown(&fs), ["claude-dev", "▸ kludge"]);
        assert!(matches!(picked(&fs), Some(SessionRowKind::Tab(0, 0))));
    }

    /// `main` (this window's, tabs 1-3, tab 1 current; tab 3 runs
    /// `claude`) and `work` (two idle tabs).
    fn sidebar_with_tabs(f: &mut Finder) -> Sidebar {
        let pane = |process: &str, idle: bool| ply_protocol::PaneSummary {
            id: PaneId(0),
            title: String::new(),
            index: 1,
            cwd: String::new(),
            process: process.into(),
            idle,
            focused: false,
            name: String::new(),
            floating: false,
            started: 0,
        };
        let info = |name: &str, tabs: &[(&str, bool)]| ply_protocol::SessionInfo {
            name: name.into(),
            pane_count: tabs.len() as u32,
            attached: true,
            panes: Vec::new(),
            windows: tabs
                .iter()
                .enumerate()
                .map(|(i, (p, idle))| ply_protocol::WindowSummary {
                    index: i as u32,
                    name: (i + 1).to_string(),
                    active: i == 0,
                    panes: vec![pane(p, *idle)],
                })
                .collect(),
            clients: 0,
            last_used: 0,
            cols: 0,
            rows: 0,
            focused_at: 0,
        };
        let list = [
            info("main", &[("zsh", true), ("zsh", true), ("claude", false)]),
            info("work", &[("zsh", true), ("zsh", true)]),
        ];
        let names: Vec<String> = ["1", "2", "3"].iter().map(|s| s.to_string()).collect();
        let rows = crate::sidebar::build_rows(&list, Some("main"), &names, 0);
        Sidebar::new(Group::Tabs, rows, f)
    }

    /// The tab actions `chord` runs in `mode`, the trailing "normal" left
    /// out: what the keymap really binds there.
    fn tab_actions(km: &Keymap, mode: &str, chord: &str) -> Action {
        let acts = km
            .lookup(Some(mode), &KeyChord::parse(chord).unwrap())
            .unwrap_or_else(|| panic!("{mode} {chord}"));
        acts.iter()
            .find(|a| !matches!(a, Action::Mode(_)))
            .unwrap()
            .clone()
    }

    /// The accident: ⌘t, the highlight moved off the tab you are in, `x`.
    /// With the sidebar up the tab actions reach the highlighted tab, in
    /// both presets; with it down they reach the active one as ever.
    #[test]
    fn with_the_sidebar_up_tab_actions_act_on_the_highlighted_tab() {
        use crate::sidebar::{Key, Outcome};
        let want = |m: ClientMsg| format!("{:?}", Some(m));
        let mut f = Finder::new();
        for (preset, mode) in [("ply", "tabs"), ("zellij", "tab")] {
            let km = Keymap::preset(preset);
            let close = tab_actions(&km, mode, "x");
            let rename = tab_actions(&km, mode, "r");
            assert_eq!((&close, &rename), (&Action::CloseTab, &Action::RenameTab));
            let mut sb = sidebar_with_tabs(&mut f);
            assert_eq!(
                sb.selected_row().unwrap().tab,
                Some(0),
                "on the current tab"
            );
            sb.key(Key::Down, false, &mut f);
            let msg = |o: Option<Outcome>| format!("{:?}", o.as_ref().and_then(sidebar_msg));
            assert_eq!(
                msg(sidebar_tab_action(&close, Some(&mut sb))),
                want(ClientMsg::CloseWindow { index: Some(1) }),
                "{preset}: the highlighted tab, not the current one"
            );
            // Rename opens the row's field; Enter sends the indexed rename.
            // (A fresh sidebar: this one waits to see that tab go.)
            let mut sb = sidebar_with_tabs(&mut f);
            sb.key(Key::Down, false, &mut f);
            assert_eq!(
                sidebar_tab_action(&rename, Some(&mut sb)),
                Some(Outcome::Handled)
            );
            assert!(sb.renaming() && sb.holds(), "{preset}: the group waits");
            sb.edit_with(|t, c| {
                *t = "web".into();
                *c = 3;
                true
            });
            assert_eq!(
                format!("{:?}", sidebar_msg(&sb.key(Key::Enter, true, &mut f))),
                want(ClientMsg::RenameWindow {
                    index: Some(1),
                    name: "web".into()
                })
            );
            // Another session's tab goes through the `…In` messages.
            for _ in 0..3 {
                sb.key(Key::Down, false, &mut f);
            }
            assert_eq!(sb.selected_row().unwrap().session, "work");
            assert_eq!(
                msg(sidebar_tab_action(&close, Some(&mut sb))),
                want(ClientMsg::CloseWindowIn {
                    session: "work".into(),
                    index: 0
                })
            );
            // The sidebar down: the active tab, `index: None`.
            assert_eq!(sidebar_tab_action(&close, None), None);
            assert_eq!(
                format!("{:?}", active_tab_msg(&close)),
                want(ClientMsg::CloseWindow { index: None })
            );
            assert_eq!(sidebar_tab_action(&rename, None), None, "the centre editor");
        }
        // ply's ⌘t H / L move the highlighted tab.
        let km = Keymap::preset("ply");
        let left = tab_actions(&km, "tabs", "shift+h");
        let right = tab_actions(&km, "tabs", "shift+l");
        let mut sb = sidebar_with_tabs(&mut f);
        sb.key(Key::Down, false, &mut f);
        let msg = |o: Option<Outcome>| format!("{:?}", o.as_ref().and_then(sidebar_msg));
        assert_eq!(
            msg(sidebar_tab_action(&right, Some(&mut sb))),
            want(ClientMsg::MoveWindow {
                index: Some(1),
                delta: 1
            })
        );
        assert_eq!(
            msg(sidebar_tab_action(&left, Some(&mut sb))),
            want(ClientMsg::MoveWindow {
                index: Some(2),
                delta: -1
            }),
            "the highlight went with the tab"
        );
        assert_eq!(
            format!("{:?}", active_tab_msg(&left)),
            want(ClientMsg::MoveWindow {
                index: None,
                delta: -1
            })
        );
        // A busy tab asks: nothing is sent until `y`, and the group waits.
        sb.key(Key::Down, false, &mut f);
        let close = tab_actions(&km, "tabs", "x");
        assert_eq!(msg(sidebar_tab_action(&close, Some(&mut sb))), "None");
        assert!(sb.confirming() && sb.holds());
        assert_eq!(
            format!("{:?}", sidebar_msg(&sb.key(Key::Char('y'), true, &mut f))),
            want(ClientMsg::CloseWindow { index: Some(2) })
        );
    }

    /// "on ply when i open the tab bar and hit x it closes the tab but the
    /// panel too": `x` in the group is `["close tab", "normal"]`, and the
    /// "normal" took the sidebar down. With the sidebar up a close holds
    /// the group (`dispatch_keymap` stops before the "normal"), in both
    /// presets, a busy tab's after `y` too; Esc still leaves.
    #[test]
    fn closing_a_tab_from_the_sidebar_keeps_the_group_up() {
        use crate::sidebar::{Key, Outcome};
        let want = |m: ClientMsg| format!("{:?}", Some(m));
        let normal = Action::Mode("normal".into());
        let mut f = Finder::new();
        for (preset, mode) in [("ply", "tabs"), ("zellij", "tab")] {
            let km = Keymap::preset(preset);
            let x = km
                .lookup(Some(mode), &KeyChord::parse("x").unwrap())
                .unwrap()
                .to_vec();
            assert_eq!(x, [Action::CloseTab, normal.clone()], "{preset}");
            assert_eq!(
                km.lookup(Some(mode), &KeyChord::parse("esc").unwrap()),
                Some(&[normal.clone()][..]),
                "{preset}: Esc leaves the group"
            );
            let mut sb = sidebar_with_tabs(&mut f);
            sb.key(Key::Down, false, &mut f);
            let sent = sidebar_tab_action(&x[0], Some(&mut sb));
            assert_eq!(
                format!("{:?}", sent.as_ref().and_then(sidebar_msg)),
                want(ClientMsg::CloseWindow { index: Some(1) })
            );
            assert!(sb.holds(), "{preset}: the sidebar stays for the next x");
            assert_eq!(sb.key(Key::Esc, true, &mut f), Outcome::Pass, "{preset}");
            // A busy tab asks; `y` closes it and the group is still up.
            let mut sb = sidebar_with_tabs(&mut f);
            sb.key(Key::Down, false, &mut f);
            sb.key(Key::Down, false, &mut f);
            assert_eq!(
                sidebar_tab_action(&x[0], Some(&mut sb)),
                Some(Outcome::Handled)
            );
            assert!(sb.confirming() && sb.holds(), "{preset}");
            assert_eq!(
                format!("{:?}", sidebar_msg(&sb.key(Key::Char('y'), true, &mut f))),
                want(ClientMsg::CloseWindow { index: Some(2) })
            );
            assert!(sb.holds(), "{preset}: still up after y");
        }
    }

    #[test]
    fn the_foot_names_the_keys_the_group_binds() {
        let km = Keymap::preset("ply");
        let key = |mode: &str, a: Action| km.key_for(Some(mode), |x| *x == a);
        assert_eq!(key("tabs", Action::CloseTab).as_deref(), Some("x"));
        assert_eq!(key("tabs", Action::RenameTab).as_deref(), Some("r"));
        assert_eq!(
            key("tabs", Action::MoveTab(PDir::Left)).as_deref(),
            Some("H")
        );
        assert_eq!(key("tabs", Action::NewTab).as_deref(), Some("n"));
        assert_eq!(key("sessions", Action::CloseTab), None);
        let z = Keymap::preset("zellij");
        assert_eq!(
            z.key_for(Some("tab"), |a| *a == Action::CloseTab)
                .as_deref(),
            Some("x")
        );
        assert_eq!(
            z.key_for(Some("tab"), |a| matches!(a, Action::MoveTab(_))),
            None
        );
        assert_eq!(
            KeyChord::parse("cmd+t").unwrap().spell(),
            format!("{}t", crate::keymap::CMD_WORD)
        );
        assert_eq!(KeyChord::parse("backspace").unwrap().spell(), "Backspace");
    }

    #[test]
    fn the_fullscreen_setting_picks_the_call() {
        use FullscreenStep::*;
        use ply_config::Fullscreen::{Native, Overlay};
        assert_eq!(fullscreen_step(Native, true, false, false), EnterNative);
        assert_eq!(fullscreen_step(Overlay, true, false, false), EnterOverlay);
        assert_eq!(
            fullscreen_step(Overlay, false, false, false),
            EnterNative,
            "Linux"
        );
        assert_eq!(fullscreen_step(Overlay, true, false, true), ExitOverlay);
        assert_eq!(fullscreen_step(Overlay, true, true, false), ExitNative);
        // The setting changed while full: out of the one it is in.
        assert_eq!(fullscreen_step(Native, true, false, true), ExitOverlay);
        assert_eq!(fullscreen_step(Overlay, true, true, false), ExitNative);
    }

    /// One press acts on what the window manager says the window is, even
    /// where winit's copy is stale: another program took it out of
    /// fullscreen (Pluck, Ermine, Tatami) or put it in. The calls are what
    /// `set_fullscreen` gets, in order (`true`: borderless); winit drops a
    /// call that matches its copy, so the last call is the one that acts
    /// and an earlier one only brings winit's copy round.
    #[test]
    fn the_fullscreen_action_goes_on_the_window_managers_word() {
        use FullscreenStep::*;
        use ply_config::Fullscreen::{Native, Overlay};
        // (real, winit) -> (step, calls), on Linux with either setting.
        let table: [(Option<bool>, bool, FullscreenStep, &[bool]); 6] = [
            // They agree: the one call it always was.
            (Some(false), false, EnterNative, &[true]),
            (Some(true), true, ExitNative, &[false]),
            // Taken out behind winit's back: in again, in one press.
            (Some(false), true, EnterNative, &[false, true]),
            // Put in behind winit's back: out again, in one press.
            (Some(true), false, ExitNative, &[true, false]),
            // No word from the X server (Wayland, no answer in time):
            // winit's, as before.
            (None, false, EnterNative, &[true]),
            (None, true, ExitNative, &[false]),
        ];
        for mode in [Native, Overlay] {
            for (real, winit, step, calls) in table {
                assert_eq!(
                    fullscreen_plan(mode, false, winit, real, false),
                    (step, calls),
                    "{mode:?} real {real:?} winit {winit}"
                );
                // The call that acts is the toggle of what is on screen,
                // and only a call winit won't drop comes before it.
                let shown = real.unwrap_or(winit);
                assert_eq!(calls.last(), Some(&!shown));
                if let [first, _] = calls {
                    assert_ne!(*first, winit, "winit would drop it");
                }
            }
        }
    }

    /// What a re-exec carries: the fullscreen the window is really in.
    #[test]
    fn a_re_exec_carries_the_fullscreen_really_on_screen() {
        use crate::follow::FullscreenKind::{Native, Overlay};
        // (X11's word, winit's, overlay) -> carried.
        for (real, winit, overlay, want) in [
            // X11: the window manager's word over winit's.
            (Some(true), true, false, Some(Native)),
            (Some(false), true, false, None), // someone took it out
            (Some(true), false, false, Some(Native)), // someone put it in
            (Some(false), false, false, None),
            // No word (macOS, Wayland, no answer): winit's.
            (None, true, false, Some(Native)),
            (None, false, false, None),
            // macOS overlay; native wins if somehow both, as the key does.
            (None, false, true, Some(Overlay)),
            (None, true, true, Some(Native)),
        ] {
            assert_eq!(
                carried_kind(real, winit, overlay),
                want,
                "real {real:?} winit {winit} overlay {overlay}"
            );
        }
    }

    /// What comes back where, and never by taking the keyboard.
    #[test]
    fn a_carried_fullscreen_comes_back_without_taking_the_keyboard() {
        use crate::follow::FullscreenKind::{Native, Overlay};
        use crate::wm_state::Platform::{MacOs, Other, Wayland, X11};
        use FullscreenStep::{EnterNative, EnterOverlay};
        for p in [X11, Wayland, MacOs, Other] {
            for active in [false, true] {
                assert_eq!(restore_plan(None, p, active), Restore::Nothing);
            }
        }
        for kind in [Native, Overlay] {
            // A window that didn't have the keyboard comes back a window,
            // everywhere.
            for p in [X11, Wayland, MacOs, Other] {
                assert_eq!(restore_plan(Some(kind), p, false), Restore::Nothing);
            }
            // X11 maps it fullscreen; Wayland enters it once shown.
            assert_eq!(restore_plan(Some(kind), X11, true), Restore::MapFullscreen);
            assert_eq!(
                restore_plan(Some(kind), Wayland, true),
                Restore::AfterShown(EnterNative)
            );
            assert_eq!(restore_plan(Some(kind), Other, true), Restore::Nothing);
        }
        // macOS: the same kind, by the key's path.
        assert_eq!(
            restore_plan(Some(Native), MacOs, true),
            Restore::AfterShown(EnterNative)
        );
        assert_eq!(
            restore_plan(Some(Overlay), MacOs, true),
            Restore::AfterShown(EnterOverlay)
        );
    }

    /// The geometry the new window is made with: unchanged unless the
    /// fullscreen is entered after it is shown and the old window saw
    /// where it was before.
    #[test]
    fn a_window_not_fullscreen_is_made_as_it_always_was() {
        use crate::follow::Geometry;
        let carried = Some(Geometry {
            width: 2560,
            height: 1440,
            maximized: false,
            position: Some((0, 0)),
        });
        let before = Some(Geometry {
            width: 1150,
            height: 1419,
            maximized: false,
            position: Some((1408, 19)),
        });
        for b in [None, before] {
            assert_eq!(creation_geometry(carried, Restore::Nothing, b), carried);
            assert_eq!(creation_geometry(None, Restore::Nothing, b), None);
            let r = Restore::MapFullscreen;
            assert_eq!(creation_geometry(carried, r, b), carried, "X11");
        }
        for step in [FullscreenStep::EnterNative, FullscreenStep::EnterOverlay] {
            let r = Restore::AfterShown(step);
            assert_eq!(creation_geometry(carried, r, before), before);
            assert_eq!(creation_geometry(carried, r, None), carried);
        }
    }

    /// macOS never has the X server's word, so its plan is the one it had
    /// before there was one: the step from winit's copy, one call or none.
    #[test]
    fn macos_fullscreen_plan_is_unchanged() {
        use ply_config::Fullscreen::{Native, Overlay};
        for mode in [Native, Overlay] {
            for winit in [false, true] {
                for overlay in [false, true] {
                    let (step, calls) = fullscreen_plan(mode, true, winit, None, overlay);
                    assert_eq!(step, fullscreen_step(mode, true, winit, overlay));
                    let want: &[bool] = match step {
                        FullscreenStep::EnterNative => &[true],
                        FullscreenStep::ExitNative => &[false],
                        _ => &[],
                    };
                    assert_eq!(calls, want, "{mode:?} winit {winit} overlay {overlay}");
                }
            }
        }
    }

    /// The `sessions` action (Cmd+o, the palette's `sessions`, zellij's
    /// Ctrl+o w) opens the sidebar on a sessions group: the one you are in,
    /// else the keymap's own. There is no centre session finder to open.
    #[test]
    fn the_sessions_action_opens_the_sidebar_on_a_sessions_group() {
        let ply = Keymap::preset("ply");
        let zellij = Keymap::preset("zellij");
        assert_eq!(sessions_group_mode(&ply, None).as_deref(), Some("sessions"));
        assert_eq!(
            sessions_group_mode(&ply, Some("panes")).as_deref(),
            Some("sessions"),
            "from another group, to the sessions one"
        );
        assert_eq!(
            sessions_group_mode(&zellij, Some("session")).as_deref(),
            Some("session"),
            "zellij's Ctrl+o w stays in Ctrl+o's mode"
        );
        assert_eq!(
            sessions_group_mode(&zellij, None).as_deref(),
            Some("sessions")
        );
        // A keymap with no sessions group: nothing to open it in, rather
        // than a mode Esc could never leave.
        assert_eq!(sessions_group_mode(&Keymap::default(), None), None);

        use ply_config::TabBar;
        for mode in ["sessions", "session"] {
            // Opened by the action, it shows whatever the tab bar…
            for bar in [TabBar::Sidebar, TabBar::Hidden, TabBar::Top, TabBar::Bottom] {
                assert_eq!(
                    sidebar_group(bar, true, true, Some(mode)),
                    Some(Group::Sessions),
                    "{bar:?} {mode}"
                );
            }
            // …while ⌘s on its own opens it only for the sidebar setting.
            assert_eq!(
                sidebar_group(TabBar::Sidebar, false, true, Some(mode)),
                Some(Group::Sessions)
            );
            assert_eq!(sidebar_group(TabBar::Hidden, false, true, Some(mode)), None);
            // Not under the palette or a picker.
            assert_eq!(
                sidebar_group(TabBar::Sidebar, true, false, Some(mode)),
                None
            );
        }
        // Leaving the group closes it (Esc → normal).
        assert_eq!(sidebar_group(TabBar::Sidebar, true, true, None), None);
        assert_eq!(
            sidebar_group(TabBar::Hidden, true, true, Some("tabs")),
            Some(Group::Tabs)
        );
        assert_eq!(sidebar_group(TabBar::Sidebar, true, true, Some("go")), None);
    }

    #[test]
    fn tab_rename_editor_seeds_only_a_real_name() {
        // The daemon's placeholder for tab 3 is "3": start empty.
        assert_eq!(editable_tab_name(2, "3"), "");
        assert_eq!(editable_tab_name(0, ""), "");
        assert_eq!(editable_tab_name(0, "Build Logs"), "Build Logs");
        // "2" is a real name on tab 1, not its placeholder.
        assert_eq!(editable_tab_name(0, "2"), "2");
    }

    fn named(k: winit::keyboard::NamedKey) -> winit::keyboard::Key {
        winit::keyboard::Key::Named(k)
    }

    fn chr(s: &str) -> winit::keyboard::Key {
        winit::keyboard::Key::Character(s.into())
    }

    /// The peek's line goes to its pane by name, never as `SendInput`
    /// (copied into every pane of a synchronized tab); its keys are the
    /// peek's, a chord is nothing and ⌘← / ⌥← move as in the other
    /// fields.
    #[test]
    fn the_peeks_line_is_typed_into_its_pane_alone() {
        use crate::peek::Key as P;
        use winit::keyboard::NamedKey::*;
        let msg = peek_send_msg("s".into(), PaneId(4), b"yes\r".to_vec());
        assert!(
            matches!(
                &msg,
                ClientMsg::SendInputTo { session, pane: Some(PaneId(4)), bytes }
                    if session == "s" && bytes == b"yes\r"
            ),
            "{msg:?}"
        );
        let none = ModifiersState::empty();
        assert_eq!(peek_key(&chr("q"), none), P::Char('q'));
        assert_eq!(peek_key(&chr("q"), ModifiersState::SUPER), P::Other);
        assert_eq!(peek_key(&chr("c"), ModifiersState::CONTROL), P::Other);
        assert_eq!(peek_key(&named(Tab), ModifiersState::SHIFT), P::BackTab);
        assert_eq!(peek_key(&named(ArrowLeft), ModifiersState::SUPER), P::Home);
        assert_eq!(
            peek_key(&named(ArrowLeft), ModifiersState::ALT),
            P::WordLeft
        );
        assert_eq!(peek_key(&named(Escape), none), P::Esc);
        assert_eq!(peek_key(&named(F5), none), P::Other);
        assert_eq!(peek_tab_name(1, "2"), "tab 2");
        assert_eq!(peek_tab_name(1, "claude"), "claude");
    }

    #[test]
    fn line_editor_moves_the_cursor_into_the_text() {
        use winit::keyboard::NamedKey::*;
        let none = ModifiersState::empty();
        let mut t = String::from("Signals");
        let mut c = t.len();
        // Before the fix the editors had no ← at all: the only way to
        // change a letter in the middle was to delete back to it.
        assert_eq!(
            edit_line(&mut t, &mut c, &named(ArrowLeft), none),
            LineEdit::Moved
        );
        assert_eq!(c, 6);
        assert_eq!(
            edit_line(&mut t, &mut c, &named(Backspace), none),
            LineEdit::Changed
        );
        assert_eq!(t, "Signas");
        assert_eq!(
            edit_line(&mut t, &mut c, &chr("l"), none),
            LineEdit::Changed
        );
        assert_eq!(t, "Signals");
        assert_eq!(c, 6);
        // Forward delete takes the character after the cursor.
        assert_eq!(
            edit_line(&mut t, &mut c, &named(Delete), none),
            LineEdit::Changed
        );
        assert_eq!(t, "Signal");
        assert_eq!(c, 6);
        assert_eq!(
            edit_line(&mut t, &mut c, &named(Delete), none),
            LineEdit::Moved
        );
        // Home / End and the ⌘-arrow spellings go to the ends.
        edit_line(&mut t, &mut c, &named(Home), none);
        assert_eq!(c, 0);
        edit_line(&mut t, &mut c, &named(ArrowRight), ModifiersState::SUPER);
        assert_eq!(c, t.len());
        edit_line(&mut t, &mut c, &named(ArrowLeft), ModifiersState::SUPER);
        assert_eq!(c, 0);
        edit_line(&mut t, &mut c, &named(End), none);
        assert_eq!(c, t.len());
        // Backspace at the start and → at the end are no-ops, not errors.
        edit_line(&mut t, &mut c, &named(ArrowRight), none);
        assert_eq!(c, t.len());
        c = 0;
        assert_eq!(
            edit_line(&mut t, &mut c, &named(Backspace), none),
            LineEdit::Moved
        );
        assert_eq!(t, "Signal");
    }

    #[test]
    fn line_editor_steps_by_word_and_by_char_in_utf8() {
        use winit::keyboard::NamedKey::*;
        let alt = ModifiersState::ALT;
        let none = ModifiersState::empty();
        let mut t = String::from("build  logs → här");
        let mut c = t.len();
        edit_line(&mut t, &mut c, &named(ArrowLeft), none);
        assert_eq!(&t[c..], "r");
        edit_line(&mut t, &mut c, &named(ArrowLeft), none);
        assert_eq!(&t[c..], "är");
        edit_line(&mut t, &mut c, &named(ArrowLeft), alt);
        assert_eq!(&t[c..], "här");
        edit_line(&mut t, &mut c, &named(ArrowLeft), alt);
        assert_eq!(&t[c..], "→ här");
        edit_line(&mut t, &mut c, &named(ArrowLeft), alt);
        assert_eq!(&t[c..], "logs → här");
        edit_line(&mut t, &mut c, &named(ArrowRight), alt);
        assert_eq!(&t[c..], " → här");
        // ⌥⌫ takes the word before the cursor, spaces included.
        edit_line(&mut t, &mut c, &named(Backspace), alt);
        assert_eq!(t, "build   → här");
        edit_line(&mut t, &mut c, &named(Backspace), alt);
        assert_eq!(t, " → här");
        assert_eq!(c, 0);
    }

    #[test]
    fn line_editor_ignores_chords_and_control_characters() {
        let mut t = String::from("ab");
        let mut c = 1;
        // ⌘n in the picker makes a session; it must not also type an n.
        assert_eq!(
            edit_line(&mut t, &mut c, &chr("n"), ModifiersState::SUPER),
            LineEdit::Ignored
        );
        assert_eq!(
            edit_line(&mut t, &mut c, &chr("\u{8}"), ModifiersState::empty()),
            LineEdit::Ignored
        );
        assert_eq!(t, "ab");
        assert_eq!(
            edit_line(&mut t, &mut c, &chr("é"), ModifiersState::empty()),
            LineEdit::Changed
        );
        assert_eq!(t, "aéb");
        assert_eq!(c, 3);
    }

    #[test]
    fn mouse_and_focus_reports_never_fan_out() {
        match report_msg(PaneId(3), focus_report(true).to_vec()) {
            ClientMsg::SendReport {
                pane: PaneId(3),
                bytes,
            } => assert_eq!(bytes, b"\x1b[I"),
            other => panic!("{other:?}"),
        }
        assert_eq!(focus_report(false), b"\x1b[O");
    }

    #[test]
    fn a_terminal_reply_goes_to_the_pane_that_asked_only() {
        // `SendInput` would fan out across a synchronized tab.
        match reply_msg(Some(&"work".to_string()), PaneId(3), b"\x1b[?62c".to_vec()) {
            ClientMsg::SendInputTo {
                session,
                pane: Some(PaneId(3)),
                bytes,
            } => assert!(session == "work" && bytes == b"\x1b[?62c"),
            other => panic!("{other:?}"),
        }
    }

    /// A config that still says `[scrollback] lines` (a setting until
    /// Ply took the count for itself) doesn't change the window's
    /// history: every replica keeps `SCROLLBACK_ROWS`, 10,000, as plyd
    /// does, and the rest of the file still applies.
    #[test]
    fn a_replica_keeps_ten_thousand_rows_whatever_the_config_says() {
        assert_eq!(ply_term::SCROLLBACK_ROWS, 10_000);
        for lines in [500, 200_000] {
            let cfg = ply_config::parse(&format!(
                "[scrollback]\nlines = {lines}\n[cursor]\nshape = \"bar\"\n"
            ))
            .unwrap();
            let style = cursor_style_from_config(&cfg.cursor);
            assert_eq!(style.shape, ply_term::CursorShape::Bar, "[cursor] lost");
            let th = &cfg.theme;
            let mut t = new_replica(4, 20, (th.fg, th.bg, th.cursor), style);
            assert_eq!(
                t.max_history(),
                ply_term::SCROLLBACK_ROWS,
                "lines = {lines}"
            );
            // And it holds that many: 10,500 lines in, 10,000 kept above
            // the screen.
            let out: String = (0..10_500).map(|i| format!("{i}\r\n")).collect();
            t.feed(out.as_bytes());
            assert_eq!(t.scrollback_len() as usize, ply_term::SCROLLBACK_ROWS);
        }
    }

    /// `remote` alone: the hosts in the order given, narrowed by what is
    /// typed; a name that is none of them is offered last as typed, and
    /// Enter on it picks exactly that.
    #[test]
    fn the_remote_picker_narrows_and_offers_what_is_typed() {
        let mut f = Finder::new();
        let mut fs = FinderState::new_remote(vec!["megabox".into(), "work".into(), "mini".into()]);
        fs.rerank(&mut f);
        let shown = |fs: &FinderState| -> Vec<String> {
            fs.matches
                .iter()
                .map(|m| fs.items[m.index].clone())
                .collect()
        };
        assert_eq!(shown(&fs), ["megabox", "work", "mini"], "no slot shown");
        assert_eq!(fs.remote_pick().as_deref(), Some("megabox"));
        fs.input = "mi".into();
        fs.rerank(&mut f);
        assert_eq!(shown(&fs)[0], "mini");
        assert_eq!(shown(&fs).last().unwrap(), "connect to mi");
        assert_eq!(fs.remote_pick().as_deref(), Some("mini"));
        fs.input = "me@box.lan".into();
        fs.rerank(&mut f);
        fs.selected = fs.matches.len() - 1;
        assert_eq!(shown(&fs).last().unwrap(), "connect to me@box.lan");
        assert_eq!(fs.remote_pick().as_deref(), Some("me@box.lan"));
        // Typed exactly: no second row for the same host.
        fs.input = "work".into();
        fs.rerank(&mut f);
        assert_eq!(shown(&fs), ["work"]);
        // Nothing at all: nothing to pick.
        let mut empty = FinderState::new_remote(Vec::new());
        empty.rerank(&mut f);
        assert!(empty.matches.is_empty() && empty.remote_pick().is_none());
    }
}
