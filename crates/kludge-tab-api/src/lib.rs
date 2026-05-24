//! The contract between the kludge app shell and every tab crate.
//!
//! Workspace members under `crates/kludge-tab-*` implement [`Tab`].
//! The shell (in `kludge-core`) holds them as `Vec<Box<dyn Tab>>`,
//! pumps events into them, and routes [`TabAction`] requests they
//! send back. [`ChatContext`] + [`Attachment`] flow from a focused
//! tab into the chat agent layer so prompts can reference what the
//! user is currently looking at.
//!
//! Phase 1.3 of the revamp moved these types here from the old
//! `kludge-core/src/tabs/mod.rs` so each tab crate can depend on a
//! tiny stable surface instead of pulling in the whole app.

use std::path::{Path, PathBuf};

use crossterm::event::Event;
use ratatui::{Frame, layout::Rect};

/// Snapshot of "what's the user looking at right now" used by the chat
/// agent layer. Tabs implement [`Tab::chat_context`] and return one of
/// these cheaply (no I/O during the call).
#[derive(Clone)]
pub struct ChatContext {
    pub kind: &'static str,
    pub summary: String,
    pub attachments: Vec<Attachment>,
}

/// One piece of context attached to a chat turn — either a file (whole or
/// a range), some literal text, or structured JSON.
#[derive(Clone)]
pub enum Attachment {
    File {
        path: PathBuf,
        range: Option<(usize, usize)>,
    },
    Text {
        label: String,
        body: String,
    },
    Json {
        label: String,
        value: serde_json::Value,
    },
}

/// One section of the `?` help overlay — a heading plus a flat list of
/// (key, description) entries.
pub struct HelpSection {
    pub title: &'static str,
    pub bindings: Vec<(&'static str, &'static str)>,
}

/// Action a tab can request the app shell to perform between events.
pub enum TabAction {
    /// Tear down the TUI, run a child process synchronously, then restore it.
    SuspendAndRun {
        program: String,
        args: Vec<String>,
        cwd: PathBuf,
    },
    /// Tear down the TUI, run `producer | fzf <fzf_args>` with stdin/stdout
    /// piped between them and stderr/tty inherited, capture fzf's stdout,
    /// restore the TUI, and hand the selection back via `fzf_selected`.
    FzfSelect {
        producer: Vec<String>,
        fzf_args: Vec<String>,
        cwd: PathBuf,
    },
    /// Switch focus to whichever tab claims [`TabRole::Editor`] and open
    /// `path` there as a fresh buffer. The originating tab keeps its own
    /// state. Routed by the shell via `roles[&TabRole::Editor]`, no
    /// hardcoded index.
    OpenInEditorTab(PathBuf),
    /// Pop up the global `?` help overlay. Used by ex commands like
    /// `:help` from inside a tab that captures input.
    OpenHelp,
    /// Switch to top-level kludge tab `idx` (zero-based, clamped). Used
    /// by tabs that capture input so the user can still jump out without
    /// losing per-tab state.
    SwitchTab(usize),
    /// Cycle by `delta` top-level kludge tabs (wrapping). `+1` =
    /// next tab, `-1` = previous. Used by `:tabn` / `:tabp` from
    /// inside the editor.
    CycleTab(i32),
    /// Focus the chat input. Lets input-capturing tabs (editor with
    /// buffers open, modal popups) hand off to chat without having
    /// to switch tabs first. Bound to `<leader> i` in the editor;
    /// users can also map it via `~/.kludge/keymaps.toml`.
    FocusChat,
    /// Kick off background indexing of `root` (the canonical project
    /// directory). Emitted by tabs that detect a new
    /// "we just entered a project" event — e.g. the editor on first
    /// file-open within a new VCS root. The app shell routes it to
    /// chat, which spawns the index build on the runtime, surfaces
    /// progress as system entries, and dedupes per session.
    IndexProject(PathBuf),
    /// Submit a chat command as if the user typed `!<cmd>` into the
    /// chat input. The string is a bare command name + args (no
    /// leading `!`; the shell strips one defensively). Routes
    /// straight into `Chat::run_command_external`. Used by the
    /// editor's `<leader> t s` chord (Phase 1 emits `agent …`;
    /// Phase 2 swaps to `ship <path>`).
    RunChatCommand(String),
}

/// Stable identity for "role" tabs the app shell needs to find by name
/// rather than by index. Today there's exactly one route (Editor — for
/// `TabAction::OpenInEditorTab` and future debugger keybindings); the
/// enum is open-ended so Phase 4 can add a debugger panel and future
/// tabs can register themselves without app-shell edits.
///
/// Tabs that don't fill a role return [`TabRole::Other`] (the default).
/// The shell builds a `HashMap<TabRole, usize>` once at registration so
/// lookups are O(1) at action-dispatch time. Roles not claimed by any
/// loaded tab simply don't appear in the map — handlers short-circuit
/// cleanly when an addon is disabled.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TabRole {
    Editor,
    Explorer,
    Git,
    Other,
}

pub trait Tab {
    fn name(&self) -> &str;
    fn render(&mut self, frame: &mut Frame, area: Rect);
    fn handle_event(&mut self, event: &Event);

    /// The app shell uses this to route role-based actions (e.g.
    /// `TabAction::OpenInEditorTab`). Default is [`TabRole::Other`];
    /// the editor / explorer / git tabs override.
    fn role(&self) -> TabRole {
        TabRole::Other
    }

    /// When true, the app shell skips its own global shortcuts (Tab cycle,
    /// `q` to quit, `i` to focus chat, `1`..`9` to jump tabs) and forwards
    /// every key to the tab. Used while a modal editor or similar focused
    /// UI is active inside the tab.
    fn captures_input(&self) -> bool {
        false
    }

    /// Polled by the app shell after each event. If `Some`, the shell
    /// performs the action and may invoke `after_resume` afterwards.
    fn take_pending_action(&mut self) -> Option<TabAction> {
        None
    }

    /// Called by the app shell once a `SuspendAndRun` action returns.
    /// `success` is `true` iff the child process exited with status 0.
    /// Tabs that chain follow-up work on success (e.g. the editor's
    /// "install missing DAP adapter, then retry the launch" flow)
    /// should branch on this — blindly retrying when the install
    /// failed would just spin in a loop.
    fn after_resume(&mut self, _success: bool) {}

    /// Called by the app shell after an `FzfSelect` action with the user's
    /// selection (or `None` if they cancelled with Esc / no match).
    fn fzf_selected(&mut self, _selection: Option<String>) {}

    /// Open `path` as the tab's primary content. Called by the app shell in
    /// response to `TabAction::OpenInEditorTab` — only the Editor tab has a
    /// non-trivial impl. Default is a no-op so other tabs ignore it.
    fn open_path(&mut self, _path: &Path) {}

    /// Short context hints rendered in the persistent hint bar at the bottom
    /// of the tab body. Order matters — most useful first. Keep it tight.
    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        Vec::new()
    }

    /// Full keybind reference shown in the `?` help overlay.
    fn help_sections(&self) -> Vec<HelpSection> {
        Vec::new()
    }

    /// Snapshot of state the chat agent should know about when answering
    /// the user. Returned by-value cheaply; do no I/O here.
    fn chat_context(&self) -> Option<ChatContext> {
        None
    }

    /// Optional downcast hook for the app shell. Tabs that need to
    /// be reached by concrete type (e.g. session restore wanting to
    /// call a method only `EditorTab` exposes) implement this as
    /// `Some(self)`; everyone else gets the default `None`. Keeps
    /// the trait additive without forcing every tab crate to learn
    /// `std::any`.
    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        None
    }
}
