use std::path::PathBuf;

use std::path::Path;

use crossterm::event::Event;
use ratatui::{Frame, layout::Rect};

pub mod db;
pub mod editor;
pub mod files;
pub mod git;
pub mod http;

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
    /// Switch focus to the Editor tab and open `path` there as a fresh
    /// buffer. The originating tab keeps its own state.
    OpenInEditorTab(PathBuf),
    /// Pop up the global `?` help overlay. Used by ex commands like
    /// `:help` from inside a tab that captures input.
    OpenHelp,
    /// Switch to top-level kludge tab `idx` (zero-based, clamped). Used
    /// by tabs that capture input so the user can still jump out without
    /// losing per-tab state.
    SwitchTab(usize),
}

pub trait Tab {
    fn name(&self) -> &str;
    fn render(&mut self, frame: &mut Frame, area: Rect);
    fn handle_event(&mut self, event: &Event);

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
    fn after_resume(&mut self) {}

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
}
