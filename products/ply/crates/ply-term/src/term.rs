// Terminal emulator: drives our `Grid` from a stream of ANSI/VT bytes via the
// `vte` state machine.
//
// We use `vte` purely as a parser — it tokenizes bytes into VT semantic events
// (`Perform::print`, `csi_dispatch`, etc.). All grid/mode/scrollback logic
// lives here, in ply's own code.

use std::collections::VecDeque;

use unicode_width::UnicodeWidthChar;
use vte::{Params, Parser, Perform};

use crate::cell::{Cell, Flags};
use crate::color::{Color, NamedColor};
use crate::cursor::{CursorShape, CursorStyle};
use crate::grid::Grid;
use crate::mode::TermMode;

/// Rows of history every pane keeps above its screen, in plyd's terminal
/// and in the window's copy alike. Ply decides this, not the config (the
/// window's count was `[scrollback] lines` until that setting went).
pub const SCROLLBACK_ROWS: usize = 10_000;

#[derive(Debug, Clone, Copy, PartialEq)]
struct CursorState {
    row: u16,
    col: u16,
    fg: Color,
    bg: Color,
    flags: Flags,
    ul: Color,
    /// Active OSC 8 hyperlink for printed cells.
    link: Option<u32>,
}

impl Default for CursorState {
    fn default() -> Self {
        Self {
            row: 0,
            col: 0,
            fg: Color::Default,
            bg: Color::Default,
            flags: Flags::empty(),
            ul: Color::Default,
            link: None,
        }
    }
}

pub struct Term {
    parser: Parser,
    state: State,
}

/// What the application asked to hear about the mouse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseMode {
    Off,
    /// DEC 9: presses only, X10 encoding.
    X10,
    /// DEC 1000: press + release.
    Click,
    /// DEC 1002: press + release + motion while a button is held.
    ButtonMotion,
    /// DEC 1003: everything, including motion with no button.
    AnyMotion,
}

struct State {
    rows: u16,
    cols: u16,
    grid: Grid,
    /// Saved primary grid when we switch to the alternate screen (DEC 1049).
    saved_primary: Option<Grid>,
    /// Cursor position saved alongside `saved_primary`. xterm DEC 1049 is
    /// defined as DECSC + alt screen + clear, so on exit we need to put the
    /// cursor back where the shell left it before nvim took over.
    saved_primary_cursor: Option<CursorState>,
    cursor: CursorState,
    saved_cursor: CursorState,
    mode: TermMode,
    /// XTSAVE slots (`CSI ? Pm s`): DEC private mode number -> its value
    /// when saved, for XTRESTORE (`CSI ? Pm r`) to put back. One slot per
    /// mode, as in xterm. Ordered so a dump replays them deterministically.
    saved_dec_modes: std::collections::BTreeMap<u16, bool>,
    /// Kitty keyboard protocol flag stacks (`CSI > flags u` pushes,
    /// `CSI < n u` pops). The spec keeps one stack per screen so an app
    /// that enables the protocol on the alt screen and crashes doesn't
    /// leave the shell's main screen in that mode. Top of the active
    /// stack is the flag set in effect; empty stack = legacy encoding.
    kitty_kbd_main: Vec<u8>,
    kitty_kbd_alt: Vec<u8>,
    /// DEC 2026 synchronized output. While `Some`, every byte after the
    /// BSU (`CSI ? 2026 h`) is buffered here instead of parsed, so the
    /// grid never shows a half-drawn frame. Released by ESU
    /// (`CSI ? 2026 l`), by the byte cap, or by the timeout — a program
    /// that crashes mid-frame must not freeze the pane.
    sync: Option<SyncBuffer>,

    /// Rows that scrolled off the top, oldest at the front.
    history: VecDeque<HistRow>,
    max_history: usize,
    /// How many rows above the active screen the caller is currently viewing.
    /// 0 = bottom (live).
    scrollback_offset: u16,

    cursor_style: CursorStyle,
    default_cursor_style: CursorStyle,
    title: String,
    /// OSC 7: the shell's working directory, when shell integration is on.
    cwd: Option<String>,
    /// OSC 8 hyperlink targets; cells reference them by index. Bounded
    /// and collected (`link_id`, `gc_links`).
    links: crate::links::Links,
    /// `revision` at the last `Term::sweep`: a term nothing was printed to
    /// since is not looked at again.
    swept_rev: u64,
    /// The OSC being dispatched was cut short by the parser
    /// (`ApcScanner::osc_truncated`, copied in before every byte fed).
    osc_truncated: bool,
    /// Absolute index of primary-screen row 0 (rows that ever scrolled into
    /// history count up from 0). Lets prompt marks survive scrolling.
    abs_base: u64,
    /// OSC 133 semantic prompt marks: (absolute row, kind) with kind one of
    /// b'A' (prompt start), b'B' (input start), b'C' (output start),
    /// b'D' (command end).
    marks: Vec<(u64, u8)>,
    /// Exit status carried by the last `OSC 133 ; D`.
    last_exit: Option<i32>,
    /// Command line from the last `OSC 133 ; C ; cmdline_url=…`, decoded.
    /// `None` after a bare `C`, so it never names a command it didn't run.
    last_command: Option<String>,
    /// Opt-in log of commands that ran to their `D` (see
    /// `record_commands`). Off in the GUI's replicas; the daemon's own
    /// terms turn it on and drain it on their persist tick.
    finished: Option<VecDeque<FinishedCommand>>,
    /// The OSC 7 directory when the last `C` arrived (where the command
    /// ran), and whether a `D` has closed that `C` yet: a second `D` must
    /// not log the same command twice.
    command_cwd: Option<String>,
    command_open: bool,
    /// Where the last `B` put the input: rows below its `A`, and column.
    /// Kept across prompts, because powerlevel10k rebuilds PROMPT after
    /// ply.zsh's precmd has added `B` to it, so only a shell's first
    /// prompt carries one. What `command_from_screen` reads from.
    input_at: Option<(u64, u16)>,
    /// A prompt is up that has no `B` of its own yet: the first key typed
    /// into it says where its input starts (`note_typed`). Without this a
    /// shell that lost its one `B` — the daemon hot-swapped under it, and
    /// a swap rebuilds the term from the screen alone — would never be
    /// able to name a command again.
    input_unseen: bool,
    /// Whether the last `C` arrived at column 0. zsh's preexec runs after
    /// zle's newline, so its `C` opens the first output row; a shell that
    /// emits it on the command's line leaves output starting a row lower.
    c_at_line_start: bool,
    /// True between prompt start (A) and command start (C): the shell is
    /// waiting for input, so typing a command into it is safe.
    at_prompt: bool,
    /// Bell strikes since the GUI last consumed them — used to drive visual bell.
    bell_pending: u32,
    /// Opt-in queue of what the program wants the user told (`Notice`):
    /// the daemon's terms turn it on and drain it after every feed; the
    /// GUI's replicas leave it off.
    notices: Option<Vec<Notice>>,
    /// The command running since its `OSC 133 C`: Unix ms at the `C`, and
    /// its command line when known. Taken by the `D` that ends it, so a
    /// second `D` (or one with no `C`, as at a shell's first prompt) says
    /// nothing. A hot-swap carries it to the next image's term.
    running: Option<(u64, Option<String>)>,
    /// A kitty notification (`OSC 99`) still arriving in chunks (`d=0`).
    osc99: Option<Osc99>,

    /// Monotonically bumped every time visible content changes. Renderers can
    /// cache shaped output against this and skip reshape on blink-only frames.
    revision: u64,

    /// Bytes the terminal owes the host program (DA, DSR, color reports).
    /// Drained by the GUI/daemon and written back to the PTY master.
    pending_response: Vec<u8>,
    /// 0=default, 1=fg, 2=bg, 3=cursor — used to answer OSC 10/11/12 queries.
    palette_fg_rgb: [u8; 3],
    palette_bg_rgb: [u8; 3],
    palette_cursor_rgb: [u8; 3],
    /// DECSTBM scroll region, 0-based inclusive bounds. Default is the full
    /// screen `(0, rows-1)`. Neovim/emacs/less depend on this; without it,
    /// floating windows and status lines scroll along with content and the
    /// screen looks shredded.
    scroll_top: u16,
    scroll_bottom: u16,

    /// Active character set for G0 (the default slot). emacs switches into
    /// `DecSpecialGraphics` (`ESC ( 0`) to draw window dividers and frame
    /// edges with ASCII letters that the terminal is supposed to translate
    /// into box-drawing glyphs.
    g0_charset: Charset,
    /// APC (Application Program Command) capture buffer. vte 0.13 silently
    /// drops bytes inside SOS/PM/APC sequences (its `Perform::put` is never
    /// called there), so we pre-filter `\x1b _ ... \x1b \\` ourselves before
    /// feeding the rest to vte. This is how Kitty graphics protocol payloads
    /// land in ply.
    apc: ApcScanner,
    /// Completed Kitty graphics protocol transmissions waiting for the
    /// renderer to consume (drained each frame). All chunks have been
    /// reassembled; the renderer base64-decodes and PNG-decodes off the
    /// main thread.
    pub pending_kitty_images: Vec<KittyImage>,
    /// In-flight Kitty transmissions, keyed by image id. We accumulate
    /// `m=1` chunks here; on `m=0` we move the assembled bytes into
    /// `pending_kitty_images` and drop the entry. Bounded in bytes, and a
    /// transfer left unfinished is dropped (`KITTY_PENDING_TTL`).
    kitty_pending: std::collections::HashMap<u32, PendingTransmission>,
    /// Ids of transfers dropped for size: their later chunks are ignored
    /// up to the final one, rather than assembled into half an image.
    kitty_dropped: Vec<u32>,
    /// Off in the daemon, whose term never shows an image: graphics
    /// sequences are then skipped as they arrive, payload and all
    /// (`Term::keep_images`).
    keep_images: bool,
}

/// A row that scrolled off the top: its cells and whether it was soft-
/// wrapped onto the following row (so reflow can rejoin the line).
#[derive(Clone)]
struct HistRow {
    cells: Vec<Cell>,
    wrapped: bool,
}

/// How much scrollback `dump_state` carries across an attach.
const DUMP_MAX_HISTORY_ROWS: usize = 2000;

/// The SGR attributes currently "on the wire" while serialising, so we
/// only emit a new SGR when a cell differs from the previous one.
#[derive(Clone, Copy, PartialEq, Eq)]
struct SgrState {
    fg: Color,
    bg: Color,
    ul: Color,
    flags: Flags,
}

impl Default for SgrState {
    fn default() -> Self {
        Self {
            fg: Color::Default,
            bg: Color::Default,
            ul: Color::Default,
            flags: Flags::empty(),
        }
    }
}

impl SgrState {
    fn set(&mut self, fg: Color, bg: Color, ul: Color, flags: Flags) {
        self.fg = fg;
        self.bg = bg;
        self.ul = ul;
        self.flags = flags.difference(Flags::WIDE | Flags::WIDE_CONTINUATION);
    }

    /// Emit a full `ESC [ 0 ; … m` for this state.
    fn emit(&self, out: &mut Vec<u8>) {
        let mut params: Vec<String> = vec!["0".into()];
        let f = self.flags;
        if f.contains(Flags::BOLD) {
            params.push("1".into());
        }
        if f.contains(Flags::FAINT) {
            params.push("2".into());
        }
        if f.contains(Flags::ITALIC) {
            params.push("3".into());
        }
        if f.contains(Flags::UNDERLINE) {
            let style = if f.contains(Flags::UNDERLINE_DOUBLE) {
                2
            } else if f.contains(Flags::UNDERLINE_CURLY) {
                3
            } else if f.contains(Flags::UNDERLINE_DOTTED) {
                4
            } else if f.contains(Flags::UNDERLINE_DASHED) {
                5
            } else {
                1
            };
            params.push(format!("4:{style}"));
        }
        if f.contains(Flags::BLINK) {
            params.push("5".into());
        }
        if f.contains(Flags::INVERSE) {
            params.push("7".into());
        }
        if f.contains(Flags::HIDDEN) {
            params.push("8".into());
        }
        if f.contains(Flags::STRIKETHROUGH) {
            params.push("9".into());
        }
        push_color(&mut params, self.fg, 30, 90, 38);
        push_color(&mut params, self.bg, 40, 100, 48);
        match self.ul {
            Color::Default => {}
            Color::Named(n) => params.push(format!("58:5:{}", n.ansi_idx())),
            Color::Indexed(i) => params.push(format!("58:5:{i}")),
            Color::Rgb(r, g, b) => params.push(format!("58:2:{r}:{g}:{b}")),
        }
        out.extend_from_slice(b"\x1b[");
        out.extend_from_slice(params.join(";").as_bytes());
        out.push(b'm');
    }
}

/// Most commands a term holds for `take_finished_commands` between drains.
const FINISHED_CAP: usize = 4096;

/// A command the shell ran to completion, from its `OSC 133 C` (with
/// `cmdline_url=`) and `D` marks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinishedCommand {
    /// Unix seconds at its `D`.
    pub ts: u64,
    /// The OSC 7 directory it ran in; empty when the shell never said.
    pub cwd: String,
    /// The directory the shell was in when it finished, when that is not
    /// `cwd`: it was a `cd`.
    pub dest: Option<String>,
    pub cmd: String,
    pub exit: Option<i32>,
}

/// Most notices a term holds between drains; past it the oldest go.
const NOTICES_CAP: usize = 64;
/// A notice's title or body is cut to this many chars: it is a line on a
/// tab and a desktop banner, not a document.
const NOTICE_TEXT_MAX: usize = 240;

/// What a pane's program wants the user told, for `take_notices`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    /// A command ran from its `OSC 133 C` to its `D`: its exit status,
    /// how long it took, and its command line when the shell said.
    Done {
        exit: Option<i32>,
        ms: u64,
        cmd: Option<String>,
    },
    /// A program asked for attention with words: `OSC 9 ; text` (iTerm2),
    /// `OSC 777 ; notify ; title ; body` (rxvt, Ghostty), or `OSC 99`
    /// (kitty). Either part may be empty.
    Message { title: String, body: String },
}

/// A kitty notification being put together from its chunks.
#[derive(Debug, Clone, Default)]
struct Osc99 {
    id: String,
    title: String,
    body: String,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// A program's notice text, made safe to put on a tab or in a desktop
/// banner: control characters and runs of whitespace become one space,
/// and it is cut to `NOTICE_TEXT_MAX` chars.
fn notice_text(raw: &str) -> String {
    let mut out = String::new();
    let mut n = 0;
    let mut space = false;
    for c in raw.chars() {
        if c.is_control() || c.is_whitespace() {
            space = !out.is_empty();
            continue;
        }
        if n >= NOTICE_TEXT_MAX {
            break;
        }
        if space {
            out.push(' ');
            space = false;
            n += 1;
        }
        out.push(c);
        n += 1;
    }
    out
}

/// OSC params from `from` on, joined back with the `;` vte split them on:
/// a notice's text may contain one.
fn osc_text(params: &[&[u8]], from: usize) -> String {
    let parts: Vec<String> = params
        .iter()
        .skip(from)
        .map(|p| String::from_utf8_lossy(p).into_owned())
        .collect();
    notice_text(&parts.join(";"))
}

/// ConEmu's `OSC 9 ; N ; …` commands (`9;4` is a progress bar, which
/// several CLIs send many times a second) share the code with iTerm2's
/// notification; a small number first is ConEmu's, anything else text.
fn conemu_osc9(first: &[u8]) -> bool {
    !first.is_empty()
        && first.len() <= 2
        && first.iter().all(u8::is_ascii_digit)
        && std::str::from_utf8(first)
            .ok()
            .and_then(|s| s.parse::<u8>().ok())
            .is_some_and(|n| (1..=12).contains(&n))
}

/// Standard base64 (padded or not), for kitty's `e=1` payloads. `None`
/// for anything that isn't.
fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    };
    let bytes: Vec<u8> = s.bytes().filter(|b| *b != b'=').collect();
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    for chunk in bytes.chunks(4) {
        if chunk.len() == 1 {
            return None;
        }
        let mut n = 0u32;
        for (i, &c) in chunk.iter().enumerate() {
            n |= val(c)? << (18 - 6 * i);
        }
        out.push((n >> 16) as u8);
        if chunk.len() > 2 {
            out.push((n >> 8) as u8);
        }
        if chunk.len() > 3 {
            out.push(n as u8);
        }
    }
    Some(out)
}

/// Whether input is the terminal answering a query rather than a key:
/// OSC / DCS / APC replies (colours, XTGETTCAP, kitty), cursor-position
/// and device-attribute reports (`CSI … R`, `CSI ? … c`, `CSI > … c`),
/// and focus in / out. Keys never look like these: arrows end in a
/// letter A-D, and no key sends `R` or `c` after a CSI with parameters.
fn is_terminal_reply(bytes: &[u8]) -> bool {
    match bytes {
        [0x1b, b']' | b'P' | b'_', ..] => true,
        [0x1b, b'[', b'I' | b'O'] => true,
        [0x1b, b'[', body @ .., b'R' | b'c'] => {
            !body.is_empty()
                && body
                    .iter()
                    .all(|b| b.is_ascii_digit() || matches!(b, b';' | b'?' | b'>'))
        }
        _ => false,
    }
}

/// `%20` → ` ` etc. for OSC 7 paths and OSC 133 command lines. A
/// malformed escape (`%G1`, a trailing `%`) stays literal text.
fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(hex) = s.get(i + 1..i + 3)
            && let Ok(v) = u8::from_str_radix(hex, 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A cell with nothing worth keeping at the end of a logical line.
fn reflow_blank(c: &Cell) -> bool {
    (c.ch.is_empty() || c.ch == " ")
        && c.bg == Color::Default
        && !c
            .flags
            .intersects(Flags::INVERSE | Flags::WIDE_CONTINUATION)
}

/// Result of [`reflow`].
struct ReflowOut {
    grid: Grid,
    cursor: CursorState,
    history: VecDeque<HistRow>,
    /// Index into the rewrapped row list of the first screen row (every
    /// row before it went to history).
    screen_start: usize,
    /// The passthrough region, if one was applied: `(first physical row,
    /// one past the last, index of the first in the rewrapped list)`.
    raw: Option<(usize, usize, usize)>,
}

/// Join soft-wrapped `rows` into logical lines and re-wrap them at
/// `ncols`, appending to `out`. `cur` is the cursor as (index into
/// `rows`, column); returns its position as (index into `out`, column).
fn rewrap_rows(
    rows: &[(Vec<Cell>, bool)],
    cur: Option<(usize, u16)>,
    old_cols: usize,
    ncols: usize,
    new_cols: u16,
    out: &mut Vec<(Vec<Cell>, bool)>,
) -> Option<(usize, u16)> {
    // Logical lines: join soft-wrapped rows. Wrapped rows are full width
    // by construction; only a line's last row is trimmed.
    let mut lines: Vec<Vec<Cell>> = Vec::new();
    let mut cur_line = usize::MAX;
    let mut cur_off = 0usize;
    let mut i = 0usize;
    while i < rows.len() {
        let mut line: Vec<Cell> = Vec::new();
        loop {
            let (cells, wrapped) = &rows[i];
            if let Some((ci, col)) = cur
                && i == ci
            {
                cur_line = lines.len();
                cur_off = line.len() + col as usize;
            }
            if *wrapped && i + 1 < rows.len() {
                let mut c = cells.clone();
                c.resize(old_cols.max(cells.len()), Cell::blank());
                line.extend(c);
                i += 1;
            } else {
                let end = cells
                    .iter()
                    .rposition(|c| !reflow_blank(c))
                    .map(|p| p + 1)
                    .unwrap_or(0);
                line.extend(cells[..end].iter().cloned());
                i += 1;
                break;
            }
        }
        lines.push(line);
    }
    if lines.is_empty() && cur.is_some() {
        lines.push(Vec::new());
        cur_line = 0;
    }

    // Re-wrap at the new width, never splitting a wide char from its
    // continuation cell.
    let mut result = None;
    for (li, line) in lines.iter().enumerate() {
        let line_start = out.len();
        let mut chunks: Vec<Vec<Cell>> = Vec::new();
        let mut idx = 0usize;
        while idx < line.len() {
            let mut end = (idx + ncols).min(line.len());
            if end < line.len()
                && end > idx
                && line[end - 1].flags.contains(Flags::WIDE)
                && line[end].flags.contains(Flags::WIDE_CONTINUATION)
            {
                end -= 1;
            }
            if end == idx {
                // A wide char at the start of a row one column wide: it
                // fits nowhere. A blank stands in for it. Moving the
                // break back again here (no progress) looped for ever,
                // a row more each time, until memory ran out: a split
                // squeezed to one column with CJK or an emoji in its
                // scrollback took plyd down with every shell in it.
                chunks.push(vec![Cell::blank(); ncols.max(1)]);
                idx = (idx + 2).min(line.len());
                continue;
            }
            let mut chunk: Vec<Cell> = line[idx..end].to_vec();
            if end < line.len() {
                chunk.resize(ncols, Cell::blank());
            }
            chunks.push(chunk);
            idx = end;
        }
        if chunks.is_empty() {
            chunks.push(Vec::new());
        }
        if li == cur_line {
            let off = cur_off;
            // Cursor exactly past a full last row keeps the pending-wrap
            // position (col == cols) rather than moving to a fresh row.
            let (r_in, c) = if off > 0 && off == line.len() && off.is_multiple_of(ncols) {
                (off / ncols - 1, new_cols)
            } else {
                (off / ncols, (off % ncols) as u16)
            };
            while chunks.len() <= r_in {
                chunks.push(Vec::new());
            }
            result = Some((line_start + r_in, c));
        }
        let n = chunks.len();
        for (ci, chunk) in chunks.into_iter().enumerate() {
            out.push((chunk, ci + 1 < n));
        }
    }
    result
}

/// Re-wrap `history` + `grid` (the primary screen) at `new_cols`, then cut
/// the last `new_rows` physical rows as the new screen (keeping the cursor
/// on it) and the rest as history.
///
/// `keep` is a range of physical rows (history first, then the screen)
/// the shell owns — its current prompt and command line, delimited by the
/// OSC 133 marks. Those rows pass through untouched (clipped when
/// narrowing, never re-wrapped): the shell repaints them itself after
/// SIGWINCH by moving the cursor up its own line count and clearing, and
/// if we had inserted rows (a prompt with a right-aligned clock is wider
/// than the new pane) that repaint would land too low and leave fragments
/// of the old prompt behind.
fn reflow(
    grid: &Grid,
    cursor: CursorState,
    history: &VecDeque<HistRow>,
    new_rows: u16,
    new_cols: u16,
    max_history: usize,
    keep: Option<(usize, usize)>,
) -> ReflowOut {
    let old_cols = grid.cols() as usize;
    let ncols = new_cols as usize;

    // 1. Physical rows: history, then the used part of the screen (through
    //    the last non-blank row or the cursor row, whichever is lower).
    let mut phys: Vec<(Vec<Cell>, bool)> = history
        .iter()
        .map(|h| (h.cells.clone(), h.wrapped))
        .collect();
    let hist_n = phys.len();
    let mut last_used = cursor.row.min(grid.rows().saturating_sub(1)) as usize;
    for r in (0..grid.rows()).rev() {
        if grid.row_cells(r).iter().any(|c| !reflow_blank(c)) {
            last_used = last_used.max(r as usize);
            break;
        }
    }
    for r in 0..=last_used {
        phys.push((grid.row_cells(r as u16).to_vec(), grid.wrapped(r as u16)));
    }
    let cur_phys = hist_n + cursor.row as usize;

    // 2. Snap the passthrough region to logical-line boundaries so a
    //    soft-wrapped line is never half re-wrapped.
    let keep = keep.and_then(|(k0, k1)| {
        let mut k0 = k0.min(phys.len());
        let mut k1 = k1.min(phys.len());
        while k0 > 0 && phys[k0 - 1].1 {
            k0 -= 1;
        }
        while k1 > 0 && k1 < phys.len() && phys[k1 - 1].1 {
            k1 += 1;
        }
        (k0 < k1).then_some((k0, k1))
    });

    // 3. Rewrap the rows before the region, copy the region, rewrap the
    //    rest.
    let mut out: Vec<(Vec<Cell>, bool)> = Vec::new();
    let mut new_cur: Option<(usize, u16)> = None;
    let mut raw_out: Option<(usize, usize, usize)> = None;
    let segments: Vec<(std::ops::Range<usize>, bool)> = match keep {
        Some((k0, k1)) => vec![(0..k0, false), (k0..k1, true), (k1..phys.len(), false)],
        None => vec![(0..phys.len(), false)],
    };
    for (range, raw) in segments {
        if range.is_empty() && !(range.start == 0 && phys.is_empty()) {
            continue;
        }
        let cur_here = if range.contains(&cur_phys) || (phys.is_empty() && cur_phys == 0) {
            Some((cur_phys - range.start, cursor.col))
        } else {
            None
        };
        if raw {
            let base = out.len();
            raw_out = Some((range.start, range.end, base));
            for p in range.clone() {
                let (cells, wrapped) = &phys[p];
                let mut row: Vec<Cell> = cells.iter().take(ncols).cloned().collect();
                if row.len() == ncols
                    && ncols > 0
                    && row[ncols - 1].flags.contains(Flags::WIDE)
                    && cells
                        .get(ncols)
                        .is_some_and(|c| c.flags.contains(Flags::WIDE_CONTINUATION))
                {
                    row[ncols - 1] = Cell::blank();
                }
                out.push((row, *wrapped && p + 1 < range.end));
            }
            if let Some((ci, col)) = cur_here {
                new_cur = Some((base + ci, col.min(new_cols)));
            }
        } else {
            let slice = &phys[range];
            if let Some(c) = rewrap_rows(slice, cur_here, old_cols, ncols, new_cols, &mut out) {
                new_cur = Some(c);
            }
        }
    }
    let (new_cur_phys, new_cur_col) = new_cur.unwrap_or((out.len().saturating_sub(1), 0));
    if out.is_empty() {
        out.push((Vec::new(), false));
    }

    // 4. Cut the screen from the bottom, but never above the cursor.
    let total = out.len();
    let screen_rows = new_rows as usize;
    let mut start = total.saturating_sub(screen_rows);
    if new_cur_phys < start {
        start = new_cur_phys;
    }
    let end = (start + screen_rows).min(total);
    let new_grid = Grid::from_rows(new_rows, new_cols, &out[start..end]);
    let cursor_row = (new_cur_phys - start).min(screen_rows - 1) as u16;
    let mut hist: VecDeque<HistRow> = out[..start]
        .iter()
        .map(|(c, w)| HistRow {
            cells: c.clone(),
            wrapped: *w,
        })
        .collect();
    while hist.len() > max_history {
        hist.pop_front();
    }
    ReflowOut {
        grid: new_grid,
        cursor: CursorState {
            row: cursor_row,
            col: new_cur_col.min(new_cols),
            ..cursor
        },
        history: hist,
        screen_start: start,
        raw: raw_out,
    }
}

/// The physical-row range (history first, then screen) the shell owns
/// right now, from the OSC 133 marks: the last prompt start (`A`) at or
/// above the cursor, through the matching output start (`C`) if the
/// command is running, else to the end. `None` without shell integration
/// or when the prompt has scrolled out of history.
fn shell_owned_rows(
    marks: &[(u64, u8)],
    evicted: u64,
    hist_n: usize,
    cursor_row: u16,
) -> Option<(usize, usize)> {
    let cur_abs = evicted + hist_n as u64 + cursor_row as u64;
    let (ai, a) = marks
        .iter()
        .enumerate()
        .rev()
        .find(|(_, (r, k))| *k == b'A' && *r <= cur_abs)
        .map(|(i, (r, _))| (i, *r))?;
    if a < evicted {
        return None;
    }
    let c = marks[ai + 1..]
        .iter()
        .find(|(_, k)| *k == b'C')
        .map(|(r, _)| *r);
    let k0 = (a - evicted) as usize;
    let k1 = match c {
        Some(c) if c > a => (c - evicted) as usize,
        Some(_) => return None,
        None => usize::MAX,
    };
    Some((k0, k1))
}

/// Carry prompt marks across a reflow: rows in the passthrough region keep
/// a 1:1 mapping (`raw`), and so does the row just past it — the output
/// mark (`C`) that ends the region, where the re-wrapped output starts.
/// Everything else was renumbered and is dropped. Losing that `C` made
/// the next resize treat the running command's output as the shell's,
/// so it stayed wrapped at whatever width the first resize left it.
fn remap_marks(marks: &mut Vec<(u64, u8)>, evicted: u64, raw: Option<(usize, usize, usize)>) {
    let Some((k0, k1, o0)) = raw else {
        marks.clear();
        return;
    };
    marks.retain_mut(|(abs, _)| {
        let Some(p) = abs.checked_sub(evicted) else {
            return false;
        };
        let p = p as usize;
        if p < k0 || p > k1 {
            return false;
        }
        *abs = evicted + (o0 + (p - k0)) as u64;
        true
    });
}

fn push_color(params: &mut Vec<String>, c: Color, base: u8, bright_base: u8, ext: u8) {
    match c {
        Color::Default => {}
        Color::Named(n) => {
            let i = n.ansi_idx();
            if i < 8 {
                params.push((base + i).to_string());
            } else {
                params.push((bright_base + i - 8).to_string());
            }
        }
        Color::Indexed(i) => params.push(format!("{ext};5;{i}")),
        Color::Rgb(r, g, b) => params.push(format!("{ext};2;{r};{g};{b}")),
    }
}

/// A cell that carries nothing worth re-sending at the end of a row.
fn plain_blank(c: &Cell) -> bool {
    (c.ch.is_empty() || c.ch == " ")
        && c.bg == Color::Default
        && !c
            .flags
            .intersects(Flags::INVERSE | Flags::UNDERLINE | Flags::STRIKETHROUGH)
}

/// Serialise one row, trimming trailing plain blanks unless `trim` is
/// off (soft-wrapped rows must stay full width).
fn dump_row<'a>(
    out: &mut Vec<u8>,
    cells: impl Iterator<Item = &'a Cell>,
    sgr: &mut SgrState,
    trim: bool,
) {
    let cells: Vec<&Cell> = cells.collect();
    let end = if trim {
        cells
            .iter()
            .rposition(|c| !plain_blank(c))
            .map(|i| i + 1)
            .unwrap_or(0)
    } else {
        cells.len()
    };
    for c in &cells[..end] {
        if c.flags.contains(Flags::WIDE_CONTINUATION) {
            continue;
        }
        let mut want = *sgr;
        want.set(c.fg, c.bg, c.ul, c.flags);
        if want != *sgr {
            want.emit(out);
            *sgr = want;
        }
        if c.ch.is_empty() {
            out.push(b' ');
        } else {
            out.extend_from_slice(c.ch.as_bytes());
        }
    }
}

/// Put the cursor at `c` in a dump: a CUP, and when `c` is waiting to
/// wrap, the cell in the last column printed again so the receiving
/// parser is waiting too. No sequence sets a pending wrap directly;
/// printing into the last column is how xterm gets there, and the cell
/// already holds that character. Leaves the SGR at its default.
fn dump_cursor(out: &mut Vec<u8>, grid: &Grid, c: &CursorState) {
    let cols = grid.cols();
    if c.col < cols || cols == 0 {
        out.extend_from_slice(format!("\x1b[{};{}H", c.row + 1, c.col + 1).as_bytes());
        return;
    }
    let mut start = cols - 1;
    if cols >= 2
        && grid
            .cell(c.row, start)
            .is_some_and(|cell| cell.is_wide_continuation())
    {
        start -= 1;
    }
    out.extend_from_slice(format!("\x1b[{};{}H", c.row + 1, start + 1).as_bytes());
    let blank = Cell::default();
    let cell = grid.cell(c.row, start).unwrap_or(&blank);
    let mut sgr = SgrState::default();
    sgr.set(cell.fg, cell.bg, cell.ul, cell.flags);
    sgr.emit(out);
    if cell.ch.is_empty() {
        out.push(b' ');
    } else {
        out.extend_from_slice(cell.ch.as_bytes());
    }
    out.extend_from_slice(b"\x1b[0m");
}

/// `CSI > flags u` for each entry of a kitty keyboard stack, bottom
/// first, so the receiving parser holds the whole stack and a program's
/// later pop lands where it does here.
fn dump_kitty_stack(out: &mut Vec<u8>, stack: &[u8]) {
    for f in stack {
        out.extend_from_slice(format!("\x1b[>{f}u").as_bytes());
    }
}

/// One row's cells for `Term::inspect`: `col:glyph/width` for every cell
/// up to the last one that isn't a default blank, then how many blanks
/// follow. A glyph is `'c'` for printable ASCII, else its code points
/// (`U+276F`, `U+2764+FE0F`); `cont` is the right half of a wide glyph,
/// `empty` a cell nothing was printed in. A width Ply gives that differs
/// from the base character's own (VS16 promotes `❤` to 2) is marked
/// `/2 (base 1)`, the disagreement with a shell that counts 1.
fn inspect_row(grid: &Grid, row: u16) -> String {
    let cols = grid.cols();
    let default_blank = |c: &Cell| {
        c.ch.is_empty()
            && c.bg == Color::Default
            && !c.flags.intersects(Flags::WIDE | Flags::WIDE_CONTINUATION)
    };
    let end = (0..cols)
        .rev()
        .find(|&c| grid.cell(row, c).is_some_and(|cell| !default_blank(cell)))
        .map_or(0, |c| c + 1);
    let mut parts: Vec<String> = Vec::new();
    for c in 0..end {
        let Some(cell) = grid.cell(row, c) else {
            continue;
        };
        let n = c + 1;
        if cell.is_wide_continuation() {
            parts.push(format!("{n}:cont"));
            continue;
        }
        let w = if cell.is_wide() { 2 } else { 1 };
        let glyph = match cell.ch.as_str() {
            "" => "empty".to_string(),
            s if s.len() == 1 && s.as_bytes()[0].is_ascii_graphic() || s == " " => {
                format!("'{s}'")
            }
            s => {
                let cps: Vec<String> = s.chars().map(|ch| format!("{:04X}", ch as u32)).collect();
                format!("U+{}", cps.join("+"))
            }
        };
        let base = cell
            .ch
            .chars()
            .next()
            .and_then(UnicodeWidthChar::width)
            .unwrap_or(1)
            .max(1);
        if !cell.ch.is_empty() && base != w {
            parts.push(format!("{n}:{glyph}/{w} (base {base})"));
        } else {
            parts.push(format!("{n}:{glyph}/{w}"));
        }
    }
    if end < cols {
        parts.push(format!("{}-{}: blank", end + 1, cols));
    }
    parts.join(" ")
}

/// Bytes held back during a DEC 2026 synchronized update.
struct SyncBuffer {
    started: std::time::Instant,
    buf: Vec<u8>,
}

/// Longest a program may hold a synchronized update before we draw what
/// we have. Kitty uses ~1 s as well.
const SYNC_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(1000);
/// Hard cap on buffered bytes during a synchronized update.
const SYNC_MAX_BYTES: usize = 4 * 1024 * 1024;
const ESU: &[u8] = b"\x1b[?2026l";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Charset {
    Ascii,
    DecSpecialGraphics,
}

/// State machine that watches the byte stream for APC framing
/// (`\x1b _ ... \x1b \\` or `\x9c` terminator) and routes captured bytes
/// to a Kitty graphics handler instead of vte (which drops them).
#[derive(Debug, Default)]
struct ApcScanner {
    state: ApcState,
    /// Bytes collected inside the current APC sequence (everything between
    /// the opening `_` and the closing terminator, exclusive).
    buf: Vec<u8>,
    /// The rest of the current APC is skipped, not collected: it grew past
    /// `APC_MAX`, or images are off (`skip_apc`).
    dropping: bool,
    /// Skip every APC (a term that never shows images).
    skip_apc: bool,
    /// Bytes of the OSC under way that vte keeps (`ApcState::InOsc`).
    osc_stored: usize,
    /// The last OSC to end held more than vte keeps (`VTE_OSC_RAW`):
    /// vte dispatches it cut short, so it can't be taken at its word.
    osc_truncated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum ApcState {
    /// Pass-through — every byte is forwarded to vte.
    #[default]
    Idle,
    /// Saw `\x1b`; next byte decides whether this is an APC sequence
    /// (`_`) or some other ESC sequence that goes back to vte.
    SawEsc,
    /// Inside an APC payload. Collect bytes until we see the terminator.
    InApc,
    /// Inside an APC payload and just saw `\x1b`; if the next byte is
    /// `\`, the APC ends. Anything else aborts (silently — malformed
    /// APCs are common from buggy emitters).
    InApcSawEsc,
    /// After `ESC ]`: an OSC, passed through to vte as ever, only counted
    /// (`VTE_OSC_RAW`). Ends where vte's does: BEL, CAN, SUB or ESC.
    InOsc,
}

/// Kitty graphics protocol image format. `Png` carries PNG-encoded bytes
/// (still need to be png-decoded by the renderer); `Rgb` / `Rgba` are raw
/// pixel data already laid out as width × height. We only emit a
/// `KittyImage` once all chunks of a transmission have arrived.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KittyFormat {
    #[default]
    Png,
    Rgb,
    Rgba,
}

/// One *complete* Kitty graphics protocol transmission. The APC-level
/// `m=1` chunks have all been reassembled into `payload`; the renderer
/// side base64-decodes it (then PNG-decodes if `format == Png`) on a
/// worker thread.
#[derive(Debug, Clone)]
pub struct KittyImage {
    /// Image id from `i=` (0 if the sender didn't supply one). Used to
    /// disambiguate concurrent transmissions and to address the image
    /// later in `a=p` / `a=d` actions.
    pub id: u32,
    /// Raw payload — base64 in almost every real transmission. The
    /// renderer side decodes it.
    pub payload: Vec<u8>,
    pub format: KittyFormat,
    /// Action — `T` (transmit+display), `d` (delete), `q` (query),
    /// `p` (place), `t` (transmit-only). Captured verbatim so the
    /// renderer can branch.
    pub action: u8,
    /// `s` / `v`: width / height in pixels for raw pixel formats. Zero
    /// when the format is PNG (the decoder gets dimensions from the
    /// file header itself).
    pub raw_width: u32,
    pub raw_height: u32,
    /// Cell coords (0-based) where the cursor sat when the LAST chunk of
    /// this transmission arrived — i.e. where the image is meant to be
    /// placed for default `a=T` action. The renderer side uses this to
    /// position the quad on screen.
    pub place_row: u16,
    pub place_col: u16,
    /// `c=` / `r=`: requested display size in cells. Zero means "use
    /// the image's natural pixel size mapped 1:1 to cells". chafa and
    /// `kitty +kitten icat` always set these so the image fits a
    /// predictable cell rect.
    pub cells_w: u16,
    pub cells_h: u16,
    /// `z=` z-order. Higher values draw on top of lower. Sender can
    /// supply negative values too — preserved as `i32`.
    pub z_index: i32,
    /// `d=` delete-spec for `a=d`. Single capital letter from the
    /// Kitty graphics-protocol delete vocabulary (`A`/`a` = all,
    /// `I`/`i` = by id, etc.). 0 when not set.
    pub delete_spec: u8,
    /// `X=` / `Y=` sub-cell pixel offsets from the placement cell's
    /// top-left. chafa never sets these but the spec allows pixel-
    /// accurate placement so emitters can fine-tune image alignment.
    pub offset_x: u32,
    pub offset_y: u32,
    /// `p=` placement id — distinguishes multiple placements of the
    /// same image. We currently key on `(pane, image_id)` only and
    /// keep this for round-tripping to / from the renderer.
    pub placement_id: u32,
    /// `I=` image-number — an alternate id space that some emitters
    /// use when they don't want to manage `i=` ids. Stored verbatim.
    pub image_number: u32,
}

/// In-flight transmission state for an image-id. Each `m=1` APC appends
/// to the buffer; the `m=0` APC finalises and emits a `KittyImage`.
#[derive(Debug, Clone)]
struct PendingTransmission {
    /// When the last chunk arrived (`KITTY_PENDING_TTL`).
    touched: std::time::Instant,
    payload: Vec<u8>,
    format: KittyFormat,
    action: u8,
    raw_width: u32,
    raw_height: u32,
    cells_w: u16,
    cells_h: u16,
    z_index: i32,
    delete_spec: u8,
    offset_x: u32,
    offset_y: u32,
    placement_id: u32,
    image_number: u32,
}

impl PendingTransmission {
    fn new(touched: std::time::Instant) -> Self {
        Self {
            touched,
            payload: Vec::new(),
            format: KittyFormat::default(),
            action: 0,
            raw_width: 0,
            raw_height: 0,
            cells_w: 0,
            cells_h: 0,
            z_index: 0,
            delete_spec: 0,
            offset_x: 0,
            offset_y: 0,
            placement_id: 0,
            image_number: 0,
        }
    }
}

/// Most bytes one APC may carry; past it the rest of it is skipped. A
/// Kitty image sent in one piece is the large case (chunked ones send
/// 4 KiB at a time).
const APC_MAX: usize = 64 * 1024 * 1024;
/// Most bytes one Kitty transfer may assemble to; a larger one is dropped
/// whole, never shown cut short.
const KITTY_TRANSFER_MAX: usize = 64 * 1024 * 1024;
/// Most bytes of unfinished Kitty transfers a term holds at once.
const KITTY_PENDING_MAX: usize = 128 * 1024 * 1024;
/// An unfinished Kitty transfer nothing has been added to for this long
/// is dropped: its program died or gave up.
const KITTY_PENDING_TTL: std::time::Duration = std::time::Duration::from_secs(5 * 60);
/// Most ids of dropped transfers remembered (`State::kitty_dropped`).
const KITTY_DROPPED_MAX: usize = 64;
/// vte's `MAX_OSC_RAW`: the bytes of one OSC it keeps (its default
/// `no_std` build keeps them in a fixed buffer, so an OSC costs no more
/// than this however long it is). Past it the rest is dropped without a
/// word and the sequence is dispatched cut short: `ApcScanner` counts the
/// same bytes to know when that happened.
const VTE_OSC_RAW: usize = 1024;
/// vte's `MAX_OSC_PARAMS`: past its 16th parameter it drops the `;`
/// separators, so a sequence that long can't be read back as sent.
const VTE_MAX_OSC_PARAMS: usize = 16;

/// The target of `OSC 8 ; params ; uri`, exactly as printed. The parser
/// splits at every `;`, and a target may contain them, so the pieces are
/// joined back; `None` for an empty target (the link ends), and for one
/// that can't be read back exactly: not UTF-8, longer than a link may be,
/// or past the parser's parameter limit.
fn osc8_target(params: &[&[u8]]) -> Option<String> {
    if params.len() < 3 || params.len() >= VTE_MAX_OSC_PARAMS {
        return None;
    }
    let parts = &params[2..];
    let len = parts.iter().map(|p| p.len()).sum::<usize>() + parts.len() - 1;
    if len == 0 || len > crate::links::LINK_URI_MAX {
        return None;
    }
    let mut uri = Vec::with_capacity(len);
    for (i, p) in parts.iter().enumerate() {
        if i > 0 {
            uri.push(b';');
        }
        uri.extend_from_slice(p);
    }
    String::from_utf8(uri).ok()
}

impl ApcScanner {
    /// Feed one byte through the APC filter, releasing zero, one, or two
    /// bytes downstream to vte via the `forward` callback. Inside an APC
    /// the bytes are accumulated into `self.buf` instead. The two-byte
    /// release happens when we'd held an ESC speculatively and it turned
    /// out NOT to be the start of an APC — we have to flush the buffered
    /// ESC and the current byte to vte in order.
    ///
    /// Also counts the bytes of each OSC on its way to vte that vte keeps,
    /// and says at its end whether vte had to drop some
    /// (`osc_truncated`), so the term never acts on a target vte cut
    /// short.
    fn step(&mut self, b: u8, mut forward: impl FnMut(u8)) {
        match self.state {
            ApcState::Idle => {
                if b == 0x1b {
                    self.state = ApcState::SawEsc;
                } else {
                    forward(b);
                }
            }
            ApcState::SawEsc => {
                if b == b'_' {
                    // APC start — drop both bytes from the vte stream.
                    self.state = ApcState::InApc;
                    self.buf.clear();
                    self.dropping = self.skip_apc;
                } else {
                    // False alarm — flush the buffered ESC and the current
                    // byte to vte so it can dispatch this as a regular ESC
                    // / CSI / OSC sequence.
                    forward(0x1b);
                    if b == 0x1b {
                        self.state = ApcState::SawEsc;
                    } else {
                        forward(b);
                        if b == b']' {
                            self.state = ApcState::InOsc;
                            self.osc_stored = 0;
                        } else {
                            self.state = ApcState::Idle;
                        }
                    }
                }
            }
            ApcState::InOsc => match b {
                // vte dispatches it on the ESC (released with the next
                // byte); what follows is decided as after any ESC.
                0x1b => {
                    self.osc_truncated = self.osc_stored > VTE_OSC_RAW;
                    self.state = ApcState::SawEsc;
                }
                0x07 | 0x18 | 0x1a => {
                    self.osc_truncated = self.osc_stored > VTE_OSC_RAW;
                    forward(b);
                    self.state = ApcState::Idle;
                }
                _ => {
                    // vte keeps 0x20..=0xff but the `;` that split it.
                    if b >= 0x20 && b != b';' {
                        self.osc_stored += 1;
                    }
                    forward(b);
                }
            },
            ApcState::InApc => {
                if b == 0x1b {
                    self.state = ApcState::InApcSawEsc;
                } else if b == 0x9c {
                    // Single-byte ST terminator.
                    self.state = ApcState::Idle;
                } else {
                    self.put(b);
                }
            }
            ApcState::InApcSawEsc => {
                if b == b'\\' {
                    // Proper ESC \ ST terminator — APC is done.
                    self.state = ApcState::Idle;
                } else {
                    // Malformed — the ESC was part of the payload after
                    // all. Push the ESC into the buffer, treat current
                    // byte as next.
                    self.put(0x1b);
                    if b == 0x9c {
                        self.state = ApcState::Idle;
                    } else if b == 0x1b {
                        self.state = ApcState::InApcSawEsc;
                    } else {
                        self.put(b);
                        self.state = ApcState::InApc;
                    }
                }
            }
        }
    }

    /// One byte of an APC's body: collected, unless it is being skipped.
    /// Past `APC_MAX` the rest of it is skipped and what was collected let
    /// go: it can only have been an image too large to keep.
    fn put(&mut self, b: u8) {
        if self.dropping {
            return;
        }
        if self.buf.len() >= APC_MAX {
            self.dropping = true;
            self.buf = Vec::new();
            return;
        }
        self.buf.push(b);
    }

    /// If the previous `step` just completed an APC, take ownership of the
    /// captured bytes and split into the Kitty `(keys, payload)` parts.
    /// Returns `None` if no APC just finished.
    fn take_completed(&mut self) -> Option<(String, Vec<u8>)> {
        if !matches!(self.state, ApcState::Idle) || self.buf.is_empty() {
            return None;
        }
        let buf = std::mem::take(&mut self.buf);
        // Kitty graphics protocol APCs start with `G`; bail on anything
        // else (could be a different APC namespace).
        if buf.first() != Some(&b'G') {
            return None;
        }
        let body = &buf[1..];
        let sep = body.iter().position(|&b| b == b';');
        let (keys_bytes, payload) = match sep {
            Some(idx) => (&body[..idx], body[idx + 1..].to_vec()),
            None => (body, Vec::new()),
        };
        let keys = std::str::from_utf8(keys_bytes).ok()?.to_string();
        Some((keys, payload))
    }
}

impl Term {
    pub fn new(rows: u16, cols: u16) -> Self {
        Self {
            parser: Parser::new(),
            state: State {
                rows: rows.max(1),
                cols: cols.max(1),
                grid: Grid::new(rows.max(1), cols.max(1)),
                saved_primary: None,
                saved_primary_cursor: None,
                cursor: CursorState::default(),
                saved_cursor: CursorState::default(),
                mode: TermMode::defaults(),
                saved_dec_modes: std::collections::BTreeMap::new(),
                kitty_kbd_main: Vec::new(),
                kitty_kbd_alt: Vec::new(),
                sync: None,
                history: VecDeque::new(),
                max_history: SCROLLBACK_ROWS,
                scrollback_offset: 0,
                cursor_style: CursorStyle::default(),
                default_cursor_style: CursorStyle::default(),
                title: String::new(),
                cwd: None,
                links: Default::default(),
                swept_rev: 0,
                osc_truncated: false,
                abs_base: 0,
                marks: Vec::new(),
                last_exit: None,
                last_command: None,
                finished: None,
                command_cwd: None,
                command_open: false,
                input_at: None,
                input_unseen: false,
                c_at_line_start: false,
                at_prompt: false,
                bell_pending: 0,
                notices: None,
                running: None,
                osc99: None,
                revision: 0,
                pending_response: Vec::new(),
                palette_fg_rgb: [0xdc, 0xdc, 0xdc],
                palette_bg_rgb: [0x0c, 0x0c, 0x12],
                palette_cursor_rgb: [0xc8, 0xc8, 0xd2],
                scroll_top: 0,
                scroll_bottom: rows.max(1).saturating_sub(1),
                g0_charset: Charset::Ascii,
                apc: ApcScanner::default(),
                pending_kitty_images: Vec::new(),
                kitty_pending: std::collections::HashMap::new(),
                kitty_dropped: Vec::new(),
                keep_images: true,
            },
        }
    }

    /// Paint the primary screen — the tail of history, then the grid —
    /// into `out`. Each history row ends in CR LF so the receiving parser
    /// scrolls it into its own history exactly as it happened here.
    /// Soft-wrapped rows are emitted in full with no newline: the receiving
    /// parser (same width) wraps at the same place and marks the row
    /// wrapped, so reflow works after an attach too.
    ///
    /// While the alt screen is up the primary grid lives in
    /// `saved_primary`, so this paints what the user would see on exiting
    /// the full-screen program, not the program itself.
    fn dump_primary(&self, out: &mut Vec<u8>, sgr: &mut SgrState, max_history: usize) {
        let st = &self.state;
        let main_grid = if st.mode.contains(TermMode::ALT_SCREEN) {
            st.saved_primary.as_ref().unwrap_or(&st.grid)
        } else {
            &st.grid
        };
        let skip = st.history.len().saturating_sub(max_history);
        for row in st.history.iter().skip(skip) {
            dump_row(out, row.cells.iter(), sgr, !row.wrapped);
            if !row.wrapped {
                out.extend_from_slice(b"\r\n");
            }
        }
        let (rows, cols) = (main_grid.rows(), main_grid.cols());
        for r in 0..rows {
            let cells = (0..cols).filter_map(|c| main_grid.cell(r, c));
            let wrapped = main_grid.wrapped(r);
            dump_row(out, cells, sgr, !wrapped);
            if r + 1 < rows && !wrapped {
                out.extend_from_slice(b"\r\n");
            }
        }
    }

    /// A re-render for *persistence*: scrollback and the primary screen,
    /// and deliberately nothing else.
    ///
    /// `dump_state` reproduces the live terminal for a client that is
    /// attaching to a pane whose program is still running. This is for the
    /// opposite case — the daemon writes it to disk, and it is fed to a
    /// pane whose program is *gone*, because a fresh shell is spawned in
    /// its place on restore. So everything that belonged to that program
    /// is dropped: the alt screen (its full-screen UI), mouse tracking,
    /// bracketed paste, application cursor keys, the kitty flags, the
    /// charset, its scroll region and its title. Restoring those would
    /// leave the new shell wearing a dead program's modes, with nothing
    /// running to turn them off.
    ///
    /// The cursor lands where the primary cursor was, so the new shell's
    /// first prompt paints over the old one instead of below it. Written
    /// at one width and replayed at another the rows wrap differently —
    /// the layout snapshot records the session size, so in practice they
    /// match.
    pub fn dump_scrollback(&self, max_history: usize) -> Vec<u8> {
        let st = &self.state;
        let mut out: Vec<u8> = Vec::with_capacity(16 * 1024);
        out.extend_from_slice(b"\x1bc\x1b[?25l");
        let mut sgr = SgrState::default();
        self.dump_primary(&mut out, &mut sgr, max_history);
        out.extend_from_slice(b"\x1b[0m");
        let cursor = if st.mode.contains(TermMode::ALT_SCREEN) {
            st.saved_primary_cursor.unwrap_or(st.cursor)
        } else {
            st.cursor
        };
        out.extend_from_slice(format!("\x1b[{};{}H", cursor.row + 1, cursor.col + 1).as_bytes());
        out.extend_from_slice(b"\x1b[?25h");
        out
    }

    /// Re-render the terminal's entire state as a byte stream that, fed to
    /// a fresh `Term` of the same size, reproduces it: scrollback, both
    /// screens, attributes, cursor, and every mode an application may have
    /// set. The daemon sends this on attach (and to resync a client that
    /// fell behind) instead of replaying raw PTY output, so a client never
    /// starts mid-escape-sequence — the tmux approach.
    pub fn dump_state(&self) -> Vec<u8> {
        let st = &self.state;
        let mut out: Vec<u8> = Vec::with_capacity(64 * 1024);
        // Reset everything, hide the cursor while we paint.
        out.extend_from_slice(b"\x1bc\x1b[?25l");
        // XTSAVE slots, first, while the receiving screen is still blank:
        // set each mode to its saved value, save it, put it back to what
        // RIS (and the hidden cursor) left. A program that saved a mode
        // before the attach restores it after, in the window as here.
        // Done per mode, so mouse levels (exclusive) don't disturb each
        // other; a saved alt screen flips a still-empty screen and back.
        let painting = TermMode::defaults() | TermMode::CURSOR_HIDDEN;
        for (&n, &v) in &st.saved_dec_modes {
            let back = dec_mode_in(painting, n).unwrap_or(false);
            let hl = |on: bool| if on { 'h' } else { 'l' };
            out.extend_from_slice(
                format!("\x1b[?{n}{}\x1b[?{n}s\x1b[?{n}{}", hl(v), hl(back)).as_bytes(),
            );
        }
        let on_alt = st.mode.contains(TermMode::ALT_SCREEN);
        let mut sgr = SgrState::default();
        self.dump_primary(&mut out, &mut sgr, DUMP_MAX_HISTORY_ROWS);
        out.extend_from_slice(b"\x1b[0m");
        sgr = SgrState::default();

        // Scroll region (homes the cursor, so it precedes the CUP).
        if !on_alt && (st.scroll_top != 0 || st.scroll_bottom + 1 != st.rows) {
            out.extend_from_slice(
                format!("\x1b[{};{}r", st.scroll_top + 1, st.scroll_bottom + 1).as_bytes(),
            );
        }
        let main_grid = if on_alt {
            st.saved_primary.as_ref().unwrap_or(&st.grid)
        } else {
            &st.grid
        };
        // The DECSC slot: where `ESC 8` / `CSI u` will go, with the
        // attributes it brings back. Lost before, so a program that saved
        // the cursor before a resync restored it to the top-left corner
        // in the window and to the right place in the daemon.
        if st.saved_cursor != CursorState::default() {
            let sc = st.saved_cursor;
            dump_cursor(&mut out, main_grid, &sc);
            let mut want = SgrState::default();
            want.set(sc.fg, sc.bg, sc.ul, sc.flags);
            want.emit(&mut out);
            out.extend_from_slice(b"\x1b7\x1b[0m");
        }
        // The main screen's kitty keyboard stack, whole, while the main
        // screen is the one active; the alt screen's below.
        dump_kitty_stack(&mut out, &st.kitty_kbd_main);
        if !on_alt && !st.kitty_kbd_alt.is_empty() {
            // A stack left on the alt screen by a program that has since
            // left it: pushed from inside an alt screen entered and left
            // again (the primary grid and cursor come back untouched).
            out.extend_from_slice(b"\x1b[?1047h");
            dump_kitty_stack(&mut out, &st.kitty_kbd_alt);
            out.extend_from_slice(b"\x1b[?1047l");
        }
        // Primary cursor. When the alt screen is live this is the position
        // DEC 1049 will restore on exit.
        let primary_cursor = if on_alt {
            st.saved_primary_cursor.unwrap_or(st.cursor)
        } else {
            st.cursor
        };
        dump_cursor(&mut out, main_grid, &primary_cursor);

        if on_alt {
            out.extend_from_slice(b"\x1b[?1049h");
            dump_kitty_stack(&mut out, &st.kitty_kbd_alt);
            let (rows, cols) = (st.grid.rows(), st.grid.cols());
            for r in 0..rows {
                let cells = (0..cols).filter_map(|c| st.grid.cell(r, c));
                dump_row(&mut out, cells, &mut sgr, true);
                if r + 1 < rows {
                    out.extend_from_slice(b"\r\n");
                }
            }
            out.extend_from_slice(b"\x1b[0m");
            if st.scroll_top != 0 || st.scroll_bottom + 1 != st.rows {
                out.extend_from_slice(
                    format!("\x1b[{};{}r", st.scroll_top + 1, st.scroll_bottom + 1).as_bytes(),
                );
            }
            dump_cursor(&mut out, &st.grid, &st.cursor);
        }

        // Modes.
        let m = st.mode;
        if m.contains(TermMode::APPLICATION_CURSOR) {
            out.extend_from_slice(b"\x1b[?1h");
        }
        if !m.contains(TermMode::AUTOWRAP) {
            out.extend_from_slice(b"\x1b[?7l");
        }
        if m.contains(TermMode::MOUSE_X10) {
            out.extend_from_slice(b"\x1b[?9h");
        }
        if m.contains(TermMode::MOUSE_CLICK) {
            out.extend_from_slice(b"\x1b[?1000h");
        }
        if m.contains(TermMode::MOUSE_BUTTON) {
            out.extend_from_slice(b"\x1b[?1002h");
        }
        if m.contains(TermMode::MOUSE_MOTION) {
            out.extend_from_slice(b"\x1b[?1003h");
        }
        if m.contains(TermMode::MOUSE_SGR) {
            out.extend_from_slice(b"\x1b[?1006h");
        }
        if m.contains(TermMode::FOCUS_REPORT) {
            out.extend_from_slice(b"\x1b[?1004h");
        }
        if m.contains(TermMode::BRACKETED_PASTE) {
            out.extend_from_slice(b"\x1b[?2004h");
        }
        if st.g0_charset == Charset::DecSpecialGraphics {
            out.extend_from_slice(b"\x1b(0");
        }
        let decscusr = match (st.cursor_style.shape, st.cursor_style.blink) {
            (CursorShape::Block, true) => 1,
            (CursorShape::Block, false) => 2,
            (CursorShape::Underline, true) => 3,
            (CursorShape::Underline, false) => 4,
            (CursorShape::Bar, true) => 5,
            (CursorShape::Bar, false) => 6,
        };
        out.extend_from_slice(format!("\x1b[{decscusr} q").as_bytes());
        if !st.title.is_empty() {
            out.extend_from_slice(b"\x1b]2;");
            out.extend_from_slice(st.title.as_bytes());
            out.extend_from_slice(b"\x1b\\");
        }
        // Pending attributes for whatever the program prints next.
        let mut want = SgrState::default();
        want.set(st.cursor.fg, st.cursor.bg, st.cursor.ul, st.cursor.flags);
        want.emit(&mut out);
        if m.contains(TermMode::CURSOR_HIDDEN) {
            out.extend_from_slice(b"\x1b[?25l");
        } else {
            out.extend_from_slice(b"\x1b[?25h");
        }
        // A synchronized update still being held: the receiving parser
        // holds the same bytes, so the ESU that releases them here
        // releases them there. Dropped before, which left a replica
        // missing whatever the frame drew.
        if let Some(sync) = &st.sync {
            out.extend_from_slice(b"\x1b[?2026h");
            out.extend_from_slice(&sync.buf);
        }
        out
    }

    /// Drain accumulated terminal-side responses (DA / DSR / OSC color
    /// reports). Caller writes the returned bytes back to the PTY master so
    /// the program that issued the query receives its answer.
    pub fn take_responses(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.state.pending_response)
    }

    /// Cap on history rows kept for the primary screen.
    pub fn max_history(&self) -> usize {
        self.state.max_history
    }

    /// Change the cap on history rows; [`SCROLLBACK_ROWS`] until this is
    /// called. Ply's own panes never call it.
    pub fn set_max_history(&mut self, rows: usize) {
        self.state.max_history = rows.max(1);
        while self.state.history.len() > self.state.max_history {
            self.state.history.pop_front();
        }
    }

    /// The cursor look used until an application sets its own (and what
    /// `DECSCUSR 0` / RIS return to).
    pub fn set_default_cursor_style(&mut self, style: CursorStyle) {
        let was_default = self.state.cursor_style == self.state.default_cursor_style;
        self.state.default_cursor_style = style;
        if was_default {
            self.state.cursor_style = style;
        }
    }

    /// Inform the parser of the active theme's fg/bg/cursor RGB so it can
    /// answer OSC 10/11/12 queries with accurate values.
    pub fn set_palette_colors(&mut self, fg: [u8; 3], bg: [u8; 3], cursor: [u8; 3]) {
        self.state.palette_fg_rgb = fg;
        self.state.palette_bg_rgb = bg;
        self.state.palette_cursor_rgb = cursor;
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let mut rest = bytes;
        while !rest.is_empty() {
            if self.state.sync.is_some() {
                rest = self.feed_synchronized(rest);
            } else {
                rest = self.feed_raw(rest);
            }
        }
    }

    /// Buffer bytes during a synchronized update. Returns whatever follows
    /// the ESU so the caller can keep parsing normally.
    fn feed_synchronized<'a>(&mut self, bytes: &'a [u8]) -> &'a [u8] {
        let sync = self.state.sync.as_mut().expect("in sync mode");
        // Search for ESU across the seam with what's already buffered.
        let scan_from = sync.buf.len().saturating_sub(ESU.len() - 1);
        sync.buf.extend_from_slice(bytes);
        let found = sync.buf[scan_from..]
            .windows(ESU.len())
            .position(|w| w == ESU)
            .map(|p| scan_from + p);
        if let Some(pos) = found {
            let end = pos + ESU.len();
            // Bytes past the ESU in *this* call belong to the caller.
            let consumed_now = end - (sync.buf.len() - bytes.len());
            let mut held = std::mem::take(&mut self.state.sync)
                .expect("in sync mode")
                .buf;
            held.truncate(end);
            self.parse_all(&held);
            return &bytes[consumed_now..];
        }
        if sync.started.elapsed() > SYNC_TIMEOUT || sync.buf.len() > SYNC_MAX_BYTES {
            let held = std::mem::take(&mut self.state.sync)
                .expect("in sync mode")
                .buf;
            self.parse_all(&held);
        }
        &[]
    }

    /// Parse bytes ignoring any BSU inside them (used to drain a held
    /// synchronized update in one go).
    fn parse_all(&mut self, bytes: &[u8]) {
        let mut rest = bytes;
        while !rest.is_empty() {
            rest = self.feed_raw(rest);
            if self.state.sync.is_some() {
                // A nested BSU inside a held update: don't start buffering
                // again, just keep parsing.
                self.state.sync = None;
            }
        }
    }

    /// Draw a held synchronized update if the program has taken too long.
    /// The GUI calls this from its idle tick so a program that emits BSU
    /// and then stalls doesn't leave the pane frozen. Returns true if
    /// content was released.
    pub fn flush_expired_sync(&mut self) -> bool {
        match &self.state.sync {
            Some(s) if s.started.elapsed() > SYNC_TIMEOUT => {
                let held = std::mem::take(&mut self.state.sync).expect("checked").buf;
                self.parse_all(&held);
                true
            }
            _ => false,
        }
    }

    /// True while a synchronized update is being held.
    pub fn synchronized(&self) -> bool {
        self.state.sync.is_some()
    }

    /// Parse until the end of `bytes` or until a BSU switches us into
    /// buffering mode; returns the unparsed remainder.
    fn feed_raw<'a>(&mut self, bytes: &'a [u8]) -> &'a [u8] {
        // We pre-filter `\x1b _ ... \x1b \\` (APC) sequences before they
        // hit vte — vte 0.13 drops every byte of an APC payload on the
        // floor, which would otherwise lose Kitty graphics protocol
        // transmissions entirely.
        for (i, &b) in bytes.iter().enumerate() {
            // Have to split the borrow on `self.state` because
            // `apc.step` is &mut on `state.apc` and the forward closure
            // calls `parser.advance` with &mut on the whole `state`.
            let State { ref mut apc, .. } = self.state;
            let mut released: [u8; 2] = [0; 2];
            let mut released_len: usize = 0;
            apc.step(b, |pb| {
                if released_len < released.len() {
                    released[released_len] = pb;
                    released_len += 1;
                }
            });
            // Read by `osc_dispatch`, which these bytes may set off.
            self.state.osc_truncated = self.state.apc.osc_truncated;
            for &pb in &released[..released_len] {
                self.parser.advance(&mut self.state, pb);
            }
            // If the APC just terminated, parse its header keys, append
            // payload bytes to the in-flight transmission for that image
            // id, and finalise into a `KittyImage` once `m=0` arrives.
            if let Some((keys, payload)) = self.state.apc.take_completed() {
                self.state.handle_kitty_apc(&keys, payload);
            }
            if self.state.sync.is_some() {
                // BSU just landed: everything after it is held.
                self.state.revision = self.state.revision.wrapping_add(1);
                return &bytes[i + 1..];
            }
        }
        self.state.revision = self.state.revision.wrapping_add(1);
        &[]
    }

    /// Cheap content-hash. Bumped whenever the renderer should reshape.
    pub fn revision(&self) -> u64 {
        self.state.revision
    }

    /// Resize the terminal. The primary screen and its scrollback are
    /// reflowed: soft-wrapped rows are rejoined into logical lines and
    /// re-wrapped at the new width, so narrowing the window never
    /// truncates text and widening un-wraps it (the tmux / kitty
    /// behaviour). The alternate screen is truncated top-left — full-screen
    /// apps redraw on SIGWINCH anyway.
    pub fn resize(&mut self, rows: u16, cols: u16) {
        let rows = rows.max(1);
        let cols = cols.max(1);
        if rows == self.state.rows && cols == self.state.cols {
            return;
        }
        let st = &mut self.state;
        // Absolute index of the oldest history row: marks are absolute, the
        // reflow works in physical indices from that row.
        let evicted = st.abs_base.saturating_sub(st.history.len() as u64);
        if st.mode.contains(TermMode::ALT_SCREEN) {
            st.grid.resize(rows, cols);
            if let Some(primary) = st.saved_primary.take() {
                let cur = st.saved_primary_cursor.unwrap_or_default();
                let keep = shell_owned_rows(&st.marks, evicted, st.history.len(), cur.row);
                let r = reflow(&primary, cur, &st.history, rows, cols, st.max_history, keep);
                st.saved_primary = Some(r.grid);
                st.saved_primary_cursor = Some(r.cursor);
                st.history = r.history;
                remap_marks(&mut st.marks, evicted, r.raw);
                st.abs_base = evicted + r.screen_start as u64;
            } else {
                st.marks.clear();
            }
            st.cursor.row = st.cursor.row.min(rows.saturating_sub(1));
            st.cursor.col = st.cursor.col.min(cols.saturating_sub(1));
        } else {
            let keep = shell_owned_rows(&st.marks, evicted, st.history.len(), st.cursor.row);
            let r = reflow(
                &st.grid,
                st.cursor,
                &st.history,
                rows,
                cols,
                st.max_history,
                keep,
            );
            st.grid = r.grid;
            st.cursor = r.cursor;
            st.history = r.history;
            // Reflow renumbers rows; only marks inside the shell-owned
            // region (which moved as a block) survive — the ones that
            // matter for the next resize.
            remap_marks(&mut st.marks, evicted, r.raw);
            st.abs_base = evicted + r.screen_start as u64;
        }
        st.rows = rows;
        st.cols = cols;
        st.saved_cursor.row = st.saved_cursor.row.min(rows.saturating_sub(1));
        st.saved_cursor.col = st.saved_cursor.col.min(cols.saturating_sub(1));
        st.scrollback_offset = 0;
        // Reset DECSTBM to the new full-screen extents — TUI apps reissue
        // the region on a SIGWINCH-driven repaint, so clamping/resetting
        // here is the same thing real xterms do.
        st.scroll_top = 0;
        st.scroll_bottom = rows.saturating_sub(1);
        st.revision = st.revision.wrapping_add(1);
    }

    pub fn size(&self) -> (u16, u16) {
        (self.state.rows, self.state.cols)
    }

    /// Cell at the *visible* (row, col), respecting scrollback_offset. When
    /// the viewer has scrolled back, rows from history replace the top of the
    /// grid.
    pub fn cell(&self, row: u16, col: u16) -> Option<&Cell> {
        if self.state.scrollback_offset == 0 || self.state.mode.contains(TermMode::ALT_SCREEN) {
            return self.state.grid.cell(row, col);
        }
        let offset = self.state.scrollback_offset as usize;
        let r = row as usize;
        if r < offset {
            // Pull from history. The bottom of history is the most recent
            // scrolled-off row.
            let hist_len = self.state.history.len();
            let idx = hist_len.checked_sub(offset)? + r;
            self.state
                .history
                .get(idx)
                .and_then(|row| row.cells.get(col as usize))
        } else {
            self.state.grid.cell((r - offset) as u16, col)
        }
    }

    /// Where the cursor is drawn: the last column while a wrap is
    /// pending (see `pending_wrap`), never one past it.
    pub fn cursor(&self) -> (u16, u16) {
        (self.state.cursor.row, self.state.cursor_col())
    }

    /// The last character printed filled the last column and the next
    /// one wraps first (xterm's wrap flag).
    pub fn pending_wrap(&self) -> bool {
        self.state.pending_wrap()
    }

    /// The terminal's state for `ply inspect`, as `(name, value)` lines in
    /// a fixed order: size, cursor, every mode that changes what a key
    /// sends or how text lands, the kitty keyboard stacks, and the cells
    /// of the cursor row and the prompt row. Nothing else of the screen
    /// and no scrollback: those may hold secrets. Reads only.
    ///
    /// Names that start with `~` are expected to differ between two
    /// terms that agree (a hold's age); a comparison skips them.
    pub fn inspect(&self) -> Vec<(String, String)> {
        let st = &self.state;
        let on_off = |b: bool| if b { "on" } else { "off" }.to_string();
        let mut v: Vec<(String, String)> = Vec::new();
        let mut put = |k: &str, val: String| v.push((k.to_string(), val));
        put("size", format!("{} rows x {} cols", st.rows, st.cols));
        let on_alt = st.mode.contains(TermMode::ALT_SCREEN);
        put(
            "screen",
            if on_alt { "alternate" } else { "main" }.to_string(),
        );
        let where_ = |c: &CursorState| {
            format!(
                "row {}, col {}{}",
                c.row + 1,
                c.col.min(st.cols.saturating_sub(1)) + 1,
                if c.col >= st.cols {
                    ", wrap pending"
                } else {
                    ""
                }
            )
        };
        put("cursor (1-based)", where_(&st.cursor));
        put("pending wrap", on_off(st.pending_wrap()));
        put(
            "cursor visible",
            on_off(!st.mode.contains(TermMode::CURSOR_HIDDEN)),
        );
        put(
            "saved cursor (DECSC)",
            if st.saved_cursor == CursorState::default() {
                "none".into()
            } else {
                where_(&st.saved_cursor)
            },
        );
        put(
            "DECCKM application cursor keys",
            on_off(st.mode.contains(TermMode::APPLICATION_CURSOR)),
        );
        put(
            "application keypad",
            on_off(st.mode.contains(TermMode::APPLICATION_KEYPAD)),
        );
        put(
            "DECAWM autowrap",
            on_off(st.mode.contains(TermMode::AUTOWRAP)),
        );
        put("origin mode", on_off(st.mode.contains(TermMode::ORIGIN)));
        put(
            "bracketed paste (2004)",
            on_off(st.mode.contains(TermMode::BRACKETED_PASTE)),
        );
        let mouse = match self.mouse_mode() {
            MouseMode::Off => "off",
            MouseMode::X10 => "X10 (9)",
            MouseMode::Click => "click (1000)",
            MouseMode::ButtonMotion => "button motion (1002)",
            MouseMode::AnyMotion => "any motion (1003)",
        };
        let sgr = if st.mode.contains(TermMode::MOUSE_SGR) {
            ", SGR encoding (1006)"
        } else {
            ""
        };
        put("mouse reporting", format!("{mouse}{sgr}"));
        put(
            "focus reporting (1004)",
            on_off(st.mode.contains(TermMode::FOCUS_REPORT)),
        );
        let stack = |s: &[u8]| {
            if s.is_empty() {
                "empty".to_string()
            } else {
                let v: Vec<String> = s.iter().map(u8::to_string).collect();
                format!("[{}] (bottom to top)", v.join(", "))
            }
        };
        put(
            "kitty keyboard stack, main screen",
            stack(&st.kitty_kbd_main),
        );
        put(
            "kitty keyboard stack, alternate screen",
            stack(&st.kitty_kbd_alt),
        );
        put(
            "keys encode as",
            match st.kitty_flags() {
                0 => "legacy (no kitty flags on the active screen)".into(),
                f => format!("kitty flags {f}"),
            },
        );
        match &st.sync {
            Some(sync) => {
                put(
                    "synchronized update (2026)",
                    format!("holding {} bytes", sync.buf.len()),
                );
                put(
                    "~synchronized update held for",
                    format!("{} ms", sync.started.elapsed().as_millis()),
                );
            }
            None => put("synchronized update (2026)", "off".into()),
        }
        put(
            "G0 charset",
            match st.g0_charset {
                Charset::Ascii => "ASCII",
                Charset::DecSpecialGraphics => "DEC special graphics (ESC ( 0)",
            }
            .into(),
        );
        let full = st.scroll_top == 0 && st.scroll_bottom + 1 >= st.rows;
        put(
            "scroll region (DECSTBM)",
            format!(
                "rows {}-{}{}",
                st.scroll_top + 1,
                st.scroll_bottom + 1,
                if full { " (full screen)" } else { "" }
            ),
        );
        put(
            "saved DEC modes (XTSAVE)",
            if st.saved_dec_modes.is_empty() {
                "none".into()
            } else {
                let v: Vec<String> = st
                    .saved_dec_modes
                    .iter()
                    .map(|(n, on)| format!("{n} {}", on_off(*on)))
                    .collect();
                v.join(", ")
            },
        );
        // OSC 133: the newest prompt start on the screen, if any.
        let prompt_row = if on_alt {
            None
        } else {
            st.marks
                .iter()
                .rev()
                .find(|(_, k)| *k == b'A')
                .and_then(|(abs, _)| abs.checked_sub(st.abs_base))
                .filter(|r| *r < st.rows as u64)
                .map(|r| r as u16)
        };
        put(
            "shell integration (OSC 133)",
            if st.marks.is_empty() {
                "no marks seen".into()
            } else if st.at_prompt {
                "at a prompt".into()
            } else {
                "a command is running".into()
            },
        );
        put(
            "prompt start (OSC 133 A)",
            match prompt_row {
                Some(r) => format!("row {}", r + 1),
                None if on_alt => "not shown (alternate screen)".into(),
                None => "not on screen".into(),
            },
        );
        if let Some((below, col)) = st.input_at {
            put(
                "input start (OSC 133 B)",
                format!("{below} rows below the prompt start, col {}", col + 1),
            );
        }
        let row = st.cursor.row;
        put(
            &format!("row {} (cursor) cells", row + 1),
            inspect_row(&st.grid, row),
        );
        if let Some(p) = prompt_row
            && p != row
        {
            put(
                &format!("row {} (prompt start) cells", p + 1),
                inspect_row(&st.grid, p),
            );
        }
        v
    }

    /// Revision stamp of a visible row: identical between two calls only
    /// if nothing in that row changed. `None` while the view is scrolled
    /// into history (rows then come from the history ring, which isn't
    /// stamped), in which case callers should treat every row as dirty.
    pub fn row_revision(&self, row: u16) -> Option<u64> {
        if self.state.scrollback_offset != 0 && !self.state.mode.contains(TermMode::ALT_SCREEN) {
            return None;
        }
        Some(self.state.grid.row_rev(row))
    }

    /// `row_revision` of absolute row `abs`, wherever the viewport is: a
    /// screen row's stamp. `None` for a history row (not stamped): treat
    /// it as dirty. The peek reads another pane's rows this way without
    /// moving that pane's view.
    pub fn abs_row_revision(&self, abs: u64) -> Option<u64> {
        let row = u16::try_from(abs.checked_sub(self.state.abs_base)?).ok()?;
        (row < self.state.grid.rows()).then(|| self.state.grid.row_rev(row))
    }

    pub fn cursor_visible(&self) -> bool {
        !self.state.mode.contains(TermMode::CURSOR_HIDDEN)
    }

    pub fn cursor_style(&self) -> CursorStyle {
        self.state.cursor_style
    }

    pub fn bracketed_paste(&self) -> bool {
        self.state.mode.contains(TermMode::BRACKETED_PASTE)
    }

    pub fn mouse_enabled(&self) -> bool {
        self.state.mode.mouse_enabled()
    }

    pub fn mouse_sgr(&self) -> bool {
        self.state.mode.contains(TermMode::MOUSE_SGR)
    }

    /// Mouse reporting level requested by the application.
    pub fn mouse_mode(&self) -> MouseMode {
        let m = self.state.mode;
        if m.contains(TermMode::MOUSE_MOTION) {
            MouseMode::AnyMotion
        } else if m.contains(TermMode::MOUSE_BUTTON) {
            MouseMode::ButtonMotion
        } else if m.contains(TermMode::MOUSE_CLICK) {
            MouseMode::Click
        } else if m.contains(TermMode::MOUSE_X10) {
            MouseMode::X10
        } else {
            MouseMode::Off
        }
    }

    /// Shell working directory from OSC 7, if the shell reports it.
    pub fn cwd(&self) -> Option<&str> {
        self.state.cwd.as_deref()
    }

    /// True when the shell is sitting at a prompt (OSC 133 A seen, no C
    /// since). Also true if the shell never reported marks at all, so
    /// features that type into the pane still work without integration.
    pub fn at_prompt(&self) -> bool {
        self.state.marks.is_empty() || self.state.at_prompt
    }

    /// Whether any OSC 133 marks have been seen.
    pub fn has_prompt_marks(&self) -> bool {
        !self.state.marks.is_empty()
    }

    /// Exit status of the last completed command (OSC 133 D).
    pub fn last_exit_status(&self) -> Option<i32> {
        self.state.last_exit
    }

    /// The command line the shell reported with its last `OSC 133 C`
    /// (`cmdline_url=`), if it reported one.
    pub fn last_command(&self) -> Option<&str> {
        self.state.last_command.as_deref()
    }

    /// Start (or stop) logging every command that runs to its `D` with a
    /// command line, for `take_finished_commands`. Off by default: the
    /// GUI's replicas never drain it.
    pub fn record_commands(&mut self, on: bool) {
        self.state.finished = on.then(VecDeque::new);
    }

    /// `bytes` are about to reach the shell. The first key typed at a
    /// prompt that sent no `B` finds the cursor where the input starts
    /// (nothing has been echoed yet), which stands in for the `B`: see
    /// `input_at`. The window's answers to the shell's queries travel the
    /// same way and may come before the prompt is drawn, so they don't
    /// count. Cheap when there is nothing to learn.
    pub fn note_typed(&mut self, bytes: &[u8]) {
        let st = &mut self.state;
        if !st.input_unseen || is_terminal_reply(bytes) {
            return;
        }
        st.input_unseen = false;
        let abs = st.abs_base + st.cursor.row as u64;
        if let Some(&(a, _)) = st.marks.iter().rev().find(|(_, k)| *k == b'A')
            && abs >= a
        {
            st.input_at = Some((abs - a, st.cursor.col));
        }
    }

    /// Start (or stop) queueing what the program wants the user told
    /// (`Notice`), for `take_notices`. Off by default: the GUI's replicas
    /// never drain it; the daemon's terms do, after every feed.
    pub fn record_notices(&mut self, on: bool) {
        self.state.notices = on.then(Vec::new);
    }

    /// The notices since the last call, oldest first.
    pub fn take_notices(&mut self) -> Vec<Notice> {
        self.state
            .notices
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default()
    }

    /// The command running since its `OSC 133 C`, if one is: Unix ms at
    /// the `C`, and its command line when the shell gave it. A hot-swap
    /// hands it to the next image, whose term is rebuilt from the screen
    /// alone and would otherwise not know a command was running.
    pub fn running_command(&self) -> Option<(u64, Option<&str>)> {
        self.state.running.as_ref().map(|(t, c)| (*t, c.as_deref()))
    }

    /// Say a command has been running since `started_ms` Unix ms (see
    /// `running_command`); its `D` then reports how long it took.
    pub fn set_running_command(&mut self, running: Option<(u64, Option<String>)>) {
        self.state.running = running;
    }

    /// The commands finished since the last call, oldest first.
    pub fn take_finished_commands(&mut self) -> Vec<FinishedCommand> {
        self.state
            .finished
            .as_mut()
            .map(|log| std::mem::take(log).into())
            .unwrap_or_default()
    }

    /// Hyperlink under a viewport cell (OSC 8).
    pub fn link_at(&self, row: u16, col: u16) -> Option<&str> {
        let idx = self.cell(row, col)?.link?;
        self.state.links.get(idx)
    }

    /// Scroll the viewport so the previous (`dir < 0`) or next (`dir > 0`)
    /// prompt start is at the top. Returns false if there is none.
    pub fn jump_prompt(&mut self, dir: i8) -> bool {
        let st = &self.state;
        if st.mode.contains(TermMode::ALT_SCREEN) {
            return false;
        }
        let top = st.abs_base.saturating_sub(st.scrollback_offset as u64);
        let target = if dir < 0 {
            st.marks
                .iter()
                .filter(|(r, k)| *k == b'A' && *r < top)
                .map(|(r, _)| *r)
                .max()
        } else {
            st.marks
                .iter()
                .filter(|(r, k)| *k == b'A' && *r > top)
                .map(|(r, _)| *r)
                .min()
        };
        let Some(t) = target else {
            return false;
        };
        let offset = st.abs_base.saturating_sub(t).min(st.history.len() as u64) as u16;
        if offset == self.state.scrollback_offset {
            // The target is already where the viewport is (or on screen).
            return false;
        }
        self.state.scrollback_offset = offset;
        self.state.revision = self.state.revision.wrapping_add(1);
        true
    }

    /// Absolute row index of the top of the current viewport.
    pub fn viewport_top_abs(&self) -> u64 {
        self.state
            .abs_base
            .saturating_sub(self.state.scrollback_offset as u64)
    }

    /// Oldest absolute row still available (history start).
    pub fn oldest_abs_row(&self) -> u64 {
        self.state
            .abs_base
            .saturating_sub(self.state.history.len() as u64)
    }

    /// The absolute rows a cursor can visit, oldest and newest: the history
    /// through the screen's last line. The alt screen has no history, so
    /// there it is only the screen.
    pub fn abs_rows(&self) -> (u64, u64) {
        let st = &self.state;
        let last = st.abs_base + st.grid.rows().saturating_sub(1) as u64;
        if st.mode.contains(TermMode::ALT_SCREEN) {
            (st.abs_base, last)
        } else {
            (self.oldest_abs_row(), last)
        }
    }

    /// Cell at an absolute row, wherever the viewport is. Copy mode reads
    /// a selection through this, since its ends can be scrolled off.
    pub fn abs_cell(&self, abs: u64, col: u16) -> Option<&Cell> {
        let st = &self.state;
        if abs >= st.abs_base {
            let row = u16::try_from(abs - st.abs_base).ok()?;
            return st.grid.cell(row, col);
        }
        if st.mode.contains(TermMode::ALT_SCREEN) {
            return None;
        }
        let back = usize::try_from(st.abs_base - abs).ok()?;
        st.history
            .get(st.history.len().checked_sub(back)?)
            .and_then(|row| row.cells.get(col as usize))
    }

    /// Whether absolute row `abs` soft-wraps onto the next: one line the
    /// program printed, split only by the width. Copy mode's word and line
    /// motions run across it and a yank rejoins it.
    pub fn abs_wrapped(&self, abs: u64) -> bool {
        let st = &self.state;
        if abs < st.abs_base && st.mode.contains(TermMode::ALT_SCREEN) {
            return false;
        }
        st.abs_row(abs).is_some_and(|(_, w)| w)
    }

    /// Scroll so absolute row `abs` is the top of the viewport (clamped to
    /// what exists). Returns true if the viewport moved.
    pub fn scroll_to_abs_row(&mut self, abs: u64) -> bool {
        let st = &self.state;
        if st.mode.contains(TermMode::ALT_SCREEN) {
            return false;
        }
        let offset = st.abs_base.saturating_sub(abs).min(st.history.len() as u64) as u16;
        if offset == self.state.scrollback_offset {
            return false;
        }
        self.state.scrollback_offset = offset;
        self.state.revision = self.state.revision.wrapping_add(1);
        true
    }

    /// Case-insensitive substring search over scrollback + screen. Returns
    /// `(absolute row, col, len)` per match, oldest first; capped.
    pub fn find(&self, needle: &str) -> Vec<(u64, u16, u16)> {
        const MAX: usize = 5000;
        let needle: Vec<char> = needle.chars().flat_map(|c| c.to_lowercase()).collect();
        if needle.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        let st = &self.state;
        let oldest = self.oldest_abs_row();
        let last = st.abs_base + st.rows as u64;
        for abs in oldest..last {
            let Some(cells) = self.abs_row_cells(abs) else {
                continue;
            };
            // One entry per cell (continuation cells map to the same char
            // as their wide half so columns stay aligned).
            let chars: Vec<char> = cells
                .iter()
                .map(|c| {
                    c.ch.chars()
                        .next()
                        .map(|ch| ch.to_lowercase().next().unwrap_or(ch))
                        .unwrap_or(' ')
                })
                .collect();
            if chars.len() < needle.len() {
                continue;
            }
            let mut col = 0usize;
            while col + needle.len() <= chars.len() {
                if chars[col..col + needle.len()] == needle[..] {
                    out.push((abs, col as u16, needle.len() as u16));
                    if out.len() >= MAX {
                        return out;
                    }
                    col += needle.len();
                } else {
                    col += 1;
                }
            }
        }
        out
    }

    /// Text of the last command's output: the rows between the most recent
    /// `OSC 133 C` and the `D` (or the current cursor row) after it.
    pub fn last_command_output(&self) -> Option<String> {
        let st = &self.state;
        let (c_row, c_idx) = st
            .marks
            .iter()
            .enumerate()
            .rev()
            .find(|(_, (_, k))| *k == b'C')
            .map(|(i, (r, _))| (*r, i))?;
        let end_row = st.marks[c_idx + 1..]
            .iter()
            .find(|(_, k)| *k == b'D')
            .map(|(r, _)| *r)
            .unwrap_or(st.abs_base + st.cursor.row as u64);
        let mut out = String::new();
        // Output starts on the C row when C opened it (zsh: after zle's
        // newline), else on the row after (C on the command's line), and
        // ends before the D row (the next prompt's line).
        let mut r = if st.c_at_line_start { c_row } else { c_row + 1 };
        while r < end_row {
            let Some(cells) = self.abs_row_cells(r) else {
                break;
            };
            let line: String = cells
                .iter()
                .filter(|c| !c.is_wide_continuation())
                .map(|c| {
                    if c.ch.is_empty() {
                        " ".to_string()
                    } else {
                        c.ch.clone()
                    }
                })
                .collect();
            out.push_str(line.trim_end());
            out.push('\n');
            r += 1;
        }
        Some(out)
    }

    /// Cells of an absolute row, from history or the screen.
    fn abs_row_cells(&self, abs: u64) -> Option<&[Cell]> {
        let st = &self.state;
        if abs >= st.abs_base {
            let r = (abs - st.abs_base) as u16;
            if r >= st.rows {
                return None;
            }
            Some(st.grid.row_cells(r))
        } else {
            let oldest = st.abs_base.saturating_sub(st.history.len() as u64);
            if abs < oldest {
                return None;
            }
            st.history
                .get((abs - oldest) as usize)
                .map(|h| h.cells.as_slice())
        }
    }

    /// DECCKM application cursor keys mode (`CSI ? 1 h`).
    pub fn app_cursor(&self) -> bool {
        self.state.mode.contains(TermMode::APPLICATION_CURSOR)
    }

    /// DEC 1004: the application wants `CSI I` / `CSI O` on focus change.
    pub fn focus_reporting(&self) -> bool {
        self.state.mode.contains(TermMode::FOCUS_REPORT)
    }

    /// Kitty keyboard protocol flags in effect for the active screen
    /// (0 = legacy encoding).
    pub fn kitty_keyboard_flags(&self) -> u8 {
        self.state.kitty_flags()
    }

    pub fn title(&self) -> &str {
        &self.state.title
    }

    /// Take + reset any pending bell strikes. The renderer can use the count
    /// to drive a brief visual flash.
    pub fn take_bells(&mut self) -> u32 {
        std::mem::take(&mut self.state.bell_pending)
    }

    /// Drain any Kitty graphics protocol transmissions that finalised
    /// in the last `feed()` call. Caller (ply-gui) dispatches base64 +
    /// PNG decode to a rayon thread and stores the result for the
    /// renderer.
    pub fn drain_kitty_images(&mut self) -> Vec<KittyImage> {
        std::mem::take(&mut self.state.pending_kitty_images)
    }

    /// Whether this term collects Kitty images (on by default). The
    /// daemon's terms never show one and drain them unread, so they turn
    /// it off and skip every graphics sequence as it arrives instead of
    /// holding a copy of each image until its last chunk. Nothing else a
    /// term keeps depends on them.
    pub fn keep_images(&mut self, keep: bool) {
        self.state.keep_images = keep;
        self.state.apc.skip_apc = !keep;
        if !keep {
            self.state.kitty_pending = Default::default();
            self.state.kitty_dropped = Vec::new();
        }
    }

    /// The slow sweep (a long-running owner calls it about hourly, with
    /// the time, so a test can bring its own): let go of what is kept for
    /// convenience and no longer used. Kitty transfers left unfinished
    /// past `KITTY_PENDING_TTL`, link targets no cell points at any more,
    /// and the room a past burst left in buffers now empty. Never the
    /// screen or the scrollback. A term nothing was printed to since the
    /// last sweep costs a comparison.
    pub fn sweep(&mut self, now: std::time::Instant) {
        let st = &mut self.state;
        st.drop_stale_kitty(now);
        if st.revision == st.swept_rev {
            return;
        }
        st.swept_rev = st.revision;
        if !st.links.is_empty() {
            st.gc_links();
        }
        if st.pending_response.is_empty() {
            st.pending_response = Vec::new();
        }
        if st.pending_kitty_images.is_empty() {
            st.pending_kitty_images = Vec::new();
        }
        if st.apc.buf.is_empty() {
            st.apc.buf = Vec::new();
        }
    }

    /// Link targets held, and their bytes: what the table's bounds are
    /// about, for tests.
    pub fn link_table(&self) -> (usize, usize) {
        (self.state.links.len(), self.state.links.bytes())
    }

    /// How many rows of history are available to scroll into.
    pub fn scrollback_len(&self) -> u16 {
        // Saturate to u16::MAX; in practice SCROLLBACK_ROWS fits.
        self.state.history.len().min(u16::MAX as usize) as u16
    }

    pub fn scrollback_offset(&self) -> u16 {
        self.state.scrollback_offset
    }

    /// Move the scrollback viewport up (toward history) by `n` rows. Returns
    /// the new offset.
    pub fn scroll_history_up(&mut self, n: u16) -> u16 {
        let max = self.scrollback_len();
        let prev = self.state.scrollback_offset;
        self.state.scrollback_offset = (self.state.scrollback_offset.saturating_add(n)).min(max);
        if self.state.scrollback_offset != prev {
            self.state.revision = self.state.revision.wrapping_add(1);
        }
        self.state.scrollback_offset
    }

    /// Move the scrollback viewport down (toward live), saturating at zero.
    pub fn scroll_history_down(&mut self, n: u16) -> u16 {
        let prev = self.state.scrollback_offset;
        self.state.scrollback_offset = self.state.scrollback_offset.saturating_sub(n);
        if self.state.scrollback_offset != prev {
            self.state.revision = self.state.revision.wrapping_add(1);
        }
        self.state.scrollback_offset
    }

    /// Snap back to live output. Called when the user types or the layout changes.
    pub fn snap_to_bottom(&mut self) {
        if self.state.scrollback_offset != 0 {
            self.state.scrollback_offset = 0;
            self.state.revision = self.state.revision.wrapping_add(1);
        }
    }
}

impl State {
    /// Cells of an absolute row and whether it soft-wraps onto the next,
    /// from history or the screen.
    fn abs_row(&self, abs: u64) -> Option<(&[Cell], bool)> {
        if abs >= self.abs_base {
            let r = u16::try_from(abs - self.abs_base).ok()?;
            (r < self.rows).then(|| (self.grid.row_cells(r), self.grid.wrapped(r)))
        } else {
            let oldest = self.abs_base.saturating_sub(self.history.len() as u64);
            let h = self.history.get(abs.checked_sub(oldest)? as usize)?;
            Some((h.cells.as_slice(), h.wrapped))
        }
    }

    /// The command line read off the screen, for a `C` without
    /// `cmdline_url`: a ply.zsh older than 3.7.0, which is every shell
    /// that was already running when the daemon hot-swapped to one that
    /// keeps history. Without this those shells — often the long-lived
    /// ones — would never record a command until they were restarted.
    ///
    /// The command is the line that ends just before `C` (zsh: zle's
    /// newline, then preexec's `C` at column 0), read from the `B`
    /// column. Not from the `B` row: a transient prompt (powerlevel10k's)
    /// redraws the accepted line onto the prompt's *first* row, so the
    /// line may start above `B`, though never above `A`. A line starting
    /// below `B` is a multi-line command's last line, which alone would
    /// name the wrong command: nothing is better. A prompt without its
    /// own `B` (see `input_at`) is taken to be shaped like the last one
    /// that had one.
    fn command_from_screen(&self) -> Option<String> {
        let (below, b_col) = self.input_at?;
        let a_abs = self.marks.iter().rev().find(|(_, k)| *k == b'A')?.0;
        let b_abs = a_abs + below;
        let c_abs = self.abs_base + self.cursor.row as u64;
        let last = if self.cursor.col == 0 {
            c_abs.checked_sub(1)?
        } else {
            c_abs
        };
        let mut first = last;
        while first > a_abs && self.abs_row(first - 1)?.1 {
            first -= 1;
        }
        if first > b_abs || first < a_abs {
            return None;
        }
        let mut line = String::new();
        for abs in first..=last {
            let (cells, _) = self.abs_row(abs)?;
            let skip = if abs == first { b_col as usize } else { 0 };
            for c in cells.iter().skip(skip) {
                if c.is_wide_continuation() {
                    continue;
                }
                line.push_str(if c.ch.is_empty() { " " } else { &c.ch });
            }
        }
        let mut line = line.trim_end();
        // A right prompt zsh left on the line (no TRANSIENT_RPROMPT):
        // right-aligned at the edge after a gap. Only on a one-row line —
        // zsh drops the right prompt once input reaches it.
        let at_edge = line.chars().count() + b_col as usize + 3 >= self.cols as usize;
        if first == last
            && at_edge
            && let Some(gap) = line.rfind("   ")
        {
            line = line[..gap].trim_end();
        }
        (!line.trim().is_empty()).then(|| line.to_string())
    }

    /// Handle one Kitty graphics protocol APC. `keys` is the comma-
    /// separated `key=value` header; `chunk` is the raw payload bytes
    /// (base64-encoded in real-world emitters). Accumulates payloads
    /// across `m=1` chunks keyed by `i=`; on `m=0` (or a single-shot
    /// APC with no `m` set) finalises into `pending_kitty_images`.
    fn handle_kitty_apc(&mut self, keys: &str, chunk: Vec<u8>) {
        let mut id: u32 = 0;
        let mut more: u8 = 0;
        let mut format = KittyFormat::Png;
        let mut action: u8 = b'T';
        let mut raw_w: u32 = 0;
        let mut raw_h: u32 = 0;
        let mut cells_w: u16 = 0;
        let mut cells_h: u16 = 0;
        let mut z_index: i32 = 0;
        let mut delete_spec: u8 = 0;
        let mut offset_x: u32 = 0;
        let mut offset_y: u32 = 0;
        let mut placement_id: u32 = 0;
        let mut image_number: u32 = 0;
        let mut quiet: u8 = 0;
        for pair in keys.split(',') {
            let mut it = pair.splitn(2, '=');
            let k = it.next().unwrap_or("");
            let v = it.next().unwrap_or("");
            match k {
                "i" => id = v.parse().unwrap_or(0),
                "I" => image_number = v.parse().unwrap_or(0),
                "m" => more = v.parse().unwrap_or(0),
                "f" => {
                    format = match v {
                        "24" => KittyFormat::Rgb,
                        "32" => KittyFormat::Rgba,
                        _ => KittyFormat::Png,
                    };
                }
                "a" => action = v.as_bytes().first().copied().unwrap_or(b'T'),
                "s" => raw_w = v.parse().unwrap_or(0),
                "v" => raw_h = v.parse().unwrap_or(0),
                "c" => cells_w = v.parse().unwrap_or(0),
                "r" => cells_h = v.parse().unwrap_or(0),
                "z" => z_index = v.parse().unwrap_or(0),
                "d" => delete_spec = v.as_bytes().first().copied().unwrap_or(0),
                "X" => offset_x = v.parse().unwrap_or(0),
                "Y" => offset_y = v.parse().unwrap_or(0),
                "p" => placement_id = v.parse().unwrap_or(0),
                "q" => quiet = v.parse().unwrap_or(0),
                _ => {}
            }
        }
        // `a=q` is a "do you support this image?" probe — no payload, no
        // display, just an OK response back through the PTY so the
        // sender knows the terminal can accept the transmission.
        if action == b'q' {
            self.send_kitty_ok(id, image_number);
            return;
        }
        // `a=d` is one-shot — it carries no payload to reassemble, so
        // emit it immediately rather than going through the chunking
        // path (deletes never set m=1 in practice but be defensive).
        if action == b'd' {
            self.pending_kitty_images.push(KittyImage {
                id,
                payload: Vec::new(),
                format,
                action,
                raw_width: raw_w,
                raw_height: raw_h,
                place_row: self.cursor.row,
                place_col: self.cursor.col,
                cells_w,
                cells_h,
                z_index,
                delete_spec,
                offset_x,
                offset_y,
                placement_id,
                image_number,
            });
            return;
        }
        // `a=p` is one-shot too — no payload; the renderer reads the
        // already-decoded image from its transmit-store and places it
        // at the new coordinates.
        if action == b'p' {
            self.pending_kitty_images.push(KittyImage {
                id,
                payload: Vec::new(),
                format,
                action,
                raw_width: raw_w,
                raw_height: raw_h,
                place_row: self.cursor.row,
                place_col: self.cursor.col,
                cells_w,
                cells_h,
                z_index,
                delete_spec,
                offset_x,
                offset_y,
                placement_id,
                image_number,
            });
            return;
        }
        let now = std::time::Instant::now();
        self.drop_stale_kitty(now);
        // A transfer already dropped for size: skip its chunks, and
        // forget it at its last one.
        if let Some(i) = self.kitty_dropped.iter().position(|d| *d == id) {
            if more == 0 {
                self.kitty_dropped.swap_remove(i);
            }
            return;
        }
        let held: usize = self.kitty_pending.values().map(|p| p.payload.len()).sum();
        let mine = self.kitty_pending.get(&id).map_or(0, |p| p.payload.len());
        if mine + chunk.len() > KITTY_TRANSFER_MAX || held + chunk.len() > KITTY_PENDING_MAX {
            self.kitty_pending.remove(&id);
            if more != 0 {
                if self.kitty_dropped.len() >= KITTY_DROPPED_MAX {
                    self.kitty_dropped.remove(0);
                }
                self.kitty_dropped.push(id);
            }
            return;
        }
        let entry = self
            .kitty_pending
            .entry(id)
            .or_insert_with(|| PendingTransmission::new(now));
        entry.touched = now;
        entry.payload.extend_from_slice(&chunk);
        // Header fields can repeat across chunks; the *first* chunk is
        // authoritative (the spec recommends only setting them there).
        // Sample anyway in case the sender deviates — last-wins gives
        // saner behaviour than ignoring later headers entirely.
        entry.format = format;
        entry.action = action;
        if raw_w != 0 {
            entry.raw_width = raw_w;
        }
        if raw_h != 0 {
            entry.raw_height = raw_h;
        }
        if cells_w != 0 {
            entry.cells_w = cells_w;
        }
        if cells_h != 0 {
            entry.cells_h = cells_h;
        }
        if z_index != 0 {
            entry.z_index = z_index;
        }
        if delete_spec != 0 {
            entry.delete_spec = delete_spec;
        }
        if offset_x != 0 {
            entry.offset_x = offset_x;
        }
        if offset_y != 0 {
            entry.offset_y = offset_y;
        }
        if placement_id != 0 {
            entry.placement_id = placement_id;
        }
        if image_number != 0 {
            entry.image_number = image_number;
        }
        if more == 0
            && let Some(done) = self.kitty_pending.remove(&id)
        {
            self.pending_kitty_images.push(KittyImage {
                id,
                payload: done.payload,
                format: done.format,
                action: done.action,
                raw_width: done.raw_width,
                raw_height: done.raw_height,
                place_row: self.cursor.row,
                place_col: self.cursor.col,
                cells_w: done.cells_w,
                cells_h: done.cells_h,
                z_index: done.z_index,
                delete_spec: done.delete_spec,
                offset_x: done.offset_x,
                offset_y: done.offset_y,
                placement_id: done.placement_id,
                image_number: done.image_number,
            });
            // Quiet level 0 = "respond on success", 1 = "no OK,
            // errors only", 2 = "silence". We honour 2 by skipping
            // here; everything else gets an OK on the PTY.
            if quiet < 2 {
                self.send_kitty_ok(id, image_number);
            }
        }
    }

    /// Append a Kitty graphics protocol OK response to `pending_response`.
    /// Used for `a=q` queries and successful transmissions when the
    /// sender hasn't asked for silence (`q=2`).
    fn send_kitty_ok(&mut self, id: u32, image_number: u32) {
        let resp = if image_number != 0 {
            format!("\x1b_GI={image_number};OK\x1b\\")
        } else if id != 0 {
            format!("\x1b_Gi={id};OK\x1b\\")
        } else {
            // No id at all — emit a bare OK so the sender at least
            // gets a positive response. Real emitters always set i= or
            // I=; this is just defensive.
            "\x1b_G;OK\x1b\\".to_string()
        };
        self.pending_response.extend_from_slice(resp.as_bytes());
    }

    /// The link table's index for `uri`, held from now on; `None` when it
    /// can't be (too long, or the table is full even after a collection).
    fn link_id(&mut self, uri: &str) -> Option<u32> {
        if let Some(id) = self.links.find(uri) {
            return Some(id);
        }
        if uri.len() > crate::links::LINK_URI_MAX {
            return None;
        }
        if self.links.wants_gc(uri) {
            self.gc_links();
        }
        self.links.push(uri)
    }

    /// Drop every link target no cell or cursor points at any more, and
    /// renumber the rest in every place that holds an index, in one step:
    /// the screen, the saved primary screen, the scrollback and the three
    /// cursors. Anything else holding an index would be left pointing at
    /// another target, so there is nothing else.
    fn gc_links(&mut self) {
        let mut used = vec![false; self.links.len()];
        let mut mark = |l: &mut Option<u32>| {
            if let Some(u) = l.and_then(|i| used.get_mut(i as usize)) {
                *u = true;
            }
        };
        self.for_each_link(&mut mark);
        let map = self.links.compact(&used);
        // An index the table never had (none should exist) is dropped too,
        // never kept to land on whatever takes its number.
        self.for_each_link(&mut |l| {
            if let Some(i) = *l {
                *l = map.get(i as usize).copied().flatten();
            }
        });
    }

    /// Every place a hyperlink index is held.
    fn for_each_link(&mut self, f: &mut impl FnMut(&mut Option<u32>)) {
        self.grid.links_mut().for_each(&mut *f);
        if let Some(g) = self.saved_primary.as_mut() {
            g.links_mut().for_each(&mut *f);
        }
        for row in self.history.iter_mut() {
            row.cells.iter_mut().for_each(|c| f(&mut c.link));
        }
        f(&mut self.cursor.link);
        f(&mut self.saved_cursor.link);
        if let Some(c) = self.saved_primary_cursor.as_mut() {
            f(&mut c.link);
        }
    }

    /// Drop Kitty transfers nothing has been added to for
    /// `KITTY_PENDING_TTL`: a program that died mid-image never sends the
    /// last chunk.
    fn drop_stale_kitty(&mut self, now: std::time::Instant) {
        self.kitty_pending
            .retain(|_, p| now.saturating_duration_since(p.touched) < KITTY_PENDING_TTL);
        if self.kitty_pending.is_empty() {
            self.kitty_pending.shrink_to_fit();
        }
    }

    /// Clamp the cursor onto the screen, ending a pending wrap: what a
    /// sequence that moves the cursor or edits the line does.
    fn clamp_cursor(&mut self) {
        if self.cursor.row >= self.rows {
            self.cursor.row = self.rows.saturating_sub(1);
        }
        if self.cursor.col >= self.cols {
            self.cursor.col = self.cols.saturating_sub(1);
        }
    }

    /// Clamp the row only, keeping a pending wrap (`col == cols`): what
    /// SGR, a mode change, a report or DECRC does. xterm keeps its
    /// wrap flag across those, so text that reached the last column
    /// still wraps on the next character even with a colour change in
    /// between; clamping here drew that character over the last column.
    fn clamp_keep_wrap(&mut self) {
        if self.cursor.row >= self.rows {
            self.cursor.row = self.rows.saturating_sub(1);
        }
        if self.cursor.col > self.cols {
            self.cursor.col = self.cols.saturating_sub(1);
        }
    }

    /// Whether the last character printed filled the last column and the
    /// next one wraps first (xterm's "do_wrap"). Ply keeps that as
    /// `col == cols`.
    fn pending_wrap(&self) -> bool {
        self.cursor.col >= self.cols
    }

    /// The column the cursor is on as xterm counts it: the last one
    /// while a wrap is pending. Moves and edits start from here, so BS
    /// from a pending wrap lands on cols-2 and EL erases the last column.
    fn cursor_col(&self) -> u16 {
        self.cursor.col.min(self.cols.saturating_sub(1))
    }

    fn newline(&mut self) {
        // If cursor is at the bottom of the scroll region, scroll within
        // the region instead of the whole screen. Floating windows and
        // status bars depend on this; without it neovim/emacs blow up.
        if self.cursor.row == self.scroll_bottom {
            if self.scroll_top == 0 && self.scroll_bottom + 1 == self.rows {
                // Full-screen region — keep the existing scrollback path so
                // detach/reattach replays still have history.
                self.scroll_with_history(1);
            } else {
                self.grid
                    .scroll_up_region(self.scroll_top, self.scroll_bottom, 1);
            }
        } else if self.cursor.row + 1 < self.rows {
            self.cursor.row += 1;
        }
    }

    /// Scroll the active screen up by `n`, but first save discarded top rows
    /// into history (capped at `max_history`). Skips history while on the alt
    /// screen — apps like vim manage their own viewport.
    fn scroll_with_history(&mut self, n: u16) {
        let n = n.min(self.rows);
        if n == 0 {
            return;
        }
        if !self.mode.contains(TermMode::ALT_SCREEN) {
            let cols = self.cols as usize;
            for r in 0..n {
                let row_cells: Vec<Cell> = (0..cols)
                    .map(|c| self.grid.cell(r, c as u16).cloned().unwrap_or_default())
                    .collect();
                self.history.push_back(HistRow {
                    cells: row_cells,
                    wrapped: self.grid.wrapped(r),
                });
                if self.history.len() > self.max_history {
                    self.history.pop_front();
                }
            }
            self.abs_base += n as u64;
            // Marks that fell out of history are useless.
            let oldest = self.abs_base.saturating_sub(self.history.len() as u64);
            self.marks.retain(|(row, _)| *row >= oldest);
            // Keep the scrollback viewport stable: if the user is currently
            // looking at history, bump their offset by `n` so the same absolute
            // rows stay on screen as new content arrives at the bottom.
            if self.scrollback_offset > 0 {
                let max = self.history.len().min(u16::MAX as usize) as u16;
                self.scrollback_offset = self.scrollback_offset.saturating_add(n).min(max);
            }
        }
        self.grid.scroll_up(n);
    }

    fn carriage_return(&mut self) {
        self.cursor.col = 0;
    }

    fn backspace(&mut self) {
        // From a pending wrap the cursor is on the last column, so one
        // back is the column before it (xterm); not the last column.
        self.cursor.col = self.cursor_col().saturating_sub(1);
    }

    fn horizontal_tab(&mut self) {
        // Tab stops every 8 cols.
        let next = ((self.cursor.col / 8) + 1) * 8;
        self.cursor.col = next.min(self.cols.saturating_sub(1));
    }

    /// Column of the cell holding the glyph immediately before the
    /// cursor, stepping over a wide character's continuation cell.
    fn prev_glyph_col(&self) -> Option<u16> {
        let col = self.cursor.col.min(self.cols);
        if col == 0 {
            return None;
        }
        let prev = col - 1;
        let is_cont = self
            .grid
            .cell(self.cursor.row, prev)
            .map(|c| c.is_wide_continuation())
            .unwrap_or(false);
        if is_cont {
            prev.checked_sub(1)
        } else {
            Some(prev)
        }
    }

    fn put_char(&mut self, c: char) {
        let mut width = UnicodeWidthChar::width(c).unwrap_or(0);
        if width == 0 {
            // Combining character / variation selector / ZWJ: attach to
            // the previous glyph's cell.
            let Some(prev_col) = self.prev_glyph_col() else {
                return;
            };
            let row = self.cursor.row;
            let cols = self.cols;
            // U+FE0F asks for the emoji presentation, which is two cells
            // wide even when the base char (❤, ☂, ⚠) is narrow. Promote
            // the cell in place, claiming the next column as continuation.
            let promote = c == '\u{FE0F}'
                && self.cursor.col < cols
                && self
                    .grid
                    .cell(row, prev_col)
                    .map(|p| !p.is_wide() && !p.ch.is_empty())
                    .unwrap_or(false);
            if let Some(prev) = self.grid.cell_mut(row, prev_col) {
                prev.ch.push(c);
                if promote {
                    prev.flags.insert(Flags::WIDE);
                }
            }
            if promote {
                let (fg, bg) = (self.cursor.fg, self.cursor.bg);
                let cont_col = prev_col + 1;
                if let Some(next) = self.grid.cell_mut(row, cont_col) {
                    next.ch.clear();
                    next.fg = fg;
                    next.bg = bg;
                    next.flags = Flags::WIDE_CONTINUATION;
                }
                self.cursor.col = self.cursor.col.max(cont_col + 1);
            }
            return;
        }

        // A wide char following a ZWJ joins the previous cell's cluster
        // (👨‍👩‍👧 is one glyph, not three), so no new cell is opened.
        if width == 2
            && let Some(prev_col) = self.prev_glyph_col()
            && let Some(prev) = self.grid.cell_mut(self.cursor.row, prev_col)
            && prev.ch.ends_with('\u{200D}')
        {
            prev.ch.push(c);
            return;
        }

        if self.cursor.col >= self.cols {
            if self.mode.contains(TermMode::AUTOWRAP) {
                // The row we're leaving continues on the next one.
                self.grid.set_wrapped(self.cursor.row, true);
                self.cursor.col = 0;
                self.newline();
            } else {
                self.cursor.col = self.cols.saturating_sub(1);
            }
        }
        // A wide char doesn't fit in the last column: wrap first (or, with
        // autowrap off, draw it one column early rather than half of it).
        if width == 2 && self.cursor.col + 1 >= self.cols {
            if self.cols < 2 {
                width = 1;
            } else if self.mode.contains(TermMode::AUTOWRAP) {
                self.grid.set_wrapped(self.cursor.row, true);
                self.cursor.col = 0;
                self.newline();
            } else {
                self.cursor.col = self.cols - 2;
            }
        }

        let (row, col) = (self.cursor.row, self.cursor.col);
        let fg = self.cursor.fg;
        let bg = self.cursor.bg;
        let ul = self.cursor.ul;
        let link = self.cursor.link;
        let mut flags = self.cursor.flags;
        if width == 2 {
            flags.insert(Flags::WIDE);
        }
        if let Some(cell) = self.grid.cell_mut(row, col) {
            cell.ch.clear();
            cell.ch.push(c);
            cell.fg = fg;
            cell.bg = bg;
            cell.ul = ul;
            cell.link = link;
            cell.flags = flags;
        }
        if width == 2 {
            if let Some(next) = self.grid.cell_mut(row, col + 1) {
                next.ch.clear();
                next.fg = fg;
                next.bg = bg;
                next.ul = ul;
                next.flags = Flags::WIDE_CONTINUATION;
            }
            self.cursor.col = col.saturating_add(2);
        } else {
            self.cursor.col = col.saturating_add(1);
        }
    }

    fn apply_sgr(&mut self, params: &Params) {
        let mut iter = params.into_iter().peekable();
        if iter.peek().is_none() {
            // Empty SGR = reset.
            self.cursor.fg = Color::Default;
            self.cursor.bg = Color::Default;
            self.cursor.flags = Flags::empty();
            return;
        }
        while let Some(p) = iter.next() {
            let group = p;
            let n = group.first().copied().unwrap_or(0);
            // Colon-separated subparameters (ITU T.416): `38:2:R:G:B`, `48:5:n`,
            // `4:0` (underline off), etc. Modern neovim, emacs, kitty, wezterm
            // all default to this form. The legacy semicolon form is handled
            // below by consuming additional param groups.
            if group.len() > 1 {
                match n {
                    38 => {
                        if let Some(c) = parse_extended_color_subparams(group) {
                            self.cursor.fg = c;
                        }
                        continue;
                    }
                    48 => {
                        if let Some(c) = parse_extended_color_subparams(group) {
                            self.cursor.bg = c;
                        }
                        continue;
                    }
                    4 => {
                        // `4:0` off, `4:1` single, `4:2` double, `4:3`
                        // curly, `4:4` dotted, `4:5` dashed. nvim uses
                        // curly for LSP diagnostics.
                        self.set_underline(group.get(1).copied().unwrap_or(1));
                        continue;
                    }
                    58 => {
                        if let Some(c) = parse_extended_color_subparams(group) {
                            self.cursor.ul = c;
                        }
                        continue;
                    }
                    _ => {}
                }
            }
            match n {
                0 => {
                    self.cursor.fg = Color::Default;
                    self.cursor.bg = Color::Default;
                    self.cursor.ul = Color::Default;
                    self.cursor.flags = Flags::empty();
                }
                1 => self.cursor.flags.insert(Flags::BOLD),
                2 => self.cursor.flags.insert(Flags::FAINT),
                3 => self.cursor.flags.insert(Flags::ITALIC),
                4 => self.set_underline(1),
                5 | 6 => self.cursor.flags.insert(Flags::BLINK),
                7 => self.cursor.flags.insert(Flags::INVERSE),
                8 => self.cursor.flags.insert(Flags::HIDDEN),
                9 => self.cursor.flags.insert(Flags::STRIKETHROUGH),
                // ECMA-48: doubly underlined.
                21 => self.set_underline(2),
                22 => self.cursor.flags.remove(Flags::BOLD | Flags::FAINT),
                23 => self.cursor.flags.remove(Flags::ITALIC),
                24 => self.set_underline(0),
                25 => self.cursor.flags.remove(Flags::BLINK),
                27 => self.cursor.flags.remove(Flags::INVERSE),
                28 => self.cursor.flags.remove(Flags::HIDDEN),
                29 => self.cursor.flags.remove(Flags::STRIKETHROUGH),
                30..=37 => self.cursor.fg = Color::Named(named_from_offset(n - 30)),
                38 => {
                    if let Some(c) = take_extended_color(&mut iter) {
                        self.cursor.fg = c;
                    }
                }
                39 => self.cursor.fg = Color::Default,
                40..=47 => self.cursor.bg = Color::Named(named_from_offset(n - 40)),
                48 => {
                    if let Some(c) = take_extended_color(&mut iter) {
                        self.cursor.bg = c;
                    }
                }
                49 => self.cursor.bg = Color::Default,
                58 => {
                    if let Some(c) = take_extended_color(&mut iter) {
                        self.cursor.ul = c;
                    }
                }
                59 => self.cursor.ul = Color::Default,
                90..=97 => self.cursor.fg = Color::Named(named_from_offset(n - 90 + 8)),
                100..=107 => self.cursor.bg = Color::Named(named_from_offset(n - 100 + 8)),
                _ => {}
            }
        }
    }

    /// SGR 4:n — set the underline style (0 = off).
    fn set_underline(&mut self, style: u16) {
        let f = &mut self.cursor.flags;
        f.remove(Flags::UNDERLINE | Flags::UNDERLINE_STYLES);
        let bit = match style {
            0 => return,
            2 => Flags::UNDERLINE_DOUBLE,
            3 => Flags::UNDERLINE_CURLY,
            4 => Flags::UNDERLINE_DOTTED,
            5 => Flags::UNDERLINE_DASHED,
            _ => Flags::empty(),
        };
        f.insert(Flags::UNDERLINE | bit);
    }

    fn set_mode(&mut self, params: &Params, intermediate_q: bool, enable: bool) {
        for p in params.into_iter() {
            let n = p.first().copied().unwrap_or(0);
            if intermediate_q {
                self.set_dec_mode(n, enable);
            } else {
                // Standard ANSI modes; very few matter for us right now.
            }
        }
    }

    fn set_dec_mode(&mut self, n: u16, enable: bool) {
        match n {
            1 => self.set_flag(TermMode::APPLICATION_CURSOR, enable),
            7 => self.set_flag(TermMode::AUTOWRAP, enable),
            9 => self.set_mouse_level(TermMode::MOUSE_X10, enable),
            25 => self.set_flag(TermMode::CURSOR_HIDDEN, !enable),
            1000 => self.set_mouse_level(TermMode::MOUSE_CLICK, enable),
            1002 => self.set_mouse_level(TermMode::MOUSE_BUTTON, enable),
            1003 => self.set_mouse_level(TermMode::MOUSE_MOTION, enable),
            1004 => self.set_flag(TermMode::FOCUS_REPORT, enable),
            1006 => self.set_flag(TermMode::MOUSE_SGR, enable),
            1049 | 47 | 1047 => self.set_alt_screen(enable),
            2004 => self.set_flag(TermMode::BRACKETED_PASTE, enable),
            // ESU is consumed by the buffering path; reaching here on
            // disable means we weren't holding anything.
            2026 if enable && self.sync.is_none() => {
                self.sync = Some(SyncBuffer {
                    started: std::time::Instant::now(),
                    buf: Vec::new(),
                });
            }
            _ => {}
        }
    }

    fn set_flag(&mut self, flag: TermMode, enable: bool) {
        if enable {
            self.mode.insert(flag);
        } else {
            self.mode.remove(flag);
        }
    }

    fn set_mouse_level(&mut self, level: TermMode, enable: bool) {
        // Mutually exclusive "what to report" bits. SGR encoding stays as-is.
        let levels = TermMode::MOUSE_X10
            | TermMode::MOUSE_CLICK
            | TermMode::MOUSE_BUTTON
            | TermMode::MOUSE_MOTION;
        if enable {
            self.mode.remove(levels);
            self.mode.insert(level);
        } else {
            self.mode.remove(level);
        }
    }

    fn set_alt_screen(&mut self, enable: bool) {
        if enable == self.mode.contains(TermMode::ALT_SCREEN) {
            return;
        }
        // Reset any history scroll when leaving / entering alt screen — the
        // visual context just switched and stale offsets would point into the
        // wrong buffer.
        self.scrollback_offset = 0;
        if enable {
            // DEC 1049 = DECSC + alt screen + clear (xterm spec). Save the
            // cursor so we can restore it on exit, otherwise nvim/emacs
            // leaves the cursor wherever it ended up on the alt screen
            // (usually the bottom row) and the shell prompt redraws there
            // with a huge empty canvas above.
            self.saved_primary_cursor = Some(self.cursor);
            let blank = Grid::new(self.rows, self.cols);
            let primary = std::mem::replace(&mut self.grid, blank);
            self.saved_primary = Some(primary);
            self.mode.insert(TermMode::ALT_SCREEN);
        } else if let Some(primary) = self.saved_primary.take() {
            self.grid = primary;
            self.mode.remove(TermMode::ALT_SCREEN);
            if let Some(c) = self.saved_primary_cursor.take() {
                self.cursor = c;
            }
        }
    }

    fn cursor_up(&mut self, n: u16) {
        let n = n.max(1);
        self.cursor.row = self.cursor.row.saturating_sub(n);
    }

    fn cursor_down(&mut self, n: u16) {
        let n = n.max(1);
        self.cursor.row = (self.cursor.row + n).min(self.rows.saturating_sub(1));
    }

    fn cursor_forward(&mut self, n: u16) {
        let n = n.max(1);
        self.cursor.col = self
            .cursor_col()
            .saturating_add(n)
            .min(self.cols.saturating_sub(1));
    }

    fn cursor_back(&mut self, n: u16) {
        let n = n.max(1);
        // Counted from the last column when a wrap is pending (xterm with
        // reverse-wrap off): CUB 1 there is cols-2, not cols-1.
        self.cursor.col = self.cursor_col().saturating_sub(n);
    }

    fn cursor_position(&mut self, row: u16, col: u16) {
        // Both args are 1-based in CSI H.
        self.cursor.row = row.saturating_sub(1).min(self.rows.saturating_sub(1));
        self.cursor.col = col.saturating_sub(1).min(self.cols.saturating_sub(1));
    }

    fn erase_in_line(&mut self, n: u16) {
        let row = self.cursor.row;
        // At a pending wrap the cursor is on the last column, and EL 0
        // erases it (xterm's ClearRight); `col == cols` erased nothing.
        let col = self.cursor_col();
        let cols = self.cols;
        match n {
            0 => self.grid.clear_range(row, col, cols), // cursor → end
            1 => self.grid.clear_range(row, 0, col + 1), // start → cursor (inclusive)
            2 => self.grid.clear_row(row),
            _ => {}
        }
    }

    fn erase_in_display(&mut self, n: u16) {
        let row = self.cursor.row;
        let col = self.cursor_col();
        let rows = self.rows;
        let cols = self.cols;
        match n {
            0 => {
                self.grid.clear_range(row, col, cols);
                for r in row + 1..rows {
                    self.grid.clear_row(r);
                }
            }
            1 => {
                for r in 0..row {
                    self.grid.clear_row(r);
                }
                self.grid.clear_range(row, 0, col + 1);
            }
            2 | 3 => self.grid.clear(),
            _ => {}
        }
    }

    fn insert_chars(&mut self, n: u16) {
        let row = self.cursor.row;
        let col = self.cursor_col();
        let cols = self.cols;
        if col >= cols {
            return;
        }
        let n = n.max(1).min(cols - col);
        // Shift cells from `col..cols-n` to `col+n..cols`, blank `col..col+n`.
        for c in (col + n..cols).rev() {
            let src = self.grid.cell(row, c - n).cloned().unwrap_or_default();
            if let Some(dst) = self.grid.cell_mut(row, c) {
                *dst = src;
            }
        }
        self.grid.clear_range(row, col, col + n);
    }

    fn delete_chars(&mut self, n: u16) {
        let row = self.cursor.row;
        let col = self.cursor_col();
        let cols = self.cols;
        if col >= cols {
            return;
        }
        let n = n.max(1).min(cols - col);
        for c in col..cols - n {
            let src = self.grid.cell(row, c + n).cloned().unwrap_or_default();
            if let Some(dst) = self.grid.cell_mut(row, c) {
                *dst = src;
            }
        }
        self.grid.clear_range(row, cols - n, cols);
    }

    fn save_cursor(&mut self) {
        self.saved_cursor = self.cursor;
    }

    /// Kitty keyboard protocol flag bits we implement. Anything else an
    /// app asks for is masked off, and the query reply reflects that so
    /// the app knows exactly what it got.
    const KITTY_KBD_SUPPORTED: u8 = 0b1;
    /// Spec-suggested cap; the oldest entry is dropped beyond it.
    const KITTY_KBD_MAX_DEPTH: usize = 32;

    fn kitty_stack(&self) -> &Vec<u8> {
        if self.mode.contains(TermMode::ALT_SCREEN) {
            &self.kitty_kbd_alt
        } else {
            &self.kitty_kbd_main
        }
    }

    fn kitty_stack_mut(&mut self) -> &mut Vec<u8> {
        if self.mode.contains(TermMode::ALT_SCREEN) {
            &mut self.kitty_kbd_alt
        } else {
            &mut self.kitty_kbd_main
        }
    }

    fn kitty_flags(&self) -> u8 {
        self.kitty_stack().last().copied().unwrap_or(0)
    }

    /// CSI sequences with a private-marker intermediate (`>`, `<`, `=`,
    /// or `?` for the keyboard-protocol query). These used to fall
    /// through to the plain-final-byte arms, so `CSI > 1 u` ran DECRC
    /// and `CSI > 4 ; 2 m` was applied as SGR — every nvim / fish
    /// startup jumped the cursor or underlined the screen.
    fn csi_private(&mut self, lead: u8, params: &Params, action: char) {
        let arg =
            |idx: usize| -> Option<u16> { params.iter().nth(idx).and_then(|s| s.first().copied()) };
        match (lead, action) {
            // Kitty keyboard protocol.
            (b'>', 'u') => {
                let flags = (arg(0).unwrap_or(0) as u8) & Self::KITTY_KBD_SUPPORTED;
                let stack = self.kitty_stack_mut();
                if stack.len() >= Self::KITTY_KBD_MAX_DEPTH {
                    stack.remove(0);
                }
                stack.push(flags);
            }
            (b'<', 'u') => {
                let n = arg(0).filter(|v| *v > 0).unwrap_or(1) as usize;
                let stack = self.kitty_stack_mut();
                let keep = stack.len().saturating_sub(n);
                stack.truncate(keep);
            }
            (b'=', 'u') => {
                let flags = (arg(0).unwrap_or(0) as u8) & Self::KITTY_KBD_SUPPORTED;
                let mode = arg(1).unwrap_or(1);
                let stack = self.kitty_stack_mut();
                if stack.is_empty() {
                    stack.push(0);
                }
                let top = stack.last_mut().expect("non-empty");
                match mode {
                    2 => *top |= flags,
                    3 => *top &= !flags,
                    _ => *top = flags,
                }
            }
            (b'?', 'u') => {
                let flags = self.kitty_flags();
                self.pending_response
                    .extend_from_slice(format!("\x1b[?{flags}u").as_bytes());
            }
            // XTMODKEYS (`CSI > 4 ; n m` modifyOtherKeys and friends) and
            // its reset form `CSI > n m`. We don't implement the xterm
            // `CSI 27 ; m ; cp ~` encoding — apps that want modifier
            // disambiguation get it via the Kitty protocol above — so
            // just don't treat these as SGR.
            (b'>', 'm') => {}
            // XTSMPOINTER / other `CSI > … s` / `CSI = … s`.
            (_, 's') => {}
            _ => {
                tracing::debug!(
                    lead = %(lead as char),
                    action = %action,
                    "unhandled private CSI"
                );
            }
        }
    }

    /// DECRQM — `CSI ? Ps $ p` (DEC private) or `CSI Ps $ p` (ANSI).
    /// Reply `CSI ? Ps ; Pm $ y` with Pm: 0 unrecognised, 1 set, 2 reset.
    fn report_mode(&mut self, params: &Params, private: bool) {
        let ps = params
            .iter()
            .next()
            .and_then(|s| s.first().copied())
            .unwrap_or(0);
        let pm: u8 = if private {
            match self.dec_mode_value(ps) {
                Some(true) => 1,
                Some(false) => 2,
                None => 0,
            }
        } else {
            0
        };
        let q = if private { "?" } else { "" };
        self.pending_response
            .extend_from_slice(format!("\x1b[{q}{ps};{pm}$y").as_bytes());
    }

    /// Whether DEC private mode `n` is set, as `CSI ? n h` / `l` would
    /// have left it; `None` for a mode `set_dec_mode` doesn't implement.
    /// What DECRQM reports and what XTSAVE saves.
    fn dec_mode_value(&self, n: u16) -> Option<bool> {
        dec_mode_in(self.mode, n)
    }

    /// XTSAVE — `CSI ? Pm s`: remember the value of each listed DEC
    /// private mode. Homebrew's download progress brackets its frames
    /// with `CSI ? 7 s` … `CSI ? 7 r`; taken as DECSC and DECSTBM before,
    /// the restore set a scroll region from row 7 and homed the cursor,
    /// and everything printed after it overwrote the top of the screen.
    fn xtsave(&mut self, params: &Params) {
        for p in params.iter() {
            let n = p.first().copied().unwrap_or(0);
            if let Some(v) = self.dec_mode_value(n) {
                self.saved_dec_modes.insert(n, v);
            }
        }
    }

    /// XTRESTORE — `CSI ? Pm r`: put each listed mode back to its saved
    /// value, through `set_dec_mode` so every side effect (alt screen,
    /// mouse levels) is exactly what `CSI ? n h` / `l` does. A mode never
    /// saved is left as it is. The slot is kept, as xterm keeps it.
    fn xtrestore(&mut self, params: &Params) {
        for p in params.iter() {
            let n = p.first().copied().unwrap_or(0);
            if let Some(&v) = self.saved_dec_modes.get(&n) {
                self.set_dec_mode(n, v);
            }
        }
    }

    /// DECSTR — `CSI ! p`, soft reset, as xterm does it: modes back to
    /// their initial values (cursor shown, normal cursor keys and keypad,
    /// origin mode off, autowrap on), the scroll region back to the full
    /// screen, G0 to ASCII, SGR off and the DECSC slot back to home with
    /// default attributes. The cursor stays where it is, and the screen,
    /// mouse modes and alt screen are untouched (those are RIS's).
    /// `tput reset` sends it (terminfo `rs2`).
    fn soft_reset(&mut self) {
        self.mode.remove(
            TermMode::CURSOR_HIDDEN
                | TermMode::APPLICATION_CURSOR
                | TermMode::APPLICATION_KEYPAD
                | TermMode::ORIGIN,
        );
        self.mode.insert(TermMode::AUTOWRAP);
        self.scroll_top = 0;
        self.scroll_bottom = self.rows.saturating_sub(1);
        self.g0_charset = Charset::Ascii;
        // SGR 0's reset; an OSC 8 link is not SGR and stays.
        self.cursor.fg = Color::Default;
        self.cursor.bg = Color::Default;
        self.cursor.ul = Color::Default;
        self.cursor.flags = Flags::empty();
        self.saved_cursor = CursorState::default();
    }

    fn restore_cursor(&mut self) {
        // DECSC saves xterm's wrap flag with the position, and DECRC
        // brings it back.
        self.cursor = self.saved_cursor;
        self.clamp_keep_wrap();
    }
}

/// Whether DEC private mode `n` reads as set in `mode`; `None` for a
/// mode `set_dec_mode` doesn't implement.
fn dec_mode_in(mode: TermMode, n: u16) -> Option<bool> {
    let flag = match n {
        1 => TermMode::APPLICATION_CURSOR,
        7 => TermMode::AUTOWRAP,
        9 => TermMode::MOUSE_X10,
        25 => return Some(!mode.contains(TermMode::CURSOR_HIDDEN)),
        1000 => TermMode::MOUSE_CLICK,
        1002 => TermMode::MOUSE_BUTTON,
        1003 => TermMode::MOUSE_MOTION,
        1004 => TermMode::FOCUS_REPORT,
        1006 => TermMode::MOUSE_SGR,
        47 | 1047 | 1049 => TermMode::ALT_SCREEN,
        2004 => TermMode::BRACKETED_PASTE,
        // 2026 is supported, but a sequence is only ever parsed while no
        // update is held, so it always reads "reset".
        2026 => return Some(false),
        _ => return None,
    };
    Some(mode.contains(flag))
}

fn named_from_offset(o: u16) -> NamedColor {
    match o {
        0 => NamedColor::Black,
        1 => NamedColor::Red,
        2 => NamedColor::Green,
        3 => NamedColor::Yellow,
        4 => NamedColor::Blue,
        5 => NamedColor::Magenta,
        6 => NamedColor::Cyan,
        7 => NamedColor::White,
        8 => NamedColor::BrightBlack,
        9 => NamedColor::BrightRed,
        10 => NamedColor::BrightGreen,
        11 => NamedColor::BrightYellow,
        12 => NamedColor::BrightBlue,
        13 => NamedColor::BrightMagenta,
        14 => NamedColor::BrightCyan,
        _ => NamedColor::BrightWhite,
    }
}

/// DEC Special Graphics character set (VT100). emacs and older neovim use
/// this to draw box-drawing glyphs by switching G0 with `ESC ( 0`. The
/// printable-ASCII range `\u{60}..=\u{7e}` is the only part that's
/// translated; everything else passes through unchanged.
fn map_dec_special_graphics(c: char) -> char {
    match c {
        '`' => '◆',
        'a' => '▒',
        'b' => '\u{2409}', // HT visualisation
        'c' => '\u{240C}', // FF
        'd' => '\u{240D}', // CR
        'e' => '\u{240A}', // LF
        'f' => '°',
        'g' => '±',
        'h' => '\u{2424}', // NL
        'i' => '\u{240B}', // VT
        'j' => '┘',
        'k' => '┐',
        'l' => '┌',
        'm' => '└',
        'n' => '┼',
        'o' => '⎺',
        'p' => '⎻',
        'q' => '─',
        'r' => '⎼',
        's' => '⎽',
        't' => '├',
        'u' => '┤',
        'v' => '┴',
        'w' => '┬',
        'x' => '│',
        'y' => '≤',
        'z' => '≥',
        '{' => 'π',
        '|' => '≠',
        '}' => '£',
        '~' => '·',
        _ => c,
    }
}

/// Parse extended-color subparameters for `38:...` / `48:...` (ITU T.416
/// colon syntax). `group` is the whole param group including the leading
/// `38` or `48`; subparams 1.. describe the color.
///
/// Supports the common forms:
/// - `38:5:N`     → 256-color palette index N
/// - `38:2:R:G:B` → truecolor RGB
/// - `38:2::R:G:B` → truecolor RGB with the (rare) color-space ID slot empty
fn parse_extended_color_subparams(group: &[u16]) -> Option<Color> {
    let mode = *group.get(1)?;
    match mode {
        5 => {
            let idx = *group.get(2)?;
            Some(Color::Indexed(idx as u8))
        }
        2 => {
            // Two layouts in the wild:
            //   38:2:R:G:B           (4-arg, no color space)
            //   38:2:CS:R:G:B        (5-arg, with color space identifier)
            // Pick whichever fits.
            if group.len() >= 6 {
                let r = *group.get(3)? as u8;
                let g = *group.get(4)? as u8;
                let b = *group.get(5)? as u8;
                Some(Color::Rgb(r, g, b))
            } else if group.len() >= 5 {
                let r = *group.get(2)? as u8;
                let g = *group.get(3)? as u8;
                let b = *group.get(4)? as u8;
                Some(Color::Rgb(r, g, b))
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Consume an SGR 38;5;n or 38;2;r;g;b style trailing payload.
fn take_extended_color<I>(iter: &mut std::iter::Peekable<I>) -> Option<Color>
where
    I: Iterator,
    I::Item: AsRef<[u16]>,
{
    let mode = iter.next()?;
    let mode = *mode.as_ref().first()?;
    match mode {
        5 => {
            let idx = *iter.next()?.as_ref().first()?;
            Some(Color::Indexed(idx as u8))
        }
        2 => {
            let r = *iter.next()?.as_ref().first()? as u8;
            let g = *iter.next()?.as_ref().first()? as u8;
            let b = *iter.next()?.as_ref().first()? as u8;
            Some(Color::Rgb(r, g, b))
        }
        _ => None,
    }
}

impl State {
    /// Queue `n` for `take_notices` when the queue is on.
    fn push_notice(&mut self, n: Notice) {
        if let Some(q) = self.notices.as_mut() {
            if q.len() >= NOTICES_CAP {
                q.remove(0);
            }
            q.push(n);
        }
    }

    /// kitty's notification protocol, the part a terminal needs to show
    /// one: `i` (id), `d` (0 = more chunks follow), `p` (`title` or
    /// `body`; queries and other payload types are ignored) and `e` (1 =
    /// base64 payload). Chunks with the same id add up until `d=1`.
    fn osc99(&mut self, params: &[&[u8]]) {
        let meta = String::from_utf8_lossy(params[1]).into_owned();
        let mut id = String::new();
        let mut done = true;
        let mut part = "title".to_string();
        let mut b64 = false;
        for kv in meta.split(':') {
            match kv.split_once('=') {
                Some(("i", v)) => id = v.to_string(),
                Some(("d", v)) => done = v != "0",
                Some(("p", v)) => part = v.to_string(),
                Some(("e", v)) => b64 = v == "1",
                _ => {}
            }
        }
        let raw = params
            .iter()
            .skip(2)
            .map(|p| String::from_utf8_lossy(p).into_owned())
            .collect::<Vec<_>>()
            .join(";");
        let text = if b64 {
            base64_decode(raw.trim())
                .map(|b| String::from_utf8_lossy(&b).into_owned())
                .unwrap_or_default()
        } else {
            raw
        };
        if self.osc99.as_ref().is_some_and(|p| p.id != id) {
            self.osc99 = None;
        }
        let pending = self.osc99.get_or_insert_with(|| Osc99 {
            id,
            ..Default::default()
        });
        // A title or body sent in chunks can't grow without bound.
        let room = |s: &String| s.len() < NOTICE_TEXT_MAX * 4;
        match part.as_str() {
            "title" if room(&pending.title) => pending.title.push_str(&text),
            "body" if room(&pending.body) => pending.body.push_str(&text),
            _ => {}
        }
        if done && let Some(p) = self.osc99.take() {
            let (title, body) = (notice_text(&p.title), notice_text(&p.body));
            if !title.is_empty() || !body.is_empty() {
                self.push_notice(Notice::Message { title, body });
            }
        }
    }
}

impl Perform for State {
    fn print(&mut self, c: char) {
        let c = if self.g0_charset == Charset::DecSpecialGraphics {
            map_dec_special_graphics(c)
        } else {
            c
        };
        self.put_char(c);
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            0x07 => self.bell_pending = self.bell_pending.saturating_add(1),
            0x08 => self.backspace(),
            0x09 => self.horizontal_tab(),
            0x0a..=0x0c => {
                // A hard line feed: whatever follows is a new logical line.
                // It moves the cursor, so a pending wrap ends: the next
                // character goes on the last column of the new row, not
                // a row further down.
                self.grid.set_wrapped(self.cursor.row, false);
                self.cursor.col = self.cursor_col();
                self.newline();
            }
            0x0d => self.carriage_return(),
            _ => {}
        }
    }

    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], _ignore: bool, action: char) {
        // vte hands over the private marker (`<` `=` `>` `?`, only ever
        // first) and the true intermediates (0x20..=0x2f: ` ` `!` `"`
        // `$` `'` `*` …) in one slice. A marked or intermediate-carrying
        // sequence is a different control from its bare final byte, so
        // only the combinations named here may reach the bare handlers;
        // everything else is ignored. Falling through used to run
        // `CSI ? 7 r` (XTRESTORE) as DECSTBM, `CSI ? 4 m` (XTQMODKEYS)
        // as SGR, `CSI ? S` (XTSMGRAPHICS) as a scroll, `CSI $ r`
        // (DECCARA) as DECSTBM, `CSI # P` (XTPUSHCOLORS) as DCH and
        // `CSI SP u` / `CSI SP @` / `CSI SP A` as DECRC / ICH / CUU.
        let (marker, inter) = match intermediates.split_first() {
            Some((&m @ (b'<' | b'=' | b'>' | b'?'), rest)) => (Some(m), rest),
            _ => (None, intermediates),
        };
        match (marker, inter, action) {
            // The bare sequences, and the `?` forms the main match below
            // reads `intermediate_q` for: DECSET/DECRST, DECDSR, and
            // DECSED/DECSEL (selective erase; nothing here sets DECSCA,
            // so no cell is protected and they erase like ED/EL).
            (None, [], _) | (Some(b'?'), [], 'h' | 'l' | 'n' | 'J' | 'K') => {}
            // DECSCUSR: `CSI Ps SP q`.
            (None, b" ", 'q') => {
                let p = params
                    .iter()
                    .next()
                    .and_then(|s| s.first().copied())
                    .unwrap_or(0);
                self.cursor_style = if p == 0 {
                    self.default_cursor_style
                } else {
                    CursorStyle::from_decscusr(p)
                };
                return;
            }
            // XTVERSION: CSI > q. Ask the terminal to identify itself.
            // yazi (and recent kitten / chafa builds) sends this as a
            // *secondary* check after env-sniffing — if the response
            // doesn't say `ghostty`/`kitty`/etc, it concludes "no inline
            // graphics" no matter what the env vars say. The response
            // payload format is `DCS > | <name> <version> ST`, where DCS
            // = ESC P and ST = ESC \. We claim to be `ghostty` for the
            // same reason `TERM_PROGRAM` does — feature-parity with their
            // Kitty graphics implementation, no kitten-specific extras.
            (Some(b'>'), [], 'q') => {
                let resp = concat!("\x1bP>|ghostty ", env!("CARGO_PKG_VERSION"), "\x1b\\",);
                self.pending_response.extend_from_slice(resp.as_bytes());
                return;
            }
            // DECRQM: `CSI ? Ps $ p` (DEC private) or `CSI Ps $ p` (ANSI).
            (None | Some(b'?'), b"$", 'p') => {
                self.report_mode(params, marker.is_some());
                return;
            }
            (None, b"!", 'p') => {
                self.soft_reset();
                return;
            }
            (Some(b'?'), [], 's') => {
                self.xtsave(params);
                return;
            }
            (Some(b'?'), [], 'r') => {
                self.xtrestore(params);
                // A restored 1049 moves the cursor like `CSI ? 1049 l`.
                self.clamp_keep_wrap();
                return;
            }
            // DA2: terminal type 0 (VT100), firmware version 276 (matches
            // xterm), zero ROM cartridge.
            (Some(b'>'), [], 'c') => {
                self.pending_response.extend_from_slice(b"\x1b[>0;276;0c");
                return;
            }
            // DA3 (tertiary): DECRPTUI with xterm's all-zero unit id.
            // Answered with DA1 before, which a program waiting for a DCS
            // reply misreads.
            (Some(b'='), [], 'c') => {
                self.pending_response
                    .extend_from_slice(b"\x1bP!|00000000\x1b\\");
                return;
            }
            (Some(lead @ (b'>' | b'<' | b'=')), [], _) | (Some(lead @ b'?'), [], 'u') => {
                self.csi_private(lead, params, action);
                return;
            }
            _ => {
                tracing::debug!(
                    action = %action,
                    intermediates = ?intermediates,
                    "unhandled CSI"
                );
                return;
            }
        }
        // Helper to pull the Nth numeric arg, defaulting if missing.
        let arg = |idx: usize, default: u16| -> u16 {
            params
                .iter()
                .nth(idx)
                .and_then(|s| s.first().copied())
                .filter(|v| *v != 0)
                .unwrap_or(default)
        };
        let intermediate_q = marker == Some(b'?');

        match action {
            'A' => self.cursor_up(arg(0, 1)),
            'B' | 'e' => self.cursor_down(arg(0, 1)),
            'C' | 'a' => self.cursor_forward(arg(0, 1)),
            'D' => self.cursor_back(arg(0, 1)),
            'E' => {
                let n = arg(0, 1);
                self.cursor_down(n);
                self.cursor.col = 0;
            }
            'F' => {
                let n = arg(0, 1);
                self.cursor_up(n);
                self.cursor.col = 0;
            }
            'G' | '`' => {
                self.cursor.col = arg(0, 1).saturating_sub(1).min(self.cols.saturating_sub(1));
            }
            'H' | 'f' => self.cursor_position(arg(0, 1), arg(1, 1)),
            'J' => self.erase_in_display(arg(0, 0)),
            'K' => self.erase_in_line(arg(0, 0)),
            'L'
                // IL — insert lines, clamped to the scroll region.
                if self.cursor.row >= self.scroll_top && self.cursor.row <= self.scroll_bottom => {
                    self.grid.scroll_down_region(
                        self.cursor.row,
                        self.scroll_bottom,
                        arg(0, 1),
                    );
                }
            'M'
                // DL — delete lines, clamped to the scroll region.
                if self.cursor.row >= self.scroll_top && self.cursor.row <= self.scroll_bottom => {
                    self.grid.scroll_up_region(
                        self.cursor.row,
                        self.scroll_bottom,
                        arg(0, 1),
                    );
                }
            'P' => self.delete_chars(arg(0, 1)),
            'S' => self
                .grid
                .scroll_up_region(self.scroll_top, self.scroll_bottom, arg(0, 1)),
            'T' => self
                .grid
                .scroll_down_region(self.scroll_top, self.scroll_bottom, arg(0, 1)),
            'X' => {
                // ECH from a pending wrap erases the last column.
                let col = self.cursor_col();
                let n = arg(0, 1).min(self.cols.saturating_sub(col));
                let row = self.cursor.row;
                self.grid.clear_range(row, col, col + n);
            }
            '@' => self.insert_chars(arg(0, 1)),
            'd' => {
                self.cursor.row = arg(0, 1).saturating_sub(1).min(self.rows.saturating_sub(1));
            }
            'h' => self.set_mode(params, intermediate_q, true),
            'l' => self.set_mode(params, intermediate_q, false),
            'm' => self.apply_sgr(params),
            's' => self.save_cursor(),
            'u' => self.restore_cursor(),
            'r' => {
                // DECSTBM: set scrolling region. Args are 1-based inclusive
                // line numbers; `CSI r` (no args) resets to full screen.
                let top = arg(0, 1).saturating_sub(1);
                let bottom_arg = arg(1, self.rows);
                let bottom = bottom_arg.min(self.rows).saturating_sub(1);
                if top < bottom && bottom < self.rows {
                    self.scroll_top = top;
                    self.scroll_bottom = bottom;
                } else {
                    // Bogus region → reset to full screen, per xterm.
                    self.scroll_top = 0;
                    self.scroll_bottom = self.rows.saturating_sub(1);
                }
                // DECSTBM homes the cursor.
                self.cursor.row = 0;
                self.cursor.col = 0;
            }
            'c' => {
                // DA1 (`CSI c` / `CSI 0 c`): claim VT220 (62) with sixel
                // (4), selective erase (6), ANSI color (22). Programs like
                // bat, less, nvim hang waiting on it and use it to enable
                // colour.
                self.pending_response.extend_from_slice(b"\x1b[?62;4;6;22c");
            }
            'n' => {
                // Device Status Report.
                let kind = arg(0, 0);
                if intermediate_q {
                    // CSI ? 6 n — extended cursor position. Same payload as DSR 6.
                    if kind == 6 {
                        let r = self.cursor.row.saturating_add(1);
                        let c = self.cursor_col().saturating_add(1);
                        self.pending_response
                            .extend_from_slice(format!("\x1b[?{r};{c}R").as_bytes());
                    }
                } else {
                    match kind {
                        5 => self.pending_response.extend_from_slice(b"\x1b[0n"),
                        6 => {
                            // At a pending wrap xterm reports the last
                            // column, never one past it.
                            let r = self.cursor.row.saturating_add(1);
                            let c = self.cursor_col().saturating_add(1);
                            self.pending_response
                                .extend_from_slice(format!("\x1b[{r};{c}R").as_bytes());
                        }
                        _ => {}
                    }
                }
            }
            _ => {
                tracing::debug!(
                    action = %action,
                    intermediates = ?intermediates,
                    "unhandled CSI"
                );
            }
        }
        // A sequence that moves the cursor or edits at it ends a pending
        // wrap (xterm's ResetWrap); SGR, modes, reports, DECSC/DECRC and
        // the scrolls leave it. Clamping after *every* CSI drew the
        // character after "text to the last column, then a colour" over
        // that column instead of wrapping, one column away from where
        // the shell believes the cursor is.
        let ends_wrap = matches!(
            action,
            'A' | 'B'
                | 'e'
                | 'C'
                | 'a'
                | 'D'
                | 'E'
                | 'F'
                | 'G'
                | '`'
                | 'H'
                | 'f'
                | 'J'
                | 'K'
                | 'L'
                | 'M'
                | 'P'
                | 'X'
                | '@'
                | 'd'
                | 'r'
        );
        if ends_wrap {
            self.clamp_cursor();
        } else {
            self.clamp_keep_wrap();
        }
    }

    fn esc_dispatch(&mut self, intermediates: &[u8], _ignore: bool, byte: u8) {
        // SCS — Select Character Set for G0 (`ESC ( <final>`). emacs needs
        // this to render its window dividers/frame edges; without it those
        // come through as ASCII letters and the splash bleeds through.
        if intermediates.first() == Some(&b'(') {
            self.g0_charset = match byte {
                b'0' => Charset::DecSpecialGraphics,
                _ => Charset::Ascii, // 'B' = US ASCII, 'A' = UK, etc.
            };
            return;
        }
        // G1 charset (`ESC ) <final>`) is selected separately. We don't
        // currently support `SO`/`SI` for shifting between G0/G1, so just
        // acknowledge it and move on.
        if intermediates.first() == Some(&b')') {
            return;
        }
        match byte {
            b'7' => self.save_cursor(),
            b'8' => self.restore_cursor(),
            b'D' => {
                self.cursor.col = self.cursor_col();
                self.newline();
            }
            b'E' => {
                self.newline();
                self.cursor.col = 0;
            }
            b'M' => {
                // RI — reverse index. Scroll the region down when at the
                // top of the region; otherwise just move the cursor up.
                self.cursor.col = self.cursor_col();
                if self.cursor.row == self.scroll_top {
                    self.grid
                        .scroll_down_region(self.scroll_top, self.scroll_bottom, 1);
                } else if self.cursor.row > 0 {
                    self.cursor.row -= 1;
                }
            }
            b'c' => {
                // RIS — full reset.
                self.grid.clear();
                self.cursor = CursorState::default();
                self.saved_cursor = CursorState::default();
                self.mode = TermMode::defaults();
                // XTSAVE slots go too: every dump starts with RIS and then
                // re-saves the slots it carries, so a resynced replica
                // must not keep slots the daemon's term no longer has.
                self.saved_dec_modes.clear();
                self.saved_primary = None;
                self.saved_primary_cursor = None;
                self.g0_charset = Charset::Ascii;
                self.kitty_kbd_main.clear();
                self.kitty_kbd_alt.clear();
                self.cursor_style = self.default_cursor_style;
                // DECSTBM too: a region left behind by a program that
                // died would otherwise outlive the reset, and every dump
                // starts with RIS and only re-sends a region that isn't
                // the full screen, so a replica kept the stale one.
                self.scroll_top = 0;
                self.scroll_bottom = self.rows.saturating_sub(1);
                // The links only the cleared screens pointed at go; the
                // scrollback outlives a reset, and its links with it.
                // So do unfinished images.
                if !self.links.is_empty() {
                    self.gc_links();
                }
                self.kitty_pending.clear();
                self.kitty_dropped.clear();
            }
            _ => {}
        }
    }

    fn osc_dispatch(&mut self, params: &[&[u8]], _bell_terminated: bool) {
        // OSC 0 = icon name + window title, OSC 1 = icon name, OSC 2 = title.
        // We collapse all three to "title" since ply doesn't render icon
        // names separately. OSC 52 (clipboard) is handled outside by a
        // dedicated sniffer in ply-gui.
        if params.len() < 2 {
            return;
        }
        let code = params[0];
        if matches!(code, b"0" | b"1" | b"2") {
            if let Ok(s) = std::str::from_utf8(params[1]) {
                self.title.clear();
                self.title.push_str(s);
            }
            return;
        }
        // OSC 7: `file://host/path` — the shell's cwd (shell integration).
        // One the parser cut short names some other directory: ignored.
        if code == b"7" {
            if self.osc_truncated {
                return;
            }
            if let Ok(s) = std::str::from_utf8(params[1]) {
                let path = s
                    .strip_prefix("file://")
                    .map(|rest| rest.find('/').map(|i| &rest[i..]).unwrap_or("/"))
                    .unwrap_or(s);
                self.cwd = Some(percent_decode(path));
            }
            return;
        }
        // OSC 8: `params ; uri` starts a hyperlink; an empty uri ends it.
        // A target that can't be held exactly as printed (not UTF-8, cut
        // short by the parser, too long, the table full) prints as plain
        // text: a click must never open anything but what was printed.
        if code == b"8" {
            self.cursor.link = osc8_target(params)
                .filter(|_| !self.osc_truncated)
                .and_then(|uri| self.link_id(&uri));
            return;
        }
        // OSC 133: semantic prompt marks (A / B / C / D;exit).
        if code == b"133" {
            let kind = params[1].first().copied().unwrap_or(0);
            let abs = self.abs_base + self.cursor.row as u64;
            match kind {
                b'A' => {
                    self.at_prompt = true;
                    self.input_unseen = true;
                    self.marks.push((abs, b'A'));
                }
                b'B' => {
                    self.input_unseen = false;
                    if let Some(&(a, _)) = self.marks.iter().rev().find(|(_, k)| *k == b'A') {
                        self.input_at = Some((abs.saturating_sub(a), self.cursor.col));
                    }
                    self.marks.push((abs, b'B'));
                }
                b'C' => {
                    self.at_prompt = false;
                    self.input_unseen = false;
                    self.marks.push((abs, b'C'));
                    self.c_at_line_start = self.cursor.col == 0;
                    // `C;cmdline_url=<percent-encoded>` (kitty's spelling):
                    // the shell knows the exact line, which the grid can't
                    // give back for multi-line commands or right prompts.
                    self.last_command = params[2..]
                        .iter()
                        .find_map(|p| p.strip_prefix(b"cmdline_url="))
                        .map(|v| percent_decode(&String::from_utf8_lossy(v)))
                        .or_else(|| self.command_from_screen());
                    self.command_open = true;
                    if self.finished.is_some() {
                        self.command_cwd = self.cwd.clone();
                    }
                    self.running = Some((now_ms(), self.last_command.clone()));
                }
                b'D' => {
                    self.marks.push((abs, b'D'));
                    self.last_exit = params
                        .get(2)
                        .and_then(|e| std::str::from_utf8(e).ok())
                        .and_then(|e| e.trim().parse::<i32>().ok());
                    if let Some((t0, cmd)) = self.running.take() {
                        self.push_notice(Notice::Done {
                            exit: self.last_exit,
                            ms: now_ms().saturating_sub(t0),
                            cmd,
                        });
                    }
                    let open = std::mem::take(&mut self.command_open);
                    if open
                        && let Some(log) = self.finished.as_mut()
                        && let Some(cmd) = self.last_command.clone()
                    {
                        // Bounded: a pane nobody drains (persistence
                        // locked, say) keeps the newest, not everything.
                        if log.len() >= FINISHED_CAP {
                            log.pop_front();
                        }
                        let cwd = self.command_cwd.take().unwrap_or_default();
                        let dest = self.cwd.clone().filter(|now| *now != cwd);
                        log.push_back(FinishedCommand {
                            ts: std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .map_or(0, |d| d.as_secs()),
                            cwd,
                            dest,
                            cmd,
                            exit: self.last_exit,
                        });
                    }
                }
                _ => {}
            }
            if self.marks.len() > 4096 {
                self.marks.drain(..self.marks.len() - 4096);
            }
            return;
        }
        // OSC 9 (iTerm2): `9 ; text`, a program asking to be noticed —
        // unless it is one of ConEmu's numbered commands.
        if code == b"9" {
            if !conemu_osc9(params[1]) {
                let body = osc_text(params, 1);
                if !body.is_empty() {
                    self.push_notice(Notice::Message {
                        title: String::new(),
                        body,
                    });
                }
            }
            return;
        }
        // OSC 777 (rxvt-unicode, Ghostty): `777 ; notify ; title ; body`.
        if code == b"777" {
            if params[1] == b"notify" {
                let title = params
                    .get(2)
                    .map(|t| notice_text(&String::from_utf8_lossy(t)))
                    .unwrap_or_default();
                let body = osc_text(params, 3);
                if !title.is_empty() || !body.is_empty() {
                    self.push_notice(Notice::Message { title, body });
                }
            }
            return;
        }
        // OSC 99 (kitty): `99 ; key=value:… ; payload`, possibly in chunks.
        if code == b"99" {
            self.osc99(params);
            return;
        }
        // OSC 10/11/12 with `?` ask the terminal to report its fg/bg/cursor
        // color. Bat, less, neovim use these to pick a syntax theme; not
        // answering causes them to fall back to mangled output.
        if matches!(code, b"10" | b"11" | b"12") && params[1] == b"?" {
            let rgb = match code {
                b"10" => self.palette_fg_rgb,
                b"11" => self.palette_bg_rgb,
                _ => self.palette_cursor_rgb,
            };
            // Format: ESC ] <code> ; rgb:RRRR/GGGG/BBBB ESC \
            let code_str = std::str::from_utf8(code).unwrap_or("11");
            let response = format!(
                "\x1b]{};rgb:{:02x}{:02x}/{:02x}{:02x}/{:02x}{:02x}\x1b\\",
                code_str, rgb[0], rgb[0], rgb[1], rgb[1], rgb[2], rgb[2]
            );
            self.pending_response.extend_from_slice(response.as_bytes());
        }
    }

    fn hook(&mut self, _: &Params, _: &[u8], _: bool, _: char) {}
    fn put(&mut self, _: u8) {}
    fn unhook(&mut self) {}
}

#[cfg(test)]
#[path = "term_xterm_tests.rs"]
mod xterm_tests;

#[cfg(test)]
#[path = "term_marked_csi_tests.rs"]
mod marked_csi_tests;

#[cfg(test)]
#[path = "term_bounds_tests.rs"]
mod bounds_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cell::UnderlineStyle;

    fn roundtrip(rows: u16, cols: u16, input: &[u8]) -> (Term, Term) {
        let mut a = Term::new(rows, cols);
        a.feed(input);
        let dump = a.dump_state();
        let mut b = Term::new(rows, cols);
        b.feed(&dump);
        (a, b)
    }

    fn same_visible(a: &Term, b: &Term) {
        let (rows, cols) = a.size();
        for r in 0..rows {
            for c in 0..cols {
                let ca = a.cell(r, c).unwrap();
                let cb = b.cell(r, c).unwrap();
                let norm = |s: &str| {
                    if s == " " {
                        String::new()
                    } else {
                        s.to_string()
                    }
                };
                assert_eq!(
                    norm(ca.contents()),
                    norm(cb.contents()),
                    "text at ({r},{c})"
                );
                assert_eq!(ca.fg(), cb.fg(), "fg at ({r},{c})");
                assert_eq!(ca.bg(), cb.bg(), "bg at ({r},{c})");
                assert_eq!(ca.flags, cb.flags, "flags at ({r},{c})");
            }
        }
        assert_eq!(a.cursor(), b.cursor(), "cursor");
    }

    /// What the daemon persists must replay as a plain terminal: the
    /// program that owned the alt screen and those modes is gone, and the
    /// fresh shell taking its place has no way to turn them back off.
    #[test]
    fn dump_scrollback_drops_a_dead_program_s_modes() {
        let mut a = Term::new(4, 20);
        // Scrollback, then a full-screen program: alt screen, mouse
        // tracking, bracketed paste, application cursor keys.
        a.feed(b"before\r\n\x1b[?1049h\x1b[?1000h\x1b[?1006h\x1b[?2004h\x1b[?1h");
        a.feed(b"FULLSCREEN-UI");

        let dump = a.dump_scrollback(1000);
        let mut b = Term::new(4, 20);
        b.feed(&dump);

        assert!(!b.mouse_enabled(), "mouse tracking must not come back");
        assert!(!b.bracketed_paste(), "bracketed paste must not come back");
        let text: String = (0..4)
            .flat_map(|r| (0..20).map(move |c| (r, c)))
            .filter_map(|(r, c)| b.cell(r, c).map(|x| x.contents().to_string()))
            .collect();
        assert!(
            !text.contains("FULLSCREEN-UI"),
            "alt-screen contents must not be restored, got {text:?}"
        );
        assert!(
            text.contains("before"),
            "the primary screen must survive, got {text:?}"
        );
    }

    /// The point of persisting it at all: lines that scrolled off come back.
    #[test]
    fn dump_scrollback_replays_history() {
        let mut a = Term::new(3, 20);
        for i in 0..10 {
            a.feed(format!("line{i}\r\n").as_bytes());
        }
        let mut b = Term::new(3, 20);
        b.feed(&a.dump_scrollback(1000));
        // `line0` is long gone from the 3-row grid; it has to arrive as
        // history, which is exactly what a restored pane needs.
        let (rows, cols) = b.size();
        let visible: String = (0..rows)
            .flat_map(|r| (0..cols).map(move |c| (r, c)))
            .filter_map(|(r, c)| b.cell(r, c).map(|x| x.contents().to_string()))
            .collect();
        assert!(visible.contains("line9"), "tail on screen, got {visible:?}");
        assert!(
            b.dump_state().windows(5).any(|w| w == b"line0"),
            "scrolled-off lines must be replayable"
        );
    }

    #[test]
    fn dump_roundtrips_text_colors_and_cursor() {
        let (a, b) = roundtrip(
            3,
            12,
            b"\x1b[31mred\x1b[0m plain\r\n\x1b[1;44mB\x1b[0m\x1b[4:3mcurly\x1b[0m\r\nx\x1b[2;4H",
        );
        same_visible(&a, &b);
        assert_eq!(b.cursor(), (1, 3));
    }

    #[test]
    fn dump_roundtrips_alt_screen_and_restores_primary() {
        let (a, mut b) = roundtrip(4, 10, b"main\x1b[?1049h\x1b[2;3Halt\x1b[?1000h\x1b[?1006h");
        assert!(a.state.mode.contains(TermMode::ALT_SCREEN));
        assert!(b.state.mode.contains(TermMode::ALT_SCREEN));
        same_visible(&a, &b);
        assert_eq!(b.mouse_mode(), MouseMode::Click);
        assert!(b.mouse_sgr());
        b.feed(b"\x1b[?1049l");
        assert_eq!(b.cell(0, 0).unwrap().contents(), "m");
        assert_eq!(b.cell(0, 3).unwrap().contents(), "n");
        assert_eq!(b.cursor(), (0, 4), "primary cursor restored");
    }

    #[test]
    fn dump_roundtrips_scrollback() {
        let (a, b) = roundtrip(2, 8, b"one\r\ntwo\r\nthree\r\nfour");
        assert_eq!(a.scrollback_len(), 2);
        assert_eq!(b.scrollback_len(), 2);
        same_visible(&a, &b);
        let mut b = b;
        b.scroll_history_up(2);
        assert_eq!(b.cell(0, 0).unwrap().contents(), "o");
        assert_eq!(b.cell(1, 0).unwrap().contents(), "t");
    }

    #[test]
    fn dump_roundtrips_modes_and_cursor_style() {
        let (a, b) = roundtrip(
            2,
            8,
            b"\x1b[?1h\x1b[?2004h\x1b[?1004h\x1b[?25l\x1b[5 q\x1b]2;hi\x1b\\\x1b[>1u\x1b[1mQ",
        );
        assert_eq!(a.state.mode, b.state.mode);
        assert!(b.app_cursor());
        assert!(b.bracketed_paste());
        assert!(b.focus_reporting());
        assert!(!b.cursor_visible());
        assert_eq!(b.cursor_style().shape, CursorShape::Bar);
        assert_eq!(b.title(), "hi");
        assert_eq!(b.kitty_keyboard_flags(), 1);
        // Pending SGR carries over: the next char is bold.
        let mut b = b;
        b.feed(b"Z");
        assert!(b.cell(0, 1).unwrap().bold());
    }

    /// A daemon hot-swap rebuilds each pane's terminal from one
    /// `dump_state` and nothing else, while the program inside keeps
    /// running and assumes its terminal never changed. So the rebuilt
    /// terminal must be indistinguishable from the original — the same
    /// dump, byte for byte — including scrollback, the alt screen, a
    /// scroll region, the cursor and the SGR state of the next character.
    #[test]
    fn dump_state_is_a_fixed_point_across_a_rebuild() {
        let mut a = Term::new(6, 20);
        for i in 0..12 {
            a.feed(format!("history {i}\r\n").as_bytes());
        }
        a.feed(b"\x1b[33mprompt$\x1b[0m ls");
        // A full-screen program: alt screen, a scroll region, a status
        // line, mouse + paste modes, the cursor parked mid-screen with
        // bold-on-blue pending.
        a.feed(b"\x1b[?1049h\x1b[2;5r\x1b[6;1H\x1b[7mstatus\x1b[0m");
        a.feed(b"\x1b[?1000h\x1b[?1006h\x1b[?2004h\x1b[?1h");
        a.feed(b"\x1b[3;4H\x1b[1;44mX\x1b[1;38;2;1;2;3m");
        let first = a.dump_state();
        let mut b = Term::new(6, 20);
        b.feed(&first);
        assert_eq!(
            String::from_utf8_lossy(&b.dump_state()),
            String::from_utf8_lossy(&first),
            "the rebuilt terminal must dump identically"
        );
        assert!(b.state.mode.contains(TermMode::ALT_SCREEN));
        assert_eq!(b.scrollback_len(), a.scrollback_len());
        // Byte-identical dumps can't catch state the dump leaves out on
        // both sides, so check behaviour too: what the program does next
        // lands in the same cells with the same attributes, scrolls only
        // inside its region (the status line stays put), and the primary
        // screen comes back on exit.
        for bytes in [
            &b"Y"[..],
            b"\x1b[5;1Hbottom\r\n\r\nZ",
            b"\x1b[?1049l",
            b"\x1b[Mafter",
        ] {
            a.feed(bytes);
            b.feed(bytes);
            same_visible(&a, &b);
        }
    }

    #[test]
    fn dump_trims_trailing_blanks_but_keeps_colored_ones() {
        let mut t = Term::new(1, 10);
        t.feed(b"ab\x1b[42m  \x1b[0m");
        let d = t.dump_state();
        let s = String::from_utf8_lossy(&d);
        assert!(s.contains("ab\x1b[0;42m  "), "{s:?}");
    }

    fn row_text(t: &Term, r: u16) -> String {
        let (_, cols) = t.size();
        (0..cols)
            .filter_map(|c| t.cell(r, c))
            .map(|c| {
                if c.ch.is_empty() {
                    " ".to_string()
                } else {
                    c.ch.clone()
                }
            })
            .collect::<String>()
            .trim_end()
            .to_string()
    }

    #[test]
    fn find_and_scroll_to_matches() {
        let mut t = Term::new(2, 8);
        t.feed(b"Alpha\r\nbeta\r\nalpha2\r\n");
        let m = t.find("alpha");
        assert_eq!(m.len(), 2);
        assert_eq!((m[0].1, m[0].2), (0, 5));
        assert!(m[0].0 < m[1].0);
        assert!(t.scroll_to_abs_row(m[0].0));
        assert_eq!(t.cell(0, 0).unwrap().contents(), "A");
        assert!(t.find("").is_empty());
        assert!(t.find("zzz").is_empty());
    }

    #[test]
    fn osc7_reports_cwd() {
        let mut t = Term::new(2, 10);
        t.feed(b"\x1b]7;file://mac.local/Users/v/src%20code\x1b\\");
        assert_eq!(t.cwd(), Some("/Users/v/src code"));
    }

    #[test]
    fn osc8_hyperlinks_attach_to_cells() {
        let mut t = Term::new(1, 12);
        t.feed(b"\x1b]8;;https://x.test/a\x1b\\link\x1b]8;;\x1b\\ no");
        assert_eq!(t.link_at(0, 0), Some("https://x.test/a"));
        assert_eq!(t.link_at(0, 3), Some("https://x.test/a"));
        assert_eq!(t.link_at(0, 5), None);
    }

    fn noticing() -> Term {
        let mut t = Term::new(4, 40);
        t.record_notices(true);
        t
    }

    /// A `C` starts the clock and the `D` reports exit, time and command
    /// line, once; a `D` with no `C` before it (a shell's first prompt,
    /// an empty Enter) and a second `D` say nothing.
    #[test]
    fn osc133_d_reports_the_command_that_finished() {
        let mut t = noticing();
        t.feed(b"\x1b]133;D;0\x1b\\\x1b]133;A\x1b\\$ ");
        assert!(t.take_notices().is_empty(), "no C, no command");
        t.feed(b"\x1b]133;C;cmdline_url=cargo%20test\x1b\\");
        let (started, cmd) = t.running_command().expect("running after C");
        assert_eq!(cmd, Some("cargo test"));
        // As if it had started 75 s ago.
        t.set_running_command(Some((started - 75_000, Some("cargo test".into()))));
        t.feed(b"out\r\n\x1b]133;D;1\x1b\\\x1b]133;D;1\x1b\\");
        let n = t.take_notices();
        assert_eq!(n.len(), 1, "{n:?}");
        let Notice::Done { exit, ms, cmd } = &n[0] else {
            panic!("{n:?}")
        };
        assert_eq!((*exit, cmd.as_deref()), (Some(1), Some("cargo test")));
        assert!((75_000..80_000).contains(ms), "{ms}");
        assert!(t.running_command().is_none());
        assert!(t.take_notices().is_empty(), "drained");
        // A bare C: no command line, still timed.
        t.feed(b"\x1b]133;A\x1b\\$ \x1b]133;C\x1b\\\x1b]133;D;0\x1b\\");
        assert!(matches!(
            t.take_notices().as_slice(),
            [Notice::Done { exit: Some(0), .. }]
        ));
    }

    /// The GUI's replicas parse the same bytes and must not queue a thing.
    #[test]
    fn notices_are_off_unless_asked_for() {
        let mut t = Term::new(4, 40);
        t.feed(b"\x1b]133;C\x1b\\\x1b]133;D;0\x1b\\\x1b]9;hi\x07\x07");
        assert!(t.take_notices().is_empty());
        assert_eq!(t.take_bells(), 1, "the bell still counts for the flash");
        // A BEL that ends an OSC (every shell's title update) is not one.
        t.feed(b"\x1b]0;~/src\x07\x1b]2;vim\x07");
        assert_eq!(t.take_bells(), 0);
    }

    #[test]
    fn osc9_is_a_notice_but_conemu_commands_are_not() {
        let mut t = noticing();
        t.feed(b"\x1b]9;Claude needs your permission; to run ls\x07");
        assert_eq!(
            t.take_notices(),
            vec![Notice::Message {
                title: String::new(),
                body: "Claude needs your permission; to run ls".into()
            }]
        );
        // Progress bars and the other numbered ConEmu commands.
        t.feed(b"\x1b]9;4;1;50\x07\x1b]9;4;0\x1b\\\x1b]9;1;500\x07\x1b]9;\x07");
        assert!(t.take_notices().is_empty());
        // A number past ConEmu's is text.
        t.feed(b"\x1b]9;42\x07");
        assert_eq!(t.take_notices().len(), 1);
    }

    #[test]
    fn osc777_notify_has_a_title_and_body() {
        let mut t = noticing();
        t.feed(b"\x1b]777;notify;Claude Code;Claude is waiting for your input\x1b\\");
        t.feed(b"\x1b]777;preexec\x07\x1b]777;notify;;\x07");
        assert_eq!(
            t.take_notices(),
            vec![Notice::Message {
                title: "Claude Code".into(),
                body: "Claude is waiting for your input".into()
            }]
        );
    }

    #[test]
    fn osc99_assembles_chunks_and_decodes_base64() {
        let mut t = noticing();
        // One shot: the payload is the title by default.
        t.feed(b"\x1b]99;;Build finished\x1b\\");
        // Chunked: title, then body, done on the last.
        t.feed(b"\x1b]99;i=1:d=0;Hello\x1b\\\x1b]99;i=1:d=0:p=body;from \x1b\\");
        assert_eq!(t.take_notices().len(), 1, "the chunked one isn't done yet");
        t.feed(b"\x1b]99;i=1:p=body;kitty\x1b\\");
        // Base64: "Done"; and a query, which is not a notice.
        t.feed(b"\x1b]99;e=1;RG9uZQ==\x1b\\\x1b]99;i=2:p=?;\x1b\\");
        assert_eq!(
            t.take_notices(),
            vec![
                Notice::Message {
                    title: "Hello".into(),
                    body: "from kitty".into()
                },
                Notice::Message {
                    title: "Done".into(),
                    body: String::new()
                },
            ]
        );
    }

    /// Escapes and newlines in a program's text can't reach a tab or a
    /// banner, and it can't be a novel.
    #[test]
    fn notice_text_is_one_short_clean_line() {
        let mut t = noticing();
        t.feed(b"\x1b]9;  a\tb  \xc2\x85c\x1b[31m\x07");
        let long = format!("\x1b]9;{}\x07", "x".repeat(5000));
        t.feed(long.as_bytes());
        let n = t.take_notices();
        let Notice::Message { body, .. } = &n[0] else {
            panic!()
        };
        // vte drops C0 controls inside an OSC and ends it at the ESC, so
        // the tab and the CSI never reach it; a C1 control (NEL) does,
        // and spaces fold.
        assert_eq!(body, "ab c");
        let Notice::Message { body, .. } = &n[1] else {
            panic!()
        };
        assert_eq!(body.chars().count(), NOTICE_TEXT_MAX);
        assert_eq!(base64_decode("aGk"), Some(b"hi".to_vec()));
        assert_eq!(base64_decode("a"), None);
    }

    #[test]
    fn osc133_marks_prompt_state_and_last_output() {
        let mut t = Term::new(6, 20);
        assert!(t.at_prompt(), "no marks yet: permissive");
        t.feed(b"\x1b]133;A\x1b\\$ \x1b]133;B\x1b\\ls\x1b]133;C\x1b\\\r\none\r\ntwo\r\n\x1b]133;D;3\x1b\\\x1b]133;A\x1b\\$ ");
        assert!(t.has_prompt_marks());
        assert!(t.at_prompt());
        assert_eq!(t.last_exit_status(), Some(3));
        assert_eq!(t.last_command_output().as_deref(), Some("one\ntwo\n"));
        t.feed(b"\x1b]133;C\x1b\\");
        assert!(!t.at_prompt());
    }

    /// zsh's real order: zle's newline, then preexec's `C` at column 0 of
    /// the first output row. Starting a row lower lost that row — a
    /// one-line error came back empty.
    #[test]
    fn last_output_keeps_the_first_row_when_c_opens_it() {
        let mut t = Term::new(6, 30);
        t.feed(b"\x1b]133;A\x1b\\% \x1b]133;B\x1b\\git psuh\r\r\n");
        t.feed(b"\x1b]133;C;cmdline_url=git%20psuh\x1b\\git: 'psuh' is not a command\r\n");
        t.feed(b"\x1b]133;D;1\x1b\\\x1b]133;A\x1b\\% ");
        assert_eq!(
            t.last_command_output().as_deref(),
            Some("git: 'psuh' is not a command\n")
        );
    }

    #[test]
    fn osc133_c_carries_the_command_line() {
        let mut t = Term::new(6, 40);
        t.feed(b"\x1b]133;A\x1b\\$ \x1b]133;B\x1b\\git psuh origin\r\n");
        t.feed(b"\x1b]133;C;cmdline_url=git%20psuh%20origin\x1b\\oops\r\n");
        t.feed(b"\x1b]133;D;1\x1b\\\x1b]133;A\x1b\\$ ");
        assert_eq!(t.last_command(), Some("git psuh origin"));
        assert_eq!(t.last_exit_status(), Some(1));
        // `;`, `%`, ESC and UTF-8 arrive encoded and come back whole.
        t.feed(b"\x1b]133;C;cmdline_url=a%3Bb%25%1B%C3%A9\x1b\\");
        assert_eq!(t.last_command(), Some("a;b%\u{1b}\u{e9}"));
        // A bare C (an older ply.zsh, another shell) with nothing on the
        // screen to read clears it rather than leaving the previous
        // command paired with this one's output.
        t.feed(b"\x1b]133;D;0\x1b\\\r\n\x1b]133;A\x1b\\$ \x1b]133;C\x1b\\");
        assert_eq!(t.last_command(), None);
        assert!(!t.at_prompt(), "a bare C still starts the command");
        // Malformed escapes don't panic; they stay literal.
        t.feed(b"\x1b]133;C;cmdline_url=50%%20off%G1%\x1b\\");
        assert_eq!(t.last_command(), Some("50% off%G1%"));
        let mut fresh = Term::new(3, 10);
        fresh.feed(b"\x1b]133;A\x1b\\$ \x1b]133;C\x1b\\x\r\n\x1b]133;D;1\x1b\\");
        assert_eq!(fresh.last_command(), None);
        assert_eq!(fresh.last_exit_status(), Some(1));
    }

    /// The daemon's log of finished commands: each `C;cmdline_url` closed
    /// by a `D` once, with where it ran, where it left the shell (a `cd`)
    /// and its status. Off unless asked for, so the GUI's replicas never
    /// grow one.
    #[test]
    fn finished_commands_are_logged_once_with_cwd_and_status() {
        let run = |t: &mut Term, cwd: &str, cmd: &str, to: Option<&str>, code: i32| {
            t.feed(format!("\x1b]7;file://h{cwd}\x1b\\\x1b]133;A\x1b\\$ ").as_bytes());
            t.feed(format!("\x1b]133;C;cmdline_url={cmd}\x1b\\").as_bytes());
            if let Some(to) = to {
                t.feed(format!("\x1b]7;file://h{to}\x1b\\").as_bytes());
            }
            t.feed(format!("\x1b]133;D;{code}\x1b\\").as_bytes());
        };
        let mut off = Term::new(4, 20);
        run(&mut off, "/a", "ls", None, 0);
        assert!(off.take_finished_commands().is_empty());

        let mut t = Term::new(4, 20);
        t.record_commands(true);
        run(&mut t, "/a", "false", None, 1);
        run(&mut t, "/a%20b", "cd%20/c", Some("/c"), 0);
        // A stray second D (nested shell integration) logs nothing more.
        t.feed(b"\x1b]133;D;0\x1b\\");
        // A bare C (no command line) is not logged either.
        t.feed(b"\x1b]133;A\x1b\\$ \x1b]133;C\x1b\\\x1b]133;D;0\x1b\\");
        let got = t.take_finished_commands();
        let brief: Vec<_> = got
            .iter()
            .map(|c| (c.cwd.as_str(), c.dest.as_deref(), c.cmd.as_str(), c.exit))
            .collect();
        assert_eq!(
            brief,
            [
                ("/a", None, "false", Some(1)),
                ("/a b", Some("/c"), "cd /c", Some(0)),
            ]
        );
        assert!(got.iter().all(|c| c.ts > 0));
        assert!(t.take_finished_commands().is_empty(), "drained");
    }

    /// A shell from before `cmdline_url` (every shell that outlived the
    /// hot-swap to 3.7.0): the command comes off the screen instead, so
    /// its history isn't empty until the shell is restarted.
    #[test]
    fn bare_c_reads_the_command_off_the_screen() {
        let ran = |t: &mut Term| {
            t.feed(b"\x1b]133;C\x1b\\out\r\n\x1b]133;D;0\x1b\\");
            t.last_command().map(str::to_string)
        };
        // Plain prompt; leading spaces kept (the daemon drops those).
        let mut t = Term::new(8, 40);
        t.record_commands(true);
        t.feed(b"\x1b]133;A\x1b\\$ \x1b]133;B\x1b\\ls -la\r\r\n");
        assert_eq!(ran(&mut t).as_deref(), Some("ls -la"));
        t.feed(b"\x1b]133;A\x1b\\$ \x1b]133;B\x1b\\ secret\r\r\n");
        assert_eq!(ran(&mut t).as_deref(), Some(" secret"));
        let logged: Vec<_> = t
            .take_finished_commands()
            .into_iter()
            .map(|c| c.cmd)
            .collect();
        assert_eq!(logged, ["ls -la", " secret"]);

        // powerlevel10k's transient prompt, bytes as zsh sent them: a
        // two-row prompt, then on Enter the line is redrawn on the
        // prompt's first row and the second is cleared.
        let mut t = Term::new(8, 40);
        t.feed(b"\x1b]133;A\x1b\\~/src            15:44:16\r\n> \x1b]133;B\x1b\\\x1b[K");
        t.feed(b"echo   hi there\r\r\x1b[A\x1b[J> echo   hi there\x1b[K\r\r\n");
        assert_eq!(ran(&mut t).as_deref(), Some("echo   hi there"));

        // A right prompt left on the line is not part of the command.
        let mut t = Term::new(8, 40);
        t.feed(b"\x1b]133;A\x1b\\$ \x1b]133;B\x1b\\\x1b[32G10:41:03\x1b[3Ggit st\r\r\n");
        assert_eq!(ran(&mut t).as_deref(), Some("git st"));

        // Soft-wrapped across rows: one line again.
        let mut t = Term::new(8, 12);
        t.feed(b"\x1b]133;A\x1b\\$ \x1b]133;B\x1b\\echo abcdefghijklmnop\r\r\n");
        assert_eq!(ran(&mut t).as_deref(), Some("echo abcdefghijklmnop"));

        // A multi-line command would come back as its last line: nothing.
        let mut t = Term::new(8, 40);
        t.feed(b"\x1b]133;A\x1b\\$ \x1b]133;B\x1b\\for x in a\r\n> do echo; done\r\r\n");
        assert_eq!(ran(&mut t), None);
        // powerlevel10k again: only the first prompt has a B (it rebuilds
        // PROMPT after ply.zsh adds one); later ones go by its shape.
        let mut t = Term::new(8, 40);
        t.feed(b"\x1b]133;A\x1b\\~/a\r\n> \x1b]133;B\x1b\\x\r\x1b[A\x1b[J> x\r\r\n");
        assert_eq!(ran(&mut t).as_deref(), Some("x"));
        t.feed(b"\x1b]133;A\x1b\\~/a\r\n> ls /\r\x1b[A\x1b[J> ls /\r\r\n");
        assert_eq!(ran(&mut t).as_deref(), Some("ls /"));
        // A shell that never sent a B: nothing to go by.
        let mut t = Term::new(8, 40);
        t.feed(b"\x1b]133;A\x1b\\$ ls\r\r\n");
        assert_eq!(ran(&mut t), None);
    }

    /// A powerlevel10k shell whose one `B` is gone — the daemon was
    /// hot-swapped under it, which rebuilds the term from its screen —
    /// learns where input starts from the first key typed at a prompt.
    #[test]
    fn first_key_typed_stands_in_for_a_lost_b() {
        let ran = |t: &mut Term| {
            t.feed(b"\x1b]133;C\x1b\\out\r\n\x1b]133;D;0\x1b\\");
            t.last_command().map(str::to_string)
        };
        let prompt = b"\x1b]133;A\x1b\\~/a            22:31:03\r\n> ";
        let mut t = Term::new(8, 40);
        t.record_commands(true);
        t.feed(b"old screen\r\n");
        // The window answering the shell's queries between `A` and the
        // prompt being drawn: not keys, or input would start at column 0.
        let (a, rest) = prompt.split_at(9);
        t.feed(a);
        t.note_typed(b"\x1b[12;1R");
        t.note_typed(b"\x1b]11;rgb:2828/2a2a/3636\x1b\\");
        t.feed(rest);
        t.note_typed(b"l");
        t.feed(b"ls /\r\x1b[A\x1b[J> ls /\x1b[K\r\r\n");
        assert_eq!(ran(&mut t).as_deref(), Some("ls /"));
        // Only the first key counts: later ones find the cursor past the
        // echo, and must not move where input starts.
        t.feed(prompt);
        t.note_typed(b"g");
        t.feed(b"g");
        t.note_typed(b"i");
        t.feed(b"it st\r\x1b[A\x1b[J> git st\x1b[K\r\r\n");
        assert_eq!(ran(&mut t).as_deref(), Some("git st"));
        let logged: Vec<_> = t
            .take_finished_commands()
            .into_iter()
            .map(|c| c.cmd)
            .collect();
        assert_eq!(logged, ["ls /", "git st"]);

        // A prompt with its own B is not second-guessed by a key.
        let mut t = Term::new(8, 40);
        t.feed(b"\x1b]133;A\x1b\\$ \x1b]133;B\x1b\\");
        t.feed(b"x");
        t.note_typed(b"y");
        t.feed(b"y\r\r\n");
        assert_eq!(ran(&mut t).as_deref(), Some("xy"));
        // Keys typed while a command runs (no prompt up) learn nothing.
        let mut t = Term::new(8, 40);
        t.feed(b"\x1b]133;A\x1b\\$ \x1b]133;B\x1b\\sleep 1\r\r\n\x1b]133;C\x1b\\");
        t.feed(b"   ");
        t.note_typed(b"q");
        t.feed(b"\r\n\x1b]133;D;0\x1b\\\x1b]133;A\x1b\\$ \x1b]133;B\x1b\\ok\r\r\n");
        assert_eq!(ran(&mut t).as_deref(), Some("ok"));
    }

    #[test]
    fn jump_prompt_walks_history() {
        let mut t = Term::new(3, 10);
        // Two prompts; the first scrolls into history, the second is on screen.
        t.feed(b"\x1b]133;A\x1b\\$ a\r\nx1\r\nx2\r\nx3\r\n\x1b]133;A\x1b\\$ b\r\n");
        assert_eq!(t.scrollback_len(), 3);
        assert!(t.jump_prompt(-1), "jump to the prompt above the viewport");
        assert_eq!(t.cell(0, 0).unwrap().contents(), "$");
        assert_eq!(t.cell(0, 2).unwrap().contents(), "a");
        assert!(!t.jump_prompt(-1), "nothing above the first prompt");
        assert!(t.jump_prompt(1), "back down to the second prompt");
        assert_eq!(t.scrollback_offset(), 0);
        assert_eq!(t.cell(1, 2).unwrap().contents(), "b");
        assert!(!t.jump_prompt(1), "no prompt below the viewport");
    }

    #[test]
    fn reflow_narrowing_rewraps_and_keeps_cursor() {
        let mut t = Term::new(3, 10);
        t.feed(b"abcdefghijkl");
        assert_eq!(t.cursor(), (1, 2));
        t.resize(3, 6);
        assert_eq!(row_text(&t, 0), "abcdef");
        assert_eq!(row_text(&t, 1), "ghijkl");
        // Exactly past a full row: pending-wrap on that row, like xterm,
        // with the cursor drawn on the last column.
        assert_eq!(t.cursor(), (1, 5));
        assert!(t.pending_wrap());
        t.feed(b"m");
        assert_eq!(row_text(&t, 2), "m");
    }

    #[test]
    fn reflow_widening_unwraps() {
        let mut t = Term::new(3, 4);
        t.feed(b"abcdefgh");
        assert_eq!(row_text(&t, 0), "abcd");
        assert_eq!(row_text(&t, 1), "efgh");
        t.resize(3, 8);
        assert_eq!(row_text(&t, 0), "abcdefgh");
        assert_eq!(row_text(&t, 1), "");
        t.feed(b"i");
        assert_eq!(row_text(&t, 1), "i", "cursor was in pending-wrap on row 0");
    }

    #[test]
    fn reflow_keeps_hard_newlines_and_pushes_history() {
        let mut t = Term::new(3, 4);
        t.feed(b"ab\r\ncd");
        t.resize(3, 1);
        // Logical lines "ab" and "cd" → 4 rows; screen shows the last 3.
        assert_eq!(t.scrollback_len(), 1);
        assert_eq!(row_text(&t, 0), "b");
        assert_eq!(row_text(&t, 1), "c");
        assert_eq!(row_text(&t, 2), "d");
        t.scroll_history_up(1);
        assert_eq!(row_text(&t, 0), "a");
    }

    #[test]
    fn reflow_does_not_split_wide_chars() {
        let mut t = Term::new(2, 5);
        t.feed("ab漢".as_bytes());
        t.resize(2, 3);
        assert_eq!(row_text(&t, 0), "ab");
        assert_eq!(t.cell(1, 0).unwrap().contents(), "漢");
        assert!(t.cell(1, 1).unwrap().is_wide_continuation());
    }

    #[test]
    fn reflow_survives_a_dump_roundtrip() {
        let mut a = Term::new(3, 6);
        a.feed(b"0123456789");
        let mut b = Term::new(3, 6);
        b.feed(&a.dump_state());
        b.resize(3, 10);
        assert_eq!(row_text(&b, 0), "0123456789", "soft wrap survived the dump");
    }

    #[test]
    fn resize_leaves_the_prompt_rows_to_the_shell() {
        // Two-line prompt with a right-aligned clock (p10k style). Row 1 is
        // wider than the new width but must be clipped, not wrapped: the
        // shell repaints its prompt with cursor-up + clear and an inserted
        // row would leave a fragment of the old prompt above it.
        let mut t = Term::new(4, 20);
        t.feed(b"out\r\n\x1b]133;A\x1b\\~ dir\x1b[15G12:34\r\n> \x1b]133;B\x1b\\");
        assert_eq!(t.cursor(), (2, 2));
        t.resize(4, 10);
        assert_eq!(row_text(&t, 0).trim_end(), "out");
        assert_eq!(
            row_text(&t, 1).trim_end(),
            "~ dir",
            "clock clipped, row kept"
        );
        assert_eq!(row_text(&t, 2).trim_end(), ">");
        assert_eq!(t.cursor(), (2, 2));
        assert!(t.has_prompt_marks(), "marks survive the resize");
        // A second, narrower resize still knows the prompt rows.
        t.resize(4, 4);
        assert_eq!(row_text(&t, 1).trim_end(), "~ di");
        assert_eq!(row_text(&t, 2).trim_end(), ">");
        assert_eq!(t.cursor(), (2, 2));
        // Widening never brings clipped cells back, and never un-wraps
        // the shell's rows into something it didn't draw.
        t.resize(4, 20);
        assert_eq!(row_text(&t, 1).trim_end(), "~ di");
        assert_eq!(t.cursor(), (2, 2));
    }

    #[test]
    fn resize_rewraps_output_after_the_prompt() {
        // Command running: the prompt + command rows (A..C) are the
        // shell's, the output after C re-wraps like any other text.
        let mut t = Term::new(5, 20);
        t.feed(b"\x1b]133;A\x1b\\$ \x1b]133;B\x1b\\cmd\x1b[15G12:34\r\n\x1b]133;C\x1b\\abcdefghijklmnop\r\n");
        assert_eq!(t.cursor(), (2, 0));
        t.resize(5, 8);
        assert_eq!(row_text(&t, 0).trim_end(), "$ cmd", "prompt clipped");
        assert_eq!(row_text(&t, 1).trim_end(), "abcdefgh");
        assert_eq!(row_text(&t, 2).trim_end(), "ijklmnop");
        assert_eq!(t.cursor(), (3, 0));
    }

    #[test]
    fn output_unwraps_on_a_second_resize() {
        // A long-running command narrowed and widened again (a display
        // going away on lock and coming back): the output must still be
        // the program's to re-wrap, not frozen at the narrow width.
        let mut t = Term::new(5, 20);
        t.feed(b"\x1b]133;A\x1b\\$ \x1b]133;B\x1b\\cmd\r\n\x1b]133;C\x1b\\abcdefghijklmnop\r\n");
        t.resize(5, 8);
        assert_eq!(row_text(&t, 1).trim_end(), "abcdefgh");
        t.resize(5, 20);
        assert_eq!(row_text(&t, 0).trim_end(), "$ cmd");
        assert_eq!(row_text(&t, 1).trim_end(), "abcdefghijklmnop");
        assert_eq!(row_text(&t, 2).trim_end(), "");
        assert_eq!(t.cursor(), (2, 0));
        // And again: the output mark keeps following the output.
        t.resize(5, 6);
        t.resize(5, 20);
        assert_eq!(row_text(&t, 1).trim_end(), "abcdefghijklmnop");
    }

    #[test]
    fn alt_screen_resize_truncates_but_primary_reflows() {
        let mut t = Term::new(3, 4);
        t.feed(b"abcdef\x1b[?1049h\x1b[HXY");
        t.resize(3, 2);
        assert_eq!(t.cell(0, 0).unwrap().contents(), "X");
        t.feed(b"\x1b[?1049l");
        assert_eq!(row_text(&t, 0), "ab");
        assert_eq!(row_text(&t, 1), "cd");
        assert_eq!(row_text(&t, 2), "ef");
    }

    #[test]
    fn underline_styles_and_color() {
        let mut t = Term::new(1, 8);
        t.feed(b"\x1b[4:3m\x1b[58:2:255:0:0mA\x1b[4:2mB\x1b[21mC\x1b[24mD\x1b[4mE\x1b[59mF");
        let a = t.cell(0, 0).unwrap();
        assert_eq!(a.underline_style(), UnderlineStyle::Curly);
        assert_eq!(a.underline_color(), Color::Rgb(255, 0, 0));
        assert_eq!(
            t.cell(0, 1).unwrap().underline_style(),
            UnderlineStyle::Double
        );
        assert_eq!(
            t.cell(0, 2).unwrap().underline_style(),
            UnderlineStyle::Double
        );
        assert_eq!(
            t.cell(0, 3).unwrap().underline_style(),
            UnderlineStyle::None
        );
        assert_eq!(
            t.cell(0, 4).unwrap().underline_style(),
            UnderlineStyle::Single
        );
        assert_eq!(t.cell(0, 5).unwrap().underline_color(), Color::Default);
    }

    #[test]
    fn strikethrough_and_hidden_flags() {
        let mut t = Term::new(1, 4);
        t.feed(b"\x1b[9mS\x1b[29m\x1b[8mH\x1b[0mN");
        assert!(t.cell(0, 0).unwrap().strikethrough());
        assert!(!t.cell(0, 1).unwrap().strikethrough());
        assert!(t.cell(0, 1).unwrap().hidden());
        assert!(!t.cell(0, 2).unwrap().hidden());
    }

    #[test]
    fn wide_char_in_last_column_wraps() {
        let mut t = Term::new(2, 4);
        t.feed("abc漢".as_bytes());
        assert_eq!(t.cell(0, 3).unwrap().contents(), "", "last col left blank");
        assert_eq!(t.cell(1, 0).unwrap().contents(), "漢");
        assert!(t.cell(1, 0).unwrap().is_wide());
        assert!(t.cell(1, 1).unwrap().is_wide_continuation());
        assert_eq!(t.cursor(), (1, 2));
    }

    #[test]
    fn vs16_promotes_to_wide() {
        let mut t = Term::new(1, 6);
        t.feed("❤\u{FE0F}x".as_bytes());
        let c = t.cell(0, 0).unwrap();
        assert!(c.is_wide());
        assert_eq!(c.contents(), "❤\u{FE0F}");
        assert!(t.cell(0, 1).unwrap().is_wide_continuation());
        assert_eq!(t.cell(0, 2).unwrap().contents(), "x");
    }

    #[test]
    fn zwj_emoji_stays_in_one_cell() {
        let mut t = Term::new(1, 8);
        t.feed("👨\u{200D}👩\u{200D}👧x".as_bytes());
        let c = t.cell(0, 0).unwrap();
        assert_eq!(c.contents(), "👨\u{200D}👩\u{200D}👧");
        assert!(c.is_wide());
        assert_eq!(t.cell(0, 2).unwrap().contents(), "x");
    }

    #[test]
    fn synchronized_output_holds_until_esu() {
        let mut t = Term::new(2, 10);
        t.feed(b"\x1b[?2026h");
        assert!(t.synchronized());
        let r0 = t.revision();
        t.feed(b"held");
        assert_eq!(t.cell(0, 0).unwrap().contents(), "", "nothing drawn yet");
        assert_eq!(t.revision(), r0, "revision frozen while held");
        t.feed(b"\x1b[?2026lafter");
        assert!(!t.synchronized());
        assert_eq!(t.cell(0, 0).unwrap().contents(), "h");
        assert_eq!(
            t.cell(0, 4).unwrap().contents(),
            "a",
            "bytes after ESU parse normally"
        );
        assert!(t.revision() > r0);
    }

    #[test]
    fn synchronized_output_esu_split_across_feeds() {
        let mut t = Term::new(2, 10);
        t.feed(b"\x1b[?2026hX\x1b[?20");
        assert!(t.synchronized());
        t.feed(b"26lY");
        assert!(!t.synchronized());
        assert_eq!(t.cell(0, 0).unwrap().contents(), "X");
        assert_eq!(t.cell(0, 1).unwrap().contents(), "Y");
    }

    #[test]
    fn synchronized_output_query_reports_supported() {
        let mut t = Term::new(2, 10);
        t.feed(b"\x1b[?2026$p");
        assert_eq!(t.take_responses(), b"\x1b[?2026;2$y");
    }

    #[test]
    fn mouse_mode_levels() {
        let mut t = Term::new(2, 10);
        assert_eq!(t.mouse_mode(), MouseMode::Off);
        t.feed(b"\x1b[?1000h");
        assert_eq!(t.mouse_mode(), MouseMode::Click);
        t.feed(b"\x1b[?1002h");
        assert_eq!(t.mouse_mode(), MouseMode::ButtonMotion);
        t.feed(b"\x1b[?1003h");
        assert_eq!(t.mouse_mode(), MouseMode::AnyMotion);
        t.feed(b"\x1b[?1003l");
        assert_eq!(t.mouse_mode(), MouseMode::Off);
    }

    #[test]
    fn kitty_keyboard_push_query_pop() {
        let mut t = Term::new(2, 10);
        assert_eq!(t.kitty_keyboard_flags(), 0);
        t.feed(b"\x1b[?u");
        assert_eq!(t.take_responses(), b"\x1b[?0u");
        t.feed(b"\x1b[>1u");
        assert_eq!(t.kitty_keyboard_flags(), 1);
        t.feed(b"\x1b[?u");
        assert_eq!(t.take_responses(), b"\x1b[?1u");
        // Unsupported bits are masked off.
        t.feed(b"\x1b[>31u");
        assert_eq!(t.kitty_keyboard_flags(), 1);
        t.feed(b"\x1b[<2u");
        assert_eq!(t.kitty_keyboard_flags(), 0);
        // Popping an empty stack is harmless.
        t.feed(b"\x1b[<u");
        assert_eq!(t.kitty_keyboard_flags(), 0);
    }

    #[test]
    fn kitty_keyboard_set_modes() {
        let mut t = Term::new(2, 10);
        t.feed(b"\x1b[=1;1u");
        assert_eq!(t.kitty_keyboard_flags(), 1);
        t.feed(b"\x1b[=1;3u"); // reset bit
        assert_eq!(t.kitty_keyboard_flags(), 0);
        t.feed(b"\x1b[=1;2u"); // set bit
        assert_eq!(t.kitty_keyboard_flags(), 1);
    }

    #[test]
    fn kitty_keyboard_stack_is_per_screen() {
        let mut t = Term::new(2, 10);
        t.feed(b"\x1b[?1049h\x1b[>1u");
        assert_eq!(t.kitty_keyboard_flags(), 1);
        t.feed(b"\x1b[?1049l");
        assert_eq!(t.kitty_keyboard_flags(), 0, "main screen untouched");
        t.feed(b"\x1b[?1049h");
        assert_eq!(t.kitty_keyboard_flags(), 1, "alt stack survives");
        t.feed(b"\x1bc");
        assert_eq!(t.kitty_keyboard_flags(), 0, "RIS clears");
    }

    #[test]
    fn private_csi_u_does_not_restore_cursor() {
        // nvim's startup probe used to run DECRC and teleport the cursor.
        let mut t = Term::new(5, 10);
        t.feed(b"\x1b[s"); // save at (0,0)
        t.feed(b"\x1b[3;4H");
        t.feed(b"\x1b[>1u\x1b[<u\x1b[?u");
        assert_eq!(t.cursor(), (2, 3));
        t.feed(b"\x1b[u");
        assert_eq!(t.cursor(), (0, 0), "plain CSI u still restores");
    }

    #[test]
    fn modify_other_keys_is_not_sgr() {
        let mut t = Term::new(1, 5);
        t.feed(b"\x1b[>4;2mX\x1b[>4mY");
        let x = t.cell(0, 0).unwrap();
        assert!(!x.flags.contains(Flags::UNDERLINE));
        assert!(!x.flags.contains(Flags::FAINT));
        assert_eq!(t.cell(0, 1).unwrap().contents(), "Y");
    }

    #[test]
    fn decrqm_reports_tracked_modes() {
        let mut t = Term::new(2, 10);
        t.feed(b"\x1b[?2004$p");
        assert_eq!(t.take_responses(), b"\x1b[?2004;2$y");
        t.feed(b"\x1b[?2004h\x1b[?2004$p");
        assert_eq!(t.take_responses(), b"\x1b[?2004;1$y");
        // ?25 is inverted storage: cursor visible by default → "set".
        t.feed(b"\x1b[?25$p");
        assert_eq!(t.take_responses(), b"\x1b[?25;1$y");
        t.feed(b"\x1b[?9999$p");
        assert_eq!(t.take_responses(), b"\x1b[?9999;0$y");
        t.feed(b"\x1b[4$p");
        assert_eq!(t.take_responses(), b"\x1b[4;0$y");
    }

    #[test]
    fn prints_simple_text() {
        let mut t = Term::new(2, 10);
        t.feed(b"hi");
        assert_eq!(t.cell(0, 0).unwrap().contents(), "h");
        assert_eq!(t.cell(0, 1).unwrap().contents(), "i");
        assert_eq!(t.cursor(), (0, 2));
    }

    #[test]
    fn carriage_return_and_newline() {
        let mut t = Term::new(3, 5);
        t.feed(b"ab\r\nc");
        assert_eq!(t.cell(0, 0).unwrap().contents(), "a");
        assert_eq!(t.cell(0, 1).unwrap().contents(), "b");
        assert_eq!(t.cell(1, 0).unwrap().contents(), "c");
        assert_eq!(t.cursor(), (1, 1));
    }

    #[test]
    fn sgr_red_foreground() {
        let mut t = Term::new(1, 5);
        t.feed(b"\x1b[31mR");
        let cell = t.cell(0, 0).unwrap();
        assert_eq!(cell.contents(), "R");
        assert_eq!(cell.fg(), Color::Named(NamedColor::Red));
    }

    #[test]
    fn sgr_reset_after_red() {
        let mut t = Term::new(1, 5);
        t.feed(b"\x1b[31mA\x1b[0mB");
        assert_eq!(t.cell(0, 0).unwrap().fg(), Color::Named(NamedColor::Red));
        assert_eq!(t.cell(0, 1).unwrap().fg(), Color::Default);
    }

    #[test]
    fn cursor_position_csi_h() {
        let mut t = Term::new(5, 10);
        t.feed(b"\x1b[3;4H");
        assert_eq!(t.cursor(), (2, 3));
    }

    #[test]
    fn da1_query_gets_answered() {
        let mut t = Term::new(5, 10);
        t.feed(b"\x1b[c");
        let resp = t.take_responses();
        assert!(resp.starts_with(b"\x1b[?62"), "unexpected DA1: {:?}", resp);
        assert!(resp.ends_with(b"c"));
    }

    #[test]
    fn da2_query_gets_answered() {
        let mut t = Term::new(5, 10);
        t.feed(b"\x1b[>c");
        let resp = t.take_responses();
        assert!(resp.starts_with(b"\x1b[>"), "unexpected DA2: {:?}", resp);
    }

    #[test]
    fn dsr_cursor_position_reports_one_based() {
        let mut t = Term::new(20, 80);
        t.feed(b"\x1b[3;7H\x1b[6n");
        let resp = t.take_responses();
        assert_eq!(resp, b"\x1b[3;7R");
    }

    #[test]
    fn scroll_region_holds_rows_outside_the_region() {
        // 6-row terminal. Plant a marker at row 0 ("T") and row 5 ("B").
        // Define a scroll region covering rows 2..=5 (1-based) and pump
        // enough lines that the region has to scroll. T and B must stay
        // put — without DECSTBM support they'd get clobbered, which is
        // exactly the rendering bug LazyVim and emacs were hitting.
        let mut t = Term::new(6, 5);
        t.feed(b"\x1b[1;1HT");
        t.feed(b"\x1b[6;1HB");
        t.feed(b"\x1b[2;5r");
        t.feed(b"\x1b[2;1H"); // move inside the region before writing
        t.feed(b"line1\r\nline2\r\nline3\r\nline4\r\nline5\r\nline6");
        assert_eq!(t.cell(0, 0).unwrap().contents(), "T");
        assert_eq!(t.cell(5, 0).unwrap().contents(), "B");
        // The region itself must show the most recent lines that fit.
        assert_eq!(t.cell(4, 0).unwrap().contents(), "l");
    }

    #[test]
    fn reverse_index_scrolls_region_down_at_top() {
        let mut t = Term::new(5, 5);
        t.feed(b"\x1b[2;4r"); // region 0-based 1..=3
        t.feed(b"\x1b[2;1Hhi");
        // RI at the top of the region should scroll the region's content
        // down, leaving the top row blank and shifting "hi" to row 2.
        t.feed(b"\x1b[2;1H\x1bM");
        assert_eq!(t.cell(1, 0).unwrap().contents(), "");
        assert_eq!(t.cell(2, 0).unwrap().contents(), "h");
    }

    #[test]
    fn sgr_truecolor_colon_syntax_sets_rgb() {
        // ITU T.416 colon form — modern neovim/emacs/kitty/wezterm default.
        // The previous parser only handled the semicolon form, so colored
        // text from those apps fell back to the terminal default.
        let mut t = Term::new(1, 4);
        t.feed(b"\x1b[38:2:255:100:50mR");
        let cell = t.cell(0, 0).unwrap();
        assert_eq!(cell.fg(), Color::Rgb(255, 100, 50));
    }

    #[test]
    fn sgr_indexed_colon_syntax_sets_color() {
        let mut t = Term::new(1, 4);
        t.feed(b"\x1b[38:5:208mO");
        let cell = t.cell(0, 0).unwrap();
        assert_eq!(cell.fg(), Color::Indexed(208));
    }

    #[test]
    fn sgr_truecolor_colon_with_color_space_slot() {
        // 5-arg form: `38:2:<color-space>:R:G:B`. The color-space slot is
        // commonly empty (`38:2::R:G:B`), which vte reports as a zero param.
        let mut t = Term::new(1, 4);
        t.feed(b"\x1b[38:2:0:10:20:30mZ");
        let cell = t.cell(0, 0).unwrap();
        assert_eq!(cell.fg(), Color::Rgb(10, 20, 30));
    }

    #[test]
    fn sgr_basic_ansi_fg_each_color_distinct() {
        // Mirrors `echo -e "\033[31mR\033[32mG\033[33mY\033[34mB\033[35mM\033[36mC\033[0m"`.
        // Screenshot bug: every word came back red. This test pins each cell
        // to its own NamedColor so a regression can't silently re-collapse
        // them all to Red.
        let mut t = Term::new(1, 8);
        t.feed(b"\x1b[31mR\x1b[32mG\x1b[33mY\x1b[34mB\x1b[35mM\x1b[36mC\x1b[0m");
        assert_eq!(t.cell(0, 0).unwrap().fg(), Color::Named(NamedColor::Red));
        assert_eq!(t.cell(0, 1).unwrap().fg(), Color::Named(NamedColor::Green));
        assert_eq!(t.cell(0, 2).unwrap().fg(), Color::Named(NamedColor::Yellow));
        assert_eq!(t.cell(0, 3).unwrap().fg(), Color::Named(NamedColor::Blue));
        assert_eq!(
            t.cell(0, 4).unwrap().fg(),
            Color::Named(NamedColor::Magenta)
        );
        assert_eq!(t.cell(0, 5).unwrap().fg(), Color::Named(NamedColor::Cyan));
    }

    #[test]
    fn sgr_basic_ansi_fg_full_echo_line() {
        // Mirrors the FULL failing echo:
        //   echo -e "\033[31mRED  \033[32mGREEN  \033[33mYELLOW  \033[34mBLUE
        //            \033[35mMAGENTA  \033[36mCYAN  \033[0m"
        // Screenshot shows every word in red except a stray green at the
        // tail of YELLOW and MAGENTA. This test pins every visible cell to
        // its expected fg so the renderer never sees stale/leaked state.
        let mut t = Term::new(1, 50);
        t.feed(b"\x1b[31mRED  \x1b[32mGREEN  \x1b[33mYELLOW  \x1b[34mBLUE  \x1b[35mMAGENTA  \x1b[36mCYAN  \x1b[0m");
        let expect = [
            // RED, 2 trailing spaces
            (0, NamedColor::Red),
            (1, NamedColor::Red),
            (2, NamedColor::Red),
            (3, NamedColor::Red),
            (4, NamedColor::Red),
            // GREEN, 2 trailing spaces
            (5, NamedColor::Green),
            (6, NamedColor::Green),
            (7, NamedColor::Green),
            (8, NamedColor::Green),
            (9, NamedColor::Green),
            (10, NamedColor::Green),
            (11, NamedColor::Green),
            // YELLOW, 2 trailing spaces
            (12, NamedColor::Yellow),
            (13, NamedColor::Yellow),
            (14, NamedColor::Yellow),
            (15, NamedColor::Yellow),
            (16, NamedColor::Yellow),
            (17, NamedColor::Yellow),
            (18, NamedColor::Yellow),
            (19, NamedColor::Yellow),
            // BLUE, 2 trailing spaces
            (20, NamedColor::Blue),
            (21, NamedColor::Blue),
            (22, NamedColor::Blue),
            (23, NamedColor::Blue),
            (24, NamedColor::Blue),
            (25, NamedColor::Blue),
            // MAGENTA, 2 trailing spaces
            (26, NamedColor::Magenta),
            (27, NamedColor::Magenta),
            (28, NamedColor::Magenta),
            (29, NamedColor::Magenta),
            (30, NamedColor::Magenta),
            (31, NamedColor::Magenta),
            (32, NamedColor::Magenta),
            (33, NamedColor::Magenta),
            (34, NamedColor::Magenta),
            // CYAN, 2 trailing spaces
            (35, NamedColor::Cyan),
            (36, NamedColor::Cyan),
            (37, NamedColor::Cyan),
            (38, NamedColor::Cyan),
            (39, NamedColor::Cyan),
            (40, NamedColor::Cyan),
        ];
        for (col, want) in expect {
            let cell = t.cell(0, col as u16).unwrap();
            assert_eq!(
                cell.fg(),
                Color::Named(want),
                "col {col} text {:?} expected {want:?}",
                cell.contents()
            );
        }
    }

    #[test]
    fn sgr_underline_off_via_colon_zero() {
        // `4:0` is the modern "underline off" — neovim uses this to turn
        // off underline mid-line without sending the full `\x1b[24m`.
        let mut t = Term::new(1, 4);
        t.feed(b"\x1b[4mA\x1b[4:0mB");
        assert!(t.cell(0, 0).unwrap().underline());
        assert!(!t.cell(0, 1).unwrap().underline());
    }

    #[test]
    fn dec_special_graphics_translates_letters() {
        // Emacs / older neovim switch into DEC Special Graphics (`ESC ( 0`)
        // to draw window dividers and frame edges. 'q' → '─', 'x' → '│',
        // 'l' → '┌'. Without translation those came through as literal
        // letters and the splash screen rendered as garbage.
        let mut t = Term::new(2, 5);
        t.feed(b"\x1b(0lqqqk");
        assert_eq!(t.cell(0, 0).unwrap().contents(), "┌");
        assert_eq!(t.cell(0, 1).unwrap().contents(), "─");
        assert_eq!(t.cell(0, 4).unwrap().contents(), "┐");
        // Switching back to ASCII (`ESC ( B`) restores literal letters. The
        // cursor wrapped after the first batch so the next char lands on
        // the second row.
        t.feed(b"\x1b(Bjkl");
        assert_eq!(t.cell(1, 0).unwrap().contents(), "j");
    }

    #[test]
    fn decstbm_reset_with_no_args() {
        let mut t = Term::new(6, 5);
        t.feed(b"\x1b[2;4r");
        t.feed(b"\x1b[r"); // reset
        t.feed(b"\x1b[6;1HX");
        t.feed(b"\r\n");
        // After reset, region is full screen — \r\n at the bottom row
        // scrolls the whole grid and X moves up to row 4.
        assert_eq!(t.cell(4, 0).unwrap().contents(), "X");
    }

    #[test]
    fn osc_11_query_returns_bg_color() {
        let mut t = Term::new(5, 10);
        t.set_palette_colors([0xff, 0xaa, 0x00], [0x11, 0x22, 0x33], [0x80, 0x80, 0x80]);
        t.feed(b"\x1b]11;?\x1b\\");
        let resp = t.take_responses();
        let s = String::from_utf8_lossy(&resp);
        assert!(
            s.contains("11;rgb:1111/2222/3333"),
            "unexpected resp: {}",
            s
        );
    }

    #[test]
    fn dec_set_bracketed_paste() {
        let mut t = Term::new(1, 5);
        assert!(!t.bracketed_paste());
        t.feed(b"\x1b[?2004h");
        assert!(t.bracketed_paste());
        t.feed(b"\x1b[?2004l");
        assert!(!t.bracketed_paste());
    }

    #[test]
    fn cursor_hide_show() {
        let mut t = Term::new(1, 5);
        assert!(t.cursor_visible());
        t.feed(b"\x1b[?25l");
        assert!(!t.cursor_visible());
        t.feed(b"\x1b[?25h");
        assert!(t.cursor_visible());
    }

    #[test]
    fn mouse_sgr_mode() {
        let mut t = Term::new(1, 5);
        t.feed(b"\x1b[?1000h\x1b[?1006h");
        assert!(t.mouse_enabled());
        assert!(t.mouse_sgr());
    }

    #[test]
    fn alt_screen_swap_preserves_primary() {
        let mut t = Term::new(2, 5);
        t.feed(b"hi");
        t.feed(b"\x1b[?1049h");
        // Alt screen is blank.
        assert_eq!(t.cell(0, 0).unwrap().contents(), "");
        t.feed(b"\x1b[?1049l");
        // Back to primary.
        assert_eq!(t.cell(0, 0).unwrap().contents(), "h");
    }

    #[test]
    fn alt_screen_restores_cursor_position() {
        // DEC 1049 is DECSC + alt + clear. On exit the cursor must land back
        // where the shell left it before nvim took over — otherwise nvim
        // exits with the cursor at the bottom of the screen and the next
        // shell prompt redraws there, leaving a huge empty canvas above.
        let mut t = Term::new(20, 80);
        t.feed(b"hi");
        let (row_before, col_before) = t.cursor();
        t.feed(b"\x1b[?1049h");
        // Move cursor to the bottom-right corner inside the alt screen.
        t.feed(b"\x1b[20;80H");
        t.feed(b"\x1b[?1049l");
        assert_eq!(t.cursor(), (row_before, col_before));
    }

    #[test]
    fn erase_in_line_to_end() {
        let mut t = Term::new(1, 5);
        t.feed(b"hello");
        t.feed(b"\x1b[3G"); // cursor to col 3 (1-based)
        t.feed(b"\x1b[0K"); // erase to end
        assert_eq!(t.cell(0, 0).unwrap().contents(), "h");
        assert_eq!(t.cell(0, 1).unwrap().contents(), "e");
        assert_eq!(t.cell(0, 2).unwrap().contents(), "");
        assert_eq!(t.cell(0, 3).unwrap().contents(), "");
    }

    #[test]
    fn wide_char_marks_continuation() {
        let mut t = Term::new(1, 5);
        t.feed("中".as_bytes());
        assert!(t.cell(0, 0).unwrap().is_wide());
        assert!(t.cell(0, 1).unwrap().is_wide_continuation());
        assert_eq!(t.cursor(), (0, 2));
    }

    #[test]
    fn scrollback_records_lines_pushed_off_top() {
        let mut t = Term::new(3, 5);
        t.feed(b"a\n");
        t.feed(b"b\n");
        t.feed(b"c\n"); // cursor wraps to last row, next \n scrolls
        t.feed(b"d\n");
        t.feed(b"e\n");
        // We expect 'a' and 'b' to be in history.
        assert!(t.scrollback_len() >= 2);
    }

    #[test]
    fn decscusr_sets_bar_cursor() {
        use crate::CursorShape;
        let mut t = Term::new(2, 5);
        t.feed(b"\x1b[6 q"); // steady bar
        let s = t.cursor_style();
        assert_eq!(s.shape, CursorShape::Bar);
        assert!(!s.blink);
    }

    #[test]
    fn osc_2_sets_title() {
        let mut t = Term::new(2, 5);
        t.feed(b"\x1b]2;Hello\x07");
        assert_eq!(t.title(), "Hello");
    }

    #[test]
    fn bel_increments_counter() {
        let mut t = Term::new(1, 5);
        t.feed(b"a\x07b\x07\x07");
        assert_eq!(t.take_bells(), 3);
        assert_eq!(t.take_bells(), 0); // drained on take
    }

    #[test]
    fn scrollback_view_shows_history_on_top() {
        let mut t = Term::new(2, 3);
        t.feed(b"AAA\nBBB\nCCC\nDDD\n");
        // Scroll all the way back. The very first row "AAA" should now sit at
        // visible row 0 (oldest history).
        let max = t.scrollback_len();
        let n = t.scroll_history_up(max);
        assert_eq!(n, max);
        let mut top = String::new();
        for c in 0..3 {
            top.push_str(t.cell(0, c).unwrap().contents());
        }
        assert_eq!(top, "AAA");
    }

    #[test]
    fn abs_cell_reads_history_wherever_the_view_is() {
        let mut t = Term::new(2, 3);
        t.feed(b"AAA\r\nBBB\r\nCCC\r\nDDD");
        let (lo, hi) = t.abs_rows();
        assert_eq!(hi - lo, 3, "two history rows and the two-row screen");
        let line = |t: &Term, abs: u64| -> String {
            (0..3)
                .map(|c| t.abs_cell(abs, c).unwrap().contents().to_string())
                .collect()
        };
        let all = |t: &Term| (lo..=hi).map(|r| line(t, r)).collect::<Vec<_>>();
        assert_eq!(all(&t), ["AAA", "BBB", "CCC", "DDD"]);
        t.scroll_history_up(2);
        assert_eq!(
            all(&t),
            ["AAA", "BBB", "CCC", "DDD"],
            "scrolling moves nothing"
        );
        assert!(t.abs_cell(hi + 1, 0).is_none());
        // The alt screen has no history to reach.
        t.feed(b"\x1b[?1049h");
        let (alo, ahi) = t.abs_rows();
        assert_eq!(ahi - alo, 1);
        assert!(t.abs_cell(lo, 0).is_none());
    }

    #[test]
    fn save_and_restore_cursor_esc_78() {
        let mut t = Term::new(3, 5);
        t.feed(b"\x1b[2;3H"); // (1,2)
        t.feed(b"\x1b7"); // save
        t.feed(b"\x1b[1;1H"); // (0,0)
        t.feed(b"\x1b8"); // restore
        assert_eq!(t.cursor(), (1, 2));
    }

    #[test]
    fn kitty_apc_captured_around_normal_text() {
        // `vte 0.13`'s built-in dispatcher drops every byte inside an APC
        // (SOS/PM/APC) sequence, so without pre-filtering Kitty graphics
        // protocol transmissions would never reach ply. This test pins
        // the pre-filter: text before/after an APC reaches the grid, and
        // the APC payload is parsed + finalised into `pending_kitty_images`.
        let mut t = Term::new(2, 20);
        t.feed(b"a\x1b_Gi=7,f=100,a=T;AAA\x1b\\b");
        assert_eq!(t.cell(0, 0).unwrap().contents(), "a");
        assert_eq!(t.cell(0, 1).unwrap().contents(), "b");
        let imgs = std::mem::take(&mut t.state.pending_kitty_images);
        assert_eq!(imgs.len(), 1);
        assert_eq!(imgs[0].id, 7);
        assert_eq!(imgs[0].format, KittyFormat::Png);
        assert_eq!(imgs[0].action, b'T');
        assert_eq!(imgs[0].payload, b"AAA");
    }

    #[test]
    fn kitty_apc_chunks_reassemble_by_id() {
        // `m=1` means "more chunks follow", `m=0` is the last chunk.
        // Plyterm keys the in-flight buffer by `i=` and only emits once
        // the closing chunk arrives.
        let mut t = Term::new(1, 5);
        t.feed(b"\x1b_Gi=3,m=1;AAAA\x1b\\");
        t.feed(b"\x1b_Gi=3,m=1;BBBB\x1b\\");
        t.feed(b"\x1b_Gi=3,m=0;CCCC\x1b\\");
        let imgs = std::mem::take(&mut t.state.pending_kitty_images);
        assert_eq!(imgs.len(), 1);
        assert_eq!(imgs[0].payload, b"AAAABBBBCCCC");
    }

    #[test]
    fn apc_false_alarm_passes_esc_through_to_vte() {
        // `\e[` and `\e7` shouldn't be eaten by the APC filter. Verify by
        // checking that DECSC (`\e7`) still saves the cursor when it
        // arrives byte-by-byte.
        let mut t = Term::new(2, 5);
        t.feed(b"\x1b[1;2H");
        t.feed(b"\x1b7"); // save cursor
        t.feed(b"\x1b[1;5H");
        t.feed(b"\x1b8"); // restore
        assert_eq!(t.cursor(), (0, 1));
    }

    #[test]
    fn kitty_apc_captures_r_c_z_keys() {
        // Phase 4 added parsing for the protocol's display-size + z-order
        // keys. Verify they make it onto the emitted `KittyImage`.
        let mut t = Term::new(1, 5);
        t.feed(b"\x1b_Ga=T,c=8,r=4,z=2,i=7;DATA\x1b\\");
        let imgs = std::mem::take(&mut t.state.pending_kitty_images);
        assert_eq!(imgs.len(), 1);
        let img = &imgs[0];
        assert_eq!(img.cells_w, 8);
        assert_eq!(img.cells_h, 4);
        assert_eq!(img.z_index, 2);
        assert_eq!(img.id, 7);
    }

    #[test]
    fn ratatui_image_probe_yields_kitty_capability() {
        // ratatui-image (used by kludge for its file-preview pane)
        // sends this exact cascade and expects to parse Kitty + Sixel
        // + cell-size + DSR responses back. If `_Gi=31;OK\e\` isn't in
        // the answer, kludge falls through to ProtocolType::Halfblocks
        // and renders "image preview not supported".
        let mut t = Term::new(24, 80);
        t.feed(b"\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\\x1b[c\x1b[16t\x1b[5n");
        let resp = t.take_responses();
        let s = std::str::from_utf8(&resp).expect("utf8");
        assert!(
            s.contains("\x1b_Gi=31;OK\x1b\\"),
            "no kitty OK in response: {s:?}"
        );
        assert!(s.contains("\x1b[?62;4"), "no DA1 sixel cap: {s:?}");
        assert!(
            s.ends_with("\x1b[0n") || s.contains("\x1b[0n"),
            "no DSR 5 reply: {s:?}"
        );
    }

    #[test]
    fn xtversion_query_responds_as_ghostty() {
        // yazi probes for inline-graphics support by sending `\e[>q`
        // and parsing the response. Without an answer it falls back
        // to "no graphics" regardless of env vars. We claim to be
        // ghostty so its Kitty-graphics adapter activates.
        let mut t = Term::new(1, 10);
        t.feed(b"\x1b[>q");
        let resp = t.take_responses();
        let s = std::str::from_utf8(&resp).expect("utf8 xtversion response");
        assert!(s.starts_with("\x1bP>|"), "missing DCS header: {s:?}");
        assert!(s.contains("ghostty"), "no ghostty name in response: {s:?}");
        assert!(s.ends_with("\x1b\\"), "missing ST terminator: {s:?}");
    }

    #[test]
    fn kitty_apc_delete_emits_without_chunking() {
        // `a=d` carries no payload — it should land on
        // `pending_kitty_images` immediately, even without an `m=0` close.
        let mut t = Term::new(1, 5);
        t.feed(b"\x1b_Ga=d,d=I,i=42;\x1b\\");
        let imgs = std::mem::take(&mut t.state.pending_kitty_images);
        assert_eq!(imgs.len(), 1);
        assert_eq!(imgs[0].action, b'd');
        assert_eq!(imgs[0].delete_spec, b'I');
        assert_eq!(imgs[0].id, 42);
    }

    #[test]
    fn kitty_apc_captures_xy_offsets_and_placement_id() {
        // Phase 5: sub-cell pixel offsets + placement-id parsing.
        let mut t = Term::new(1, 5);
        t.feed(b"\x1b_Ga=T,X=12,Y=24,p=9,i=4;DATA\x1b\\");
        let imgs = std::mem::take(&mut t.state.pending_kitty_images);
        assert_eq!(imgs.len(), 1);
        let img = &imgs[0];
        assert_eq!(img.offset_x, 12);
        assert_eq!(img.offset_y, 24);
        assert_eq!(img.placement_id, 9);
        assert_eq!(img.id, 4);
    }

    #[test]
    fn kitty_apc_query_responds_ok_on_pty() {
        // `a=q` must produce a Kitty-protocol OK response back through
        // pending_response (which the GUI ships back to the PTY master).
        let mut t = Term::new(1, 5);
        t.feed(b"\x1b_Ga=q,i=17;DATA\x1b\\");
        // No image gets emitted from a query.
        assert!(t.state.pending_kitty_images.is_empty());
        let resp = t.take_responses();
        let s = std::str::from_utf8(&resp).expect("utf8 response");
        assert!(s.contains("OK"), "no OK in {s:?}");
        assert!(s.contains("i=17"), "id missing in {s:?}");
    }

    #[test]
    fn kitty_apc_place_action_carries_coords() {
        // `a=p` is a placement-only message — no payload, but cells_w,
        // cells_h, X/Y, z all need to land on the emitted KittyImage so
        // the GUI can move a previously-transmitted image.
        let mut t = Term::new(10, 20);
        t.feed(b"\x1b[3;5H"); // move cursor to (col 4, row 2)
        t.feed(b"\x1b_Ga=p,i=11,c=4,r=2,z=3,X=1,Y=2;\x1b\\");
        let imgs = std::mem::take(&mut t.state.pending_kitty_images);
        assert_eq!(imgs.len(), 1);
        let img = &imgs[0];
        assert_eq!(img.action, b'p');
        assert_eq!(img.id, 11);
        assert_eq!(img.cells_w, 4);
        assert_eq!(img.cells_h, 2);
        assert_eq!(img.z_index, 3);
        assert_eq!(img.offset_x, 1);
        assert_eq!(img.offset_y, 2);
        assert_eq!(img.place_row, 2);
        assert_eq!(img.place_col, 4);
    }

    #[test]
    fn kitty_apc_transmit_then_place() {
        // Send a=t (transmit only) followed by a=p (place by id). Both
        // should emit KittyImages with the right actions.
        let mut t = Term::new(1, 5);
        t.feed(b"\x1b_Ga=t,f=32,s=2,v=2,i=5;AAAA\x1b\\");
        let imgs = std::mem::take(&mut t.state.pending_kitty_images);
        assert_eq!(imgs.len(), 1);
        assert_eq!(imgs[0].action, b't');
        assert_eq!(imgs[0].id, 5);

        t.feed(b"\x1b_Ga=p,i=5,c=8,r=2;\x1b\\");
        let imgs = std::mem::take(&mut t.state.pending_kitty_images);
        assert_eq!(imgs.len(), 1);
        assert_eq!(imgs[0].action, b'p');
        assert_eq!(imgs[0].id, 5);
        assert_eq!(imgs[0].cells_w, 8);
        assert_eq!(imgs[0].cells_h, 2);
    }

    #[test]
    fn apc_terminated_by_single_byte_st() {
        // The other valid APC terminator is the single-byte 0x9c (ST).
        let mut t = Term::new(1, 5);
        t.feed(b"x\x1b_Ga=t;BBB\x9cy");
        assert_eq!(t.cell(0, 0).unwrap().contents(), "x");
        assert_eq!(t.cell(0, 1).unwrap().contents(), "y");
        let imgs = std::mem::take(&mut t.state.pending_kitty_images);
        assert_eq!(imgs.len(), 1);
        assert_eq!(imgs[0].action, b't');
        assert_eq!(imgs[0].payload, b"BBB");
    }

    /// The parser's cost on the two paths typing and output take: bulk
    /// coloured output (a build log, `ls --color`) in MB/s, and one
    /// echoed keystroke at a coloured prompt per feed, the way a shell
    /// echoes as you type. Plus `dump_state` of a full screen with 2 000
    /// rows of history, what every attach and resync costs. Best of five.
    /// `cargo test -p ply-term --release feed_cost -- --ignored --nocapture`
    #[test]
    #[ignore = "timing; run by hand"]
    fn feed_cost() {
        let best = |f: &mut dyn FnMut()| {
            let mut best = std::time::Duration::MAX;
            for _ in 0..5 {
                let t = std::time::Instant::now();
                f();
                best = best.min(t.elapsed());
            }
            best
        };
        // ~8 MiB of 100-column lines, each with a few SGR runs.
        let mut bulk = Vec::new();
        let mut i = 0u32;
        while bulk.len() < 8 << 20 {
            bulk.extend_from_slice(
                format!(
                    "\x1b[32m{i:>8}\x1b[0m \x1b[1;34msrc/module_{i}.rs\x1b[0m: compiling \
                     some ordinary output text that fills the line {i}\r\n"
                )
                .as_bytes(),
            );
            i += 1;
        }
        let bulk_t = best(&mut || {
            let mut t = Term::new(50, 200);
            t.feed(&bulk);
        });
        let mbps = bulk.len() as f64 / (1 << 20) as f64 / bulk_t.as_secs_f64();
        // 20 000 keystroke echoes: one char, a colour change and an
        // erase-to-end the way zsh-syntax-highlighting repaints.
        let keys: Vec<Vec<u8>> = (0..20_000u32)
            .map(|k| {
                format!("\x1b[32m{}\x1b[0m\x1b[K", (b'a' + (k % 26) as u8) as char).into_bytes()
            })
            .collect();
        let echo_t = best(&mut || {
            let mut t = Term::new(50, 200);
            t.feed(b"\x1b[1;35m~/src/project\x1b[0m main \x1b[33m%\x1b[0m ");
            for (n, k) in keys.iter().enumerate() {
                if n % 150 == 0 {
                    t.feed(b"\r\n% ");
                }
                t.feed(k);
            }
        });
        let per_key = echo_t / keys.len() as u32;
        let mut full = Term::new(50, 200);
        full.feed(&bulk[..bulk.len().min(4 << 20)]);
        let dump_t = best(&mut || {
            let _ = full.dump_state();
        });
        println!(
            "feed_cost: bulk {:.1} MB/s ({} bytes in {bulk_t:?}), keystroke echo {per_key:?} \
             per feed, dump_state (2000 history rows + 50x200) {dump_t:?}",
            mbps,
            bulk.len()
        );
    }
}
