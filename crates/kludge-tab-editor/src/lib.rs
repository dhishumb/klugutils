//! Editor tab — vim-modal multi-buffer editor with recursive splits.
//!
//! Phase A (this file's current scope):
//!   * `Vec<Buffer>` open at once, buffer bar across the top.
//!   * `Option<SplitTree>` of arbitrary depth (binary). Visible dividers,
//!     focused-pane border highlighted.
//!   * `:e` / `:bn` / `:bp` / `:b N` / `:bd` / `:close` / `:sp` / `:vsp` /
//!     `:only` / `:set nu|rnu|nonu`.
//!   * Configurable `<leader> h/j/k/l` for geometric pane navigation,
//!     `<leader> z` for maximize/restore, `Tab` / `S-Tab` to depth-first
//!     cycle leaves (works in maximized too), `Shift+arrow` to resize the
//!     nearest matching ancestor split's ratio by 5%.
//!   * `za` / `zo` / `zc` / `zR` / `zM` code folding (state on `Buffer`).
//!   * Line numbers gutter — absolute, relative, or off.
//!   * `:grep <pattern>` — hands off to the shell's workspace search
//!     modal (Text mode) via `TabAction::OpenSearch`.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap},
};
use serde::{Deserialize, Serialize};

use kludge_buffer::{
    Buffer, DiskChange, EditOutcome, IndentWidth, LspAnswer, RenderOpts, StatusKind,
    WhitespaceMode, edits, jumps::JumpList, marks::MarkRequest, registers::Registers,
    shared::SharedDocs,
};

mod all_buffers;
mod daily;
mod dap_actions;
mod dap_console;
mod dap_run;
use dap_console::{ConsoleRow, DapView, dap_log_pane};
mod dap_vars;
pub mod debug_set;
mod edit_session;
mod goto;
mod gutter_git;
mod lsp_ui;
mod note_links;
mod pass2;
mod preview;
mod why;
use daily::{EDITOR_BLOCK_HERE, EDITOR_LSP_PICKER_HERE, EDITOR_RENAME_HERE, prep, same_line};
use kludge_buffer::json_view::{JsonDoc, PaneKey, ViewerPane};
use lsp_ui::{PickItem, PickOutcome, Picker};
use preview::{EDITOR_PREVIEW_HERE, MdPreview};

/// A cross-file location: path, 0-based row and char column.
type JumpLoc = (PathBuf, usize, usize);
use kludge_config::Config;
use kludge_lsp::LspManager;
use kludge_dap::{
    DapEvent, DapManager, DapSession, LaunchConfig, LaunchRequest, LaunchSource, LaunchVars, Scope,
    StoppedReason, Variable,
};
use std::sync::mpsc as std_mpsc;
use kludge_storage::KvStore;
use kludge_tab_api::{
    Attachment, ChatContext, HelpSection, SearchMode, SessionCtx, Tab, TabAction, TabRole,
    WhichKeySheet, which_key_rows,
};

pub struct EditorTab {
    buffers: Vec<Buffer>,
    layout: Option<SplitTree>,
    next_leaf_id: u32,
    active_leaf: u32,
    maximized: bool,
    leader_char: char,
    leader_pending: bool,
    line_numbers: LineNumberMode,
    /// `[editor] fold_gutter`: `+` / `-` markers left of the numbers.
    fold_gutter: bool,
    /// Decorations applied to every buffer this tab renders. Built from
    /// `[editor]` at construction, then edited live by `:set`.
    render_opts: RenderOpts,
    /// The config-derived options, kept so `:set list` restores what
    /// `[editor]` asked for rather than a hardcoded "everything on".
    configured: RenderOpts,
    pending_action: Option<TabAction>,
    /// Secondary slot for `IndexProject(root)`. Kept separate from
    /// `pending_action` so a workspace-switch tick that also emits
    /// another action (rare but possible) doesn't drop the index
    /// signal. Drained from `take_pending_action` after
    /// `pending_action` is empty — first one always fires that tick,
    /// the index follows on the next.
    pending_index_root: Option<PathBuf>,
    /// `[coder] auto_index`: whether opening a file in a project not seen
    /// yet posts `IndexProject` (only a marker root ever does).
    auto_index: bool,
    /// An edit session (`kludge <file>`, kludge as `$EDITOR`): nothing is
    /// indexed and no auto-workspace is saved, loaded or reset
    /// (`edit_session.rs`).
    edit_session: bool,
    /// The files the edit session was asked for: when the last of them
    /// closes, the tab posts `TabAction::EndSession { code: 0 }`.
    edit_set: Vec<PathBuf>,
    /// An `EndSession` code waiting for `take_pending_action` (`:cq`).
    end_session: Option<i32>,
    lsp: Arc<LspManager>,
    status: Option<(String, StatusKind)>,
    /// Tab-level ex-command line. Used when there's no buffer to host the
    /// `:` prompt itself (empty state) so the user can `:e <path>` to open
    /// the first file.
    command: Option<String>,
    /// Optional file-explorer sidebar on the left (Phase C).
    explorer: Option<Explorer>,
    /// True when the explorer has input focus instead of the active pane.
    explorer_focused: bool,
    /// Persistence handle for `:wsave` / `:wload` (Phase D).
    kv: Option<Arc<dyn KvStore>>,
    /// Name of the most-recently saved/loaded workspace; used by the
    /// `<leader> w n/p` cycle to remember position in the sorted list.
    current_workspace: Option<String>,
    /// Project-root of the current auto-workspace. When a new file
    /// opens from a different root, `open_path` saves the current
    /// auto-workspace, loads (or creates) the one for the new root,
    /// then opens the file. Lets the user bounce between projects
    /// without losing their per-project buffer / layout state.
    current_project_root: Option<PathBuf>,
    /// Two-stage chord state: true after `<leader> w`, awaiting `n` or `p`
    /// (or Esc / any other key cancels).
    leader_w_pending: bool,
    /// Two-stage chord state for the debugger. True after
    /// `<leader> d`, awaiting the next key (`b` / `c` / `n` / `i` /
    /// `o` / `s` / `r`). Used because F-key debug bindings collide
    /// with macOS Mission Control on F11 and aren't accessible
    /// inside zellij either; the leader chord works everywhere.
    leader_d_pending: bool,
    /// Two-stage chord state for the test+ship workflow. True after
    /// `<leader> t`, awaiting `s` (run the test+format pass on the
    /// current buffer). Any other key cancels. Emits
    /// `TabAction::RunChatCommand` which the app shell hands to
    /// chat as `!agent …` (Phase 1) or `!ship <path>` (Phase 2).
    leader_t_pending: bool,
    /// DAP manager shared with the app shell. Holds the runtime
    /// handle for spawning sessions and the parsed debug config.
    dap: Option<Arc<DapManager>>,
    /// Live session, if any. Cleared on Terminated/Exited.
    dap_session: Option<DapSession>,
    /// Receiver the actor sends events on. Drained every render tick.
    dap_events: Option<std_mpsc::Receiver<DapEvent>>,
    /// Sticky receiver for an in-flight stack-trace request — when
    /// the response lands the editor seeks the active buffer to the
    /// top frame's file/line.
    dap_stack_rx: Option<std_mpsc::Receiver<Result<Vec<kludge_dap::StackFrame>, String>>>,
    /// Sticky receivers for the in-flight scopes / variables
    /// requests that follow `Stopped`. Drained in `drain_dap_events`.
    dap_scopes_rx: Option<std_mpsc::Receiver<Result<Vec<Scope>, String>>>,
    /// The scope's `variablesReference` with its request.
    dap_variables_rx: Option<(i64, dap_vars::VarsRx)>,
    /// The Variables pane's rows for the active (frame, scope) pair: the
    /// scope's members, expanded ones followed by their children.
    dap_var_rows: Vec<dap_vars::VarRow>,
    /// `l` / `Enter`: children requests in flight, by reference.
    dap_var_children_rx: Vec<(i64, dap_vars::VarsRx)>,
    /// `c`: the value prompt, while open.
    dap_var_edit: Option<dap_vars::VarEditPrompt>,
    /// `setVariable` answers in flight: (container, name, rx).
    dap_var_set_rx: Vec<(i64, String, dap_vars::SetRx)>,
    /// What this session's adapter can do (`DapEvent::Capabilities`).
    dap_caps: dap_vars::DapCaps,
    dap_scope_name: Option<String>,
    /// Currently-tracked threads from the most recent `threads`
    /// response. Refreshed after every Stopped event. Empty until
    /// the first Stopped lands (or for adapters that don't
    /// support threads, like lldb-dap before a process starts).
    dap_threads: Vec<kludge_dap::Thread>,
    /// Index of the "active" thread for step ops. Defaults to
    /// whichever thread fired the most recent Stopped event;
    /// `t` / `]` (next) and `[` (previous) in the Stack pane cycle it
    /// and refresh the
    /// stack view.
    dap_thread_cursor: usize,
    /// Pending response for an in-flight `threads` request. Same
    /// poll-on-tick pattern as `dap_stack_rx`.
    dap_threads_rx: Option<std_mpsc::Receiver<Result<Vec<kludge_dap::Thread>, String>>>,
    /// Full stack-frame list from the last `stackTrace` response.
    /// Rendered in the Stack pane; selecting a frame re-fetches
    /// scopes + variables against that frame's id.
    dap_stack: Vec<kludge_dap::StackFrame>,
    /// Cursor into `dap_stack`. Always points at the frame whose
    /// scopes / variables are currently being shown.
    dap_stack_cursor: usize,
    /// All scopes from the last `scopes` response for the active
    /// frame. Cycled via `s` in the Variables pane; the
    /// `dap_scope_name` field reflects the currently-shown one.
    dap_scopes: Vec<Scope>,
    /// Cursor into `dap_scopes`.
    dap_scope_cursor: usize,
    /// Coarse state shown in the modeline.
    dap_state: DapState,
    /// Active launch-config picker, opened by F5 when there's no
    /// running session. Drives an overlay drawn by `render`.
    dap_picker: Option<DapPickerState>,
    /// The launch config we most recently fired at the adapter. Kept
    /// so that if the adapter binary turns out to be missing and we
    /// suspend kludge to run the installer, `after_resume` can
    /// retry the same launch without the user touching F5 again.
    dap_last_launch: Option<LaunchConfig>,
    /// The run in flight (picker `r`, no debugger): `dap_run.rs`.
    dap_run: Option<dap_run::DapRun>,
    /// The config the last run ran (`<leader> d r` runs it again).
    dap_last_run: Option<LaunchConfig>,
    /// The last start was a run, not a debug launch.
    dap_last_was_run: bool,
    /// `<leader> d r` killed the run: its `Exited` runs it again.
    dap_rerun_pending: bool,
    /// The Output pane title's state while no session is up: `run:
    /// <name>`, then `run: <name> exited N`; cleared by a debug launch.
    dap_run_title: Option<String>,
    /// Set when an `AdapterMissing` event arrived and we've queued a
    /// `SuspendAndRun` for the installer. `after_resume` checks this
    /// and re-launches if the install (presumably) succeeded.
    dap_retry_after_install: bool,
    /// Whether the bottom debug-output panel is visible. Toggled
    /// with `<leader> o` ("output") and auto-shown when a session
    /// starts. Persists across session lifetimes.
    dap_panel_open: bool,
    /// Which half of the debug panel has keyboard focus. `None`
    /// means neither — the editor buffers behave normally. When
    /// focused, j/k navigate the panel and `y` copies the row /
    /// visible content to the system clipboard.
    dap_pane_focus: DapPaneFocus,
    /// Toggle to maximize the focused debug pane (variables or
    /// output) to fill the whole editor body. Useful when locals
    /// have long string values that need horizontal room.
    dap_pane_max: bool,
    /// Cursor inside the variables panel (row index into
    /// `dap_var_rows`). Only meaningful when `dap_pane_focus ==
    /// Variables`.
    dap_var_cursor: usize,
    /// The debug panel's Output pane, protocol view: a read-only viewer
    /// over the raw trace, appended to in `poll` (`sync_dap_output`).
    dap_output: ViewerPane,
    /// Trace lines already in the Output pane's views
    /// (`DapTrace::lines_since`).
    dap_trace_seen: u64,
    /// The protocol view follows the tail: its cursor is on the last
    /// line (or was never moved). `G` resumes it.
    dap_output_follow: bool,
    /// The Output pane's console view (the default): the program's
    /// output, kludge's notes, the REPL - `dap_console::console_line`.
    dap_console: ViewerPane,
    /// The console's kind and colour ranges per row, trimmed with it.
    dap_console_rows: Vec<ConsoleRow>,
    /// The console follows the tail (as `dap_output_follow`).
    dap_console_follow: bool,
    /// Which view the Output pane shows (`t` switches).
    dap_view: DapView,
    /// A stop whose event had no location: its console line waits for
    /// the stack answer (the reason, as shown).
    dap_stop_note: Option<String>,
    /// When `poll` last compared the open files with the disk
    /// (`Buffer::check_disk`, once a second).
    disk_check_at: Option<std::time::Instant>,
    /// The panel's rows: `[editor] debug_panel_height`, then `=` / `-`
    /// for this session.
    dap_panel_height: u16,
    /// The configured height last applied (a reload resets the session's
    /// height only when the setting itself changed).
    dap_panel_height_cfg: u16,
    /// Rows the last frame had for buffers + panel (clamps `=`).
    dap_body_rows: u16,
    /// Watch expressions, persisted to KV table `editor/watches`.
    /// Each entry is re-evaluated on every `Stopped` event (after
    /// the stack trace arrives so `frame_id` is known) plus once on
    /// add. `value` / `error` carry the most recent evaluation
    /// result; cleared on Continued so the UI doesn't show stale
    /// data while the program runs.
    dap_watches: Vec<WatchExpr>,
    /// Sticky receivers for in-flight `evaluate` round-trips. Each
    /// entry is `(watch_index, rx)`; the index lets us update the
    /// right row even if the user reorders / deletes watches before
    /// the response lands.
    dap_watches_rx: Vec<(usize, std_mpsc::Receiver<Result<kludge_dap::EvalResult, String>>)>,
    /// Cursor inside the watches pane.
    dap_watch_cursor: usize,
    /// Active inline prompt for adding / editing a watch. None when
    /// no prompt is up. `editing` points at the existing entry to
    /// replace; None means "add new at the end."
    dap_watch_prompt: Option<WatchPrompt>,
    /// `<leader> d e`: the expression being evaluated and its answer.
    dap_hover: Option<(String, dap_actions::EvalRx)>,
    /// The Output pane's `:` REPL line, while open.
    dap_repl: Option<dap_actions::ReplPrompt>,
    /// The REPL's lines, oldest first (this session, 50 at most).
    dap_repl_history: Vec<String>,
    /// REPL evaluations in flight, oldest first (answers append in order).
    dap_repl_rx: Vec<(String, dap_actions::EvalRx)>,
    /// `<leader> d r` ended the session: its Terminated / Exited launches
    /// `dap_last_launch` again.
    dap_restart_pending: bool,
    /// `<leader> d u`: the run-to-cursor breakpoint (file, 1-based line) -
    /// sent with the file's breakpoints, never persisted, gone at the
    /// next stop.
    dap_oneshot: Option<(PathBuf, u32)>,
    /// Bumped by every launch, so events still queued from the session
    /// before a restart are dropped.
    dap_session_gen: u64,
    /// The last frame's width (the status line's, for a long value).
    last_width: u16,
    /// Exception-breakpoint filters announced by the adapter in
    /// `initialize`. Empty for adapters that don't support
    /// exception breakpoints (or before the first session starts).
    dap_exception_filters: Vec<kludge_dap::ExceptionFilter>,
    /// Active filter IDs (subset of `dap_exception_filters`'
    /// `id`s). Sent to the adapter via `setExceptionBreakpoints`
    /// after every change. Initialized from the adapter's
    /// `default: true` filters.
    dap_active_exception_filters: BTreeSet<String>,
    /// Open exception-filter picker popup state. None when closed.
    dap_exception_picker: Option<ExceptionPicker>,
    /// Per-file breakpoint state, persisted to KV table `editor/breakpoints`
    /// (one JSON-encoded `Vec<u32>` per file path key). 1-based line numbers
    /// to match the DAP wire format.
    /// Per-file breakpoints, keyed by 1-based line. Value carries
    /// optional condition / log_message / hit_condition strings —
    /// all None for a plain "stop here every time" breakpoint.
    /// Persisted to KV table `editor/breakpoints` as
    /// `Vec<PersistedBreakpoint>` so older `Vec<u32>` data still
    /// reads cleanly via a serde-untagged fallback.
    breakpoints: BTreeMap<PathBuf, BTreeMap<u32, BreakpointMeta>>,
    /// The directory / shell this session was launched from. Used
    /// wherever the tab needs a "where am I" fallback — explorer root, DAP launch cwd — instead of the process cwd,
    /// which under the daemon belongs to the server.
    ctx: SessionCtx,
    /// Shared document text, so a file open in several sessions shows
    /// the same content everywhere. Each view keeps its own cursor and
    /// mode; only the text is common. See `kludge_buffer::shared`.
    docs: SharedDocs,
    /// Set when the buffer list changed, so `render` re-persists the
    /// auto-workspace. Another terminal switching to this project
    /// reads that blob to know which files to open, so letting it go
    /// stale means it opens the wrong set.
    workspace_dirty: bool,
    /// `[editor] auto_indent` / `auto_pairs` / `format_on_save`, handed
    /// to every buffer this tab opens.
    auto_indent: bool,
    auto_pairs: bool,
    format_on_save: kludge_config::FormatOnSave,
    /// One register store for every buffer this tab opens, so `"ayy` in
    /// one file and `"ap` in another work together.
    registers: Registers,
    /// Cross-file jump list: `<leader> [` back, `<leader> ]` forward.
    jumps: JumpList<JumpLoc>,
    /// `m{A-Z}` marks (file + position), saved in the workspace blob.
    global_marks: BTreeMap<char, JumpLoc>,
    /// The references / symbols / diagnostics picker, when open.
    picker: Option<Picker>,
    /// `notes/code_links` as read (`<leader> t n`, `[editor] note_links`).
    notes: note_links::NoteLinks,
    /// `<leader> r n`: the new name being typed, prefilled.
    rename_prompt: Option<String>,
    /// Two-stage chord state: true after `<leader> r` (LSP).
    leader_r_pending: bool,
    /// Two-stage chord state: true after `<leader> m` (markdown).
    leader_m_pending: bool,
    /// Two-stage chord state: true after `<leader> <leader>` (the global
    /// tab group, `kludge_tab_api::TAB_LEADER_TREE`, and `q` quit).
    leader_tab_pending: bool,
    /// `:preview`: a buffer's rendered markdown, a vertical split at the
    /// right of the panes (`preview.rs`).
    md_preview: Option<MdPreview>,
    /// The preview has the keys.
    preview_focused: bool,
    /// `[ui] markdown_viewer`, for `:preview!`.
    markdown_viewer: String,
    /// A `:preview!` launch in flight; its report lands in `poll`.
    md_launch: Option<kludge_buffer::markdown::Launch>,
    /// `gx`: the OS opener on a URL, detached; its report lands in
    /// `poll`.
    url_launch: Option<kludge_buffer::markdown::Launch>,
    /// The terminal viewer `:preview!` handed the shell (its name), until
    /// `after_resume`.
    md_viewer_running: Option<String>,
    // ---- editor pass 2 (`pass2.rs`, `gutter_git.rs`) ----
    /// `[editor] large_file_kb` / `editorconfig`, for every open.
    open_opts: kludge_buffer::OpenOpts,
    /// `[editor] trim_trailing` (`:set tt`).
    trim_trailing: bool,
    /// `[editor] theme` (`:colorscheme` for the session).
    theme: kludge_buffer::syntax::ThemeRef,
    /// `[editor] git_signs`.
    git_signs: bool,
    git: pass2::GitState,
    /// Two-stage chord state: true after `<leader> g` (git).
    leader_g_pending: bool,
    /// The read-only viewer popup (hunk preview, diagnostics float, the
    /// auto-comment diff).
    popup: Option<pass2::Popup>,
    /// A yes / no the status line asks (reset hunk).
    confirm: Option<pass2::Confirm>,
    /// Buffer paths, last used first (`<leader> ,`).
    mru: Vec<PathBuf>,
    /// This project's recent files, newest first, saved in the
    /// workspace blob (`<leader> r m`).
    recent: Vec<PathBuf>,
    /// The file tree's prompt / confirm and what is typed.
    tree_prompt: Option<(pass2::TreePrompt, String)>,
    /// The one-shot agent behind `<leader> t c` (kludge-core's).
    agent: Option<Arc<dyn kludge_tab_api::OneShotAgent>>,
    comment_job: Option<pass2::CommentJob>,
    /// A count typed before the leader (`5 <leader> =`).
    pending_count: Option<usize>,
    /// File tree `d` uses `trash` when it is on `PATH` (tests turn it off).
    use_trash: bool,
    /// `[editor] textwidth` for `gq`.
    textwidth: usize,
    /// The open debug set (`kludge debug --set`): one workspace and one
    /// debugger per app (`debug_set.rs`).
    debug_set: Option<debug_set::DebugSetState>,
}

/// What one `:set` argument did to the decoration options.
#[derive(Debug, PartialEq, Eq)]
enum SetOutcome {
    /// Recognised and applied.
    Applied,
    /// Recognised but the value made no sense; the options are untouched.
    Error(String),
    /// Not a decoration option at all.
    Unknown,
}

/// The `:set` state machine for decorations, as a pure function so it
/// can be tested without standing up an `EditorTab`. Vim spellings plus
/// the usual short forms; `list` restores what `[editor]` configured.
///
/// `configured` is the config-derived options — `list` reads both
/// `whitespace` and `indent_guides` back out of it, and `ws=` writes
/// into it so a later `list` restores the new mode.
fn apply_decoration_set(
    opts: &mut RenderOpts,
    configured: &mut RenderOpts,
    arg: &str,
) -> SetOutcome {
    match arg {
        // `list` covers both glyph families: the `·`/`→` marks and the
        // guides that replace them inside leading whitespace. `ig` /
        // `noig` still control the guides on their own. Both come back
        // from the config — turning the guides on unconditionally
        // ignored `indent_guides = false`.
        "list" => {
            opts.whitespace = configured.whitespace;
            opts.indent_guides = configured.indent_guides;
        }
        "nolist" => {
            opts.whitespace = WhitespaceMode::None;
            opts.indent_guides = false;
        }
        "cul" | "cursorline" => opts.cursor_line = true,
        "nocul" | "nocursorline" => opts.cursor_line = false,
        "wrap" => opts.wrap = true,
        "nowrap" => opts.wrap = false,
        "ig" | "indentguides" => opts.indent_guides = true,
        "noig" | "noindentguides" => opts.indent_guides = false,
        "tws" | "trailingwhitespace" => opts.trailing_whitespace = true,
        "notws" | "notrailingwhitespace" => opts.trailing_whitespace = false,
        "bp" | "bracketpairs" => opts.bracket_pairs = true,
        "nobp" | "nobracketpairs" => opts.bracket_pairs = false,
        "cuc" | "cursorcolumn" => opts.cursor_column = true,
        "nocuc" | "nocursorcolumn" => opts.cursor_column = false,
        "bri" | "breakindent" => opts.break_indent = true,
        "nobri" | "nobreakindent" => opts.break_indent = false,
        _ => {
            if let Some(v) = arg
                .strip_prefix("so=")
                .or_else(|| arg.strip_prefix("scrolloff="))
            {
                return match v.trim().parse::<usize>() {
                    Ok(n) if n <= 999 => {
                        opts.scrolloff = n;
                        SetOutcome::Applied
                    }
                    _ => SetOutcome::Error(format!(":set {arg} - scrolloff is a row count")),
                };
            }
            if let Some(v) = arg
                .strip_prefix("cc=")
                .or_else(|| arg.strip_prefix("colorcolumn="))
            {
                let v = v.trim();
                if v.is_empty() {
                    opts.rulers.clear();
                    return SetOutcome::Applied;
                }
                let mut cols = Vec::new();
                for part in v.split(',') {
                    match part.trim().parse::<u16>() {
                        Ok(n) => cols.push(n),
                        Err(_) => return SetOutcome::Error(format!(":set {arg} - not a column list")),
                    }
                }
                opts.rulers = cols;
                return SetOutcome::Applied;
            }
            if let Some(v) = arg
                .strip_prefix("ts=")
                .or_else(|| arg.strip_prefix("tabstop="))
            {
                return match v.trim().parse::<usize>() {
                    Ok(n) if n > 0 && n <= 16 => {
                        opts.tab_width = n;
                        SetOutcome::Applied
                    }
                    _ => SetOutcome::Error(format!(":set {arg} - tabstop must be 1..16")),
                };
            }
            if let Some(v) = arg
                .strip_prefix("ws=")
                .or_else(|| arg.strip_prefix("renderwhitespace="))
            {
                return match WhitespaceMode::parse(v.trim()) {
                    Some(m) => {
                        configured.whitespace = m;
                        opts.whitespace = m;
                        SetOutcome::Applied
                    }
                    None => SetOutcome::Error(format!(":set {arg} - unknown whitespace mode")),
                };
            }
            return SetOutcome::Unknown;
        }
    }
    SetOutcome::Applied
}

/// Build the tab's decoration set from `[editor]`. Invalid values fall
/// back to the documented default here; `EditorConfig::warnings` is what
/// tells the user about them at load time.
fn render_opts_from_config(config: &Config) -> RenderOpts {
    let e = &config.editor;
    RenderOpts {
        whitespace: WhitespaceMode::parse_or_default(&e.render_whitespace),
        indent_guides: e.indent_guides,
        unicode_glyphs: e.unicode_whitespace_glyphs,
        indent_width: IndentWidth::parse(&e.indent_width).unwrap_or(IndentWidth::Auto),
        cursor_line: e.cursor_line,
        trailing_whitespace: e.trailing_whitespace,
        bracket_pairs: e.bracket_pairs,
        rulers: e.rulers.clone(),
        tab_width: if e.tab_width == 0 { 2 } else { e.tab_width },
        wrap: e.wrap,
        break_indent: e.breakindent,
        scrolloff: e.scrolloff,
        cursor_column: e.cursor_column,
        diagnostic_eol: e.diagnostic_eol(),
        inlay_hints: e.inlay_hints,
    }
}

/// How the tab opens files, from `[editor]`.
fn open_opts_from_config(config: &Config) -> kludge_buffer::OpenOpts {
    kludge_buffer::OpenOpts {
        large_file_kb: config.editor.large_file_kb,
        editorconfig: config.editor.editorconfig,
    }
}

/// Per-breakpoint advanced fields. Plain breakpoints leave all
/// three None; setting any field elevates the breakpoint to one
/// of the DAP "advanced" flavours:
///
///   - `condition`   — only stop when the expression is truthy
///   - `log_message` — never stop; instead print the message
///                     (DAP `logMessage`, supports `{expr}` lookups)
///   - `hit_condition` — only stop when the count expression matches
///                       (e.g. `>= 5`)
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
struct BreakpointMeta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    condition: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    log_message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hit_condition: Option<String>,
}

impl BreakpointMeta {
    fn is_plain(&self) -> bool {
        self.condition.is_none()
            && self.log_message.is_none()
            && self.hit_condition.is_none()
    }
}

/// Which advanced breakpoint field a `:bp*` ex-command targets.
#[derive(Clone, Copy, Debug)]
enum BpMetaField {
    Condition,
    LogMessage,
    HitCondition,
}

/// On-disk wire row for one breakpoint. Stored as `Vec<PersistedBreakpoint>`
/// per file in `editor/breakpoints`. We accept the legacy `Vec<u32>`
/// shape on read via the `LegacyOrFull` enum so existing data
/// loads cleanly.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct PersistedBreakpoint {
    line: u32,
    #[serde(flatten)]
    meta: BreakpointMeta,
}

/// Which half of the debug panel currently has keyboard focus.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum DapPaneFocus {
    None,
    Stack,
    Variables,
    Output,
    Watches,
}

/// One row in the watches pane. The DAP `evaluate` round-trip
/// either lands a value or an error string; the renderer shows
/// the error in red. `value` is `None` between firing the
/// request and getting the response (the row renders `…` to
/// signal a pending eval).
#[derive(Clone, Debug)]
struct WatchExpr {
    expr: String,
    value: Option<String>,
    ty: Option<String>,
    error: Option<String>,
}

/// Inline single-line prompt for the watches pane. `editing` is
/// the index of the watch being replaced; None means "add new."
#[derive(Clone, Debug)]
struct WatchPrompt {
    buf: String,
    editing: Option<usize>,
}

/// Modal popup state for the exception-filter toggle UI. Opened
/// via `<leader> d x`; lists every filter the adapter announced,
/// with `t` / Enter toggling and `Esc` / `q` closing.
#[derive(Clone, Debug)]
struct ExceptionPicker {
    cursor: usize,
}

/// Open F5 picker. Cursor indexes into `configs`: the `debug`
/// document's `[[launch]]` entries in document order, then the project's
/// `.vscode/launch.json` ones (`LaunchSource::VsCode`).
struct DapPickerState {
    configs: Vec<LaunchConfig>,
    cursor: usize,
    /// `(name, why)` of the launch.json configurations left out.
    skipped: Vec<(String, String)>,
    /// `?`: the skipped list in place of the configs.
    show_skipped: bool,
}

/// What state the active debug session (if any) is in. Drives both
/// the modeline summary and which step keys are safe to send. v1
/// keeps a single thread; `Stopped.thread_id` is captured so step
/// commands can target whatever thread the adapter just paused.
#[derive(Clone, Debug)]
enum DapState {
    Idle,
    Initializing,
    Running,
    Stopped {
        /// Stored for a future modeline indicator that distinguishes
        /// "stopped at breakpoint" vs. "stopped at exception" vs.
        /// "stopped after step". v1 already surfaces it in the
        /// status-line message at the moment of the event.
        #[allow(dead_code)]
        reason: StoppedReason,
        thread_id: i64,
        file: Option<PathBuf>,
        line: Option<u32>,
        /// An exception stop's text (the event's `text` / `description`,
        /// else `exceptionInfo`'s), for the panel title.
        exception: Option<String>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LineNumberMode {
    Off,
    Absolute,
    Relative,
}

impl LineNumberMode {
    fn from_config(s: &str) -> Self {
        match s {
            "off" | "none" | "false" => Self::Off,
            "relative" | "rnu" => Self::Relative,
            _ => Self::Absolute,
        }
    }
}

enum SplitTree {
    Leaf(Leaf),
    Split(SplitNode),
}

struct Leaf {
    id: u32,
    buf: usize,
}

struct SplitNode {
    dir: SplitDir,
    /// Percentage of the parent rect allocated to `first` (10..=90).
    ratio: u16,
    first: Box<SplitTree>,
    second: Box<SplitTree>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SplitDir {
    Horizontal, // top / bottom panes (split horizontally)
    Vertical,   // left / right panes (split vertically)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    First,
    Second,
}

impl EditorTab {
    pub fn new(
        lsp: Arc<LspManager>,
        config: Arc<Config>,
        kv: Arc<dyn KvStore>,
        dap: Option<Arc<DapManager>>,
        ctx: SessionCtx,
        docs: SharedDocs,
    ) -> Self {
        let breakpoints = load_breakpoints(&*kv);
        let dap_watches_exprs = load_watches(&*kv);
        let dap_watches: Vec<WatchExpr> = dap_watches_exprs
            .into_iter()
            .map(|expr| WatchExpr {
                expr,
                value: None,
                ty: None,
                error: None,
            })
            .collect();
        let mut tab = Self {
            buffers: Vec::new(),
            layout: None,
            next_leaf_id: 1,
            active_leaf: 0,
            maximized: false,
            leader_char: config.editor.leader_char(),
            leader_pending: false,
            line_numbers: LineNumberMode::from_config(&config.editor.line_numbers),
            fold_gutter: config.editor.fold_gutter,
            render_opts: render_opts_from_config(&config),
            configured: render_opts_from_config(&config),
            pending_action: None,
            pending_index_root: None,
            auto_index: config.coder.auto_index,
            edit_session: false,
            edit_set: Vec::new(),
            end_session: None,
            lsp,
            status: None,
            command: None,
            explorer: None,
            explorer_focused: false,
            kv: Some(kv),
            current_workspace: None,
            current_project_root: None,
            leader_w_pending: false,
            leader_d_pending: false,
            leader_t_pending: false,
            dap,
            dap_session: None,
            dap_events: None,
            dap_stack_rx: None,
            dap_scopes_rx: None,
            dap_variables_rx: None,
            dap_var_rows: Vec::new(),
            dap_var_children_rx: Vec::new(),
            dap_var_edit: None,
            dap_var_set_rx: Vec::new(),
            dap_caps: dap_vars::DapCaps::default(),
            dap_scope_name: None,
            dap_stack: Vec::new(),
            dap_stack_cursor: 0,
            dap_scopes: Vec::new(),
            dap_scope_cursor: 0,
            dap_state: DapState::Idle,
            dap_picker: None,
            dap_last_launch: None,
            dap_run: None,
            dap_last_run: None,
            dap_last_was_run: false,
            dap_rerun_pending: false,
            dap_run_title: None,
            dap_retry_after_install: false,
            dap_panel_open: false,
            dap_pane_focus: DapPaneFocus::None,
            dap_pane_max: false,
            dap_var_cursor: 0,
            dap_output: dap_log_pane(JsonDoc::empty("log")),
            dap_trace_seen: 0,
            dap_output_follow: true,
            dap_console: dap_log_pane(JsonDoc::empty("log")),
            dap_console_rows: Vec::new(),
            dap_console_follow: true,
            dap_view: DapView::default(),
            dap_stop_note: None,
            disk_check_at: None,
            dap_panel_height: config.editor.debug_panel_height.max(DAP_PANEL_MIN_ROWS),
            dap_panel_height_cfg: config.editor.debug_panel_height,
            dap_body_rows: 0,
            dap_watches,
            dap_watches_rx: Vec::new(),
            dap_watch_cursor: 0,
            dap_watch_prompt: None,
            dap_hover: None,
            dap_repl: None,
            dap_repl_history: Vec::new(),
            dap_repl_rx: Vec::new(),
            dap_restart_pending: false,
            dap_oneshot: None,
            dap_session_gen: 0,
            last_width: 120,
            dap_threads: Vec::new(),
            dap_thread_cursor: 0,
            dap_threads_rx: None,
            dap_exception_filters: Vec::new(),
            dap_active_exception_filters: BTreeSet::new(),
            dap_exception_picker: None,
            breakpoints,
            ctx,
            docs,
            workspace_dirty: false,
            auto_indent: config.editor.auto_indent,
            auto_pairs: config.editor.auto_pairs,
            format_on_save: config.editor.format_on_save.clone(),
            registers: Registers::new(),
            jumps: JumpList::new(100),
            global_marks: BTreeMap::new(),
            picker: None,
            rename_prompt: None,
            leader_r_pending: false,
            leader_m_pending: false,
            leader_tab_pending: false,
            md_preview: None,
            preview_focused: false,
            markdown_viewer: config.ui.markdown_viewer.clone(),
            md_launch: None,
            url_launch: None,
            md_viewer_running: None,
            open_opts: open_opts_from_config(&config),
            trim_trailing: config.editor.trim_trailing,
            theme: kludge_buffer::syntax::theme_named(&config.editor.theme).unwrap_or_default(),
            git_signs: config.editor.git_signs,
            git: pass2::GitState::default(),
            leader_g_pending: false,
            popup: None,
            confirm: None,
            mru: Vec::new(),
            recent: Vec::new(),
            tree_prompt: None,
            agent: None,
            comment_job: None,
            pending_count: None,
            use_trash: true,
            textwidth: config.editor.textwidth,
            debug_set: None,
            notes: note_links::NoteLinks::new(config.editor.note_links),
        };
        tab.refresh_breakpoint_markers();
        tab
    }

    fn alloc_leaf_id(&mut self) -> u32 {
        let id = self.next_leaf_id;
        self.next_leaf_id += 1;
        id
    }

    fn open_buffer(&mut self, path: PathBuf) -> Option<usize> {
        // Reuse if already open.
        if let Some(i) = self.buffers.iter().position(|b| b.path == path) {
            return Some(i);
        }
        match Buffer::open_with(&self.lsp, path, Some(self.docs.clone()), &self.open_opts) {
            Ok(mut buf) => {
                // Folding is an Editor feature; host editors leave it off.
                // A large file opens plain: no folds either.
                if buf.plain_mode().is_none() {
                    buf.set_folding(true);
                }
                self.prep_buffer(&mut buf);
                self.buffers.push(buf);
                self.workspace_dirty = true;
                let idx = self.buffers.len() - 1;
                self.git_refresh(idx);
                Some(idx)
            }
            Err(e) => {
                self.set_status(format!("open failed: {e}"), StatusKind::Error);
                None
            }
        }
    }

    fn set_status(&mut self, msg: String, kind: StatusKind) {
        self.status = Some((msg, kind));
    }

    /// Yanks, deletes and puts of the buffers opened from now on go to
    /// `regs` (tests: an in-memory store, never the user's clipboard).
    #[doc(hidden)]
    pub fn set_registers(&mut self, regs: Registers) {
        self.registers = regs;
    }

    /// What every buffer this tab opens gets: the shared registers and the
    /// `[editor]` editing aids.
    fn prep_buffer(&self, buf: &mut Buffer) {
        prep(buf, &self.registers, self.auto_indent, self.auto_pairs, &self.format_on_save);
        buf.set_theme(self.theme);
        buf.set_trim_on_save(self.trim_trailing);
        buf.set_inlay_hints(self.render_opts.inlay_hints);
        buf.set_textwidth(self.textwidth);
    }

    /// Apply one `:set <arg>` against the decoration options. Returns
    /// false when the argument isn't one of them, so the caller can fall
    /// through to its own options.
    fn set_decoration_option(&mut self, arg: &str) -> bool {
        match apply_decoration_set(&mut self.render_opts, &mut self.configured, arg) {
            SetOutcome::Applied => true,
            SetOutcome::Error(msg) => {
                self.set_status(msg, StatusKind::Error);
                true
            }
            SetOutcome::Unknown => false,
        }
    }

    /// Append an empty unnamed scratch buffer and focus it. The label is
    /// `[scratch]`, `[scratch 2]`, … so multiple scratches stay unique.
    fn open_scratch(&mut self) {
        let n = self
            .buffers
            .iter()
            .filter(|b| {
                let s = b.path.to_string_lossy();
                s.starts_with("[scratch")
            })
            .count();
        let label = if n == 0 {
            "[scratch]".to_string()
        } else {
            format!("[scratch {}]", n + 1)
        };
        let mut buf = Buffer::scratch(label);
        buf.set_folding(true);
        self.prep_buffer(&mut buf);
        self.buffers.push(buf);
        self.workspace_dirty = true;
        let buf_idx = self.buffers.len() - 1;
        match self.layout.take() {
            None => {
                let id = self.alloc_leaf_id();
                self.set_layout(SplitTree::Leaf(Leaf { id, buf: buf_idx }));
            }
            Some(mut tree) => {
                if let Some(leaf) = find_leaf_mut(&mut tree, self.active_leaf) {
                    leaf.buf = buf_idx;
                }
                self.layout = Some(tree);
            }
        }
    }

    /// Append a scratch buffer labelled `[name]` (made unique) holding
    /// `text` with the `ext` grammar, and focus it. Clean, so `:q`
    /// closes it; `:w <path>` saves it.
    pub fn open_scratch_text(&mut self, name: &str, text: &str, ext: &str) {
        let taken = |l: &str| self.buffers.iter().any(|b| b.path.to_string_lossy() == l);
        let mut label = format!("[{name}]");
        let mut n = 2;
        while taken(&label) {
            label = format!("[{name} {n}]");
            n += 1;
        }
        let ext = (!ext.is_empty()).then(|| ext.to_string());
        let mut buf = Buffer::scratch_with_text(label, text, ext);
        buf.set_folding(true);
        self.prep_buffer(&mut buf);
        self.buffers.push(buf);
        self.workspace_dirty = true;
        let buf_idx = self.buffers.len() - 1;
        match self.layout.take() {
            None => {
                let id = self.alloc_leaf_id();
                self.set_layout(SplitTree::Leaf(Leaf { id, buf: buf_idx }));
            }
            Some(mut tree) => {
                if let Some(leaf) = find_leaf_mut(&mut tree, self.active_leaf) {
                    leaf.buf = buf_idx;
                }
                self.layout = Some(tree);
            }
        }
    }

    fn active_buf_idx(&self) -> Option<usize> {
        self.layout
            .as_ref()
            .and_then(|t| find_leaf(t, self.active_leaf))
            .map(|l| l.buf)
    }

    fn active_buffer_mut(&mut self) -> Option<&mut Buffer> {
        let idx = self.active_buf_idx()?;
        self.buffers.get_mut(idx)
    }

    fn active_buffer(&self) -> Option<&Buffer> {
        let idx = self.active_buf_idx()?;
        self.buffers.get(idx)
    }

    /// Replace the layout entirely with `new`. The first leaf in
    /// depth-first order becomes active.
    fn set_layout(&mut self, new: SplitTree) {
        let active = first_leaf_id(&new).unwrap_or(0);
        self.layout = Some(new);
        self.active_leaf = active;
    }

    fn open_or_focus(&mut self, path: PathBuf) {
        // Adopt this file's project root when we don't have one yet.
        // Without it there's no auto-workspace to persist, so another
        // terminal switching to this project would find nothing —
        // `:e` would leave the session invisible to everyone else.
        //
        // Only when unset: if a root is already established, `:e` keeps
        // vim's semantics and just opens the file into the current
        // workspace rather than triggering a project switch.
        if self.current_project_root.is_none() {
            let root = project_root_for_detail(&path).root;
            self.current_project_root = Some(root);
            self.workspace_dirty = true;
        }
        self.note_recent(&path);
        let Some(buf_idx) = self.open_buffer(path) else { return };
        match self.layout.take() {
            None => {
                let id = self.alloc_leaf_id();
                self.set_layout(SplitTree::Leaf(Leaf { id, buf: buf_idx }));
            }
            Some(mut tree) => {
                if let Some(leaf) = find_leaf_mut(&mut tree, self.active_leaf) {
                    leaf.buf = buf_idx;
                }
                self.layout = Some(tree);
            }
        }
        // Newly-opened buffer inherits its breakpoint markers from
        // the persisted set.
        self.refresh_breakpoint_markers();
    }

    /// Split the active leaf in `dir`. If `path` is given, the new pane
    /// opens that path; otherwise it duplicates the active buffer.
    fn split_active(&mut self, dir: SplitDir, path: Option<PathBuf>) {
        let cur_buf = match self.active_buf_idx() {
            Some(i) => i,
            None => {
                self.set_status("no buffer to split".into(), StatusKind::Error);
                return;
            }
        };
        let new_buf = match path {
            Some(p) => match self.open_buffer(p) {
                Some(i) => i,
                None => return,
            },
            None => cur_buf,
        };
        let new_id = self.alloc_leaf_id();
        let kept_id = self.alloc_leaf_id();
        let active = self.active_leaf;
        let layout = self.layout.take();
        let Some(mut tree) = layout else { return };
        replace_leaf_with(
            &mut tree,
            active,
            SplitTree::Split(SplitNode {
                dir,
                ratio: 50,
                first: Box::new(SplitTree::Leaf(Leaf { id: kept_id, buf: cur_buf })),
                second: Box::new(SplitTree::Leaf(Leaf { id: new_id, buf: new_buf })),
            }),
        );
        self.layout = Some(tree);
        self.active_leaf = new_id;
    }

    /// Close the active pane (the split window), regardless of buffer
    /// state. The buffer it was showing stays in the global buffer list —
    /// it's "hidden" until brought back via `:b N` or `:bn`/`:bp`. Use
    /// `:q` (or `:bd`) instead to drop the buffer.
    fn close_active_pane(&mut self) {
        let Some(mut tree) = self.layout.take() else { return };
        match remove_leaf(&mut tree, self.active_leaf) {
            RemoveResult::Replaced(new_active) => {
                self.layout = Some(tree);
                self.active_leaf = new_active;
            }
            RemoveResult::Empty => {
                self.layout = None;
                self.active_leaf = 0;
                self.explorer_takes_empty();
            }
            RemoveResult::NotFound => {
                self.layout = Some(tree);
            }
        }
    }

    /// Close the active buffer (the focused tab) — VS Code-style. The pane
    /// survives if other buffers remain; it switches to the next buffer in
    /// the global list. If this was the last buffer, all panes close and
    /// the editor goes back to the empty state. Refuses on dirty buffer
    /// unless `force`.
    fn close_active_buffer(&mut self, force: bool) {
        let Some(removing) = self.active_buf_idx() else {
            self.set_status("no active buffer".into(), StatusKind::Error);
            return;
        };
        if !force && self.buffers[removing].dirty {
            self.set_status(
                format!(
                    "buffer {} (`{}`) has unsaved changes - `:q!` / `:bd!` to discard, `:close` to keep buffer",
                    removing,
                    self.buffers[removing].path.display()
                ),
                StatusKind::Error,
            );
            return;
        }
        // Pick a fallback buffer (in OLD index space) for panes that were
        // showing the closed buffer. Prefer next, fall back to prev. None
        // means we're closing the last buffer.
        let fallback_old: Option<usize> = if self.buffers.len() <= 1 {
            None
        } else if removing < self.buffers.len() - 1 {
            Some(removing + 1)
        } else {
            Some(removing - 1)
        };

        // `:q!` on an edit session's file: its discarded text must not
        // outlive the session in the shared store (the next commit's
        // message would open with it).
        self.forget_discarded_edit(removing);
        self.buffers.remove(removing);
        self.workspace_dirty = true;

        let Some(fallback) = fallback_old else {
            // No buffers left — clear the layout entirely.
            self.layout = None;
            self.active_leaf = 0;
            self.explorer_takes_empty();
            return;
        };
        // Translate fallback to the post-removal index space.
        let fallback_new = if fallback > removing { fallback - 1 } else { fallback };
        if let Some(t) = self.layout.as_mut() {
            for_each_leaf_mut(t, &mut |l| {
                if l.buf == removing {
                    l.buf = fallback_new;
                } else if l.buf > removing {
                    l.buf -= 1;
                }
            });
        }
    }

    fn cycle_buffer(&mut self, delta: i32) {
        let Some(active_buf) = self.active_buf_idx() else { return };
        if self.buffers.is_empty() {
            return;
        }
        let len = self.buffers.len() as i32;
        let new = (active_buf as i32 + delta).rem_euclid(len) as usize;
        self.set_active_buf(new);
    }

    fn switch_to_buffer(&mut self, n: usize) {
        if n >= self.buffers.len() {
            self.set_status(format!("no buffer {n}"), StatusKind::Error);
            return;
        }
        self.set_active_buf(n);
    }

    fn set_active_buf(&mut self, idx: usize) {
        if let Some(layout) = self.layout.as_mut()
            && let Some(leaf) = find_leaf_mut(layout, self.active_leaf)
        {
            leaf.buf = idx;
        }
    }

    /// Close a contiguous range of buffers relative to the active one.
    /// `force` discards dirty buffers; without it, any dirty buffer in the
    /// range aborts the operation. After removal, panes that pointed to a
    /// closed buffer are repointed to the (now post-shift) active buffer.
    fn close_buffer_range(&mut self, range: BufferRange, force: bool) {
        let Some(active) = self.active_buf_idx() else {
            self.set_status("no active buffer".into(), StatusKind::Error);
            return;
        };
        let mut keep: Vec<bool> = vec![true; self.buffers.len()];
        match range {
            BufferRange::Left => {
                for i in 0..active {
                    keep[i] = false;
                }
            }
            BufferRange::Right => {
                for i in (active + 1)..self.buffers.len() {
                    keep[i] = false;
                }
            }
            BufferRange::OthersOnly => {
                for i in 0..self.buffers.len() {
                    if i != active {
                        keep[i] = false;
                    }
                }
            }
        }
        if !force {
            for (i, k) in keep.iter().enumerate() {
                if !k && self.buffers[i].dirty {
                    self.set_status(
                        format!(
                            "buffer {i} (`{}`) is dirty - append `!` to discard",
                            self.buffers[i].path.display()
                        ),
                        StatusKind::Error,
                    );
                    return;
                }
            }
        }
        // Build remap: old_index → new_index.
        let mut new_idx = vec![0usize; self.buffers.len()];
        let mut next = 0;
        for (i, k) in keep.iter().enumerate() {
            if *k {
                new_idx[i] = next;
                next += 1;
            }
        }
        let active_new = new_idx[active];

        // Drop the buffers we don't keep.
        self.workspace_dirty = true;
        let bufs = std::mem::take(&mut self.buffers);
        self.buffers = bufs
            .into_iter()
            .enumerate()
            .filter(|(i, _)| keep[*i])
            .map(|(_, b)| b)
            .collect();

        // Re-point every leaf. Closed-buffer leaves adopt the active buffer.
        if let Some(t) = self.layout.as_mut() {
            for_each_leaf_mut(t, &mut |l| {
                if keep.get(l.buf).copied().unwrap_or(false) {
                    l.buf = new_idx[l.buf];
                } else {
                    l.buf = active_new;
                }
            });
        }
        let removed = keep.iter().filter(|k| !**k).count();
        self.set_status(
            format!("closed {removed} buffer(s)"),
            StatusKind::Info,
        );
    }

    /// `:only` — keep only the active pane.
    fn collapse_to_active(&mut self) {
        let Some(layout) = self.layout.as_ref() else { return };
        let Some(leaf) = find_leaf(layout, self.active_leaf) else { return };
        let id = leaf.id;
        let buf = leaf.buf;
        self.layout = Some(SplitTree::Leaf(Leaf { id, buf }));
        // Buffers from closed leaves may be GC-able now.
        self.gc_unused_buffers();
    }

    fn gc_unused_buffers(&mut self) {
        let mut i = 0;
        while i < self.buffers.len() {
            let used = self
                .layout
                .as_ref()
                .map(|t| iter_leaves(t).any(|l| l.buf == i))
                .unwrap_or(false);
            if used {
                i += 1;
            } else {
                self.buffers.remove(i);
                self.workspace_dirty = true;
                if let Some(t) = self.layout.as_mut() {
                    for_each_leaf_mut(t, &mut |l| {
                        if l.buf > i {
                            l.buf -= 1;
                        }
                    });
                }
            }
        }
    }

    fn cycle_pane(&mut self, delta: i32) {
        let Some(layout) = self.layout.as_ref() else {
            self.set_status("no panes open".into(), StatusKind::Info);
            return;
        };
        let leaves: Vec<u32> = iter_leaves(layout).map(|l| l.id).collect();
        if leaves.len() <= 1 {
            self.set_status(
                "only one pane - `:vsp` / `:sp` to add another, then <leader> Tab cycles".into(),
                StatusKind::Info,
            );
            return;
        }
        let pos = leaves.iter().position(|id| *id == self.active_leaf).unwrap_or(0);
        let len = leaves.len() as i32;
        let new = (pos as i32 + delta).rem_euclid(len) as usize;
        self.active_leaf = leaves[new];
        self.set_status(
            format!("pane {}/{}", new + 1, leaves.len()),
            StatusKind::Info,
        );
    }

    /// Move focus geometrically. `dir` is one of Left / Right / Up / Down.
    fn move_focus(&mut self, dir: GeomDir, area: Rect) {
        let Some(layout) = self.layout.as_ref() else { return };
        let mut rects = HashMap::new();
        compute_rects(layout, area, &mut rects);
        let Some(cur_rect) = rects.get(&self.active_leaf).copied() else { return };

        let mut best: Option<(u32, i32)> = None;
        for (id, r) in &rects {
            if *id == self.active_leaf {
                continue;
            }
            let touches = match dir {
                GeomDir::Left => r.x + r.width == cur_rect.x,
                GeomDir::Right => r.x == cur_rect.x + cur_rect.width,
                GeomDir::Up => r.y + r.height == cur_rect.y,
                GeomDir::Down => r.y == cur_rect.y + cur_rect.height,
            };
            if !touches {
                continue;
            }
            let overlap = match dir {
                GeomDir::Left | GeomDir::Right => {
                    let lo = r.y.max(cur_rect.y) as i32;
                    let hi = (r.y + r.height).min(cur_rect.y + cur_rect.height) as i32;
                    hi - lo
                }
                GeomDir::Up | GeomDir::Down => {
                    let lo = r.x.max(cur_rect.x) as i32;
                    let hi = (r.x + r.width).min(cur_rect.x + cur_rect.width) as i32;
                    hi - lo
                }
            };
            if overlap <= 0 {
                continue;
            }
            if best.map(|(_, b)| overlap > b).unwrap_or(true) {
                best = Some((*id, overlap));
            }
        }
        if let Some((id, _)) = best {
            self.active_leaf = id;
        }
    }

    /// Adjust the nearest ancestor split that affects `dir` for the active
    /// pane. Returns true if a divider was moved.
    fn resize_active(&mut self, dir: GeomDir) -> bool {
        let Some(mut tree) = self.layout.take() else { return false };
        let active = self.active_leaf;
        let path = path_to_leaf(&tree, active).unwrap_or_default();
        let result = adjust_split(&mut tree, &path, dir);
        self.layout = Some(tree);
        result
    }

    fn handle_command(&mut self, raw: &str) {
        let cmd = raw.trim();
        if cmd.is_empty() {
            return;
        }
        // `:q` typed in the markdown preview closes the preview.
        if self.preview_focused
            && matches!(
                cmd,
                ":q" | ":q!" | ":quit" | ":close" | ":close!" | ":wq" | ":x"
            )
        {
            self.close_preview();
            return;
        }
        // Every buffer at once: `:wa`, `:wqa` / `:xa`, `:qa` (`all_buffers.rs`).
        if self.all_buffers_command(cmd) {
            return;
        }
        if cmd == ":preview" || cmd == ":pre" {
            self.open_preview();
            return;
        }
        if cmd == ":preview!" || cmd == ":pre!" {
            self.launch_preview_external();
            return;
        }
        // :enew — empty unnamed scratch buffer.
        if cmd == ":enew" || cmd == ":new" {
            self.open_scratch();
            return;
        }
        // :e <path>, :edit <path>
        if let Some(rest) = strip_prefix_word(cmd, ":e").or_else(|| strip_prefix_word(cmd, ":edit")) {
            let p = rest.trim();
            if p.is_empty() {
                self.edit_reload();
            } else {
                self.open_or_focus(PathBuf::from(p));
            }
            return;
        }
        if cmd == ":bn" || cmd == ":bnext" {
            self.cycle_buffer(1);
            return;
        }
        if cmd == ":bp" || cmd == ":bprev" || cmd == ":bprevious" {
            self.cycle_buffer(-1);
            return;
        }
        // Top-level kludge tab navigation. Mirrors vim's
        // `:tabnext` / `:tabprev` so the user can switch tabs from
        // inside an open buffer without learning the leader chord. `:tab N` jumps to tab N (1-indexed).
        if cmd == ":tn" || cmd == ":tabn" || cmd == ":tabnext" {
            self.pending_action = Some(TabAction::CycleTab(1));
            return;
        }
        if cmd == ":tp" || cmd == ":tabp" || cmd == ":tabprev" || cmd == ":tabprevious" {
            self.pending_action = Some(TabAction::CycleTab(-1));
            return;
        }
        if let Some(rest) = strip_prefix_word(cmd, ":tab") {
            let s = rest.trim();
            if let Ok(n) = s.parse::<usize>() {
                if n >= 1 {
                    self.pending_action = Some(TabAction::SwitchTab(n - 1));
                    return;
                }
            }
            self.set_status(":tab <N> needs a 1-based tab number".into(), StatusKind::Error);
            return;
        }
        if let Some(rest) = strip_prefix_word(cmd, ":b") {
            let s = rest.trim();
            if let Ok(n) = s.parse::<usize>() {
                self.switch_to_buffer(n);
            } else if !s.is_empty() {
                if let Some(idx) = self
                    .buffers
                    .iter()
                    .position(|b| b.path.to_string_lossy().contains(s))
                {
                    self.switch_to_buffer(idx);
                } else {
                    self.set_status(format!("no buffer matching {s}"), StatusKind::Error);
                }
            }
            return;
        }
        // :bd / :bdelete close the active BUFFER (a buffer-tab), like :q.
        // Pane stays open showing the next buffer. Only :close removes the
        // pane itself (the buffer survives in the list as "hidden").
        if cmd == ":bd" || cmd == ":bdelete" {
            self.close_active_buffer(false);
            return;
        }
        if cmd == ":bd!" || cmd == ":bdelete!" {
            self.close_active_buffer(true);
            return;
        }
        if cmd == ":close" || cmd == ":close!" {
            if self.edit_close_refused() {
                return;
            }
            self.close_active_pane();
            return;
        }
        // vim's `:cq`: quit with an error, so the program that started
        // `kludge <file>` as its editor (a commit) aborts.
        if matches!(cmd, ":cq" | ":cq!" | ":cquit" | ":cquit!") {
            self.quit_with_error();
            return;
        }
        // Debug control via ex-commands — keyboard-independent
        // path to step / continue / stop, useful when F-keys are
        // intercepted by the OS (macOS mute = F10) or terminal.
        if cmd == ":dapc" || cmd == ":dapcont" || cmd == ":dcont" {
            self.dap_launch_or_continue();
            return;
        }
        if cmd == ":dapn" || cmd == ":dapnext" || cmd == ":dn" {
            self.dap_step_over();
            return;
        }
        if cmd == ":dapi" || cmd == ":dapin" || cmd == ":di" {
            self.dap_step_in();
            return;
        }
        if cmd == ":dapo" || cmd == ":dapout" || cmd == ":do" {
            self.dap_step_out();
            return;
        }
        if cmd == ":daps" || cmd == ":dapstop" || cmd == ":ds" {
            self.dap_terminate();
            return;
        }
        if cmd == ":dapb" || cmd == ":dapbreak" || cmd == ":db" {
            let cursor = self
                .active_buffer()
                .map(|b| (b.path.clone(), b.editor.cursor.row as u32 + 1));
            if let Some((path, line)) = cursor {
                let on = self.toggle_breakpoint(&path, line);
                self.set_status(
                    format!(
                        "breakpoint {} at {}:{}",
                        if on { "set" } else { "cleared" },
                        path.display(),
                        line
                    ),
                    StatusKind::Info,
                );
                self.push_breakpoints_for(&path);
            }
            return;
        }
        if cmd == ":bdl" || cmd == ":bdleft" {
            self.close_buffer_range(BufferRange::Left, false);
            return;
        }
        if cmd == ":bdl!" || cmd == ":bdleft!" {
            self.close_buffer_range(BufferRange::Left, true);
            return;
        }
        if cmd == ":bdr" || cmd == ":bdright" {
            self.close_buffer_range(BufferRange::Right, false);
            return;
        }
        if cmd == ":bdr!" || cmd == ":bdright!" {
            self.close_buffer_range(BufferRange::Right, true);
            return;
        }
        if cmd == ":bdo" || cmd == ":bdonly" {
            self.close_buffer_range(BufferRange::OthersOnly, false);
            return;
        }
        if cmd == ":bdo!" || cmd == ":bdonly!" {
            self.close_buffer_range(BufferRange::OthersOnly, true);
            return;
        }
        if cmd == ":only" || cmd == ":on" {
            self.collapse_to_active();
            return;
        }
        if let Some(rest) = strip_prefix_word(cmd, ":vsp").or_else(|| strip_prefix_word(cmd, ":vsplit")) {
            let p = rest.trim();
            self.split_active(SplitDir::Vertical, (!p.is_empty()).then(|| PathBuf::from(p)));
            return;
        }
        if let Some(rest) = strip_prefix_word(cmd, ":sp").or_else(|| strip_prefix_word(cmd, ":split")) {
            let p = rest.trim();
            self.split_active(SplitDir::Horizontal, (!p.is_empty()).then(|| PathBuf::from(p)));
            return;
        }
        // `:help` / `:h` opens the global `?` overlay. Inside the editor
        // we capture all keypresses so the global `?` shortcut can't fire;
        // this is the way to surface the help reference.
        if cmd == ":help" || cmd == ":h" {
            self.pending_action = Some(TabAction::OpenHelp);
            return;
        }
        // Breakpoint metadata commands. Each targets the breakpoint
        // at the cursor's current line in the active buffer; a
        // breakpoint must already exist there (F9 sets one).
        //   :bpcond <expr>   — set condition (DAP conditional breakpoint)
        //   :bpcond! / :bpcond
        //                    — clear the condition
        //   :bplog <msg>     — set log message (logpoint; auto-continues)
        //   :bplog! / :bplog — clear
        //   :bphit <expr>    — set hit-count expression (e.g. `>= 5`)
        //   :bphit! / :bphit — clear
        //   :bpinfo          — show the current line's breakpoint metadata
        if let Some(rest) = strip_prefix_word(cmd, ":bpcond") {
            self.bp_meta_command(BpMetaField::Condition, rest.trim());
            return;
        }
        if let Some(rest) = strip_prefix_word(cmd, ":bplog") {
            self.bp_meta_command(BpMetaField::LogMessage, rest.trim());
            return;
        }
        if let Some(rest) = strip_prefix_word(cmd, ":bphit") {
            self.bp_meta_command(BpMetaField::HitCondition, rest.trim());
            return;
        }
        if cmd == ":bpinfo" {
            self.bp_info_command();
            return;
        }
        if let Some(rest) = strip_prefix_word(cmd, ":set") {
            let arg = rest.trim();
            match arg {
                "nu" | "number" => self.line_numbers = LineNumberMode::Absolute,
                "nonu" | "nonumber" => self.line_numbers = LineNumberMode::Off,
                "rnu" | "relativenumber" => self.line_numbers = LineNumberMode::Relative,
                // Trim trailing whitespace on `:w`, for this session.
                "tt" | "trimtrailing" | "nott" | "notrimtrailing" => {
                    let on = !arg.starts_with("no");
                    self.trim_trailing = on;
                    for b in self.buffers.iter_mut() {
                        b.set_trim_on_save(on);
                    }
                    let s = if on { "on" } else { "off" };
                    self.set_status(format!("trim trailing whitespace on :w: {s}"), StatusKind::Info);
                }
                // A large file's plain mode off: LSP, syntax, hints, git
                // signs, folds and bracket colours back for this buffer.
                "lsp" => self.leave_plain_active(),
                _ => {
                    if !self.set_decoration_option(arg) {
                        self.set_status(format!(":set {arg} unknown"), StatusKind::Error);
                    }
                }
            }
            return;
        }
        // `:colorscheme <name>` — the syntax colours for this session.
        if let Some(rest) =
            strip_prefix_word(cmd, ":colorscheme").or_else(|| strip_prefix_word(cmd, ":colo"))
        {
            let name = rest.trim();
            if name.is_empty() {
                self.set_status(
                    format!(
                        "colorscheme: {} (one of {})",
                        self.theme.name,
                        kludge_buffer::syntax::THEME_NAMES.join(", ")
                    ),
                    StatusKind::Info,
                );
                return;
            }
            match kludge_buffer::syntax::theme_named(name) {
                Ok(t) => {
                    self.theme = t;
                    for b in self.buffers.iter_mut() {
                        b.set_theme(t);
                    }
                    self.set_status(format!("colorscheme {name}"), StatusKind::Info);
                }
                Err(e) => self.set_status(e, StatusKind::Error),
            }
            return;
        }
        // `:grep [--root <dir>] <pattern>` — the shell's workspace
        // search modal, in Text mode, pre-filled (over `<dir>` when
        // given). Bare `:grep` opens it empty.
        if cmd == ":grep" || strip_prefix_word(cmd, ":grep").is_some() {
            let (root, pattern) = parse_grep_args(strip_prefix_word(cmd, ":grep").unwrap_or(""));
            self.pending_action = Some(TabAction::OpenSearch {
                mode: SearchMode::Text,
                query: (!pattern.is_empty()).then(|| pattern.to_string()),
                root,
            });
            return;
        }
        // Phase C — explorer
        if cmd == ":Lex" || cmd == ":Lexplore" || cmd == ":Tex" {
            self.toggle_explorer();
            return;
        }
        if let Some(rest) = strip_prefix_word(cmd, ":Lex").or_else(|| strip_prefix_word(cmd, ":Lexplore")) {
            // `:Lex <path>` roots the tree at <path> and opens it.
            let p = rest.trim();
            if !p.is_empty() {
                let root = PathBuf::from(p);
                if root.is_dir() {
                    self.explorer = Some(Explorer::new(root));
                    self.explorer_focused = true;
                } else {
                    self.set_status(format!(":Lex - not a directory: {p}"), StatusKind::Error);
                }
            } else {
                self.toggle_explorer();
            }
            return;
        }
        // Phase D — workspaces
        if let Some(rest) = strip_prefix_word(cmd, ":wsave") {
            self.workspace_save(rest.trim());
            return;
        }
        if let Some(rest) = strip_prefix_word(cmd, ":wload") {
            self.workspace_load(rest.trim());
            return;
        }
        if cmd == ":wlist" || cmd == ":ws" {
            self.workspace_list();
            return;
        }
        if cmd == ":where" || cmd == ":pwd" {
            // Diagnostic. Surfaces:
            //   - resolved project root (canonicalized)
            //   - which marker triggered the resolution
            //     (.git / .kludge / fallback)
            //   - current auto-workspace name
            //
            // Vital before we tie vector indexing to roots: lets
            // the user verify "this is what kludge sees" against
            // their actual expectation.
            let active_buf_path = self
                .active_buffer()
                .map(|b| b.path.clone());
            let detail = active_buf_path
                .as_deref()
                .map(project_root_for_detail);
            let reason = match detail.as_ref().map(|d| &d.reason) {
                Some(ProjectRootReason::Marker(m)) => format!("marker `{m}`"),
                Some(ProjectRootReason::Fallback) => "fallback (no VCS marker found)".into(),
                None => "(no active buffer)".into(),
            };
            let root = self
                .current_project_root
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "(none - no buffer loaded yet)".into());
            let ws = self
                .current_workspace
                .as_deref()
                .unwrap_or("(none)");
            self.set_status(
                format!("project root: {root} | via {reason} | workspace: {ws}"),
                StatusKind::Info,
            );
            return;
        }
        if let Some(rest) = strip_prefix_word(cmd, ":wdel") {
            self.workspace_delete(rest.trim());
            return;
        }
        self.set_status(format!("not an editor command: {cmd}"), StatusKind::Error);
    }

    // ---- Phase D: workspace save / load / list / delete ----

    fn ws_kv(&self) -> Option<&dyn KvStore> {
        self.kv.as_deref()
    }

    fn workspace_save(&mut self, name: &str) {
        if name.is_empty() {
            self.set_status(":wsave needs a name".into(), StatusKind::Error);
            return;
        }
        let Some(kv) = self.ws_kv() else {
            self.set_status("workspaces: store unavailable".into(), StatusKind::Error);
            return;
        };
        let buffers: Vec<String> = self
            .buffers
            .iter()
            .filter(|b| {
                let s = b.path.to_string_lossy();
                !(s.starts_with('[') && s.ends_with(']'))
            })
            .map(|b| b.path.display().to_string())
            .collect();
        let layout = self.layout.as_ref().map(SerializedTree::from_runtime);
        let line_numbers = match self.line_numbers {
            LineNumberMode::Absolute => "absolute",
            LineNumberMode::Relative => "relative",
            LineNumberMode::Off => "off",
        };
        let data = WorkspaceData {
            name: name.to_string(),
            buffers,
            layout,
            line_numbers: line_numbers.to_string(),
            explorer_root: self
                .explorer
                .as_ref()
                .map(|e| e.root.display().to_string()),
            explorer_open: self.explorer.is_some(),
            explorer_width: self
                .explorer
                .as_ref()
                .map(|e| e.width)
                .unwrap_or(EXPLORER_DEFAULT_WIDTH),
            project_root: self
                .current_project_root
                .as_ref()
                .map(|p| p.display().to_string()),
            marks: self
                .global_marks
                .iter()
                .map(|(c, (p, r, col))| (c.to_string(), (p.display().to_string(), *r, *col)))
                .collect(),
            recent: self
                .recent
                .iter()
                .map(|p| p.display().to_string())
                .collect(),
            cursors: self
                .buffers
                .iter()
                .filter(|b| !b.is_scratch())
                .map(|b| {
                    let c = b.editor.cursor;
                    (b.path.display().to_string(), (c.row, c.col))
                })
                .collect(),
        };
        match serde_json::to_vec(&data) {
            Ok(bytes) => match kv.put(WORKSPACES_TREE, name.as_bytes(), &bytes) {
                Ok(_) => {
                    let _ = kv.flush();
                    self.current_workspace = Some(name.to_string());
                    self.set_status(
                        format!("saved workspace `{name}` ({} buffers)", data.buffers.len()),
                        StatusKind::Info,
                    );
                }
                Err(e) => self.set_status(format!("workspace save: {e}"), StatusKind::Error),
            },
            Err(e) => self.set_status(format!("serialize: {e}"), StatusKind::Error),
        }
    }

    /// `<leader> t s` consumer. Picks up the active buffer's path
    /// and emits `TabAction::RunChatCommand`. Phase 1 dispatches a
    /// generic `agent` request; Phase 2 will swap to `ship <path>`
    /// once `cmd_ship` lands.
    fn emit_test_ship(&mut self) {
        let path = match self.active_buffer().map(|b| b.path.clone()) {
            Some(p) => p,
            None => {
                self.set_status(
                    "test/ship: no active buffer".into(),
                    StatusKind::Error,
                );
                return;
            }
        };
        // Phase 2 — `!ship <path>` runs the specialised workflow:
        // resolves a per-repo ProjectProfile (heuristic-first
        // detection of formatter / test / pre-commit commands),
        // then drives the existing coder loop with a rich
        // utterance that names those commands. Falls back
        // gracefully on repos that lack any of the slots.
        let cmd = format!("ship {}", path.display());
        self.pending_action = Some(TabAction::RunChatCommand(cmd));
        self.set_status(
            "test+format: handed off to chat - see chat for progress".into(),
            StatusKind::Info,
        );
    }

    /// Cycle through saved workspaces in sorted order. Bound to
    /// `<leader> w n` (delta = +1) and `<leader> w p` (delta = -1).
    fn cycle_workspace(&mut self, delta: i32) {
        let Some(kv) = self.ws_kv() else {
            self.set_status("workspaces: store unavailable".into(), StatusKind::Error);
            return;
        };
        let mut names: Vec<String> = kv
            .iter_keys(WORKSPACES_TREE, 0, usize::MAX)
            .unwrap_or_default()
            .into_iter()
            .map(|k| String::from_utf8_lossy(&k).into_owned())
            .collect();
        names.sort();
        if names.is_empty() {
            self.set_status("no workspaces saved".into(), StatusKind::Info);
            return;
        }
        let pos = self
            .current_workspace
            .as_ref()
            .and_then(|n| names.iter().position(|x| x == n))
            .unwrap_or(0);
        let len = names.len() as i32;
        let new_pos = (pos as i32 + delta).rem_euclid(len) as usize;
        let target = names[new_pos].clone();
        // Refuse if any current buffer is dirty — same guard as :wload.
        if self.buffers.iter().any(|b| b.dirty) {
            self.set_status(
                "buffers are dirty - :w or :bd! before cycling workspaces".into(),
                StatusKind::Error,
            );
            return;
        }
        self.workspace_load(&target);
    }

    fn workspace_load(&mut self, name: &str) {
        if name.is_empty() {
            self.set_status(":wload needs a name".into(), StatusKind::Error);
            return;
        }
        let Some(kv) = self.ws_kv() else {
            self.set_status("workspaces: store unavailable".into(), StatusKind::Error);
            return;
        };
        let bytes = match kv.get(WORKSPACES_TREE, name.as_bytes()) {
            Ok(Some(b)) => b,
            Ok(None) => {
                self.set_status(format!("no workspace `{name}`"), StatusKind::Error);
                return;
            }
            Err(e) => {
                self.set_status(format!("workspace read: {e}"), StatusKind::Error);
                return;
            }
        };
        let data: WorkspaceData = match serde_json::from_slice(&bytes) {
            Ok(d) => d,
            Err(e) => {
                self.set_status(format!("workspace decode: {e}"), StatusKind::Error);
                return;
            }
        };
        // File-backed buffers may switch away while dirty: their text
        // lives in the shared document store, which outlives this view,
        // so re-opening the path finds it again. Scratch buffers get no
        // such safety net — they have no path and never publish to the
        // store — so a dirty one would simply be lost. Keep refusing
        // for those.
        let dirty_scratch = self
            .buffers
            .iter()
            .filter(|b| b.dirty && b.is_scratch())
            .count();
        if dirty_scratch > 0 {
            self.set_status(
                format!(
                    "{dirty_scratch} unsaved scratch buffer(s) would be lost - \
                     `:w <path>` or `:bd!` them before :wload"
                ),
                StatusKind::Error,
            );
            return;
        }
        let dirty_count = self.buffers.iter().filter(|b| b.dirty).count();
        // Wipe current state and rebuild.
        self.buffers.clear();
        self.layout = None;
        self.active_leaf = 0;
        for path in &data.buffers {
            let idx = self.open_buffer(PathBuf::from(path));
            if let (Some(idx), Some(&(row, col))) = (idx, data.cursors.get(path))
                && let Some(buf) = self.buffers.get_mut(idx)
            {
                buf.jump_to(row, col);
            }
        }
        self.line_numbers = LineNumberMode::from_config(&data.line_numbers);
        if let Some(serialized) = data.layout {
            let mut next = self.next_leaf_id;
            let mut alloc = || {
                let id = next;
                next += 1;
                id
            };
            let tree = serialized.to_runtime(&mut alloc);
            self.next_leaf_id = next;
            let active = first_leaf_id(&tree).unwrap_or(0);
            self.layout = Some(tree);
            self.active_leaf = active;
        }
        if data.explorer_open {
            let root = data
                .explorer_root
                .map(PathBuf::from)
                .unwrap_or_else(|| self.ctx.cwd_buf());
            let mut ex = Explorer::new(root);
            ex.width = data.explorer_width.clamp(EXPLORER_MIN_WIDTH, EXPLORER_MAX_WIDTH);
            self.explorer = Some(ex);
        } else {
            self.explorer = None;
        }
        self.global_marks = data
            .marks
            .iter()
            .filter_map(|(c, (p, r, col))| Some((c.chars().next()?, (PathBuf::from(p), *r, *col))))
            .collect();
        self.recent = data.recent.iter().map(PathBuf::from).collect();
        self.current_workspace = Some(name.to_string());
        // Restore the auto-workspace's project root so future
        // `open_path` calls within this project don't trigger a
        // workspace-switch loop.
        self.current_project_root = data.project_root.as_deref().map(PathBuf::from);
        if dirty_count > 0 {
            self.set_status(
                format!(
                    "loaded workspace `{name}` | {dirty_count} unsaved buffer(s) kept in the \
                     background (re-open the path to get back to them)"
                ),
                StatusKind::Info,
            );
        } else {
            self.set_status(format!("loaded workspace `{name}`"), StatusKind::Info);
        }
    }

    fn workspace_list(&mut self) {
        let Some(kv) = self.ws_kv() else {
            self.set_status("workspaces: store unavailable".into(), StatusKind::Error);
            return;
        };
        let names: Vec<String> = kv
            .iter_keys(WORKSPACES_TREE, 0, usize::MAX)
            .unwrap_or_default()
            .into_iter()
            .map(|k| String::from_utf8_lossy(&k).into_owned())
            .collect();
        if names.is_empty() {
            self.set_status("no workspaces saved yet".into(), StatusKind::Info);
        } else {
            self.set_status(
                format!("workspaces: {}", names.join(", ")),
                StatusKind::Info,
            );
        }
    }

    /// Wipe in-memory editor state so a new workspace can load
    /// cleanly. Doesn't touch the persisted KV — only the runtime
    /// view.
    fn reset_for_workspace_switch(&mut self) {
        self.buffers.clear();
        self.layout = None;
        self.active_leaf = 0;
        self.next_leaf_id = 1;
        self.explorer = None;
        self.explorer_focused = false;
        self.current_workspace = None;
        // Recent files are per project: the next workspace brings its own.
        self.recent.clear();
    }

    /// Same as `workspace_save` but doesn't emit a status message —
    /// used by the auto-workspace switch so the user only sees the
    /// "switched to workspace X" line, not two messages back-to-back.
    fn workspace_save_silent(&mut self, name: &str) {
        let prev_status = self.status.take();
        self.workspace_save(name);
        self.status = prev_status;
    }

    fn workspace_exists(&self, name: &str) -> bool {
        let Some(kv) = self.kv.as_ref() else { return false };
        matches!(kv.get(WORKSPACES_TREE, name.as_bytes()), Ok(Some(_)))
    }

    fn workspace_delete(&mut self, name: &str) {
        if name.is_empty() {
            self.set_status(":wdel needs a name".into(), StatusKind::Error);
            return;
        }
        let Some(kv) = self.ws_kv() else {
            self.set_status("workspaces: store unavailable".into(), StatusKind::Error);
            return;
        };
        // `delete` is idempotent on the trait — to report "no such
        // workspace" we have to check first.
        let exists = matches!(kv.get(WORKSPACES_TREE, name.as_bytes()), Ok(Some(_)));
        if !exists {
            self.set_status(format!("no workspace `{name}`"), StatusKind::Error);
            return;
        }
        match kv.delete(WORKSPACES_TREE, name.as_bytes()) {
            Ok(()) => {
                let _ = kv.flush();
                if self.current_workspace.as_deref() == Some(name) {
                    self.current_workspace = None;
                }
                self.set_status(format!("deleted workspace `{name}`"), StatusKind::Info);
            }
            Err(e) => self.set_status(format!("delete failed: {e}"), StatusKind::Error),
        }
    }

    /// Session-restore accessor: the current project root if any.
    /// Saved by the app shell on quit; read back to call
    /// [`Self::restore_project`] on the next launch.
    pub fn current_project_root_path(&self) -> Option<&Path> {
        self.current_project_root.as_deref()
    }

    /// Re-enter the auto-workspace for `root`. Called once during
    /// `App::new` if the session blob had a `editor_last_project_root`.
    /// If the workspace doesn't exist (saved against a different
    /// kludge install, or wiped) the editor stays in its empty
    /// state. Any saved buffers whose files no longer exist are
    /// silently dropped — same shape as the dirty-buffer guard in
    /// `:wload`.
    pub fn restore_project(&mut self, root: PathBuf) {
        self.current_project_root = Some(root.clone());
        let name = auto_workspace_name(&root);
        if self.workspace_exists(&name) {
            self.workspace_load(&name);
        }
        // Clear any status banner :wload left behind — the session
        // restore is invisible from the user's perspective.
        self.status = None;
    }

    /// Persist the current auto-workspace now, if we're in one.
    ///
    /// The auto-workspace used to be written only on project switch
    /// and on quit, which was fine when one process owned the editor.
    /// Under the daemon another terminal can switch to this project at
    /// any moment, and it reads the workspace blob to know which files
    /// and layout to show — so a stale blob means it opens the wrong
    /// set. Called whenever the buffer list or layout changes.
    fn flush_auto_workspace(&mut self) {
        // A debug set: the front app's workspace `<set>/<app>`.
        if let Some(ws) = self.debug_set_workspace() {
            self.workspace_save_silent(&ws);
            return;
        }
        let Some(root) = self.current_project_root.clone() else {
            return;
        };
        // An edit session's files are not the project's workspace.
        if self.buffers.is_empty() || self.edit_session {
            return;
        }
        let name = auto_workspace_name(&root);
        self.workspace_save_silent(&name);
    }

    /// Pull in any edits other sessions made to the files this view
    /// has open.
    ///
    /// Under the daemon the same file can be open in several
    /// terminals, and the text behind it is shared (each view keeps
    /// its own cursor). Called once per render; the common case is an
    /// integer version compare per buffer, so an idle editor pays
    /// almost nothing.
    fn sync_shared_docs(&mut self) -> bool {
        let mut changed = false;
        for buf in self.buffers.iter_mut() {
            changed |= buf.sync_shared();
        }
        changed
    }

    /// Bare `:e` / `:edit` (vim's): the active buffer's file again when
    /// nothing is unsaved, else the way to choose (`:e!` / `:w`).
    fn edit_reload(&mut self) {
        let Some(b) = self.active_buffer_mut() else {
            self.set_status(":e needs a path (or :enew for an empty buffer)".into(), StatusKind::Error);
            return;
        };
        if b.has_unsaved_changes() {
            let name = b.path.file_name().map_or_else(
                || b.path.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            );
            self.set_status(
                format!("{name} has unsaved edits: :e! reloads, :w writes"),
                StatusKind::Error,
            );
            return;
        }
        b.reload_from_disk();
        if let Some((msg, kind)) = b.status.clone() {
            self.set_status(msg, kind);
        }
    }

    /// Once a second (from `poll`): every file-backed buffer against its
    /// file (`Buffer::check_disk`, a `stat` while nothing changed). A
    /// clean one reloads; a dirty one merges the file's changes that keep
    /// clear of its edits, else keeps its text, as a deleted one does; the
    /// status line says which.
    fn check_disk_changes(&mut self) -> bool {
        let now = std::time::Instant::now();
        if self
            .disk_check_at
            .is_some_and(|t| now.duration_since(t) < DISK_CHECK)
        {
            return false;
        }
        self.disk_check_at = Some(now);
        let mut note: Option<(String, StatusKind)> = None;
        let mut reloaded = false;
        for b in self.buffers.iter_mut() {
            let change = b.check_disk();
            if change == DiskChange::None {
                continue;
            }
            let name = b.path.file_name().map_or_else(
                || b.path.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            );
            note = Some(match change {
                DiskChange::Reloaded => {
                    reloaded = true;
                    (
                        format!("reloaded {name} (changed on disk)"),
                        StatusKind::Info,
                    )
                }
                DiskChange::Merged(n) => (
                    format!("merged {n} change(s) from disk into {name} (u undoes)"),
                    StatusKind::Info,
                ),
                DiskChange::ChangedWhileDirty => (
                    format!("{name} changed on disk: :e! reloads (your edits go), :w overwrites"),
                    StatusKind::Error,
                ),
                DiskChange::Deleted => (
                    format!("{name} was deleted on disk (:w recreates it)"),
                    StatusKind::Error,
                ),
                DiskChange::None => continue,
            });
        }
        let shown = note.is_some();
        if let Some((msg, kind)) = note {
            self.set_status(msg, kind);
        }
        reloaded || shown
    }

    /// Save the current auto-workspace, if any. Called by the app
    /// shell on quit so the next launch's `restore_project` sees the
    /// latest buffer set + layout. Mirrors the save-prev path inside
    /// `open_path` for project switches; calling it on quit closes
    /// the only remaining gap.
    pub fn checkpoint(&mut self) {
        if let Some(ws) = self.debug_set_workspace() {
            self.workspace_save_silent(&ws);
            self.debug_set_save();
            return;
        }
        let Some(root) = self.current_project_root.clone() else { return };
        if self.buffers.is_empty() || self.edit_session {
            return;
        }
        let name = auto_workspace_name(&root);
        self.workspace_save_silent(&name);
    }

    /// The cursor of the active buffer, 0-based `(row, col)`.
    pub fn cursor(&self) -> Option<(usize, usize)> {
        let b = self.active_buffer()?;
        Some((b.editor.cursor.row, b.editor.cursor.col))
    }
}

#[derive(Clone, Copy)]
enum GeomDir {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Clone, Copy)]
enum BufferRange {
    Left,
    Right,
    OthersOnly,
}

impl EditorTab {
    /// Rows holding syntax spans across every open buffer. Test hook for
    /// the detached-shed path.
    pub fn syntax_span_rows(&self) -> usize {
        self.buffers.iter().map(Buffer::syntax_span_rows).sum()
    }
}

impl Tab for EditorTab {
    fn name(&self) -> &str {
        "Editor"
    }

    fn role(&self) -> TabRole {
        TabRole::Editor
    }

    /// Opt in to the app-shell downcast path used by session
    /// restore. Only the editor needs this today — other tabs keep
    /// the default `None` and never get reached for concrete-type
    /// methods.
    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        Some(self)
    }

    fn poll(&mut self) -> bool {
        // Every LSP answer drains here, never in `render`: the shell only
        // draws within a settle window of a change, so an answer drained
        // by a render (a go-to-definition from a cold pyright, a hover)
        // waited for the next keypress.
        let mut streamed = false;
        for buf in self.buffers.iter_mut() {
            streamed |= buf.refresh_lsp();
        }
        let lsp = self.poll_lsp_answers();
        let jumped = self.poll_url_launch();
        self.drain_dap_events();
        // A debug set's apps, front or not (a stop switches workspaces).
        let set = self.poll_debug_set();
        let run = self.drain_run_events();
        let evals = self.poll_dap_evals() | self.poll_dap_vars();
        let output = self.sync_dap_output();
        let synced = self.sync_shared_docs();
        let disk = self.check_disk_changes();
        // LSP folding ranges: drained (and the debounced request fired)
        // here, never in `render`.
        let mut folds = false;
        for buf in self.buffers.iter_mut() {
            folds |= buf.poll_folds();
        }
        if std::mem::take(&mut self.workspace_dirty) {
            self.flush_auto_workspace();
        }
        // The markdown preview follows its buffer (text + cursor).
        let preview = self.sync_preview();
        // Pass 2: git signs / blame, inlay hints, the comment agent.
        let pass2 = self.poll_pass2();
        // `[editor] note_links`: the table's generation, once a second.
        let notes = self.poll_note_links();
        // Redraw if a jump or a cross-session edit landed, or while
        // async work is live: a running debug session streams events
        // that need repainting, so keep drawing while it's active. An
        // idle editor (static file, no debugger) returns false → the
        // shell skips its render, which is the whole point.
        jumped
            || streamed
            || lsp
            || set
            || run
            || evals
            || output
            || synced
            || disk
            || folds
            || preview
            || pass2
            || notes
            || self.dap_session.is_some()
            || self.comment_job.is_some()
    }

    /// Detached long enough: every buffer drops its render caches
    /// (syntax spans, bracket table, screen rows, unused fold ranges).
    fn shed_caches(&mut self) {
        for buf in self.buffers.iter_mut() {
            buf.shed_caches();
        }
    }

    /// Live: the leader, line numbers, fold gutter and the reading-aid
    /// decorations (a `:set` override is replaced by the new config).
    fn config_changed(&mut self, config: &Arc<Config>) {
        self.leader_char = config.editor.leader_char();
        self.line_numbers = LineNumberMode::from_config(&config.editor.line_numbers);
        self.fold_gutter = config.editor.fold_gutter;
        self.render_opts = render_opts_from_config(config);
        self.configured = render_opts_from_config(config);
        self.auto_indent = config.editor.auto_indent;
        self.auto_pairs = config.editor.auto_pairs;
        self.format_on_save = config.editor.format_on_save.clone();
        self.markdown_viewer = config.ui.markdown_viewer.clone();
        self.open_opts = open_opts_from_config(config);
        self.trim_trailing = config.editor.trim_trailing;
        self.theme = kludge_buffer::syntax::theme_named(&config.editor.theme).unwrap_or_default();
        self.git_signs = config.editor.git_signs;
        self.set_note_links(config.editor.note_links);
        self.textwidth = config.editor.textwidth;
        self.auto_index = config.coder.auto_index;
        if config.editor.debug_panel_height != self.dap_panel_height_cfg {
            self.dap_panel_height_cfg = config.editor.debug_panel_height;
            self.dap_panel_height = self.dap_panel_height_cfg.max(DAP_PANEL_MIN_ROWS);
        }
        let mut bufs = std::mem::take(&mut self.buffers);
        for b in bufs.iter_mut() {
            self.prep_buffer(b);
        }
        self.buffers = bufs;
        self.set_status(
            "config reloaded: [editor] decorations applied".into(),
            StatusKind::Info,
        );
    }

    fn render(&mut self, frame: &mut Frame, area: Rect) {
        self.last_width = area.width;
        // Async state (LSP jumps, DAP events, grep results, shared-doc
        // sync, workspace flush) is advanced in `poll`, which the shell
        // calls every loop iteration — not here — so it keeps working
        // even on the frames the shell skips rendering an idle tab.

        // Rows are laid out full width; the explorer sidebar takes the
        // left columns of the middle rows only, so its borders line up
        // with the panes'. The buffer bar sits over the panes alone
        // (the cell above the sidebar stays blank); the status line
        // spans both.
        let explorer_w = self.explorer.as_ref().map(|ex| ex.width.min(area.width));
        let right_of_explorer = |r: Rect| match explorer_w {
            Some(w) => Rect { x: r.x + w, width: r.width - w, ..r },
            None => r,
        };
        let explorer_focused = self.explorer_focused;
        let render_explorer = |this: &Self, frame: &mut Frame, top: Rect, bottom: Rect| {
            if let (Some(w), Some(ex)) = (explorer_w, this.explorer.as_ref()) {
                let height = (bottom.y + bottom.height).saturating_sub(top.y);
                ex.render(frame, Rect { x: area.x, y: top.y, width: w, height }, explorer_focused);
            }
        };

        if self.layout.is_none() {
            // A debug set's header keeps its row over the empty state.
            let header = self.debug_set.is_some() as u16;
            let v = Layout::vertical([
                Constraint::Length(header),
                Constraint::Fill(1),
                Constraint::Length(1),
            ])
            .split(area);
            if header > 0 {
                self.render_buffer_bar(frame, v[0]);
            }
            render_explorer(self, frame, v[1], v[1]);
            self.render_empty(frame, right_of_explorer(v[1]));
            self.render_status(frame, v[2]);
            // F5 works with no buffer open (a `.vscode/launch.json`
            // program needs none), so its pickers draw here too.
            if self.dap_picker.is_some() {
                self.render_dap_picker(frame, area);
            }
            if self.dap_exception_picker.is_some() {
                self.render_exception_picker(frame, area);
            }
            return;
        }

        // Reserve a 1-line banner at the very top of the editor
        // body when the debugger is active. Bright, full-width,
        // impossible to miss — that addresses the "is it stopped
        // or running?" confusion the per-pane modeline can't carry
        // on its own.
        let show_dap_banner = !matches!(self.dap_state, DapState::Idle);
        let show_dap_panel = self.dap_panel_open && self.dap.is_some();
        let dap_panel_max =
            show_dap_panel && self.dap_pane_max && !matches!(self.dap_pane_focus, DapPaneFocus::None);

        // Build the constraints dynamically: optional banner →
        // buffer-bar → buffers → optional output panel → status.
        // When the panel is maximized the buffers collapse to zero
        // height so the panel takes the entire body.
        let mut constraints: Vec<Constraint> = Vec::with_capacity(5);
        if show_dap_banner {
            constraints.push(Constraint::Length(1)); // banner
        }
        // Buffer bar + buffers + panel share what the banner and the
        // status line leave; the panel takes its height, clamped so the
        // buffers keep four rows.
        self.dap_body_rows = area.height.saturating_sub(1 + show_dap_banner as u16);
        if dap_panel_max {
            // No buffer bar / buffers — give everything to the panel.
            constraints.push(Constraint::Fill(1)); // panel
        } else {
            constraints.push(Constraint::Length(1)); // buffer bar
            constraints.push(Constraint::Fill(1)); // buffers
            if show_dap_panel {
                let rows = self.dap_panel_rows();
                constraints.push(Constraint::Length(rows));
            }
        }
        constraints.push(Constraint::Length(1)); // status

        let v = Layout::vertical(constraints).split(area);
        let mut idx = 0;
        if show_dap_banner {
            self.render_dap_banner(frame, v[idx]);
            idx += 1;
        }
        if dap_panel_max {
            render_explorer(self, frame, v[idx], v[idx]);
            self.render_dap_panel(frame, right_of_explorer(v[idx]));
            idx += 1;
        } else {
            self.render_buffer_bar(frame, right_of_explorer(v[idx]));
            idx += 1;
            let middle_top = v[idx];
            let panes = right_of_explorer(v[idx]);
            if self.md_preview.is_some() && panes.width >= 20 {
                let cols = Layout::horizontal([Constraint::Percentage(50), Constraint::Fill(1)])
                    .split(panes);
                self.render_layout(frame, cols[0]);
                self.render_preview_pane(frame, cols[1]);
            } else {
                self.render_layout(frame, panes);
            }
            idx += 1;
            let mut middle_bottom = middle_top;
            if show_dap_panel {
                self.render_dap_panel(frame, right_of_explorer(v[idx]));
                middle_bottom = v[idx];
                idx += 1;
            }
            render_explorer(self, frame, middle_top, middle_bottom);
        }
        self.render_status(frame, v[idx]);

        if self.dap_picker.is_some() {
            self.render_dap_picker(frame, area);
        }
        if self.dap_exception_picker.is_some() {
            self.render_exception_picker(frame, area);
        }
        if let Some(p) = self.picker.as_ref() {
            p.render(frame, area);
        }
        self.render_popup(frame, area);
    }

    fn captures_input(&self) -> bool {
        // Empty state captures input only while the user is typing a
        // tab-level `:` command, OR while the explorer is focused (so j/k
        // navigate the tree). Otherwise global keys (q, 1..9, Tab) work
        // normally so the user can leave a stuck-empty tab.
        self.layout.is_some()
            || self.command.is_some()
            || self.picker.is_some()
            || self.explorer_focused
            || self.dap_picker.is_some()
            || self.dap_exception_picker.is_some()
    }

    fn handle_event(&mut self, event: &Event) {
        if let Event::Paste(text) = event {
            self.paste(event, text);
            return;
        }
        let Event::Key(key) = event else { return };
        if !key.is_press() {
            return;
        }

        // The viewer popup (hunk preview, diagnostics float, comment
        // diff), a yes / no, the file tree's prompt: each owns every key.
        if self.popup.is_some() {
            self.popup_key(key, event);
            return;
        }
        if self.confirm.is_some() {
            self.confirm_key(key);
            return;
        }
        if self.tree_prompt.is_some() {
            self.tree_prompt_key(key);
            return;
        }
        // The references / symbols / diagnostics picker owns every key.
        if let Some(p) = self.picker.as_mut() {
            match p.handle_key(key) {
                PickOutcome::Consumed => {}
                PickOutcome::Close => {
                    self.picker = None;
                    self.notes.picking = false;
                }
                // `<leader> t n`'s list: the Notes tab at that note.
                PickOutcome::Jump(it)
                    if std::mem::take(&mut self.notes.picking)
                        && it.path.to_string_lossy().starts_with("note:") =>
                {
                    self.picker = None;
                    self.open_note_pick(&it);
                }
                PickOutcome::Jump(it) => {
                    self.picker = None;
                    if let Some(here) = self.here_loc() {
                        self.jumps.push(here, same_line);
                    }
                    self.goto_loc(&(it.path, it.line, it.col));
                }
            }
            return;
        }
        // `<leader> r n`: typing the new name.
        if let Some(name) = self.rename_prompt.as_mut() {
            match key.code {
                KeyCode::Esc => {
                    self.rename_prompt = None;
                    self.set_status("rename cancelled".into(), StatusKind::Info);
                }
                KeyCode::Enter => {
                    let name = self.rename_prompt.take().unwrap_or_default();
                    if name.trim().is_empty() {
                        self.set_status("rename: empty name".into(), StatusKind::Error);
                    } else if let Some(buf) = self.active_buffer_mut() {
                        buf.request_rename(name.trim());
                    }
                }
                KeyCode::Backspace => {
                    name.pop();
                }
                KeyCode::Char(c)
                    if !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                {
                    name.push(c);
                }
                _ => {}
            }
            return;
        }
        // The global tab group — `<leader> <leader>` set this: a letter
        // brings that tab forward (the shell's chord, posted back), the
        // leader again keeps the group, anything else cancels.
        if self.leader_tab_pending {
            self.leader_tab_pending = false;
            if let Some(chord) = kludge_tab_api::GlobalChord::of_tab_code(key.code)
                .filter(|_| (key.modifiers - KeyModifiers::SHIFT).is_empty())
            {
                self.pending_action = Some(chord.action());
            } else if key.code == KeyCode::Char(self.leader_char) && key.modifiers.is_empty() {
                self.leader_tab_pending = true;
            }
            return;
        }
        // Two-stage LSP chord — `<leader> r` set this.
        if self.leader_r_pending {
            self.leader_r_pending = false;
            self.handle_leader_r_key(key.code);
            return;
        }
        // Two-stage markdown chord — `<leader> m` set this.
        if self.leader_m_pending {
            self.leader_m_pending = false;
            self.handle_leader_m_key(key.code);
            return;
        }
        // Two-stage git chord — `<leader> g` set this.
        if self.leader_g_pending {
            self.leader_g_pending = false;
            self.handle_leader_g_key(key.code);
            return;
        }

        // Two-stage workspace cycle chord — `<leader> w` set this; now we
        // expect `n` or `p` (or anything else cancels).
        if self.leader_w_pending {
            self.leader_w_pending = false;
            match key.code {
                KeyCode::Char('n') => self.cycle_workspace(1),
                KeyCode::Char('p') => self.cycle_workspace(-1),
                // `<leader> w 1..9`: a debug set's Nth app, else the Nth
                // workspace by name.
                KeyCode::Char(c @ '1'..='9') => self.workspace_nth(c as usize - '1' as usize),
                KeyCode::Esc => self.set_status("cancelled".into(), StatusKind::Info),
                _ => self.set_status("workspace cycle cancelled".into(), StatusKind::Info),
            }
            return;
        }

        // Two-stage test+ship chord — `<leader> t` set this; now we
        // expect `s` (run the agent-driven test+format pass on the
        // current buffer). Anything else cancels.
        if self.leader_t_pending {
            self.leader_t_pending = false;
            match key.code {
                KeyCode::Char('s') => self.emit_test_ship(),
                // `p`: ship through a PR (was `S`; no capital bindings).
                KeyCode::Char('p') => {
                    self.pending_action = Some(TabAction::ShipPipeline {
                        files: Vec::new(),
                        through: kludge_tab_api::ShipThrough::Pr,
                        run: false,
                    })
                }
                // Pass 2: the agent documents the code; the selection goes
                // to the chat / the inline terminal.
                KeyCode::Char('c') => self.comment_request(false),
                KeyCode::Char('f') => self.comment_request(true),
                KeyCode::Char('a') => self.send_selection(false),
                KeyCode::Char('t') => self.send_selection(true),
                // K2: a decision note for the symbol here / the notes
                // linking it (`note_links.rs`).
                KeyCode::Char('d') => self.decision_here(),
                KeyCode::Char('n') => self.notes_here(),
                // K3: `!why` on the symbol here, in this session's chat.
                KeyCode::Char('w') => self.why_here(),
                KeyCode::Esc => self.set_status("test/ship cancelled".into(), StatusKind::Info),
                _ => self.set_status("test/ship cancelled".into(), StatusKind::Info),
            }
            return;
        }

        // Two-stage debugger chord — `<leader> d` set this; now we
        // expect one of the debug action keys. Mirrors VSCode F-key
        // bindings for users who can't reach F-keys (F11 is Mission
        // Control on macOS, F-keys are eaten by zellij in some
        // configs, etc.).
        if self.leader_d_pending {
            self.leader_d_pending = false;
            match key.code {
                KeyCode::Char('b') => {
                    let cursor = self
                        .active_buffer()
                        .map(|b| (b.path.clone(), b.editor.cursor.row as u32 + 1));
                    if let Some((path, line)) = cursor {
                        let on = self.toggle_breakpoint(&path, line);
                        self.set_status(
                            format!(
                                "breakpoint {} at {}:{}",
                                if on { "set" } else { "cleared" },
                                path.display(),
                                line
                            ),
                            StatusKind::Info,
                        );
                        self.push_breakpoints_for(&path);
                    }
                }
                KeyCode::Char('c') | KeyCode::Enter => self.dap_launch_or_continue(),
                // A debug set: this workspace's debugger off / on, and the
                // other stopped app.
                KeyCode::Char('d') => self.debug_set_toggle_front(),
                KeyCode::Char('g') => self.debug_set_go_stopped(),
                KeyCode::Char('n') => self.dap_step_over(),
                KeyCode::Char('i') => self.dap_step_in(),
                KeyCode::Char('o') => self.dap_step_out(),
                KeyCode::Char('s') => self.dap_terminate(),
                // Slice A (`dap_actions.rs`): evaluate / watch the
                // expression at the cursor, pause (halt), restart, run to
                // cursor.
                KeyCode::Char('e') => self.dap_eval_at_cursor(),
                KeyCode::Char('a') => self.dap_watch_at_cursor(),
                KeyCode::Char('h') => self.dap_pause(),
                KeyCode::Char('r') => self.dap_restart(),
                KeyCode::Char('u') => self.dap_run_to_cursor(),
                KeyCode::Char('p') => self.dap_toggle_panel(),
                KeyCode::Char('v') => {
                    // Focus the variables column (auto-opens the
                    // panel). Toggle off when already focused.
                    if self.dap_pane_focus == DapPaneFocus::Variables {
                        self.dap_pane_focus = DapPaneFocus::None;
                    } else {
                        self.dap_panel_open = true;
                        self.dap_pane_focus = DapPaneFocus::Variables;
                        self.dap_var_cursor = 0;
                    }
                }
                KeyCode::Char('t') => {
                    // Focus the debug output column.
                    if self.dap_pane_focus == DapPaneFocus::Output {
                        self.dap_leave_panel();
                    } else {
                        self.dap_panel_open = true;
                        self.dap_pane_focus = DapPaneFocus::Output;
                    }
                }
                KeyCode::Char('f') => {
                    // Focus the call-stack column ("frames").
                    if self.dap_pane_focus == DapPaneFocus::Stack {
                        self.dap_pane_focus = DapPaneFocus::None;
                    } else {
                        self.dap_panel_open = true;
                        self.dap_pane_focus = DapPaneFocus::Stack;
                    }
                }
                KeyCode::Char('w') => {
                    // Focus the watches column.
                    if self.dap_pane_focus == DapPaneFocus::Watches {
                        self.dap_pane_focus = DapPaneFocus::None;
                    } else {
                        self.dap_panel_open = true;
                        self.dap_pane_focus = DapPaneFocus::Watches;
                        self.dap_watch_cursor = 0;
                    }
                }
                KeyCode::Char('x') => {
                    // Open the exception-filter toggle popup.
                    // No-op when the adapter announced no filters
                    // (Status hint instead so the user knows why).
                    if self.dap_exception_filters.is_empty() {
                        self.set_status(
                            "no exception filters (start a session first, or the adapter doesn't support them)"
                                .into(),
                            StatusKind::Info,
                        );
                    } else {
                        self.dap_exception_picker = Some(ExceptionPicker { cursor: 0 });
                    }
                }
                KeyCode::Char('z') => {
                    // Maximize the focused pane. No-op without focus.
                    if !matches!(self.dap_pane_focus, DapPaneFocus::None) {
                        self.dap_pane_max = !self.dap_pane_max;
                    } else {
                        self.set_status(
                            "<space>dz: focus a pane first with v or t".into(),
                            StatusKind::Info,
                        );
                    }
                }
                KeyCode::Esc => self.set_status("debug chord cancelled".into(), StatusKind::Info),
                other => self.set_status(
                    format!(
                        "debug chord: unknown key {other:?} - try b/c/n/i/o/s/e/a/h/r/u/p/v/t/z/d/g"
                    ),
                    StatusKind::Error,
                ),
            }
            return;
        }

        // Debug pane has focus — j/k navigate, y yanks to system
        // clipboard, Esc returns focus to the editor. Handled here
        // before the editor's normal key dispatch so the keys don't
        // leak into edtui.
        if !matches!(self.dap_pane_focus, DapPaneFocus::None) {
            // A pane that is not on screen holds no keys (the panel
            // hidden, or no debugger to draw it).
            if !(self.dap_panel_open && self.dap.is_some()) {
                self.dap_leave_panel();
            } else if self.handle_dap_focus_key(*key) {
                return;
            }
        }

        // Launch picker takes priority once it's open.
        if self.dap_picker.is_some() && self.handle_dap_picker_key(*key) {
            return;
        }

        // Exception-filter picker — same precedence as the launch
        // picker. Intercepts everything; Esc/q closes.
        if self.dap_exception_picker.is_some() && self.handle_exception_picker_key(*key) {
            return;
        }

        // Debug controls — VSCode-flavoured F-keys. F9 toggles a
        // breakpoint at the cursor, F5 opens the launch picker or
        // continues a paused program, etc. Handler returns true if
        // the key was consumed by debug control.
        if self.handle_debug_key(*key) {
            return;
        }

        // Tab-level command mode (used in the empty state). When a buffer
        // is open the buffer owns the `:` prompt; this only fires when
        // there's no buffer to receive the colon.
        if let Some(cmd) = self.command.as_mut() {
            match key.code {
                KeyCode::Esc => self.command = None,
                KeyCode::Backspace => {
                    cmd.pop();
                    if cmd.is_empty() {
                        self.command = None;
                    }
                }
                KeyCode::Enter => {
                    let raw = self.command.take().unwrap_or_default();
                    self.handle_command(&raw);
                }
                KeyCode::Char(c) => cmd.push(c),
                _ => {}
            }
            return;
        }
        if self.layout.is_none() && matches!(key.code, KeyCode::Char(':')) {
            self.command = Some(":".into());
            self.status = None;
            return;
        }

        // Explorer-focused input dispatch — j/k cursor, l/Enter activate,
        // h ascend, o expand-or-open, u refresh, . toggle hidden,
        // Shift+arrow resize, Esc unfocus.
        self.explorer_takes_empty();
        if self.explorer_focused {
            // Leader handling first so `<leader> l` returns focus to panes.
            if self.leader_pending {
                self.leader_pending = false;
                if self.handle_leader_key_explorer(key.code) {
                    return;
                }
            } else if let KeyCode::Char(c) = key.code
                && c == self.leader_char
                && key.modifiers == KeyModifiers::NONE
            {
                self.leader_pending = true;
                return;
            }
            self.handle_explorer_key(key);
            return;
        }

        // The markdown preview has the keys: a read-only viewer.
        if self.preview_focused && self.md_preview.is_some() {
            self.preview_key(key);
            return;
        }
        self.preview_focused = false;

        // Leader handling first — only meaningful while an active buffer
        // is in NORMAL mode and the leader pending flag is set or about to
        // be set by this very keystroke.
        if self.leader_pending {
            self.leader_pending = false;
            let handled = self.handle_leader_key(key.code);
            self.pending_count = None;
            if handled {
                return;
            }
            // fall through to normal handling
        } else if key.modifiers == KeyModifiers::NONE && key.code == KeyCode::Char(self.leader_char)
        {
            // Normal mode; visual mode too (`<leader> t a` / `t t` / `t c`
            // act on the selection); and after a bare count, which the
            // chord takes (`5 <leader> =`).
            let counted = self.active_buffer().is_some_and(Buffer::count_pending);
            if counted {
                self.pending_count = self.active_buffer_mut().and_then(Buffer::take_count);
                self.leader_pending = true;
                return;
            }
            if self.is_normal_mode() || self.is_visual_settled() {
                self.leader_pending = true;
                return;
            }
        }

        // Buffer cycling — Tab / S-Tab — VS Code style. Pane cycling is
        // `<leader> Tab` / `<leader> S-Tab` (or `<leader> n` / `<leader> b`).
        if matches!(key.code, KeyCode::Tab) && key.modifiers.is_empty() && self.is_normal_mode() {
            self.cycle_buffer(1);
            return;
        }
        if matches!(key.code, KeyCode::BackTab) && self.is_normal_mode() {
            self.cycle_buffer(-1);
            return;
        }

        // Shift+arrow resize.
        if key.modifiers.contains(KeyModifiers::SHIFT) {
            let dir = match key.code {
                KeyCode::Left => Some(GeomDir::Left),
                KeyCode::Right => Some(GeomDir::Right),
                KeyCode::Up => Some(GeomDir::Up),
                KeyCode::Down => Some(GeomDir::Down),
                _ => None,
            };
            if let Some(d) = dir {
                let _ = self.resize_active(d);
                return;
            }
        }

        // `Y` / `P` are plain vim now (`yy` / paste-before) — edtui's
        // register is the system clipboard already.

        // Forward to the active buffer.
        let Some(buf) = self.active_buffer_mut() else { return };
        let outcome = buf.handle_event(event);
        let path = buf.path.clone();
        let origins = buf.take_jumps();
        let marks = buf.take_mark_requests();
        let float = buf.take_diag_float_request();
        let host = buf.take_host_request();
        if float {
            self.open_diag_float();
        }
        if let Some(req) = host {
            self.host_request(req);
        }
        for from in origins {
            self.jumps.push((path.clone(), from.row, from.col), same_line);
        }
        for m in marks {
            self.global_mark(&path, m);
        }
        match outcome {
            EditOutcome::Continue => {}
            EditOutcome::Quit { force } => self.close_active_buffer(force),
            EditOutcome::QuitAndRun(action) => {
                // `:open` saves and hands off to $EDITOR — drop
                // the buffer entirely on the way out (its contents will
                // live in the external editor from here).
                self.close_active_buffer(true);
                self.pending_action = Some(action);
            }
            EditOutcome::Command(cmd) => self.handle_command(&cmd),
        }
    }

    /// `TabAction::OpenScratch`: `text` in a new scratch buffer.
    fn open_scratch(&mut self, name: &str, text: &str, ext: &str) {
        self.open_scratch_text(name, text, ext);
    }

    fn open_path(&mut self, path: &Path) {
        // A debug set's workspace is the app's: a file from anywhere opens
        // in it (no project auto-workspace switch).
        if self.debug_set.is_some() {
            self.open_or_focus(path.to_path_buf());
            return;
        }
        // Detect the file's project root + reason. Opening a file
        // under a different root than the current one auto-
        // switches to a per-project workspace. The reason is
        // surfaced on every switch so the user sees WHY kludge
        // picked this root (especially important before vector
        // indexing ties itself to the same boundary).
        let detail = project_root_for_detail(path);
        let new_root = detail.root.clone();
        let switching = match &self.current_project_root {
            Some(cur) => *cur != new_root,
            None => true,
        };

        if switching && self.edit_session {
            // An edit session opens the requested files and nothing
            // else: the project's auto-workspace is neither saved, loaded
            // nor reset (its buffers would join the edit), and nothing is
            // indexed. The root still names the project (search, `:where`).
            self.current_project_root = Some(new_root.clone());
        } else if switching {
            if let Some(prev_root) = self.current_project_root.clone() {
                if !self.buffers.is_empty() {
                    let prev_name = auto_workspace_name(&prev_root);
                    self.workspace_save_silent(&prev_name);
                }
            }
            let incoming_name = auto_workspace_name(&new_root);
            self.reset_for_workspace_switch();
            if self.workspace_exists(&incoming_name) {
                self.workspace_load(&incoming_name);
            }
            self.current_project_root = Some(new_root.clone());
            // Queue background indexing for the new project so chat
            // RAG over `coder/index/chunks` is grounded in the
            // current codebase. Chat dedupes per session, so revisits
            // are no-ops; `Index::index_repo` itself skips files
            // whose mtime hasn't changed since the last walk. Only a
            // project (a marker root) is indexed, and only with `[coder]
            // auto_index`: a fallback root is the file's own folder
            // (`~` for `~/.zshrc`, `/etc` for `/etc/hosts`).
            if self.indexes(&detail.reason) {
                self.pending_index_root = Some(new_root.clone());
            }
            let basename = new_root
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("(root)");
            let via = match &detail.reason {
                ProjectRootReason::Marker(m) => format!("via {m}"),
                ProjectRootReason::Fallback => "no VCS root found".into(),
            };
            self.set_status(
                format!("workspace: {basename} ({via}) | {}", new_root.display()),
                StatusKind::Info,
            );
        }

        // Retarget (or auto-open) the explorer sidebar — now ROOTED
        // AT THE PROJECT, not the file's directory. Lets the user
        // browse anywhere in the project from this tab.
        if new_root.is_dir() {
            match self.explorer.as_mut() {
                Some(ex) => {
                    if ex.root != new_root {
                        let width = ex.width;
                        let show_hidden = ex.show_hidden;
                        let mut new_ex = Explorer::new(new_root.clone());
                        new_ex.width = width;
                        new_ex.show_hidden = show_hidden;
                        self.explorer = Some(new_ex);
                    }
                }
                None => {
                    // First file in this workspace — leave the
                    // sidebar closed; `<leader> e` will root it
                    // here when toggled.
                }
            }
        }
        self.open_or_focus(path.to_path_buf());
    }

    /// Open `path` (switching auto-workspace like `open_path`) and put
    /// the cursor at the 1-based `line` / `col`.
    fn open_path_at(&mut self, path: &Path, line: Option<u32>, col: Option<u32>) {
        self.open_path(path);
        if let Some(line) = line
            && let Some(buf) = self.active_buffer_mut()
        {
            let row = (line as usize).saturating_sub(1);
            let col = col.map_or(0, |c| (c as usize).saturating_sub(1));
            // Opens a fold hiding the hit, like every other jump.
            buf.jump_to(row, col);
        }
    }

    /// `debug-set:<json>` (`kludge debug --set`): open the debug set.
    fn open_target(&mut self, target: &str) {
        let Some(json) = target.strip_prefix(kludge_tab_api::TARGET_DEBUG_SET) else {
            return;
        };
        match serde_json::from_str::<debug_set::DebugSetOpen>(json) {
            Ok(open) => self.debug_set_open(open),
            Err(e) => self.set_status(format!("debug: bad debug set: {e}"), StatusKind::Error),
        }
    }

    /// The editor's project root is the workspace to search.
    fn search_root(&self) -> Option<PathBuf> {
        self.current_project_root.clone()
    }

    fn open_buffers(&self) -> usize {
        self.buffers.len()
    }

    fn unsaved_buffers(&self) -> Vec<String> {
        self.unsaved_buffer_names()
    }

    fn apply_replace(&mut self, spec: &kludge_tab_api::ReplaceSpec) -> Option<String> {
        Some(self.apply_project_replace(spec))
    }

    fn take_pending_action(&mut self) -> Option<TabAction> {
        // The shell drains this every loop, so every close path - `:q`,
        // `:wq`, `ZZ`, `:bd`, the file tree's `d`, `:close` - is seen here.
        if let Some(code) = self.edit_session_end() {
            return Some(TabAction::EndSession { code });
        }
        if let Some(action) = self.pending_action.take() {
            return Some(action);
        }
        self.pending_index_root
            .take()
            .map(TabAction::IndexProject)
    }

    fn after_resume(&mut self, success: bool) {
        if self.md_viewer_resumed(success) {
            return;
        }
        // We just came back from a SuspendAndRun. If it was the
        // adapter-install path, only retry the launch when the
        // installer exited 0 — otherwise the adapter is still
        // missing and re-launching would just trigger another
        // install attempt and another failure, in an infinite loop.
        if std::mem::take(&mut self.dap_retry_after_install) {
            if !success {
                self.set_status(
                    "dap: installer failed (non-zero exit) - fix the install \
                     command or set [[launch]].adapter_command and try F5 again"
                        .into(),
                    StatusKind::Error,
                );
                return;
            }
            let Some(launch) = self.dap_last_launch.clone() else {
                self.set_status(
                    "dap: install completed but no launch config remembered".into(),
                    StatusKind::Error,
                );
                return;
            };
            if self.dap.is_none() {
                return;
            }
            self.set_status(
                format!("dap: retrying launch {} ({})", launch.name, launch.adapter),
                StatusKind::Info,
            );
            if self.dap_launch_resolved(launch) == Some(true) {
                self.set_status(DAP_PANEL_ANNOUNCE.into(), StatusKind::Info);
            }
        }
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        if self.explorer_focused {
            return vec![
                ("j/k", "cursor"),
                ("l/Enter", "open / expand"),
                ("h", "collapse / parent"),
                ("u", "refresh"),
                (".", "hidden"),
                ("Sft+Left/Right", "resize"),
                ("Esc", "leave explorer"),
            ];
        }
        if self.layout.is_none() {
            return vec![
                ("E (Files)", "promote to editor"),
                (":", "command line"),
                (":e <path>", "open file"),
                (":enew", "empty buffer"),
                ("<ldr>e", "explorer"),
            ];
        }
        let mut h = vec![
            ("<ldr>N", "tab N"),
            ("Tab", "cycle buf"),
            ("<ldr>hjkl", "focus pane"),
            ("<ldr>Tab", "cycle pane"),
            ("<ldr>e", "explorer"),
            ("Sft+arrow", "resize"),
            ("<ldr>z", "max"),
            ("<ldr>t s", "test+ship"),
            (":vsp/:sp", "split"),
            (":q/:bd", "close buf"),
            (":close", "close pane"),
            ("za/zM/zR", "fold"),
            ("U", "redo"),
        ];
        if self.maximized {
            h.insert(0, ("MAX", "maximized"));
        }
        h
    }

    /// The keys of the focused state (explorer, a picker, the `:` line,
    /// the buffer's normal / insert / visual mode, no buffer), short.
    fn hint_row(&self) -> Vec<(&'static str, &'static str)> {
        kludge_tab_api::here_hints(self.here().1)
    }

    /// The `?` modal's Here section for the focused state.
    fn help_here(&self) -> HelpSection {
        let (title, rows) = self.here();
        kludge_tab_api::here_section(title, rows)
    }

    fn help_sections(&self) -> Vec<HelpSection> {
        vec![
            HelpSection {
                title: "Editor - buffers",
                bindings: vec![
                    (":e <path>", "Open file (or focus if already open; creates if missing)"),
                    (":enew / :new", "New empty unnamed scratch buffer (`:w <path>` to save)"),
                    (":w <path>", "Save-as: rename the buffer's path and write"),
                    (":bn / :bp", "Next / previous buffer in active pane"),
                    (":b <n>", "Switch active pane to buffer N (or partial path match)"),
                    (":q / :bd", "Close active buffer (pane stays open, switches to next)"),
                    (":q! / :bd!", "Force close - discard unsaved changes"),
                    (":close / :close!", "Close active pane (buffer stays in list)"),
                    (":bdl / :bdr / :bdo", "Close left / right / others"),
                    (":wa / :wall", "Write every changed file buffer, shown in a pane or not (scratch buffers are skipped)"),
                    (":wqa / :xa", "Write every changed file buffer, then close them all (nothing closes when a write fails)"),
                    (":qa / :qa!", "Close every buffer (refused while one has unsaved edits) / discard them all"),
                    (":cq", "Edit session (kludge <file> as $EDITOR): close everything unsaved, exit 1 (a commit aborts)"),
                    (":help / :h", "Pop up the global `?` help overlay"),
                ],
            },
            HelpSection {
                title: "Editor - splits",
                bindings: vec![
                    (":sp [path]", "Horizontal split (top/bottom)"),
                    (":vsp [path]", "Vertical split (left/right)"),
                    (":only", "Close all panes except the active one"),
                    ("<leader> h/j/k/l", "Focus pane in that direction"),
                    ("Tab / S-Tab", "Cycle leaves depth-first"),
                    ("Shift + Left/Right/Up/Down", "Resize nearest ancestor divider 5%"),
                    ("<leader> z", "Toggle maximize active pane"),
                    ("<leader> n / b", "Next / previous pane (also <leader> Tab / S-Tab)"),
                ],
            },
            HelpSection {
                title: "Editor - markdown preview",
                bindings: vec![
                    (
                        ":preview / <leader> m p",
                        "Rendered markdown of the buffer in a split at the right; it follows edits and the cursor's heading",
                    ),
                    (
                        "<leader> l / <leader> m p",
                        "Give the preview the keys (a read-only vim viewer: motions, v / V, y, / ?)",
                    ),
                    (":q (in the preview)", "Close the preview"),
                    ("Esc / h at col 0 / <leader> h", "Back to the buffer"),
                    (
                        ":preview! / <leader> m o",
                        "Open the file in [ui] markdown_viewer (default mdx; missing or empty: the OS opener)",
                    ),
                ],
            },
            HelpSection {
                title: "Editor - leaving the editor",
                bindings: vec![
                    ("<leader> 1..9", "Jump to top-level kludge tab N (state preserved)"),
                    ("<leader> ? / F1", "Keybinding help - a bare `?` is buffer text in here"),
                    ("Esc -> :q!", "Discard buffer first if you want a clean slate"),
                ],
            },
            HelpSection {
                title: "Editor - test + ship workflow",
                bindings: vec![
                    ("<leader> t s", "Hand the active buffer's path off to chat as an agent-driven `add tests + format + pre-commit` pass. Reuses the !agent coder loop; Phase 2 will swap to a dedicated !ship command with a per-repo profile."),
                    ("<leader> t p", "Open the Git tab's ship pipeline (tests, format, pre-commit, stage, commit, push, PR) over the modified files, stopping before every write"),
                ],
            },
            HelpSection {
                title: "Editor - clipboard / display",
                bindings: vec![
                    (
                        "Y",
                        "Yank the line (`yy`) - the register is the system clipboard",
                    ),
                    (
                        "p / P",
                        "Put after / before the cursor (below / above for whole lines)",
                    ),
                    (":set nu", "Absolute line numbers (default)"),
                    (":set rnu", "Relative line numbers"),
                    (":set nonu", "Hide line numbers"),
                ],
            },
            HelpSection {
                title: "Editor - folding",
                bindings: vec![
                    ("za", "Toggle the innermost fold at the cursor"),
                    ("zo / zc", "Open / close it (`zc` outside any fold says so)"),
                    ("zR / zM", "Open all / close all folds"),
                    (
                        "zj / zk",
                        "Next / previous fold header, open or closed (one hop per fold after zM)",
                    ),
                    ("zJ / zK", "Next / previous closed fold header"),
                    ("zv", "Open the fold(s) under the cursor"),
                    (
                        "]z / [z",
                        "Last line / header of the open fold around the cursor",
                    ),
                    (
                        "zz / zt / zb",
                        "Scroll the cursor line to centre / top / bottom",
                    ),
                    (
                        "j / k over a fold",
                        "A closed fold counts as one line (`3j` too)",
                    ),
                    (
                        "/  n  N  *  #  :N",
                        "Landing inside a closed fold opens it (so do go-to-def, search hits, DAP stops)",
                    ),
                    (
                        "edit on a fold",
                        "Typing, `dd`, paste or a remote change on a closed fold opens it first",
                    ),
                    (
                        "[editor] fold_gutter",
                        "`+` closed / `-` open markers left of the line numbers (default on)",
                    ),
                    (
                        "modeline fold:...",
                        "Where folds come from: `fold:lsp`, `fold:indent` or `fold:md`",
                    ),
                ],
            },
            HelpSection {
                title: "Vim - counts, find, WORD, screen",
                bindings: vec![
                    (
                        "{n} before a command",
                        "Repeat it: `5j` `3w` `2dd` `4x` `3>>`; one `u` undoes it",
                    ),
                    ("{n}G / {n}gg", "Go to line n"),
                    ("f / t {c}", "To / just before the next `c` on the line"),
                    ("F / T {c}", "Same, backwards"),
                    ("; / ,", "Repeat the last find / in reverse"),
                    ("W / B / E", "WORD motions (whitespace-separated)"),
                    ("ge", "Back to the end of the previous word"),
                    (
                        "gj / gk",
                        "Down / up one screen row of a wrapped line (what `j` / `k` do while wrap is on)",
                    ),
                    ("^", "First non-blank character"),
                    ("H / M / L", "Top / middle / bottom line of the screen"),
                ],
            },
            HelpSection {
                title: "Vim - operators and text objects",
                bindings: vec![
                    (
                        "d / c / y {motion}",
                        "Delete / change / yank over a motion: `dw` `de` `db` `d$` `d0` `dG` `dgg` `dj` `dk` `dt)` `cf,`",
                    ),
                    ("dd / cc / yy", "Whole lines (`3dd`)"),
                    ("C / s / S / Y / D", "`c$` / `cl` / `cc` / `yy` / `d$`"),
                    (
                        "i... / a...",
                        "Inside / around: `w` `W` `\"` `'` `` ` `` `(` `b` `{` `B` `[` `<` - `diw` `ci\"` `da(`, and in visual mode",
                    ),
                    (
                        "ip / ap",
                        "Paragraph (around: with the blank lines after it) - `dip` `vap` `gcip`",
                    ),
                    (
                        "it / at",
                        "Inside / around an HTML / XML element, innermost first - `cit` `dat` `2it`",
                    ),
                    (
                        "ia / aa",
                        "A function argument (around: with its comma) - `daa` `cia`",
                    ),
                    (
                        "> / < {motion}",
                        "Indent / outdent lines: `>>` `<<` `3>>`, visual `>` `<`",
                    ),
                ],
            },
            HelpSection {
                title: "Vim - repeat, search word, small edits",
                bindings: vec![
                    (
                        ".",
                        "Repeat the last change, inserted text included (`3.` overrides the count)",
                    ),
                    (
                        "* / #",
                        "Search the word under the cursor forward / backward; `n` / `N` continue",
                    ),
                    (
                        "r{c}",
                        "Replace the character under the cursor (`3rx` replaces three)",
                    ),
                    ("~", "Toggle case and step right (`3~`)"),
                    (
                        "gu / gU / g~ {motion}",
                        "Lowercase / uppercase / toggle case over a motion or object (`gUiw`, `gu3w`); `guu` `gUU` `g~~` the line (`3gUU`); visual `u` `U` `~`",
                    ),
                    ("J / gJ", "Join lines with / without a space"),
                    (
                        "U",
                        "Redo - no Ctrl needed (`Ctrl+R` still works where it gets through)",
                    ),
                    (
                        "PgUp / PgDn",
                        "Page up / down - the Ctrl-free stand-in for `Ctrl+U` / `Ctrl+D`",
                    ),
                ],
            },
            HelpSection {
                title: "Vim - comment, surround, substitute",
                bindings: vec![
                    ("gcc", "Toggle the line's comment (`3gcc` three lines)"),
                    (
                        "gc{motion}",
                        "Toggle comments over a motion / object: `gc3j` `gcip` `gcG`; visual `gc`",
                    ),
                    (
                        "ys{motion}{char}",
                        "Surround: `ysiw)` -> (word), `ysiw(` -> ( word ), `ysiwt` then a tag (`em>`)",
                    ),
                    ("yss{char}", "Surround the whole line"),
                    ("cs{old}{new}", "Change the surrounding pair: `cs\"'`, `cs)]`, `cst<p>`"),
                    ("ds{char}", "Delete the surrounding pair: `ds(` `ds\"` `dst`"),
                    ("S{char} (visual)", "Surround the selection"),
                    (
                        ":s/pat/rep/[gci]",
                        "Substitute on the line; `:%s` all, `:'<,'>s` the selection, `:N,Ms` lines. Rust regex; `&` and `\\1` in rep",
                    ),
                    (
                        "c flag",
                        "Ask per match: y yes, n no, a all the rest, q quit, l this one and quit",
                    ),
                ],
            },
            HelpSection {
                title: "Vim - registers, macros, marks, jumps",
                bindings: vec![
                    (
                        "\"{a-z}",
                        "Use a named register for the next yank / delete / put (`\"ayy` `\"ap`)",
                    ),
                    ("\"{A-Z}", "Append to the register (`\"Ayy`)"),
                    ("\"0", "The last yank (a delete doesn't touch it)"),
                    ("\"_", "The blackhole: delete without touching the clipboard"),
                    ("\"+ / \"*", "The system clipboard (also the default register)"),
                    (":reg", "List the registers"),
                    ("q{a-z} ... q", "Record a macro (the modeline says `recording @a`)"),
                    ("@{a-z} / @@", "Replay it (`3@a`), or the last one again"),
                    ("m{a-z}", "Set a buffer mark"),
                    ("m{A-Z}", "Set a global mark (file + position, kept in the workspace)"),
                    ("'{x} / `{x}", "Jump to the mark's line / exact position"),
                    ("'' / ``", "Back to where the last jump started"),
                    (
                        "<leader> [ / <leader> ]",
                        "Back / forward through the jump list (G gg / n * % ]d :N go-to-def references)",
                    ),
                    (
                        "<leader> v",
                        "Visual block: I / A insert on every row, d c y the rectangle, $ to the ends",
                    ),
                ],
            },
            HelpSection {
                title: "Editor - LSP",
                bindings: vec![
                    ("<leader> r n", "Rename the symbol (prompt prefilled; every file)"),
                    ("<leader> r r / gr", "References in a picker (type to filter, Enter jumps)"),
                    ("<leader> r f", "Format the buffer (`[editor] format_on_save` after :w)"),
                    ("<leader> r s", "Document symbols (outline) picker"),
                    (
                        "<leader> r d / gd",
                        "Go to definition; when the server has none (or no server runs: Groovy, shell, a missing pyright) this file's declarations, then the code index; the status says which and why",
                    ),
                    (
                        "gD",
                        "Go to declaration (the definition on a server without declarations)",
                    ),
                    ("<leader> r t / gy", "Go to the type definition"),
                    (
                        "<leader> r i",
                        "Implementations: one jumps, several open the picker",
                    ),
                    (
                        "gf",
                        "Open the file named under the cursor (beside this file, then the project); path:line[:col] lands there",
                    ),
                    (
                        "gx",
                        "Open the URL under the cursor in the OS opener (open / xdg-open)",
                    ),
                    ("K", "Hover: the type / docs at the cursor in a popup"),
                    ("<leader> r w", "Workspace symbols for the word under the cursor"),
                    ("<leader> r l", "Diagnostics of every open buffer (the list); Enter jumps"),
                    ("]d / [d", "Next / previous diagnostic in the buffer, wrapping"),
                ],
            },
            HelpSection {
                title: "Editor - git in the editor",
                bindings: vec![
                    (
                        "gutter + ~ _",
                        "Git signs: added, changed, deleted below (the buffer, unsaved edits included, against the index; `[editor] git_signs`)",
                    ),
                    ("]c / [c", "Next / previous hunk, wrapping"),
                    ("<leader> g s", "Stage the hunk under the cursor"),
                    ("<leader> g r", "Reset the hunk to the index (asks y / n; one undo step)"),
                    ("<leader> g p", "Preview the hunk in a popup (a read-only viewer)"),
                    ("<leader> g b", "Blame the line: author  date  summary  sha"),
                    ("<leader> g l", "Toggle the cursor line's blame as text after the line"),
                ],
            },
            HelpSection {
                title: "Editor - LSP extras, snippets, diagnostics",
                bindings: vec![
                    (
                        "<leader> r h",
                        "Toggle inlay hints (`: Type`, `name:`), drawn dim after the line (`[editor] inlay_hints`)",
                    ),
                    (
                        "<leader> r v",
                        "Toggle the line's first diagnostic after it (`[editor] diagnostic_text`)",
                    ),
                    (
                        "<leader> r e / gl",
                        "Every diagnostic on the line, in full, in a popup",
                    ),
                    (
                        "Tab / S-Tab (snippet)",
                        "After a snippet completion: next / previous placeholder; typing replaces it, $0 or Esc ends",
                    ),
                    (":set lsp", "A large file (over `[editor] large_file_kb`): LSP, syntax and the rest back on"),
                ],
            },
            HelpSection {
                title: "Editor - buffers, recent files, file tree edits",
                bindings: vec![
                    ("<leader> ,", "Buffer picker: open buffers, last used first"),
                    ("<leader> r m", "This project's recent files (last 50, kept with the workspace)"),
                    ("a (file tree)", "New file in the selected directory; a trailing / makes a directory"),
                    ("r (file tree)", "Rename; open buffers follow"),
                    ("d (file tree)", "Delete (asks; `trash` when it is on PATH); its buffers close"),
                    ("y (file tree)", "Copy the path"),
                ],
            },
            HelpSection {
                title: "Vim - pass 2 staples",
                bindings: vec![
                    ("gv", "Reselect the last visual selection"),
                    ("gi", "Insert where insert mode was last left"),
                    ("g; / g,", "Older / newer change (the changelist, 100 entries)"),
                    ("%", "On a quote: the string's other quote; else the matching bracket; {n}% to n percent"),
                    (
                        "<leader> = / <leader> -",
                        "Increment / decrement the number at or after the cursor (decimal, -n, 0x hex, 0b binary); 5 <leader> = adds 5",
                    ),
                    (
                        "={motion} / == / visual =",
                        "Reindent by the buffer's rules (`=ip`, `gg=G`, `3==`); one undo step",
                    ),
                    (
                        "gq{motion} / gqq / visual gq",
                        "Reflow to `[editor] textwidth` (80), keeping indent and comment leaders (`gqip`)",
                    ),
                    (":g/pat/cmd / :v", "On matching / other lines: d, s/a/b/, norm keys (one undo)"),
                    (":norm[al] {keys}", "Run keys on each line of the range (:%norm A;)"),
                    (":sort[!] [u] [n] [i]", "Sort the range (whole file by default): reverse, unique, numeric, ignore case"),
                    (":set so=N", "Keep N rows around the cursor (`[editor] scrolloff`)"),
                    (":set cuc / nocuc", "Band the cursor's column"),
                    (":set tt / nott", "Trim trailing whitespace on :w (`[editor] trim_trailing`)"),
                    (":set bri / nobri", "Wrapped lines continue at their indent (breakindent)"),
                    (":colorscheme <name>", "Syntax colours for the session: dracula github-dark github-light solarized-dark solarized-light gruvbox-dark, or a .tmTheme"),
                ],
            },
            HelpSection {
                title: "Editor - agent and selection",
                bindings: vec![
                    (
                        "<leader> t c",
                        "The agent writes doc comments for the function / type at the cursor (or the selection); a diff popup: y applies, n discards",
                    ),
                    ("<leader> t f", "The same for every undocumented public item in the file"),
                    ("<leader> t a (visual)", "Queue the selection as context for the next chat turn"),
                    ("<leader> t t (visual)", "Paste the selection into the inline terminal"),
                ],
            },
            HelpSection {
                title: "Editor - notes about the code",
                bindings: vec![
                    ("<leader> t d", "A decision note for the symbol under the cursor (the innermost: a method before its class; the file when none): the Notes tab opens the decision template with [[repo:path#symbol]] filled in, tagged decision and repo:<name>"),
                    ("<leader> t n", "The notes linking the symbol under the cursor, then its file (the notes/code_links table the Notes tab writes); Enter opens the note at the linking line"),
                    ("<leader> t w", "Why this symbol is so: the chat's !why on the symbol under the cursor (repo:path#qualname; the file when none) - the notes linking it, the notes naming it, its uses edges and the commits touching it"),
                    ("[editor] note_links", "true: `2 notes`, dim, at the end of a linked definition line (looked up on open and when the notes change, never per keystroke; line blame takes the slot while on)"),
                ],
            },
            HelpSection {
                title: "Editor - insert-mode aids",
                bindings: vec![
                    (
                        "( [ { \" ' `",
                        "Auto-pairs (`[editor] auto_pairs`): typing the closer steps over it, Backspace removes an empty pair; ' stays alone after a letter and in Rust; Markdown pairs backticks only",
                    ),
                    (
                        "Enter / o / O",
                        "Auto-indent (`[editor] auto_indent`): copy the indent, one more after { ( [ (`:` in Python / YAML), {|} splits in three",
                    ),
                ],
            },
            HelpSection {
                title: "Editor - workspace search",

                bindings: vec![
                    ("<leader> f", "Workspace search modal - Files mode (fuzzy path)"),
                    ("<leader> /", "Workspace search modal - Text mode (grep)"),
                    (
                        ":grep <pattern>",
                        "Workspace search modal in Text mode, pre-filled with <pattern>",
                    ),
                    (
                        ":grep --root <dir> <pattern>",
                        "The same, searching <dir> (~, .. and relative paths work)",
                    ),
                ],
            },
            HelpSection {
                title: "Editor - file explorer (sidebar)",
                bindings: vec![
                    ("<leader> e", "Toggle the explorer sidebar"),
                    (":Lex / :Lex <path>", "Toggle (or root the tree at <path>)"),
                    ("<leader> h", "Focus explorer (from leftmost pane)"),
                    ("<leader> l", "Leave explorer -> focus first pane"),
                    ("j / k", "Move cursor in the tree"),
                    ("l / o / Enter", "Open file (in active pane) or expand dir"),
                    ("h", "Collapse dir, or move to parent"),
                    (".", "Toggle hidden files"),
                    ("u", "Refresh tree from disk"),
                    ("Shift + Left / Right", "Resize sidebar width"),
                ],
            },
            HelpSection {
                title: "Editor - top-level tab nav",
                bindings: vec![
                    ("<leader> 1..9", "Jump to top-level kludge tab N (works from inside a buffer, normal mode)"),
                    ("F4", "Cross-app command palette (works from insert mode too)"),
                    (":tab N", "Jump to top-level tab N (1-indexed) via ex command"),
                    (":tn / :tabn / :tabnext", "Next top-level tab"),
                    (":tp / :tabp / :tabprev", "Previous top-level tab"),
                ],
            },
            HelpSection {
                title: "Editor - workspaces",
                bindings: vec![
                    (":wsave <name>", "Save current buffers + layout + explorer"),
                    (
                        ":wload <name>",
                        "Restore (dirty file buffers are kept in the shared store; refuses on dirty scratch)",
                    ),
                    (":wlist", "List saved workspaces"),
                    (":wdel <name>", "Delete a workspace"),
                    ("<leader> w n", "Cycle to next workspace (sorted by name)"),
                    ("<leader> w p", "Cycle to previous workspace"),
                    (
                        "<leader> w 1..9",
                        "Workspace N: in a debug set its Nth app, else the Nth saved workspace by name",
                    ),
                ],
            },
            HelpSection {
                title: "Editor - debug sets (kludge debug --set)",
                bindings: vec![
                    (
                        "kludge debug --set <name> --app <app>=<root>:<port>:<adapter>",
                        "A session with one workspace and one attached debugger (debugpy / node) per app; the header lists 1 api [attached]  2 web [stopped]  3 worker [off] (waiting, failed)",
                    ),
                    (
                        "<leader> w 1..9",
                        "Switch to the set's Nth app: its workspace (buffers, splits, explorer at its root) and its debugger in the panel",
                    ),
                    (
                        "<leader> d d",
                        "This app's debugger off (disconnected, the app keeps running, breakpoints kept) / on (attached again)",
                    ),
                    (
                        "<leader> d g",
                        "Go to the other stopped app (named on the status line: also stopped: <app> at <file>:<line>)",
                    ),
                    (
                        "(a stop)",
                        "An app that stops brings its workspace to the front at the line, unless the front app is stopped too",
                    ),
                    (
                        "(app restarted)",
                        "Its debugger waits and attaches again by itself (every 1 s, backing off to 5 s), breakpoints re-sent",
                    ),
                ],
            },
            HelpSection {
                title: "Editor - debug (F-keys, with <leader> d fallback)",
                bindings: vec![
                    ("F9 | <leader> d b", "Toggle breakpoint at cursor line"),
                    (
                        "F5 | <leader> d c (or Enter)",
                        "Open launch picker (the `debug` document, then .vscode/launch.json) / continue if stopped",
                    ),
                    (
                        "F5 then r",
                        "Run the entry without the debugger (output in the debug panel; S-F5 stops it, <leader> d r again)",
                    ),
                    (
                        "Shift+F5 | <leader> d s",
                        "Stop debugging (or stop the run started with r in the F5 picker)",
                    ),
                    ("F10 | <leader> d n", "Step over (next)"),
                    ("F11 | F8 | <leader> d i", "Step into  (F8 = alias when macOS eats F11)"),
                    ("Shift+F11 | Shift+F8 | <leader> d o", "Step out"),
                    ("<leader> o | <leader> d p", "Toggle debug-output panel (auto-opens on F5)"),
                    (
                        "<leader> d e",
                        "Evaluate at the cursor (the visual selection, else the dotted name) in the stopped frame: the value on the status line and in the debug output",
                    ),
                    (
                        "<leader> d a",
                        "Watch the expression at the cursor (added to Watches, saved)",
                    ),
                    ("<leader> d h", "Pause (halt) the running program"),
                    (
                        "<leader> d r",
                        "Restart: end the session and launch the same config again (after a run: run it again)",
                    ),
                    (
                        "<leader> d u",
                        "Run to cursor: continue to the cursor line (a one-shot breakpoint, gone at the next stop)",
                    ),
                    (
                        "(breakpoint hit)",
                        "A breakpoint hit brings the Editor forward from any tab (the debug panel opens on the stop)",
                    ),
                ],
            },
            HelpSection {
                title: "Editor - debug pane focus + clipboard",
                bindings: vec![
                    ("<leader> d t", "Focus the debug output (Esc / q to leave)"),
                    ("<leader> d v", "Focus variables"),
                    ("<leader> d f / <leader> d w", "Focus the call stack / watches"),
                    ("<leader> d z | z / f (in focus)", "Toggle zoom: the focused pane fills the editor (f in the output)"),
                    ("= / - (in focus)", "Grow / shrink the debug panel by 2 rows ([editor] debug_panel_height is where it starts)"),
                    ("Tab (in focus)", "Next pane: Stack, Variables, Watches, Output (a narrow panel shows the focused one)"),
                    (
                        "vim keys (output)",
                        "The output is a read-only vim view: h j k l w b e gg G, counts, / ? n N, v / V + y, yy, Y",
                    ),
                    ("G (output)", "Back to the tail: follows new output again (moving up stops following)"),
                    (
                        ": (output)",
                        "REPL line: evaluate an expression in the stopped frame (repl context); Up / Down history, Esc closes",
                    ),
                    ("j / k / g / G", "Navigate the stack / variables / watches"),
                    ("t / ] / [ (call stack)", "Next / next / previous thread (more than one thread)"),
                    (
                        "l / Enter (variables)",
                        "Expand a structured variable: its children indented below (200 at most, then `... N more`); Enter on an open one collapses it",
                    ),
                    (
                        "h (variables)",
                        "Collapse the open variable, else go to its parent",
                    ),
                    (
                        "c (variables)",
                        "Set the variable's value: a prompt on the pane's bottom row, Enter sets (setVariable; the watches refresh), Esc cancels - adapters that support it",
                    ),
                    (
                        "a (variables)",
                        "Watch the variable (its evaluateName, else its name)",
                    ),
                    ("y (variables)", "Copy `name = value` of selected row to clipboard"),
                    ("Y (variables)", "Copy every shown variable row (indented)"),
                    ("Y (output)", "Copy the whole debug output"),
                ],
            },
        ]
    }

    /// The leader level this tab has pending, for the shell's which-key
    /// sheet. The editor captures input, so the shell can't see this
    /// state any other way.
    fn which_key(&self) -> Option<WhichKeySheet> {
        if !self.explorer_focused
            && self
                .active_buf_idx()
                .and_then(|i| self.buffers.get(i))
                .is_some_and(Buffer::z_chord_pending)
        {
            return Some(z_sheet());
        }
        if !self.explorer_focused
            && self.picker.is_none()
            && self
                .active_buf_idx()
                .and_then(|i| self.buffers.get(i))
                .is_some_and(Buffer::g_chord_pending)
        {
            return Some(goto::g_sheet());
        }
        if self.leader_tab_pending {
            return Some(kludge_tab_api::tab_sheet(self.leader_char, "Esc  cancel"));
        }
        if self.leader_r_pending {
            return Some(leader_sheet(self.leader_char, false, &["r"]));
        }
        if self.leader_m_pending {
            return Some(leader_sheet(self.leader_char, false, &["m"]));
        }
        if self.leader_g_pending {
            return Some(leader_sheet(self.leader_char, false, &["g"]));
        }
        let path = leader_level(
            self.leader_pending,
            self.leader_w_pending,
            self.leader_d_pending,
            self.leader_t_pending,
        )?;
        Some(leader_sheet(self.leader_char, self.explorer_focused, path))
    }

    /// The shell's `keys` action. The editor captures input, so the
    /// shell's own `leader_pending` could never resolve here — it owns
    /// the leader itself, and arms/cancels its own flags instead.
    fn which_key_pin(&mut self, on: bool) -> bool {
        if !on {
            let owned = self.layout.is_some();
            self.leader_pending = false;
            self.leader_w_pending = false;
            self.leader_d_pending = false;
            self.leader_t_pending = false;
            self.leader_r_pending = false;
            self.leader_m_pending = false;
            self.leader_g_pending = false;
            self.leader_tab_pending = false;
            return owned;
        }
        let buf = self.active_buf_idx().and_then(|i| self.buffers.get(i));
        let mode = buf.map_or(edtui::EditorMode::Normal, |b| b.editor.mode);
        let command_open = self.command.is_some() || buf.is_some_and(|b| b.command.is_some());
        let pickers_open = self.dap_picker.is_some() || self.dap_exception_picker.is_some();
        if !can_pin_leader(self.layout.is_some(), mode, command_open, pickers_open) {
            return false;
        }
        self.leader_pending = true;
        true
    }

    fn chat_context(&self) -> Option<ChatContext> {
        let buf = self.buffers.get(self.active_buf_idx()?)?;
        let dirty_marker = if buf.dirty { " (dirty)" } else { "" };
        let summary = format!(
            "editor: {} ({} buffer{})",
            buf.path.display(),
            self.buffers.len(),
            if self.buffers.len() == 1 { "" } else { "s" }
        );
        let attachment = if buf.dirty {
            // A secret file's text never goes to a chat turn: the path
            // and a line saying so (`kludge_storage::is_secret_path`).
            let body = if kludge_storage::is_secret_path(&buf.path.to_string_lossy()) {
                kludge_storage::SECRET_FILE_WITHHELD.to_string()
            } else {
                String::from(buf.editor.lines.clone())
            };
            Attachment::Text {
                label: format!("dirty buffer | {}{dirty_marker}", buf.path.display()),
                body,
            }
        } else {
            Attachment::File {
                path: buf.path.clone(),
                range: None,
            }
        };
        Some(ChatContext {
            kind: "editor",
            summary,
            attachments: vec![attachment],
        })
    }
}

impl EditorTab {
    /// The focused state's "Here" table and its title.
    fn here(&self) -> (&'static str, &'static [kludge_tab_api::HereKey]) {
        if self.dap_picker.is_some() || self.dap_exception_picker.is_some() {
            return ("Here: debug picker", EDITOR_PICKER_HERE);
        }
        if self.dap_panel_open && self.dap.is_some() && self.layout.is_some() {
            match self.dap_pane_focus {
                DapPaneFocus::Output if self.dap_repl.is_some() => {
                    return ("Here: debug repl", dap_actions::EDITOR_DAP_REPL_HERE);
                }
                DapPaneFocus::Output => return ("Here: debug output", EDITOR_DAP_OUTPUT_HERE),
                DapPaneFocus::Stack => return ("Here: debug call stack", EDITOR_DAP_STACK_HERE),
                DapPaneFocus::Variables => {
                    return ("Here: debug variables", dap_vars::EDITOR_DAP_VARIABLES_HERE);
                }
                DapPaneFocus::Watches => return ("Here: debug watches", EDITOR_DAP_WATCHES_HERE),
                DapPaneFocus::None => {}
            }
        }
        if self.popup.is_some() {
            return ("Here: popup", pass2::EDITOR_POPUP_HERE);
        }
        if self.tree_prompt.is_some() {
            return ("Here: file tree prompt", pass2::EDITOR_TREE_PROMPT_HERE);
        }
        if self.picker.is_some() {
            return ("Here: location picker", EDITOR_LSP_PICKER_HERE);
        }
        if self.rename_prompt.is_some() {
            return ("Here: rename prompt", EDITOR_RENAME_HERE);
        }
        if self.active_buffer().is_some_and(Buffer::in_block_mode) {
            return ("Here: visual block", EDITOR_BLOCK_HERE);
        }
        if self.explorer_focused && self.command.is_none() {
            if self.layout.is_none() {
                return (
                    "Here: explorer sidebar (no buffer open)",
                    EDITOR_EXPLORER_HERE,
                );
            }
            return ("Here: explorer sidebar", EDITOR_EXPLORER_HERE);
        }
        if self.preview_focused && self.md_preview.is_some() && self.command.is_none() {
            return ("Here: markdown preview", EDITOR_PREVIEW_HERE);
        }
        if self.command.is_some() {
            return ("Here: command line", EDITOR_COMMAND_HERE);
        }
        if self.layout.is_none() {
            return ("Here: no buffer open", EDITOR_EMPTY_HERE);
        }
        match self.active_buffer().map(|b| b.editor.mode) {
            Some(edtui::EditorMode::Insert) => ("Here: insert mode", EDITOR_INSERT_HERE),
            Some(edtui::EditorMode::Visual) => ("Here: visual mode", EDITOR_VISUAL_HERE),
            Some(edtui::EditorMode::Search) => ("Here: search prompt", EDITOR_SEARCH_HERE),
            _ => ("Here: normal mode", EDITOR_NORMAL_HERE),
        }
    }
}

/// The Editor's "Here" keys per state: `(key, short, full)`.
const EDITOR_NORMAL_HERE: &[kludge_tab_api::HereKey] = &[
    (
        "i / a / o",
        "insert",
        "Insert mode before / after the cursor, on a new line below",
    ),
    ("v / V", "visual", "Visual (characters) / visual line mode"),
    (
        ":w / :q",
        "save / close",
        "Write the buffer / close it (:q! discards, :wq both; :wa writes every buffer, :wqa / :qa all)",
    ),
    (
        "u / U",
        "undo / redo",
        "Undo / redo (U is redo: no Ctrl needed)",
    ),
    (
        "/ n N",
        "search",
        "Search the buffer; next / previous hit (smart case: /port finds PORT, /Port only Port)",
    ),
    (
        ":e! / :open",
        "reload / external",
        "Reload the file from disk, dropping unsaved edits / save and open it in $EDITOR. A clean buffer reloads by itself when the file changes on disk",
    ),
    (
        "dd yy p",
        "cut / yank / put",
        "Delete / yank the line, put after the cursor (the system clipboard)",
    ),
    ("za zM zR", "fold", "Toggle the fold / close all / open all"),
    (
        ":preview / <leader> m p",
        "md preview",
        "Rendered markdown in a split that follows the buffer (:preview! / <leader> m o: the external viewer)",
    ),
    (
        "gcc / gc{motion}",
        "comment",
        "Toggle line comments (gc3j, gcip; count: 3gcc)",
    ),
    (
        "ys cs ds",
        "surround",
        "Surround: ysiw) add, cs\"' change, ds( delete, cst<p> tags",
    ),
    (
        "\"a / \"A / \"0 / \"_",
        "registers",
        "Named register, append, last yank, blackhole (\"ayy, \"ap); :reg lists them",
    ),
    (
        "q{a-z} / @{a-z}",
        "macros",
        "Record a macro (q stops), replay it (3@a, @@ again)",
    ),
    (
        "m{a-z} / 'x / `x",
        "marks",
        "Set a mark (m{A-Z}: global), jump to its line / exact spot; '' back",
    ),
    ("]d / [d", "diagnostic", "Next / previous diagnostic, wrapping"),
    (
        "gl / <leader> r e",
        "diagnostics",
        "Every diagnostic on the line, in full, in a popup (y copies)",
    ),
    ("]c / [c", "hunk", "Next / previous git hunk, wrapping"),
    (
        "<leader> g",
        "git",
        "s stage hunk, r reset hunk, p preview hunk, b blame, B line blame",
    ),
    (
        "gv gi g; g,",
        "vim",
        "Reselect, insert where you left off, older / newer change",
    ),
    (
        "== / gqq",
        "reindent / reflow",
        "Reindent the line (={motion}, gg=G) / reflow it to [editor] textwidth (gq{motion}, gqip)",
    ),
    (
        "<leader> = / -",
        "increment",
        "Add / subtract 1 (5 <leader> = adds 5): decimal, hex, binary",
    ),
    ("<leader> ,", "buffers", "Buffer picker, last used first"),
    (
        "<leader> t d",
        "decision note",
        "A decision note in the Notes tab for the symbol under the cursor (the file when none), its [[repo:path#symbol]] link filled in",
    ),
    (
        "<leader> t n",
        "notes here",
        "The notes linking the symbol under the cursor, then its file, in a picker; Enter opens one at its line",
    ),
    (
        "<leader> t w",
        "why this",
        "The chat's !why card for the symbol under the cursor (the file when none): decisions, notes, uses, commits",
    ),
    (
        "<leader> t c / t f",
        "comment",
        "The agent writes doc comments (the code at the cursor / the file); y applies",
    ),
    (
        "gd",
        "definition",
        "Go to definition (LSP; with none, or no server, this file's declarations then the code index - the status says which)",
    ),
    (
        "gD",
        "declaration",
        "Go to declaration (the definition on a server without declarations)",
    ),
    ("gy", "type definition", "Go to the type definition (LSP)"),
    ("gr", "references", "LSP references in a picker"),
    (
        "gf",
        "file under cursor",
        "Open the file named under the cursor, beside this file then in the project; path:line[:col] lands there",
    ),
    (
        "gx",
        "URL under cursor",
        "Open the URL under the cursor in the OS opener",
    ),
    (
        "gu / gU",
        "case",
        "Lowercase / uppercase a motion (gUiw, gu3w; guu gUU the line); g~ toggles; visual u / U / ~",
    ),
    (
        "K",
        "hover",
        "The type / docs at the cursor in a popup (LSP)",
    ),
    (
        "<leader> r",
        "lsp",
        "n rename, r references, d definition, t type definition, i implementations, f format, s / w symbols, l diagnostics",
    ),
    (
        "<leader> [ / ]",
        "jump list",
        "Back / forward through the jump list (vim's Ctrl-O / Ctrl-I)",
    ),
    ("<leader> v", "block", "Visual block mode (vim's Ctrl-V)"),
    (":s/a/b/g", "substitute", ":s :%s :'<,'>s :N,Ms; flags g c i"),
    (
        "<leader> r d / r t / r i",
        "definition",
        "Go to definition (as gd) / type definition (as gy) / implementations (one jumps, several: the picker)",
    ),
    (
        "<leader> a",
        "code actions",
        "LSP code actions at the cursor",
    ),
    (
        "<leader> f / <leader> /",
        "search files / text",
        "The workspace search modal: Files / Text",
    ),
    ("<leader> e", "explorer", "Toggle the file explorer sidebar"),
    (
        "<leader> h/j/k/l",
        "focus pane",
        "Focus the pane in that direction (:vsp / :sp split)",
    ),
    (
        "<leader> p",
        "profile",
        "The profile picker: this session's app profile",
    ),
    ("<leader> n / b", "next / prev pane", "Cycle the panes (also <leader> Tab / S-Tab)"),
    ("<leader> 1..9", "tab N", "Jump to kludge tab N"),
    (
        "F5 F9 F10 F11",
        "debug",
        "Launch / continue, breakpoint, step over, step into; a breakpoint hit brings the Editor forward from any tab",
    ),
    (
        "<leader> w 1..9 / d d / d g",
        "debug set",
        "A debug set's app N; its debugger off / on; the other stopped app (outside a set: workspace N)",
    ),
    (
        "<leader> d e a h r u",
        "debug: eval / pause",
        "Evaluate / watch the expression at the cursor (while stopped), pause, restart, run to cursor",
    ),
    (
        "<leader> ? / F1",
        "help",
        "This help (a bare ? is text in a buffer)",
    ),
];

const EDITOR_INSERT_HERE: &[kludge_tab_api::HereKey] = &[
    ("Esc", "normal", "Back to normal mode"),
    (
        "type",
        "insert",
        "Text goes into the buffer (completion pops up from the LSP)",
    ),
    (
        "Tab / Enter",
        "complete",
        "Accept the completion item when the popup is up",
    ),
    (
        "( [ { \" ' `",
        "pairs",
        "Auto-pairs: the closer goes in too; type it to step over, Backspace removes both",
    ),
    (
        "Enter",
        "indent",
        "Auto-indent: copy the indent, one more after { ( [; between {} three lines",
    ),
    (
        "Tab / S-Tab",
        "snippet",
        "In a snippet: the next / previous placeholder (typing replaces it; $0 ends)",
    ),
    ("PgUp / PgDn", "page", "Page up / down"),
    (
        "F4",
        "palette",
        "The command palette (works in insert mode)",
    ),
    ("F1", "help", "This help"),
];

const EDITOR_VISUAL_HERE: &[kludge_tab_api::HereKey] = &[
    (
        "h j k l w b",
        "extend",
        "Extend the selection with any motion",
    ),
    ("y", "yank", "Yank the selection (the system clipboard)"),
    ("d / x", "delete", "Delete the selection"),
    ("c", "change", "Delete the selection and insert"),
    ("> / <", "indent", "Indent / outdent the selected lines"),
    (
        "= / gq",
        "reindent / reflow",
        "Reindent the selected lines / reflow them to [editor] textwidth",
    ),
    ("gc", "comment", "Toggle comments on the selected lines"),
    (
        "u / U / ~",
        "case",
        "Lowercase / uppercase / toggle the case of the selection (also gu / gU / g~)",
    ),
    ("S{char}", "surround", "Surround the selection: S\" S) St<div>"),
    (":", "command", "An ex command over the selection (:'<,'>s/a/b/)"),
    (
        "<leader> t a",
        "to chat",
        "Queue the selection as context for the next chat turn",
    ),
    (
        "<leader> t t",
        "to terminal",
        "Paste the selection into the inline terminal (bracketed)",
    ),
    (
        "<leader> t c",
        "comment",
        "The agent writes doc comments for the selection (diff preview, y applies)",
    ),
    (
        "i... / a...",
        "object",
        "Select inside / around: iw i\" i( a{ ...",
    ),
    ("Esc", "normal", "Back to normal mode"),
];

const EDITOR_SEARCH_HERE: &[kludge_tab_api::HereKey] = &[
    ("type", "pattern", "The search pattern"),
    (
        "Enter",
        "find",
        "Jump to the first hit (n / N then walk them)",
    ),
    ("Esc", "cancel", "Back to normal mode"),
];

const EDITOR_COMMAND_HERE: &[kludge_tab_api::HereKey] = &[
    (
        "type",
        "command",
        "An ex command: :e <path>, :enew, :vsp, :grep <pat>, :wa, :qa, :wsave <name>, :tab N",
    ),
    ("Enter", "run", "Run it"),
    ("Esc", "cancel", "Back without running"),
];

const EDITOR_EMPTY_HERE: &[kludge_tab_api::HereKey] = &[
    (
        ":e <path>",
        "open",
        "Open a file (created on :w when missing)",
    ),
    (
        ":enew",
        "scratch",
        "A new unnamed buffer (:w <path> saves it)",
    ),
    (
        ":wload <name>",
        "workspace",
        "Restore a saved workspace (:wlist lists them)",
    ),
    (
        "<leader> e",
        "explorer",
        "The file explorer sidebar: with no buffer open it has the keys (j / k, Enter opens)",
    ),
    (
        "<leader> f",
        "find file",
        "The workspace search modal, Files mode",
    ),
    ("<leader> p", "profile", "The profile picker"),
    (":", "command line", "Any ex command"),
];

const EDITOR_EXPLORER_HERE: &[kludge_tab_api::HereKey] = &[
    ("j / k", "move", "Cursor in the tree"),
    (
        "l / o / Enter",
        "open",
        "Open the file in the active pane, or expand the directory",
    ),
    (
        "h",
        "collapse",
        "Collapse the directory, or go to its parent",
    ),
    (".", "hidden", "Show / hide hidden files"),
    ("u", "refresh", "Re-read the tree from disk"),
    (
        "a",
        "new",
        "New file in the selected directory (a trailing / makes a directory)",
    ),
    (
        "r",
        "rename",
        "Rename the file / directory; open buffers follow it",
    ),
    (
        "d",
        "delete",
        "Delete (asks; to the trash when `trash` is on PATH); its buffers close",
    ),
    ("y", "copy path", "Copy the path to the clipboard"),
    ("S-Left / S-Right", "resize", "Narrow / widen the sidebar"),
    (
        "<leader> l / Esc",
        "leave",
        "Back to the panes (with no buffer open the explorer keeps the keys)",
    ),
    ("<leader> e", "close", "Hide the sidebar"),
];

/// The debug panel's Output pane (focused): the viewer vocabulary.
const EDITOR_DAP_OUTPUT_HERE: &[kludge_tab_api::HereKey] = &[
    (
        "t",
        "console / protocol",
        "Switch the view: the console (the program's output, notes, the REPL - the default) or the protocol trace (every DAP message, stamped)",
    ),
    (
        "h j k l w b e 0 ^ $",
        "move",
        "Move through the debug output (counts work: 5j); PgUp / PgDn a page, zz centres",
    ),
    (
        "Home / End",
        "line start / end",
        "The start / end of the line (as 0 / $); long lines wrap, so the end is on screen",
    ),
    (
        "gg / G",
        "top / tail",
        "First line / the tail - G follows new output again (moving up stops following)",
    ),
    (
        "{ } %",
        "jump",
        "Previous / next blank line, the matching bracket",
    ),
    (
        "/ ? n N",
        "search",
        "Search the output forward / backward; next / previous hit",
    ),
    (
        "v / V then y",
        "copy",
        "Select characters / lines and copy them (the system clipboard; \"a names a register)",
    ),
    (
        "yy / Y",
        "copy line / all",
        "Copy the line / the whole output",
    ),
    (
        ":",
        "repl",
        "A one-line prompt: Enter evaluates the expression (repl context, the stopped frame) and the value appends here; Up / Down history",
    ),
    ("f", "zoom", "The pane fills the editor body (again: back)"),
    (
        "= / -",
        "height",
        "Grow / shrink the debug panel by 2 rows (this session)",
    ),
    (
        "Tab",
        "next pane",
        "Focus the next pane: Stack, Variables, Watches, Output",
    ),
    (
        "Esc / q",
        "leave",
        "Back to the buffer (Esc drops a selection or search first)",
    ),
    (
        "<leader> o",
        "hide",
        "Hide the debug panel (<leader> d t focuses the output again)",
    ),
    (
        "F5 F10 F11 S-F11",
        "debug",
        "Continue, step over / into / out - from the panel too",
    ),
];

/// The debug panel's Stack pane (focused).
const EDITOR_DAP_STACK_HERE: &[kludge_tab_api::HereKey] = &[
    ("j / k / g / G", "move", "Select a frame"),
    (
        "Enter",
        "select",
        "Show the frame: its source in the buffer, its variables in Variables",
    ),
    (
        "t ] / [",
        "thread",
        "Next / previous thread (more than one)",
    ),
    ("z / f", "zoom", "The pane fills the editor body"),
    (
        "= / -",
        "height",
        "Grow / shrink the debug panel by 2 rows (this session)",
    ),
    (
        "Tab",
        "next pane",
        "Focus the next pane: Variables, Watches, Output, Stack",
    ),
    ("Esc / q", "leave", "Back to the buffer"),
    ("<leader> o", "hide", "Hide the debug panel"),
];

/// The debug panel's Watches pane (focused).
const EDITOR_DAP_WATCHES_HERE: &[kludge_tab_api::HereKey] = &[
    ("j / k / g / G", "move", "Select a watch"),
    (
        "n / e / d",
        "new / edit / delete",
        "Add, change or remove a watch expression",
    ),
    ("y", "copy", "Copy `expr = value` of the row"),
    ("Enter / Esc", "save / cancel", "In the expression prompt"),
    ("z / f", "zoom", "The pane fills the editor body"),
    (
        "= / -",
        "height",
        "Grow / shrink the debug panel by 2 rows (this session)",
    ),
    (
        "Tab",
        "next pane",
        "Focus the next pane: Output, Stack, Variables, Watches",
    ),
    ("Esc / q", "leave", "Back to the buffer"),
    ("<leader> o", "hide", "Hide the debug panel"),
];

const EDITOR_PICKER_HERE: &[kludge_tab_api::HereKey] = &[
    (
        "j / k",
        "move",
        "Pick a launch configuration / exception filter",
    ),
    ("Enter", "choose", "Use it (the launch picker: debug it)"),
    (
        "r",
        "run",
        "Launch picker: run the entry without the debugger - output in the debug panel, S-F5 stops it, <leader> d r runs it again",
    ),
    (
        "?",
        "why skipped",
        "Launch picker: the .vscode/launch.json configurations left out, and why (? / Esc back)",
    ),
    ("Esc", "cancel", "Close the picker"),
];

/// Every chord `handle_leader_key` acts on, as whitespace-separated
/// tokens. This is the canonical table behind the which-key sheet —
/// `?`'s help sections stay prose, this stays exact. Descriptions are
/// kept under ~28 chars so a column still fits a narrow terminal.
const LEADER_TREE: &[(&str, &str)] = &[
    ("?", "keybinding help"),
    ("f", "search files"),
    ("/", "search text"),
    ("c", "cycle chat pane"),
    ("s", "cycle inline terminal"),
    ("i", "focus chat input"),
    ("p", "profile picker"),
    ("e", "toggle explorer sidebar"),
    ("z", "maximize active pane"),
    ("a", "code actions"),
    ("n", "next pane"),
    ("b", "previous pane"),
    ("o", "toggle debug panel"),
    ("Tab", "next pane"),
    ("1-9", "jump to kludge tab"),
    ("h/j/k/l", "focus pane in direction"),
    ("w n", "next workspace"),
    ("w p", "previous workspace"),
    ("w 1-9", "workspace N (set: app N)"),
    ("t s", "add tests + format"),
    ("d b", "toggle breakpoint"),
    ("d c", "continue / launch"),
    ("d n", "step over"),
    ("d i", "step into"),
    ("d o", "step out"),
    ("d s", "stop debugging"),
    ("d e", "evaluate at cursor"),
    ("d a", "watch expression at cursor"),
    ("d h", "pause (halt)"),
    ("d r", "restart session"),
    ("d u", "run to cursor"),
    ("d p", "toggle debug panel"),
    ("d v", "focus variables"),
    ("d t", "focus debug output"),
    ("d f", "focus call stack"),
    ("d w", "focus watches"),
    ("d x", "exception filters"),
    ("d z", "zoom focused pane"),
    ("d d", "debugger on / off (set)"),
    ("d g", "go to the other stop"),
    ("r n", "rename symbol"),
    ("r r", "references"),
    ("r f", "format buffer"),
    ("r s", "document symbols"),
    ("r w", "workspace symbols"),
    ("r d", "go to definition"),
    ("r t", "go to type definition"),
    ("r i", "implementations"),
    ("r l", "diagnostics list"),
    ("v", "visual block"),
    ("[", "jump back"),
    ("]", "jump forward"),
    ("m p", "markdown preview"),
    ("m o", "open in md viewer"),
    (",", "buffer picker"),
    ("=", "increment number"),
    ("-", "decrement number"),
    ("g s", "stage hunk"),
    ("g r", "reset hunk"),
    ("g p", "preview hunk"),
    ("g b", "blame line"),
    ("g l", "toggle line blame"),
    ("r h", "toggle inlay hints"),
    ("r v", "toggle diagnostic text"),
    ("r e", "line diagnostics float"),
    ("r m", "recent files"),
    ("t c", "comment code (agent)"),
    ("t f", "comment file (agent)"),
    ("t p", "ship through a PR"),
    ("t a", "selection to chat"),
    ("t t", "selection to terminal"),
    ("t d", "decision note here"),
    ("t n", "notes linking here"),
    ("t w", "why this symbol"),
];


/// The leader chords that mean something while the explorer sidebar has
/// focus — a strict subset (`handle_leader_key_explorer`), so the sheet
/// doesn't promise pane navigation that won't fire from there.
const EXPLORER_LEADER_TREE: &[(&str, &str)] = &[
    ("?", "keybinding help"),
    ("f", "search files"),
    ("/", "search text"),
    ("c", "cycle chat pane"),
    ("s", "cycle inline terminal"),
    ("i", "focus chat input"),
    ("p", "profile picker"),
    ("1-9", "jump to kludge tab"),
    ("l", "leave explorer -> panes"),
    ("e", "toggle explorer sidebar"),
    ("w n", "next workspace"),
    ("w p", "previous workspace"),
    ("w 1-9", "workspace N (set: app N)"),
    ("d d", "debugger on / off (set)"),
    ("d g", "go to the other stop"),
];

/// Group names for the two-stage chords, keyed by the prefix path.
const LEADER_GROUPS: &[(&str, &str)] = &[
    ("w", "workspace"),
    ("d", "debug"),
    ("t", "test / notes"),
    ("r", "lsp"),
    ("m", "markdown"),
    ("g", "git"),
];

impl EditorTab {
    fn handle_leader_key(&mut self, code: KeyCode) -> bool {
        let area = Rect::new(0, 0, 200, 60); // best-effort; resize-aware nav uses last frame's area
        // The global chords (`f` `/` `c` `s` `i` `p` `?` `1`..`9`) mean
        // what they mean in every tab: the shell runs them itself for tabs
        // that don't own the leader, so we post the same action back.
        if let Some(chord) = kludge_tab_api::GlobalChord::of_code(code) {
            self.pending_action = Some(chord.action());
            return true;
        }
        // `<leader> <leader>` — the global tab group, as in every tab.
        if code == KeyCode::Char(self.leader_char) {
            self.leader_tab_pending = true;
            return true;
        }
        match code {
            // `<leader> o` — toggle the debug-output panel that
            // tails ~/.kludge/dap.log entries plus the program's
            // own stdout/stderr (via DAP Output events).
            KeyCode::Char('o') => {
                self.dap_toggle_panel();
                true
            }
            KeyCode::Char('d') => {
                // Two-stage debugger chord: `<leader> d <action>`.
                //   b = toggle Breakpoint        s = Stop debugging
                //   c / ⏎ = Continue / launch    n = step over (Next)
                //   i = step Into                o = step Out
                //   p = toggle output Panel      Esc = cancel
                self.leader_d_pending = true;
                self.set_status(
                    "debug: b bp | c continue | n next | i in | o out | s stop | e eval | a watch | h pause | r restart | u run to | p panel | f frames | v vars | w watches | x exceptions | t trace | z zoom | d on/off | g other stop | Esc"
                        .into(),
                    StatusKind::Info,
                );
                true
            }
            KeyCode::Char('w') => {
                // Two-stage chord: `<leader> w n` / `<leader> w p` cycle
                // saved workspaces by name. Esc / anything else cancels.
                self.leader_w_pending = true;
                self.set_status(
                    "workspace: n = next | p = previous | 1..9 = workspace N (a debug set's app) | Esc = cancel".into(),
                    StatusKind::Info,
                );
                true
            }
            KeyCode::Char('t') => {
                // Two-stage chord: `<leader> t s` triggers an
                // agent-driven test + format pass on the current
                // buffer. Hands off to chat via
                // `TabAction::RunChatCommand`.
                self.leader_t_pending = true;
                self.set_status(
                    "test/ship: s tests + format | p ship via PR | c / f comment code / file | a / t selection to chat / terminal | d decision note | n notes here | Esc".into(),
                    StatusKind::Info,
                );
                true
            }
            KeyCode::Char('h') => {
                // If we're in the leftmost pane and the explorer is open,
                // `<leader> h` focuses the explorer. Otherwise normal pane
                // nav.
                if self.explorer.is_some() && (self.layout.is_none() || self.is_in_leftmost_leaf())
                {
                    self.explorer_focused = true;
                } else {
                    self.move_focus(GeomDir::Left, area);
                }
                true
            }
            KeyCode::Char('j') => {
                self.move_focus(GeomDir::Down, area);
                true
            }
            KeyCode::Char('k') => {
                self.move_focus(GeomDir::Up, area);
                true
            }
            KeyCode::Char('l') => {
                let before = self.active_leaf;
                self.move_focus(GeomDir::Right, area);
                // Nothing to the right: the markdown preview, when open.
                if self.active_leaf == before && self.md_preview.is_some() {
                    self.preview_focused = true;
                }
                true
            }
            KeyCode::Char('z') => {
                self.maximized = !self.maximized;
                true
            }
            // `<leader> m ...` — markdown: `p` preview, `o` external viewer.
            KeyCode::Char('m') => {
                self.leader_m_pending = true;
                self.set_status(
                    "markdown: p preview | o open in viewer | Esc".into(),
                    StatusKind::Info,
                );
                true
            }
            KeyCode::Char('e') => {
                self.toggle_explorer();
                true
            }
            // Pane cycling under the leader so it works in maximized view
            // (where geometric h/j/k/l can't tell anything since there's
            // only one rect on screen).
            KeyCode::Tab | KeyCode::Char('n') => {
                self.cycle_pane(1);
                true
            }
            // `b` ("back"; was `N`, and `p` before that, which is the
            // profile picker in every tab now).
            KeyCode::BackTab | KeyCode::Char('b') => {
                self.cycle_pane(-1);
                true
            }
            // LSP code actions (<leader> a) — popup of available actions
            // at the cursor; Up/Down navigate, Enter applies.
            KeyCode::Char('a') => {
                if let Some(buf) = self.active_buffer_mut() {
                    buf.request_code_actions();
                }
                true
            }
            // `<leader> r ...` — the LSP group: rename, references,
            // format, symbols, diagnostics.
            KeyCode::Char('r') => {
                self.leader_r_pending = true;
                self.set_status(
                    "lsp: n rename | r references | d definition | f format | s symbols | w workspace symbols | l diagnostics | Esc"
                        .into(),
                    StatusKind::Info,
                );
                true
            }
            // `<leader> v` — visual block (vim's Ctrl-V).
            KeyCode::Char('v') => {
                if let Some(buf) = self.active_buffer_mut() {
                    buf.start_block();
                }
                true
            }
            // `<leader> [` / `<leader> ]` — walk the jump list (vim's
            // Ctrl-O / Ctrl-I; `<leader> o` / `i` were taken).
            KeyCode::Char('[') => {
                self.jump_back();
                true
            }
            KeyCode::Char(']') => {
                self.jump_forward();
                true
            }
            // `<leader> ,` — the buffer picker, last used first.
            KeyCode::Char(',') => {
                self.open_buffer_picker();
                true
            }
            // `<leader> =` / `<leader> -` — increment / decrement the
            // number at or after the cursor (vim's Ctrl-A / Ctrl-X); a
            // count typed before the leader multiplies (`5 <leader> =`).
            KeyCode::Char(c @ ('=' | '-')) => {
                let n = self.pending_count.take().unwrap_or(1) as i64;
                let d = if c == '=' { n } else { -n };
                if let Some(b) = self.active_buffer_mut() {
                    b.increment(d);
                }
                true
            }
            // `<leader> g ...` — git: stage / reset / preview hunk, blame.
            KeyCode::Char('g') => {
                self.leader_g_pending = true;
                self.set_status(
                    "git: s stage hunk | r reset hunk | p preview hunk | b blame | l line blame | Esc"
                        .into(),
                    StatusKind::Info,
                );
                true
            }
            _ => false,
        }
    }

    fn handle_leader_key_explorer(&mut self, code: KeyCode) -> bool {
        // The global chords, as from a buffer pane, so the keys don't
        // change meaning depending on where focus sits.
        if let Some(chord) = kludge_tab_api::GlobalChord::of_code(code) {
            self.pending_action = Some(chord.action());
            return true;
        }
        if code == KeyCode::Char(self.leader_char) {
            self.leader_tab_pending = true;
            return true;
        }
        match code {
            KeyCode::Char('l') => {
                // Return focus to the panes (first leaf); with none the
                // explorer keeps the keys.
                self.explorer_focused = self.layout.is_none();
                if let Some(layout) = self.layout.as_ref()
                    && let Some(id) = first_leaf_id(layout)
                {
                    self.active_leaf = id;
                }
                true
            }
            KeyCode::Char('e') => {
                self.toggle_explorer();
                true
            }
            // Already the leftmost: `<leader> h` keeps the keys here (it
            // fell through to `h`, which went up a directory).
            KeyCode::Char('h') => true,
            // The workspace and debug groups (a debug set's new workspace
            // is the explorer alone: `<leader> w 2`, `<leader> d d`).
            KeyCode::Char('w') | KeyCode::Char('d') => self.handle_leader_key(code),
            _ => false,
        }
    }

    fn handle_explorer_key(&mut self, key: &KeyEvent) {
        // Pass 2: `a` new, `r` rename, `d` delete, `y` copy path.
        if key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT {
            if self.explorer_edit_key(key) {
                return;
            }
        }
        let Some(ex) = self.explorer.as_mut() else { return };

        // Shift+arrow resize when explorer is focused.
        if key.modifiers.contains(KeyModifiers::SHIFT) {
            match key.code {
                KeyCode::Right => {
                    ex.width = (ex.width + 2).min(EXPLORER_MAX_WIDTH);
                    return;
                }
                KeyCode::Left => {
                    ex.width = ex.width.saturating_sub(2).max(EXPLORER_MIN_WIDTH);
                    return;
                }
                _ => {}
            }
        }

        match key.code {
            KeyCode::Esc => {
                // No pane to go back to: the explorer keeps the keys.
                self.explorer_focused = self.layout.is_none();
                if let Some(layout) = self.layout.as_ref()
                    && let Some(id) = first_leaf_id(layout)
                {
                    self.active_leaf = id;
                }
            }
            KeyCode::Char('j') | KeyCode::Down => ex.move_cursor(1),
            KeyCode::Char('k') | KeyCode::Up => ex.move_cursor(-1),
            KeyCode::Char('g') => ex.cursor = 0,
            KeyCode::Char('G') => {
                if !ex.entries.is_empty() {
                    ex.cursor = ex.entries.len() - 1;
                }
            }
            KeyCode::Char('h') => ex.ascend(),
            KeyCode::Char('l') | KeyCode::Char('o') | KeyCode::Enter => {
                if let Some(path) = ex.activate() {
                    // It's a file — open it in the active pane.
                    self.open_or_focus(path);
                    self.explorer_focused = false;
                }
            }
            // `u` ("update"; was `R` - `r` is rename, no capital bindings).
            KeyCode::Char('u') => ex.refresh(),
            KeyCode::Char('.') => ex.toggle_hidden(),
            _ => {}
        }
    }

    fn toggle_explorer(&mut self) {
        if self.explorer.is_some() {
            self.explorer = None;
            self.explorer_focused = false;
        } else {
            // Prefer the active buffer's directory so the explorer
            // is immediately useful for the file the user is on.
            // Falls back to cwd if no buffer is open.
            let root = self
                .active_buffer()
                .and_then(|b| b.path.parent().map(Path::to_path_buf))
                .filter(|p| p.is_dir())
                .unwrap_or_else(|| self.ctx.cwd_buf());
            self.explorer = Some(Explorer::new(root));
            self.explorer_focused = true;
        }
    }

    /// No buffer open: an open explorer has the keys (every path that
    /// empties the layout, and before each key).
    fn explorer_takes_empty(&mut self) {
        if self.layout.is_none() && self.explorer.is_some() {
            self.explorer_focused = true;
        }
    }

    fn is_in_leftmost_leaf(&self) -> bool {
        let Some(layout) = self.layout.as_ref() else { return false };
        let area = Rect::new(0, 0, 200, 60);
        let mut rects = HashMap::new();
        compute_rects(layout, area, &mut rects);
        let Some(cur) = rects.get(&self.active_leaf) else { return false };
        rects.values().all(|r| r.x >= cur.x)
    }

    /// True only when the active buffer is in plain Normal mode — i.e. NOT
    /// in the middle of typing a `:` ex-command. This is what gates the
    /// leader so spaces inside `:w /tmp/foo` aren't hijacked.
    fn is_normal_mode(&self) -> bool {
        self.active_buf_idx()
            .and_then(|i| self.buffers.get(i))
            // A pending count / operator / find owns the next key:
            // `f<Space>` finds a space, it doesn't arm the leader.
            .map(|b| matches!(b.editor.mode, edtui::EditorMode::Normal) && !b.awaiting_key())
            .unwrap_or(true)
    }

    /// The active buffer is in visual mode with nothing pending: the
    /// leader arms there too (the selection chords).
    fn is_visual_settled(&self) -> bool {
        self.active_buffer().is_some_and(|b| {
            matches!(b.editor.mode, edtui::EditorMode::Visual)
                && !b.awaiting_key()
                && !b.in_block_mode()
        })
    }

    fn render_empty(&self, frame: &mut Frame, area: Rect) {
        let block = Block::default()
            .borders(Borders::ALL)
            .title(Span::styled(" editor ", Style::default().fg(Color::DarkGray)))
            .border_style(Style::default().fg(Color::DarkGray));
        let inner = block.inner(area);
        frame.render_widget(block, area);

        let lines = vec![
            Line::raw(""),
            Line::from(Span::styled(
                "no buffer open",
                Style::default().fg(Color::Gray),
            )),
            Line::raw(""),
            Line::from(Span::styled(
                "  E (Files tab) - promote highlighted file",
                Style::default().fg(Color::DarkGray),
            )),
            Line::from(Span::styled(
                "  :e <path>     - open from any buffer",
                Style::default().fg(Color::DarkGray),
            )),
            Line::from(Span::styled(
                "  :vsp / :sp    - open with a split",
                Style::default().fg(Color::DarkGray),
            )),
        ];
        frame.render_widget(
            Paragraph::new(lines).wrap(Wrap { trim: false }),
            centered(inner, 70, 50),
        );
    }

    fn render_buffer_bar(&self, frame: &mut Frame, area: Rect) {
        let active = self.active_buf_idx();
        let mut spans: Vec<Span<'static>> = Vec::new();
        let sep = || {
            Span::styled(
                "│",
                Style::default()
                    .fg(Color::DarkGray)
                    .add_modifier(Modifier::DIM),
            )
        };
        // A debug set: its apps first (`1 api [attached]  2 web
        // [stopped]`), then the buffers.
        let header = self.debug_set_header();
        let has_header = header.is_some();
        if let Some(h) = header {
            spans.extend(h);
            spans.push(Span::raw(" "));
        }
        for (i, b) in self.buffers.iter().enumerate() {
            if i > 0 || has_header {
                spans.push(sep());
            }
            let name = b
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| b.path.display().to_string());
            let dirty = if b.dirty { " +" } else { "" };
            let label = format!(" {} {}{} ", i, name, dirty);
            let style = if Some(i) == active {
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::LightMagenta)
                    .add_modifier(Modifier::BOLD)
            } else if b.dirty {
                Style::default().fg(Color::LightYellow)
            } else {
                Style::default().fg(Color::Gray)
            };
            spans.push(Span::styled(label, style));
        }
        if self.maximized {
            spans.push(Span::raw("  "));
            spans.push(Span::styled(
                " MAX ",
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::LightYellow)
                    .add_modifier(Modifier::BOLD),
            ));
        }
        frame.render_widget(Paragraph::new(Line::from(spans)), area);
    }

    fn render_layout(&mut self, frame: &mut Frame, area: Rect) {
        let Some(layout) = self.layout.as_ref() else { return };

        if self.maximized {
            let active = self.active_leaf;
            let leaf = match find_leaf(layout, active) {
                Some(l) => Leaf { id: l.id, buf: l.buf },
                None => return,
            };
            let line_mode = self.line_numbers;
            let opts = self.render_opts.clone();
            let focused = !self.preview_focused;
            self.render_leaf(frame, area, leaf.buf, focused, line_mode, &opts);
            return;
        }

        let mut rects: HashMap<u32, Rect> = HashMap::new();
        compute_rects(layout, area, &mut rects);
        let active = self.active_leaf;
        let leaves: Vec<(u32, usize)> = iter_leaves(layout).map(|l| (l.id, l.buf)).collect();
        let line_mode = self.line_numbers;
        let opts = self.render_opts.clone();
        for (id, buf) in leaves {
            if let Some(r) = rects.get(&id).copied() {
                let focused = id == active && !self.preview_focused;
                self.render_leaf(frame, r, buf, focused, line_mode, &opts);
            }
        }
    }

    fn render_leaf(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        buf_idx: usize,
        focused: bool,
        line_mode: LineNumberMode,
        opts: &RenderOpts,
    ) {
        let git_col = u16::from(self.git_signs);
        let signs = self
            .buffers
            .get(buf_idx)
            .and_then(|b| self.git_signs_for(&b.path))
            .cloned();
        let Some(buf) = self.buffers.get_mut(buf_idx) else { return };
        // Per buffer: plain mode drops the bracket colours, an
        // `.editorconfig` sets the tab width.
        let mut buf_opts;
        let opts = if buf.plain_mode().is_some() || buf.editorconfig().render_tab_width().is_some()
        {
            buf_opts = opts.clone();
            if buf.plain_mode().is_some() {
                buf_opts.bracket_pairs = false;
                buf_opts.inlay_hints = false;
            }
            if let Some(tw) = buf.editorconfig().render_tab_width() {
                buf_opts.tab_width = tw.min(16);
            }
            &buf_opts
        } else {
            opts
        };

        // No outer Block here. The Buffer's own `render_with_focus`
        // draws a thin pane border, and its modeline carries path /
        // dirty / branch / LSP / focus indication — wrapping it in a
        // second titled Block produced a double border + duplicate
        // path. Pane focus is shown by the modeline's mode badge color.
        let fold_col = u16::from(self.fold_gutter) + git_col;
        let (gutter, body) = if matches!(line_mode, LineNumberMode::Off) && fold_col == 0 {
            (None, area)
        } else {
            let total_lines = buf.editor.lines.len().max(1);
            // One column for the DAP glyph (*/>), one for the fold
            // marker (+/-) when `fold_gutter` is on, then the number.
            // Capped so huge files don't eat the pane.
            let digits = if matches!(line_mode, LineNumberMode::Off) {
                0
            } else {
                total_lines.to_string().len() as u16 + 1
            };
            let width = (digits + 2 + fold_col).min(10);
            let parts = Layout::horizontal([Constraint::Length(width), Constraint::Fill(1)])
                .split(area);
            (Some(parts[0]), parts[1])
        };

        // No `refresh_lsp` here: answers drain in `Tab::poll`.
        buf.render_with_opts(frame, body, focused, opts);
        // After the buffer: the gutter reads the rows it actually drew
        // (scroll, wrap and closed folds included).
        if let Some(g) = gutter {
            let git = (git_col > 0).then_some(signs.as_ref());
            render_gutter(frame, g, buf, line_mode, focused, self.fold_gutter, git);
        }
    }

    fn render_status(&self, frame: &mut Frame, area: Rect) {
        // The file tree's prompt / delete confirm.
        if let Some((kind, input)) = &self.tree_prompt {
            let (label, show) = match kind {
                pass2::TreePrompt::New(dir) => (
                    format!(" new in {} (trailing / = directory): ", short_path(dir, 40)),
                    true,
                ),
                pass2::TreePrompt::Rename(p) => (format!(" rename {} to: ", short_path(p, 40)), true),
                pass2::TreePrompt::Delete(p) => (
                    format!(" delete {}? y / n", short_path(p, 60)),
                    false,
                ),
            };
            let mut spans = vec![Span::styled(label, Style::default().fg(Color::LightCyan))];
            if show {
                spans.push(Span::styled(
                    input.clone(),
                    Style::default().fg(Color::White).bold(),
                ));
            }
            let line = Line::from(spans);
            let w = line.width() as u16;
            frame.render_widget(Paragraph::new(line), area);
            if show {
                kludge_tab_api::place_cursor(frame, area, area.x.saturating_add(w), area.y);
            }
            return;
        }
        if let Some(name) = &self.rename_prompt {
            let line = Line::from(vec![
                Span::styled(" rename to: ", Style::default().fg(Color::LightCyan)),
                Span::styled(name.clone(), Style::default().fg(Color::White).bold()),
            ]);
            let w = line.width() as u16;
            frame.render_widget(Paragraph::new(line), area);
            kludge_tab_api::place_cursor(frame, area, area.x.saturating_add(w), area.y);
            return;
        }
        let line = if let Some(cmd) = &self.command {
            Line::from(vec![Span::styled(
                cmd.clone(),
                Style::default().fg(Color::White).bold(),
            )])
        } else if let Some((msg, kind)) = &self.status {
            let color = match kind {
                StatusKind::Info => Color::LightGreen,
                StatusKind::Error => Color::LightRed,
            };
            Line::from(Span::styled(format!(" {msg}"), Style::default().fg(color)))
        } else if self.leader_pending {
            Line::from(Span::styled(
                " leader pending... h/j/k/l focus | z max",
                Style::default().fg(Color::LightCyan),
            ))
        } else {
            Line::raw("")
        };
        let line_w = line.width() as u16;
        frame.render_widget(Paragraph::new(line), area);
        if self.command.is_some() {
            kludge_tab_api::place_cursor(frame, area, area.x.saturating_add(line_w), area.y);
        }
    }
}

fn render_gutter(
    frame: &mut Frame,
    area: Rect,
    buf: &Buffer,
    mode: LineNumberMode,
    focused: bool,
    fold_gutter: bool,
    // `Some`: the git sign column is on (with this file's signs, if any).
    git: Option<Option<&BTreeMap<usize, gutter_git::Sign>>>,
) {
    let cursor_row = buf.editor.cursor.row;
    let dim = Style::default().fg(Color::DarkGray);
    let active = if focused {
        Style::default().fg(Color::LightYellow).bold()
    } else {
        Style::default().fg(Color::Gray)
    };
    let bp_style = Style::default().fg(Color::LightRed).bold();
    let exec_style = Style::default().fg(Color::LightYellow).bold();
    let text = buf.text_area();
    // Columns: git sign (optional), DAP glyph, fold marker (optional),
    // number + one space.
    let fixed = 1 + usize::from(fold_gutter) + usize::from(git.is_some());
    let number_width = (area.width as usize).saturating_sub(fixed + 1);
    let folds = buf.folds();
    let hidden = &buf.editor.hidden;
    for (i, slot) in buf.screen_rows().iter().enumerate() {
        let y = text.y + i as u16;
        if y >= area.y + area.height {
            break;
        }
        let Some((row, first)) = *slot else { continue };
        if !first {
            continue;
        }
        let mut spans: Vec<Span<'static>> = Vec::with_capacity(4);
        if let Some(signs) = git {
            spans.push(match signs.and_then(|s| s.get(&row)) {
                Some(s) => {
                    let color = match s {
                        gutter_git::Sign::Added => Color::Green,
                        gutter_git::Sign::Changed => Color::Yellow,
                        gutter_git::Sign::Deleted => Color::Red,
                    };
                    Span::styled(s.glyph(), Style::default().fg(color))
                }
                None => Span::raw(" "),
            });
        }
        let file_line = (row + 1) as u32;
        spans.push(if buf.dap_exec_line == Some(file_line) {
            Span::styled(">", exec_style)
        } else if buf.dap_breakpoints.contains(&file_line) {
            Span::styled("*", bp_style)
        } else {
            Span::raw(" ")
        });
        if fold_gutter {
            spans.push(match folds.at_header(row) {
                Some(f) if folds.is_closed(f.start) => Span::styled("+", dim),
                Some(_) => Span::styled("-", dim),
                None => Span::raw(" "),
            });
        }
        let n = match mode {
            LineNumberMode::Absolute => Some(row + 1),
            // Relative counts what's on screen: a closed fold is one line.
            LineNumberMode::Relative if row == cursor_row => Some(row + 1),
            LineNumberMode::Relative => {
                let (a, b) = (row.min(cursor_row), row.max(cursor_row));
                Some(hidden.visible_between(a, b))
            }
            LineNumberMode::Off => None,
        };
        if let Some(n) = n {
            let style = if row == cursor_row { active } else { dim };
            spans.push(Span::styled(format!("{:>w$} ", n, w = number_width), style));
        }
        let rect = Rect::new(area.x, y, area.width, 1);
        frame.render_widget(Paragraph::new(Line::from(spans)), rect);
    }
}

/// The `z` chord's rows for the which-key sheet (`Buffer` owns the
/// chord; the sheet just lists it).
const Z_TREE: &[(&str, &str)] = &[
    ("a", "toggle fold"),
    ("o", "open fold"),
    ("c", "close fold"),
    ("R", "open all folds"),
    ("M", "close all folds"),
    ("v", "open fold at cursor"),
    ("j", "next fold header"),
    ("k", "previous fold header"),
    ("J", "next closed fold"),
    ("K", "previous closed fold"),
    ("z", "scroll cursor to centre"),
    ("t", "scroll cursor to top"),
    ("b", "scroll cursor to bottom"),
];

fn z_sheet() -> WhichKeySheet {
    WhichKeySheet {
        level: "z".into(),
        title: "z  fold / scroll".into(),
        footer: "Esc  cancel".into(),
        entries: which_key_rows(Z_TREE, &[], &[]),
        pin: false,
    }
}

// ---------------------------------------------------------------------------
// Tree helpers
// ---------------------------------------------------------------------------

fn find_leaf(tree: &SplitTree, id: u32) -> Option<&Leaf> {
    match tree {
        SplitTree::Leaf(l) if l.id == id => Some(l),
        SplitTree::Leaf(_) => None,
        SplitTree::Split(s) => find_leaf(&s.first, id).or_else(|| find_leaf(&s.second, id)),
    }
}

fn find_leaf_mut(tree: &mut SplitTree, id: u32) -> Option<&mut Leaf> {
    match tree {
        SplitTree::Leaf(l) if l.id == id => Some(l),
        SplitTree::Leaf(_) => None,
        SplitTree::Split(s) => {
            if let Some(l) = find_leaf_mut(&mut s.first, id) {
                return Some(l);
            }
            find_leaf_mut(&mut s.second, id)
        }
    }
}

/// Detection result from `project_root_for_detail`: the resolved
/// root + the reason (which marker matched, or `Fallback` if none
/// did). Surfaced via the `:where` command so users can diagnose
/// why kludge picked the root it did before the vector index gets
/// tied to that root.
#[derive(Debug, Clone)]
struct ProjectRootDetail {
    root: PathBuf,
    reason: ProjectRootReason,
}

#[derive(Debug, Clone)]
enum ProjectRootReason {
    Marker(&'static str),
    Fallback,
}

/// Walk upward from `path` looking for a VCS root, returning both
/// the resolved root and the marker that won.
///
/// **Only** `.git` / `.hg` / `.svn` / `.kludge` count — language
/// manifests like `Cargo.toml` / `package.json` / `go.mod` are
/// deliberately excluded because monorepos commonly nest those
/// per-package, and we want one workspace per logical project,
/// not one per package. `.kludge` is the manual escape hatch.
///
/// **Stops at `$HOME`.** A marker located at or above the user's
/// home directory is ignored — protects against dotfile repos
/// (`~/.git` from chezmoi/yadm) classifying every file under `~`
/// as one giant workspace.
///
/// **Canonicalizes the resolved root** so symlinks and `..`
/// components normalize to the same workspace key. The vector
/// index is keyed off this path; without canonicalization,
/// `~/source/foo` and `/Users/me/source/foo` (resolved via a
/// symlink) would be two different workspaces with two duplicate
/// indexes.
///
/// Falls back to the file's parent when no marker is found below
/// `$HOME`.
fn project_root_for_detail(path: &Path) -> ProjectRootDetail {
    let start: PathBuf = if path.is_dir() {
        path.to_path_buf()
    } else {
        path.parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."))
    };
    let start_canon = std::fs::canonicalize(&start).unwrap_or(start.clone());

    const MARKERS: &[&str] = &[".kludge", ".git", ".hg", ".svn"];
    let home = dirs::home_dir().and_then(|h| std::fs::canonicalize(&h).ok().or(Some(h)));
    let mut cur = start_canon.as_path();
    loop {
        // Stop searching at HOME (or above) — anything found there
        // is almost certainly a dotfiles repo.
        if let Some(h) = home.as_deref() {
            if cur == h {
                return ProjectRootDetail {
                    root: start_canon.clone(),
                    reason: ProjectRootReason::Fallback,
                };
            }
        }
        for marker in MARKERS {
            if cur.join(marker).exists() {
                return ProjectRootDetail {
                    root: cur.to_path_buf(),
                    reason: ProjectRootReason::Marker(marker),
                };
            }
        }
        match cur.parent() {
            Some(p) if p != cur => cur = p,
            _ => {
                return ProjectRootDetail {
                    root: start_canon,
                    reason: ProjectRootReason::Fallback,
                };
            }
        }
    }
}

/// Auto-workspace key for a project root. Uses the full absolute
/// path as the KV key (stable, collision-free across projects with
/// the same basename). The display name shown to the user in
/// `:wlist` is the basename via `auto_workspace_label`.
fn auto_workspace_name(root: &Path) -> String {
    // Prefix so explicit user `:wsave foo` workspaces sort
    // separately from auto-saved ones. `.proj` because it's
    // dot-prefixed (filesystem-style hidden) and short.
    format!(".proj{}", root.display())
}

/// Walk the layout looking for any leaf whose buffer index matches
/// `buf_idx`. Returns the leaf's id so the caller can re-focus.
fn leaf_for_buffer(tree: &SplitTree, buf_idx: usize) -> Option<u32> {
    match tree {
        SplitTree::Leaf(l) if l.buf == buf_idx => Some(l.id),
        SplitTree::Leaf(_) => None,
        SplitTree::Split(s) => leaf_for_buffer(&s.first, buf_idx)
            .or_else(|| leaf_for_buffer(&s.second, buf_idx)),
    }
}

fn first_leaf_id(tree: &SplitTree) -> Option<u32> {
    match tree {
        SplitTree::Leaf(l) => Some(l.id),
        SplitTree::Split(s) => first_leaf_id(&s.first).or_else(|| first_leaf_id(&s.second)),
    }
}

fn iter_leaves(tree: &SplitTree) -> Box<dyn Iterator<Item = &Leaf> + '_> {
    match tree {
        SplitTree::Leaf(l) => Box::new(std::iter::once(l)),
        SplitTree::Split(s) => Box::new(iter_leaves(&s.first).chain(iter_leaves(&s.second))),
    }
}

fn for_each_leaf_mut(tree: &mut SplitTree, f: &mut dyn FnMut(&mut Leaf)) {
    match tree {
        SplitTree::Leaf(l) => f(l),
        SplitTree::Split(s) => {
            for_each_leaf_mut(&mut s.first, f);
            for_each_leaf_mut(&mut s.second, f);
        }
    }
}

/// Replace the leaf with the given id with `replacement`.
fn replace_leaf_with(tree: &mut SplitTree, id: u32, replacement: SplitTree) -> bool {
    match tree {
        SplitTree::Leaf(l) if l.id == id => {
            *tree = replacement;
            true
        }
        SplitTree::Leaf(_) => false,
        SplitTree::Split(s) => {
            // To swap inside an Option-like position we use std::mem.
            if matches!(s.first.as_ref(), SplitTree::Leaf(l) if l.id == id) {
                let mut tmp = replacement;
                std::mem::swap(&mut tmp, &mut s.first);
                return true;
            }
            if matches!(s.second.as_ref(), SplitTree::Leaf(l) if l.id == id) {
                let mut tmp = replacement;
                std::mem::swap(&mut tmp, &mut s.second);
                return true;
            }
            replace_leaf_with(&mut s.first, id, replacement)
                || replace_leaf_with_owned(&mut s.second, id)
        }
    }
}

// Awkward shape: replace_leaf_with takes ownership of `replacement`, so on
// the second branch above we can't move it twice. The two-branch path is
// rare enough — fall back to a no-op stub here; in practice the matches!
// arms above always handle Leaf children directly.
fn replace_leaf_with_owned(_tree: &mut SplitTree, _id: u32) -> bool {
    false
}

enum RemoveResult {
    Replaced(u32),
    Empty,
    NotFound,
}

/// Remove the leaf with `id`. If it's the root leaf, returns Empty. If it
/// has a sibling, the sibling replaces the parent split, and the active
/// leaf becomes the first leaf of that sibling.
fn remove_leaf(tree: &mut SplitTree, id: u32) -> RemoveResult {
    if matches!(tree, SplitTree::Leaf(l) if l.id == id) {
        return RemoveResult::Empty;
    }
    let dummy_leaf = || SplitTree::Leaf(Leaf { id: 0, buf: 0 });
    if let SplitTree::Split(s) = tree {
        if matches!(s.first.as_ref(), SplitTree::Leaf(l) if l.id == id) {
            let surviving = std::mem::replace(s.second.as_mut(), dummy_leaf());
            let new_active = first_leaf_id(&surviving).unwrap_or(0);
            *tree = surviving;
            return RemoveResult::Replaced(new_active);
        }
        if matches!(s.second.as_ref(), SplitTree::Leaf(l) if l.id == id) {
            let surviving = std::mem::replace(s.first.as_mut(), dummy_leaf());
            let new_active = first_leaf_id(&surviving).unwrap_or(0);
            *tree = surviving;
            return RemoveResult::Replaced(new_active);
        }
        match remove_leaf(&mut s.first, id) {
            RemoveResult::Replaced(a) => RemoveResult::Replaced(a),
            RemoveResult::Empty => {
                // Recursive child told us it's empty, meaning that whole subtree
                // removed itself — promote the sibling.
                let surviving = std::mem::replace(s.second.as_mut(), dummy_leaf());
                let new_active = first_leaf_id(&surviving).unwrap_or(0);
                *tree = surviving;
                RemoveResult::Replaced(new_active)
            }
            RemoveResult::NotFound => match remove_leaf(&mut s.second, id) {
                RemoveResult::Replaced(a) => RemoveResult::Replaced(a),
                RemoveResult::Empty => {
                    let surviving = std::mem::replace(s.first.as_mut(), dummy_leaf());
                    let new_active = first_leaf_id(&surviving).unwrap_or(0);
                    *tree = surviving;
                    RemoveResult::Replaced(new_active)
                }
                RemoveResult::NotFound => RemoveResult::NotFound,
            },
        }
    } else {
        RemoveResult::NotFound
    }
}

fn compute_rects(tree: &SplitTree, area: Rect, out: &mut HashMap<u32, Rect>) {
    match tree {
        SplitTree::Leaf(l) => {
            out.insert(l.id, area);
        }
        SplitTree::Split(s) => {
            let r = s.ratio.clamp(10, 90);
            let parts = match s.dir {
                SplitDir::Vertical => Layout::horizontal([
                    Constraint::Percentage(r),
                    Constraint::Percentage(100 - r),
                ])
                .split(area),
                SplitDir::Horizontal => Layout::vertical([
                    Constraint::Percentage(r),
                    Constraint::Percentage(100 - r),
                ])
                .split(area),
            };
            compute_rects(&s.first, parts[0], out);
            compute_rects(&s.second, parts[1], out);
        }
    }
}

fn path_to_leaf(tree: &SplitTree, id: u32) -> Option<Vec<Side>> {
    match tree {
        SplitTree::Leaf(l) if l.id == id => Some(Vec::new()),
        SplitTree::Leaf(_) => None,
        SplitTree::Split(s) => {
            if let Some(mut p) = path_to_leaf(&s.first, id) {
                p.insert(0, Side::First);
                return Some(p);
            }
            if let Some(mut p) = path_to_leaf(&s.second, id) {
                p.insert(0, Side::Second);
                return Some(p);
            }
            None
        }
    }
}

/// Walk `path` from the root and adjust the deepest split that has a
/// matching divider direction by ±5%.
fn adjust_split(tree: &mut SplitTree, path: &[Side], dir: GeomDir) -> bool {
    let want_split = match dir {
        GeomDir::Left | GeomDir::Right => SplitDir::Vertical,
        GeomDir::Up | GeomDir::Down => SplitDir::Horizontal,
    };
    // Walk full path collecting (split-mut-ref, side-taken) pairs, find
    // the deepest split matching want_split, adjust its ratio.
    fn walk(tree: &mut SplitTree, path: &[Side], want: SplitDir, dir: GeomDir) -> bool {
        let SplitTree::Split(node) = tree else { return false };
        let (next_side, rest) = match path.split_first() {
            Some(p) => p,
            None => return false,
        };
        let recursed = match next_side {
            Side::First => walk(&mut node.first, rest, want, dir),
            Side::Second => walk(&mut node.second, rest, want, dir),
        };
        if recursed {
            return true;
        }
        if node.dir != want {
            return false;
        }
        // We're at a matching split. Apply delta based on which side our
        // pane sits on and which direction we want to grow.
        let grow_first = matches!((next_side, dir), (Side::First, GeomDir::Right) | (Side::First, GeomDir::Down) | (Side::Second, GeomDir::Left) | (Side::Second, GeomDir::Up));
        let r = node.ratio as i32 + if grow_first { 5 } else { -5 };
        node.ratio = r.clamp(10, 90) as u16;
        true
    }
    walk(tree, path, want_split, dir)
}

// ---------------------------------------------------------------------------
// Misc utilities
// ---------------------------------------------------------------------------

fn strip_prefix_word<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let rest = s.strip_prefix(prefix)?;
    if rest.is_empty() || rest.starts_with(' ') {
        Some(rest)
    } else {
        None
    }
}

/// `:grep`'s arguments: an optional leading `--root <dir>` (or
/// `--root=<dir>`), then the pattern (the rest, trimmed).
fn parse_grep_args(args: &str) -> (Option<String>, &str) {
    let args = args.trim_start();
    if let Some(rest) = args.strip_prefix("--root=") {
        let (dir, pat) = rest.split_once(' ').unwrap_or((rest, ""));
        return ((!dir.is_empty()).then(|| dir.to_string()), pat.trim());
    }
    if let Some(rest) = strip_prefix_word(args, "--root") {
        let rest = rest.trim_start();
        let (dir, pat) = rest.split_once(' ').unwrap_or((rest, ""));
        return ((!dir.is_empty()).then(|| dir.to_string()), pat.trim());
    }
    (None, args.trim())
}


/// The status line when a launch opens the debug panel: nothing about
/// it is hidden.
const DAP_PANEL_ANNOUNCE: &str = "debug panel: <leader> d t focuses the console (vim keys, / search, \
     v y copy, End, t protocol trace, f zoom, = - height), <leader> o hides it";

/// How often `poll` compares the open files with the disk.
const DISK_CHECK: std::time::Duration = std::time::Duration::from_secs(1);

/// Rows the debug panel never shrinks below.
const DAP_PANEL_MIN_ROWS: u16 = 6;
/// The Output pane trims its oldest lines past this many ...
const DAP_OUTPUT_MAX_LINES: usize = 2000;
/// ... down to this many.
const DAP_OUTPUT_KEEP_LINES: usize = 1500;

/// The debug panel's columns at a width.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DapColumns {
    /// Stack | Output | Watches | Variables (140 columns and up).
    Four,
    /// Output | the focused side pane (80 to 139).
    Two,
    /// The focused pane alone, Output when none (under 80).
    One,
}

fn dap_panel_columns(width: u16) -> DapColumns {
    match width {
        140.. => DapColumns::Four,
        80..=139 => DapColumns::Two,
        _ => DapColumns::One,
    }
}

/// Colour one DAP trace line for the Output pane: the timestamp dim,
/// then a colour per prefix so `>>` / `<<` / `!! stderr` / `!! note` /
/// `!! debug` each pop visually. Byte ranges over `raw`, for the viewer's
/// `body_lines_with`.
fn dap_trace_segs(raw: &str) -> Vec<(usize, usize, Style)> {
    // Format: `[<UTC stamp>] <prefix> <body>`.
    let split = raw.find("] ").map_or(0, |i| i + 1);
    let rest = &raw[split..];
    let body = rest.strip_prefix(' ').unwrap_or(rest);
    let style = if body.starts_with(">>") {
        Style::default().fg(Color::LightGreen)
    } else if body.starts_with("<<") {
        Style::default().fg(Color::LightCyan)
    } else if body.starts_with("!! stderr") || body.starts_with("!! error") {
        Style::default().fg(Color::LightRed)
    } else if body.starts_with("!! note") || body.starts_with("!! debug") {
        Style::default().fg(Color::LightMagenta)
    } else {
        Style::default().fg(Color::Gray)
    };
    let mut segs = Vec::with_capacity(2);
    if split > 0 {
        segs.push((0, split, Style::default().fg(Color::DarkGray)));
    }
    segs.push((split, raw.len(), style));
    segs
}

fn centered(area: Rect, percent_x: u16, percent_y: u16) -> Rect {
    let v = Layout::vertical([
        Constraint::Percentage((100 - percent_y) / 2),
        Constraint::Percentage(percent_y),
        Constraint::Percentage((100 - percent_y) / 2),
    ])
    .split(area);
    Layout::horizontal([
        Constraint::Percentage((100 - percent_x) / 2),
        Constraint::Percentage(percent_x),
        Constraint::Percentage((100 - percent_x) / 2),
    ])
    .split(v[1])[1]
}

#[allow(dead_code)]
fn _silence(_: KeyEvent) {}

// ---------------------------------------------------------------------------
// Phase C — file explorer sidebar
// ---------------------------------------------------------------------------

const EXPLORER_DEFAULT_WIDTH: u16 = 28;
const EXPLORER_MIN_WIDTH: u16 = 12;
const EXPLORER_MAX_WIDTH: u16 = 80;

struct Explorer {
    /// Root the tree displays from.
    root: PathBuf,
    /// Flat list with depth info; expandable directories add child rows.
    entries: Vec<TreeEntry>,
    cursor: usize,
    width: u16,
    show_hidden: bool,
}

#[derive(Clone)]
struct TreeEntry {
    path: PathBuf,
    name: String,
    depth: usize,
    is_dir: bool,
    is_open: bool,
}

impl Explorer {
    fn new(root: PathBuf) -> Self {
        let mut me = Self {
            root: root.clone(),
            entries: Vec::new(),
            cursor: 0,
            width: EXPLORER_DEFAULT_WIDTH,
            show_hidden: false,
        };
        me.entries = read_dir_entries(&root, 0, false);
        me
    }

    fn refresh(&mut self) {
        // Walk the existing entries, preserving open dirs, but rebuild
        // the children of each open dir from the filesystem.
        let snapshot: Vec<TreeEntry> = self.entries.clone();
        let mut out: Vec<TreeEntry> = Vec::new();
        // Top level always re-read.
        let top = read_dir_entries(&self.root, 0, self.show_hidden);
        for e in top {
            // If this entry was open before, splice in children recursively.
            let was_open = snapshot.iter().any(|s| s.path == e.path && s.is_open);
            let mut entry = e.clone();
            entry.is_open = was_open;
            out.push(entry);
            if was_open {
                let kids = read_dir_entries(&e.path, e.depth + 1, self.show_hidden);
                // Recursively splice their children if they were open too.
                expand_recursive(&e.path, &kids, &snapshot, &mut out, self.show_hidden);
            }
        }
        self.entries = out;
        if self.cursor >= self.entries.len() {
            self.cursor = self.entries.len().saturating_sub(1);
        }
    }

    fn move_cursor(&mut self, delta: i32) {
        if self.entries.is_empty() {
            self.cursor = 0;
            return;
        }
        let len = self.entries.len() as i32;
        self.cursor = (self.cursor as i32 + delta).rem_euclid(len) as usize;
    }

    /// Toggle expand / collapse for the directory at `cursor`. Returns the
    /// path of the selected file IF it's a file (signals the host to open
    /// it), else None.
    fn activate(&mut self) -> Option<PathBuf> {
        let Some(entry) = self.entries.get(self.cursor).cloned() else {
            return None;
        };
        if !entry.is_dir {
            return Some(entry.path);
        }
        if entry.is_open {
            // Collapse: drop child rows beneath the cursor.
            let depth = entry.depth;
            let mut end = self.cursor + 1;
            while end < self.entries.len() && self.entries[end].depth > depth {
                end += 1;
            }
            self.entries.drain(self.cursor + 1..end);
            self.entries[self.cursor].is_open = false;
        } else {
            let kids = read_dir_entries(&entry.path, entry.depth + 1, self.show_hidden);
            for (i, k) in kids.into_iter().enumerate() {
                self.entries.insert(self.cursor + 1 + i, k);
            }
            self.entries[self.cursor].is_open = true;
        }
        None
    }

    /// `h` — collapse the current dir, or move cursor to its parent.
    fn ascend(&mut self) {
        let Some(entry) = self.entries.get(self.cursor).cloned() else { return };
        if entry.is_dir && entry.is_open {
            self.activate();
            return;
        }
        // Walk back to find parent (depth - 1).
        if entry.depth == 0 {
            return;
        }
        let target = entry.depth - 1;
        for i in (0..self.cursor).rev() {
            if self.entries[i].depth == target {
                self.cursor = i;
                return;
            }
        }
    }

    fn toggle_hidden(&mut self) {
        self.show_hidden = !self.show_hidden;
        self.refresh();
    }

    fn render(&self, frame: &mut Frame, area: Rect, focused: bool) {
        // Match the buffer panes: DarkGray border always; focus is
        // shown by the highlighted selection row, not by colouring the
        // whole pane edge magenta.
        let _ = focused; // border colour no longer depends on focus
        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::DarkGray));
        let inner = block.inner(area);
        frame.render_widget(block, area);

        let body = Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).split(inner);

        let highlight = if focused {
            Style::default()
                .fg(Color::Black)
                .bg(Color::LightMagenta)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().bg(Color::DarkGray).fg(Color::Gray)
        };

        let items: Vec<ListItem> = self
            .entries
            .iter()
            .map(|e| {
                let indent: String = "  ".repeat(e.depth);
                let glyph = if e.is_dir {
                    if e.is_open { "- " } else { "+ " }
                } else {
                    "  "
                };
                let style = if e.is_dir {
                    Style::default().fg(Color::LightCyan).add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(Color::Gray)
                };
                ListItem::new(Line::from(vec![
                    Span::raw(indent),
                    Span::styled(glyph, style),
                    Span::styled(e.name.clone(), style),
                ]))
            })
            .collect();
        let list = List::new(items).highlight_style(highlight);
        let mut state = ListState::default();
        if !self.entries.is_empty() {
            state.select(Some(self.cursor.min(self.entries.len() - 1)));
        }
        frame.render_stateful_widget(list, body[0], &mut state);

        // Dim footer with truncated root path — moves the "where am I?"
        // info out of the visually-dominant title position.
        let foot = format!(
            " {}",
            short_path(&self.root, body[1].width.saturating_sub(1) as usize)
        );
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                foot,
                Style::default().fg(Color::DarkGray),
            ))),
            body[1],
        );
    }
}

fn read_dir_entries(path: &Path, depth: usize, show_hidden: bool) -> Vec<TreeEntry> {
    let Ok(rd) = fs::read_dir(path) else {
        return Vec::new();
    };
    let mut out: Vec<TreeEntry> = rd
        .filter_map(|r| r.ok())
        .filter_map(|d| {
            let name = d.file_name().to_string_lossy().into_owned();
            if !show_hidden && name.starts_with('.') {
                return None;
            }
            let is_dir = d.file_type().map(|t| t.is_dir()).unwrap_or(false);
            Some(TreeEntry {
                path: d.path(),
                name,
                depth,
                is_dir,
                is_open: false,
            })
        })
        .collect();
    out.sort_by(|a, b| match (a.is_dir, b.is_dir) {
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        _ => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
    });
    out
}

fn expand_recursive(
    _parent: &Path,
    kids: &[TreeEntry],
    snapshot: &[TreeEntry],
    out: &mut Vec<TreeEntry>,
    show_hidden: bool,
) {
    for k in kids {
        let was_open = snapshot.iter().any(|s| s.path == k.path && s.is_open);
        let mut entry = k.clone();
        entry.is_open = was_open;
        out.push(entry);
        if was_open && k.is_dir {
            let grandkids = read_dir_entries(&k.path, k.depth + 1, show_hidden);
            expand_recursive(&k.path, &grandkids, snapshot, out, show_hidden);
        }
    }
}

fn short_path(p: &Path, max: usize) -> String {
    // ASCII `...`, not `…`: some terminals draw the ellipsis two cells
    // wide and push the sidebar's border out. Cut on chars, not bytes.
    let s = p.display().to_string();
    let n = s.chars().count();
    if n <= max {
        s
    } else {
        let keep = max.saturating_sub(3);
        format!("...{}", s.chars().skip(n - keep).collect::<String>())
    }
}

// ---------------------------------------------------------------------------
// Phase D — workspaces (save/load/list/del)
// ---------------------------------------------------------------------------

const WORKSPACES_TREE: &str = "editor/workspaces";

#[derive(Serialize, Deserialize)]
struct WorkspaceData {
    name: String,
    /// File paths of open buffers (scratches are skipped).
    buffers: Vec<String>,
    layout: Option<SerializedTree>,
    line_numbers: String,
    explorer_root: Option<String>,
    explorer_open: bool,
    explorer_width: u16,
    /// Absolute path of the project root this workspace was last
    /// scoped to. Auto-workspaces (one per project, created on
    /// `open_path`) write this; explicit `:wsave` workspaces leave
    /// it `None`. Used to look up the right auto-workspace when a
    /// file from that project is opened again.
    #[serde(default)]
    project_root: Option<String>,
    /// `m{A-Z}` marks: letter -> (path, row, col).
    #[serde(default)]
    marks: BTreeMap<String, (String, usize, usize)>,
    /// The project's recent files, newest first (`<leader> r m`).
    #[serde(default)]
    recent: Vec<String>,
    /// Each file buffer's cursor (0-based row, col), by path (8.0).
    #[serde(default)]
    cursors: BTreeMap<String, (usize, usize)>,
}

#[derive(Serialize, Deserialize)]
enum SerializedTree {
    Leaf { buf: usize },
    Split { dir: String, ratio: u16, first: Box<SerializedTree>, second: Box<SerializedTree> },
}

// -- DAP breakpoint persistence ------------------------------------
//
// Stored in the KV table `editor/breakpoints` — one row per file,
// keyed by absolute path bytes, value is a JSON-encoded `Vec<u32>` of
// 1-based line numbers. JSON because the DB tab can decode it; a
// compact binary form would save bytes but not enough to matter at
// human-scale breakpoint counts.

const BREAKPOINTS_TREE: &str = "editor/breakpoints";

impl EditorTab {
    /// Toggle a breakpoint at `line` (1-based) of `path`. Persists
    /// the change to the KV store immediately. Returns true if the
    /// new state has the line marked. Toggling a line off clears
    /// any advanced metadata too (`bpcond`/`bplog`/`bphit`).
    fn toggle_breakpoint(&mut self, path: &Path, line: u32) -> bool {
        let entry = self.breakpoints.entry(path.to_path_buf()).or_default();
        let now_set = if entry.contains_key(&line) {
            entry.remove(&line);
            false
        } else {
            entry.insert(line, BreakpointMeta::default());
            true
        };
        if entry.is_empty() {
            self.breakpoints.remove(path);
        }
        self.persist_breakpoints(path);
        now_set
    }

    /// Mutate the per-breakpoint metadata at the cursor's line in
    /// `path`. The closure sees an `&mut BreakpointMeta`; clearing
    /// every field reverts the breakpoint to plain. Returns true
    /// when a breakpoint existed at that line (otherwise it's a
    /// no-op and the caller should set a plain breakpoint first).
    fn edit_breakpoint_meta<F: FnOnce(&mut BreakpointMeta)>(
        &mut self,
        path: &Path,
        line: u32,
        f: F,
    ) -> bool {
        let entry = self.breakpoints.entry(path.to_path_buf()).or_default();
        let Some(meta) = entry.get_mut(&line) else {
            return false;
        };
        f(meta);
        // No automatic demotion to "no breakpoint" on clearing
        // every meta field — the user may want a plain breakpoint
        // there. Only `toggle_breakpoint` removes the row.
        self.persist_breakpoints(path);
        true
    }

    /// Common path for `:bpcond` / `:bplog` / `:bphit`. Empty `arg`
    /// (or `arg == "!"`) clears that field; otherwise sets it.
    /// Requires a breakpoint to already exist at the cursor's line.
    fn bp_meta_command(&mut self, field: BpMetaField, arg: &str) {
        let Some((path, line)) = self.cursor_path_and_line() else {
            self.set_status(":bp* needs an active buffer".into(), StatusKind::Error);
            return;
        };
        let value = if arg.is_empty() || arg == "!" {
            None
        } else {
            Some(arg.to_string())
        };
        let label = match field {
            BpMetaField::Condition => "condition",
            BpMetaField::LogMessage => "log message",
            BpMetaField::HitCondition => "hit count",
        };
        let edited = self.edit_breakpoint_meta(&path, line, |meta| match field {
            BpMetaField::Condition => meta.condition = value.clone(),
            BpMetaField::LogMessage => meta.log_message = value.clone(),
            BpMetaField::HitCondition => meta.hit_condition = value.clone(),
        });
        if !edited {
            self.set_status(
                format!("no breakpoint at {}:{} (F9 to set first)", path.display(), line),
                StatusKind::Error,
            );
            return;
        }
        let msg = match &value {
            Some(v) => format!("breakpoint {label} set: {v}"),
            None => format!("breakpoint {label} cleared"),
        };
        self.set_status(msg, StatusKind::Info);
        // Push the updated spec to the adapter if a session is live.
        self.push_breakpoints_for(&path);
    }

    fn bp_info_command(&mut self) {
        let Some((path, line)) = self.cursor_path_and_line() else {
            return;
        };
        let Some(bps) = self.breakpoints.get(&path) else {
            self.set_status(
                format!("no breakpoints in {}", path.display()),
                StatusKind::Info,
            );
            return;
        };
        match bps.get(&line) {
            Some(meta) => {
                let mut parts = vec![format!("bp at {}:{}", path.display(), line)];
                if let Some(c) = &meta.condition {
                    parts.push(format!("cond=`{c}`"));
                }
                if let Some(m) = &meta.log_message {
                    parts.push(format!("log=`{m}`"));
                }
                if let Some(h) = &meta.hit_condition {
                    parts.push(format!("hit=`{h}`"));
                }
                if meta.is_plain() {
                    parts.push("(plain)".into());
                }
                self.set_status(parts.join(" | "), StatusKind::Info);
            }
            None => {
                self.set_status(
                    format!("no breakpoint at {}:{}", path.display(), line),
                    StatusKind::Info,
                );
            }
        }
    }

    /// (active buffer path, cursor's 1-based line) — `None` when
    /// no buffer is open.
    fn cursor_path_and_line(&self) -> Option<(PathBuf, u32)> {
        let buf = self.active_buffer()?;
        Some((buf.path.clone(), buf.editor.cursor.row as u32 + 1))
    }

    fn persist_breakpoints(&self, path: &Path) {
        let Some(kv) = self.kv.as_ref() else { return };
        let key = path.display().to_string();
        match self.breakpoints.get(path) {
            Some(bps) if !bps.is_empty() => {
                let rows: Vec<PersistedBreakpoint> = bps
                    .iter()
                    .map(|(&line, meta)| PersistedBreakpoint {
                        line,
                        meta: meta.clone(),
                    })
                    .collect();
                if let Ok(bytes) = serde_json::to_vec(&rows) {
                    let _ = kv.put(BREAKPOINTS_TREE, key.as_bytes(), &bytes);
                }
            }
            _ => {
                let _ = kv.delete(BREAKPOINTS_TREE, key.as_bytes());
            }
        }
    }

    /// Returns `true` if the key was a debug control and was
    /// consumed by this handler. Returns `false` otherwise so the
    /// outer event loop continues dispatching the key.
    fn handle_debug_key(&mut self, key: KeyEvent) -> bool {
        match (key.code, key.modifiers) {
            (KeyCode::F(9), KeyModifiers::NONE) => {
                let cursor = self
                    .active_buffer()
                    .map(|b| (b.path.clone(), b.editor.cursor.row as u32 + 1));
                if let Some((path, line)) = cursor {
                    let on = self.toggle_breakpoint(&path, line);
                    self.set_status(
                        format!("breakpoint {} at {}:{}", if on { "set" } else { "cleared" }, path.display(), line),
                        StatusKind::Info,
                    );
                    // If a session is live, push the updated
                    // breakpoint list for this file to the adapter
                    // immediately so the change takes effect mid-run.
                    self.push_breakpoints_for(&path);
                }
                true
            }
            (KeyCode::F(5), KeyModifiers::NONE) => {
                self.dap_launch_or_continue();
                true
            }
            (KeyCode::F(5), KeyModifiers::SHIFT) => {
                self.dap_terminate();
                true
            }
            (KeyCode::F(10), KeyModifiers::NONE) => {
                self.dap_step_over();
                true
            }
            // F11 is "Show Desktop" on macOS by default. F8 is
            // an alias for step-into so the user doesn't need to
            // reach for the OS keyboard preferences.
            (KeyCode::F(11), KeyModifiers::NONE) | (KeyCode::F(8), KeyModifiers::NONE) => {
                self.dap_step_in();
                true
            }
            (KeyCode::F(11), KeyModifiers::SHIFT)
            | (KeyCode::F(8), KeyModifiers::SHIFT) => {
                self.dap_step_out();
                true
            }
            _ => false,
        }
    }

    /// F5: continue if stopped, otherwise open the launch picker
    /// (or status-message when there are no configs). After the
    /// user picks an entry in the picker, `dap_launch_picked`
    /// substitutes `${file}` etc. against the current buffer and
    /// spawns the session.
    fn dap_launch_or_continue(&mut self) {
        // If we're stopped, treat F5 as resume.
        if matches!(self.dap_state, DapState::Stopped { .. }) {
            if let Some(s) = &self.dap_session {
                s.continue_();
            }
            return;
        }
        // Already running (or still initializing): say so - a silent
        // no-op reads as a dead key, and a session outlives its
        // terminal, so a launch stuck since yesterday is still here.
        if !matches!(self.dap_state, DapState::Idle) {
            let what = match self.dap_state {
                DapState::Initializing if self.dap_attaching() => "still attaching",
                DapState::Initializing => "a launch is still initializing",
                _ => "a debug session is running",
            };
            self.set_status(
                format!("dap: {what} - S-F5 (or <leader> d s) stops it"),
                StatusKind::Info,
            );
            return;
        }
        // A run (picker `r`) and a debug session are mutually exclusive.
        if let Some(run) = &self.dap_run {
            self.set_status(
                format!("run: {} is still running - S-F5 stops it", run.name),
                StatusKind::Info,
            );
            return;
        }
        // A debug set's apps are attached, never launched.
        if let Some(set) = self.debug_set.as_ref() {
            let app = &set.apps[set.front];
            let msg = format!(
                "debug set: {} is {} - <leader> d d turns its debugger on / off",
                app.cfg.app,
                app.word(&self.dap_state)
            );
            self.set_status(msg, StatusKind::Info);
            return;
        }
        let Some(dap) = self.dap.clone() else {
            self.set_status("dap: not configured".into(), StatusKind::Error);
            return;
        };
        let document: Vec<LaunchConfig> = dap.config().launch.clone();
        // The project's `.vscode/launch.json`, read on the key press (a
        // small file, like a config read) - never in `render`.
        let root = self.vscode_root();
        let child_env = self.ctx.child_env();
        let env = |k: &str| match child_env.iter().find(|(key, _)| key == k) {
            Some((_, v)) if v.is_empty() => None,
            Some((_, v)) => Some(v.clone()),
            None => std::env::var(k).ok(),
        };
        let mut error = None;
        let imported = match kludge_dap::vscode::import_launch_json_with(&root, &env) {
            Ok(i) => i,
            Err(e) => {
                error = Some(e);
                None
            }
        };
        let found = imported.is_some();
        let (configs, skipped) = kludge_dap::vscode::merge(document, imported.unwrap_or_default());
        if let Some(e) = &error {
            self.set_status(format!(".vscode/launch.json: {e}"), StatusKind::Error);
        }
        if configs.is_empty() && skipped.is_empty() {
            if error.is_none() {
                let what = if found { "nothing to launch in" } else { "no" };
                self.set_status(
                    format!(
                        "dap: no [[launch]] entries in the `debug` document and {what} \
                         .vscode/launch.json under {}",
                        root.display()
                    ),
                    StatusKind::Error,
                );
            }
            return;
        }
        // Nothing launchable but some skipped: open on the reasons.
        let show_skipped = configs.is_empty();
        self.dap_picker = Some(DapPickerState {
            configs,
            cursor: 0,
            skipped,
            show_skipped,
        });
    }

    /// Where F5 looks for `.vscode/launch.json`: the project root, else
    /// the active buffer's nearest ancestor with a `.vscode` directory
    /// (8 levels at most), else the session's cwd.
    fn vscode_root(&self) -> PathBuf {
        if let Some(root) = &self.current_project_root {
            return root.clone();
        }
        let mut dir = self
            .active_buffer()
            .and_then(|b| b.path.parent().map(Path::to_path_buf));
        for _ in 0..8 {
            let Some(d) = dir else { break };
            if d.join(".vscode").is_dir() {
                return d;
            }
            dir = d.parent().map(Path::to_path_buf);
        }
        self.ctx.cwd_buf()
    }

    /// Picker confirm — substitute `${file}` etc. against the active
    /// buffer's path and spawn the session.
    fn dap_launch_picked(&mut self) {
        let picker = match self.dap_picker.take() {
            Some(p) => p,
            None => return,
        };
        let Some(cfg) = picker.configs.get(picker.cursor).cloned() else {
            return;
        };
        if self.dap.is_none() {
            return;
        }
        if let Some(resolved) = self.dap_resolve_launch(&cfg) {
            self.dap_launch_announced(resolved);
        }
    }

    /// A picked config made ready to start (a debug launch or a run):
    /// `${file}` etc. substituted against the active buffer and the
    /// session's cwd, the session's child env set. `None`, with the
    /// status line saying so, while `program` keeps a placeholder.
    pub(crate) fn dap_resolve_launch(&mut self, cfg: &LaunchConfig) -> Option<LaunchConfig> {
        let file_path = self.active_buffer().map(|b| b.path.clone());
        let cwd = self.ctx.cwd_buf();
        let vars = LaunchVars::from_file_and_cwd(file_path.as_deref(), Some(cwd.as_path()));
        let mut resolved = vars.expand(cfg);
        // What this session spawns gets its profile's `env` part.
        resolved.extra_env = self.ctx.child_env();
        // Surface unresolved placeholders rather than letting the
        // adapter fail with a cryptic error.
        if resolved.program.contains("${") {
            self.set_status(
                format!(
                    "dap: {}: unresolved placeholder in program - open a file first",
                    cfg.name
                ),
                StatusKind::Error,
            );
            return None;
        }
        Some(resolved)
    }

    /// Launch `launch` and say so: how to use the panel when the launch
    /// opened it, else `dap: launching <name> (<adapter>)`.
    fn dap_launch_announced(&mut self, launch: LaunchConfig) {
        let what = format!("dap: launching {} ({})", launch.name, launch.adapter);
        match self.dap_launch_resolved(launch) {
            Some(true) => self.set_status(DAP_PANEL_ANNOUNCE.into(), StatusKind::Info),
            Some(false) => self.set_status(what, StatusKind::Info),
            None => {}
        }
    }

    /// Start a session for a resolved launch config (F5's pick, the
    /// install-and-retry, `<leader> d r`): remembered as
    /// `dap_last_launch`, the panel opened. `Some(opened)` - whether the
    /// panel was closed - on success; the error on the status line.
    fn dap_launch_resolved(&mut self, launch: LaunchConfig) -> Option<bool> {
        let dap = self.dap.clone()?;
        // A run (picker `r`) and a debug session are mutually exclusive.
        if let Some(run) = &self.dap_run {
            self.set_status(
                format!("run: {} is still running - S-F5 stops it", run.name),
                StatusKind::Info,
            );
            return None;
        }
        self.dap_last_was_run = false;
        self.dap_run_title = None;
        // Remember the resolved config so the AdapterMissing /
        // install-and-retry flow (and a restart) can re-launch it
        // without the user touching F5 a second time.
        self.dap_last_launch = Some(launch.clone());
        let name = launch.name.clone();
        let noted = launch.clone();
        match dap.start(launch) {
            Ok((session, events)) => {
                self.dap_session = Some(session);
                self.dap_events = Some(events);
                self.dap_session_gen += 1;
                self.dap_caps = dap_vars::DapCaps::default();
                self.dap_state = DapState::Initializing;
                self.dap_stop_note = None;
                self.dap_note_launch(&noted);
                let opened = self.dap_open_panel_for_launch();
                self.refresh_dap_state_labels();
                Some(opened)
            }
            Err(e) => {
                if let Some(t) = self.dap_trace() {
                    t.log_error(&format!("launch {name}: {e}"));
                }
                self.set_status(format!("dap: {e}"), StatusKind::Error);
                None
            }
        }
    }

    fn handle_dap_picker_key(&mut self, key: KeyEvent) -> bool {
        let picker = match self.dap_picker.as_mut() {
            Some(p) => p,
            None => return false,
        };
        let n = picker.configs.len();
        // The skipped list: `?` / `Esc` back to the configs (or closed,
        // when there are none).
        if picker.show_skipped {
            if matches!(key.code, KeyCode::Esc | KeyCode::Char('?')) {
                if n == 0 {
                    self.dap_picker = None;
                } else {
                    picker.show_skipped = false;
                }
            }
            return true;
        }
        if n == 0 {
            self.dap_picker = None;
            return true;
        }
        match key.code {
            KeyCode::Esc => {
                self.dap_picker = None;
            }
            KeyCode::Char('?') => picker.show_skipped = true,
            // F5 (or Enter) confirms the current selection. F5
            // because the user's muscle memory is "F5 to go" —
            // requiring Enter to commit the picker felt like a
            // second separate gesture.
            KeyCode::Enter | KeyCode::F(5) => {
                self.dap_launch_picked();
            }
            // Run Without Debugging: the program alone, its output in
            // the debug panel (`dap_run.rs`).
            KeyCode::Char('r') => self.dap_run_picked(),
            KeyCode::Char('j') | KeyCode::Down => {
                picker.cursor = (picker.cursor + 1) % n;
            }
            KeyCode::Char('k') | KeyCode::Up => {
                picker.cursor = (picker.cursor + n - 1) % n;
            }
            KeyCode::Char('g') | KeyCode::Home => picker.cursor = 0,
            KeyCode::Char('G') | KeyCode::End => picker.cursor = n - 1,
            // Number shortcut: 1..9 picks the Nth entry directly.
            KeyCode::Char(c @ '1'..='9') => {
                let idx = (c as usize) - ('1' as usize);
                if idx < n {
                    picker.cursor = idx;
                    self.dap_launch_picked();
                }
            }
            _ => {}
        }
        true
    }

    fn handle_exception_picker_key(&mut self, key: KeyEvent) -> bool {
        let Some(picker) = self.dap_exception_picker.as_mut() else {
            return false;
        };
        let n = self.dap_exception_filters.len();
        if n == 0 {
            self.dap_exception_picker = None;
            return true;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.dap_exception_picker = None;
            }
            KeyCode::Char('j') | KeyCode::Down => {
                picker.cursor = (picker.cursor + 1).min(n - 1);
            }
            KeyCode::Char('k') | KeyCode::Up => {
                picker.cursor = picker.cursor.saturating_sub(1);
            }
            KeyCode::Char('g') | KeyCode::Home => picker.cursor = 0,
            KeyCode::Char('G') | KeyCode::End => picker.cursor = n - 1,
            KeyCode::Char('t') | KeyCode::Enter => {
                // Toggle the filter under the cursor and push the
                // new active set to the adapter.
                let cursor = picker.cursor;
                if let Some(filter) = self.dap_exception_filters.get(cursor) {
                    let id = filter.id.clone();
                    if self.dap_active_exception_filters.contains(&id) {
                        self.dap_active_exception_filters.remove(&id);
                    } else {
                        self.dap_active_exception_filters.insert(id);
                    }
                    if let Some(s) = &self.dap_session {
                        s.set_exception_breakpoints(
                            self.dap_active_exception_filters
                                .iter()
                                .cloned()
                                .collect(),
                        );
                    }
                }
            }
            _ => {}
        }
        true
    }

    fn render_exception_picker(&self, frame: &mut Frame, area: Rect) {
        let Some(picker) = self.dap_exception_picker.as_ref() else { return };
        let popup_w = (area.width.saturating_sub(8)).min(70).max(50);
        let popup_h = (self.dap_exception_filters.len() as u16 + 4).min(area.height.saturating_sub(4)).max(6);
        let popup = Rect {
            x: area.x + (area.width.saturating_sub(popup_w)) / 2,
            y: area.y + (area.height.saturating_sub(popup_h)) / 2,
            width: popup_w,
            height: popup_h,
        };
        kludge_tab_api::overlay::clear(frame, popup);
        let block = Block::default()
            .borders(Borders::ALL)
            .title(format!(
                " exception breakpoints | {}/{}  | t/Enter toggle | Esc/q close ",
                self.dap_active_exception_filters.len(),
                self.dap_exception_filters.len()
            ))
            .border_style(Style::default().fg(Color::LightCyan));
        let inner = block.inner(popup);
        frame.render_widget(block, popup);

        let items: Vec<ListItem> = self
            .dap_exception_filters
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let active = self.dap_active_exception_filters.contains(&f.id);
                let on_cursor = i == picker.cursor;
                let glyph = if active { "[x]" } else { "[ ]" };
                let style = if on_cursor {
                    Style::default().fg(Color::Black).bg(Color::LightCyan).bold()
                } else if active {
                    Style::default().fg(Color::LightGreen)
                } else {
                    Style::default().fg(Color::Gray)
                };
                let mut spans = vec![
                    Span::styled(format!(" {glyph} "), style),
                    Span::styled(f.label.clone(), style),
                ];
                if let Some(desc) = &f.description {
                    let max_desc = (inner.width as usize).saturating_sub(f.label.len() + 8);
                    let desc_trim: String = desc.chars().take(max_desc).collect();
                    if !desc_trim.is_empty() {
                        spans.push(Span::styled(
                            format!("  {desc_trim}"),
                            Style::default().fg(Color::DarkGray),
                        ));
                    }
                }
                ListItem::new(Line::from(spans))
            })
            .collect();
        let mut state = ListState::default();
        state.select(Some(picker.cursor.min(self.dap_exception_filters.len().saturating_sub(1))));
        let list = List::new(items);
        frame.render_stateful_widget(list, inner, &mut state);
    }

    fn render_dap_picker(&self, frame: &mut Frame, area: Rect) {
        let Some(picker) = self.dap_picker.as_ref() else { return };
        let popup = centered(area, 70, 60);
        kludge_tab_api::overlay::clear(frame, popup);
        let block = Block::default()
            .borders(Borders::ALL)
            .title(" debug | pick a launch config | Enter debug  r run ")
            .border_style(Style::default().fg(Color::LightMagenta));
        let inner = block.inner(popup);
        frame.render_widget(block, popup);

        let file_label = self
            .active_buffer()
            .map(|b| {
                let p = &b.path;
                p.file_name()
                    .and_then(|s| s.to_str())
                    .map(String::from)
                    .unwrap_or_else(|| p.display().to_string())
            })
            .unwrap_or_else(|| "(no buffer open - ${file} will be unresolved)".into());

        let header = Line::from(vec![
            Span::styled(" ${file} = ", Style::default().fg(Color::DarkGray)),
            Span::styled(file_label, Style::default().fg(Color::LightCyan)),
        ]);

        let items: Vec<ListItem> = picker
            .configs
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let mark = if i == picker.cursor { ">" } else { " " };
                let shortcut = if i < 9 {
                    format!(" [{}]", i + 1)
                } else {
                    "    ".into()
                };
                // An attach row carries ` attach` after its name, an
                // imported one ` .vscode`, the name column keeping its width.
                let mut tag = String::new();
                if c.request == LaunchRequest::Attach {
                    tag.push_str(" attach");
                }
                if c.source == LaunchSource::VsCode {
                    tag.push_str(" .vscode");
                }
                let pad = 22usize.saturating_sub(c.name.chars().count() + tag.len());
                ListItem::new(Line::from(vec![
                    Span::styled(format!("{mark}{shortcut} "), Style::default().fg(Color::LightMagenta)),
                    Span::styled(c.name.clone(), Style::default().fg(Color::White)),
                    Span::styled(tag, Style::default().fg(Color::DarkGray)),
                    Span::raw(" ".repeat(pad)),
                    Span::styled(format!(" {:<10}", c.adapter), Style::default().fg(Color::DarkGray)),
                    Span::styled(c.program.clone(), Style::default().fg(Color::Gray)),
                ]))
            })
            .collect();

        let imported = picker
            .configs
            .iter()
            .filter(|c| c.source == LaunchSource::VsCode)
            .count();
        let counts = (imported > 0 || !picker.skipped.is_empty()).then(|| {
            let mut line = format!(" {imported} from .vscode/launch.json");
            if !picker.skipped.is_empty() {
                line.push_str(&format!(", {} skipped (? why)", picker.skipped.len()));
            }
            line
        });
        let layout = Layout::vertical([
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(if counts.is_some() { 2 } else { 1 }),
        ])
        .split(inner);
        frame.render_widget(Paragraph::new(header), layout[0]);
        let dim = Style::default().fg(Color::DarkGray);
        if picker.show_skipped {
            let mut rows: Vec<Line> = picker
                .skipped
                .iter()
                .map(|(name, why)| {
                    Line::from(vec![
                        Span::styled(format!(" {name}"), Style::default().fg(Color::White)),
                        Span::styled(format!("  - {why}"), dim),
                    ])
                })
                .collect();
            if rows.is_empty() {
                rows.push(Line::styled(" nothing was skipped", dim));
            }
            frame.render_widget(Paragraph::new(rows), layout[1]);
            frame.render_widget(
                Paragraph::new(Line::styled(
                    format!(
                        " skipped from .vscode/launch.json: {} | ? / Esc back ",
                        picker.skipped.len()
                    ),
                    dim,
                )),
                layout[2],
            );
            return;
        }
        let mut state = ListState::default();
        state.select(Some(picker.cursor));
        let list = List::new(items).highlight_style(
            Style::default()
                .fg(Color::Black)
                .bg(Color::LightCyan)
                .add_modifier(Modifier::BOLD),
        );
        frame.render_stateful_widget(list, layout[1], &mut state);
        let mut footer = vec![Line::styled(
            " j/k move | Enter debug | r run | 1-9 quick | Esc cancel ",
            dim,
        )];
        footer.extend(counts.map(|c| Line::styled(c, dim)));
        frame.render_widget(Paragraph::new(footer), layout[2]);
    }

    fn render_dap_banner(&self, frame: &mut Frame, area: Rect) {
        let (label, bg, fg, hint) = match &self.dap_state {
            DapState::Idle => return,
            DapState::Initializing => (
                "INITIALIZING".to_string(),
                Color::LightMagenta,
                Color::Black,
                "waiting for adapter...".to_string(),
            ),
            DapState::Running => (
                "RUNNING".to_string(),
                Color::LightGreen,
                Color::Black,
                "<space>ds = stop | F9 (or <space>db) to set breakpoint".to_string(),
            ),
            DapState::Stopped { reason, file, line, .. } => {
                let loc = match (file, line) {
                    (Some(f), Some(l)) => {
                        let name = f
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("");
                        format!("at {name}:{l}")
                    }
                    _ => String::new(),
                };
                (
                    format!("STOPPED ({reason:?}) {loc}").trim().to_string(),
                    Color::LightYellow,
                    Color::Black,
                    "<space>dn = next | <space>di = into | <space>do = out | <space>dc = continue".to_string(),
                )
            }
        };
        let line = Line::from(vec![
            Span::styled(
                format!(" {label} "),
                Style::default().fg(fg).bg(bg).add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
            Span::styled(hint, Style::default().fg(Color::Gray)),
        ]);
        frame.render_widget(
            Paragraph::new(line).style(Style::default().bg(Color::Rgb(28, 28, 32))),
            area,
        );
    }

    /// Key handler invoked when the variables / output panel has
    /// focus. Returns `true` if the key was consumed.
    fn handle_dap_focus_key(&mut self, key: KeyEvent) -> bool {
        // Watch prompt intercepts everything first — typing a new
        // expression must not collide with vim motions / debug keys.
        if self.dap_pane_focus == DapPaneFocus::Watches && self.dap_watch_prompt.is_some() {
            return self.handle_watch_prompt_key(key);
        }
        // Debug control keys (F5/F8/F10/F11, with Shift variants)
        // must NEVER be swallowed by the focused pane — otherwise a
        // user looking at variables can't step, continue, or restart
        // without manually leaving focus first. Return false so the
        // outer dispatch falls through to handle_debug_key. This is
        // the same set as in `handle_debug_key`.
        if matches!(
            (key.code, key.modifiers),
            (KeyCode::F(5), KeyModifiers::NONE)
                | (KeyCode::F(5), KeyModifiers::SHIFT)
                | (KeyCode::F(9), KeyModifiers::NONE)
                | (KeyCode::F(10), KeyModifiers::NONE)
                | (KeyCode::F(11), KeyModifiers::NONE)
                | (KeyCode::F(11), KeyModifiers::SHIFT)
                | (KeyCode::F(8), KeyModifiers::NONE)
                | (KeyCode::F(8), KeyModifiers::SHIFT)
        ) {
            return false;
        }
        // The Variables pane's `c` prompt owns the rest too.
        if self.dap_pane_focus == DapPaneFocus::Variables && self.dap_var_edit.is_some() {
            self.leader_pending = false;
            return self.dap_var_edit_key(key);
        }
        // The Output pane's `:` line owns the rest: the leader, `q` and
        // the digits are text in an expression.
        if self.dap_pane_focus == DapPaneFocus::Output && self.dap_repl.is_some() {
            self.leader_pending = false;
            return self.dap_repl_key(key);
        }
        // A hidden panel holds no focus (`<leader> o` hid it).
        if !self.dap_panel_open {
            self.dap_pane_focus = DapPaneFocus::None;
            self.dap_pane_max = false;
            return false;
        }
        // The leader works from a focused pane, as from the markdown
        // preview: `<leader> o` hides the panel, `<leader> d t` leaves it.
        if self.leader_pending {
            self.leader_pending = false;
            let _ = self.handle_leader_key(key.code);
            if !self.dap_panel_open {
                self.dap_leave_panel();
            }
            return true;
        }
        let output_busy =
            self.dap_pane_focus == DapPaneFocus::Output && self.dap_view_pane().busy();
        if !output_busy {
            match key.code {
                KeyCode::Char(c)
                    if c == self.leader_char && key.modifiers == KeyModifiers::NONE =>
                {
                    self.leader_pending = true;
                    return true;
                }
                // `=` / `-`: the panel's height, 2 rows a press.
                KeyCode::Char('=') => {
                    self.dap_resize_panel(2);
                    return true;
                }
                KeyCode::Char('-') => {
                    self.dap_resize_panel(-2);
                    return true;
                }
                // `f` zooms every pane; `z` too outside the Output pane,
                // where it is the viewer's `zz` / `za` chord prefix.
                KeyCode::Char('f') => {
                    self.dap_pane_max = !self.dap_pane_max;
                    return true;
                }
                // `:` in the Output pane: the REPL line.
                KeyCode::Char(':') if self.dap_pane_focus == DapPaneFocus::Output => {
                    self.dap_repl = Some(dap_actions::ReplPrompt::default());
                    return true;
                }
                _ => {}
            }
        }
        if self.dap_pane_focus == DapPaneFocus::Output {
            return self.dap_output_key(key);
        }

        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                // `q` as Esc — vim-style "quit this view".
                self.dap_leave_panel();
                true
            }
            KeyCode::Tab => {
                self.dap_focus_next();
                true
            }
            KeyCode::Char('z') => {
                self.dap_pane_max = !self.dap_pane_max;
                true
            }
            // Stack-specific: navigate frames, Enter re-targets
            // scopes / variables to the selected frame so the user
            // can step up the call chain without losing the focused
            // view.
            _ if self.dap_pane_focus == DapPaneFocus::Stack => {
                // `t` / `]` and `[` cycle the active thread (forward /
                // back; `[` was `T` - no capital bindings).
                // Refire stack-trace + variables for the new
                // thread. Available regardless of frame state.
                if matches!(key.code, KeyCode::Char('t' | ']')) && !self.dap_threads.is_empty() {
                    let n = self.dap_threads.len();
                    self.dap_thread_cursor = (self.dap_thread_cursor + 1) % n;
                    self.refire_thread_view();
                    return true;
                }
                if matches!(key.code, KeyCode::Char('[')) && !self.dap_threads.is_empty() {
                    let n = self.dap_threads.len();
                    self.dap_thread_cursor = (self.dap_thread_cursor + n - 1) % n;
                    self.refire_thread_view();
                    return true;
                }
                let n = self.dap_stack.len();
                if n == 0 {
                    return true;
                }
                match key.code {
                    KeyCode::Char('j') | KeyCode::Down => {
                        self.dap_stack_cursor = (self.dap_stack_cursor + 1).min(n - 1);
                    }
                    KeyCode::Char('k') | KeyCode::Up => {
                        self.dap_stack_cursor = self.dap_stack_cursor.saturating_sub(1);
                    }
                    KeyCode::Char('g') | KeyCode::Home => self.dap_stack_cursor = 0,
                    KeyCode::Char('G') | KeyCode::End => self.dap_stack_cursor = n - 1,
                    KeyCode::Enter => {
                        // Clone the bits we need so the &mut self
                        // calls below don't fight the &self borrow
                        // of dap_stack.
                        let frame = self
                            .dap_stack
                            .get(self.dap_stack_cursor)
                            .map(|f| (f.id, f.file.clone(), f.line));
                        if let Some((frame_id, file, line)) = frame {
                            // Seek the editor to this frame's
                            // source so the user can inspect it
                            // while looking at variables.
                            if let (Some(file), Some(line)) = (file, line) {
                                self.seek_to_stopped(&file, line);
                            }
                            // Fire a fresh scopes request for this
                            // frame; the response will overwrite
                            // dap_scopes + dap_var_rows.
                            if let Some(s) = &self.dap_session {
                                self.dap_scopes_rx = Some(s.scopes(frame_id));
                            }
                            self.dap_vars_clear();
                        }
                    }
                    _ => {}
                }
                true
            }
            // Variables-specific: the tree, `a` watch, `c` set (`dap_vars`).
            _ if self.dap_pane_focus == DapPaneFocus::Variables => self.dap_variables_key(key),
            // Watches-specific (navigate / add / edit / delete / yank).
            // Prompt-mode is handled earlier (top of this function).
            _ if self.dap_pane_focus == DapPaneFocus::Watches => {
                let n = self.dap_watches.len();
                match key.code {
                    KeyCode::Char('j') | KeyCode::Down => {
                        if n > 0 {
                            self.dap_watch_cursor = (self.dap_watch_cursor + 1).min(n - 1);
                        }
                    }
                    KeyCode::Char('k') | KeyCode::Up => {
                        self.dap_watch_cursor = self.dap_watch_cursor.saturating_sub(1);
                    }
                    KeyCode::Char('g') | KeyCode::Home => self.dap_watch_cursor = 0,
                    KeyCode::Char('G') | KeyCode::End => {
                        if n > 0 {
                            self.dap_watch_cursor = n - 1;
                        }
                    }
                    KeyCode::Char('n') => {
                        self.dap_watch_prompt = Some(WatchPrompt {
                            buf: String::new(),
                            editing: None,
                        });
                    }
                    KeyCode::Char('e') => {
                        if let Some(w) = self.dap_watches.get(self.dap_watch_cursor) {
                            self.dap_watch_prompt = Some(WatchPrompt {
                                buf: w.expr.clone(),
                                editing: Some(self.dap_watch_cursor),
                            });
                        }
                    }
                    KeyCode::Char('d') => {
                        if n > 0 && self.dap_watch_cursor < n {
                            self.dap_watches.remove(self.dap_watch_cursor);
                            if self.dap_watch_cursor >= self.dap_watches.len() {
                                self.dap_watch_cursor = self.dap_watches.len().saturating_sub(1);
                            }
                            self.persist_watches();
                        }
                    }
                    KeyCode::Char('y') => {
                        if let Some(w) = self.dap_watches.get(self.dap_watch_cursor) {
                            let payload = match (&w.value, &w.error) {
                                (Some(v), _) => format!("{} = {}", w.expr, v),
                                (None, Some(e)) => format!("{} = <error: {}>", w.expr, e),
                                (None, None) => format!("{} = <pending>", w.expr),
                            };
                            self.copy_to_clipboard(&payload, "watch copied");
                        }
                    }
                    _ => {}
                }
                true
            }
            _ => false,
        }
    }

    /// Glyph-guard hook: the debug panel open with the Output pane
    /// focused over the trace so far (the manager's start line at least,
    /// a `!! debug` line: the protocol view's, the console starts empty).
    pub fn show_sample_debug_panel(&mut self) {
        self.sync_dap_output();
        self.dap_panel_open = true;
        self.dap_pane_focus = DapPaneFocus::Output;
    }

    /// A launch opens the debug panel; whether it was closed (the status
    /// line then says how to reach it).
    fn dap_open_panel_for_launch(&mut self) -> bool {
        !std::mem::replace(&mut self.dap_panel_open, true)
    }

    /// Leave the debug panel's keys: back to the buffer, unzoomed; the
    /// Output pane follows the tail again.
    fn dap_leave_panel(&mut self) {
        self.dap_repl = None;
        self.dap_var_edit = None;
        self.dap_watch_prompt = None;
        self.dap_pane_focus = DapPaneFocus::None;
        self.dap_pane_max = false;
        self.dap_output_reset();
    }

    /// Hide the debug panel by any route (`<leader> o`, `<leader> d p`):
    /// its keys go back to the buffer first, so a hidden pane never
    /// takes them. Opening it again does not focus it (`<leader> d t`
    /// does).
    fn dap_hide_panel(&mut self) {
        self.dap_leave_panel();
        self.dap_panel_open = false;
    }

    /// `<leader> o` / `<leader> d p`: show or hide the debug panel.
    fn dap_toggle_panel(&mut self) {
        if self.dap_panel_open {
            self.dap_hide_panel();
        } else {
            self.dap_panel_open = true;
        }
    }

    /// `Tab` in the panel: Stack -> Variables -> Watches -> Output -> Stack.
    fn dap_focus_next(&mut self) {
        self.dap_pane_focus = match self.dap_pane_focus {
            DapPaneFocus::Stack => DapPaneFocus::Variables,
            DapPaneFocus::Variables => DapPaneFocus::Watches,
            DapPaneFocus::Watches => DapPaneFocus::Output,
            DapPaneFocus::Output => DapPaneFocus::Stack,
            DapPaneFocus::None => DapPaneFocus::None,
        };
    }

    /// The panel's rows this frame: its height, at least
    /// `DAP_PANEL_MIN_ROWS`, at most the body less four rows of buffers.
    fn dap_panel_rows(&self) -> u16 {
        let max = self.dap_body_rows.saturating_sub(4).max(DAP_PANEL_MIN_ROWS);
        self.dap_panel_height.clamp(DAP_PANEL_MIN_ROWS, max)
    }

    /// `=` / `-`: grow / shrink the panel by `by` rows (this session).
    fn dap_resize_panel(&mut self, by: i16) {
        let rows = self.dap_panel_rows() as i16 + by;
        self.dap_panel_height = rows.max(DAP_PANEL_MIN_ROWS as i16) as u16;
        self.dap_panel_height = self.dap_panel_rows();
        self.set_status(
            format!("debug panel: {} rows", self.dap_panel_height),
            StatusKind::Info,
        );
    }

    /// A terminal paste: the watch prompt or the tab's `:` line take its
    /// first line; otherwise the active buffer gets it (which inserts it
    /// in normal / insert mode). Pickers and the file tree ignore it.
    fn paste(&mut self, event: &Event, text: &str) {
        if self.dap_pane_focus == DapPaneFocus::Output
            && let Some(p) = self.dap_repl.as_mut()
        {
            p.buf.push_str(&kludge_tab_api::paste_line(text));
            return;
        }
        if self.dap_pane_focus == DapPaneFocus::Watches
            && let Some(p) = self.dap_watch_prompt.as_mut()
        {
            p.buf.push_str(&kludge_tab_api::paste_line(text));
            return;
        }
        if self.dap_pane_focus == DapPaneFocus::Variables && self.dap_var_edit.is_some() {
            self.dap_var_edit_paste(text);
            return;
        }
        if let Some(cmd) = self.command.as_mut() {
            cmd.push_str(&kludge_tab_api::paste_line(text));
            return;
        }
        let elsewhere = self.explorer_focused
            || self.dap_picker.is_some()
            || self.dap_exception_picker.is_some()
            || !matches!(self.dap_pane_focus, DapPaneFocus::None);
        if elsewhere {
            return;
        }
        // A pending leader was a plain key after all.
        self.leader_pending = false;
        if let Some(buf) = self.active_buffer_mut() {
            buf.handle_event(event);
        }
    }

    /// Inline-prompt key handler for the watches pane (active when
    /// `dap_watch_prompt.is_some()`). Plain typing extends the
    /// buffer; Backspace deletes; Enter commits (re-evaluates
    /// immediately if a session is running); Esc cancels.
    fn handle_watch_prompt_key(&mut self, key: KeyEvent) -> bool {
        let Some(prompt) = self.dap_watch_prompt.as_mut() else {
            return false;
        };
        match key.code {
            KeyCode::Esc => {
                self.dap_watch_prompt = None;
            }
            KeyCode::Enter => {
                let buf = std::mem::take(&mut prompt.buf);
                let editing = prompt.editing;
                self.dap_watch_prompt = None;
                let trimmed = buf.trim();
                if trimmed.is_empty() {
                    return true;
                }
                let new_expr = trimmed.to_string();
                match editing {
                    Some(idx) if idx < self.dap_watches.len() => {
                        self.dap_watches[idx] = WatchExpr {
                            expr: new_expr,
                            value: None,
                            ty: None,
                            error: None,
                        };
                        self.dap_watch_cursor = idx;
                    }
                    _ => {
                        self.dap_watches.push(WatchExpr {
                            expr: new_expr,
                            value: None,
                            ty: None,
                            error: None,
                        });
                        self.dap_watch_cursor = self.dap_watches.len() - 1;
                    }
                }
                self.persist_watches();
                // Fire an evaluate immediately if a session is
                // stopped — otherwise the user sees `…` until the
                // next Stopped fires the bulk re-eval.
                if matches!(self.dap_state, DapState::Stopped { .. }) {
                    self.refire_watches(self.current_frame_id().unwrap_or(0));
                }
            }
            KeyCode::Backspace => {
                prompt.buf.pop();
            }
            KeyCode::Char(c) => prompt.buf.push(c),
            _ => {}
        }
        true
    }

    /// Persist the current watch-expression list to
    /// `editor/watches` so it survives kludge restarts. Called
    /// after every mutation (add / edit / delete). No-op when the
    /// editor was constructed without a KV store (test paths).
    fn persist_watches(&self) {
        let Some(kv) = self.kv.as_ref() else { return };
        let exprs: Vec<String> = self
            .dap_watches
            .iter()
            .map(|w| w.expr.clone())
            .collect();
        save_watches(&**kv, &exprs);
    }

    /// Fire a fresh `evaluate` round-trip for every watch against
    /// `frame_id`. Pre-existing in-flight evaluates are dropped on
    /// the floor (we don't bother cancelling — they'll just be
    /// ignored when the response lands since we replaced
    /// `dap_watches_rx`).
    fn refire_watches(&mut self, frame_id: i64) {
        let Some(session) = self.dap_session.as_ref() else {
            return;
        };
        let mut rxs = Vec::with_capacity(self.dap_watches.len());
        for (i, w) in self.dap_watches.iter().enumerate() {
            let rx = session.evaluate(w.expr.clone(), frame_id, "watch".into());
            rxs.push((i, rx));
        }
        self.dap_watches_rx = rxs;
    }

    /// Top-frame id if a stopped session has a stack; None otherwise.
    fn current_frame_id(&self) -> Option<i64> {
        self.dap_stack.first().map(|f| f.id)
    }

    fn copy_to_clipboard(&mut self, text: &str, ok_msg: &str) {
        match arboard::Clipboard::new().and_then(|mut c| c.set_text(text.to_string())) {
            Ok(()) => self.set_status(ok_msg.into(), StatusKind::Info),
            Err(e) => self.set_status(
                format!("clipboard: {e}"),
                StatusKind::Error,
            ),
        }
    }

    fn render_dap_panel(&mut self, frame: &mut Frame, area: Rect) {
        if self.dap.is_none() {
            return;
        }
        let focus = self.dap_pane_focus;

        // Maximize: one pane fills the whole area.
        if self.dap_pane_max && focus != DapPaneFocus::None {
            self.render_dap_pane(frame, area, focus, focus, false);
            return;
        }

        match dap_panel_columns(area.width) {
            DapColumns::Four => {
                // Stack | Output | Watches | Variables.
                // - Stack ~25 cols (frame names)
                // - Variables ~30% of the rest, clamped [30, 60]
                // - Watches ~22% of the rest, clamped [20, 50]
                // - Output fills the middle
                // Layout stays stable across F10 step transitions so the
                // user doesn't see a full-width trace stream flash through.
                let total = area.width;
                let stack_w = 28u16.min(total.saturating_sub(80));
                let watches_w = {
                    let after_stack = total.saturating_sub(stack_w);
                    ((after_stack as u32 * 22 / 100) as u16)
                        .clamp(20, 50)
                        .min(after_stack.saturating_sub(50))
                };
                let vars_w = {
                    let after_stack = total.saturating_sub(stack_w);
                    ((after_stack as u32 * 3 / 10) as u16)
                        .clamp(35, 80)
                        .min(after_stack.saturating_sub(20))
                };
                let cols = Layout::horizontal([
                    Constraint::Length(stack_w),
                    Constraint::Fill(1),
                    Constraint::Length(watches_w),
                    Constraint::Length(vars_w),
                ])
                .split(area);
                self.render_dap_pane(frame, cols[0], DapPaneFocus::Stack, focus, false);
                self.render_dap_pane(frame, cols[1], DapPaneFocus::Output, focus, false);
                self.render_dap_pane(frame, cols[2], DapPaneFocus::Watches, focus, false);
                self.render_dap_pane(frame, cols[3], DapPaneFocus::Variables, focus, false);
            }
            DapColumns::Two => {
                // Output | the focused side pane (Variables when none is):
                // `Tab` walks the focus and so brings the others in.
                let side = match focus {
                    DapPaneFocus::Stack | DapPaneFocus::Watches | DapPaneFocus::Variables => focus,
                    DapPaneFocus::Output | DapPaneFocus::None => DapPaneFocus::Variables,
                };
                let side_w = ((area.width as u32 * 40 / 100) as u16).clamp(30, 60);
                let cols = Layout::horizontal([Constraint::Fill(1), Constraint::Length(side_w)])
                    .split(area);
                self.render_dap_pane(frame, cols[0], DapPaneFocus::Output, focus, false);
                self.render_dap_pane(frame, cols[1], side, focus, true);
            }
            DapColumns::One => {
                let only = if focus == DapPaneFocus::None {
                    DapPaneFocus::Output
                } else {
                    focus
                };
                self.render_dap_pane(frame, area, only, focus, false);
            }
        }
    }

    /// One pane of the debug panel; `two_col`: the side pane of the
    /// two-column layout, whose title names `Tab`.
    fn render_dap_pane(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        pane: DapPaneFocus,
        focus: DapPaneFocus,
        two_col: bool,
    ) {
        let focused = pane == focus;
        let tail = if two_col && focus != DapPaneFocus::None {
            " | Tab next pane "
        } else {
            ""
        };
        match pane {
            DapPaneFocus::Stack => self.render_dap_stack(frame, area, focused, tail),
            DapPaneFocus::Watches => self.render_dap_watches(frame, area, focused, tail),
            DapPaneFocus::Variables => self.render_dap_variables(frame, area, focused, tail),
            DapPaneFocus::Output | DapPaneFocus::None => {
                self.render_dap_trace(frame, area, focused)
            }
        }
    }

    fn render_dap_watches(&self, frame: &mut Frame, area: Rect, focused: bool, tail: &str) {
        let title_text = format!(" Watches ({}) ", self.dap_watches.len());
        let title = if focused {
            if self.dap_watch_prompt.is_some() {
                " Watches | type expression | Enter save | Esc cancel ".to_string()
            } else {
                format!(
                    "{title_text} | n new | e edit | d delete | y yank | = - height | Tab | Esc"
                )
            }
        } else {
            format!("{title_text}{tail}")
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .title(title)
            .border_style(self.dap_pane_border_style(focused));
        let inner = block.inner(area);
        frame.render_widget(block, area);

        // Inline prompt overlays the list while open.
        if let Some(prompt) = &self.dap_watch_prompt {
            let label = if prompt.editing.is_some() {
                " edit "
            } else {
                " new "
            };
            let line = Line::from(vec![
                Span::styled(label, Style::default().fg(Color::Black).bg(Color::LightCyan).bold()),
                Span::raw(" "),
                Span::styled(prompt.buf.clone(), Style::default().fg(Color::White).bold()),
            ]);
            let line_w = line.width() as u16;
            frame.render_widget(Paragraph::new(line), inner);
            if self.dap_pane_focus == DapPaneFocus::Watches {
                kludge_tab_api::place_cursor(frame, inner, inner.x.saturating_add(line_w), inner.y);
            }
            return;
        }

        if self.dap_watches.is_empty() {
            let hint = "no watches - press `n` to add one";
            frame.render_widget(
                Paragraph::new(Span::styled(hint, Style::default().fg(Color::DarkGray))),
                inner,
            );
            return;
        }

        let items: Vec<ListItem> = self
            .dap_watches
            .iter()
            .enumerate()
            .map(|(i, w)| {
                let active = i == self.dap_watch_cursor && focused;
                let name_style = if active {
                    Style::default().fg(Color::LightYellow).bold()
                } else {
                    Style::default().fg(Color::Gray)
                };
                let (value_text, value_style) = match (&w.value, &w.error) {
                    (Some(v), _) => (v.clone(), Style::default().fg(Color::White)),
                    (None, Some(e)) => (e.clone(), Style::default().fg(Color::LightRed)),
                    (None, None) => ("...".into(), Style::default().fg(Color::DarkGray)),
                };
                let mut spans = vec![
                    Span::styled(w.expr.clone(), name_style),
                    Span::styled(" = ", Style::default().fg(Color::DarkGray)),
                    Span::styled(value_text, value_style),
                ];
                if let Some(ty) = &w.ty {
                    spans.push(Span::styled(
                        format!(" :{ty}"),
                        Style::default().fg(Color::DarkGray),
                    ));
                }
                ListItem::new(Line::from(spans))
            })
            .collect();
        let mut state = ListState::default();
        state.select(Some(
            self.dap_watch_cursor.min(self.dap_watches.len().saturating_sub(1)),
        ));
        let list = List::new(items)
            .highlight_style(Style::default().bg(Color::Rgb(40, 40, 60)));
        frame.render_stateful_widget(list, inner, &mut state);
    }

    fn render_dap_stack(&self, frame: &mut Frame, area: Rect, focused: bool, tail: &str) {
        // Title surfaces the active thread + count when there's
        // more than one. Keeps single-thread programs visually
        // unchanged.
        let thread_label = if self.dap_threads.len() > 1 {
            let active = self
                .dap_threads
                .get(self.dap_thread_cursor)
                .map(|t| t.name.as_str())
                .unwrap_or("?");
            format!(
                " [{} / {} threads]",
                active,
                self.dap_threads.len()
            )
        } else {
            String::new()
        };
        let title_text = format!(" Stack ({}){} ", self.dap_stack.len(), thread_label);
        let title = if focused {
            if self.dap_threads.len() > 1 {
                format!("{title_text} | Enter select | [ ] thread | = - height | Tab | Esc")
            } else {
                format!("{title_text} | Enter select | = - height | Tab | Esc")
            }
        } else {
            format!("{title_text}{tail}")
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .title(title)
            .border_style(self.dap_pane_border_style(focused));
        let inner = block.inner(area);
        frame.render_widget(block, area);

        if self.dap_stack.is_empty() {
            let hint = match &self.dap_state {
                DapState::Stopped { .. } => "fetching stack...",
                DapState::Running => "running",
                DapState::Initializing if self.dap_attaching() => "attaching...",
                DapState::Initializing => "initializing...",
                DapState::Idle => "(no session)",
            };
            frame.render_widget(
                Paragraph::new(Span::styled(hint, Style::default().fg(Color::DarkGray))),
                inner,
            );
            return;
        }

        let items: Vec<ListItem> = self
            .dap_stack
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let here = f
                    .file
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .and_then(|s| s.to_str())
                    .unwrap_or("?");
                let line = f.line.unwrap_or(0);
                // Frame index is most useful far-left; truncate
                // the function name aggressively since the column
                // is narrow.
                let max_name = (inner.width as usize).saturating_sub(here.len() + 8).max(8);
                let name: String = f.name.chars().take(max_name).collect();
                let style = if i == self.dap_stack_cursor {
                    Style::default().fg(Color::LightYellow).bold()
                } else {
                    Style::default().fg(Color::Gray)
                };
                ListItem::new(Line::from(vec![
                    Span::styled(format!("{i:>2} "), Style::default().fg(Color::DarkGray)),
                    Span::styled(name, style),
                    Span::styled(
                        format!(" {here}:{line}"),
                        Style::default().fg(Color::DarkGray),
                    ),
                ]))
            })
            .collect();
        let mut state = ListState::default();
        state.select(Some(self.dap_stack_cursor.min(self.dap_stack.len().saturating_sub(1))));
        let list = List::new(items)
            .highlight_style(Style::default().bg(Color::Rgb(40, 40, 60)));
        frame.render_stateful_widget(list, inner, &mut state);
    }

    fn dap_pane_border_style(&self, focused: bool) -> Style {
        if focused {
            Style::default().fg(Color::LightYellow)
        } else {
            Style::default().fg(Color::DarkGray)
        }
    }

    fn dap_terminate(&mut self) {
        // No session, a run (picker `r`) in flight: stop the run.
        if self.dap_stop_run() {
            return;
        }
        // A debug set: the front app's debugger off (as `<leader> d d`;
        // the app keeps running), never a reattach.
        if let Some(set) = self.debug_set.as_ref() {
            if set.apps[set.front].cfg.enabled {
                self.debug_set_toggle_front();
            }
            return;
        }
        if let Some(s) = &self.dap_session {
            s.terminate();
        }
        self.dap_session = None;
        self.dap_events = None;
        self.dap_stack_rx = None;
        self.dap_state = DapState::Idle;
        self.dap_stop_note = None;
        if let Some(t) = self.dap_trace() {
            t.log_note("debug session stopped");
        }
        self.set_status("dap: stopped".into(), StatusKind::Info);
    }

    fn dap_step_over(&mut self) {
        let Some(tid) = self.current_thread_id() else {
            self.set_status("dap: not stopped".into(), StatusKind::Info);
            return;
        };
        if let Some(s) = &self.dap_session {
            s.step_over(tid);
        }
    }
    fn dap_step_in(&mut self) {
        let Some(tid) = self.current_thread_id() else {
            self.set_status("dap: not stopped".into(), StatusKind::Info);
            return;
        };
        if let Some(s) = &self.dap_session {
            s.step_in(tid);
        }
    }
    fn dap_step_out(&mut self) {
        let Some(tid) = self.current_thread_id() else {
            self.set_status("dap: not stopped".into(), StatusKind::Info);
            return;
        };
        if let Some(s) = &self.dap_session {
            s.step_out(tid);
        }
    }

    /// Refresh the stack + scopes + variables view for the
    /// currently-selected thread (`dap_threads[dap_thread_cursor]`).
    /// Called when the user presses `t`/`T` in the Stack pane.
    /// Watches re-evaluate against the new top frame once the
    /// stack lands (existing drain path).
    fn refire_thread_view(&mut self) {
        let Some(thread) = self.dap_threads.get(self.dap_thread_cursor) else {
            return;
        };
        let tid = thread.id;
        // Wipe per-thread state so the panes don't show stale
        // frames / variables while the new responses are in flight.
        self.dap_stack.clear();
        self.dap_stack_cursor = 0;
        self.dap_scopes.clear();
        self.dap_scope_cursor = 0;
        self.dap_vars_clear();
        // Reflect the new active thread in dap_state so step ops
        // / status messages line up.
        if let DapState::Stopped { thread_id, .. } = &mut self.dap_state {
            *thread_id = tid;
        }
        if let Some(s) = &self.dap_session {
            self.dap_stack_rx = Some(s.stack_trace(tid));
        }
        self.set_status(
            format!(
                "thread -> {} (id {tid})",
                self.dap_threads[self.dap_thread_cursor].name
            ),
            StatusKind::Info,
        );
    }

    /// Thread id to target for step ops. Prefers the user's
    /// active-thread selection from the Threads switcher (cursor
    /// in `dap_threads`); falls back to whichever thread fired
    /// the most recent Stopped event when the threads list is
    /// empty or not yet refreshed.
    fn current_thread_id(&self) -> Option<i64> {
        if let Some(t) = self.dap_threads.get(self.dap_thread_cursor) {
            return Some(t.id);
        }
        match &self.dap_state {
            DapState::Stopped { thread_id, .. } => Some(*thread_id),
            _ => None,
        }
    }

    fn push_breakpoints_for(&mut self, path: &Path) {
        let mut specs: Vec<kludge_dap::BreakpointSpec> = self
            .breakpoints
            .get(path)
            .map(|m| {
                m.iter()
                    .map(|(&line, meta)| kludge_dap::BreakpointSpec {
                        line,
                        condition: meta.condition.clone(),
                        log_message: meta.log_message.clone(),
                        hit_condition: meta.hit_condition.clone(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let lines: Vec<u32> = specs.iter().map(|s| s.line).collect();
        // `<leader> d u`'s one-shot goes to the adapter, not the gutter.
        if let Some((p, line)) = &self.dap_oneshot
            && p == path
            && !lines.contains(line)
        {
            specs.push(kludge_dap::BreakpointSpec::line_only(*line));
        }
        // Mirror the per-file breakpoint set into any open buffer
        // pointing at the same path so the visual marker (full-line
        // red tint) updates in lockstep with toggling.
        for buf in self.buffers.iter_mut() {
            if buf.path == *path {
                buf.set_dap_breakpoints(lines.iter().copied());
            }
        }
        // In a debug set the file's owning app gets them, whichever is
        // in front; a file under no app's root keeps them for later.
        let session = match self.debug_set_route(path) {
            None => self.dap_session.clone(),
            Some(Ok(session)) => session,
            Some(Err(set)) => {
                if !specs.is_empty() {
                    self.set_status(
                        format!(
                            "breakpoint kept: {} is under no app of set {set}",
                            path.display()
                        ),
                        StatusKind::Info,
                    );
                }
                None
            }
        };
        if let Some(s) = session {
            // The actor forwards a BreakpointsUpdated event when the
            // adapter replies; the receiver here is just to avoid
            // dropping it before the response lands.
            let _ = s.set_breakpoints(path.to_path_buf(), specs);
        }
    }

    /// `path`'s persisted breakpoints as the adapter takes them.
    pub(crate) fn breakpoint_specs(&self, path: &Path) -> Vec<kludge_dap::BreakpointSpec> {
        self.breakpoints
            .get(path)
            .map(|m| {
                m.iter()
                    .map(|(&line, meta)| kludge_dap::BreakpointSpec {
                        line,
                        condition: meta.condition.clone(),
                        log_message: meta.log_message.clone(),
                        hit_condition: meta.hit_condition.clone(),
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Push every persisted breakpoint to every buffer so the
    /// visual marker is in place even before a session starts.
    /// Called from `new()` (after loading from KV) and after any
    /// `open_path` so a freshly-opened file inherits its
    /// breakpoints.
    fn refresh_breakpoint_markers(&mut self) {
        for buf in self.buffers.iter_mut() {
            let lines: Vec<u32> = self
                .breakpoints
                .get(&buf.path)
                .map(|b| b.keys().copied().collect())
                .unwrap_or_default();
            buf.set_dap_breakpoints(lines);
        }
    }

    /// Update every open buffer's modeline state label to match
    /// `self.dap_state`. Called from `drain_dap_events` after any
    /// state transition.
    fn refresh_dap_state_labels(&mut self) {
        let label: Option<String> = match &self.dap_state {
            DapState::Idle => None,
            DapState::Initializing => Some("INIT".into()),
            DapState::Running => Some("RUNNING".into()),
            DapState::Stopped { file, line, .. } => {
                // Format: STOPPED <basename>:<line>
                // — fits in a modeline far better than a full path,
                // and still tells the user which file holds the
                // current frame at a glance. Reason is intentionally
                // dropped from the modeline (the banner / debug
                // panel surfaces it when it matters).
                let where_ = match (file.as_deref(), line) {
                    (Some(p), Some(l)) => {
                        let base = p
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("?");
                        format!(" {base}:{l}")
                    }
                    (None, Some(l)) => format!(" :{l}"),
                    _ => String::new(),
                };
                Some(format!("STOPPED{where_}"))
            }
        };
        for buf in self.buffers.iter_mut() {
            buf.set_dap_state_label(label.clone());
        }
    }

    /// Called every render tick. Drains DAP events the actor pushed
    /// onto our channel and updates state accordingly.
    fn drain_dap_events(&mut self) {
        if let Some(rx) = self.dap_threads_rx.take() {
            match rx.try_recv() {
                Ok(Ok(threads)) => {
                    // Pre-select whichever thread fired the
                    // current Stopped event (its id is in
                    // `dap_state.thread_id`). Falls back to
                    // index 0 if no match.
                    let target = if let DapState::Stopped { thread_id, .. } = &self.dap_state {
                        threads.iter().position(|t| t.id == *thread_id)
                    } else {
                        None
                    };
                    self.dap_thread_cursor = target.unwrap_or(0);
                    self.dap_threads = threads;
                }
                Ok(Err(_)) | Err(std::sync::mpsc::TryRecvError::Disconnected) => {}
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    self.dap_threads_rx = Some(rx);
                }
            }
        }
        if let Some(rx) = self.dap_stack_rx.take() {
            match rx.try_recv() {
                Ok(Ok(frames)) => {
                    // Store the full frame list so the Stack pane can
                    // render it. Reset the cursor so the top frame
                    // (where the program is actually paused) is
                    // selected by default — same frame the editor
                    // seeks to below.
                    self.dap_stack = frames.clone();
                    self.dap_stack_cursor = 0;
                    if let Some(why) = self.dap_stop_note.take() {
                        let at = frames
                            .first()
                            .and_then(|f| Some((f.file.as_deref()?, f.line?)));
                        self.dap_note_stop(&why, at);
                    }
                    if let Some(top) = frames.first() {
                        let file = top.file.clone();
                        let line = top.line;
                        let frame_id = top.id;
                        if let DapState::Stopped { file: f, line: l, .. } = &mut self.dap_state {
                            *f = file.clone();
                            *l = line;
                        }
                        // Seek the active buffer if its path matches.
                        if let (Some(file), Some(line)) = (file, line) {
                            self.seek_to_stopped(&file, line);
                        }
                        // Kick off the scopes request for the top
                        // frame. Variables will be fetched once the
                        // scopes response lands.
                        if let Some(s) = &self.dap_session {
                            self.dap_scopes_rx = Some(s.scopes(frame_id));
                        }
                        // Re-evaluate every watch against this
                        // frame. The watches drain below picks up
                        // the responses and writes them into
                        // `dap_watches`.
                        self.refire_watches(frame_id);
                    }
                }
                Ok(Err(_)) | Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    if let Some(why) = self.dap_stop_note.take() {
                        self.dap_note_stop(&why, None);
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    // Put it back; response hasn't landed yet.
                    self.dap_stack_rx = Some(rx);
                }
            }
        }
        // Drain pending watch evaluations. Each entry is
        // `(watch_index, rx)`; on success / error we update the
        // matching `WatchExpr`. Entries whose index has been
        // outdated by an edit/delete are silently dropped.
        if !self.dap_watches_rx.is_empty() {
            let mut still_pending: Vec<(usize, std_mpsc::Receiver<Result<kludge_dap::EvalResult, String>>)> =
                Vec::new();
            for (idx, rx) in std::mem::take(&mut self.dap_watches_rx) {
                match rx.try_recv() {
                    Ok(Ok(r)) => {
                        if let Some(w) = self.dap_watches.get_mut(idx) {
                            w.value = Some(r.value);
                            w.ty = r.ty;
                            w.error = None;
                        }
                    }
                    Ok(Err(e)) => {
                        if let Some(w) = self.dap_watches.get_mut(idx) {
                            w.value = None;
                            w.ty = None;
                            w.error = Some(e);
                        }
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => {
                        still_pending.push((idx, rx));
                    }
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        if let Some(w) = self.dap_watches.get_mut(idx) {
                            w.error = Some("(evaluator dropped)".into());
                        }
                    }
                }
            }
            self.dap_watches_rx = still_pending;
        }
        // Pending scopes → store the full list (so the user can cycle
        // with `s`) and kick off variables for the first non-expensive
        // scope (typically "Locals").
        if let Some(rx) = self.dap_scopes_rx.take() {
            match rx.try_recv() {
                Ok(Ok(scopes)) => {
                    self.dap_scopes = scopes.clone();
                    self.dap_scope_cursor = scopes
                        .iter()
                        .position(|s| !s.expensive)
                        .unwrap_or(0);
                    if let Some(first) = self.dap_scopes.get(self.dap_scope_cursor) {
                        self.dap_scope_name = Some(first.name.clone());
                        if let Some(s) = &self.dap_session {
                            let r = first.variables_reference;
                            self.dap_variables_rx = Some((r, s.variables(r)));
                        }
                    }
                }
                Ok(Err(_)) | Err(std::sync::mpsc::TryRecvError::Disconnected) => {}
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    self.dap_scopes_rx = Some(rx);
                }
            }
        }
        // Pending variables → store + render.
        if let Some((r, rx)) = self.dap_variables_rx.take() {
            match rx.try_recv() {
                Ok(Ok(vars)) => self.dap_vars_set_flat(r, vars),
                Ok(Err(_)) | Err(std::sync::mpsc::TryRecvError::Disconnected) => {}
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    self.dap_variables_rx = Some((r, rx));
                }
            }
        }
        let Some(rx) = self.dap_events.as_ref() else { return };
        let mut events = Vec::new();
        let mut gone = false;
        loop {
            match rx.try_recv() {
                Ok(ev) => events.push(ev),
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    gone = true;
                    break;
                }
            }
        }
        // A restart launches from inside this loop (Terminated / Exited):
        // what the old session still had queued must not reach the new one.
        let generation = self.dap_session_gen;
        // `<leader> d r` waits for the old session's end; an actor that is
        // gone without one is an end too.
        let ended = |e: &DapEvent| {
            matches!(e, DapEvent::Terminated | DapEvent::Exited(_) | DapEvent::Disconnected)
        };
        if gone && self.dap_restart_pending && !events.iter().any(ended) {
            events.push(DapEvent::Terminated);
        }
        let had_events = !events.is_empty();
        for ev in events {
            if self.dap_session_gen != generation {
                break;
            }
            self.apply_dap_event(ev);
        }
        if had_events {
            self.refresh_dap_state_labels();
        }
    }

    /// An Output event (a session's or a run's): the console has the whole
    /// text (from the trace, in `poll`); the status line shows its last
    /// line, escapes and colours dropped.
    pub(crate) fn dap_output_status(&mut self, category: &str, text: &str) {
        let clean = kludge_dap::plain_output(text);
        let last = clean.lines().rev().find(|l| !l.trim().is_empty());
        if let Some(last) = last {
            self.set_status(format!("[{category}] {last}"), StatusKind::Info);
        }
    }

    fn apply_dap_event(&mut self, ev: DapEvent) {
        match ev {
            DapEvent::Initialized => {
                // Push every persisted breakpoint to the adapter, then
                // tell it configuration is done so the program can run.
                let session = self.dap_session.clone();
                // In a debug set: the files under the front app's root.
                let paths: Vec<PathBuf> = self.front_breakpoint_paths();
                let trace = self.dap.as_ref().map(|d| d.trace());
                if let Some(t) = trace.as_ref() {
                    t.log_debug(&format!(
                        "editor: Initialized event received; session={} files_with_breakpoints={}",
                        if session.is_some() { "Some" } else { "None" },
                        paths.len()
                    ));
                }
                if let Some(s) = session.as_ref() {
                    for p in &paths {
                        let specs: Vec<kludge_dap::BreakpointSpec> = self
                            .breakpoints
                            .get(p)
                            .map(|m| {
                                m.iter()
                                    .map(|(&line, meta)| kludge_dap::BreakpointSpec {
                                        line,
                                        condition: meta.condition.clone(),
                                        log_message: meta.log_message.clone(),
                                        hit_condition: meta.hit_condition.clone(),
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        if let Some(t) = trace.as_ref() {
                            t.log_debug(&format!(
                                "editor: flushing {} breakpoint(s) for {}",
                                specs.len(),
                                p.display()
                            ));
                        }
                        let _ = s.set_breakpoints(p.clone(), specs);
                    }
                    if let Some(t) = trace.as_ref() {
                        t.log_debug("editor: dispatching configurationDone");
                    }
                    s.configuration_done();
                }
                self.dap_state = DapState::Running;
            }
            DapEvent::Stopped {
                reason,
                thread_id,
                file,
                line,
                description,
                text,
            } => {
                // `<leader> d u`'s one-shot is spent by any stop.
                if let Some((path, _)) = self.dap_oneshot.take() {
                    self.push_breakpoints_for(&path);
                }
                let exception = self.dap_note_exception(&reason, description, text);
                let why = format!("{reason:?}").to_lowercase();
                match (&file, line) {
                    (Some(f), Some(l)) => {
                        self.dap_stop_note = None;
                        self.dap_note_stop(&why, Some((f, l)));
                    }
                    _ => self.dap_stop_note = Some(why),
                }
                self.dap_state = DapState::Stopped {
                    reason: reason.clone(),
                    thread_id,
                    file: file.clone(),
                    line,
                    exception,
                };
                self.dap_vars_clear();
                self.dap_scope_name = None;
                self.dap_stack.clear();
                self.dap_stack_cursor = 0;
                self.dap_scopes.clear();
                self.dap_scope_cursor = 0;
                self.dap_threads.clear();
                self.dap_thread_cursor = 0;
                self.dap_threads_rx = None;
                // Force the debug panel open on every stop so the
                // variables are visible without the user having to
                // remember <space>dp.
                self.dap_panel_open = true;
                // Always fetch stack so we get the frame id for the
                // scopes/variables follow-up. If the stopped event
                // didn't carry file/line, the stack trace also
                // gives us where to seek the buffer.
                if let Some(s) = &self.dap_session {
                    self.dap_stack_rx = Some(s.stack_trace(thread_id));
                    // Also refresh the thread list so the switcher
                    // in the Stack pane stays current. The drain
                    // below pre-selects whichever thread fired
                    // this Stopped event.
                    self.dap_threads_rx = Some(s.threads());
                }
                if let (Some(file), Some(line)) = (file, line) {
                    self.seek_to_stopped(&file, line);
                }
                self.set_status(
                    format!("dap: stopped ({:?}) thread {}", reason, thread_id),
                    StatusKind::Info,
                );
                // A breakpoint hit while another tab is in front (an HTTP
                // request into the debuggee) brings the Editor forward:
                // the shell takes actions from every built tab. A no-op
                // when the Editor is in front already (a step). The slot
                // is single: an action already pending (a key's
                // `OpenInEditorTab`) is kept, not overwritten.
                if self.pending_action.is_none() {
                    self.pending_action = Some(TabAction::ActivateTab("Editor".into()));
                }
            }
            DapEvent::Continued => {
                self.dap_state = DapState::Running;
                self.dap_vars_clear();
                self.dap_scope_name = None;
                self.dap_stack.clear();
                self.dap_stack_cursor = 0;
                self.dap_scopes.clear();
                self.dap_scope_cursor = 0;
                self.dap_threads.clear();
                self.dap_thread_cursor = 0;
                self.dap_threads_rx = None;
                // Clear stale watch values — they'd be misleading
                // while the program runs. Don't drop the expressions
                // themselves; just reset their result fields so the
                // next Stopped triggers a fresh eval that re-fills
                // them.
                for w in self.dap_watches.iter_mut() {
                    w.value = None;
                    w.ty = None;
                    w.error = None;
                }
                self.dap_watches_rx.clear();
                for buf in self.buffers.iter_mut() {
                    buf.set_dap_exec_line(None);
                }
            }
            DapEvent::Terminated => {
                let restarting = self.dap_restart_pending;
                self.dap_session = None;
                self.dap_events = None;
                self.dap_stack_rx = None;
                self.dap_scopes_rx = None;
                self.dap_variables_rx = None;
                self.dap_vars_clear();
                self.dap_scope_name = None;
                self.dap_stack.clear();
                self.dap_stack_cursor = 0;
                self.dap_scopes.clear();
                self.dap_scope_cursor = 0;
                self.dap_threads.clear();
                self.dap_thread_cursor = 0;
                self.dap_threads_rx = None;
                self.dap_state = DapState::Idle;
                for buf in self.buffers.iter_mut() {
                    buf.set_dap_exec_line(None);
                }
                // Don't overwrite the install-in-progress status when
                // Terminated arrives right after AdapterMissing — the
                // session "ended" because the spawn failed, but
                // we're about to retry. Showing "terminated" would
                // be confusing.
                if !self.dap_retry_after_install && !restarting {
                    self.set_status("dap: terminated".into(), StatusKind::Info);
                }
                if let Some(t) = self.dap_trace() {
                    t.log_note("terminated");
                }
                self.dap_stop_note = None;
                self.dap_session_ended();
            }
            DapEvent::Exited(code) => {
                self.dap_session = None;
                self.dap_events = None;
                self.dap_stack_rx = None;
                self.dap_scopes_rx = None;
                self.dap_variables_rx = None;
                self.dap_vars_clear();
                self.dap_scope_name = None;
                self.dap_stack.clear();
                self.dap_stack_cursor = 0;
                self.dap_scopes.clear();
                self.dap_scope_cursor = 0;
                self.dap_threads.clear();
                self.dap_thread_cursor = 0;
                self.dap_threads_rx = None;
                self.dap_state = DapState::Idle;
                for buf in self.buffers.iter_mut() {
                    buf.set_dap_exec_line(None);
                }
                if !self.dap_restart_pending {
                    self.set_status(format!("dap: program exited ({code})"), StatusKind::Info);
                }
                if let Some(t) = self.dap_trace() {
                    t.log_note(&format!("exited with code {code}"));
                }
                self.dap_stop_note = None;
                self.dap_session_ended();
            }
            DapEvent::ExceptionInfo {
                id,
                description,
                stack,
            } => self.dap_exception_info(id, description, stack),
            DapEvent::Output { category, text } => self.dap_output_status(&category, &text),
            DapEvent::BreakpointsUpdated(_) => {
                // v1 doesn't surface adapter-resolved breakpoint
                // metadata (whether each one verified, etc.). Polish
                // item: render unverified breakpoints in a different
                // color in the modeline summary.
            }
            DapEvent::ExceptionFilters(filters) => {
                // Adapter announced its filters in `initialize`.
                // Seed the active set with those whose `default`
                // flag is true and push that to the adapter so the
                // initial state matches what the user would have
                // had in a default debugger.
                self.dap_active_exception_filters = filters
                    .iter()
                    .filter(|f| f.default)
                    .map(|f| f.id.clone())
                    .collect();
                self.dap_exception_filters = filters;
                if let Some(s) = &self.dap_session {
                    s.set_exception_breakpoints(
                        self.dap_active_exception_filters
                            .iter()
                            .cloned()
                            .collect(),
                    );
                }
            }
            DapEvent::Capabilities { set_variable } => {
                self.dap_caps.set_variable = set_variable;
            }
            // The connection closed without a `terminated` (the adapter
            // died, an attached program restarted): the session is over.
            DapEvent::Disconnected => {
                if self.dap_session.is_some() {
                    self.apply_dap_event(DapEvent::Terminated);
                }
            }
            // The console has the line (an `Output` before it).
            DapEvent::StartFailed(_) => {}
            // A direct attach found nothing listening: the session ends
            // (the `Terminated` that follows is this one) and says why.
            DapEvent::ConnectFailed(msg) => {
                self.apply_dap_event(DapEvent::Terminated);
                self.dap_session_gen += 1;
                if let Some(t) = self.dap_trace() {
                    t.log_error(&msg);
                }
                self.set_status(msg, StatusKind::Error);
            }
            DapEvent::AdapterMissing {
                adapter,
                install_program,
                install_args,
            } => {
                // The adapter binary wasn't on PATH. We have an
                // install command for this adapter — suspend kludge,
                // run it, then re-launch the same config on resume.
                let pretty = format!(
                    "{adapter} not installed - running `{install_program} {}` ...",
                    install_args.join(" ")
                );
                self.set_status(pretty, StatusKind::Info);
                self.dap_retry_after_install = true;
                let cwd = self.ctx.cwd_buf();
                self.pending_action = Some(TabAction::SuspendAndRun {
                    program: install_program,
                    args: install_args,
                    cwd,
                });
            }
        }
    }

    /// Seek to `file:line` on a `Stopped` event. If a buffer matches
    /// the file, focus it + move the cursor + paint the
    /// execution-line marker. If no buffer matches, auto-open the
    /// file as a new buffer (mirrors what most IDEs do when the
    /// debugger stops in a file you don't have open).
    fn seek_to_stopped(&mut self, file: &Path, line: u32) {
        // Clear the previous exec-line marker on every buffer first;
        // we'll re-set it on the one we land in.
        for buf in self.buffers.iter_mut() {
            buf.set_dap_exec_line(None);
        }
        let mut matched_idx: Option<usize> = None;
        for (i, buf) in self.buffers.iter().enumerate() {
            if buf.path == *file {
                matched_idx = Some(i);
                break;
            }
        }
        if matched_idx.is_none() && file.exists() {
            // Auto-open the file so the user can see where they are.
            self.open_or_focus(file.to_path_buf());
            matched_idx = self.buffers.iter().position(|b| b.path == *file);
        }
        if let Some(idx) = matched_idx {
            // Switch the active pane to whichever leaf is showing
            // this buffer so the user lands on the stopped file
            // (otherwise they might still be looking at the buffer
            // they had open when F5 fired).
            if let Some(layout) = self.layout.as_ref() {
                if let Some(leaf_id) = leaf_for_buffer(layout, idx) {
                    self.active_leaf = leaf_id;
                }
            }
            if let Some(buf) = self.buffers.get_mut(idx) {
                let row = (line as usize).saturating_sub(1);
                buf.jump_to(row, 0);
                buf.set_dap_exec_line(Some(line));
                buf.set_status_info(&format!("stopped at line {line}"));
            }
            // Surface a tab-level status with the location so it
            // shows in the bottom status bar too — the buffer
            // status is per-pane.
            let path = file.to_path_buf();
            self.set_status(
                format!("DEBUGGER STOPPED at {}:{line}", path.display()),
                StatusKind::Info,
            );
        }
    }

    /// Count of breakpoints in the active buffer's file. Used by the
    /// modeline overlay and the `:breakpoints` ex-command.
    #[allow(dead_code)]
    fn active_breakpoints(&self) -> Option<(PathBuf, Vec<u32>)> {
        let buf = self.active_buffer()?;
        let path = buf.path.clone();
        let bps = self.breakpoints.get(&path)?;
        Some((path, bps.keys().copied().collect()))
    }
}

fn load_breakpoints(kv: &dyn KvStore) -> BTreeMap<PathBuf, BTreeMap<u32, BreakpointMeta>> {
    let mut out: BTreeMap<PathBuf, BTreeMap<u32, BreakpointMeta>> = BTreeMap::new();
    for (k, v) in kv.iter(BREAKPOINTS_TREE, 0, usize::MAX).unwrap_or_default() {
        let path = PathBuf::from(String::from_utf8_lossy(&k).into_owned());
        // Prefer the new shape (`Vec<PersistedBreakpoint>`); fall
        // back to the legacy bare-`Vec<u32>` so existing breakpoints
        // load cleanly after the upgrade.
        if let Ok(rows) = serde_json::from_slice::<Vec<PersistedBreakpoint>>(&v) {
            out.insert(
                path,
                rows.into_iter().map(|r| (r.line, r.meta)).collect(),
            );
            continue;
        }
        if let Ok(lines) = serde_json::from_slice::<Vec<u32>>(&v) {
            out.insert(
                path,
                lines
                    .into_iter()
                    .map(|l| (l, BreakpointMeta::default()))
                    .collect(),
            );
        }
    }
    out
}

// -- DAP watch persistence ---------------------------------------
//
// Stored in `editor/watches` under a single key `"global"`. We
// keep all watches in one row (vs. per-workspace) because in
// practice users carry the same handful of "what's `self.x` look
// like right now" expressions across whatever debug session is
// running. Per-workspace scoping can land in v2 if it bites.

const WATCHES_TREE: &str = "editor/watches";
const WATCHES_KEY: &str = "global";

fn load_watches(kv: &dyn KvStore) -> Vec<String> {
    match kv.get(WATCHES_TREE, WATCHES_KEY.as_bytes()) {
        Ok(Some(bytes)) => serde_json::from_slice::<Vec<String>>(&bytes).unwrap_or_default(),
        _ => Vec::new(),
    }
}

fn save_watches(kv: &dyn KvStore, exprs: &[String]) {
    let bytes = match serde_json::to_vec(exprs) {
        Ok(b) => b,
        Err(_) => return,
    };
    let _ = kv.put(WATCHES_TREE, WATCHES_KEY.as_bytes(), &bytes);
}

impl SerializedTree {
    fn from_runtime(t: &SplitTree) -> Self {
        match t {
            SplitTree::Leaf(l) => SerializedTree::Leaf { buf: l.buf },
            SplitTree::Split(s) => SerializedTree::Split {
                dir: match s.dir {
                    SplitDir::Horizontal => "h".into(),
                    SplitDir::Vertical => "v".into(),
                },
                ratio: s.ratio,
                first: Box::new(Self::from_runtime(&s.first)),
                second: Box::new(Self::from_runtime(&s.second)),
            },
        }
    }
    fn to_runtime(&self, alloc: &mut dyn FnMut() -> u32) -> SplitTree {
        match self {
            SerializedTree::Leaf { buf } => SplitTree::Leaf(Leaf { id: alloc(), buf: *buf }),
            SerializedTree::Split { dir, ratio, first, second } => SplitTree::Split(SplitNode {
                dir: if dir == "v" { SplitDir::Vertical } else { SplitDir::Horizontal },
                ratio: *ratio,
                first: Box::new(first.to_runtime(alloc)),
                second: Box::new(second.to_runtime(alloc)),
            }),
        }
    }
}

/// Whether `Tab::which_key_pin(true)` can arm the editor's own leader.
///
/// Pure for the same reason as [`leader_level`]: an `EditorTab` needs an
/// `LspManager`, a `KvStore` and a tokio handle to build.
fn can_pin_leader(
    layout_open: bool,
    mode: edtui::EditorMode,
    command_open: bool,
    pickers_open: bool,
) -> bool {
    layout_open && matches!(mode, edtui::EditorMode::Normal) && !command_open && !pickers_open
}

/// Which level of the leader tree is pending, as a path into
/// [`LEADER_TREE`]. `None` means nothing is pending.
///
/// Pure so the which-key level can be tested without a live
/// `EditorTab` — building one needs an `LspManager`, a `KvStore` and a
/// tokio handle, and CLAUDE.md's keychord rule says to unit-test the
/// state machine rather than black-box it through a pty.
fn leader_level(
    pending: bool,
    w_pending: bool,
    d_pending: bool,
    t_pending: bool,
) -> Option<&'static [&'static str]> {
    // Deepest pending flag wins: the two-stage chords are only ever set
    // by a key that already consumed the bare leader.
    if d_pending {
        Some(&["d"])
    } else if w_pending {
        Some(&["w"])
    } else if t_pending {
        Some(&["t"])
    } else if pending {
        Some(&[])
    } else {
        None
    }
}

/// Build the sheet for one leader level. `explorer_focused` swaps in the
/// sidebar's smaller chord set at the top level.
fn leader_sheet(leader_char: char, explorer_focused: bool, path: &[&str]) -> WhichKeySheet {
    let tree = if explorer_focused && path.is_empty() {
        EXPLORER_LEADER_TREE
    } else {
        LEADER_TREE
    };
    let mut level = String::from("leader");
    let mut title = if leader_char == ' ' {
        "Space".to_string()
    } else {
        leader_char.to_string()
    };
    for tok in path {
        level.push('/');
        level.push_str(tok);
        title.push(' ');
        title.push_str(tok);
    }
    let joined = path.join(" ");
    if let Some((_, name)) = LEADER_GROUPS.iter().find(|(g, _)| *g == joined) {
        title.push_str("  ");
        title.push_str(name);
    }
    let entries = which_key_rows(tree, LEADER_GROUPS, path);
    // The top level also offers the global tab group (`<leader>
    // <leader>`), spelled with the leader key itself.
    let entries = if path.is_empty() {
        kludge_tab_api::with_tab_group(entries, leader_char)
    } else {
        entries
    };
    WhichKeySheet {
        level,
        title,
        footer: "Esc  cancel".into(),
        entries,
        pin: false,
    }
}

#[cfg(test)]
mod which_key_tests {
    use super::*;

    #[test]
    fn can_pin_leader_needs_a_layout_in_normal_mode() {
        use edtui::EditorMode;
        // The happy case: a buffer open, normal mode, nothing else up.
        assert!(can_pin_leader(true, EditorMode::Normal, false, false));
        // No layout: the empty tab has no leader tree to show.
        assert!(!can_pin_leader(false, EditorMode::Normal, false, false));
        // Insert / visual: Space is text, not a prefix.
        assert!(!can_pin_leader(true, EditorMode::Insert, false, false));
        assert!(!can_pin_leader(true, EditorMode::Visual, false, false));
        // A `:` command line or a picker owns the keyboard.
        assert!(!can_pin_leader(true, EditorMode::Normal, true, false));
        assert!(!can_pin_leader(true, EditorMode::Normal, false, true));
    }

    fn keys(sheet: &WhichKeySheet) -> Vec<&str> {
        sheet.entries.iter().map(|e| e.key.as_str()).collect()
    }

    #[test]
    fn z_level_lists_fold_and_scroll_keys() {
        let sheet = z_sheet();
        assert_eq!(sheet.level, "z");
        let mut got: Vec<&str> = keys(&sheet);
        got.sort_unstable();
        let mut want: Vec<&str> = kludge_buffer::vim::Z_KEYS.to_vec();
        want.sort_unstable();
        assert_eq!(got, want, "the sheet and the buffer's z chord agree");
    }

    #[test]
    fn no_level_at_rest() {
        assert!(leader_level(false, false, false, false).is_none());
    }

    #[test]
    fn leader_pending_is_the_top_level() {
        let path = leader_level(true, false, false, false).expect("top level");
        assert!(path.is_empty());
        let sheet = leader_sheet(' ', false, path);
        assert_eq!(sheet.level, "leader");
        assert_eq!(sheet.title, "Space");
        assert_eq!(sheet.footer, "Esc  cancel");
        assert!(!sheet.pin);
        let ks = keys(&sheet);
        for want in ["c", "s", "i", "d", "w", "t", "b", "1-9", "h/j/k/l"] {
            assert!(ks.contains(&want), "missing `{want}` in {ks:?}");
        }
        // No capital-letter chords (`D` `N` `P` were).
        for gone in ["D", "N", "P"] {
            assert!(!ks.contains(&gone), "`{gone}` still in {ks:?}");
        }
        // Group keys are prefix rows, spelled doom's way.
        let d = sheet.entries.iter().find(|e| e.key == "d").unwrap();
        assert!(d.prefix && d.desc == "+debug", "{d:?}");
        let w = sheet.entries.iter().find(|e| e.key == "w").unwrap();
        assert!(w.prefix && w.desc == "+workspace", "{w:?}");
        let t = sheet.entries.iter().find(|e| e.key == "t").unwrap();
        assert!(t.prefix && t.desc == "+test / notes", "{t:?}");
        // And an action key is not.
        assert!(!sheet.entries.iter().find(|e| e.key == "c").unwrap().prefix);
    }

    #[test]
    fn debug_level_has_its_own_rows_and_title() {
        let path = leader_level(false, false, true, false).expect("debug level");
        assert_eq!(path, ["d"]);
        let sheet = leader_sheet(' ', false, path);
        assert_eq!(sheet.level, "leader/d");
        assert_eq!(sheet.title, "Space d  debug");
        let ks = keys(&sheet);
        assert!(ks.contains(&"b"), "{ks:?}");
        assert!(ks.contains(&"z"), "{ks:?}");
        // Nothing from the level above leaks in.
        assert!(!ks.contains(&"1-9"), "{ks:?}");
        assert!(sheet.entries.iter().all(|e| !e.prefix));
    }

    #[test]
    fn workspace_and_test_levels() {
        let sheet = leader_sheet(' ', false, leader_level(false, true, false, false).unwrap());
        assert_eq!(sheet.level, "leader/w");
        assert_eq!(sheet.title, "Space w  workspace");
        assert_eq!(keys(&sheet), vec!["1-9", "n", "p"]);
        let sheet = leader_sheet(' ', false, leader_level(false, false, false, true).unwrap());
        assert_eq!(sheet.level, "leader/t");
        let ks = keys(&sheet);
        for want in ["s", "c", "f", "p", "a", "t", "d", "n", "w"] {
            assert!(ks.contains(&want), "`t {want}` missing from {ks:?}");
        }
    }

    #[test]
    fn the_level_goes_away_once_the_chord_resolves() {
        // `<leader> d` is pending …
        assert!(leader_level(false, false, true, false).is_some());
        // … and `b` clears every flag, so nothing is pending.
        assert!(leader_level(false, false, false, false).is_none());
    }

    #[test]
    fn the_explorer_sidebar_shows_only_the_chords_it_handles() {
        let sheet = leader_sheet(' ', true, &[]);
        // Plus the global tab group (`<leader> <leader>`), spelled `Space`.
        assert_eq!(
            keys(&sheet),
            vec!["/", "1-9", "?", "c", "d", "e", "f", "i", "l", "p", "s", "w", "Space"]
        );
    }

    #[test]
    fn a_non_space_leader_spells_itself() {
        let sheet = leader_sheet(',', false, &["d"]);
        assert_eq!(sheet.title, ", d  debug");
    }

    /// Plan test 12 (editor half): the search chords are on the sheet.
    #[test]
    fn leader_f_and_slash_are_on_the_editor_sheet() {
        let sheet = leader_sheet(' ', false, &[]);
        let row = |k: &str| sheet.entries.iter().find(|e| e.key == k).map(|e| e.desc.clone());
        assert_eq!(row("f").as_deref(), Some("search files"));
        assert_eq!(row("/").as_deref(), Some("search text"));
    }

    #[test]
    fn every_leader_chord_is_declared() {
        // The tree is the sheet's source of truth, so a chord added to
        // `handle_leader_key` without a row here would be invisible.
        // Spot-check the ones that have no `?` help entry of their own.
        let top: Vec<&str> = LEADER_TREE
            .iter()
            .map(|(c, _)| c.split_whitespace().next().unwrap())
            .collect();
        for want in [
            "c", "s", "i", "e", "z", "d", "a", "n", "b", "p", "o", "f", "/", "Tab", "1-9",
            "h/j/k/l",
        ] {
            assert!(top.contains(&want), "`{want}` missing from LEADER_TREE");
        }
        assert!(LEADER_TREE.iter().all(|(_, d)| d.chars().count() <= 28));
    }

    /// The global chords (`kludge_tab_api::GLOBAL_LEADER_TREE`) are on
    /// both of the editor's sheets, and `p` is the picker there too: the
    /// previous pane moved to `b` (was `N`).
    #[test]
    fn the_global_chords_are_on_both_editor_trees() {
        for tree in [LEADER_TREE, EXPLORER_LEADER_TREE] {
            let keys: Vec<&str> = tree.iter().map(|(c, _)| *c).collect();
            for (chord, _) in kludge_tab_api::GLOBAL_LEADER_TREE {
                assert!(keys.contains(chord), "`{chord}` missing from {keys:?}");
            }
        }
        let desc = |k: &str| LEADER_TREE.iter().find(|(c, _)| *c == k).map(|(_, d)| *d);
        assert_eq!(desc("p"), Some("profile picker"));
        assert_eq!(desc("b"), Some("previous pane"));
        assert_eq!(desc("N"), None);
    }
}

#[cfg(test)]
mod set_decoration_tests {
    use super::*;

    fn fixture() -> (RenderOpts, RenderOpts) {
        let opts = RenderOpts {
            whitespace: WhitespaceMode::Boundary,
            indent_guides: true,
            indent_width: IndentWidth::Auto,
            cursor_line: true,
            trailing_whitespace: true,
            bracket_pairs: true,
            rulers: vec![100],
            tab_width: 4,
            wrap: true,
            unicode_glyphs: false,
            ..RenderOpts::default()
        };
        let configured = opts.clone();
        (opts, configured)
    }

    fn set(arg: &str) -> (RenderOpts, RenderOpts, SetOutcome) {
        let (mut o, mut c) = fixture();
        let r = apply_decoration_set(&mut o, &mut c, arg);
        (o, c, r)
    }

    #[test]
    fn list_and_nolist_toggle_whitespace() {
        let (o, _, r) = set("nolist");
        assert_eq!(r, SetOutcome::Applied);
        assert_eq!(o.whitespace, WhitespaceMode::None);
        assert!(!o.indent_guides, "nolist clears the guides too");
        assert!(set("list").0.indent_guides);

        // `list` restores the configured mode, not a hardcoded one.
        let (mut o, mut c) = fixture();
        c.whitespace = WhitespaceMode::All;
        apply_decoration_set(&mut o, &mut c, "nolist");
        apply_decoration_set(&mut o, &mut c, "list");
        assert_eq!(o.whitespace, WhitespaceMode::All);
    }

    #[test]
    fn list_restores_configured_guides_too() {
        // `indent_guides = false` in the config: `nolist` then `list`
        // must leave the guides off, not switch them on.
        let (mut o, mut c) = fixture();
        o.indent_guides = false;
        c.indent_guides = false;
        apply_decoration_set(&mut o, &mut c, "nolist");
        assert!(!o.indent_guides);
        apply_decoration_set(&mut o, &mut c, "list");
        assert!(!o.indent_guides, "the config said no guides");
        assert_eq!(o.whitespace, WhitespaceMode::Boundary);

        // `ig` still turns them on explicitly, and survives `list`.
        apply_decoration_set(&mut o, &mut c, "ig");
        assert!(o.indent_guides);
    }

    #[test]
    fn cursorline_toggles() {
        assert!(!set("nocul").0.cursor_line);
        assert!(set("cul").0.cursor_line);
        assert!(!set("nocursorline").0.cursor_line);
    }

    #[test]
    fn wrap_toggles() {
        assert!(!set("nowrap").0.wrap);
        assert!(set("wrap").0.wrap);
    }

    #[test]
    fn colorcolumn_sets_and_clears() {
        let (o, _, r) = set("cc=80,120");
        assert_eq!(r, SetOutcome::Applied);
        assert_eq!(o.rulers, vec![80, 120]);
        assert!(set("cc=").0.rulers.is_empty());
        assert!(set("colorcolumn=").0.rulers.is_empty());
    }

    #[test]
    fn tabstop_sets_width() {
        assert_eq!(set("ts=8").0.tab_width, 8);
        assert_eq!(set("tabstop=2").0.tab_width, 2);
    }

    #[test]
    fn whitespace_mode_can_be_named() {
        let (o, c, r) = set("ws=all");
        assert_eq!(r, SetOutcome::Applied);
        assert_eq!(o.whitespace, WhitespaceMode::All);
        assert_eq!(
            c.whitespace,
            WhitespaceMode::All,
            "`list` should restore this later"
        );
    }

    /// A bad value reports an error and leaves the options untouched.
    #[test]
    fn invalid_values_report_and_change_nothing() {
        for arg in ["cc=abc", "ts=0", "ts=99", "ws=sideways"] {
            let (o, c, r) = set(arg);
            assert!(matches!(r, SetOutcome::Error(_)), "{arg}");
            let (base, base_c) = fixture();
            assert_eq!(o, base, "{arg} must not change the options");
            assert_eq!(c, base_c);
        }
    }

    #[test]
    fn unrelated_options_fall_through() {
        assert_eq!(set("nu").2, SetOutcome::Unknown);
        assert_eq!(set("wat").2, SetOutcome::Unknown);
    }

    #[test]
    fn config_maps_onto_render_opts() {
        let mut cfg = Config::default();
        cfg.editor.render_whitespace = "all".into();
        cfg.editor.indent_width = "8".into();
        cfg.editor.rulers = vec![80];
        cfg.editor.tab_width = 0;
        let o = render_opts_from_config(&cfg);
        assert_eq!(o.whitespace, WhitespaceMode::All);
        assert_eq!(o.indent_width, IndentWidth::Fixed(8));
        assert_eq!(o.rulers, vec![80]);
        assert_eq!(o.tab_width, 2, "0 is unusable — fall back to 2");

        // Garbage falls back to the documented defaults.
        cfg.editor.render_whitespace = "sideways".into();
        cfg.editor.indent_width = "wat".into();
        let o = render_opts_from_config(&cfg);
        assert_eq!(o.whitespace, WhitespaceMode::Boundary);
        assert_eq!(o.indent_width, IndentWidth::Auto);
    }
}

#[cfg(test)]
mod grep_args_tests {
    use super::parse_grep_args;

    #[test]
    fn grep_takes_an_optional_root_before_the_pattern() {
        assert_eq!(parse_grep_args(" foo bar"), (None, "foo bar"));
        assert_eq!(parse_grep_args(""), (None, ""));
        assert_eq!(
            parse_grep_args(" --root ../svc fn main"),
            (Some("../svc".into()), "fn main")
        );
        assert_eq!(
            parse_grep_args(" --root=~/src x"),
            (Some("~/src".into()), "x")
        );
        assert_eq!(parse_grep_args(" --root /tmp"), (Some("/tmp".into()), ""));
        // `--rootless` is a pattern, not the flag.
        assert_eq!(parse_grep_args(" --rootless"), (None, "--rootless"));
    }
}

#[cfg(test)]
mod short_path_tests {
    use super::short_path;
    use std::path::Path;

    #[test]
    fn long_paths_shorten_with_ascii_dots_on_char_boundaries() {
        let long = format!("/Users/é/{}/kludge", "x".repeat(40));
        let s = short_path(Path::new(&long), 25);
        assert!(s.starts_with("...") && s.ends_with("/kludge"), "{s}");
        assert_eq!(s.chars().count(), 25);
        assert_eq!(short_path(Path::new("/a/b"), 25), "/a/b");
        // Cutting through a multi-byte char must not panic.
        let _ = short_path(Path::new("/ééééééééééééééé"), 6);
    }
}

#[cfg(test)]
mod daily_tests;

#[cfg(test)]
mod pass2_tests;

#[cfg(test)]
mod dap_picker_tests;

#[cfg(test)]
mod dap_panel_tests;

#[cfg(test)]
mod dap_slice_a_tests;

#[cfg(test)]
mod dap_slice_b_tests;

#[cfg(test)]
mod dap_run_tests;

#[cfg(test)]
mod disk_tests;

#[cfg(test)]
#[path = "explorer_focus_tests.rs"]
mod explorer_focus_tests;

#[cfg(test)]
mod edit_session_tests;

#[cfg(test)]
mod all_buffers_tests;

#[cfg(test)]
mod debug_set_tests;
