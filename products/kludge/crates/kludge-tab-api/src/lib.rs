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
use std::sync::{Arc, OnceLock, RwLock};

use crossterm::event::Event;
use ratatui::{Frame, layout::Rect};

/// `notes/code_links` (owned by kludge-kg since 5.2; the same paths).
pub use kludge_kg::code_links;
pub mod cursor;
pub mod form;
pub mod leader;
pub mod overlay;
pub mod paste;
pub mod profile_grid;
pub mod qos;
pub mod valkey;
pub mod whichkey;
pub use cursor::{
    cursor_mark, place_cursor, place_cursor_at_col, place_cursor_at_mark, spans_width,
    without_cursor,
};
pub use form::{FieldKind, Form, FormOutcome};
/// The one-line hint fitter every klugutils product shares (`one_line`:
/// never wider than the width, never a cut entry, pages `... n/m`, the
/// tail always at the end).
pub use klug_help::{Hint, HintLine};
pub use leader::{
    GLOBAL_LEADER_TREE, GlobalChord, Leader, LeaderOutcome, TAB_GROUP_EXTRA, TAB_LEADER_TREE,
    leader_label, tab_for_arg, tab_group_entry, tab_sheet, with_tab_group,
};
pub use paste::{paste_line, paste_text};
pub use profile_grid::{Clip, GridOutcome, GridView, ProfileGrid};
pub use valkey::{MockValkeyReader, ValkeyReader};
pub use whichkey::{
    BACK_KEY, PAGE_NEXT, PAGE_PREV, SheetLine, WhichKeyEntry, WhichKeySheet, WkOp,
    check_sheet_line, help_tail, sheet_line, sheet_pages, sort_key, table_line, which_key_rows,
    wk_transition,
};

/// Per-session working context — the directory and shell a session was
/// launched from.
///
/// `std::env::current_dir()` and `$SHELL` are *process*-global. That's
/// fine for the single-process build, but under the daemon one server
/// serves many clients, each launched from a different terminal in a
/// different directory, so the process values are meaningless there.
/// Everything that used to reach for the process cwd takes a
/// `SessionCtx` instead; standalone mode seeds one from the process
/// environment via [`SessionCtx::from_process_env`], which is why this
/// change is behaviour-preserving today.
///
/// Cheap to clone — the payload sits behind an `Arc`. The launch
/// directory and shell are fixed at attach time. Tabs that navigate (the
/// explorer's `cwd`, the editor's project root) keep their own mutable
/// state and only use this as the seed.
///
/// The one mutable part is [`SessionCtx::child_env`]: the active
/// profile's `env` vars, which the shell replaces on
/// `TabAction::SetProfile` (and when the store changes under it). Every
/// clone of one session's ctx sees the new value, and no other
/// session's ctx does.
#[derive(Clone, Debug)]
pub struct SessionCtx(Arc<SessionCtxInner>);

#[derive(Debug)]
struct SessionCtxInner {
    cwd: PathBuf,
    shell: String,
    child_env: RwLock<Vec<(String, String)>>,
    /// Under the profile's part, for keys it doesn't set (tests: a
    /// sandboxed `PATH`, [`SessionCtx::with_base_env`]).
    base_env: Vec<(String, String)>,
    /// The server's id for this session, once the server set it (none in
    /// standalone mode and most tests).
    session_id: OnceLock<u32>,
}

/// Apply `env` to a command about to spawn: each `(key, value)` overrides
/// the inherited environment, and an empty value unsets `key`.
pub fn apply_env(cmd: &mut std::process::Command, env: &[(String, String)]) {
    for (k, v) in env {
        if v.is_empty() {
            cmd.env_remove(k);
        } else {
            cmd.env(k, v);
        }
    }
}

impl SessionCtx {
    /// A session launched from `cwd` with login shell `shell`.
    pub fn new(cwd: PathBuf, shell: String) -> Self {
        Self::with_base_env(cwd, shell, Vec::new())
    }

    /// A session whose children always get `base` under the profile's
    /// part (a key the profile sets wins). Tests: kludge-core's App
    /// fixture gives every session a sandboxed `PATH`, so no key a test
    /// presses can start a real program (`open`, an editor, a shell).
    #[doc(hidden)]
    pub fn with_base_env(cwd: PathBuf, shell: String, base: Vec<(String, String)>) -> Self {
        Self(Arc::new(SessionCtxInner {
            cwd,
            shell,
            child_env: RwLock::new(Vec::new()),
            base_env: base,
            session_id: OnceLock::new(),
        }))
    }

    /// Record the server's id for this session (`kludge --list`'s). Set
    /// once, by the server before the session's `App` is built; a second
    /// call is ignored.
    pub fn set_session_id(&self, id: u32) {
        let _ = self.0.session_id.set(id);
    }

    /// The server's id for this session, when it runs under one.
    pub fn session_id(&self) -> Option<u32> {
        self.0.session_id.get().copied()
    }

    /// The environment this session's children get on top of the
    /// server's: the active profile's `env` part, in order. An empty
    /// value means "unset". LSP servers don't get it (one per root,
    /// shared by every session).
    pub fn child_env(&self) -> Vec<(String, String)> {
        let profile = self.profile_env();
        if self.0.base_env.is_empty() {
            return profile;
        }
        let mut env: Vec<(String, String)> = self
            .0
            .base_env
            .iter()
            .filter(|(k, _)| !profile.iter().any(|(p, _)| p == k))
            .cloned()
            .collect();
        env.extend(profile);
        env
    }

    /// The profile's part of [`SessionCtx::child_env`] alone: what
    /// [`SessionCtx::set_child_env`] last set.
    pub fn profile_env(&self) -> Vec<(String, String)> {
        self.0
            .child_env
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Replace [`SessionCtx::child_env`] (the shell, on a profile switch
    /// or a store change).
    pub fn set_child_env(&self, env: Vec<(String, String)>) {
        *self.0.child_env.write().unwrap_or_else(|e| e.into_inner()) = env;
    }

    /// [`apply_env`] with this session's [`SessionCtx::child_env`]. Use it
    /// at every spawn a session makes (a `tokio::process::Command` via
    /// `as_std_mut()`).
    pub fn apply_child_env(&self, cmd: &mut std::process::Command) {
        apply_env(cmd, &self.child_env());
    }

    /// Seed from this process's environment. Used by standalone mode
    /// and by tests; the daemon builds sessions from the values the
    /// client reports at attach instead.
    pub fn from_process_env() -> Self {
        Self::new(
            std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
            std::env::var("SHELL").unwrap_or_else(|_| "sh".into()),
        )
    }

    /// The directory this session was launched from.
    pub fn cwd(&self) -> &Path {
        &self.0.cwd
    }

    /// Owned clone of [`SessionCtx::cwd`], for the many call sites that
    /// need a `PathBuf` to hand to a command builder.
    pub fn cwd_buf(&self) -> PathBuf {
        self.0.cwd.clone()
    }

    /// The session's login shell, for `!` suspend and the inline pty.
    pub fn shell(&self) -> &str {
        &self.0.shell
    }
}

impl Default for SessionCtx {
    fn default() -> Self {
        Self::from_process_env()
    }
}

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

/// One key of a pane's "Here" table: `(key, short action, full
/// description)`. The short form is [`Tab::hint_row`]'s, the full one
/// [`Tab::help_here`]'s; a tab keeps one table per state and derives both
/// with [`here_hints`] / [`here_section`], so they can't drift apart.
pub type HereKey = (&'static str, &'static str, &'static str);

/// The `(key, short action)` pairs of `rows`, for [`Tab::hint_row`].
pub fn here_hints(rows: &[HereKey]) -> Vec<(&'static str, &'static str)> {
    rows.iter().map(|(k, a, _)| (*k, *a)).collect()
}

/// The "Here" help section of `rows` (full descriptions), titled `title`
/// (`"Here: status pane"`), for [`Tab::help_here`].
pub fn here_section(title: &'static str, rows: &[HereKey]) -> HelpSection {
    HelpSection {
        title,
        bindings: rows.iter().map(|(k, _, d)| (*k, *d)).collect(),
    }
}

/// One pane's or state's keys: the single source a tab's help is derived
/// from - the `?` modal's Here section while that state is focused, a
/// section of the tab's reference (the modal's categories, the chat's key
/// reference, `docs/guides/keys.md`) and, for the first table, the
/// "most used" category. See [`Tab::help_tables`].
pub struct HelpTable {
    /// The section title in the reference: `Files - browse`.
    pub title: &'static str,
    /// The Here title while this state is focused: `Here: browse`.
    pub here: &'static str,
    /// The keys, most useful first.
    pub keys: &'static [HereKey],
}

impl HelpTable {
    /// The reference section: [`HelpTable::title`], full descriptions.
    pub fn section(&self) -> HelpSection {
        here_section(self.title, self.keys)
    }

    /// The Here section: [`HelpTable::here`], full descriptions.
    pub fn here_section(&self) -> HelpSection {
        here_section(self.here, self.keys)
    }

    /// The `(key, short action)` pairs.
    pub fn hints(&self) -> Vec<(&'static str, &'static str)> {
        here_hints(self.keys)
    }
}

/// How many keys of the first [`HelpTable`] the `?` modal's "most used"
/// category shows (the default [`Tab::hints`]).
pub const MOST_USED: usize = 16;

/// The reference sections of `tables`, in order (the default
/// [`Tab::help_sections`]).
pub fn table_sections(tables: &[&HelpTable]) -> Vec<HelpSection> {
    tables.iter().map(|t| t.section()).collect()
}

/// Which backend the workspace search modal opens in. `Tab` / `S-Tab`
/// inside the modal cycle through them in declaration order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SearchMode {
    /// Fuzzy path match over the workspace's (gitignore-aware) file list.
    Files,
    /// Grep: `rg` when on `$PATH`, the in-process walker otherwise.
    Text,
    /// Plain nearest neighbours: the query's vector against every
    /// indexed chunk (every root) and every note, merged by similarity.
    Vector,
    /// The code graph's neighbourhood of the query (decision notes,
    /// definitions, hubs, chunks), packed to a token budget - what the
    /// chat's RAG would send.
    Rag,
    /// A one-shot RAG answer with numbered, cited sources.
    Ask,
}

/// One file of a project replace: the 0-based rows whose matches change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplaceFile {
    pub path: PathBuf,
    pub rows: Vec<usize>,
}

/// A project-wide replace from the search modal's Text mode: every match
/// of `pattern` (a regex, or a literal when `literal`) on the chosen rows
/// becomes `replacement` (regex-crate syntax: `$1`, `${name}`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplaceSpec {
    pub pattern: String,
    pub literal: bool,
    pub replacement: String,
    pub files: Vec<ReplaceFile>,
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
    /// Cycle the chat pane: collapsed → normal → maximized.
    /// Bound to `<leader> c` globally; the shell handles the chord
    /// itself for tabs that don't capture input, and input-capturing
    /// tabs (the editor with buffers open) post this instead.
    CycleChat,
    /// Show the inline terminal and give it the keys (`Esc` hides it).
    /// Bound to `<leader> s`. Same routing as [`TabAction::CycleChat`].
    CycleTerminal,
    /// Focus the chat input. Lets input-capturing tabs (editor with
    /// buffers open, modal popups) hand off to chat without having
    /// to switch tabs first. Bound to `<leader> i` in the editor;
    /// users can also map it via the `keymaps` config document.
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
    /// Open the shell's workspace search modal in `mode`, optionally
    /// pre-filled with `query`. Posted by the editor for `<leader> f`,
    /// `<leader> /` and `:grep [--root <dir>] <pat>`. `root`, as typed,
    /// overrides the active tab's root (the shell resolves `~`, `..`
    /// and relative paths against it).
    OpenSearch {
        mode: SearchMode,
        query: Option<String>,
        root: Option<String>,
    },
    /// Open `path` in the [`TabRole::Editor`] tab with the cursor at the
    /// 1-based `line` / `col` (either may be `None`), then activate it.
    OpenAt {
        path: PathBuf,
        line: Option<u32>,
        col: Option<u32>,
    },
    /// A config document was saved (the Settings tab, phase 2): the shell
    /// calls `Services::reload_config`, and every session's tabs then get
    /// [`Tab::config_changed`] with the new config.
    ConfigChanged,
    /// Make profile `name` the active one for *this session* (`Enter` in
    /// the HTTP sidebar's Profiles view, `s` in the Settings tab). The
    /// shell stores it on its `App`, shows `profile:<name>` in the tab
    /// bar, refreshes [`SessionCtx::child_env`] from its `env` part and
    /// calls [`Tab::profile_changed`] on every tab of the session; other
    /// sessions keep their own.
    SetProfile(String),
    /// Open `text` in the [`TabRole::Editor`] tab as an unnamed scratch
    /// buffer labelled `[name]`, highlighted as `ext` (`json`, `xml`,
    /// `txt`, ...), and bring it forward. `:w <path>` saves it. Posted by
    /// the HTTP tab's response view (`o`); routed by role like
    /// [`TabAction::OpenAt`], so a build without the editor ignores it.
    OpenScratch {
        name: String,
        text: String,
        ext: String,
    },
    /// Bring the tab called `name` forward (matched case-insensitively:
    /// `"settings"`) and hand it `target` through [`Tab::open_target`]
    /// (`"profile:<name>"` opens that profile in the Settings tab). Posted
    /// by the Cloud tab's "not configured" screens (`e`). A build without
    /// that tab ignores it.
    OpenTabAt { name: String, target: String },
    /// Open the shell's profile picker (`<leader> p`), for
    /// the editor, which owns the leader while a buffer is open.
    OpenProfilePicker,
    /// Open the shell's session switcher (`<leader> <leader> <leader>`):
    /// the server's sessions; `Enter` moves this client to one.
    OpenSessionSwitcher,
    /// Bring the tab with this `[ui] tabs` name (`"editor"`, `"git"`,
    /// `"files"`, ...) forward, building it on first use: the
    /// `<leader> <leader> <letter>` chords ([`GlobalChord::GoTab`]) posted
    /// by the editor, which owns the leader in a buffer. A build without
    /// that tab ignores it.
    ActivateTab(String),
    /// Start the Git tab's ship pipeline (tests -> format -> pre-commit ->
    /// stage -> commit -> push -> PR) over `files` (empty: every modified
    /// tracked file, `--modified`), stopping after `through`. `run` starts
    /// the steps at once (`!ship --commit|--pr`); without it the pipeline
    /// view just opens (`<leader> t p`). Routed by role to
    /// [`TabRole::Git`], which comes forward; a build without it ignores it.
    ShipPipeline {
        files: Vec<PathBuf>,
        through: ShipThrough,
        run: bool,
    },
    /// Queue `attachment` as context for this session's next chat turn
    /// and focus the chat input (the search modal's Ask `F2` path): the
    /// Editor's visual `<leader> t a`. Per session, no chat lock.
    AttachToChat(Attachment),
    /// Write `text` to this session's inline terminal as a (bracketed)
    /// paste, opening the terminal when it is hidden: the Editor's visual
    /// `<leader> t t`.
    SendToTerminal(String),
    /// End this session as `q` + `y` does, the client exiting with
    /// `code`: the Editor posts it in an edit session (`kludge <file>`,
    /// kludge as `$EDITOR`) when the last requested file closes (0) or on
    /// `:cq` (1).
    EndSession { code: i32 },
    /// Quit as the shell's bare `q` does (the confirm, naming unsaved
    /// buffers; `[ui] confirm_quit = false` quits at once); in an edit
    /// session the Editor's `:qa` instead. `<leader> <leader> q`
    /// ([`GlobalChord::Quit`]), posted by the editor, which owns the
    /// leader in a buffer.
    RequestQuit,
}

/// What a [`OneShotAgent`] streams back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OneShotMsg {
    /// Which agent answers (sent first).
    Agent(String),
    Token(String),
    Done,
    Error(String),
}

/// A one-shot agent answer for a tab - one prompt, streamed back, the
/// session dropped after - without the shared chat (no chat lock, nothing
/// in the transcript). kludge-core builds it from the shared agent
/// registry, as the search modal's Ask does; the Editor's auto-comments
/// (`<leader> t c`) use it.
pub trait OneShotAgent: Send + Sync {
    /// Start answering `prompt`. `Err` (a status line) when no agent is
    /// configured.
    fn ask(&self, prompt: String) -> Result<std::sync::mpsc::Receiver<OneShotMsg>, String>;
}

/// The last step a [`TabAction::ShipPipeline`] runs: through the commit
/// stop (`!ship --commit`) or all the way to the PR (`--pr`, the Git
/// tab's `S`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShipThrough {
    Commit,
    Pr,
}

/// What the shell knows about a tab before it is built: its `[ui] tabs`
/// name, the title the tab reports as [`Tab::name`] and its
/// [`TabRole`]. The shell registers a constructor per spec and builds a
/// tab the first time it is visited (or routed to by role), so the
/// role map, the palette, the digits and the tab chords work for a tab
/// that does not exist yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TabSpec {
    /// The `[ui] tabs` name: `editor`, `git`, `http`, `cloud`, `notes`,
    /// `settings`, `files`.
    pub key: &'static str,
    /// What the built tab's [`Tab::name`] returns (`"Explorer"` for
    /// `files`).
    pub name: &'static str,
    /// The tab's [`Tab::role`].
    pub role: TabRole,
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

/// [`Tab::open_target`] prefix: pin this tab's own profile, `pin:<name>`
/// (the HTTP tab's `{{KEY}}` profile; `kludge --tab http --profile <p>`).
pub const TARGET_PIN: &str = "pin:";

/// [`Tab::open_target`] prefix: open a saved request by its
/// `collection/folder/name` path, `request:<path>` (the HTTP tab;
/// `kludge --tab http --request <path>`, `kl http open <path>`).
pub const TARGET_REQUEST: &str = "request:";

/// [`Tab::open_target`] prefix: open a debug set in the Editor,
/// `debug-set:<json>` (`{name, apps: [{app, root, port, adapter}]}`; no
/// apps = the remembered ones) - `kludge debug --set <name> --app ...`.
pub const TARGET_DEBUG_SET: &str = "debug-set:";

/// [`Tab::open_target`] prefix: debug a project in the Editor,
/// `debug-project:<json>` (`{project | profile, env, apps, debug_apps,
/// env_policy, issei}`): Kludge starts `issei launch` itself and attaches
/// as each app's debugger listens - `kludge debug --project <slug>`.
/// An empty JSON object (or nothing after the prefix) opens the picker.
pub const TARGET_DEBUG_PROJECT: &str = "debug-project:";

pub trait Tab {
    fn name(&self) -> &str;
    fn render(&mut self, frame: &mut Frame, area: Rect);
    fn handle_event(&mut self, event: &Event);

    /// Advance the tab's async state without rendering: drain LSP / DAP
    /// / search channels, adopt shared-document edits, etc. Called once
    /// per app-loop iteration for every built tab, in front or not
    /// (unless [`Tab::polls_in_background`] says otherwise), *before*
    /// the render decision - so a debugger stop or an HTTP response
    /// merges while another tab is in front.
    ///
    /// Return `true` only for work this tab shows: the shell draws the
    /// frame when the tab in front returns `true`, and ignores a
    /// background tab's answer. This is what lets the shell skip
    /// rendering an idle tab — a static editor then costs nothing,
    /// instead of re-highlighting at 10 Hz per window. A background tab
    /// that needs the user (the editor on a breakpoint hit) posts a
    /// [`TabAction`] instead (`ActivateTab`): the shell takes pending
    /// actions from every built tab, the one in front first. Default is
    /// a no-op returning `false` (nothing to advance, nothing to draw).
    fn poll(&mut self) -> bool {
        false
    }

    /// Whether the shell polls this tab while another is in front.
    /// Default `true`. A tab whose `poll` starts work that only makes
    /// sense while it is shown (the Cloud tab's automatic login and
    /// listing) answers `false` and is polled in front only.
    fn polls_in_background(&self) -> bool {
        true
    }

    /// Drop render-only caches that rebuild on the next draw. Called by
    /// the shell once a session has had no client for `[editor]
    /// detached_shed_minutes`; state the user would notice (text,
    /// cursors, open files, closed folds) must stay. Default: no-op.
    fn shed_caches(&mut self) {}

    /// The memory rule's deeper shed: the session has had no input for a
    /// day (attached or not). After [`Tab::shed_caches`], drop every
    /// in-memory structure that comes back by itself on next use (a diff
    /// cache, a viewed-mark memo, a file's git state) - never the user's
    /// content (text, unsaved work, cursors, open files). Called once per
    /// idle spell; the next input re-arms it. Default: no-op.
    fn shed_idle(&mut self) {}

    /// The session's client left: its terminal or pane closed, or it
    /// moved to another session with the switcher (the session stays,
    /// detached). A client may come back (`--attach`, a switch back), so
    /// keep what a returning client needs (a debug set keeps its
    /// connections). Default: no-op.
    fn client_detached(&mut self) {}

    /// No client can come back on its own (8.19.1): the connection of the
    /// client that last showed this session ended - a pane closed, a
    /// client killed, crashed or quit - and none is attached. Also called
    /// when a client that moved away with the switcher disconnects later
    /// while nobody is on this session. Follows [`Tab::client_detached`]; a
    /// switch away alone never calls it. Stop what would be orphaned (the
    /// editor's `issei launch`). Default: no-op.
    fn client_gone(&mut self) {}

    /// The session is ending (a quit, `--end`, the server's end; not a
    /// panic): stop what the session started that must not outlive it,
    /// and wait - boundedly - for it to be gone (the editor's `issei
    /// launch`: its apps stopped and `.env` files restored). Called on
    /// every built tab before [`Tab::checkpoint`] (8.19.1). Default:
    /// no-op.
    fn session_ending(&mut self) {}

    /// A client attached again after [`Tab::client_detached`]; called
    /// on every built tab, before the one in front hears `activated`.
    /// Default: no-op.
    fn client_attached(&mut self) {}

    /// The shared config was reloaded (`!reload`, a CLI `config import`,
    /// a Settings-tab save). Re-read whatever can change live and say so
    /// in the tab's own status line; what can't applies on next open.
    /// Called on every session, on its own thread, between events.
    /// Default: nothing to re-read.
    fn config_changed(&mut self, _config: &std::sync::Arc<kludge_config::Config>) {}

    /// This session's active profile is now `name` (at session start,
    /// and after a [`TabAction::SetProfile`]). Re-read what depends on it
    /// - off the render path. Default: nothing.
    fn profile_changed(&mut self, _name: &str) {}

    /// Appended to the tab bar's `profile:<name>` (after a space) while
    /// it says something: the HTTP tab's `http:<name>` when its `{{KEY}}`
    /// profile differs from the app one. Cheap, no I/O. Default: nothing.
    fn profile_note(&self) -> Option<String> {
        None
    }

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

    /// While [`Tab::captures_input`] is true, whether the shell still runs
    /// the global `<leader>` chords ([`leader::GLOBAL_LEADER_TREE`]) ahead
    /// of the tab: true when the tab captures for its own keys but nothing
    /// is being typed (a full-size viewer, the Git review, a history
    /// list). Every other key still goes to the tab. False while a text
    /// field, a form, a vim buffer or a confirm has the keys, and for a
    /// tab that owns the leader itself (the editor). Called on the key
    /// path: no I/O. Default: `false`.
    fn allows_leader(&self) -> bool {
        false
    }

    /// When true, a plain `Tab` / `Shift+Tab` goes to the tab instead of
    /// cycling the top-level tabs (`<leader> N` still switches). The HTTP tab
    /// claims it while its request or response pane has focus, to switch
    /// that pane's sub-tabs. Cheap, no I/O. Default: `false`.
    fn claims_tab_key(&self) -> bool {
        false
    }

    /// When true, a plain digit `c` (`1`..`9`) goes to the tab instead of
    /// jumping to top-level tab `c` (`<leader> N` still jumps). The Cloud tab
    /// claims `1`..`3` for its three views. Called on the key path: no
    /// I/O. Default: `false`.
    fn claims_digit_key(&self, _c: char) -> bool {
        false
    }

    /// When true, a plain `?` goes to the tab instead of opening the help
    /// modal (`F1`, `Alt+?` and `<leader> ?` still open it). The Cloud tab
    /// claims it in its Valkey view for the value search. Called on the
    /// key path: no I/O. Default: `false`.
    fn claims_help_key(&self) -> bool {
        false
    }

    /// Persist per-session state that a later session in the same place
    /// should find again (the HTTP tab's request strip). Called by the
    /// shell when the session ends. Default: nothing to save.
    fn checkpoint(&mut self) {}

    /// Open `text` as an unnamed scratch buffer labelled `[name]` with
    /// the `ext` grammar ([`TabAction::OpenScratch`]). Only the Editor
    /// tab implements it; the default ignores the request.
    fn open_scratch(&mut self, _name: &str, _text: &str, _ext: &str) {}

    /// Apply the search modal's project replace (`Enter` in its replace
    /// preview). Only the Editor tab implements it - open buffers take the
    /// change as one undo step, unopened files are written - and returns
    /// the summary (`N files, M replacements`); the default ignores it.
    fn apply_replace(&mut self, _spec: &ReplaceSpec) -> Option<String> {
        None
    }

    /// Polled by the app shell every loop, on every built tab (the one in
    /// front first). If `Some`, the shell performs the action and may
    /// invoke `after_resume` / `fzf_selected` on this tab afterwards.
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

    /// Open `path` with the cursor at the 1-based `line` / `col`. Called
    /// for `TabAction::OpenAt`; the default ignores the position.
    fn open_path_at(&mut self, path: &Path, line: Option<u32>, col: Option<u32>) {
        let _ = (line, col);
        self.open_path(path);
    }

    /// The directory the workspace search modal should search when this
    /// tab is in front. `None` lets the shell fall back to the repo root
    /// of the session's cwd. No I/O here.
    fn search_root(&self) -> Option<PathBuf> {
        None
    }

    /// Open document buffers this tab holds, for `kludge --list`. No I/O.
    fn open_buffers(&self) -> usize {
        0
    }

    /// The names of this tab's buffers with unsaved edits (a file's name,
    /// a scratch's `[label]`), for the quit confirm. Called on a quit key:
    /// no I/O. Default: none.
    fn unsaved_buffers(&self) -> Vec<String> {
        Vec::new()
    }

    /// Called when the shell brings this tab forward, with the previous tab's `search_root()`; default no-op.
    fn follow_root(&mut self, _root: &Path) {}

    /// Called each time the tab is brought forward (after `follow_root`), and when a client reattaches with it in front; default no-op.
    fn activated(&mut self) {}

    /// Every key table of this tab, one per pane or state, in reference
    /// order (the main pane first): the one source its help is derived
    /// from. A tab that lists them and answers [`Tab::here_table`] gets
    /// [`Tab::help_sections`], [`Tab::hints`], [`Tab::hint_row`] and
    /// [`Tab::help_here`] derived and must not override them. Default:
    /// none (a tab not converted yet keeps its own overrides).
    fn help_tables(&self) -> Vec<&'static HelpTable> {
        Vec::new()
    }

    /// The table of the focused pane / state right now (one of
    /// [`Tab::help_tables`]), for the `?` modal's Here section. Called on
    /// the key path: no I/O. Default: none.
    fn here_table(&self) -> Option<&'static HelpTable> {
        None
    }

    /// The tab's most-used keys, shown in the `?` modal as "<Tab> - most
    /// used". Order matters — most useful first. Keep it tight. Default:
    /// the first [`MOST_USED`] keys of the first [`Tab::help_tables`].
    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        self.help_tables()
            .first()
            .map(|t| t.hints().into_iter().take(MOST_USED).collect())
            .unwrap_or_default()
    }

    /// The keys that mean something in the focused pane / state right now,
    /// as `(key, short action)` pairs, most useful first. The data source
    /// of the `?` modal's "Here" section (see [`Tab::help_here`]); there is
    /// no hint bar. Called on the key path: no I/O. Default: the
    /// [`Tab::here_table`]'s keys, else the first eight of [`Tab::hints`].
    fn hint_row(&self) -> Vec<(&'static str, &'static str)> {
        match self.here_table() {
            Some(t) => t.hints(),
            None => self.hints().into_iter().take(8).collect(),
        }
    }

    /// The `?` modal's first section, selected when it opens: the focused
    /// pane / state's keys with full descriptions (the same keys as
    /// [`Tab::hint_row`]). Default: the [`Tab::here_table`]'s Here
    /// section, else titled `Here`, the [`Tab::hint_row`] pairs.
    fn help_here(&self) -> HelpSection {
        match self.here_table() {
            Some(t) => t.here_section(),
            None => HelpSection {
                title: "Here",
                bindings: self.hint_row(),
            },
        }
    }

    /// Open `target` after a [`TabAction::OpenTabAt`] (or a client's
    /// `OpenTab` with targets) brought this tab forward (`"profile:<name>"`
    /// for the Settings tab; [`TARGET_PIN`] / [`TARGET_REQUEST`] for the
    /// HTTP tab). Default: ignore.
    fn open_target(&mut self, _target: &str) {}

    /// When this tab can pin a profile of its own (the HTTP tab's `{{KEY}}`
    /// profile), what to call it in the palette: `Some("HTTP")` adds "Set
    /// HTTP profile..." while the tab is in front. Default: `None`.
    fn profile_pin_label(&self) -> Option<&'static str> {
        None
    }

    /// Pin `name` as this tab's own profile (see
    /// [`Tab::profile_pin_label`]); picked in the shell's profile picker.
    /// Default: ignore.
    fn pin_profile(&mut self, _name: &str) {}

    /// Start (or reopen) the ship pipeline ([`TabAction::ShipPipeline`]).
    /// Only the Git tab implements it; the default ignores the request.
    fn ship_pipeline(&mut self, _files: &[PathBuf], _through: ShipThrough, _run: bool) {}

    /// Full keybind reference shown in the `?` help overlay (and in the
    /// chat's key reference, `docs/guides/keys.md`). Default: one section
    /// per [`Tab::help_tables`] entry.
    fn help_sections(&self) -> Vec<HelpSection> {
        table_sections(&self.help_tables())
    }

    /// The chord level this tab currently has pending, if any.
    ///
    /// The shell owns the which-key clock and reads this after every
    /// key event: `None` means nothing is pending, `Some(sheet)` names
    /// the level (`"leader"`, `"leader/D"`) and carries the rows to
    /// draw. Tabs that capture input own `<leader>` themselves, so
    /// their pending state is invisible to the shell without this hook.
    /// Build the rows with [`which_key_rows`]; do no I/O here.
    fn which_key(&self) -> Option<WhichKeySheet> {
        None
    }

    /// `Backspace` ([`BACK_KEY`]) while this tab's [`Tab::which_key`]
    /// level is pending: go back one level (the top level: cancel, as
    /// `Esc`) and return true. The shell asks before the key reaches the
    /// tab. Default `false`: the key goes to the tab as before (the
    /// buffer's `z` / `g`, whose grammar cancels on it).
    fn which_key_back(&mut self) -> bool {
        false
    }

    /// The tab's own `<leader>` chords, `(key, desc)`: keys it acts on
    /// when the shell replays a non-chord leader to it (the Notes tab's
    /// `d` daily note). The shell adds them to its leader sheet, so the
    /// sheet lists every key that means something after the leader.
    fn leader_rows(&self) -> Vec<(&'static str, &'static str)> {
        Vec::new()
    }

    /// The `keys` action: `on = true` asks the tab to make its own top-level
    /// chord prefix pending so the shell can pin its sheet; `on = false`
    /// cancels that. Returns true when the tab owns the prefix and did it.
    ///
    /// Only tabs that [`Tab::captures_input`] need this: the shell's own
    /// leader block never runs for them, so a `leader_pending` flag set on
    /// the shell could not resolve — it would show the wrong rows and
    /// then replay a stray leader into the next tab.
    fn which_key_pin(&mut self, on: bool) -> bool {
        let _ = on;
        false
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

#[cfg(test)]
mod help_table_tests {
    use super::*;

    const MAIN: HelpTable = HelpTable {
        title: "T - main",
        here: "Here: main",
        keys: &[("j / k", "move", "Cursor down / up"), ("x", "cut", "Cut the row")],
    };
    const PROMPT: HelpTable = HelpTable {
        title: "T - prompt",
        here: "Here: prompt",
        keys: &[("Esc", "cancel", "Close the prompt")],
    };

    struct T {
        prompt: bool,
    }

    impl Tab for T {
        fn name(&self) -> &str {
            "T"
        }
        fn render(&mut self, _: &mut Frame, _: Rect) {}
        fn handle_event(&mut self, _: &Event) {}
        fn help_tables(&self) -> Vec<&'static HelpTable> {
            vec![&MAIN, &PROMPT]
        }
        fn here_table(&self) -> Option<&'static HelpTable> {
            Some(if self.prompt { &PROMPT } else { &MAIN })
        }
    }

    /// A converted tab writes its tables once; every help surface is
    /// derived from them.
    #[test]
    fn the_help_surfaces_derive_from_the_tables() {
        let mut t = T { prompt: false };
        let secs = t.help_sections();
        assert_eq!(secs.iter().map(|s| s.title).collect::<Vec<_>>(), ["T - main", "T - prompt"]);
        assert_eq!(secs[0].bindings, [("j / k", "Cursor down / up"), ("x", "Cut the row")]);
        assert_eq!(t.hints(), [("j / k", "move"), ("x", "cut")]);
        assert_eq!(t.help_here().title, "Here: main");
        assert_eq!(t.hint_row(), t.hints());
        t.prompt = true;
        assert_eq!(t.help_here().title, "Here: prompt");
        assert_eq!(t.help_here().bindings, [("Esc", "Close the prompt")]);
        assert_eq!(t.hint_row(), [("Esc", "cancel")]);
    }

    /// A tab not converted yet: no tables, the old defaults.
    #[test]
    fn a_tab_without_tables_keeps_the_old_defaults() {
        struct Old;
        impl Tab for Old {
            fn name(&self) -> &str {
                "Old"
            }
            fn render(&mut self, _: &mut Frame, _: Rect) {}
            fn handle_event(&mut self, _: &Event) {}
            fn hints(&self) -> Vec<(&'static str, &'static str)> {
                vec![("q", "quit")]
            }
        }
        let o = Old;
        assert!(o.help_sections().is_empty());
        assert_eq!(o.help_here().title, "Here");
        assert_eq!(o.hint_row(), [("q", "quit")]);
    }
}

#[cfg(test)]
mod session_id_tests {
    use super::SessionCtx;

    /// 8.14: the server sets the id once; every clone sees it; a second
    /// set changes nothing; a ctx no server set has none.
    #[test]
    fn session_id_is_set_once_and_shared_by_clones() {
        let ctx = SessionCtx::new("/tmp".into(), "/bin/sh".into());
        assert_eq!(ctx.session_id(), None);
        let clone = ctx.clone();
        ctx.set_session_id(4);
        assert_eq!(clone.session_id(), Some(4));
        clone.set_session_id(7);
        assert_eq!(ctx.session_id(), Some(4));
        let other = SessionCtx::new("/tmp".into(), "/bin/sh".into());
        assert_eq!(other.session_id(), None);
    }
}

#[cfg(test)]
mod child_env_tests {
    use super::apply_env;
    use kludge_profiles::{EnvProfile, EnvVar, Section};

    /// What `apply_env` does to a command for one key: `None` = nothing
    /// (the child inherits), `Some(None)` = removed, `Some(Some(v))` = set.
    fn effect(p: &EnvProfile, key: &str) -> Option<Option<String>> {
        let mut cmd = std::process::Command::new("true");
        apply_env(&mut cmd, &p.child_env());
        cmd.get_envs()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()))
    }

    /// A placeholder in the `env` part (a key created in another profile)
    /// leaves the inherited variable alone; filled with an empty value it
    /// unsets it, as any deliberate empty does; a value sets it.
    #[test]
    fn a_placeholder_never_unsets_an_inherited_variable() {
        let mut p = EnvProfile::new("dev");
        p.add_placeholder(Section::Env, &EnvVar::new("HTTPS_PROXY", ""));
        assert_eq!(effect(&p, "HTTPS_PROXY"), None, "inherited");
        p.set(Section::Env, "HTTPS_PROXY", "");
        assert_eq!(effect(&p, "HTTPS_PROXY"), Some(None), "unset");
        p.set(Section::Env, "HTTPS_PROXY", "http://proxy:3128");
        assert_eq!(
            effect(&p, "HTTPS_PROXY"),
            Some(Some("http://proxy:3128".into()))
        );
    }
}
