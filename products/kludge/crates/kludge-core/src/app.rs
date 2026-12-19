use std::time::{Duration, Instant};

use crossterm::event::{Event, KeyCode, KeyModifiers};
use kludge_ipc::ClientOp;
use ratatui::{
    Frame,
    layout::{Constraint, Flex, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Tabs},
};

use ratatui_image::picker::Picker;

use kludge_agents::index::Index;
use kludge_config::Config;
use kludge_dap::DapManager;
use kludge_lsp::LspManager;
use kludge_storage::{KvStore, VectorStore};
use kludge_tab_editor::EditorTab;
use kludge_tab_explorer::ExplorerTab;
use kludge_tab_api::{
    Attachment, GlobalChord, HelpSection, Leader, LeaderOutcome, SearchMode, SessionCtx, Tab, TabAction, TabRole, TabSpec, WhichKeySheet, WkOp,
    wk_transition,
};
use kludge_tab_api::which_key_rows;
use kludge_tab_api::{GLOBAL_LEADER_TREE, TAB_GROUP_EXTRA, TAB_LEADER_TREE};
use kludge_tab_git::GitTab;
#[cfg(feature = "tab-cloud")]
use kludge_tab_cloud::CloudTab;
#[cfg(feature = "tab-db")]
use kludge_tab_db::DbTab;
#[cfg(feature = "tab-http")]
use kludge_tab_http::HttpTab;
#[cfg(feature = "tab-notes")]
use kludge_tab_notes::NotesTab;
#[cfg(feature = "tab-settings")]
use kludge_tab_settings::{DocSchema, SettingsTab};

use crate::{
    chat::{ChatPane, ChatView},
    config_hub::{ConfigHub, Warnings},
    frontend::Frontend,
    help::{HelpKeyOutcome, HelpState},
    keymaps::{Action, KeyMap},
    palette::{self, PaletteKind, PaletteState},
    process_view::{ProcessOutcome, ProcessView},
    profile_picker::{PickFor, PickOutcome, ProfilePicker},
    search::{OpenTarget, SearchDeps, SearchKeyOutcome, SearchModal, SearchSession},
    session_switch::{SessionSwitcher, SwitchOutcome},
    sysmon::SysMonitor,
    term::TerminalPane,
    whichkey::WhichKey,
};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

const GOAL: &str =
    "kludge - a terminal workbench of slightly-hacked-together tools. Tabs hold independent utilities; the chat pane below \
     can drive any tab. Tab 1: yazi-style file explorer. Tab 2: Bruno-style HTTP client \
     backed by the SQLite store. Press Tab/Shift-Tab or 1..9 to switch tabs, i to focus chat, \
     Esc to return, q to quit.";

/// The displayed wordmark — a fork-bomb-shaped sigil that spells the
/// project name. Used on the right of the tab bar, in `--help`, and in
/// the README header. Looks like `:(){...};:` but the inner `:k`/`:l`/…
/// calls reference undefined functions, so it isn't a working bomb.
pub(crate) const WORDMARK: &str = ":(){:k|:l|:u|:d|:g|:e&};:";

pub struct App {
    /// Every tab this build has, in the configured order. A slot holds
    /// its [`TabSpec`] from the start and the tab itself only once it is
    /// built - on the first visit or role route ([`App::ensure_built`]),
    /// so a session pays only for the tabs it uses. The active slot is
    /// always built.
    tabs: Vec<TabSlot>,
    active: usize,
    /// Cached `TabRole → tabs[]` index, built once at construction from
    /// the slots' specs (so it covers tabs not built yet). `TabAction`s
    /// like `OpenInEditorTab` look up the destination here instead of
    /// pinning a hardcoded slot — so disabling an addon tab via cargo
    /// features just drops the key, and reordering the registration block
    /// stays safe.
    roles: HashMap<TabRole, usize>,
    /// The shared conversation (see [`Services::chat`]).
    chat: Arc<Mutex<ChatPane>>,
    /// This session's own view of it.
    chat_view: ChatView,
    chat_focused: bool,
    chat_state: ChatState,
    terminal: Option<TerminalPane>,
    terminal_state: TerminalState,
    term_focused: bool,
    quit: bool,
    /// `q` was pressed and the one-line confirm is up over the bottom row
    /// of the tab: the next key answers it (`y` / `q` quit, anything else
    /// stays and is dropped). Per session: it answers "which terminal
    /// asked".
    quit_confirm: bool,
    /// The unsaved buffers the quit confirm names (`Tab::unsaved_buffers`
    /// of every built tab), read when it was armed.
    quit_unsaved: Vec<String>,
    /// `[ui] confirm_quit`, followed on reload (`sync_config`).
    confirm_quit: bool,
    /// `[ui] tab_bar`: the old top bar instead of the bottom status row.
    /// Followed on reload (`sync_config`).
    tab_bar: bool,
    /// Single-process (`--standalone`): `q` quits the program. Under the
    /// daemon it ends this session. Only the confirm's wording differs.
    standalone: bool,
    /// The `?` keybinding modal. `Some` while open; rebuilt on each
    /// open so it picks up the active tab's bindings.
    help: Option<HelpState>,
    /// The modal's embedded corpus, kept across opens so `?` doesn't
    /// re-embed every binding each time — ~65 remote calls otherwise.
    help_semantic: Arc<Mutex<crate::help::SemanticState>>,
    pending_shell: bool,
    sysmon: Arc<SysMonitor>,
    process_view: ProcessView,
    process_open: bool,
    /// Keeps the shared sampler running while this session's `~` popup
    /// is open *and* someone is looking at it — dropped on close and
    /// while detached, so a forgotten popup costs nothing.
    process_watch: Option<crate::sysmon::Watch>,
    /// When the client went away; `None` while attached. Drives the
    /// `[editor] detached_shed_minutes` cache shed.
    detached_since: Option<Instant>,
    /// Caches already shed for this detach — once per detach, not per
    /// tick.
    shed_done: bool,
    /// `[editor] detached_shed_minutes`; `None` = never shed.
    shed_after: Option<Duration>,
    /// Times this session shed its caches. Test hook.
    pub(crate) sheds: u64,
    /// The last input event (a key, a paste, a resize): the memory
    /// rule's clock. A day without one, attached or not, sheds the
    /// session deeply once ([`App::tick_idle`]).
    last_input: Instant,
    /// The deep shed ran for this idle spell; the next input clears it.
    idle_shed_done: bool,
    /// Times this session shed for a day without input. Test hook.
    pub(crate) idle_sheds: u64,
    /// User keymap from the `keymaps` config document. Looked up only
    /// after every built-in arm in `handle_event` has had a chance — so
    /// kludge defaults always win, the user file just adds aliases.
    keymap: KeyMap,
    /// Cross-app command palette. `Some(state)` while the overlay is
    /// open; opening with `F4` builds a fresh state each time so
    /// new tabs / commands appear immediately.
    palette: Option<PaletteState>,
    /// Directory / shell this session was launched from. Seeded from
    /// the process environment in standalone mode; under the daemon
    /// each attached client supplies its own.
    ctx: SessionCtx,
    /// Embedding client for the `?` modal's semantic pass. Shared with
    /// the coder index — one model, not one per consumer.
    embed: Arc<kludge_agents::embeddings::EmbeddingClient>,
    /// Runtime handle, for the modal's background embedding work.
    rt: tokio::runtime::Handle,
    /// The global `<leader>` chords (`kludge_tab_api::leader`), on the key
    /// from `[editor] leader` (shared with the editor's own leader so
    /// there's one key to learn). Runs for every tab that doesn't capture
    /// input and for those that do but `allows_leader`; inside an editor
    /// buffer the editor owns the chord and posts a `TabAction` instead.
    /// Per session.
    pub(crate) leader: Leader,
    /// The which-key sheet's clock. The shell owns exactly one; tabs
    /// only report *which level* they have pending (`Tab::which_key`),
    /// because an input-capturing tab's chord state is otherwise
    /// invisible from here.
    which_key: WhichKey,
    /// The page of the sheet's one line on screen (`Right` / `Left` while
    /// it is up and paged); back to 0 whenever the level changes.
    which_key_page: usize,
    /// The width the sheet was last drawn at: `Right` / `Left` page only
    /// when that line has more than one page.
    which_key_width: std::cell::Cell<u16>,
    /// The workspace search modal. `Some` while open; per session, like
    /// every other overlay — results answer "for whom?".
    search: Option<SearchModal>,
    /// The profile picker (`<leader> p`, the palette's "Set app
    /// profile..." / "Set HTTP profile..."). Per session.
    profile_picker: Option<ProfilePicker>,
    /// The session switcher (`<leader> <leader> <leader>`, the palette's
    /// "Switch session...", keymap `session.switch`). Per session; what it
    /// asks the server for goes through the frontend in `run`.
    pub(crate) session_switch: Option<SessionSwitcher>,
    /// A switcher request waiting for the frontend (`run` takes it).
    pub(crate) session_op: Option<crate::frontend::SessionOp>,
    /// When this session started (the switcher's age column, standalone).
    started: Instant,
    /// `[ui] update_check` / `[ui] update_remote`, followed on reload.
    update_cfg: (bool, String),
    /// The index notice the status row last drew (a change repaints).
    index_notice: Option<String>,
    /// What the search modal remembers between opens in this session:
    /// recent roots (`F6`) and the filter form (`F7`).
    search_session: SearchSession,
    /// Shared handles the search modal is built from, with this
    /// session's `ctx`.
    search_deps: SearchDeps,
    /// Frames drawn by this session — the idle-cost measurement reads it.
    pub(crate) draws: u64,
    /// The shared layers (for the config hub and `reload_config`);
    /// `config_gen` is the hub generation this session last applied
    /// (`sync_config`).
    services: Arc<Services>,
    config_gen: u64,
    /// This session's debug manager (also held by the editor), kept so a
    /// reload can swap its launch configurations.
    dap: Arc<DapManager>,
    /// This session's active profile (`profile:<name>` in the tab bar).
    /// Per session on purpose: switching in one terminal must not move
    /// another's `{{KEY}}` substitution or child environment. Starts at
    /// `[profiles] active`; `TabAction::SetProfile` moves it and tells
    /// every tab.
    pub(crate) profile_active: String,
    /// An off-thread read of the active profile's `env` part, for
    /// `SessionCtx::child_env` (`refresh_child_env`).
    child_env_rx: Option<std::sync::mpsc::Receiver<ChildEnvRead>>,
    /// `env_generation()` when the child env was last read.
    child_env_gen: u64,
    /// An edit session (`kludge <file>`, kludge as `$EDITOR`; set by
    /// `open_files`): no `IndexProject`, no checkpoint at the end, and the
    /// Editor ends the session when the last requested file closes.
    pub(crate) edit_session: bool,
    /// What the client exits with when this session ends
    /// (`TabAction::EndSession`; `:cq` is 1).
    exit_code: i32,
    /// This session's hold on the root its Editor works in: the save
    /// watcher runs while some session holds a root (set every loop in
    /// `poll_async`; dropped with the session).
    watch_hold: crate::index_queue::RootHold,
}

/// A finished read of `name`'s `env` part (`None`: no such profile).
type ChildEnvRead = (String, Result<Option<Vec<(String, String)>>, String>);

/// Builds one tab the first time it is needed, from the shared layers,
/// the session's ctx and the config current at that moment. Whatever
/// else a tab needs (the image `Picker`, the session's `DapManager`) is
/// captured when the session registers it.
type TabCtor = Box<dyn FnOnce(&Services, &SessionCtx, &Arc<Config>) -> Box<dyn Tab>>;

/// One tab of a session: what the shell knows before it exists (its
/// [`TabSpec`]) and, once built, the tab. Derefs to the built tab -
/// only for a slot known to be built (the active one, or one just
/// passed through [`App::ensure_built`]); `name` / `role` / `key` answer
/// for an unbuilt slot from its spec.
pub(crate) struct TabSlot {
    spec: TabSpec,
    tab: Option<Box<dyn Tab>>,
    ctor: Option<TabCtor>,
}

impl TabSlot {
    fn lazy(spec: TabSpec, ctor: TabCtor) -> Self {
        Self {
            spec,
            tab: None,
            ctor: Some(ctor),
        }
    }

    /// A slot around an already built tab (tests' probe tabs).
    #[cfg(test)]
    pub(crate) fn built(tab: Box<dyn Tab>) -> Self {
        Self {
            spec: TabSpec {
                key: "",
                name: "",
                role: tab.role(),
            },
            tab: Some(tab),
            ctor: None,
        }
    }

    /// The tab's title: the built tab's `Tab::name`, else the spec's.
    pub(crate) fn name(&self) -> &str {
        match &self.tab {
            Some(t) => t.name(),
            None => self.spec.name,
        }
    }

    /// The `[ui] tabs` name (`""` for a test probe).
    pub(crate) fn key(&self) -> &'static str {
        self.spec.key
    }

    /// The tab's name in the help (the key reference's `## <title>`, the
    /// chat's tab lines): `Files` for the explorer, else [`TabSlot::name`].
    pub(crate) fn help_title(&self) -> &str {
        crate::help_corpus::TAB_LINES
            .iter()
            .find(|(key, ..)| *key == self.spec.key)
            .map(|(_, title, ..)| *title)
            .unwrap_or_else(|| self.name())
    }

    pub(crate) fn role(&self) -> TabRole {
        self.spec.role
    }

    pub(crate) fn is_built(&self) -> bool {
        self.tab.is_some()
    }

    pub(crate) fn get(&self) -> Option<&dyn Tab> {
        self.tab.as_deref()
    }

    pub(crate) fn get_mut(&mut self) -> Option<&mut (dyn Tab + 'static)> {
        self.tab.as_deref_mut()
    }

    /// Whether `name` names this tab: its `[ui] tabs` key or its title,
    /// either in any case (`"settings"`, `"Settings"`, `"explorer"`).
    fn answers_to(&self, name: &str) -> bool {
        let name = name.trim();
        (!self.spec.key.is_empty() && self.spec.key.eq_ignore_ascii_case(name))
            || (self.spec.key == "files" && name.eq_ignore_ascii_case("explorer"))
            || self.name().eq_ignore_ascii_case(name)
    }
}

impl std::ops::Deref for TabSlot {
    type Target = dyn Tab;
    fn deref(&self) -> &Self::Target {
        self.tab
            .as_deref()
            .unwrap_or_else(|| panic!("tab `{}` used before it was built", self.spec.key))
    }
}

impl std::ops::DerefMut for TabSlot {
    fn deref_mut(&mut self) -> &mut Self::Target {
        let key = self.spec.key;
        self.tab
            .as_deref_mut()
            .unwrap_or_else(|| panic!("tab `{key}` used before it was built"))
    }
}


/// Chat-pane visibility. `<leader> c` / `\` cycle Collapsed → Normal →
/// Maximized, focusing the input when shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChatState {
    Collapsed,
    Normal,
    Maximized,
}

/// Inline-terminal visibility. `<leader> s` / `` ` `` shows it (Normal,
/// focused); `Esc` hides it. A shown terminal takes every key but `Esc`,
/// so `Maximized` is reached only by a cycle that no key can send.
/// The underlying [`TerminalPane`] stays alive across Hidden so the inner
/// shell keeps its scrollback / cwd / state.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TerminalState {
    Hidden,
    Normal,
    Maximized,
}

/// Everything one kludge process shares across every session it runs.
///
/// Built once — at server start, or at launch in standalone mode — and
/// handed to each session by `Arc`. This is the whole point of the
/// daemon: ten terminals share one database handle, one `rust-analyzer`
/// per project, one in-process embedding model, one set of agent child
/// processes, instead of ten of each.
pub struct Services {
    pub kv: Arc<dyn KvStore>,
    /// The vector store: the Notes tab, its CLI hooks, the re-embed
    /// conversion and `kludge server status` (the index and the chat get
    /// their own clones in [`Services::with_embed`]).
    pub vec: Arc<dyn VectorStore>,
    pub rt: tokio::runtime::Handle,
    pub lsp: Arc<LspManager>,
    /// The config documents (config / keymaps / debug / rules / profile
    /// overlays) and their parsed snapshot: read through
    /// [`Services::config`] and the hub's accessors, swapped by
    /// [`Services::reload_config`]. The debug config is shared, but each
    /// session builds its own `DapManager` from it — a debug session is
    /// single-controller, so two clients launching one would collide.
    pub hub: Arc<ConfigHub>,
    pub index: Arc<Index>,
    /// The one embedder: every holder (tabs, the chat, the index, the
    /// help corpus) has this `Arc`, and a reload that changes
    /// `[router.embeddings]` swaps the backend inside it
    /// ([`Services::sync_embedder`]).
    pub embed: Arc<kludge_agents::embeddings::EmbeddingClient>,
    pub sysmon: Arc<SysMonitor>,
    /// Shared document text, keyed by path. A file open in several
    /// sessions has one text behind it, so edits in one terminal show
    /// up in the others; each view keeps its own cursor and mode.
    pub docs: kludge_buffer::shared::SharedDocs,
    /// Which workspace each session's Editor has in front, by session id
    /// (`<leader> w l`'s `(session N)`): published by the Editor, removed
    /// by the server when the session ends (`server::session`).
    pub open_workspaces: Arc<kludge_tab_editor::OpenWorkspaces>,
    /// Which debug set each session's Editor has open, and the launcher's
    /// `kludge debug --set <s> --ended <app>` notes waiting for it (8.15):
    /// published and drained by the Editor, removed by the server when the
    /// session ends (`server::session`).
    pub debug_sets: Arc<kludge_tab_editor::DebugSetBoard>,
    /// The chat conversation, shared by every session on this server.
    ///
    /// One transcript, one set of agent sessions, one set of in-flight
    /// turns — so a turn started in one terminal streams into all of
    /// them. Each session keeps its own [`ChatView`] (input line,
    /// scroll position, queued context) alongside this.
    pub chat: Arc<Mutex<ChatPane>>,
    /// Every agent kind this build can spawn — the built-ins plus addon
    /// kinds behind cargo features (azure at work). Built once; the chat's
    /// `AgentManager` and the search modal's Ask mode share this `Arc`, so
    /// a kind that resolves in chat resolves in Ask too.
    pub agents_registry: Arc<kludge_agents::AgentRegistry>,
    /// Each tab's help as markdown, by tab title, for the chat agent's
    /// key reference (`build_help_text`). Filled as sessions build tabs
    /// (tabs are lazy, so no one session holds them all); it only grows.
    pub(crate) tab_help: Mutex<HashMap<String, String>>,
    /// The help corpus `help = "retrieved"` agents answer from (the same
    /// `Arc` as the chat pane's): nothing built until the first retrieved
    /// turn; `note_tab_help` hands it the live tab help.
    pub(crate) help: Arc<crate::help_corpus::HelpSlot>,
    /// The Cloud tab's shared state: the credential cache, the Valkey
    /// connection pool, the HTTP client, the bucket / table lists. Every
    /// session's `CloudTab` holds this `Arc`; the active profile, cursors
    /// and forms stay per session.
    #[cfg(feature = "tab-cloud")]
    pub cloud: Arc<kludge_tab_cloud::hub::CloudHub>,
    /// The daily update check: one per server, its notice (until
    /// dismissed) on every session's status row.
    pub update: Arc<crate::update_check::UpdateCheck>,
    /// The code index's upgrade pass and git watch: one per server, its
    /// line on every session's status row (after the update notice).
    pub index_upgrade: Arc<crate::index_upgrade::IndexUpgrade>,
    /// The one index queue (`index_queue.rs`): every run - an Editor
    /// open, `!index`, the search modal's `i`, `KgIndex`, the upgrade
    /// pass, a save watcher's batch - one at a time, an open first.
    pub index_queue: Arc<crate::index_queue::IndexQueue>,
    /// The save watchers: one per root some session's Editor works in
    /// (each session's `App::watch_hold`) and asked to be indexed.
    pub watchers: Arc<crate::index_queue::RootWatchers>,
    /// The re-embed conversion: a vector table another embedder wrote
    /// is re-embedded in the background (`reembed.rs`); its line on the
    /// status row before the index's.
    pub reembed: Arc<crate::reembed::Reembed>,
    /// What [`Services::reembed`] works on.
    pub reembed_deps: crate::reembed::Deps,
    /// What the store is, for `kludge server status`: the database file
    /// and its size (`<path> (<n> bytes)`), set by `startup_services`.
    pub store_desc: Mutex<Option<Box<dyn Fn() -> String + Send + Sync>>>,
    /// The memory rule's sweeps over the shared structures (`kludge-idle`):
    /// the shared documents and the chat transcript hourly, the secrets
    /// (cloud credentials, Vault tokens, OAuth slots) every few minutes.
    /// Ticked by [`Services::background_tick`]; registered in
    /// [`Services::register_sweeps`].
    pub sweeper: Arc<kludge_idle::Sweeper>,
}

/// Build the agent registry: every kind that ships in `kludge-agents`
/// (echo / acp / ollama), plus addon kinds gated by their cargo
/// features. New addons follow the `agent-azure` pattern — register a
/// single factory; everything else (config schema, dispatch) flows
/// through it.
pub(crate) fn build_agent_registry() -> kludge_agents::AgentRegistry {
    #[allow(unused_mut)]
    let mut registry = kludge_agents::AgentRegistry::with_builtins();
    #[cfg(feature = "agent-azure")]
    {
        registry.register(Box::new(kludge_agent_azure_oauth::AzureOAuthFactory));
    }
    registry
}

/// The Notes tab's DB view, with the row editor's writers: `config/docs`
/// checked by the config hub's real parsers, `cloud/valkey` (when the
/// Cloud tab is built) parsed and saved by its `ConnStore`.
#[cfg(feature = "tab-db")]
fn db_view(kv: Arc<dyn KvStore>, index: Arc<Index>, rt: tokio::runtime::Handle) -> DbTab {
    let db = DbTab::new(kv.clone(), index, rt).with_doc_validator(crate::config_hub::validate);
    #[cfg(feature = "tab-cloud")]
    let db = db.with_row_writer(kludge_tab_cloud::connections::TABLE, valkey_row_writer(kv));
    #[cfg(not(feature = "tab-cloud"))]
    let _ = kv;
    db
}

/// `cloud/valkey` rows edited in the DB view: the text must be a
/// connection `ValkeyConn::from_json` reads and `checked()` accepts,
/// named as its row; `ConnStore::save` writes it (the v2 shape) and bumps
/// `connections::generation`, so every session's Valkey view re-reads.
#[cfg(all(feature = "tab-db", feature = "tab-cloud"))]
fn valkey_row_writer(kv: Arc<dyn KvStore>) -> kludge_tab_db::RowWriter {
    use kludge_tab_cloud::connections::{ConnStore, ValkeyConn};
    fn parse(key: &[u8], text: &str) -> Result<ValkeyConn, String> {
        let v: serde_json::Value =
            serde_json::from_str(text).map_err(|e| format!("not JSON: {e}"))?;
        let c = ValkeyConn::from_json(&v)
            .ok_or("not a Valkey connection (name, auth, host or url)")?
            .checked()?;
        let row = String::from_utf8_lossy(key).to_ascii_lowercase();
        if c.name != row {
            return Err(format!(
                "`name` is `{}`, the row is `{row}` (rename in the Cloud tab: e)",
                c.name
            ));
        }
        Ok(c)
    }
    kludge_tab_db::RowWriter {
        check: Arc::new(|key, text| parse(key, text).map(|_| ())),
        write: Arc::new(move |key, text| ConnStore::new(kv.clone()).save(&parse(key, text)?)),
    }
}

#[cfg(all(test, feature = "tab-db", feature = "tab-cloud"))]
mod db_writer_tests {
    use super::*;
    use kludge_tab_cloud::connections::{self, ConnStore};

    /// The DB view's `cloud/valkey` writer: a row `from_json` + `checked`
    /// accept, named as its key, is saved through `ConnStore` (the
    /// generation moves); anything else is refused with the reason.
    #[test]
    fn valkey_rows_are_checked_and_saved_through_the_conn_store() {
        let kv: Arc<dyn KvStore> = kludge_tab_cloud::mock::MemStore::handle();
        let w = valkey_row_writer(kv.clone());
        let good = r#"{"v": 2, "name": "prod", "auth": "aws", "host": "cache-1.x", "port": 6379,
                       "password": "tok", "tls": true, "iam": false, "timeout_ms": 5000}"#;
        assert!((w.check)(b"prod", good).is_ok());
        for (key, text, want) in [
            (&b"prod"[..], "{", "not JSON"),
            (b"prod", r#"{"name": "prod"}"#, "not a Valkey connection"),
            (b"prod", &good.replace("cache-1.x", "u@h")[..], "host"),
            (b"other", good, "the row is `other`"),
        ] {
            let err = (w.check)(key, text).unwrap_err();
            assert!(err.contains(want), "{want}: {err}");
        }
        let g = connections::generation();
        (w.write)(b"prod", good).unwrap();
        assert!(connections::generation() > g);
        let c = ConnStore::new(kv).get("prod").unwrap().unwrap();
        assert_eq!(
            (c.password.as_deref(), c.iam, c.tls),
            (Some("tok"), false, true)
        );
    }
}

/// `slots` (each under its `[ui] tabs` name) laid out in `order`
/// (`UiConfig::tab_order`: every known name once). A name this build has
/// no tab for is skipped; a registered tab `order` misses goes last.
fn order_tabs(mut slots: Vec<TabSlot>, order: &[&'static str]) -> Vec<TabSlot> {
    let mut tabs = Vec::with_capacity(slots.len());
    for name in order {
        if let Some(i) = slots.iter().position(|s| s.key() == *name) {
            tabs.push(slots.remove(i));
        }
    }
    tabs.extend(slots);
    tabs
}

/// Whether this build registers the tab with `[ui] tabs` name `key` - the
/// same feature gates as [`tab_slots`], for the CLI (`kl h`, `kludge
/// --tab`), which has no session to ask. A test keeps the two in step.
pub(crate) fn tab_in_build(key: &str) -> bool {
    match key {
        "files" | "editor" | "git" => true,
        "http" => cfg!(feature = "tab-http"),
        "notes" => cfg!(feature = "tab-notes"),
        "settings" => cfg!(feature = "tab-settings"),
        "cloud" => cfg!(feature = "tab-cloud"),
        _ => false,
    }
}

/// Every tab this build has, as lazy slots under their `[ui] tabs`
/// names (unordered: `order_tabs` lays them out). Each constructor runs
/// the first time its tab is needed, with the config current then; the
/// per-session pieces it needs beyond `Services` and the ctx (the image
/// `picker`, the session's `dap`) are captured here. A tab whose
/// `config_changed` carries settings its constructor doesn't take
/// (`[ui] markdown_viewer`, `[http] watch_linked`, `[cloud]
/// allow_writes`) gets it from the constructor; the editor and Git take
/// the config in `new` (their `config_changed` reports a reload and Git's
/// re-walks `[git] repos`, which a fresh tab must not do).
fn tab_slots(picker: Picker, dap: Arc<DapManager>) -> Vec<TabSlot> {
    let spec = |key, name, role| TabSpec { key, name, role };
    let mut slots: Vec<TabSlot> = Vec::new();
    // Notes also needs the picker for image attachments. Clone is cheap
    // — Picker is a capability snapshot, not a live protocol stream.
    #[cfg(feature = "tab-notes")]
    let notes_picker = picker.clone();
    slots.push(TabSlot::lazy(
        spec("files", "Explorer", TabRole::Explorer),
        Box::new(move |s: &Services, ctx: &SessionCtx, config: &Arc<Config>| {
            let mut files = ExplorerTab::new(picker, s.lsp.clone(), ctx.clone(), s.docs.clone())
                .with_store(s.kv.clone());
            files.config_changed(config);
            Box::new(files) as Box<dyn Tab>
        }),
    ));
    #[cfg(feature = "tab-http")]
    slots.push(TabSlot::lazy(
        spec("http", "HTTP", TabRole::Other),
        Box::new(|s: &Services, ctx: &SessionCtx, config: &Arc<Config>| {
            let http = HttpTab::new(s.kv.clone(), s.rt.clone(), ctx);
            #[cfg(feature = "tab-cloud")]
            let http = http.with_valkey(Arc::new(crate::valkey_reader::CloudValkeyReader::new(
                s.cloud.clone(),
                s.kv.clone(),
                s.rt.clone(),
                ctx.clone(),
            )));
            let mut http = http;
            http.config_changed(config);
            Box::new(http) as Box<dyn Tab>
        }),
    ));
    slots.push(TabSlot::lazy(
        spec("editor", "Editor", TabRole::Editor),
        Box::new(move |s: &Services, ctx: &SessionCtx, config: &Arc<Config>| {
            let mut editor = EditorTab::new(
                s.lsp.clone(),
                config.clone(),
                s.kv.clone(),
                Some(dap),
                ctx.clone(),
                s.docs.clone(),
            );
            // `<leader> w l`: the server's note of each session's workspace.
            editor.set_open_workspaces(s.open_workspaces.clone());
            // `kludge debug --set <s> --ended <app>`: the set this session
            // has open, and the launcher's notes for it.
            editor.set_debug_board(s.debug_sets.clone());
            // `<leader> t c`: a one-shot agent over the shared registry
            // (the Ask modal's path - never the chat lock).
            editor.set_agent(Arc::new(crate::agent_oneshot::RegistryAgent {
                registry: s.agents_registry.clone(),
                hub: s.hub.clone(),
                rt: s.rt.clone(),
                ctx: ctx.clone(),
            }));
            Box::new(editor) as Box<dyn Tab>
        }),
    ));
    slots.push(TabSlot::lazy(
        spec("git", "Git", TabRole::Git),
        Box::new(|s: &Services, ctx: &SessionCtx, config: &Arc<Config>| {
            Box::new(GitTab::new(s.rt.clone(), config.clone(), ctx.clone(), s.kv.clone()))
                as Box<dyn Tab>
        }),
    ));
    // Notes, with the DB browser as its second view (`1 Notes | 2 DB`)
    // when `tab-db` is on.
    #[cfg(feature = "tab-notes")]
    slots.push(TabSlot::lazy(
        spec("notes", "Notes", TabRole::Other),
        Box::new(move |s: &Services, ctx: &SessionCtx, config: &Arc<Config>| {
            let mut notes = NotesTab::new(
                s.kv.clone(),
                s.vec.clone(),
                s.embed.clone(),
                s.rt.clone(),
                notes_picker,
            )
            .with_session(ctx.clone())
            // Code links through the index's symbols, the graph's `uses`
            // edges, the repo hub notes.
            .with_index(s.index.clone());
            notes.config_changed(config);
            #[cfg(feature = "tab-db")]
            let notes = notes.with_db_view(Box::new(db_view(
                s.kv.clone(),
                s.index.clone(),
                s.rt.clone(),
            )));
            Box::new(notes) as Box<dyn Tab>
        }),
    ));
    // The config documents. The keymap / rules parsers live here in
    // core, so the tab gets the hub's validator and defaults.
    #[cfg(feature = "tab-settings")]
    slots.push(TabSlot::lazy(
        spec("settings", "Settings", TabRole::Other),
        Box::new(|s: &Services, ctx: &SessionCtx, _: &Arc<Config>| {
            Box::new(SettingsTab::new(
                s.kv.clone(),
                DocSchema {
                    validate: crate::config_hub::validate,
                    default_text: crate::config_hub::default_text,
                },
                ctx,
            )) as Box<dyn Tab>
        }),
    ));
    // Valkey / S3 / DynamoDB / Vault / Lambda. No I/O until it is in front.
    #[cfg(feature = "tab-cloud")]
    slots.push(TabSlot::lazy(
        spec("cloud", "Cloud", TabRole::Other),
        Box::new(|s: &Services, ctx: &SessionCtx, config: &Arc<Config>| {
            let mut cloud = CloudTab::new(s.kv.clone(), s.rt.clone(), ctx, s.cloud.clone());
            cloud.config_changed(config);
            Box::new(cloud) as Box<dyn Tab>
        }),
    ));
    slots
}

/// How often the server ticks its background passes on its own.
pub const BACKGROUND_TICK: Duration = Duration::from_secs(2);

/// Tick [`Services::background_tick`] every `every` on a
/// `kludge-bg-tick` thread for as long as `services` lives: the server's
/// background work must not wait for a session to attach. One `Weak`
/// upgrade and two locks a tick when nothing is due.
/// (Tests: the server itself goes through [`spawn_background_ticker_with`].)
#[cfg(test)]
pub fn spawn_background_ticker(services: &Arc<Services>, every: Duration) {
    spawn_background_ticker_with(services, every, None);
}

/// [`spawn_background_ticker`] that also runs `extra` on each tick, on
/// the same thread (the server's log retention: never a session's loop).
pub fn spawn_background_ticker_with(
    services: &Arc<Services>,
    every: Duration,
    mut extra: Option<Box<dyn FnMut(Instant) + Send>>,
) {
    let weak = Arc::downgrade(services);
    let _ = std::thread::Builder::new()
        .name("kludge-bg-tick".into())
        .spawn(move || {
            loop {
                std::thread::sleep(every);
                let Some(s) = weak.upgrade() else { return };
                let now = Instant::now();
                s.background_tick(now);
                drop(s);
                if let Some(f) = extra.as_mut() {
                    f(now);
                }
            }
        });
}

/// The memory rule's jobs over the server's shared structures (each holds
/// a `Weak`, so a job never keeps what it sweeps alive):
///
/// - `docs`: clean shared documents unused for 24 h (dirty ones never);
/// - `chat`: the transcript's size bound (older entries kept in the
///   store, never dropped unseen);
/// - `cloud` (with the Cloud tab): expired credentials, Vault tokens and
///   listings, idle Valkey connections - every few minutes;
/// - `oauth` (with the HTTP tab): token slots whose token expired.
pub(crate) fn register_sweeps(
    sweeper: &kludge_idle::Sweeper,
    docs: &kludge_buffer::shared::SharedDocs,
    chat: &Arc<Mutex<ChatPane>>,
    #[cfg(feature = "tab-cloud")] cloud: &Arc<kludge_tab_cloud::hub::CloudHub>,
) {
    #[cfg(any(feature = "tab-cloud", feature = "tab-http"))]
    use kludge_idle::SECRET_SWEEP_EVERY;
    use kludge_idle::SWEEP_EVERY;
    let weak = Arc::downgrade(docs);
    sweeper.register("docs", SWEEP_EVERY, move |_| {
        let docs = weak.upgrade()?;
        let mut d = docs.lock().unwrap_or_else(|e| e.into_inner());
        Some(d.sweep())
    });
    let weak = Arc::downgrade(chat);
    sweeper.register("chat", SWEEP_EVERY, move |_| {
        let chat = weak.upgrade()?;
        let mut c = chat.lock().unwrap_or_else(|e| e.into_inner());
        Some(c.sweep_idle())
    });
    #[cfg(feature = "tab-cloud")]
    {
        let weak = Arc::downgrade(cloud);
        sweeper.register("cloud", SECRET_SWEEP_EVERY, move |_| {
            Some(weak.upgrade()?.sweep_expired())
        });
    }
    #[cfg(feature = "tab-http")]
    sweeper.register("oauth", SECRET_SWEEP_EVERY, |_| {
        Some(kludge_tab_http::sweep_expired_tokens())
    });
}

/// The shared handles a session's search modal needs, with the
/// session's own `ctx` (agents run where *this* terminal is).
pub(crate) fn search_deps(s: &Services, ctx: SessionCtx) -> SearchDeps {
    SearchDeps {
        index: s.index.clone(),
        index_queue: s.index_queue.clone(),
        embed: s.embed.clone(),
        registry: s.agents_registry.clone(),
        config: s.config(),
        rt: s.rt.clone(),
        ctx,
    }
}

impl Services {
    /// Open the shared layers. The database handle and the (lazily
    /// loaded) embedding model live here, so exactly one of these
    /// exists per process.
    pub fn new(
        lsp: Arc<LspManager>,
        kv: Arc<dyn KvStore>,
        vec: Arc<dyn VectorStore>,
        rt: tokio::runtime::Handle,
        hub: Arc<ConfigHub>,
    ) -> color_eyre::Result<Self> {
        // Cheap for every backend: the bundled model is only
        // file-checked here and loads on the first embed.
        let embed = Arc::new(kludge_agents::embeddings::EmbeddingClient::new(
            hub.config().router.embeddings.clone(),
        ));
        Self::with_embed(lsp, kv, vec, rt, hub, embed)
    }

    /// The current shared config.
    pub fn config(&self) -> Arc<Config> {
        self.hub.config()
    }

    /// After an index run: the repo hub notes follow `kg/repos` (with the
    /// Notes tab built in). Returns how many notes were written. Embeds:
    /// call from a worker or a control thread, never a session's or under
    /// the chat lock.
    #[cfg(feature = "tab-notes")]
    pub fn after_index(&self) -> usize {
        crate::notes_cmd::materialise_hubs(
            self.kv.clone(),
            self.vec.clone(),
            self.embed.clone(),
            self.rt.clone(),
            &self.index,
        )
    }

    /// Re-read every config document from the store and swap the shared
    /// snapshot; the chat pane and every session follow on their next
    /// tick (they watch `hub.generation()`), tabs via
    /// `Tab::config_changed`. Store I/O: never call under the chat lock.
    pub fn reload_config(&self) -> Warnings {
        let w = self.hub.reload();
        self.sync_embedder();
        w
    }

    /// The server's background passes, one tick: the index's upgrade
    /// pass and git watch, then the re-embed check. Each is a lock when
    /// nothing is due and runs its work on its own worker. The server
    /// calls it from [`spawn_background_ticker`] (so a server with no
    /// session converts too) and every session's `poll_async` calls it.
    pub fn background_tick(&self, now: Instant) {
        let watch_git = self.config().coder.index.watch_git;
        self.index_upgrade.maybe_start(now, &self.index, watch_git);
        self.reembed.maybe_start(now, &self.reembed_deps);
        for s in self.sweeper.tick() {
            if s.released > 0 {
                eprintln!(
                    "kludge server: idle sweep: {} released {}",
                    s.name, s.released
                );
            }
        }
    }

    /// Swap the embedder's backend when the config's
    /// `[router.embeddings]` differs from the one it was built from (a
    /// file `stat` / an HTTP client build, never a model load). Every
    /// session's `sync_config` calls it too, so any reload path (a
    /// `ConfigPut`, a bundle import) reaches it; the first caller swaps,
    /// the rest find it current. Returns whether it swapped.
    pub fn sync_embedder(&self) -> bool {
        self.embed.reconfigure(&self.hub.config().router.embeddings)
    }

    /// Answer `retrieved` turns from `slot` (tests: a slot over a counting
    /// embedder, never the configured one).
    #[cfg(test)]
    pub(crate) fn use_help_slot(&mut self, slot: Arc<crate::help_corpus::HelpSlot>) {
        self.chat
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_help_slot(slot.clone());
        self.help = slot;
    }

    /// [`Services::new`] around an existing embedding client — tests
    /// inject a fake lazily-loaded model through this.
    pub fn with_embed(
        lsp: Arc<LspManager>,
        kv: Arc<dyn KvStore>,
        vec: Arc<dyn VectorStore>,
        rt: tokio::runtime::Handle,
        hub: Arc<ConfigHub>,
        embed: Arc<kludge_agents::embeddings::EmbeddingClient>,
    ) -> color_eyre::Result<Self> {
        let config = hub.config();
        let warnings = hub.warnings();
        // Popups fill with `[ui] overlay_background`; process-wide, like
        // the config it comes from.
        kludge_tab_api::overlay::set_background(kludge_tab_api::overlay::rgb(
            config.ui.overlay_rgb(),
        ));
        // Drop an idle in-process model again after
        // `[router.embeddings] idle_unload_minutes`; a no-op for the
        // HTTP backends, which hold no model.
        embed.spawn_idle_reaper(&rt, kludge_agents::embeddings::IDLE_REAPER_TICK);
        // `[router.local]` for `kind = "local"` agents: settings only - the
        // model loads on the first local turn (and follows reloads through
        // `ChatPane::sync_config`).
        crate::slm_cmd::configure_local(&config);
        // Stop a language server nobody has a file open in after
        // `[lsp] idle_shutdown_minutes`; the next open restarts it.
        lsp.set_idle_shutdown(config.lsp.idle_shutdown());
        lsp.spawn_idle_reaper(kludge_lsp::IDLE_REAPER_TICK);
        // The coder index is shared between the chat pane (which writes
        // it via !index and reads it for !search / !agent) and the DB
        // tab (read-only browser + vector search UI).
        let index = Arc::new(Index::new(
            kv.clone(),
            vec.clone(),
            kludge_agents::embeddings::KgEmbedder::shared(embed.clone(), rt.clone()),
            config.coder.index.clone(),
        ));
        index.set_search_exclude(&config.search.exclude);
        // After every index run (the upgrade pass, the git watch, the
        // CLI's `KgIndex`, `!index`): the Notes tab's repo hub notes
        // follow `kg/repos` (on the run's own worker: it embeds).
        #[cfg(feature = "tab-notes")]
        let on_run_done: crate::index_upgrade::RunHook =
            crate::notes_cmd::hub_hook(kv.clone(), vec.clone(), embed.clone(), rt.clone());
        #[cfg(not(feature = "tab-notes"))]
        let on_run_done: crate::index_upgrade::RunHook = Arc::new(|_: &Index| {});
        let index_queue =
            crate::index_queue::IndexQueue::for_index(index.clone(), Some(on_run_done.clone()));
        let watchers = crate::index_queue::RootWatchers::new(crate::index_queue::notify_starter(
            index.clone(),
            index_queue.clone(),
        ));
        let index_upgrade = Arc::new(crate::index_upgrade::IndexUpgrade::new(on_run_done));
        index_upgrade.set_queue(index_queue.clone());
        let reembed_deps = crate::reembed::Deps {
            kv: kv.clone(),
            vec: vec.clone(),
            embed: embed.clone(),
            index: index.clone(),
            upgrade: index_upgrade.clone(),
            rt: rt.clone(),
        };
        let sysmon = SysMonitor::spawn(&rt);
        let docs = kludge_buffer::new_shared_docs();

        let agents_registry = Arc::new(build_agent_registry());
        // Built here rather than per session so the transcript, the
        // agent sessions and the startup warnings exist exactly once.
        let mut chat = ChatPane::new(
            GOAL,
            hub.clone(),
            rt.clone(),
            kv.clone(),
            sysmon.clone(),
            index.clone(),
            embed.clone(),
            SessionCtx::from_process_env(),
            agents_registry.clone(),
        );
        chat.set_index_hook(index_upgrade.hook());
        chat.set_index_queue(index_queue.clone());
        let help = chat.help_slot();
        // `!why` reads note titles / bodies; `!design` saves decision
        // notes (both on their workers).
        chat.set_notes_vec(vec.clone());
        // The key search's table (`help/keys`) lives beside the notes.
        chat.set_keys_vec(vec.clone());
        #[cfg(feature = "tab-notes")]
        chat.set_note_writer(crate::notes_cmd::decision_writer(
            kv.clone(),
            vec.clone(),
            embed.clone(),
            rt.clone(),
        ));
        for w in &warnings.keymap {
            chat.push_startup_warning(format!("keymaps: {w}"));
        }
        if let Some(w) = &warnings.debug {
            chat.push_startup_warning(format!("debug: {w}"));
        }
        let chat = Arc::new(Mutex::new(chat));
        // No I/O and no thread: the pool connects on the first job.
        #[cfg(feature = "tab-cloud")]
        let cloud = kludge_tab_cloud::hub::CloudHub::new(kv.clone());
        let sweeper = Arc::new(kludge_idle::Sweeper::default());
        register_sweeps(
            &sweeper,
            &docs,
            &chat,
            #[cfg(feature = "tab-cloud")]
            &cloud,
        );

        Ok(Self {
            sweeper,
            #[cfg(feature = "tab-cloud")]
            cloud,
            kv,
            vec,
            rt,
            lsp,
            hub,
            index,
            embed,
            sysmon,
            docs,
            open_workspaces: Arc::new(kludge_tab_editor::OpenWorkspaces::default()),
            debug_sets: Arc::new(kludge_tab_editor::DebugSetBoard::default()),
            chat,
            agents_registry,
            tab_help: Mutex::new(HashMap::new()),
            help,
            update: Arc::new(crate::update_check::UpdateCheck::default()),
            index_upgrade,
            index_queue,
            watchers,
            reembed: Arc::new(crate::reembed::Reembed::default()),
            reembed_deps,
            store_desc: Mutex::new(None),
        })
    }
}

impl App {
    /// Build one session's view over the shared [`Services`].
    ///
    /// `picker` and `ctx` are the per-session bits: the image
    /// capabilities and launch directory of the terminal this session
    /// belongs to. Under the daemon they come from the attaching
    /// client, not from this process's environment.
    pub fn new_session(services: Arc<Services>, picker: Picker, ctx: SessionCtx) -> Self {
        // Config warnings, keymap warnings and the debug-config warning
        // are pushed onto the shared transcript once, by `Services::new`
        // — not here, or every attaching client would append another
        // copy of them to the same conversation.
        let hub = services.hub.clone();
        // Read the generation before the config so a reload landing in
        // between is caught by the first `sync_config`, not missed.
        let config_gen = hub.generation();
        let config = hub.config();
        let leader = Leader::new(config.editor.leader_char());
        let rt_handle = services.rt.clone();
        let (embed_client, sysmon) = (services.embed.clone(), services.sysmon.clone());
        let keymap = hub.keymap();

        // DAP manager — per session on purpose (see `Services`). The
        // parsed config it's built from is shared. No thread until a
        // launch.
        let dap = Arc::new(DapManager::new(services.rt.clone(), hub.debug()));

        // One slot per tab: its spec now, the tab on first use. Every
        // route to a tab goes by role or name, never by position, so any
        // order works, and a tab is built only when it is visited
        // (`ensure_built`).
        let mut tabs = order_tabs(tab_slots(picker, dap.clone()), &config.ui.tab_order());
        let profile_active = config.profiles.starting_profile().to_string();
        let mut roles: HashMap<TabRole, usize> = HashMap::new();
        for (i, slot) in tabs.iter().enumerate() {
            let r = slot.role();
            if r != TabRole::Other {
                roles.entry(r).or_insert(i);
            }
        }
        // The session starts on the first tab, so that is the one tab
        // built now. It learns the starting profile before the first key
        // (the HTTP tab loads its vars from it), as every later one does
        // at its build.
        if let Some(slot) = tabs.first_mut()
            && let Some(ctor) = slot.ctor.take()
        {
            let mut tab = ctor(&services, &ctx, &config);
            tab.profile_changed(&profile_active);
            slot.tab = Some(tab);
        }
        let chat = services.chat.clone();
        let chat_view = ChatView::new(ctx.clone(), hub.user_rules().as_ref());
        // A fresh session starts where its terminal was launched, not
        // where some other terminal last was.
        //
        // The old single-process build restored the last project from a
        // shared `session/v1` blob so relaunching came back where you
        // left off. Under the daemon that's wrong twice over: a new
        // terminal in repo B would open repo A's files (whichever
        // session quit last wrote the blob), and auto-opening a large
        // project on every new terminal kicks off an LSP spawn plus a
        // full coder-index walk — which is what melts the CPU on a big
        // work repo. "Come back where you left off" is now served by
        // the session outliving its client (`kludge --attach`), not by
        // replaying a blob into a fresh one.
        //
        // So: the editor starts empty and the explorer in `ctx.cwd()`
        // (seeded in their constructors). Open a file or `:wload` a
        // workspace to establish a project for *this* terminal.
        let active = 0;
        let search_deps = search_deps(&services, ctx.clone());

        let mut app = Self {
            tabs,
            active,
            roles,
            chat,
            chat_view,
            chat_focused: false,
            // Chat starts out of the way; `<leader> c` (or `\`) opens
            // it. The inline terminal is likewise hidden until asked
            // for, so a fresh session is all tab.
            chat_state: ChatState::Collapsed,
            terminal: None,
            terminal_state: TerminalState::Hidden,
            term_focused: false,
            quit: false,
            quit_confirm: false,
            quit_unsaved: Vec::new(),
            confirm_quit: config.ui.confirm_quit,
            tab_bar: config.ui.tab_bar,
            standalone: false,
            help: None,
            help_semantic: Arc::new(Mutex::new(crate::help::SemanticState::default())),
            pending_shell: false,
            sysmon,
            process_view: ProcessView::new(),
            process_open: false,
            process_watch: None,
            detached_since: None,
            shed_done: false,
            shed_after: config.editor.detached_shed(),
            sheds: 0,
            last_input: Instant::now(),
            idle_shed_done: false,
            idle_sheds: 0,
            keymap,
            palette: None,
            embed: embed_client,
            rt: rt_handle,
            leader,
            which_key: WhichKey::new(Duration::from_millis(
                config.editor.which_key_delay_ms,
            )),
            which_key_page: 0,
            which_key_width: std::cell::Cell::new(0),
            ctx,
            search: None,
            profile_picker: None,
            session_switch: None,
            session_op: None,
            started: Instant::now(),
            update_cfg: (config.ui.update_check, config.ui.update_remote.clone()),
            index_notice: None,
            search_session: SearchSession::default(),
            search_deps,
            draws: 0,
            services: services.clone(),
            dap,
            config_gen,
            profile_active,
            child_env_rx: None,
            // Never read: the first `poll_async` reads it.
            child_env_gen: u64::MAX,
            edit_session: false,
            exit_code: 0,
            watch_hold: services.watchers.hold(),
        };
        app.note_tab_help(0);
        app
    }

    /// Build tab `idx` if it isn't yet: run its constructor with the
    /// config current now and tell it this session's profile
    /// (`Tab::profile_changed`), as every tab learned at session start
    /// before tabs were lazy. Its help joins the chat's key reference.
    /// Every route that hands a tab work goes through here (`activate`,
    /// the role routes, `tab_mut`); the per-loop hooks (`poll`,
    /// `config_changed`, `profile_changed`, `shed_caches`, `checkpoint`)
    /// only ever see built tabs.
    pub(crate) fn ensure_built(&mut self, idx: usize) {
        let Some(slot) = self.tabs.get_mut(idx) else { return };
        let Some(ctor) = slot.ctor.take() else { return };
        let config = self.services.config();
        let mut tab = ctor(&self.services, &self.ctx, &config);
        tab.profile_changed(&self.profile_active);
        slot.tab = Some(tab);
        self.note_tab_help(idx);
    }

    /// Put tab `idx` in front without the `activate` side effects (Git's
    /// `follow_root`), building it first. Test hook.
    #[cfg(test)]
    pub(crate) fn set_active(&mut self, idx: usize) {
        self.ensure_built(idx);
        self.active = idx;
    }

    /// Tab `idx`, built first if need be.
    pub(crate) fn tab_mut(&mut self, idx: usize) -> &mut dyn Tab {
        self.ensure_built(idx);
        &mut *self.tabs[idx]
    }

    /// The `[ui] tabs` names of the tabs this session has built, in tab
    /// order (`kludge server status`).
    pub fn built_tabs(&self) -> Vec<String> {
        self.tabs
            .iter()
            .filter(|s| s.is_built())
            .map(|s| if s.key().is_empty() { s.name().to_string() } else { s.key().to_string() })
            .collect()
    }

    fn built_mut(&mut self) -> impl Iterator<Item = &mut (dyn Tab + 'static)> {
        self.tabs.iter_mut().filter_map(TabSlot::get_mut)
    }

    /// The first tab answering to `name` (its `[ui] tabs` name or its
    /// title, any case).
    fn tab_index(&self, name: &str) -> Option<usize> {
        self.tabs.iter().position(|s| s.answers_to(name))
    }

    /// Add built tab `idx`'s help to the server-wide reference the chat
    /// agent gets as its system prompt, and re-send the prompt when that
    /// added anything. The reference only grows (a tab's help is the same
    /// in every session), so sessions building different tabs never
    /// fight over it.
    fn note_tab_help(&mut self, idx: usize) {
        let mut known = self.services.tab_help.lock().unwrap_or_else(|e| e.into_inner());
        let mut added = false;
        if let Some(slot) = self.tabs.get(idx)
            && let Some(tab) = slot.get()
        {
            let title = slot.help_title().to_string();
            if !known.contains_key(&title) {
                let mut text = String::new();
                write_help_sections(&mut text, &tab.help_sections());
                known.insert(title, text);
                added = true;
            }
        }
        if !added && idx != 0 {
            return;
        }
        let titles: Vec<&str> = self.tabs.iter().map(TabSlot::help_title).collect();
        let text = Arc::new(build_help_text(&titles, &known));
        // The retrieved agents' corpus follows the live sections (a
        // map copy; the corpus is rebuilt on the next retrieved turn).
        self.services.help.set_live(&known);
        drop(known);
        self.chat
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_help_text(text);
    }

    /// Follow the shared config: when the hub's generation moved, re-read
    /// this session's config-derived state (leader, which-key delay, shed
    /// timer, keymap, search deps, launch configs, this view's rules) and
    /// hand the new config to every tab (`Tab::config_changed`). Returns
    /// this view's rules warnings when it changed anything, `None` when
    /// the generation was current.
    pub(crate) fn sync_config(&mut self) -> Option<Vec<String>> {
        let hub = self.services.hub.clone();
        let generation = hub.generation();
        if generation == self.config_gen {
            return None;
        }
        self.config_gen = generation;
        let cfg = hub.config();
        self.leader.set_key(cfg.editor.leader_char());
        self.which_key
            .set_delay(Duration::from_millis(cfg.editor.which_key_delay_ms));
        self.shed_after = cfg.editor.detached_shed();
        self.confirm_quit = cfg.ui.confirm_quit;
        self.tab_bar = cfg.ui.tab_bar;
        self.update_cfg = (cfg.ui.update_check, cfg.ui.update_remote.clone());
        self.keymap = hub.keymap();
        self.search_deps.config = cfg.clone();
        // `[search] exclude` also shapes the shared index's walk.
        self.services.index.set_search_exclude(&cfg.search.exclude);
        // `[router.embeddings]` changed: the shared embedder swaps (every
        // tab's next search uses the new one).
        self.services.sync_embedder();
        self.dap.set_config(hub.debug());
        let rule_warnings = self.chat_view.reload_rules(hub.user_rules().as_ref());
        // A tab not built yet gets the new config from its constructor.
        for tab in self.built_mut() {
            tab.config_changed(&cfg);
        }
        Some(rule_warnings)
    }

    /// Reload the shared config on this session's behalf (`!reload`, a
    /// tab's `TabAction::ConfigChanged`) and report it to the chat once.
    /// The store read runs here, never under the chat lock.
    pub(crate) fn reload_config_now(&mut self) {
        let warnings = self.services.reload_config();
        let rule_warnings = self.sync_config().unwrap_or_default();
        self.chat
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .report_reload(&warnings, &rule_warnings, &self.chat_view);
    }

    /// Open or close this session's `~` popup, and with it this
    /// session's hold on the shared sampler.
    pub(crate) fn set_process_open(&mut self, open: bool) {
        self.process_open = open;
        self.process_watch = open.then(|| self.sysmon.watch());
    }

    /// Per-tick attach bookkeeping: start / clear the detach clock, keep
    /// the sampler watch only while attached, and shed the render caches
    /// once the session has been detached for `[editor]
    /// detached_shed_minutes`. Returns whether it shed this call.
    pub(crate) fn tick_attach(&mut self, attached: bool, now: Instant) -> bool {
        let want_watch = attached && self.process_open;
        if want_watch != self.process_watch.is_some() {
            self.process_watch = want_watch.then(|| self.sysmon.watch());
        }
        if attached {
            // A client came back (a reattach, a session switch landing
            // here): the tab in front is brought forward again, so it
            // hears `activated` (Git re-reads a status that may have
            // moved while nobody watched).
            if self.detached_since.take().is_some() {
                // 8.15: every built tab hears it first (a debug set has
                // kept its debuggers attached meanwhile, K5).
                for tab in self.built_mut() {
                    tab.client_attached();
                }
                if let Some(tab) = self.tabs.get_mut(self.active).and_then(|s| s.get_mut()) {
                    tab.activated();
                }
            }
            self.shed_done = false;
            return false;
        }
        if self.detached_since.is_none() {
            // 8.15: the last client went (its pane closed): every built
            // tab hears it. A debug set keeps its debuggers (K5): the
            // session still polls while detached, so the program's end
            // frees its port.
            for tab in self.built_mut() {
                tab.client_detached();
            }
        }
        let since = *self.detached_since.get_or_insert(now);
        let due = !self.shed_done
            && self
                .shed_after
                .is_some_and(|after| now.saturating_duration_since(since) >= after);
        if due {
            self.shed_caches();
            self.shed_done = true;
        }
        due
    }

    /// The memory rule for a session: a day ([`kludge_idle::MAX_IDLE`])
    /// with no input - attached or detached - sheds once: every built
    /// tab's [`Tab::shed_caches`] then [`Tab::shed_idle`] (what comes
    /// back on next use: diff caches, memos, git state), the search
    /// modal. Text, unsaved work, cursors and open files stay; the
    /// session itself is never ended. The next input re-arms it.
    /// Returns whether it shed now.
    pub(crate) fn tick_idle(&mut self, now: Instant) -> bool {
        if self.idle_shed_done
            || now.saturating_duration_since(self.last_input) < kludge_idle::MAX_IDLE
        {
            return false;
        }
        self.shed_caches();
        for tab in self.built_mut() {
            tab.shed_idle();
        }
        self.idle_shed_done = true;
        self.idle_sheds += 1;
        true
    }

    /// An input event arrived (`handle_event`): the idle clock restarts.
    pub(crate) fn note_input(&mut self, now: Instant) {
        self.last_input = now;
        self.idle_shed_done = false;
    }

    /// The client's connection ended with nobody on this session (8.19.1;
    /// never a switch away): every built tab hears [`Tab::client_gone`].
    pub(crate) fn client_gone(&mut self) {
        for tab in self.built_mut() {
            tab.client_gone();
        }
    }

    /// Drop what a detached session can rebuild: every tab's render
    /// caches (`Tab::shed_caches`) and the search modal with its preview
    /// cache. The image `Picker` stays — it is a capability snapshot of a
    /// few bytes, and rebuilding it would need the client's tty.
    pub(crate) fn shed_caches(&mut self) {
        for tab in self.built_mut() {
            tab.shed_caches();
        }
        self.search = None;
        self.sheds += 1;
    }

    /// Open the workspace search modal over the active tab's workspace:
    /// its `search_root()`, else the repo root of this session's cwd —
    /// never the process cwd. `root` (`:grep --root <dir>`) overrides
    /// it, resolved like the `F6` form (`~`, relative to that root, `..`).
    pub(crate) fn open_search(
        &mut self,
        mode: SearchMode,
        query: Option<String>,
        root: Option<String>,
    ) {
        let mut base = self.tabs[self.active]
            .search_root()
            .unwrap_or_else(|| kludge_agents::coder::find_repo_root(self.ctx.cwd()));
        let mut notice = None;
        if let Some(r) = root {
            let home = crate::search::root::home_dir();
            match crate::search::root::resolve_root(&r, &base, home.as_deref()) {
                Ok(p) => {
                    self.search_session.remember(&base);
                    self.search_session.remember(&p);
                    base = p;
                }
                Err(e) => notice = Some(format!("--root: {e}")),
            }
        }
        let mut m = SearchModal::with_session(
            self.search_deps.clone(),
            base,
            mode,
            query,
            self.search_session.clone(),
        );
        m.notice = notice;
        self.search = Some(m);
    }

    /// Keys while the search modal is open. It owns every key — nothing
    /// reaches the shell or the tab underneath.
    fn handle_search_key(&mut self, key: crossterm::event::KeyEvent) {
        let Some(m) = self.search.as_mut() else { return };
        let outcome = m.handle_key(key);
        // Recent roots and the filter form outlive this open.
        if m.session != self.search_session {
            self.search_session = m.session.clone();
        }
        match outcome {
            SearchKeyOutcome::Consumed => {}
            SearchKeyOutcome::Close => self.search = None,
            SearchKeyOutcome::Open(t) => {
                self.search = None;
                self.open_at(t);
            }
            SearchKeyOutcome::Replace(spec) => {
                // The Editor applies it: open buffers as one undo step
                // each, unopened files written. Bring it forward so the
                // summary and the changed buffers are in view.
                self.search = None;
                if let Some(&idx) = self.roles.get(&TabRole::Editor) {
                    self.tab_mut(idx).apply_replace(&spec);
                    self.activate(idx);
                }
            }
            SearchKeyOutcome::SendToChat(c) => {
                // Per-session queue on the view — no chat lock, nothing
                // in the shared transcript until the user sends.
                self.search = None;
                self.chat_view.queue_attachment(Attachment::Text {
                    label: c.label,
                    body: c.body,
                });
                self.focus_chat();
            }
            SearchKeyOutcome::RunChat(cmd) => {
                // RAG's `w` / `d`: what `TabAction::RunChatCommand` does,
                // on this session's view.
                self.search = None;
                self.run_chat_command(&cmd);
            }
            SearchKeyOutcome::OpenNote(id) => {
                // A Vector note row: the Notes tab, that note shown (a
                // build without the tab does nothing).
                self.search = None;
                self.open_tab_at("notes", &kludge_kg::code_links::note_target(&id, 1));
            }
            SearchKeyOutcome::Help(title) => {
                // `F1`: the `?` modal over the search modal (it takes
                // keys first and draws on top), on the mode's section;
                // `Esc` there comes back to the search as it was.
                self.open_help();
                if let Some(h) = self.help.as_mut() {
                    h.select_category(title);
                }
            }
        }
    }

    /// Run a `!command` on this session's chat view, the chat brought
    /// into view (`TabAction::RunChatCommand`, the search modal's `w` /
    /// `d`).
    fn run_chat_command(&mut self, cmd: &str) {
        // Auto-expand chat so the user sees the resulting transcript
        // without having to hunt for it. `focus_chat` cycles to the
        // pre-collapsed state too, which is what we want when the chord
        // fires from elsewhere.
        self.focus_chat();
        self.chat
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .run_command_external(cmd, &mut self.chat_view);
    }

    /// Bring tab `idx` forward, building it on its first visit. Every tab
    /// switch goes through here, so a Git tab reached from anywhere
    /// follows the repo of the tab the user came from (`Tab::follow_root`
    /// with its `search_root()`), and every tab hears `Tab::activated`
    /// (Git refreshes its status: a file saved in the Editor shows).
    fn activate(&mut self, idx: usize) {
        if idx >= self.tabs.len() || idx == self.active {
            return;
        }
        self.ensure_built(idx);
        let prev = self.active;
        self.active = idx;
        if self.tabs[idx].role() == TabRole::Git
            && let Some(root) = self.tabs[prev].search_root()
        {
            self.tabs[idx].follow_root(&root);
        }
        self.tabs[idx].activated();
    }

    /// `TabAction::OpenAt`: open in the Editor tab (by role, so feature
    /// builds stay safe) at the position, and bring it forward.
    fn open_at(&mut self, t: OpenTarget) {
        if let Some(&idx) = self.roles.get(&TabRole::Editor) {
            self.tab_mut(idx).open_path_at(&t.path, t.line, t.col);
            self.activate(idx);
        }
    }

    /// `ClientMsg::OpenFiles` (`kludge <file>[:line[:col]] ...`): make this
    /// an edit session and open `targets` in the Editor (by role, built on
    /// the way), each at its position, brought forward. The Editor is told
    /// first, so opening them indexes nothing and touches no
    /// auto-workspace, then which files end the session when they close.
    pub(crate) fn open_files(&mut self, targets: Vec<kludge_ipc::OpenFileTarget>) {
        self.edit_session = true;
        let Some(&idx) = self.roles.get(&TabRole::Editor) else {
            return;
        };
        self.ensure_built(idx);
        let Some(ed) = self.tabs[idx]
            .get_mut()
            .and_then(|t| t.as_any_mut())
            .and_then(|a| a.downcast_mut::<EditorTab>())
        else {
            return;
        };
        ed.set_edit_session(true);
        for t in &targets {
            ed.open_path_at(&t.path, t.line, t.col);
        }
        ed.set_edit_set(targets.into_iter().map(|t| t.path).collect());
        self.activate(idx);
    }

    /// The code the client exits with once this session's loop has ended:
    /// 0, or what `TabAction::EndSession` carried (`:cq`: 1).
    pub fn exit_code(&self) -> i32 {
        self.exit_code
    }

    /// Walk the live state, build a [`Session`], and persist it.
    /// Called once on quit so the next launch's `App::new` sees the
    /// latest snapshot. Errors are swallowed inside `session::save`
    /// — a failed write shouldn't keep the user from quitting.
    fn checkpoint_session(&mut self) {
        // An edit session leaves nothing behind: no tab state, no
        // auto-workspace (the project's own must come back untouched).
        if self.edit_session {
            return;
        }
        // Per-session state a later session in the same place restores
        // (the HTTP tab's request strip). A tab never built has nothing
        // to save.
        for tab in self.built_mut() {
            tab.checkpoint();
        }
        // Flush the editor's current auto-workspace so `editor/workspaces`
        // reflects the latest buffer set + layout — that's what `:wload`
        // and a re-attach read back. The old cross-restart `session/v1`
        // blob is gone: under the daemon a session is restored by
        // staying alive and reattaching, not by replaying a blob into a
        // fresh one (see `new_session`).
        if let Some(&idx) = self.roles.get(&TabRole::Editor) {
            if let Some(ed) = self.tabs[idx]
                .get_mut()
                .and_then(|t| t.as_any_mut())
                .and_then(|a| a.downcast_mut::<EditorTab>())
            {
                ed.checkpoint();
            }
        }
    }

    /// Open the cross-app command palette. Rebuilds the entry list
    /// each time so any addon tab disabled at compile time is
    /// auto-excluded.
    fn open_palette(&mut self) {
        let tab_names: Vec<&str> = self.tabs.iter().map(|t| t.name()).collect();
        let mut entries = palette::build_entries(&tab_names, ChatPane::commands());
        // A tab with a profile of its own (HTTP's `{{KEY}}` one) gets its
        // pin entry while it is in front, right after the app one.
        if let Some(label) = self.tabs[self.active].profile_pin_label() {
            let at = entries
                .iter()
                .position(|e| matches!(e.kind, PaletteKind::App(Action::ProfilePick)))
                .map_or(0, |i| i + 1);
            entries.insert(
                at,
                palette::PaletteEntry {
                    label: format!("Set {label} profile..."),
                    hint: format!("pin a profile for the {label} tab only"),
                    kind: PaletteKind::PinProfile,
                },
            );
        }
        self.palette = Some(PaletteState::new(entries));
    }

    fn close_palette(&mut self) {
        self.palette = None;
    }

    /// Dispatch the selected palette entry. Always closes the
    /// palette first so any side-effect (like focus_chat) lands on a
    /// clean state.
    fn dispatch_palette(&mut self) {
        let Some(state) = self.palette.as_mut() else {
            return;
        };
        let Some(entry) = state.selected().cloned() else {
            return;
        };
        // Ending the session is the one entry that asks first: the
        // palette stays open and the next key answers.
        if matches!(entry.kind, PaletteKind::App(Action::EndSession)) {
            state.confirm_end = true;
            return;
        }
        self.close_palette();
        match entry.kind {
            PaletteKind::App(action) => self.dispatch_action(action),
            PaletteKind::Tab(idx) => {
                if idx < self.tabs.len() {
                    self.activate(idx);
                }
            }
            PaletteKind::PinProfile => {
                if let Some(label) = self.tabs[self.active].profile_pin_label() {
                    self.open_profile_picker(PickFor::Pin(label));
                }
            }
            PaletteKind::Chat(cmd) => {
                self.focus_chat();
                self.chat
                    .lock()
                    .unwrap()
                    .prefill_input(&format!("!{cmd} "), &mut self.chat_view);
            }
        }
    }

    /// Key handling while the palette is open. Type to filter, arrows
    /// (or PageUp/PageDown/Home/End) to navigate, Enter to dispatch,
    /// Esc to close.
    fn handle_palette_key(&mut self, key: crossterm::event::KeyEvent) {
        let Some(state) = self.palette.as_mut() else { return };
        if state.confirm_end {
            if state.confirm_key(key.code) == palette::ConfirmOutcome::Confirmed {
                self.close_palette();
                self.end_session();
            }
            return;
        }
        match key.code {
            KeyCode::Esc => self.close_palette(),
            KeyCode::Enter => self.dispatch_palette(),
            KeyCode::Down => state.move_cursor(1),
            KeyCode::Up => state.move_cursor(-1),
            KeyCode::PageDown => state.move_cursor(10),
            KeyCode::PageUp => state.move_cursor(-10),
            KeyCode::Home => state.jump_first(),
            KeyCode::End => state.jump_last(),
            // Every printable key types into the filter — including
            // `j`/`k`. There is no vim-style navigation here: an
            // empty-query special case swallowed the first letter of
            // `jump` and `keys`, which is exactly when you type it.
            // Arrows / PageUp / PageDown / Home / End move the cursor.
            KeyCode::Char(c) => {
                state.query.push(c);
                state.update_filter();
            }
            KeyCode::Backspace => {
                state.query.pop();
                state.update_filter();
            }
            _ => {}
        }
    }

    /// Advance async state once, independent of rendering: chat drains
    /// its channels, every built tab drains LSP / DAP / git / grep / HTTP
    /// results and adopts shared-document edits (`poll_tabs`), the search
    /// modal's workers report. This is what lets `run` skip the *draw*
    /// while still keeping state live (a token streaming in, another
    /// window's edit landing).
    /// Returns whether anything changed, i.e. a redraw is owed.
    pub(crate) fn poll_async(&mut self) -> bool {
        let chat_active = {
            let mut chat = self.chat.lock().unwrap_or_else(|e| e.into_inner());
            chat.tick(&mut self.chat_view);
            // This view's own workers (a `!search`, a turn preparing on
            // a model load) count too: their results land after the
            // settle window would otherwise have stopped the redraws.
            chat.has_activity()
                || self.chat_view.has_pending_work()
                || chat.index_news(&mut self.chat_view)
        };
        // `!reload` typed here: the store read happens now, off the lock.
        let reloaded = self.chat_view.take_reload_request();
        if reloaded {
            self.reload_config_now();
        }
        // `!ship --commit|--pr` typed here: the Git tab takes it.
        // (The only action chat posts; it needs no tty.)
        let shipped = match self.chat_view.take_tab_action() {
            Some(TabAction::ShipPipeline {
                files,
                through,
                run,
            }) => {
                self.ship_pipeline(&files, through, run);
                true
            }
            _ => false,
        };
        // Another session / the CLI reloaded: follow it. A new overlay
        // background is process-wide already; this repaints for it.
        let config_changed = self.sync_config().is_some() || reloaded;
        // The active profile's `env` part, for what this session spawns.
        self.poll_child_env();
        // Once a day per server, on a worker: is there a newer tag?
        let (enabled, remote) = &self.update_cfg;
        self.services.update.maybe_start(
            std::time::SystemTime::now(),
            *enabled,
            || {
                crate::update_check::remote_for(
                    remote,
                    crate::update_check::install_json_path().as_deref(),
                )
            },
            env!("CARGO_PKG_VERSION"),
        );
        // The index's upgrade pass and git watch (a check a minute, a
        // poll every 30 s) and the re-embed check (at start, when the
        // embedder swapped or became available, once a minute while it
        // waits), the runs on their workers. The server ticks them too,
        // with no session (`spawn_background_ticker`).
        let now = Instant::now();
        self.services.background_tick(now);
        // The save watcher follows this session's Editor project (a
        // compare when it did not move; an edit session watches nothing).
        let editor_root = if self.edit_session {
            None
        } else {
            self.roles
                .get(&TabRole::Editor)
                .and_then(|&i| self.tabs.get(i))
                .and_then(TabSlot::get)
                .and_then(|t| t.search_root())
        };
        self.watch_hold.set(editor_root);
        let index_notice = self
            .services
            .reembed
            .notice(now)
            .or_else(|| self.services.index_upgrade.notice(now));
        let notice_moved = index_notice != self.index_notice;
        self.index_notice = index_notice;
        let tab_active = self.poll_tabs();
        // The search modal's workers report here, never in render.
        let search_active = self.search.as_mut().is_some_and(|s| s.poll());
        let picker = self
            .profile_picker
            .as_mut()
            .is_some_and(|p| p.poll() || p.loading());
        chat_active
            || tab_active
            || search_active
            || config_changed
            || picker
            || shipped
            || notice_moved
    }

    /// Poll every built tab (`Tab::poll`), the one in front and the rest
    /// (unless a tab opts out: `Tab::polls_in_background`), so a debugger
    /// stop or an HTTP response merges while another tab is in front.
    /// Only the tab in front decides the redraw: an idle editor with a
    /// live debug session answers `true` every loop and must not keep
    /// another tab repainting. A background tab that wants the user posts
    /// a `TabAction`, which `perform_pending_actions` takes (and `run`
    /// stamps the redraw for).
    fn poll_tabs(&mut self) -> bool {
        let active = self.active;
        let mut front = false;
        for (i, slot) in self.tabs.iter_mut().enumerate() {
            let Some(tab) = slot.get_mut() else { continue };
            if i == active {
                front = tab.poll();
            } else if tab.polls_in_background() {
                tab.poll();
            }
        }
        front
    }

    /// Perform the pending `TabAction` of every built tab, one per tab:
    /// the tab in front first, then the others in tab order. A
    /// background tab's action is how it reaches the user (the editor's
    /// `ActivateTab("Editor")` on a breakpoint hit). Returns whether any
    /// action ran.
    pub(crate) fn perform_pending_actions(
        &mut self,
        fe: &mut dyn Frontend,
    ) -> std::io::Result<bool> {
        let active = self.active;
        let order: Vec<usize> = std::iter::once(active)
            .chain((0..self.tabs.len()).filter(|&i| i != active))
            .collect();
        let mut ran = false;
        for from in order {
            let Some(tab) = self.tabs.get_mut(from).and_then(TabSlot::get_mut) else {
                continue;
            };
            if let Some(action) = tab.take_pending_action() {
                ran = true;
                self.perform_action_from(from, action, fe)?;
            }
        }
        Ok(ran)
    }

    /// The session loop.
    ///
    /// Written against [`Frontend`] rather than a concrete terminal so
    /// standalone mode and a daemon-attached session run the exact same
    /// code — the only difference is where frames go and where
    /// tty-bound work runs.
    pub fn run(&mut self, fe: &mut dyn Frontend) -> std::io::Result<()> {
        fe.enter()?;
        // Only redraw when something changed, or changed recently. An
        // idle window then renders zero times a second instead of ten —
        // which, multiplied across several attached clients each holding
        // a syntax-highlighted buffer, is the difference between a quiet
        // machine and a pegged one. The settle window keeps painting for
        // a beat after activity so async results that land just after a
        // keystroke (LSP diagnostics, a completing turn) still appear.
        const SETTLE: Duration = Duration::from_millis(1500);
        let mut last_change = std::time::Instant::now();
        let mut last_draw = Instant::now();
        while !self.quit && !fe.finished() {
            self.tick_attach(fe.attached(), Instant::now());
            self.tick_idle(Instant::now());
            // 8.19.1: no client can come back on its own (its connection
            // ended, not a switch away): after `client_detached` above.
            if fe.take_client_gone() && !fe.attached() {
                self.client_gone();
            }
            if let Some(term) = self.terminal.as_mut() {
                let (output, exited) = term.pump();
                if output {
                    // Output is a change: a long-running command keeps
                    // painting past the settle window of the keystroke
                    // that started it.
                    last_change = std::time::Instant::now();
                }
                if exited {
                    self.terminal = None;
                    self.term_focused = false;
                }
            }
            if self.poll_async() {
                last_change = std::time::Instant::now();
            }

            // Draw when a repaint is owed (attach/resize), while the
            // system popup is animating, or within the settle window of
            // the last change. Otherwise the frame is identical to the
            // last one, so skip it.
            let owed = fe.redraw_requested();
            let dirty =
                owed || self.process_open || last_change.elapsed() < SETTLE;
            // A held key: when the next key is already waiting, this frame
            // is stale before it lands, so take the key first (vim's
            // typeahead) - but never go `MAX_DEFER` without a frame.
            // Each key is still handled, and its actions performed, one
            // loop at a time; only the draws between them are skipped.
            let defer = !owed && fe.input_pending() && last_draw.elapsed() < MAX_DEFER;
            if fe.attached() && dirty && !defer {
                fe.draw(self)?;
                last_draw = Instant::now();
            }

            // A pending chord is the only thing that ever wants a
            // wake-up sooner than the base poll: the sheet must open on
            // time even if the user never touches the keyboard again.
            let timeout = poll_timeout(
                Duration::from_millis(100),
                self.which_key.due(),
                Instant::now(),
            );
            if let Some(evt) = fe.next_event(timeout)? {
                self.handle_event(&evt);
                last_change = std::time::Instant::now();
                if std::mem::take(&mut self.pending_shell) {
                    fe.run_op(ClientOp::ShellSuspend {
                        shell: self.ctx.shell().to_string(),
                        cwd: self.ctx.cwd_buf(),
                        env: self.ctx.child_env(),
                    })?;
                }
            }
            // The clock opening the sheet is a visible change nobody
            // else reports, so it owns the settle window itself.
            if self.which_key.tick(Instant::now()) {
                last_change = std::time::Instant::now();
            }
            // Pending tab actions get drained every tick, NOT just
            // after a keystroke, and from every built tab, not just the
            // one in front. Some are queued async — most notably
            // `DapEvent::AdapterMissing` schedules a `SuspendAndRun` for
            // the installer, and a breakpoint hit while another tab is in
            // front posts `ActivateTab("Editor")`. If we only checked
            // inside the event branch, or only the tab in front, those
            // would wait for a keystroke or a tab switch.
            if self.perform_pending_actions(fe)? {
                // Handling an action changes state (and a suspend/fzf op
                // leaves the client's screen scribbled), so keep drawing.
                last_change = std::time::Instant::now();
            }
            // `kludge config edit` / `kludge --tab http --request <path>`
            // against a running server: the client asked for a tab by name
            // (and what it should open) right after attaching.
            if let Some((name, targets)) = fe.take_open_tab() {
                self.open_tab_with(&name, &targets);
                last_change = std::time::Instant::now();
            }
            // `kludge <file>`: the client asked for files right after
            // attaching, before any key; this is an edit session now.
            if let Some(targets) = fe.take_open_files() {
                self.open_files(targets);
                last_change = std::time::Instant::now();
            }
            // The session switcher reaches the server through the
            // frontend: its list, its requests, a refused switch.
            if self.service_session_switch(fe) {
                last_change = std::time::Instant::now();
            }
        }
        // What the session started that must not outlive it (the
        // editor's `issei launch`: apps stopped, `.env` restored) ends
        // first, waited for boundedly (8.19.1).
        for tab in self.built_mut() {
            tab.session_ending();
        }
        // Last-mile session checkpoint. Done after the loop exits so
        // any in-flight tab actions on the final tick have settled.
        // Errors are absorbed inside `checkpoint_session` — quitting
        // shouldn't be blocked by a stale-DB write.
        self.checkpoint_session();
        fe.leave()?;
        Ok(())
    }

    /// Open the session switcher; `run` fills its list from the frontend.
    pub(crate) fn open_session_switch(&mut self) {
        self.session_switch = Some(SessionSwitcher::open());
    }

    /// Between events: give the switcher the server's list when it wants
    /// one, hand the frontend a request, show a refused switch. Returns
    /// whether anything changed.
    pub(crate) fn service_session_switch(&mut self, fe: &mut dyn Frontend) -> bool {
        let mut changed = false;
        if let Some(op) = self.session_op.take() {
            let switching = matches!(
                op,
                crate::frontend::SessionOp::Switch(_) | crate::frontend::SessionOp::New { .. }
            );
            match fe.session_op(op) {
                // The client moves: this session carries on detached, the
                // switcher closed for when it comes back.
                Ok(_) if switching => self.session_switch = None,
                Ok(msg) => {
                    if let Some(sw) = self.session_switch.as_mut() {
                        sw.set_note(msg, true);
                    }
                }
                Err(e) => {
                    let sw = self.session_switch.get_or_insert_with(SessionSwitcher::open);
                    sw.set_note(e, false);
                }
            }
            changed = true;
        }
        if let Some(note) = fe.take_session_note() {
            let sw = self.session_switch.get_or_insert_with(SessionSwitcher::open);
            sw.set_note(note, false);
            sw.wants_list = true;
            changed = true;
        }
        if self.session_switch.as_ref().is_some_and(|s| s.wants_list) {
            let list = fe.sessions();
            let this = fe.session_id();
            // Standalone: this session is the one row.
            let row = kludge_ipc::SessionInfo {
                id: 1,
                cwd: self.ctx.cwd_buf(),
                active_tab: self.tabs[self.active].name().to_string(),
                attached: true,
                age_secs: self.started.elapsed().as_secs(),
                buffers: self.open_buffers() as u32,
                built_tabs: self.built_tabs(),
            };
            if let Some(sw) = self.session_switch.as_mut() {
                sw.set_list(list, this, || row);
            }
            changed = true;
        }
        changed
    }

    /// A key while the session switcher is up: it owns every key.
    fn handle_switch_key(&mut self, key: crossterm::event::KeyEvent) {
        let Some(sw) = self.session_switch.as_mut() else { return };
        // `?` / F1: the help over the switcher (its footer's tail), not
        // while `d` waits for its `y`.
        if sw.confirm_end.is_none() && overlay_help_key(key) {
            self.open_help();
            return;
        }
        match sw.handle_key(key, self.ctx.cwd(), self.ctx.shell()) {
            SwitchOutcome::Consumed => {}
            SwitchOutcome::Close => self.session_switch = None,
            SwitchOutcome::Op(op) => self.session_op = Some(op),
        }
    }

    /// Perform one `TabAction` the active tab posted. Test hook: the loop
    /// goes through `perform_pending_actions`.
    #[cfg(test)]
    pub(crate) fn perform_action(
        &mut self,
        action: TabAction,
        fe: &mut dyn Frontend,
    ) -> std::io::Result<()> {
        self.perform_action_from(self.active, action, fe)
    }

    /// Perform one `TabAction` tab `from` posted: a suspend's
    /// `after_resume` and an fzf pick go back to that tab.
    pub(crate) fn perform_action_from(
        &mut self,
        from: usize,
        action: TabAction,
        fe: &mut dyn Frontend,
    ) -> std::io::Result<()> {
        match action {
            TabAction::SuspendAndRun { program, args, cwd } => {
                let out = fe.run_op(ClientOp::SuspendAndRun {
                    program,
                    args,
                    cwd,
                    env: self.ctx.child_env(),
                })?;
                self.tab_mut(from).after_resume(out.success);
            }
            TabAction::FzfSelect {
                producer,
                fzf_args,
                cwd,
            } => {
                let out = fe.run_op(ClientOp::FzfSelect {
                    producer,
                    fzf_args,
                    cwd,
                })?;
                self.tab_mut(from).fzf_selected(out.stdout);
            }
            TabAction::OpenInEditorTab(path) => {
                if let Some(&idx) = self.roles.get(&TabRole::Editor) {
                    self.tab_mut(idx).open_path(&path);
                    self.activate(idx);
                }
            }
            TabAction::OpenHelp => {
                self.open_help();
            }
            TabAction::SwitchTab(idx) => {
                if idx < self.tabs.len() {
                    self.activate(idx);
                }
            }
            TabAction::CycleTab(delta) => {
                let n = self.tabs.len() as i32;
                if n > 0 {
                    let next = (self.active as i32 + delta).rem_euclid(n) as usize;
                    self.activate(next);
                }
            }
            TabAction::FocusChat => {
                self.focus_chat();
            }
            TabAction::CycleChat => {
                self.cycle_chat_state();
            }
            TabAction::CycleTerminal => {
                self.cycle_terminal_state();
            }
            // An edit session indexes nothing (the Editor posts none
            // there either).
            TabAction::IndexProject(_) if self.edit_session => {}
            TabAction::IndexProject(root) => {
                // Watched while a session's Editor works in it.
                self.services.watchers.mark_indexable(&root);
                self.chat.lock().unwrap_or_else(|e| e.into_inner()).start_background_index(root);
            }
            TabAction::OpenSearch { mode, query, root } => {
                self.open_search(mode, query, root);
            }
            TabAction::OpenAt { path, line, col } => {
                self.open_at(OpenTarget { path, line, col });
            }
            TabAction::ConfigChanged => {
                self.reload_config_now();
            }
            TabAction::SetProfile(name) => {
                self.set_profile(&name);
            }
            TabAction::OpenTabAt { name, target } => {
                self.open_tab_at(&name, &target);
            }
            TabAction::OpenProfilePicker => {
                self.open_profile_picker(PickFor::App);
            }
            TabAction::OpenSessionSwitcher => self.open_session_switch(),
            TabAction::RequestQuit => self.quit_chord(),
            TabAction::ActivateTab(name) => {
                self.activate_named(&name);
            }
            TabAction::AttachToChat(a) => {
                // Per-session queue on the view (as the Ask modal's F2):
                // no chat lock, nothing in the shared transcript yet.
                self.chat_view.queue_attachment(a);
                self.focus_chat();
            }
            TabAction::SendToTerminal(text) => {
                self.send_to_terminal(&text);
            }
            TabAction::OpenScratch { name, text, ext } => {
                if let Some(&idx) = self.roles.get(&TabRole::Editor) {
                    self.tab_mut(idx).open_scratch(&name, &text, &ext);
                    self.activate(idx);
                }
            }
            TabAction::ShipPipeline {
                files,
                through,
                run,
            } => self.ship_pipeline(&files, through, run),
            TabAction::RunChatCommand(cmd) => self.run_chat_command(&cmd),
            // The edit session's last file closed (or `:cq`): leave the
            // loop as `q` + `y` does; the client exits with `code`.
            TabAction::EndSession { code } => {
                self.exit_code = code;
                self.quit = true;
            }
        }
        Ok(())
    }

    /// Make `name` this session's profile, tell every tab
    /// (`Tab::profile_changed`) and re-read its `env` part for the
    /// session's children (`SessionCtx::child_env`). Other sessions keep
    /// theirs.
    pub(crate) fn set_profile(&mut self, name: &str) {
        // Profile names are case-insensitive: stored, shown and compared
        // lowercase.
        let name = kludge_storage::normalize_profile_name(name);
        self.profile_active = name.clone();
        // A tab not built yet learns it at its build.
        for tab in self.built_mut() {
            tab.profile_changed(&name);
        }
        self.refresh_child_env();
    }

    /// Open the profile picker for `purpose` (per session; the names are
    /// read off the session thread).
    pub(crate) fn open_profile_picker(&mut self, purpose: PickFor) {
        self.profile_picker = Some(ProfilePicker::open(
            self.services.kv.clone(),
            purpose,
            &self.profile_active,
        ));
    }

    /// A key while the profile picker is up: it owns every key.
    fn handle_picker_key(&mut self, key: crossterm::event::KeyEvent) {
        if self.profile_picker.is_some() && overlay_help_key(key) {
            // `?` / F1: the help over the picker (its footer's tail).
            self.open_help();
            return;
        }
        let Some(p) = self.profile_picker.as_mut() else {
            return;
        };
        match p.handle_key(key) {
            PickOutcome::Consumed => {}
            PickOutcome::Close => self.profile_picker = None,
            PickOutcome::Pick(name) => {
                let purpose = p.purpose;
                self.profile_picker = None;
                match purpose {
                    PickFor::App => self.set_profile(&name),
                    PickFor::Pin(_) => self.tabs[self.active].pin_profile(&name),
                }
            }
        }
    }

    /// `TabAction::ShipPipeline` (`!ship --commit|--pr`, the editor's
    /// `<leader> t p`): the Git tab (by role) comes forward and starts or
    /// reopens its pipeline.
    pub(crate) fn ship_pipeline(
        &mut self,
        files: &[std::path::PathBuf],
        through: kludge_tab_api::ShipThrough,
        run: bool,
    ) {
        if let Some(&idx) = self.roles.get(&TabRole::Git) {
            self.activate(idx);
            self.tab_mut(idx).ship_pipeline(files, through, run);
        }
    }

    /// `TabAction::OpenTabAt`: bring the tab called `name` forward (any
    /// case) and hand it `target`. A build without it does nothing.
    pub(crate) fn open_tab_at(&mut self, name: &str, target: &str) {
        if let Some(idx) = self.tab_index(name) {
            self.activate(idx);
            self.tab_mut(idx).open_target(target);
        }
    }

    /// `ClientMsg::OpenTab { name, targets }`: bring the tab called `name`
    /// forward (any case, built on the way) and hand it each target in
    /// order (`kludge --tab http --request <path> --profile <p>`: `pin:<p>`,
    /// `request:<path>`). A build without it does nothing.
    pub(crate) fn open_tab_with(&mut self, name: &str, targets: &[String]) {
        if let Some(idx) = self.tab_index(name) {
            self.activate(idx);
            for t in targets {
                self.tab_mut(idx).open_target(t);
            }
        }
    }

    /// Read the active profile's `env` part on its own thread (never on
    /// the session thread: it is a store read). One read at a time; the
    /// result lands in `poll_child_env`.
    fn refresh_child_env(&mut self) {
        if self.child_env_rx.is_some() {
            // In flight: `poll_child_env` sees the name or generation
            // moved when it lands and reads again.
            return;
        }
        self.child_env_gen = kludge_storage::env_generation();
        let store = kludge_storage::EnvStore::new(self.services.kv.clone());
        let name = self.profile_active.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let started = std::thread::Builder::new()
            .name("kludge-child-env".into())
            .spawn(move || {
                let r = store.load(&name).map(|p| p.map(|p| p.child_env()));
                let _ = tx.send((name, r));
            });
        if started.is_ok() {
            self.child_env_rx = Some(rx);
        }
    }

    /// Merge a finished child-env read, and start one when the profile
    /// store moved (another session, a tab, a CLI import). Cheap when
    /// idle: one atomic load. Returns whether the env changed.
    pub(crate) fn poll_child_env(&mut self) -> bool {
        let mut changed = false;
        if let Some(rx) = &self.child_env_rx {
            match rx.try_recv() {
                Ok((name, result)) => {
                    self.child_env_rx = None;
                    if name == self.profile_active {
                        match result {
                            Ok(env) => {
                                let env = env.unwrap_or_default();
                                changed = env != self.ctx.profile_env();
                                self.ctx.set_child_env(env);
                            }
                            Err(e) => eprintln!("kludge: profile `{name}` env: {e}"),
                        }
                    } else {
                        // Switched while reading: read the new one.
                        self.child_env_gen = u64::MAX;
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => return false,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.child_env_rx = None,
            }
        }
        if self.child_env_rx.is_none() && kludge_storage::env_generation() != self.child_env_gen {
            self.refresh_child_env();
        }
        changed
    }

    /// Bring the tab called `name` forward - its `[ui] tabs` name or its
    /// title, any case (`ClientMsg::OpenTab`, `<leader> <leader>
    /// <letter>`, the keymap's `tab.<name>`), building it on first use.
    /// An unknown name (a slim build without that tab) does nothing.
    pub(crate) fn activate_named(&mut self, name: &str) {
        if let Some(idx) = self.tab_index(name) {
            self.activate(idx);
        }
    }

    /// The tab currently in front, for the `kludge --list` summary.
    pub fn active_tab_name(&self) -> &str {
        self.tabs[self.active].name()
    }

    /// Document buffers open across every built tab, for `kludge --list`.
    pub fn open_buffers(&self) -> usize {
        self.tabs.iter().filter_map(TabSlot::get).map(|t| t.open_buffers()).sum()
    }

    pub(crate) fn render(&mut self, frame: &mut Frame) {
        self.draws += 1;
        let term_visible = self.terminal.is_some() && self.terminal_state != TerminalState::Hidden;
        let term_max = term_visible && self.terminal_state == TerminalState::Maximized;
        let chat_max = !term_max && self.chat_state == ChatState::Maximized;
        // The real terminal cursor: whatever has the keys places it
        // (`kludge_tab_api::place_cursor`), everything else draws with
        // it turned off. Overlays render last and own it while open.
        let overlay_open = self.search.is_some()
            || self.profile_picker.is_some()
            || self.session_switch.is_some()
            || self.help.is_some()
            || self.process_open
            || self.palette.is_some();
        let chat_keys = self.chat_focused && !overlay_open;
        let term_keys = self.term_focused && !overlay_open;
        let tab_keys = !self.chat_focused
            && !self.term_focused
            && !overlay_open
            && !self.which_key.visible()
            && !self.quit_confirm;

        // The shell's own row: the old tab bar on top with `[ui] tab_bar`,
        // else the status row at the very bottom.
        let (bar, main, status) = shell_rows(frame.area(), self.tab_bar);
        if let Some(bar) = bar {
            self.render_tab_bar(frame, bar);
        }
        if let Some(status) = status {
            self.render_status_row(frame, status);
        }

        if term_max || chat_max {
            if term_max {
                if let Some(t) = self.terminal.as_mut() {
                    kludge_tab_api::without_cursor(!term_keys, || {
                        t.render(frame, main, self.term_focused)
                    });
                }
            } else {
                kludge_tab_api::without_cursor(!chat_keys, || {
                    self.chat.lock().unwrap_or_else(|e| e.into_inner()).render(
                        frame,
                        main,
                        self.chat_focused,
                        self.leader.key(),
                        &mut self.chat_view,
                    )
                });
            }
            self.render_quit_confirm(frame, main);
            if let Some(m) = self.search.as_ref() {
                crate::search::render::render(m, frame);
            }
            if let Some(p) = self.profile_picker.as_ref() {
                p.render(frame, frame.area());
            }
            if let Some(sw) = self.session_switch.as_ref() {
                sw.render(frame, frame.area());
            }
            if let Some(help) = self.help.as_mut() {
                help.render(frame);
            }
            if self.process_open {
                self.process_view.render(frame, frame.area(), &self.sysmon);
            }
            if let Some(state) = self.palette.as_ref() {
                render_palette_overlay(frame, state);
            }
            return;
        }

        let bottom_h: u16 = if term_visible {
            16
        } else {
            match self.chat_state {
                // Collapsed chat takes no row: `i` / `<leader> c` bring
                // it back, and the `?` modal documents both.
                ChatState::Collapsed => 0,
                ChatState::Normal => self.chat.lock().unwrap_or_else(|e| e.into_inner()).height(),
                ChatState::Maximized => unreachable!(),
            }
        };
        // No hint bar: the key reference lives in the `?` modal, which
        // can hold far more than a row of chips ever could. The row is
        // given back to the tab.
        let chunks = Layout::vertical([Constraint::Fill(1), Constraint::Length(bottom_h)])
            .split(main);
        let (body, bottom) = (chunks[0], chunks[1]);

        kludge_tab_api::without_cursor(!tab_keys, || {
            self.tabs[self.active].render(frame, body)
        });
        if term_visible {
            if let Some(t) = self.terminal.as_mut() {
                kludge_tab_api::without_cursor(!term_keys, || {
                    t.render(frame, bottom, self.term_focused)
                });
            }
        } else if self.chat_state == ChatState::Collapsed {
            // Nothing to draw: the collapsed chat has no row.
        } else {
            kludge_tab_api::without_cursor(!chat_keys, || {
                self.chat.lock().unwrap_or_else(|e| e.into_inner()).render(
                    frame,
                    bottom,
                    self.chat_focused,
                    self.leader.key(),
                    &mut self.chat_view,
                )
            });
        }

        // Over the tab body, under the modals. The tab was rendered at
        // full size above and nothing relayouts — the sheet is painted
        // on top of a cleared strip.
        self.render_which_key(frame, body);
        self.render_quit_confirm(frame, body);

        if let Some(m) = self.search.as_ref() {
            crate::search::render::render(m, frame);
        }
        if let Some(p) = self.profile_picker.as_ref() {
            p.render(frame, frame.area());
        }
        if let Some(sw) = self.session_switch.as_ref() {
            sw.render(frame, frame.area());
        }
        if let Some(help) = self.help.as_mut() {
            help.render(frame);
        }
        if self.process_open {
            self.process_view.render(frame, frame.area(), &self.sysmon);
        }
        if let Some(state) = self.palette.as_ref() {
            render_palette_overlay(frame, state);
        }
    }

    /// The which-key sheet, when one is up: ONE line over the bottom row
    /// of `body` (the tab-body chunk) - the level's title, every key of
    /// the level as `key desc` (`+group` for a deeper level), paged with
    /// `... n/m` (`Right` / `Left`), `? keys` / `F1 keys` at the end. The
    /// tab and the profile are on the status row below it.
    fn render_which_key(&self, frame: &mut Frame, body: Rect) {
        if !self.which_key.visible() || body.height == 0 || body.width == 0 {
            return;
        }
        let Some(sheet) = self.which_key_sheet() else {
            return;
        };
        self.which_key_width.set(body.width);
        let rect = Rect {
            x: body.x,
            y: body.y + body.height - 1,
            width: body.width,
            height: 1,
        };
        kludge_tab_api::overlay::clear(frame, rect);
        frame.render_widget(
            Paragraph::new(which_key_line(
                &sheet,
                rect.width as usize,
                self.which_key_page,
            )),
            rect,
        );
    }

    /// `Right` / `Left` while the sheet is on screen and its line is
    /// paged: the next / previous page. Anything else, or a sheet of one
    /// page, is not the pager's (the key goes on as before).
    fn which_key_page_key(&mut self, key: &crossterm::event::KeyEvent) -> bool {
        if !self.which_key.visible() || !key.modifiers.is_empty() {
            return false;
        }
        let forward = match key.code {
            c if c == kludge_tab_api::PAGE_NEXT => true,
            c if c == kludge_tab_api::PAGE_PREV => false,
            _ => return false,
        };
        let Some(sheet) = self.which_key_sheet() else {
            return false;
        };
        let pages = kludge_tab_api::sheet_pages(&sheet, self.which_key_width.get() as usize);
        if pages < 2 {
            return false;
        }
        let page = self.which_key_page % pages;
        self.which_key_page = if forward {
            (page + 1) % pages
        } else {
            (page + pages - 1) % pages
        };
        true
    }

    /// `Backspace` while the active tab's own level is pending (the
    /// shell's leader is not): the tab goes back one level
    /// (`Tab::which_key_back`; the editor's leader groups). A tab that
    /// says no gets the key as before.
    fn which_key_back_key(&mut self, key: &crossterm::event::KeyEvent) -> bool {
        if key.code != kludge_tab_api::BACK_KEY
            || !key.modifiers.is_empty()
            || self.leader.is_pending()
            || self.tabs[self.active].which_key().is_none()
        {
            return false;
        }
        self.tabs[self.active].which_key_back()
    }

    /// The quit confirm, when armed: one cleared row at the bottom of
    /// `body` (the tab body, or the maximized chat / terminal).
    fn render_quit_confirm(&self, frame: &mut Frame, body: Rect) {
        if !self.quit_confirm || body.height == 0 || body.width == 0 {
            return;
        }
        let rect = Rect {
            x: body.x,
            y: body.y + body.height - 1,
            width: body.width,
            height: 1,
        };
        kludge_tab_api::overlay::clear(frame, rect);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                format!(" {} ", quit_prompt(self.standalone, &self.quit_unsaved)),
                Style::default().fg(Color::LightRed).bold(),
            ))),
            rect,
        );
    }

    /// The level the sheet would *show* right now, or `None`. Modals
    /// win: a sheet under the help overlay would just be noise the user
    /// can't act on.
    fn which_key_sheet(&self) -> Option<WhichKeySheet> {
        if self.help.is_some()
            || self.palette.is_some()
            || self.process_open
            || self.search.is_some()
            || self.profile_picker.is_some()
            || self.session_switch.is_some()
        {
            return None;
        }
        self.which_key_pending()
    }

    /// The level that is actually pending, whether or not a modal is
    /// covering it. This, not [`App::which_key_sheet`], is what the
    /// clock transitions on: opening the palette *hides* a pinned sheet,
    /// it does not resolve the chord underneath, and treating it as a
    /// resolution meant `keys` from the palette re-pinned instead of
    /// closing (the palette's own open had already dropped the pin).
    fn which_key_pending(&self) -> Option<WhichKeySheet> {
        if let Some(mut sheet) = self.leader.sheet() {
            // The tab group lists only the tabs this build has.
            if self.leader.tabs_pending() {
                let third = kludge_tab_api::leader_label(self.leader.key());
                sheet.entries.retain(|e| {
                    // The third leader (the session switcher) and `q`
                    // (quit) stay.
                    e.key == third
                        || kludge_tab_api::TAB_GROUP_EXTRA
                            .iter()
                            .any(|(k, _)| *k == e.key)
                        || kludge_tab_api::TAB_LEADER_TREE
                            .iter()
                            .find(|(k, _)| *k == e.key)
                            .is_some_and(|(_, name)| self.tab_index(name).is_some())
                });
            } else {
                // The tab's own `<leader>` chords (Notes: `d` daily note).
                let rows = self.tabs[self.active].leader_rows();
                if !rows.is_empty() {
                    sheet.entries.extend(which_key_rows(&rows, &[], &[]));
                }
            }
            return Some(sheet);
        }
        self.tabs[self.active].which_key()
    }

    /// `keys` (palette / `which_key.pin`): pin the current level's sheet,
    /// or the `<leader>` sheet when nothing is pending. Pressing it again
    /// while pinned closes it.
    fn toggle_which_key(&mut self) {
        match pin_target(
            self.which_key.pinned(),
            self.which_key_pending().is_some(),
            self.tabs[self.active].captures_input() && !self.tabs[self.active].allows_leader(),
        ) {
            PinTarget::Unpin => {
                self.which_key.clear();
                self.leader.cancel();
                self.tabs[self.active].which_key_pin(false);
                return;
            }
            PinTarget::Tab => {
                // The tab captures input and owns its prefix, so the
                // shell's leader never sees its keys and could not
                // resolve. Ask the tab to arm its own prefix; if it
                // won't (mid-command, a picker up), show nothing.
                if !self.tabs[self.active].which_key_pin(true) {
                    return;
                }
            }
            PinTarget::Shell => {
                // Nothing pending — arm the shell's own top level so there
                // is something to show.
                self.leader.arm_synthetic();
            }
            PinTarget::Nothing => {}
        }
        self.which_key.pin();
    }

    fn global_help(&self) -> Vec<HelpSection> {
        global_help_sections()
    }

    /// The bottom status row (`[ui] tab_bar = false`, the default): the
    /// help hint (`<leader> ? keys`) left, `profile:<name>` and the tab in
    /// front (`N name`, its digit) right. The profile is a name, never a
    /// value; a tab may add to it (the HTTP tab's `http:<name>` while its
    /// `{{KEY}}` profile differs). The tab's own status line stays the
    /// tab's - this row is the shell's.
    fn render_status_row(&self, frame: &mut Frame, area: Rect) {
        let (hint, profile, tab) = status_row_text(
            self.leader.key(),
            &self.profile_label(),
            self.active + 1,
            self.tabs[self.active].name(),
        );
        // A newer release (the daily update check) takes the hint's place
        // until dismissed (palette: "Dismiss update notice"); else the
        // index's upgrade / re-index line (the one `poll_async` read).
        let notice = self
            .services
            .update
            .notice()
            .or_else(|| self.index_notice.clone());
        let left = match &notice {
            Some(n) => format!(" {n}"),
            None => hint,
        };
        let right_w = (profile.chars().count() + tab.chars().count()) as u16;
        let chunks =
            Layout::horizontal([Constraint::Fill(1), Constraint::Length(right_w.min(area.width))])
                .split(area);
        if chunks[0].width > 0 {
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    fit(&left, chunks[0].width as usize),
                    Style::default().fg(if notice.is_some() {
                        Color::LightYellow
                    } else {
                        Color::DarkGray
                    }),
                ))),
                chunks[0],
            );
        }
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(profile, Style::default().fg(Color::LightYellow)),
                Span::styled(
                    tab,
                    Style::default()
                        .add_modifier(Modifier::BOLD)
                        .fg(Color::Black)
                        .bg(Color::LightMagenta),
                ),
            ])),
            chunks[1],
        );
    }

    /// The old top bar (`[ui] tab_bar = true`).
    fn render_tab_bar(&self, frame: &mut Frame, area: Rect) {
        let titles: Vec<Line> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(i, t)| Line::from(format!(" {} {} ", i + 1, t.name())))
            .collect();
        // Reserve space on the right for the session's environment
        // profile and the wordmark sigil when the terminal is wide
        // enough; otherwise let the tabs take it all.
        let env = format!(" {} ", self.profile_label());
        let env_w = env.chars().count() as u16;
        let mark_w = WORDMARK.chars().count() as u16 + 1;
        // The tabs' own width (`Tabs` pads each title by one a side and
        // puts a one-cell divider between them): the wordmark yields
        // when all of them wouldn't fit beside it (eight tabs at 120
        // columns), the profile stays.
        let tabs_w: u16 = self
            .tabs
            .iter()
            .enumerate()
            .map(|(i, t)| format!(" {} {} ", i + 1, t.name()).chars().count() as u16 + 2)
            .sum::<u16>()
            + self.tabs.len().saturating_sub(1) as u16;
        let (tabs_area, env_area, mark_area) =
            if area.width > env_w + mark_w + 20 && area.width >= tabs_w + env_w + mark_w {
                let chunks = Layout::horizontal([
                    Constraint::Fill(1),
                    Constraint::Length(env_w),
                    Constraint::Length(mark_w),
                ])
                .split(area);
                (chunks[0], Some(chunks[1]), Some(chunks[2]))
            } else if area.width > env_w + 20 {
                let chunks = Layout::horizontal([Constraint::Fill(1), Constraint::Length(env_w)])
                    .split(area);
                (chunks[0], Some(chunks[1]), None)
            } else {
                (area, None, None)
            };
        let tabs = Tabs::new(titles)
            .select(self.active)
            .block(Block::new())
            .style(Style::default().fg(Color::DarkGray))
            .highlight_style(
                Style::default()
                    .add_modifier(Modifier::BOLD)
                    .fg(Color::Black)
                    .bg(Color::LightMagenta),
            );
        frame.render_widget(tabs, tabs_area);
        if let Some(env_area) = env_area {
            frame.render_widget(
                Paragraph::new(Line::from(env).style(Style::default().fg(Color::LightYellow))),
                env_area,
            );
        }
        if let Some(mark_area) = mark_area {
            frame.render_widget(
                Paragraph::new(Line::from(WORDMARK).style(Style::default().fg(Color::DarkGray))),
                mark_area,
            );
        }
    }

    /// Key dispatch, wrapped in the which-key level check.
    ///
    /// The robust pattern from the spec: read the pending level before
    /// the key, run the real handler, read it after, and let
    /// [`wk_transition`] decide what happens to the clock. Doing it here
    /// keeps one clock and one wake-up for both chord owners — the
    /// shell's own `leader_pending` and whatever the active tab reports.
    fn handle_event(&mut self, evt: &Event) {
        self.note_input(Instant::now());
        self.normalize_focus();
        let before = self.which_key_pending().map(|s| s.level);
        self.handle_event_inner(evt);
        self.normalize_focus();
        let after = self.which_key_pending();
        if before.as_deref() != after.as_ref().map(|s| s.level.as_str()) {
            // A new level (or none) starts on its first page.
            self.which_key_page = 0;
        }
        match wk_transition(before.as_deref(), after.as_ref()) {
            WkOp::Clear => self.which_key.clear(),
            WkOp::Arm => self.which_key.arm(Instant::now()),
            WkOp::Pin => self.which_key.pin(),
            WkOp::Keep => {}
        }
    }

    fn handle_event_inner(&mut self, evt: &Event) {
        if let Event::Paste(text) = evt {
            return self.handle_paste(evt, text);
        }
        let Event::Key(key) = evt else { return };
        if !key.is_press() {
            return;
        }

        // The quit confirm answers the very next key, whatever it is: `y`
        // or a second `q` quits, anything else stays and is dropped (a
        // stray `q` then `j` must not also move the cursor).
        if self.quit_confirm {
            self.quit_confirm = false;
            if quit_confirmed(key) {
                self.quit = true;
            }
            return;
        }

        if self.process_open {
            match self.process_view.handle_event(evt, &self.sysmon) {
                ProcessOutcome::Continue => {}
                ProcessOutcome::Close => self.set_process_open(false),
            }
            return;
        }

        if self.help.is_some() {
            self.handle_help_key(*key);
            return;
        }

        if self.palette.is_some() {
            self.handle_palette_key(*key);
            return;
        }

        // The search modal owns every key while open — `q`, digits,
        // F-keys and the leader included.
        if self.search.is_some() {
            self.handle_search_key(*key);
            return;
        }

        // The profile picker owns every key while open, too.
        if self.profile_picker.is_some() {
            self.handle_picker_key(*key);
            return;
        }

        // So does the session switcher.
        if self.session_switch.is_some() {
            self.handle_switch_key(*key);
            return;
        }

        if self.term_focused {
            // Esc is the single-key escape hatch: hide the terminal
            // entirely and return focus to whatever tab/chat the user
            // came from. The earlier "Esc un-focuses, ` cycles" model
            // was undiscoverable (` while focused gets typed into the
            // shell, not consumed by the toggle) and stranded users
            // in an un-focused-visible state with no clear exit.
            if matches!(key.code, KeyCode::Esc) {
                self.terminal_state = TerminalState::Hidden;
                self.term_focused = false;
                return;
            }
            if let Some(term) = self.terminal.as_mut() {
                term.handle_event(evt);
            }
            return;
        }

        if self.chat_focused {
            if matches!(key.code, KeyCode::Esc) {
                self.chat_focused = false;
                return;
            }
            let active = self.active;
            let tabs = &self.tabs;
            self.chat.lock().unwrap_or_else(|e| e.into_inner()).handle_event(
                evt,
                || tabs[active].chat_context(),
                &mut self.chat_view,
            );
            return;
        }

        // A pending chord's own keys, ahead of every chord owner: `Right`
        // / `Left` page the sheet on screen, `Backspace` takes a tab's
        // level back one (the shell's leader does it in `Leader::feed`).
        // Neither is a chord at any level of any tree.
        if self.which_key_page_key(key) || self.which_key_back_key(key) {
            return;
        }

        // Built-ins that work from anywhere, input-capturing tabs
        // included: F-keys only. A bare `?` is typed, not dispatched, in
        // an editor buffer or an HTTP field, so the help and palette
        // need a key that survives a text input — and Alt belongs to
        // the window manager (AeroSpace), Ctrl to zellij. The table is
        // [`GLOBAL_KEYS`]; checked ahead of the user keymap, like every
        // other built-in.
        if let Some(g) = global_key(key.code, key.modifiers) {
            match g {
                GlobalKey::Help => self.open_help(),
                GlobalKey::Search => self.open_search(SearchMode::Files, None, None),
                GlobalKey::Palette => self.open_palette(),
            }
            return;
        }

        // Let user-keymap globals fire even when the active tab
        // captures input — but only for keys that text editors
        // don't eat (F-keys, Ctrl/Alt chords). Plain letters /
        // digits are reserved for the tab's own dispatch even if
        // the user mapped them, so a remap of `a → help` doesn't
        // break typing inside an editor buffer. (Ctrl/Alt here are the
        // *user's* own bindings — kludge ships none.)
        let captures = self.tabs[self.active].captures_input();
        if captures {
            let is_safe_global = matches!(key.code, KeyCode::F(_))
                || key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
            if is_safe_global {
                if let Some(action) = self.keymap.lookup_global(key) {
                    self.dispatch_action(action);
                    return;
                }
            }
            // The tab has the keys for its own text (a field, a form, a
            // vim buffer) or owns the leader itself (the editor).
            if !self.tabs[self.active].allows_leader() {
                self.tabs[self.active].handle_event(evt);
                return;
            }
        }

        // The global leader chords (`kludge_tab_api::leader`, default
        // Space): on tabs that don't capture input, and on those that do
        // but have nothing being typed (`Tab::allows_leader`). Inside an
        // editor buffer the editor owns `<leader>` in normal mode and
        // posts a `TabAction` for the same chords.
        //
        // The leader is speculative: pressing it arms the pending state
        // and the next key decides. A chord key acts; `Esc` cancels; any
        // other key means the leader was not a chord prefix, so it is
        // replayed to the tab and then the key goes to the tab - only
        // the tab, as the sheet's footer says ("other key goes to the
        // tab"), never the shell's plain built-ins below. A mistyped
        // chord must not leave kludge: `Space !` used to suspend to
        // `$SHELL`, where no `Esc` reaches kludge, and `Space q` asked to
        // quit (`escape_tests`). No tab binds a bare Space,
        // so the replayed leader is invisible today. A sheet pinned by
        // `keys` (a synthetic leader, nothing typed to replay) hands a
        // non-chord key to the tab the same way.
        let synthetic = self.leader.is_synthetic();
        match self.leader.feed(key) {
            LeaderOutcome::Consumed => return,
            LeaderOutcome::Global(chord) => {
                self.run_global_chord(chord);
                return;
            }
            LeaderOutcome::Replay(leader, _) => {
                self.tabs[self.active].handle_event(&Event::Key(leader));
                self.tabs[self.active].handle_event(evt);
                return;
            }
            LeaderOutcome::Pass if synthetic => {
                self.tabs[self.active].handle_event(evt);
                return;
            }
            LeaderOutcome::Pass => {}
        }
        // A capturing tab gets every other key itself: the shell's plain
        // built-ins (`q`, digits, `Tab`) are for tabs that don't capture.
        if captures {
            self.tabs[self.active].handle_event(evt);
            return;
        }

        // The plain-key built-ins below are *plain*: with Ctrl or Alt
        // held they are not kludge's (AeroSpace / zellij own those), so
        // a modified key goes to the user keymap and then the tab.
        let modified = key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        match key.code {
            _ if modified => self.keymap_or_tab(key, evt),
            // A tab can take a plain `?` (Cloud's Valkey value search);
            // F1 / `<leader> ?` still open help.
            KeyCode::Char('?') if self.tabs[self.active].claims_help_key() => {
                self.tabs[self.active].handle_event(evt)
            }
            KeyCode::Char('?') => self.open_help(),
            KeyCode::Char('~') => self.set_process_open(true),
            KeyCode::Char('q') => self.request_quit(),
            KeyCode::Char('i') => self.focus_chat(),
            KeyCode::Char('\\') => self.cycle_chat_state(),
            KeyCode::Char('`') => self.cycle_terminal_state(),
            KeyCode::Char('!') => self.pending_shell = true,
            // A tab can take plain Tab / S-Tab for its own sub-tabs (the
            // HTTP request / response panes); `<leader> N` still switches.
            KeyCode::Tab | KeyCode::BackTab if self.tabs[self.active].claims_tab_key() => {
                self.tabs[self.active].handle_event(evt)
            }
            KeyCode::Tab => self.activate((self.active + 1) % self.tabs.len()),
            KeyCode::BackTab => {
                self.activate((self.active + self.tabs.len() - 1) % self.tabs.len())
            }
            // A tab can take plain digits for its own views (Cloud's
            // `1`..`3`); `<leader> N` still jumps.
            KeyCode::Char(c @ '1'..='9') if self.tabs[self.active].claims_digit_key(c) => {
                self.tabs[self.active].handle_event(evt)
            }
            KeyCode::Char(c @ '1'..='9') => {
                let idx = (c as usize) - ('1' as usize);
                if idx < self.tabs.len() {
                    self.activate(idx);
                }
            }
            _ => self.keymap_or_tab(key, evt),
        }
    }

    /// A terminal paste (`Event::Paste`: the client enables bracketed
    /// paste). It goes to whatever has the keys — the same precedence as
    /// [`App::handle_event_inner`] — and never to a built-in: a paste is
    /// text, not a binding. The tab gets it whether or not it captures
    /// input; each input decides what a paste means to it.
    fn handle_paste(&mut self, evt: &Event, text: &str) {
        // A paste answers the quit confirm like any other non-`y` key:
        // it stays, and the text goes nowhere.
        if std::mem::take(&mut self.quit_confirm) {
            return;
        }
        if self.process_open {
            self.process_view.paste(text);
            return;
        }
        if let Some(help) = self.help.as_mut() {
            help.paste_query(text);
            return;
        }
        if let Some(state) = self.palette.as_mut() {
            if !state.confirm_end {
                state.query.push_str(&kludge_tab_api::paste_line(text));
                state.update_filter();
            }
            return;
        }
        if let Some(search) = self.search.as_mut() {
            search.paste(text);
            return;
        }
        // The profile picker and the session switcher have no text input.
        if self.profile_picker.is_some() || self.session_switch.is_some() {
            return;
        }
        if self.term_focused {
            if let Some(term) = self.terminal.as_mut() {
                term.handle_event(evt);
            }
            return;
        }
        if self.chat_focused {
            let active = self.active;
            let tabs = &self.tabs;
            self.chat
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .handle_event(evt, || tabs[active].chat_context(), &mut self.chat_view);
            return;
        }
        // A pending leader was the tab's own key after all, as with any
        // non-chord key.
        if let Some(leader) = self.leader.take() {
            self.tabs[self.active].handle_event(&Event::Key(leader));
        }
        self.tabs[self.active].handle_event(evt);
    }

    /// No built-in matched. Try the user keymap (additive only —
    /// built-ins always run first). Anything still unhandled goes to the
    /// active tab.
    fn keymap_or_tab(&mut self, key: &crossterm::event::KeyEvent, evt: &Event) {
        if let Some(action) = self.keymap.lookup_global(key) {
            self.dispatch_action(action);
        } else {
            self.tabs[self.active].handle_event(evt);
        }
    }

    /// Open the `?` modal, built fresh so it reflects the active tab. Its
    /// title names the tab and this session's profile (what the tab bar
    /// used to show).
    fn open_help(&mut self) {
        let mut help = HelpState::new(
            self.here_help(),
            crate::global_help::type_section(),
            self.global_help(),
            self.tabs[self.active].help_sections(),
            self.tabs[self.active].name(),
            self.tabs[self.active].hints(),
            Some(self.embed.clone()),
            Some(self.rt.clone()),
            self.help_semantic.clone(),
        );
        help.context = self.where_label();
        self.help = Some(help);
    }

    /// The `?` modal's Here section: the keys of whatever has them now -
    /// an overlay's table ([`crate::global_help`], the search modal's
    /// mode), the focused chat input or terminal, else the active tab's.
    fn here_help(&self) -> HelpSection {
        use crate::global_help as g;
        if let Some(s) = self.search.as_ref() {
            return crate::search::help_table(s.mode).here_section();
        }
        let table = if self.session_switch.is_some() {
            &g::SWITCHER
        } else if self.profile_picker.is_some() {
            &g::PROFILE_PICKER
        } else if self.palette.is_some() {
            &g::PALETTE
        } else if self.process_open {
            &g::PROCESS
        } else if self.term_focused {
            &g::TERMINAL
        } else if self.chat_focused {
            &g::CHAT_INPUT
        } else {
            return self.tabs[self.active].help_here();
        };
        table.here_section()
    }

    /// `<tab> | profile:<name>` (plus a tab's own note, `http:<name>`):
    /// the active tab and this session's profile, for the status row, the
    /// which-key sheet and the `?` modal's titles.
    fn where_label(&self) -> String {
        format!("{} | {}", self.tabs[self.active].name(), self.profile_label())
    }

    /// `profile:<name>` and every built tab's `Tab::profile_note`.
    fn profile_label(&self) -> String {
        let notes: String = self
            .tabs
            .iter()
            .filter_map(TabSlot::get)
            .filter_map(|t| t.profile_note())
            .map(|n| format!(" {n}"))
            .collect();
        format!("profile:{}{notes}", self.profile_active)
    }

    /// Keys while the `?` modal is open. The modal owns the whole state
    /// machine ([`HelpState::handle_key`]) so it can be tested without a
    /// tty; the shell only acts on its verdict.
    fn handle_help_key(&mut self, key: crossterm::event::KeyEvent) {
        let Some(help) = self.help.as_mut() else { return };
        if help.handle_key(key) == HelpKeyOutcome::Close {
            self.help = None;
        }
    }

    /// Run a keymap action. Mirrors the built-in arms in `handle_event`
    /// — keep the two in sync.
    fn dispatch_action(&mut self, action: Action) {
        match action {
            Action::Help => self.open_help(),
            Action::Process => self.set_process_open(true),
            Action::Quit => self.request_quit(),
            Action::ChatFocus => self.focus_chat(),
            Action::ChatCycle => self.cycle_chat_state(),
            Action::TerminalCycle => self.cycle_terminal_state(),
            Action::ShellSuspend => self.pending_shell = true,
            Action::TabNext => self.activate((self.active + 1) % self.tabs.len()),
            Action::TabPrev => {
                self.activate((self.active + self.tabs.len() - 1) % self.tabs.len());
            }
            Action::Tab(n) => {
                let idx = (n as usize).saturating_sub(1);
                if idx < self.tabs.len() {
                    self.activate(idx);
                }
            }
            Action::GoTab(name) => self.activate_named(name),
            Action::Palette => self.open_palette(),
            Action::WhichKey => self.toggle_which_key(),
            Action::Search => self.open_search(SearchMode::Files, None, None),
            Action::ProfilePick => self.open_profile_picker(PickFor::App),
            Action::SessionSwitch => self.open_session_switch(),
            // The Editor's project picker (`debug-project:` with nothing).
            Action::DebugProject => self.open_tab_with(
                "editor",
                &[kludge_tab_api::TARGET_DEBUG_PROJECT.to_string()],
            ),
            Action::UpdateDismiss => {
                self.services.update.dismiss();
            }
            // A keymap binding lands on the same confirmation the
            // palette entry asks.
            Action::EndSession => {
                self.open_palette();
                if let Some(p) = self.palette.as_mut() {
                    p.confirm_end = true;
                }
            }
        }
    }

    /// Mark this session as `--standalone` (single process): the quit
    /// confirm then says "quit kludge" rather than "end this session".
    pub fn set_standalone(&mut self, standalone: bool) {
        self.standalone = standalone;
    }

    /// `q` (and the keymap's `quit`): arm the one-line confirm, or quit at
    /// once with `[ui] confirm_quit = false`.
    fn request_quit(&mut self) {
        if self.confirm_quit {
            self.quit_confirm = true;
            self.quit_unsaved = self.unsaved_buffers();
        } else {
            self.quit = true;
        }
    }

    /// `<leader> <leader> q` (`GlobalChord::Quit` / `TabAction::RequestQuit`):
    /// the bare `q`'s quit - except in an edit session (`kludge <file>`),
    /// where it is the Editor's `:qa`: every buffer closes when none is
    /// dirty (the session then ends with 0, as the last file closing
    /// does), else the Editor's status line names how many are and
    /// nothing closes.
    fn quit_chord(&mut self) {
        if !self.edit_session {
            return self.request_quit();
        }
        let Some(&idx) = self.roles.get(&TabRole::Editor) else {
            return self.request_quit();
        };
        self.ensure_built(idx);
        if let Some(ed) = self.tabs[idx]
            .get_mut()
            .and_then(|t| t.as_any_mut())
            .and_then(|a| a.downcast_mut::<EditorTab>())
        {
            ed.quit_all();
        }
        self.activate(idx);
    }

    /// Every built tab's unsaved buffers (`Tab::unsaved_buffers`), in tab
    /// order: what the quit confirm names.
    fn unsaved_buffers(&self) -> Vec<String> {
        self.tabs
            .iter()
            .filter_map(TabSlot::get)
            .flat_map(|t| t.unsaved_buffers())
            .collect()
    }

    /// End this session for good. Leaving the session loop is what ends
    /// it — under the daemon the session thread then drops the `App`,
    /// tells the client to quit and leaves the registry — so this is the
    /// same exit `q` takes, reached with an explicit confirmation from
    /// anywhere (including input-capturing tabs, via the palette).
    fn end_session(&mut self) {
        self.quit = true;
    }

    /// `i` — focus the chat input. If the chat is collapsed, expand it
    /// to Normal first so the input has somewhere to draw.
    fn focus_chat(&mut self) {
        if self.chat_state == ChatState::Collapsed {
            self.chat_state = ChatState::Normal;
        }
        // Hide the inline terminal so chat actually shows up.
        if self.terminal.is_some() && self.terminal_state != TerminalState::Hidden {
            self.terminal_state = TerminalState::Hidden;
            self.term_focused = false;
        }
        self.chat_focused = true;
    }

    /// Perform a completed global `<leader>` chord.
    fn run_global_chord(&mut self, chord: GlobalChord) {
        match chord {
            GlobalChord::Help => self.open_help(),
            GlobalChord::SearchFiles => self.open_search(SearchMode::Files, None, None),
            GlobalChord::SearchText => self.open_search(SearchMode::Text, None, None),
            GlobalChord::CycleChat => self.cycle_chat_state(),
            GlobalChord::CycleTerminal => self.cycle_terminal_state(),
            GlobalChord::FocusChat => self.focus_chat(),
            GlobalChord::ProfilePicker => self.open_profile_picker(PickFor::App),
            GlobalChord::Tab(idx) => {
                if idx < self.tabs.len() {
                    self.activate(idx);
                }
            }
            GlobalChord::GoTab(name) => self.activate_named(name),
            GlobalChord::SessionSwitch => self.open_session_switch(),
            GlobalChord::Quit => self.quit_chord(),
        }
    }

    /// `<leader> c` / `\` — cycle chat: Collapsed → Normal → Maximized →
    /// Collapsed. Showing it (Normal, Maximized) focuses its input - the
    /// user opened the chat to type, and `Esc` hands the keys back;
    /// collapsing it unfocuses.
    fn cycle_chat_state(&mut self) {
        self.chat_state = match self.chat_state {
            ChatState::Collapsed => ChatState::Normal,
            ChatState::Normal => ChatState::Maximized,
            ChatState::Maximized => ChatState::Collapsed,
        };
        self.chat_focused = self.chat_state != ChatState::Collapsed;
        // Bringing chat forward: hide the terminal layer so chat is visible.
        if self.terminal.is_some() && self.terminal_state != TerminalState::Hidden {
            self.terminal_state = TerminalState::Hidden;
            self.term_focused = false;
        }
    }

    /// `TabAction::SendToTerminal`: show the inline terminal (spawning it
    /// on first use) and paste `text` into it - bracketed when the
    /// program in it asked for that, so a shell doesn't run it line by
    /// line.
    pub(crate) fn send_to_terminal(&mut self, text: &str) {
        if self.terminal.is_none() || self.terminal_state == TerminalState::Hidden {
            self.cycle_terminal_state();
        }
        if let Some(t) = self.terminal.as_mut() {
            t.handle_event(&Event::Paste(text.to_string()));
        }
    }

    /// What is on screen to take the keys, by the same rules
    /// [`App::render`] lays it out: `(terminal, chat, tab)`. A maximized
    /// terminal or chat covers the tab.
    fn drawn(&self) -> (bool, bool, bool) {
        let term_visible = self.terminal.is_some() && self.terminal_state != TerminalState::Hidden;
        let term_max = term_visible && self.terminal_state == TerminalState::Maximized;
        let chat_max = !term_max && self.chat_state == ChatState::Maximized;
        let term_drawn = term_max || (term_visible && !chat_max);
        let chat_drawn = chat_max || (!term_visible && self.chat_state == ChatState::Normal);
        (term_drawn, chat_drawn, !term_max && !chat_max)
    }

    /// What holds the keys without being on screen, if anything: chat
    /// focus with the chat not drawn, terminal focus with the terminal
    /// not drawn, or the tab with a maximized chat / terminal over it.
    #[cfg(test)]
    pub(crate) fn focus_not_drawn(&self) -> Option<&'static str> {
        let (term_drawn, chat_drawn, tab_drawn) = self.drawn();
        if self.term_focused && !term_drawn {
            return Some("term_focused with the terminal not drawn");
        }
        if self.chat_focused && !chat_drawn {
            return Some("chat_focused with the chat not drawn");
        }
        if !self.term_focused && !self.chat_focused && !tab_drawn {
            return Some("the tab has the keys under a maximized chat / terminal");
        }
        None
    }

    /// The keys never go to something the screen doesn't show. Run
    /// before every event (whatever left the state - a key, a tab's
    /// action, a restore) and after it (so the frame drawn next shows
    /// where the keys are): a chat or terminal focus whose pane is not
    /// drawn is dropped, and a maximized chat or terminal without the
    /// keys leaves the screen (collapsed / hidden - what `Esc` does to
    /// the terminal), so the tab that has them is in view. The last one
    /// is the stuck state of the escape sweep (`escape_tests`): `Esc` in
    /// a maximized chat used to leave it maximized over the tab with the
    /// keys on that hidden tab - every further `Esc` went to a tab nobody
    /// could see, and the chat never went away; only `<leader> c` did.
    fn normalize_focus(&mut self) {
        let (term_drawn, chat_drawn, tab_drawn) = self.drawn();
        if self.term_focused && !term_drawn {
            self.term_focused = false;
        }
        if self.chat_focused && !chat_drawn {
            self.chat_focused = false;
        }
        if !self.term_focused && !self.chat_focused && !tab_drawn {
            if self.terminal_state == TerminalState::Maximized {
                self.terminal_state = TerminalState::Hidden;
            }
            if self.chat_state == ChatState::Maximized {
                self.chat_state = ChatState::Collapsed;
            }
        }
    }

    /// `<leader> s` / `` ` `` / `terminal.cycle`: show the inline terminal
    /// and focus it. Spawns the pty lazily on first use; never drops the
    /// [`TerminalPane`] while the pty is alive, so hiding it (`Esc`) keeps
    /// the inner shell's state (history, cwd, scrollback).
    fn cycle_terminal_state(&mut self) {
        if self.terminal.is_none() {
            match TerminalPane::spawn(14, 80, &self.ctx) {
                Ok(t) => self.terminal = Some(t),
                Err(_) => return,
            }
            self.terminal_state = TerminalState::Normal;
            self.term_focused = true;
            self.chat_focused = false;
            self.terminal_over_chat();
            return;
        }
        self.terminal_state = match self.terminal_state {
            TerminalState::Hidden => {
                self.term_focused = true;
                self.chat_focused = false;
                TerminalState::Normal
            }
            TerminalState::Normal => {
                self.term_focused = true;
                self.chat_focused = false;
                TerminalState::Maximized
            }
            TerminalState::Maximized => {
                self.term_focused = false;
                TerminalState::Hidden
            }
        };
        self.terminal_over_chat();
    }

    /// Showing the terminal takes the slot back from a maximized chat,
    /// as showing the chat hides the terminal: a maximized chat draws
    /// over a normal-size terminal, which then had the keys unseen.
    fn terminal_over_chat(&mut self) {
        if self.terminal_state != TerminalState::Hidden && self.chat_state == ChatState::Maximized {
            self.chat_state = ChatState::Normal;
        }
    }
}

/// Render the cross-app command palette overlay. Layout mirrors the
/// `?` help overlay (centered rect, title border, inline filter row,
/// scrollable body, footer) but with a fuzzy-filtered list of
/// [`crate::palette::PaletteEntry`] rows.
fn render_palette_overlay(frame: &mut Frame, state: &PaletteState) {
    let area = centered_rect(frame.area(), 70, 70);
    kludge_tab_api::overlay::clear(frame, area);

    let title = format!(" command palette | {} matches ", state.filtered.len());
    let block = Block::default()
        .borders(Borders::ALL)
        .title(Span::styled(
            title,
            Style::default().fg(Color::LightCyan).bold(),
        ))
        .border_style(Style::default().fg(Color::LightCyan));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let chunks = Layout::vertical([
        Constraint::Length(1),
        Constraint::Fill(1),
        Constraint::Length(1),
    ])
    .split(inner);

    let prompt = if state.confirm_end {
        Line::from(Span::styled(
            format!(" {} ", palette::CONFIRM_END_PROMPT),
            Style::default().fg(Color::LightRed).bold(),
        ))
    } else {
        Line::from(vec![
            Span::styled(" > ", Style::default().fg(Color::LightCyan).bold()),
            Span::styled(
                state.query.clone(),
                Style::default().fg(Color::White).bold(),
            ),
        ])
    };
    let prompt_w = prompt.width() as u16;
    frame.render_widget(Paragraph::new(prompt), chunks[0]);
    if !state.confirm_end {
        let r = chunks[0];
        kludge_tab_api::place_cursor(frame, r, r.x.saturating_add(prompt_w), r.y);
    }

    let body_h = chunks[1].height as usize;
    let total = state.filtered.len();
    let scroll = if total <= body_h {
        0
    } else {
        // Keep the cursor visible — clamp scroll so cursor sits at
        // body_h/2 when possible, then within bounds at the edges.
        let half = body_h / 2;
        state.cursor.saturating_sub(half).min(total - body_h)
    };

    let mut lines: Vec<Line<'static>> = Vec::with_capacity(body_h);
    for (fil_idx, &idx) in state.filtered.iter().enumerate().skip(scroll).take(body_h) {
        let Some(entry) = state.entries.get(idx) else { continue };
        let selected = fil_idx == state.cursor;
        let arrow = if selected { "> " } else { "  " };
        let label_style = if selected {
            Style::default().fg(Color::Black).bg(Color::LightCyan).bold()
        } else {
            Style::default().fg(Color::White)
        };
        let hint_style = if selected {
            Style::default().fg(Color::Black).bg(Color::LightCyan)
        } else {
            Style::default().fg(Color::DarkGray)
        };
        let arrow_style = if selected {
            Style::default().fg(Color::LightMagenta).bold()
        } else {
            Style::default().fg(Color::DarkGray)
        };
        lines.push(Line::from(vec![
            Span::styled(arrow.to_string(), arrow_style),
            Span::styled(entry.label.clone(), label_style),
            Span::raw("  "),
            Span::styled(entry.hint.clone(), hint_style),
        ]));
    }
    if state.filtered.is_empty() {
        lines.push(Line::from(Span::styled(
            "  (no matches)",
            Style::default().fg(Color::DarkGray),
        )));
    }

    frame.render_widget(Paragraph::new(lines), chunks[1]);

    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            " type to filter | Up/Down navigate | Enter run | Esc cancel ",
            Style::default().fg(Color::DarkGray),
        ))),
        chunks[2],
    );
}



/// The longest the loop skips frames while keys keep arriving faster than
/// it draws (`Frontend::input_pending`): a held key on a slow frame still
/// paints ~30 times a second, and the screen never trails the keys.
const MAX_DEFER: Duration = Duration::from_millis(33);

/// How long the event loop may block. `base` normally; less when a
/// pending chord has the sheet due sooner, so it opens on time without
/// the loop waking up any more often the rest of the time.
fn poll_timeout(base: Duration, due: Option<Instant>, now: Instant) -> Duration {
    match due {
        Some(d) => d.saturating_duration_since(now).min(base),
        None => base,
    }
}

/// Fit `s` into `w` cells: pad with spaces, or truncate with `...`.
fn fit(s: &str, w: usize) -> String {
    let n = s.chars().count();
    if n == w {
        return s.to_string();
    }
    if n < w {
        let mut out = s.to_string();
        out.extend(std::iter::repeat_n(' ', w - n));
        return out;
    }
    if w == 0 {
        return String::new();
    }
    if w <= 3 {
        return s.chars().take(w).collect();
    }
    let mut out: String = s.chars().take(w - 3).collect();
    out.push_str("...");
    out
}

/// The sheet as one styled line `width` wide (`kludge_tab_api::
/// sheet_line`): the title (accent, bold), then each entry's key (cyan)
/// and description (magenta for a `+group`), the page marker and the tail
/// (dim) flush right. Pure, so the line can be tested without a terminal.
fn which_key_line(sheet: &WhichKeySheet, width: usize, page: usize) -> Line<'static> {
    let laid = kludge_tab_api::sheet_line(sheet, width, page);
    let sep = "  ";
    let mut spans: Vec<Span<'static>> = Vec::new();
    if !laid.title.is_empty() {
        spans.push(Span::styled(
            laid.title.clone(),
            Style::default().fg(Color::Cyan).bold(),
        ));
        spans.push(Span::raw(sep));
    }
    for (n, &i) in laid.line.shown.iter().enumerate() {
        if n > 0 {
            spans.push(Span::raw(sep));
        }
        let e = &laid.entries[i];
        spans.push(Span::styled(
            e.key.clone(),
            Style::default().fg(Color::Cyan),
        ));
        let word = &laid.words[i];
        if !word.is_empty() {
            let style = if e.prefix {
                Style::default().fg(Color::Magenta)
            } else {
                Style::default()
            };
            spans.push(Span::styled(format!(" {word}"), style));
        }
    }
    // The rest of the line's text (the marker and the tail) after the
    // entries, flush right.
    let head: Vec<String> = laid
        .line
        .shown
        .iter()
        .map(|&i| kludge_tab_api::Hint::new(&laid.entries[i].key, &laid.words[i]).text())
        .collect();
    let head = head.join(sep);
    let rest = laid.line.text[head.len()..].trim_start().to_string();
    let used: usize = spans.iter().map(|s| s.content.chars().count()).sum();
    let rest_w = rest.chars().count();
    let gap = width.saturating_sub(used + rest_w);
    if rest_w > 0 && used + gap + rest_w <= width {
        spans.push(Span::raw(" ".repeat(gap)));
        spans.push(Span::styled(rest, Style::default().fg(Color::DarkGray)));
    }
    Line::from(spans)
}

/// Static keymap reference shown in the `?` overlay. Pulled out of `App`
/// so `build_help_text` can stitch it into the chat agent's system prompt
/// without needing a constructed App.
/// What the `keys` action should do to arm a sheet, given the current
/// state. Pure so the decision is testable without an `App` (which
/// needs a runtime, a store and a live terminal to build).
#[derive(Debug, PartialEq, Eq)]
enum PinTarget {
    /// A sheet is already pinned — close it.
    Unpin,
    /// The active tab captures input and owns its own chord prefix;
    /// ask it to arm one.
    Tab,
    /// Nothing captures input — arm the shell's own `<leader>` level.
    Shell,
    /// A level is already pending; pin what is already there.
    Nothing,
}

/// `sheet_present` is `which_key_sheet().is_some()`, `captures` is the
/// active tab's `captures_input()`.
fn pin_target(pinned: bool, sheet_present: bool, captures: bool) -> PinTarget {
    if pinned {
        PinTarget::Unpin
    } else if sheet_present {
        PinTarget::Nothing
    } else if captures {
        PinTarget::Tab
    } else {
        PinTarget::Shell
    }
}

/// The quit confirm's line: "end this session" under the daemon, where
/// leaving the session loop ends the session for good (the client is
/// told to quit and the registry drops it - closing the terminal is
/// what detaches), and "quit kludge" with `--standalone`.
/// With unsaved buffers it names them after the question (at most
/// [`QUIT_NAMES`], then `+N more`): `end this session? 2 unsaved buffers
/// (main.rs, lib.rs) - y / q to end it, ...`.
fn quit_prompt(standalone: bool, unsaved: &[String]) -> String {
    let (ask, verb) = if standalone {
        ("quit kludge?", "quit")
    } else {
        ("end this session?", "end it")
    };
    let unsaved = match unsaved.len() {
        0 => String::new(),
        n => {
            let mut names: Vec<&str> = unsaved
                .iter()
                .take(QUIT_NAMES)
                .map(String::as_str)
                .collect();
            let more = (n > QUIT_NAMES).then(|| format!("+{} more", n - QUIT_NAMES));
            names.extend(more.as_deref());
            let what = if n == 1 { "buffer" } else { "buffers" };
            format!(" {n} unsaved {what} ({}) -", names.join(", "))
        }
    };
    format!("{ask}{unsaved} y / q to {verb}, Esc or any other key to stay")
}

/// How many unsaved buffers the quit confirm names before `+N more`.
const QUIT_NAMES: usize = 3;

/// Whether `key` answers the quit confirm with "yes": a plain `y` / `Y`
/// or a second `q`. `Q` is not one (it is a tab's key elsewhere), nor
/// anything with Ctrl / Alt held.
fn quit_confirmed(key: &crossterm::event::KeyEvent) -> bool {
    let modified = key
        .modifiers
        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
    !modified && matches!(key.code, KeyCode::Char('y' | 'Y' | 'q'))
}

/// What a [`GLOBAL_KEYS`] entry does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GlobalKey {
    /// The `?` keybinding modal.
    Help,
    /// The workspace search modal, Files mode.
    Search,
    /// The cross-app command palette.
    Palette,
}

/// The shell's built-in keys that fire from anywhere, including tabs
/// that capture input — the one table [`global_key`] dispatches from.
///
/// Rules (enforced by a test): F-keys only, no Alt or Ctrl (AeroSpace
/// and zellij own those), none of the debugger's F5 / F8–F11, and not
/// F2 (the user maps it to `chat.focus`). `q` is not here: it is a plain
/// built-in for tabs that don't capture input, and it asks first
/// ([`quit_prompt`], `[ui] confirm_quit`).
const GLOBAL_KEYS: &[(KeyCode, KeyModifiers, GlobalKey)] = &[
    (KeyCode::F(1), KeyModifiers::NONE, GlobalKey::Help),
    (KeyCode::F(3), KeyModifiers::NONE, GlobalKey::Search),
    (KeyCode::F(4), KeyModifiers::NONE, GlobalKey::Palette),
];

/// Split the window into the shell's row and the rest: `(top bar, main,
/// status row)`. With `tab_bar` the old bar takes the top row; otherwise
/// the status row takes the bottom one. A window under two rows gives
/// everything to `main`.
fn shell_rows(area: Rect, tab_bar: bool) -> (Option<Rect>, Rect, Option<Rect>) {
    if area.height < 2 {
        return (None, area, None);
    }
    if tab_bar {
        let c = Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).split(area);
        (Some(c[0]), c[1], None)
    } else {
        let c = Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).split(area);
        (None, c[0], Some(c[1]))
    }
}

/// The status row's three parts: the help hint (left), the profile and
/// the tab in front (right). Pure, so the text is testable without a
/// frame.
fn status_row_text(
    leader: char,
    profile: &str,
    position: usize,
    tab: &str,
) -> (String, String, String) {
    let l = kludge_tab_api::leader_label(leader);
    (
        format!(" {l} ? keys"),
        format!(" {profile} "),
        format!(" {position} {tab} "),
    )
}

/// Look `code` + `modifiers` up in [`GLOBAL_KEYS`] (exact match).
/// `?` or `F1` with no Ctrl / Alt: the help, in an overlay that types
/// nothing (the profile picker, the session switcher).
fn overlay_help_key(key: crossterm::event::KeyEvent) -> bool {
    !key.modifiers
        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        && matches!(key.code, KeyCode::Char('?') | KeyCode::F(1))
}

fn global_key(code: KeyCode, modifiers: KeyModifiers) -> Option<GlobalKey> {
    GLOBAL_KEYS
        .iter()
        .find(|(c, m, _)| *c == code && *m == modifiers)
        .map(|(_, _, g)| *g)
}

/// `F1` — the `?` modal from anywhere.
#[cfg(test)]
fn is_global_help_key(code: KeyCode, modifiers: KeyModifiers) -> bool {
    global_key(code, modifiers) == Some(GlobalKey::Help)
}

/// `F3` — workspace search (Files mode) from anywhere.
#[cfg(test)]
fn is_global_search_key(code: KeyCode, modifiers: KeyModifiers) -> bool {
    global_key(code, modifiers) == Some(GlobalKey::Search)
}

/// `F4` — the command palette from anywhere.
#[cfg(test)]
fn is_global_palette_key(code: KeyCode, modifiers: KeyModifiers) -> bool {
    global_key(code, modifiers) == Some(GlobalKey::Palette)
}

#[cfg(test)]
mod leader_tests {
    use super::*;

    fn ch(c: char) -> KeyCode {
        KeyCode::Char(c)
    }
    fn none() -> KeyModifiers {
        KeyModifiers::NONE
    }

    // The `<leader>` state machine itself is `kludge_tab_api::leader`'s
    // (its tests); the shell's wiring is tested through a real `App`
    // (`uniform_leader_tests`).

    #[test]
    fn f1_opens_help_and_alt_does_not() {
        assert!(is_global_help_key(KeyCode::F(1), none()));
        // Alt belongs to AeroSpace: no Alt+? / Alt+/ any more.
        assert!(!is_global_help_key(ch('?'), KeyModifiers::ALT));
        assert!(!is_global_help_key(ch('/'), KeyModifiers::ALT));
        // A bare `?` keeps going through the plain-key path — inside a
        // capturing tab it is buffer text, which is what F1 fixes.
        assert!(!is_global_help_key(ch('?'), none()));
        assert!(!is_global_help_key(ch('/'), none()));
        assert!(!is_global_help_key(KeyCode::F(2), none()));
    }

    #[test]
    fn f4_is_the_global_palette_key() {
        assert!(is_global_palette_key(KeyCode::F(4), none()));
        assert!(!is_global_palette_key(KeyCode::F(4), KeyModifiers::SHIFT));
        assert!(!is_global_palette_key(ch('p'), KeyModifiers::ALT));
        assert!(!is_global_palette_key(ch('P'), KeyModifiers::ALT));
    }

    /// The guard: every built-in global is a bare F-key that neither the
    /// window manager (Alt), zellij (Ctrl), the debugger (F5, F8–F11) nor
    /// the user's own `F2 = chat.focus` owns. `GLOBAL_KEYS` is what the
    /// dispatch reads, so this can't drift from it.
    #[test]
    fn global_keys_avoid_alt_ctrl_and_the_debugger() {
        assert!(!GLOBAL_KEYS.is_empty());
        for (code, mods, what) in GLOBAL_KEYS {
            assert!(
                !mods.intersects(KeyModifiers::ALT | KeyModifiers::CONTROL),
                "{what:?} uses Alt/Ctrl"
            );
            let KeyCode::F(n) = code else {
                panic!("{what:?} is not an F-key: {code:?}");
            };
            assert!(
                !matches!(n, 2 | 5 | 8 | 9 | 10 | 11),
                "{what:?} is on F{n}, which the debugger or the user's keymap owns"
            );
            assert_eq!(global_key(*code, *mods), Some(*what));
        }
    }

    #[test]
    fn pin_target_routes_by_who_owns_the_prefix() {
        // Pinned wins over everything — `keys` again closes.
        assert_eq!(pin_target(true, true, true), PinTarget::Unpin);
        assert_eq!(pin_target(true, false, false), PinTarget::Unpin);
        // Something already pending: just pin it.
        assert_eq!(pin_target(false, true, true), PinTarget::Nothing);
        assert_eq!(pin_target(false, true, false), PinTarget::Nothing);
        // Nothing pending on an input-capturing tab: the tab owns the
        // prefix, so it must arm it — the shell's flag could never
        // resolve there.
        assert_eq!(pin_target(false, false, true), PinTarget::Tab);
        // Nothing pending, shell owns the leader.
        assert_eq!(pin_target(false, false, false), PinTarget::Shell);
    }
}

/// The `?` modal's global categories: one per shell table
/// ([`crate::global_help::tables`]).
fn global_help_sections() -> Vec<HelpSection> {
    crate::global_help::sections()
}

/// The `help = "full"` agent's system prompt: what it is (naming `tabs`,
/// the slots' help titles in tab order) and then the key reference
/// ([`keys_body`]) - the global keys and every built tab's sections, the
/// *current* truth. Rebuilt when a session builds a tab whose help no
/// session had yet (`note_tab_help`); the result is interned in an
/// `Arc<String>` and reused for every prompt.
fn build_help_text(tabs: &[&str], known: &HashMap<String, String>) -> String {
    format!("{}{}", full_prompt_head(tabs), keys_body(tabs, known))
}

/// The `full` agent's prompt above the keys: what kludge is, naming `tabs`.
fn full_prompt_head(tabs: &[&str]) -> String {
    format!(
        "# kludge - terminal workbench\n\n\
         You are an assistant embedded in `kludge`, a Ratatui-based terminal app with \
         a tab per tool ({}) and a chat pane (you). When the user asks how to do \
         something inside kludge, answer using the keybindings below - they are the \
         *current* truth. For coding/refactor tasks the user may have other agents \
         configured (claude, copilot, aider); the router decides which agent handles \
         each turn, so you only see the prompts the router routed to you.\n\n",
        tabs.join(", ")
    )
}

/// The `full` prompt of a session with every tab of this build built,
/// from the shipped `keys.md` (`kludge slm eval` hands it to a `full`
/// agent, as the chat would).
pub(crate) fn shipped_help_text() -> String {
    let tabs: Vec<&str> = crate::help_corpus::TAB_LINES
        .iter()
        .filter(|(key, ..)| tab_in_build(key))
        .map(|(_, title, ..)| *title)
        .collect();
    let body = crate::help_corpus::HELP_REFERENCE;
    let body = body.strip_prefix(KEYS_MD_HEAD).unwrap_or(body);
    format!("{}{body}", full_prompt_head(&tabs))
}

/// What `docs/guides/keys.md` says above the keys.
const KEYS_MD_HEAD: &str = "# kludge keys\n\n\
Every key kludge has, in one place: the global keys, the leader chords, the workspace \
search modal and each tab's keys, pane by pane, in the default tab order. In the app, \
`?` opens the same tables on the keys of the pane you are in; from a shell, \
`kludge keys <what it does>` searches them (see [Finding keys and help](help.md)).\n\n\
This file is generated from the code's key tables: do not edit it. After a key \
change, `KLUDGE_BLESS=1 cargo test -p kludge-core --bin kludge keys_md_is_current` \
rewrites it.\n\n";

/// `docs/guides/keys.md`: [`KEYS_MD_HEAD`] and [`keys_body`].
#[cfg(test)]
fn keys_md(tabs: &[&str], known: &HashMap<String, String>) -> String {
    format!("{KEYS_MD_HEAD}{}", keys_body(tabs, known))
}

/// The key reference: `## Global` (the global keys, the leader chords,
/// the tab group, the search modal, the popups), then one `## <tab>` per
/// tab of `tabs` that some session has built (`known`, by help title),
/// each holding its `### sections`. The `##` headings are the anchors the
/// guides link to (`keys.md#files`); `help_corpus::reference_sections`
/// reads it back.
fn keys_body(tabs: &[&str], known: &HashMap<String, String>) -> String {
    let mut out = String::new();
    out.push_str("## Global\n");
    let global = global_help_sections();
    let (first, rest) = global.split_at(1);
    write_help_sections(&mut out, first);
    write_leader_sections(&mut out, tabs);
    write_help_sections(&mut out, rest);
    for t in tabs {
        // A tab no session has built yet has no help here: it appears
        // once one does.
        let Some(text) = known.get(*t).filter(|s| !s.is_empty()) else {
            continue;
        };
        out.push_str(&format!("\n## {t}\n"));
        out.push_str(text);
    }
    out
}

/// The leader trees as reference sections: `<leader>`'s chords
/// ([`GLOBAL_LEADER_TREE`]) and the tab group, `<leader> <leader>
/// <letter>` ([`TAB_LEADER_TREE`] for the tabs of `tabs`, then
/// [`TAB_GROUP_EXTRA`] and the session switcher).
fn write_leader_sections(out: &mut String, tabs: &[&str]) {
    out.push_str("### Leader chords (every tab)\n");
    for (k, d) in GLOBAL_LEADER_TREE {
        out.push_str(&format!("- `<leader> {k}` - {d}\n"));
    }
    out.push_str(
        "- `<leader> <leader>` - The tab group: a tab's letter, q to quit, the leader again for the session switcher\n",
    );
    out.push_str("### Tab group (<leader> <leader>)\n");
    for (letter, key) in TAB_LEADER_TREE {
        let Some((_, title, ..)) = crate::help_corpus::TAB_LINES.iter().find(|(k, ..)| k == key) else {
            continue;
        };
        if tabs.contains(title) {
            out.push_str(&format!(
                "- `<leader> <leader> {letter}` - Jump to the {title} tab: bring it forward (built on first visit)\n"
            ));
        }
    }
    for (k, d) in TAB_GROUP_EXTRA {
        out.push_str(&format!("- `<leader> <leader> {k}` - {d}\n"));
    }
    out.push_str("- `<leader> <leader> <leader>` - Session switcher\n");
}

fn write_help_sections(out: &mut String, sections: &[HelpSection]) {
    for s in sections {
        out.push_str(&format!("### {}\n", s.title));
        for (key, desc) in &s.bindings {
            out.push_str(&format!("- `{key}` - {desc}\n"));
        }
    }
}

fn centered_rect(area: Rect, percent_x: u16, percent_y: u16) -> Rect {
    let v = Layout::vertical([Constraint::Percentage(percent_y)])
        .flex(Flex::Center)
        .split(area)[0];
    Layout::horizontal([Constraint::Percentage(percent_x)])
        .flex(Flex::Center)
        .split(v)[0]
}


#[cfg(test)]
mod which_key_tests {
    use super::*;
    use kludge_tab_api::WhichKeyEntry;

    fn sheet(entries: Vec<(&str, &str, bool)>) -> WhichKeySheet {
        WhichKeySheet {
            level: "leader".into(),
            title: "Space".into(),
            footer: "Esc  cancel".into(),
            entries: entries
                .into_iter()
                .map(|(k, d, p)| WhichKeyEntry {
                    key: k.into(),
                    desc: d.into(),
                    prefix: p,
                })
                .collect(),
            pin: false,
        }
    }

    #[test]
    fn idle_keeps_the_base_poll_timeout() {
        let now = Instant::now();
        let base = Duration::from_millis(100);
        assert_eq!(poll_timeout(base, None, now), base);
    }

    #[test]
    fn a_pending_chord_shortens_the_poll_and_never_lengthens_it() {
        let now = Instant::now();
        let base = Duration::from_millis(100);
        assert_eq!(
            poll_timeout(base, Some(now + Duration::from_millis(40)), now),
            Duration::from_millis(40)
        );
        assert_eq!(
            poll_timeout(base, Some(now + Duration::from_millis(400)), now),
            base
        );
        // Already due → poll returns at once so `tick` can open it.
        assert_eq!(
            poll_timeout(base, Some(now - Duration::from_millis(5)), now),
            Duration::ZERO
        );
    }

    #[test]
    fn the_global_leader_tree_is_what_the_shell_handles() {
        let rows = which_key_rows(GLOBAL_LEADER_TREE, &[], &[]);
        let mut keys: Vec<&str> = rows.iter().map(|e| e.key.as_str()).collect();
        keys.sort_unstable();
        assert_eq!(keys, vec!["/", "1-9", "?", "c", "f", "i", "p", "s"]);
        assert!(rows.iter().all(|e| !e.prefix));
    }

    /// Plan test 12 (shell half): `<leader> f` / `<leader> /` are on the
    /// global sheet and resolve to the search modal.
    #[test]
    fn leader_f_and_slash_open_search() {
        let rows = which_key_rows(GLOBAL_LEADER_TREE, &[], &[]);
        let row = |k: &str| rows.iter().find(|e| e.key == k).map(|e| e.desc.clone());
        assert_eq!(row("f").as_deref(), Some("search files"));
        assert_eq!(row("/").as_deref(), Some("search text"));
        let mut l = Leader::new(' ');
        let k = |c| crossterm::event::KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
        l.feed(&k(' '));
        assert_eq!(l.feed(&k('f')), LeaderOutcome::Global(GlobalChord::SearchFiles));
        l.feed(&k(' '));
        assert_eq!(l.feed(&k('/')), LeaderOutcome::Global(GlobalChord::SearchText));
        // Not pending: a bare `f` / `/` is the tab's own key.
        assert_eq!(l.feed(&k('f')), LeaderOutcome::Pass);
    }

    #[test]
    fn f3_is_the_global_search_key() {
        assert!(is_global_search_key(KeyCode::F(3), KeyModifiers::NONE));
        assert!(!is_global_search_key(KeyCode::F(3), KeyModifiers::SHIFT));
        assert!(!is_global_search_key(KeyCode::F(1), KeyModifiers::NONE));
        assert!(!is_global_search_key(KeyCode::F(4), KeyModifiers::NONE));
    }

    #[test]
    fn the_leader_is_spelled_space() {
        assert_eq!(kludge_tab_api::leader_label(' '), "Space");
        assert_eq!(kludge_tab_api::leader_label(','), ",");
    }

    fn text(line: &Line<'_>) -> String {
        line.spans.iter().map(|sp| sp.content.as_ref()).collect()
    }

    #[test]
    fn the_sheet_is_one_line_with_the_tail_flush_right() {
        let s = sheet(vec![
            ("a", "one", false),
            ("b", "two", false),
            ("D", "+debug", true),
            ("?", "keybinding help", false),
        ]);
        let line = which_key_line(&s, 60, 0);
        let t = text(&line);
        assert_eq!(t.chars().count(), 60, "{t:?}");
        assert!(t.starts_with("Space  a one  b two  D +debug"), "{t:?}");
        assert!(t.ends_with("? keys"), "{t:?}");
        // The group's word is in the prefix colour, an action's is not.
        let span = |s: &str| {
            line.spans
                .iter()
                .find(|sp| sp.content == s)
                .unwrap()
                .clone()
        };
        assert_eq!(span(" +debug").style.fg, Some(Color::Magenta));
        assert_ne!(span(" one").style.fg, Some(Color::Magenta));
        assert_eq!(span("Space").style.fg, Some(Color::Cyan));
    }

    #[test]
    fn a_long_level_pages_instead_of_dropping() {
        let rows: Vec<(String, String)> = (0..30)
            .map(|i| (format!("k{i}"), format!("action number {i}")))
            .collect();
        let s = sheet(
            rows.iter()
                .map(|(k, d)| (k.as_str(), d.as_str(), false))
                .collect(),
        );
        let pages = kludge_tab_api::sheet_pages(&s, 80);
        assert!(pages > 1);
        let mut seen = String::new();
        for p in 0..pages {
            let t = text(&which_key_line(&s, 80, p));
            assert!(t.chars().count() <= 80, "{t:?}");
            assert!(t.contains(&format!("... {}/{pages}", p + 1)), "{t:?}");
            assert!(t.ends_with("Right more  F1 keys"), "{t:?}");
            seen.push_str(&t);
            seen.push('\n');
        }
        for (k, d) in &rows {
            assert!(
                seen.contains(&format!("{k} {d}")),
                "{k} on no page:\n{seen}"
            );
        }
    }

    #[test]
    fn fit_pads_and_truncates() {
        assert_eq!(fit("ab", 4), "ab  ");
        assert_eq!(fit("abcd", 4), "abcd");
        assert_eq!(fit("abcde", 4), "a...");
    }
}


/// Fixtures for tests that need a real `Services` / `App`: a database in
/// a fresh temp dir, one process-wide runtime, default config.
#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use std::sync::OnceLock;

    pub(crate) fn runtime() -> tokio::runtime::Handle {
        static RT: OnceLock<crate::runtime::Runtime> = OnceLock::new();
        RT.get_or_init(crate::runtime::Runtime::spawn).handle().clone()
    }

    /// Held by tests that assert on, or change, the process-wide overlay
    /// background (`kludge_tab_api::overlay`). Every `Services` build
    /// sets it from its config (the default is none); the reload test
    /// sets a colour and restores the default. The glyph guard uses the
    /// thread-local override instead (`set_thread_background`).
    pub(crate) static OVERLAY_BG_LOCK: Mutex<()> = Mutex::new(());

    /// `config` with its echo agent also holding the `commit` and
    /// `pr_comment` roles, so a test that drafts text (the Git tab's `c`,
    /// PR approve / comment / create) never reaches a real ollama.
    pub(crate) fn with_draft_roles(mut config: Config) -> Config {
        for role in ["commit", "pr_comment"] {
            if config.agent_with_role(role).is_none() {
                if let Some(a) = config.agents.first_mut() {
                    a.roles.push(role.to_string());
                }
            }
        }
        config
    }

    /// A fresh, isolated `Services`.
    pub(crate) fn test_services() -> Arc<Services> {
        test_services_with(Config::default())
    }

    /// A fresh, isolated `Services` over `config`, sharing `embed`.
    pub(crate) fn test_services_with_embed(
        config: Config,
        embed: Arc<kludge_agents::embeddings::EmbeddingClient>,
    ) -> Arc<Services> {
        let rt = runtime();
        let dir = crate::search::test_dir("store");
        let db = Arc::new(kludge_storage::SqliteStore::open(dir.join("kludge.db")).expect("sqlite"));
        let kv: Arc<dyn KvStore> = db.clone();
        let vec: Arc<dyn VectorStore> = db;
        Arc::new(
            Services::with_embed(
                Arc::new(LspManager::new(rt.clone())),
                kv.clone(),
                vec,
                rt,
                ConfigHub::with_config(kv, with_draft_roles(config)),
                embed,
            )
            .expect("services"),
        )
    }

    /// [`test_services_with_embed`] whose background passes run (the
    /// index's upgrade pass and the re-embed conversion are off in every
    /// other test `Services`): what the server ticks with no session.
    pub(crate) fn test_services_with_live_passes(
        embed: Arc<kludge_agents::embeddings::EmbeddingClient>,
    ) -> Arc<Services> {
        let rt = runtime();
        let dir = crate::search::test_dir("store-live");
        let db = Arc::new(kludge_storage::SqliteStore::open(dir.join("kludge.db")).expect("sqlite"));
        let kv: Arc<dyn KvStore> = db.clone();
        let vec: Arc<dyn VectorStore> = db;
        let mut s = Services::with_embed(
            Arc::new(LspManager::new(rt.clone())),
            kv.clone(),
            vec,
            rt,
            ConfigHub::with_config(kv, with_draft_roles(Config::default())),
            embed,
        )
        .expect("services");
        let hook: crate::index_upgrade::RunHook = Arc::new(|_: &Index| {});
        s.index_upgrade = Arc::new(crate::index_upgrade::IndexUpgrade::live(hook));
        s.index_upgrade.set_queue(s.index_queue.clone());
        s.reembed_deps.upgrade = s.index_upgrade.clone();
        s.reembed = Arc::new(crate::reembed::Reembed::live());
        Arc::new(s)
    }

    /// A fresh, isolated `Services` over `config`.
    pub(crate) fn test_services_with(config: Config) -> Arc<Services> {
        Arc::new(build_test_services(config))
    }

    /// [`test_services_with`] whose help corpus embeds with `embedder`
    /// (no model, no network) into its own store.
    pub(crate) fn test_services_with_help(
        config: Config,
        embedder: Arc<dyn kludge_kg::Embedder>,
    ) -> Arc<Services> {
        let mut s = build_test_services(config);
        let slot = crate::help_corpus::HelpSlot::new(Some(s.kv.clone()), embedder, "test:hash".into());
        s.use_help_slot(slot);
        Arc::new(s)
    }

    /// [`test_services`] whose save watchers are started by `start` (a
    /// counting fake: no `notify` watcher on a test's tree).
    pub(crate) fn test_services_with_watch_starter(
        start: crate::index_queue::Starter,
    ) -> Arc<Services> {
        let mut s = build_test_services(Config::default());
        s.watchers = crate::index_queue::RootWatchers::new(start);
        Arc::new(s)
    }

    fn build_test_services(config: Config) -> Services {
        build_test_services_in(config, &crate::search::test_dir("store"))
    }

    /// A fresh `Services` over the store `<dir>/kludge.db`, for a test
    /// that also opens that file itself (as another process would).
    #[cfg(feature = "tab-http")]
    pub(crate) fn test_services_in(dir: &std::path::Path) -> Arc<Services> {
        Arc::new(build_test_services_in(Config::default(), dir))
    }

    fn build_test_services_in(config: Config, dir: &std::path::Path) -> Services {
        let rt = runtime();
        let db =
            Arc::new(kludge_storage::SqliteStore::open(dir.join("kludge.db")).expect("sqlite"));
        let kv: Arc<dyn KvStore> = db.clone();
        let vec: Arc<dyn VectorStore> = db;
        Services::new(
            Arc::new(LspManager::new(rt.clone())),
            kv.clone(),
            vec,
            rt,
            ConfigHub::with_config(kv, with_draft_roles(config)),
        )
        .expect("services")
    }

    /// [`test_services`] whose Cloud hub is `hub(kv)` over its store - a
    /// test's own credential cache (its own logout counter: the
    /// process-wide `cloud_creds_generation` moves on every other test's
    /// logout).
    #[cfg(feature = "tab-cloud")]
    pub(crate) fn test_services_with_cloud(
        hub: impl FnOnce(Arc<dyn KvStore>) -> Arc<kludge_tab_cloud::hub::CloudHub>,
    ) -> Arc<Services> {
        let mut s = build_test_services(Config::default());
        s.cloud = hub(s.kv.clone());
        Arc::new(s)
    }

    /// One session over `services`, launched from `cwd`.
    pub(crate) fn test_app(services: Arc<Services>, cwd: std::path::PathBuf) -> App {
        App::new_session(services, Picker::halfblocks(), sandboxed_ctx(cwd))
    }

    /// The `SessionCtx` every App test runs under: its children get a
    /// sandboxed `PATH` (a directory of links to the few harmless tools
    /// tests use - git, sh, python3, rg ...) and `EDITOR` / `VISUAL` /
    /// `SHELL` set to a no-op script there. No key a test presses can
    /// start a real program: no `open` / `xdg-open` (the Files tab's `o`,
    /// a markdown viewer's OS opener used to open TextEdit windows), no
    /// `$EDITOR`. A test that needs a program puts a fake one on the
    /// profile's `PATH` (the profile's part wins over this one).
    pub(crate) fn sandboxed_ctx(cwd: std::path::PathBuf) -> SessionCtx {
        SessionCtx::with_base_env(cwd, "sh".into(), sandbox_env().to_vec())
    }

    /// The tools an App test may run, linked into the sandbox `PATH`.
    const SANDBOX_TOOLS: &[&str] = &[
        "git", "sh", "bash", "python3", "rg", "grep", "env", "cat", "ls", "sleep", "true", "false",
        "echo", "printf", "sed", "awk", "tr", "head", "tail", "wc", "mkdir", "rm", "cp", "mv",
        "touch", "dirname", "basename", "uname", "sort", "cut", "find", "date", "node", "npm",
        "tee", "xargs", "which", "test", "expr", "id", "printenv",
    ];

    fn sandbox_env() -> &'static [(String, String)] {
        static ENV: OnceLock<Vec<(String, String)>> = OnceLock::new();
        ENV.get_or_init(|| {
            // One per user, shared by test processes (links and the script
            // are made once; nothing else is ever written there).
            let dir = std::env::temp_dir().join("kludge-test-sandbox");
            let bin = dir.join("bin");
            std::fs::create_dir_all(&bin).expect("sandbox dir");
            let real = std::env::var_os("PATH").unwrap_or_default();
            for tool in SANDBOX_TOOLS {
                let link = bin.join(tool);
                if link.exists() {
                    continue;
                }
                if let Some(found) = std::env::split_paths(&real)
                    .map(|d| d.join(tool))
                    .find(|p| p.is_file())
                {
                    let _ = std::os::unix::fs::symlink(found, &link);
                }
            }
            // `$EDITOR` / `$VISUAL` / `$SHELL`: exits at once, does nothing.
            let noop = dir.join("noop");
            if !noop.exists() {
                use std::os::unix::fs::PermissionsExt;
                let tmp = dir.join(format!("noop.{}", std::process::id()));
                std::fs::write(&tmp, "#!/bin/sh\nexit 0\n").expect("noop script");
                let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755));
                let _ = std::fs::rename(&tmp, &noop);
            }
            let noop = noop.display().to_string();
            vec![
                ("PATH".into(), bin.display().to_string()),
                ("EDITOR".into(), noop.clone()),
                ("VISUAL".into(), noop.clone()),
                ("SHELL".into(), noop),
            ]
        })
    }

    pub(crate) fn press(app: &mut App, code: KeyCode, mods: KeyModifiers) {
        app.handle_event(&Event::Key(crossterm::event::KeyEvent::new(code, mods)));
    }

    /// Render `app` into a fresh `w`×`h` test buffer.
    pub(crate) fn snapshot(app: &mut App, w: u16, h: u16) -> ratatui::buffer::Buffer {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
        term.draw(|f| app.render(f)).unwrap();
        term.backend().buffer().clone()
    }
}

/// The Cloud tab's automatic login across sessions: nothing runs while
/// the tab is not in front; entering it logs in; a second session over
/// the same `Services` reuses the stored set without running the command.
#[cfg(all(test, feature = "tab-cloud"))]
mod cloud_login_tests {
    use super::test_support::*;
    use super::*;
    use kludge_tab_cloud::auth::{CloudEnv, CredCache, CredStore};
    use kludge_tab_cloud::hub::CloudHub;
    use kludge_tab_cloud::mock::{Mocks, login_script, script_runs};
    use std::time::{Duration, Instant};

    fn cloud(app: &mut App) -> (usize, &mut CloudTab) {
        let i = app.tabs.iter().position(|t| t.name() == "Cloud").unwrap();
        let t = app.tab_mut(i).as_any_mut().unwrap();
        (i, t.downcast_mut::<CloudTab>().unwrap())
    }

    fn wait_status(app: &mut App, what: &str) -> String {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            app.poll_async();
            let s = cloud(app).1.status_text();
            if s.contains(what) {
                return s;
            }
            assert!(Instant::now() < deadline, "never saw {what}: {s}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn a_second_session_reuses_the_stored_login() {
        let dir = crate::search::test_dir("cloud-sessions");
        let (script, n) = login_script(&dir, "0.2", 0);
        let env = CloudEnv::new(
            "work",
            vec![
                ("CLOUD_LOGIN_CMD".into(), script.display().to_string()),
                ("AWS_REGION".into(), "eu-west-1".into()),
            ],
            vec![],
        );
        let mocks = Mocks::sample();
        // The hub's cache on this test's logout counter: a logout in
        // another test (`cloud_cmd`'s, through `db_cmd::perform`) bumps
        // the process-wide one, and one landing between the two sessions
        // voided the memory entry - the second session then read the set
        // back from the store (`stored`), failing every run of `cargo
        // test cloud`.
        static GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        fn generation() -> u64 {
            GEN.load(std::sync::atomic::Ordering::SeqCst)
        }
        let backends = mocks.backends();
        let services = test_services_with_cloud(|kv| {
            let creds = CredCache::new()
                .with_store(CredStore::new(kv))
                .with_generation(generation);
            CloudHub::with_parts(Arc::new(creds), backends)
        });

        let mut first = test_app(services.clone(), dir.clone());
        let (idx, tab) = cloud(&mut first);
        tab.install_for_tests(mocks.backends(), env.clone());
        // Another tab in front: polling the session runs nothing.
        first.set_active(if idx == 0 { 1 } else { 0 });
        for _ in 0..10 {
            first.poll_async();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(script_runs(&n), 0, "no login while the tab is not in front");
        // Entering the tab logs in.
        first.activate(idx);
        first.poll_async();
        assert!(cloud(&mut first).1.logging_in());
        let st = wait_status(&mut first, "creds:token ");
        assert!(
            st.contains("creds:token 54m left") && !st.contains("stored"),
            "{st}"
        );
        assert_eq!(script_runs(&n), 1);

        // A second terminal: two Apps over one Services.
        let mut second = test_app(services.clone(), dir.clone());
        let (idx2, tab) = cloud(&mut second);
        tab.install_for_tests(mocks.backends(), env);
        second.activate(idx2);
        let st = wait_status(&mut second, "creds:token ");
        // The server's `CloudHub` holds one credential cache: the second
        // session finds the set in memory, not just in the store.
        assert!(
            st.contains("creds:token 54m left") && !st.contains("stored"),
            "{st}"
        );
        assert_eq!(script_runs(&n), 1, "the second session ran no login");
        let row = services
            .kv
            .get(kludge_storage::CLOUD_CREDS_TABLE, b"work")
            .unwrap()
            .expect("stored");
        assert!(String::from_utf8_lossy(&row).contains("ASIA1"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The Valkey view's `w` watch ticks only while the Cloud tab is in
    /// front: the shell does not poll it in the background, so an overdue
    /// tick waits, and runs once the tab is in front again.
    #[test]
    fn the_valkey_watch_ticks_only_with_the_tab_in_front() {
        use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
        let dir = crate::search::test_dir("cloud-watch");
        let services = test_services();
        let mocks = Mocks::sample();
        let mut app = test_app(services, dir.clone());
        let (idx, tab) = cloud(&mut app);
        tab.install_for_tests(
            mocks.backends(),
            kludge_tab_cloud::mock::configured_env("watch"),
        );
        let scans = |m: &Mocks| {
            m.kv.calls
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .filter(|c| c.starts_with("SCAN "))
                .count()
        };
        let until = |app: &mut App, what: &dyn Fn(&mut App) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(60);
            while !what(app) {
                app.poll_async();
                assert!(Instant::now() < deadline, "never happened");
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        app.activate(idx);
        until(&mut app, &|a| {
            scans(&mocks) >= 1 && cloud(a).1.in_flight() == 0
        });
        let tab = cloud(&mut app).1;
        tab.handle_event(&Event::Key(KeyEvent::new(
            KeyCode::Char('w'),
            KeyModifiers::NONE,
        )));
        assert!(tab.valkey_watching(), "{}", tab.status_text());
        let n = scans(&mocks);
        // Another tab in front: the overdue tick does not run.
        app.set_active(if idx == 0 { 1 } else { 0 });
        cloud(&mut app).1.valkey_watch_due_now();
        for _ in 0..10 {
            app.poll_async();
        }
        assert_eq!(scans(&mocks), n, "no tick while the tab is not in front");
        // In front again: it runs.
        app.activate(idx);
        until(&mut app, &|_| scans(&mocks) == n + 1);
        assert!(cloud(&mut app).1.valkey_watching());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// `R` through the shell in each Valkey pane, connected to an `[aws]`
    /// row: the focus, the cursors and the connection stay (no connect),
    /// one SCAN for the keys' and the left pane's level, none for the
    /// detail's. The left pane's `R` re-reads the stored connections
    /// (one was added meanwhile, as `kludge cloud valkey add` would): that
    /// read dropped the `[aws]` pick and reset the view through v5.7.0.
    #[test]
    fn r_in_each_valkey_pane_keeps_the_focus_and_the_cursor() {
        use kludge_tab_cloud::connections::{ConnAuth, ConnStore, ValkeyConn};
        use kludge_tab_cloud::views::Focus;
        const NONE: KeyModifiers = KeyModifiers::NONE;
        let dir = crate::search::test_dir("cloud-refresh");
        let services = test_services();
        let mocks = Mocks::sample();
        let mut app = test_app(services.clone(), dir.clone());
        let (idx, tab) = cloud(&mut app);
        let env = kludge_tab_cloud::mock::configured_env("refresh").with_overrides(
            &[],
            vec![
                (
                    "ELASTICACHE_CACHES".into(),
                    "orders=cache-1.x.cache.amazonaws.com:6379".into(),
                ),
                ("VALKEY_USER".into(), "app".into()),
            ],
        );
        tab.install_for_tests(mocks.backends(), env);
        let scans = |m: &Mocks| {
            m.kv.calls
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .filter(|c| c.starts_with("SCAN "))
                .count()
        };
        let until = |app: &mut App, what: &dyn Fn(&mut App) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(60);
            while !what(app) {
                app.poll_async();
                assert!(Instant::now() < deadline, "never happened");
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        let idle = |a: &mut App, n: usize| scans(&mocks) >= n && cloud(a).1.in_flight() == 0;
        app.activate(idx);
        until(&mut app, &|a| idle(a, 1));
        // Connect the [aws] row.
        press(&mut app, KeyCode::Char('['), NONE);
        press(&mut app, KeyCode::Char('g'), NONE);
        until(&mut app, &|a| {
            let at = cloud(a).1.valkey_place(Focus::Left).0;
            at.as_deref() == Some("aws:orders") || {
                press(a, KeyCode::Char('j'), NONE);
                false
            }
        });
        // A connect is two SCANs: the sample page, then its first group.
        let n0 = scans(&mocks);
        press(&mut app, KeyCode::Enter, NONE);
        until(&mut app, &|a| idle(a, n0 + 2));
        let (_, conn, epoch) = cloud(&mut app).1.valkey_place(Focus::Middle);
        assert_eq!(conn.as_deref(), Some("aws:orders"));
        // The keys: a cursor, a value open, back in the keys.
        for _ in 0..3 {
            press(&mut app, KeyCode::Char('j'), NONE);
        }
        press(&mut app, KeyCode::Enter, NONE);
        until(&mut app, &|a| {
            idle(a, n0 + 2) && cloud(a).1.detail_rows().is_some()
        });
        press(&mut app, KeyCode::Char('['), NONE);
        let place = |a: &mut App, f: Focus| {
            let t = cloud(a).1;
            (t.focus(), t.pane_state(f), t.valkey_place(f))
        };
        let before = place(&mut app, Focus::Middle);
        assert_eq!(before.0, Focus::Middle);
        let n = scans(&mocks);
        press(&mut app, KeyCode::Char('R'), NONE);
        until(&mut app, &|a| idle(a, n + 1));
        assert_eq!(place(&mut app, Focus::Middle), before, "R in the keys");
        assert_eq!(scans(&mocks), n + 1);

        // The detail: its value again, no SCAN.
        press(&mut app, KeyCode::Char(']'), NONE);
        assert_eq!(cloud(&mut app).1.focus(), Focus::Detail);
        press(&mut app, KeyCode::Char('R'), NONE);
        until(&mut app, &|a| cloud(a).1.in_flight() == 0);
        assert_eq!(cloud(&mut app).1.focus(), Focus::Detail);
        assert_eq!(scans(&mocks), n + 1, "R in the detail runs no SCAN");
        assert_eq!(
            cloud(&mut app).1.valkey_place(Focus::Middle),
            before.2,
            "R in the detail"
        );

        // The left pane, on a namespace node, a connection stored meanwhile.
        press(&mut app, KeyCode::Char('['), NONE);
        press(&mut app, KeyCode::Char('['), NONE);
        until(&mut app, &|a| {
            let at = cloud(a).1.valkey_place(Focus::Left).0;
            at.as_deref() == Some("user:") || {
                press(a, KeyCode::Char('j'), NONE);
                false
            }
        });
        // The new connection is a row above the tree: the left cursor stays
        // on its node by name (one row down), the keys' cursor where it was.
        let row = |a: &mut App| {
            let t = cloud(a).1;
            (
                t.focus(),
                t.valkey_place(Focus::Left),
                t.pane_state(Focus::Left).map(|(c, _)| c),
                t.pane_state(Focus::Middle),
            )
        };
        let before = row(&mut app);
        ConnStore::new(services.kv.clone())
            .save(
                &ValkeyConn::from_url("local", "redis://10.1.1.1:7000", ConnAuth::Manual).unwrap(),
            )
            .unwrap();
        press(&mut app, KeyCode::Char('R'), NONE);
        until(&mut app, &|a| {
            idle(a, n + 2) && cloud(a).1.valkey_connections().len() == 1
        });
        let after = row(&mut app);
        assert_eq!(
            (after.0, &after.1, after.2, after.3),
            (before.0, &before.1, before.2.map(|c| c + 1), before.3),
            "R in the left pane"
        );
        let (_, conn, after) = cloud(&mut app).1.valkey_place(Focus::Left);
        assert_eq!(
            (conn.as_deref(), after),
            (Some("aws:orders"), epoch),
            "no connect"
        );
        assert_eq!(scans(&mocks), n + 2, "one SCAN");
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[cfg(test)]
mod search_tests {
    use super::test_support::*;
    use super::*;

    const NONE: KeyModifiers = KeyModifiers::NONE;

    /// `:grep --root <dir>` (`TabAction::OpenSearch { root }` lands in
    /// `open_search`) opens
    /// over that folder; the session remembers roots and the F7 filter
    /// across opens, and another session doesn't see them.
    #[test]
    fn grep_root_and_the_search_session_outlive_one_open() {
        let dir = crate::search::test_dir("grep-root");
        std::fs::create_dir_all(dir.join("other")).unwrap();
        let services = test_services();
        let mut app = test_app(services.clone(), dir.clone());
        let base = kludge_agents::coder::find_repo_root(&dir);
        app.set_active(1);
        app.open_search(
            SearchMode::Text,
            Some("needle".into()),
            Some(format!("{}/other", dir.display())),
        );
        let m = app.search.as_ref().expect("opened");
        assert_eq!(m.root, dir.join("other"));
        assert_eq!(m.query, "needle");
        assert_eq!(m.session.recent_roots[0], dir.join("other"));
        // A bad --root falls back to the tab's root and says why.
        press(&mut app, KeyCode::Esc, NONE);
        app.open_search(SearchMode::Text, None, Some("no/such/dir".into()));
        let m = app.search.as_ref().unwrap();
        assert_eq!(m.root, base);
        let notice = m.notice.as_deref().unwrap_or_default();
        assert!(notice.starts_with("--root: not a folder"), "{notice}");
        // The F7 filter survives a close and reopen.
        press(&mut app, KeyCode::F(7), NONE);
        for c in "py".chars() {
            press(&mut app, KeyCode::Char(c), NONE);
        }
        press(&mut app, KeyCode::Enter, NONE);
        press(&mut app, KeyCode::Esc, NONE);
        assert!(app.search.is_none());
        press(&mut app, KeyCode::F(3), NONE);
        let m = app.search.as_ref().unwrap();
        assert_eq!(m.session.filter.types, vec!["py"]);
        assert_eq!(m.chips(), vec!["t:py"]);
        assert_eq!(m.session.recent_roots[0], dir.join("other"));
        // Per session: a second terminal starts clean.
        let mut other = test_app(services, dir.clone());
        other.set_active(1);
        press(&mut other, KeyCode::F(3), NONE);
        assert!(other.search.as_ref().unwrap().chips().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Plan test 10: with the modal open nothing leaks to the shell or
    /// the tab; `Tab` cycles the mode keeping the query; `Esc` closes.
    #[test]
    fn the_open_modal_owns_every_key() {
        let dir = crate::search::test_dir("keys");
        let mut app = test_app(test_services(), dir.clone());
        app.set_active(1);
        // F3 opens it from the shell.
        press(&mut app, KeyCode::F(3), NONE);
        let m = app.search.as_ref().expect("F3 opens the modal");
        assert_eq!(m.mode, SearchMode::Files);
        assert_eq!(m.root, kludge_agents::coder::find_repo_root(&dir));

        press(&mut app, KeyCode::Char('q'), NONE);
        assert!(!app.quit, "q must not quit");
        press(&mut app, KeyCode::Char('1'), NONE);
        assert_eq!(app.active, 1, "1 must not switch tabs");
        press(&mut app, KeyCode::Char(' '), NONE);
        assert!(!app.leader.is_pending(), "Space must not arm the leader");
        press(&mut app, KeyCode::Char('?'), NONE);
        assert!(app.help.is_none(), "? is query text here");
        // F1 is the modal's own help key: the `?` modal opens over it and
        // `Esc` there gives the search back as it was.
        press(&mut app, KeyCode::F(1), NONE);
        assert!(app.help.is_some(), "F1 opens help over the modal");
        assert!(app.search.is_some(), "the search stays open under it");
        press(&mut app, KeyCode::Esc, NONE);
        assert!(app.help.is_none());
        press(&mut app, KeyCode::Char('i'), NONE);
        assert!(!app.chat_focused, "i must not focus chat");
        assert_eq!(app.search.as_ref().unwrap().query, "q1 ?i");

        press(&mut app, KeyCode::Tab, NONE);
        let m = app.search.as_ref().unwrap();
        assert_eq!(m.mode, SearchMode::Text);
        assert_eq!(m.query, "q1 ?i");
        assert_eq!(app.active, 1, "Tab cycles the mode, not the tabs");

        press(&mut app, KeyCode::Esc, NONE);
        assert!(app.search.is_none());
        assert_eq!(app.active, 1);
        assert!(!app.quit);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// `F1` in the modal opens the `?` modal on the current mode's
    /// "Workspace search - <mode>" section - in every mode, under a form
    /// too - and closing it leaves the search, query and mode, as it was.
    #[test]
    fn f1_opens_help_on_the_modes_section() {
        let dir = crate::search::test_dir("f1-help");
        let mut app = test_app(test_services(), dir.clone());
        app.set_active(1);
        press(&mut app, KeyCode::F(3), NONE);
        for c in "abc".chars() {
            press(&mut app, KeyCode::Char(c), NONE);
        }
        for (mode, title) in [
            (SearchMode::Files, "Workspace search - Files"),
            (SearchMode::Text, "Workspace search - Text"),
            (SearchMode::Vector, "Workspace search - Vector"),
            (SearchMode::Rag, "Workspace search - RAG"),
            (SearchMode::Ask, "Workspace search - Ask"),
        ] {
            assert_eq!(app.search.as_ref().unwrap().mode, mode);
            press(&mut app, KeyCode::F(1), NONE);
            let help = app.help.as_ref().expect("F1 opens help");
            assert_eq!(help.categories[help.category], title, "{mode:?}");
            assert_eq!(help.cursor, 0);
            // Keys go to the help while it is up, not the query.
            press(&mut app, KeyCode::Char('j'), NONE);
            assert_eq!(app.search.as_ref().unwrap().query, "abc");
            press(&mut app, KeyCode::Esc, NONE);
            assert!(app.help.is_none(), "Esc closes the help");
            let m = app.search.as_ref().expect("the search is still open");
            assert_eq!((m.mode, m.query.as_str()), (mode, "abc"));
            press(&mut app, KeyCode::Tab, NONE);
        }
        // Under the F7 form too; the form is still there afterwards.
        press(&mut app, KeyCode::F(7), NONE);
        press(&mut app, KeyCode::F(1), NONE);
        let help = app.help.as_ref().expect("F1 under a form");
        assert_eq!(help.categories[help.category], "Workspace search - Files");
        press(&mut app, KeyCode::Esc, NONE);
        assert!(app.search.as_ref().unwrap().overlay.is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_editor_chord_actions_open_the_modal() {
        let dir = crate::search::test_dir("chord");
        let mut app = test_app(test_services(), dir.clone());
        // Shell leader on a non-capturing tab.
        press(&mut app, KeyCode::Char(' '), NONE);
        press(&mut app, KeyCode::Char('/'), NONE);
        assert_eq!(app.search.as_ref().map(|m| m.mode), Some(SearchMode::Text));
        press(&mut app, KeyCode::Esc, NONE);
        press(&mut app, KeyCode::Char(' '), NONE);
        press(&mut app, KeyCode::Char('f'), NONE);
        assert_eq!(app.search.as_ref().map(|m| m.mode), Some(SearchMode::Files));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Plan test 11: `open_path_at(path, 12, 5)` puts the Editor's cursor
    /// at `(11, 4)`, via the shell's `OpenAt` route.
    #[test]
    fn open_at_lands_in_the_editor_at_the_line() {
        let dir = crate::search::test_dir("openat");
        let file = dir.join("notes.txt");
        let body: String = (1..=20).map(|i| format!("line {i} with some text\n")).collect();
        std::fs::write(&file, body).unwrap();
        let mut app = test_app(test_services(), dir.clone());
        let ed = *app.roles.get(&TabRole::Editor).expect("editor tab");
        app.set_active(app.roles[&TabRole::Explorer]);
        assert_ne!(app.active, ed);
        app.open_at(OpenTarget {
            path: file.clone(),
            line: Some(12),
            col: Some(5),
        });
        assert_eq!(app.active, ed, "OpenAt activates the editor");
        let editor = app.tab_mut(ed)
            .as_any_mut()
            .and_then(|a| a.downcast_mut::<EditorTab>())
            .unwrap();
        assert_eq!(editor.cursor(), Some((11, 4)));
        // And the trait method directly, on another line.
        editor.open_path_at(&file, Some(3), None);
        assert_eq!(editor.cursor(), Some((2, 0)));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Plan test 13: a modal open in session A has no effect on session
    /// B over the same `Services` — B's `search` stays `None`, its frame
    /// is unchanged, and an Ask in A writes nothing to the shared chat.
    #[test]
    fn a_modal_in_one_session_leaves_another_untouched() {
        let dir = crate::search::test_dir("iso");
        std::fs::write(dir.join("a.txt"), "hello\n").unwrap();
        let s = test_services();
        let mut a = test_app(s.clone(), dir.clone());
        let mut b = test_app(s.clone(), dir.clone());
        let before = snapshot(&mut b, 120, 40);
        let transcript = s.chat.lock().unwrap_or_else(|e| e.into_inner()).transcript_len();

        press(&mut a, KeyCode::F(3), NONE);
        for c in "hel".chars() {
            press(&mut a, KeyCode::Char(c), NONE);
        }
        // Ask in A (Files -> Text -> Vector -> RAG -> Ask).
        for _ in 0..4 {
            press(&mut a, KeyCode::Tab, NONE);
        }
        assert_eq!(a.search.as_ref().unwrap().mode, SearchMode::Ask);
        press(&mut a, KeyCode::Enter, NONE);
        let deadline = Instant::now() + Duration::from_secs(10);
        while a.search.as_ref().unwrap().in_flight() && Instant::now() < deadline {
            a.search.as_mut().unwrap().poll();
            std::thread::sleep(Duration::from_millis(10));
        }
        let a_frame = snapshot(&mut a, 120, 40);

        assert!(a.search.is_some());
        assert!(b.search.is_none(), "B has no modal");
        let after = snapshot(&mut b, 120, 40);
        assert_eq!(before, after, "B's screen is unchanged");
        assert_ne!(a_frame, after, "A shows its modal");
        let now = s.chat.lock().unwrap_or_else(|e| e.into_inner()).transcript_len();
        assert_eq!(now, transcript, "Ask wrote nothing to the shared chat");
        let _ = std::fs::remove_dir_all(dir);
    }

    fn finished_ask(app: &mut App, status: crate::search::ask::AskStatus) {
        press(app, KeyCode::F(3), NONE);
        let m = app.search.as_mut().expect("modal");
        while m.mode != SearchMode::Ask {
            m.handle_key(crossterm::event::KeyEvent::new(KeyCode::Tab, NONE));
        }
        m.ask.last_asked = Some("where is the leader?".into());
        m.ask.answer = "In resolve_leader [1].".into();
        m.ask.sources = vec![kludge_kg::Section {
            kind: kludge_kg::SectionKind::Chunk,
            header: "--- r/src/app.rs:40-72  function resolve_leader ---".into(),
            body: "fn resolve_leader() {}".into(),
            tokens: 12,
            anchor: Some(kludge_kg::Anchor {
                repo_root: "/r".into(),
                path: "src/app.rs".into(),
                line: 40,
                symbol: "resolve_leader".into(),
            }),
        }];
        m.ask.status = status;
    }

    /// F2 on a finished Ask: modal closed, chat focused, one queued
    /// context on *this* view with question + answer + source refs, and
    /// nothing in the shared transcript or in another session's view.
    #[test]
    fn f2_sends_a_finished_ask_to_this_sessions_chat() {
        let dir = crate::search::test_dir("f2");
        let s = test_services();
        let mut a = test_app(s.clone(), dir.clone());
        let b = test_app(s.clone(), dir.clone());
        let transcript = s.chat.lock().unwrap_or_else(|e| e.into_inner()).transcript_len();
        finished_ask(&mut a, crate::search::ask::AskStatus::Done);
        assert!(a.search.as_ref().unwrap().can_send_to_chat());

        press(&mut a, KeyCode::F(2), NONE);
        assert!(a.search.is_none(), "F2 closes the modal");
        assert!(a.chat_focused, "F2 focuses the chat input");
        let q = a.chat_view.pending_attachments();
        assert_eq!(q.len(), 1);
        let Attachment::Text { label, body } = &q[0] else {
            panic!("expected a text attachment");
        };
        assert!(label.contains("where is the leader?"), "{label}");
        assert!(body.contains("Question: where is the leader?"), "{body}");
        assert!(body.contains("In resolve_leader [1]."), "{body}");
        assert!(
            body.contains("[1] r/src/app.rs:40-72 function resolve_leader"),
            "{body}"
        );

        assert!(b.chat_view.pending_attachments().is_empty(), "B sees nothing queued");
        let now = s.chat.lock().unwrap_or_else(|e| e.into_inner()).transcript_len();
        assert_eq!(now, transcript, "nothing enters the shared transcript");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn f2_before_the_answer_is_done_is_a_no_op() {
        let dir = crate::search::test_dir("f2wait");
        let mut app = test_app(test_services(), dir.clone());
        for st in [
            crate::search::ask::AskStatus::Working,
            crate::search::ask::AskStatus::Failed("boom".into()),
        ] {
            finished_ask(&mut app, st);
            press(&mut app, KeyCode::F(2), NONE);
            assert!(app.search.is_some(), "the modal stays open");
            assert!(!app.chat_focused);
            assert!(app.chat_view.pending_attachments().is_empty());
            press(&mut app, KeyCode::Esc, NONE);
        }
        // F2 in another mode: swallowed, never reaches the shell.
        press(&mut app, KeyCode::F(3), NONE);
        press(&mut app, KeyCode::F(2), NONE);
        assert!(app.search.is_some());
        assert!(!app.chat_focused);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// RAG's `d` / `w` close the modal and run the command on this
    /// session's chat (the chat comes into view; the line lands in the
    /// transcript); `F2` queues the pack on this view only.
    #[test]
    fn rag_keys_run_chat_commands_and_f2_queues_the_pack() {
        let dir = crate::search::test_dir("rag-app");
        let s = test_services();
        let mut a = test_app(s.clone(), dir.clone());
        let b = test_app(s.clone(), dir.clone());
        let open = |app: &mut App| {
            press(app, KeyCode::F(3), NONE);
            let m = app.search.as_mut().expect("modal");
            while m.mode != SearchMode::Rag {
                m.handle_key(crossterm::event::KeyEvent::new(KeyCode::Tab, NONE));
            }
            for c in "retry client".chars() {
                m.handle_key(crossterm::event::KeyEvent::new(KeyCode::Char(c), NONE));
            }
            let n = crate::search::rag::sample_neighbourhood(&m.root);
            m.show_rag(
                m.run_key(),
                crate::search::rag::RagOutcome::Found(Box::new(n)),
            );
        };
        open(&mut a);
        press(&mut a, KeyCode::Down, NONE);
        let before = s.chat.lock().unwrap_or_else(|e| e.into_inner()).transcript_len();
        press(&mut a, KeyCode::Char('d'), NONE);
        assert!(a.search.is_none(), "d closes the modal");
        assert!(a.chat_focused, "the chat comes into view");
        let after = s.chat.lock().unwrap_or_else(|e| e.into_inner()).transcript_len();
        assert!(after > before, "!design ran on the chat");

        a.chat_focused = false;
        open(&mut a);
        press(&mut a, KeyCode::F(2), NONE);
        assert!(a.search.is_none());
        let q = a.chat_view.pending_attachments();
        assert_eq!(q.len(), 1);
        let Attachment::Text { label, body } = &q[0] else {
            panic!("expected a text attachment");
        };
        assert!(label.starts_with("RAG (2 snippets"), "{label}");
        assert!(body.contains("(decision, linked) ---"), "{body}");
        assert!(
            b.chat_view.pending_attachments().is_empty(),
            "B sees nothing queued"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Vector's `Enter`: a code row opens the Editor at the chunk's line;
    /// a note row brings Notes forward on that note.
    #[test]
    fn vector_enter_opens_code_in_the_editor_and_notes_in_notes() {
        use crate::search::vector::{VecKind, VecRow, VectorOutcome};
        let dir = crate::search::test_dir("vec-app");
        let file = dir.join("auth.py");
        let body: String = (1..=20).map(|i| format!("line {i}\n")).collect();
        std::fs::write(&file, body).unwrap();
        let s = test_services();
        s.vec
            .upsert(
                kludge_storage::NOTES_TABLE,
                &[kludge_storage::VectorRow {
                    id: "n-auth".into(),
                    embedding: vec![0.25; 16],
                    payload: serde_json::json!({
                        "title": "Token rotation",
                        "body_md": "rotate weekly",
                        "tags": [],
                        "created_at": 1,
                        "updated_at": 1,
                    }),
                }],
            )
            .unwrap();
        let mut app = test_app(s, dir.clone());
        let rows = vec![
            VecRow {
                score: 0.7,
                kind: VecKind::Code {
                    repo_root: dir.display().to_string(),
                    path: "auth.py".into(),
                    start: 7,
                    end: 12,
                    symbol: None,
                },
            },
            VecRow {
                score: 0.6,
                kind: VecKind::Note {
                    id: "n-auth".into(),
                    title: "Token rotation".into(),
                    body: "rotate weekly".into(),
                },
            },
        ];
        let open = |app: &mut App, selected: usize| {
            press(app, KeyCode::F(3), NONE);
            // Files -> Text -> Vector, through the shell's key path.
            press(app, KeyCode::Tab, NONE);
            press(app, KeyCode::Tab, NONE);
            let m = app.search.as_mut().expect("modal");
            assert_eq!(m.mode, SearchMode::Vector);
            m.show_vector(m.run_key(), VectorOutcome::Found(rows.clone()));
            m.selected = selected;
        };
        open(&mut app, 0);
        press(&mut app, KeyCode::Enter, NONE);
        assert!(app.search.is_none(), "Enter closes the modal");
        let ed = *app.roles.get(&TabRole::Editor).expect("editor tab");
        assert_eq!(app.active, ed, "the Editor comes forward");
        let editor = app
            .tab_mut(ed)
            .as_any_mut()
            .and_then(|a| a.downcast_mut::<EditorTab>())
            .unwrap();
        assert_eq!(editor.cursor(), Some((6, 0)), "at the chunk's first line");

        open(&mut app, 1);
        press(&mut app, KeyCode::Enter, NONE);
        assert!(app.search.is_none());
        #[cfg(feature = "tab-notes")]
        {
            assert_eq!(app.active_tab_name(), "Notes");
            let idx = app.active;
            let ctx = app.tab_mut(idx).chat_context().expect("a context");
            assert!(
                ctx.attachments.iter().any(|a| matches!(
                    a,
                    Attachment::Text { label, .. } if label == "note: Token rotation"
                )),
                "{:?}",
                ctx.summary
            );
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// F4 opens the palette even from an input-capturing editor buffer.
    #[test]
    fn f4_opens_the_palette_from_inside_an_editor_buffer() {
        let dir = crate::search::test_dir("f4");
        let file = dir.join("a.txt");
        std::fs::write(&file, "hello\n").unwrap();
        let mut app = test_app(test_services(), dir.clone());
        app.open_at(OpenTarget {
            path: file,
            line: Some(1),
            col: None,
        });
        assert!(app.tab_mut(app.active).captures_input(), "a buffer captures input");
        press(&mut app, KeyCode::F(4), NONE);
        assert!(app.palette.is_some(), "F4 opens the palette");
        // Alt+P no longer does anything at the shell level.
        app.palette = None;
        press(&mut app, KeyCode::Char('p'), KeyModifiers::ALT);
        assert!(app.palette.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// `<leader> 3` from the Files tab jumps to tab 3; Alt+3 doesn't.
    #[test]
    fn leader_digit_jumps_tabs_from_the_files_tab() {
        let dir = crate::search::test_dir("ldigit");
        let mut app = test_app(test_services(), dir.clone());
        let files = app.roles[&TabRole::Explorer];
        app.set_active(files);
        assert!(!app.tab_mut(files).captures_input());
        press(&mut app, KeyCode::Char('3'), KeyModifiers::ALT);
        assert_eq!(app.active, files, "Alt+3 is not a kludge binding");
        press(&mut app, KeyCode::Char(' '), NONE);
        press(&mut app, KeyCode::Char('3'), NONE);
        assert_eq!(app.active, 2);
        assert!(!app.leader.is_pending());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Not a gate: the idle-cost measurement. Runs the real session loop
    /// against a counting frontend, opens the modal, types, then goes
    /// quiet for 10 s and counts frames drawn in that quiet stretch.
    /// `KLUDGE_BENCH_ROOT` picks the workspace (default: this repo).
    #[test]
    #[ignore]
    fn measure_idle_redraws_with_the_modal_open() {
        let root = std::env::var("KLUDGE_BENCH_ROOT")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."));
        for open in [false, true] {
            let mut app = test_app(test_services(), root.clone());
            let mut script = Vec::new();
            if open {
                script.push((Duration::from_millis(100), KeyCode::F(3)));
                for (i, c) in "app".chars().enumerate() {
                    script.push((Duration::from_millis(300 + 100 * i as u64), KeyCode::Char(c)));
                }
            } else {
                script.push((Duration::from_millis(100), KeyCode::Char('j')));
            }
            let mut fe = CountingFrontend::new(script, Duration::from_secs(13));
            app.run(&mut fe).unwrap();
            // Quiet stretch: from 3 s (last key + the 1.5 s settle window
            // + slack for the walk) to the end.
            let quiet = fe.draws.iter().filter(|t| **t >= Duration::from_secs(3)).count();
            eprintln!(
                "modal_open={open} total_draws={} draws_in_quiet_10s={quiet} files={}",
                fe.draws.len(),
                app.search.as_ref().map_or(0, |m| m.files.paths.len())
            );
            if open {
                assert_eq!(quiet, 0, "an idle modal must not redraw");
            }
        }
    }

    /// Process CPU time (user + system) so far.
    fn cpu_time() -> Duration {
        let mut ru: libc::rusage = unsafe { std::mem::zeroed() };
        unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut ru) };
        let tv = |t: libc::timeval| {
            Duration::from_secs(t.tv_sec as u64) + Duration::from_micros(t.tv_usec as u64)
        };
        tv(ru.ru_utime) + tv(ru.ru_stime)
    }

    /// Not a gate: the idle cost of polling every built tab (4.1.0),
    /// measured two ways on this repo. (1) `poll_async` alone, 20k calls
    /// per configuration, ns each. (2) The real session loop idle for
    /// 10 s after one key, process CPU time as a share of wall time.
    /// Three configurations: the start tab only (one built tab), every
    /// tab built with the HTTP tab in front, and every tab built with a
    /// file open in the Editor in front. Run alone:
    /// `cargo test -p kludge-core --release -- --ignored --exact
    /// app::search_tests::measure_idle_cpu_with_every_tab_built --nocapture`.
    #[test]
    #[ignore]
    fn measure_idle_cpu_with_every_tab_built() {
        let root = std::env::var("KLUDGE_BENCH_ROOT")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."));
        for (label, build_all, front, file) in [
            ("start tab only", false, None, None),
            ("every tab built, HTTP in front", true, Some("HTTP"), None),
            ("start tab only, Editor + Cargo.toml (no LSP)", false, Some("Editor"), Some("Cargo.toml")),
            ("every tab built, Editor + Cargo.toml (no LSP)", true, Some("Editor"), Some("Cargo.toml")),
            (
                "every tab built, Editor + app.rs (rust-analyzer)",
                true,
                Some("Editor"),
                Some("crates/kludge-core/src/app.rs"),
            ),
        ] {
            let mut app = test_app(test_services(), root.clone());
            if build_all {
                for i in 0..app.tabs.len() {
                    app.set_active(i);
                }
            }
            if let Some(file) = file {
                app.perform_action(TabAction::OpenInEditorTab(root.join(file)), &mut NoTtyFe)
                    .unwrap();
            }
            if let Some(name) = front {
                app.activate_named(name);
            }
            let built = app.tabs.iter().filter(|s| s.is_built()).count();
            // Let the build-time work (indexing, LSP start, walks) land.
            let settle = Instant::now();
            while app.poll_async() && settle.elapsed() < Duration::from_secs(30) {
                std::thread::sleep(Duration::from_millis(10));
            }

            // (1) poll_async alone.
            let n = 20_000u32;
            let t0 = Instant::now();
            for _ in 0..n {
                app.poll_async();
            }
            let per_poll = t0.elapsed() / n;

            // (2) the real loop, idle 10 s after one key at 100 ms.
            let script = vec![(Duration::from_millis(100), KeyCode::Char('k'))];
            let mut fe = CountingFrontend::new(script, Duration::from_secs(10));
            let cpu0 = cpu_time();
            let wall0 = Instant::now();
            app.run(&mut fe).unwrap();
            let cpu = cpu_time() - cpu0;
            let wall = wall0.elapsed();
            let quiet = fe.draws.iter().filter(|t| **t >= Duration::from_secs(3)).count();
            eprintln!(
                "{label}: built={built} poll_async={per_poll:?} loop_cpu={cpu:?} over {wall:?} \
                 = {:.2}% cpu, draws={} draws_in_quiet_7s={quiet}",
                100.0 * cpu.as_secs_f64() / wall.as_secs_f64(),
                fe.draws.len(),
            );
        }
    }

    struct NoTtyFe;

    impl Frontend for NoTtyFe {
        fn draw(&mut self, _: &mut App) -> std::io::Result<()> {
            Ok(())
        }
        fn next_event(&mut self, _: Duration) -> std::io::Result<Option<Event>> {
            Ok(None)
        }
        fn run_op(&mut self, _: ClientOp) -> std::io::Result<crate::frontend::OpOutcome> {
            Ok(Default::default())
        }
    }

    struct CountingFrontend {
        term: ratatui::Terminal<ratatui::backend::TestBackend>,
        script: std::collections::VecDeque<(Duration, KeyCode)>,
        start: Instant,
        until: Duration,
        draws: Vec<Duration>,
    }

    impl CountingFrontend {
        fn new(script: Vec<(Duration, KeyCode)>, until: Duration) -> Self {
            Self {
                term: ratatui::Terminal::new(ratatui::backend::TestBackend::new(160, 48)).unwrap(),
                script: script.into(),
                start: Instant::now(),
                until,
                draws: Vec::new(),
            }
        }
    }

    impl Frontend for CountingFrontend {
        fn draw(&mut self, app: &mut App) -> std::io::Result<()> {
            self.draws.push(self.start.elapsed());
            let _ = self.term.draw(|f| app.render(f));
            Ok(())
        }
        fn next_event(&mut self, timeout: Duration) -> std::io::Result<Option<Event>> {
            let now = self.start.elapsed();
            if let Some(&(at, code)) = self.script.front() {
                if at <= now {
                    self.script.pop_front();
                    return Ok(Some(Event::Key(crossterm::event::KeyEvent::new(
                        code,
                        KeyModifiers::NONE,
                    ))));
                }
                std::thread::sleep(timeout.min(at - now));
            } else {
                std::thread::sleep(timeout);
            }
            Ok(None)
        }
        fn run_op(&mut self, _op: ClientOp) -> std::io::Result<crate::frontend::OpOutcome> {
            Ok(Default::default())
        }
        fn finished(&self) -> bool {
            self.start.elapsed() >= self.until
        }
    }
}

/// The glyph guard: every screen and overlay, rendered into a
/// `TestBackend`, may draw only ASCII and box-drawing / block elements
/// (U+2500–U+259F). Anything else can render wider than its one cell in
/// the user's terminal and push that row's right-hand border out.
#[cfg(test)]
mod glyph_guard_tests {
    use super::test_support::*;
    use super::*;

    const NONE: KeyModifiers = KeyModifiers::NONE;
    const W: u16 = 120;
    const H: u16 = 40;

    /// A frontend with no server behind it (the switcher's standalone
    /// list).
    struct GuardFe;

    impl Frontend for GuardFe {
        fn draw(&mut self, _: &mut App) -> std::io::Result<()> {
            Ok(())
        }
        fn next_event(&mut self, _: Duration) -> std::io::Result<Option<Event>> {
            Ok(None)
        }
        fn run_op(&mut self, _: ClientOp) -> std::io::Result<crate::frontend::OpOutcome> {
            Ok(Default::default())
        }
    }

    fn allowed(c: char) -> bool {
        c.is_ascii() || ('\u{2500}'..='\u{259F}').contains(&c)
    }

    fn row_text(buf: &ratatui::buffer::Buffer, y: u16) -> String {
        (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect()
    }

    /// A small hermetic workspace: a Rust file and a README, plus —
    /// when `git` is on PATH — a repo with two commits, a staged
    /// change, an unstaged change and an untracked file, so every Git
    /// pane has rows. Returns whether the repo was created.
    fn workspace(dir: &std::path::Path) -> bool {
        std::fs::create_dir_all(dir.join("src")).unwrap();
        let main_rs =
            "fn main() {\n    let x = 1;\n    if x > 0 {\n        println!(\"hi\");\n    }\n}\n";
        std::fs::write(dir.join("src/main.rs"), main_rs).unwrap();
        std::fs::write(dir.join("README.md"), "# guard\n").unwrap();
        let git = |args: &[&str]| {
            std::process::Command::new("git")
                .args([
                    "-c",
                    "user.name=guard",
                    "-c",
                    "user.email=guard@example.invalid",
                ])
                .args(["-c", "commit.gpgsign=false"])
                .args(args)
                .current_dir(dir)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|s| s.success())
        };
        let repo = git(&["init", "-q", "-b", "main"])
            && git(&["add", "."])
            && git(&["commit", "-q", "-m", "init: readme and main"]);
        if !repo {
            return false;
        }
        std::fs::write(dir.join("notes.txt"), "one\ntwo\n").unwrap();
        let ok = git(&["add", "notes.txt"]) && git(&["commit", "-q", "-m", "add notes"]);
        std::fs::write(dir.join("README.md"), "# guard\n\nstaged line\n").unwrap();
        let ok = ok && git(&["add", "README.md"]);
        std::fs::write(dir.join("notes.txt"), "one\ntwo\nthree\n").unwrap();
        std::fs::write(dir.join("untracked.txt"), "new\n").unwrap();
        ok
    }

    fn screen_text(buf: &ratatui::buffer::Buffer) -> String {
        (0..buf.area.height)
            .map(|y| row_text(buf, y) + "\n")
            .collect()
    }

    /// Tick the way `App::run` does (`poll_async`, no keys) until the
    /// rendered screen satisfies `done`, or `secs` pass. Returns the
    /// last snapshot either way — a timeout still gets checked.
    fn settle(app: &mut App, secs: u64, done: impl Fn(&str) -> bool) -> ratatui::buffer::Buffer {
        let deadline = Instant::now() + Duration::from_secs(secs);
        loop {
            app.poll_async();
            let buf = snapshot(app, W, H);
            if done(&screen_text(&buf)) || Instant::now() > deadline {
                return buf;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// [`settle`] waiting on the state `done` reads, not on the clock: the
    /// 60 s deadline only catches a hang, and reaching it fails with the
    /// screen (CLAUDE.md: a test waits on state it controls). The Git
    /// screens' async refreshes ran past a 5 s deadline under the full
    /// suite's load and were captured mid-refresh (`git:log-graph` showed
    /// `refreshing...`); two conditions that no longer held (a review of
    /// another file, a collapsed one) had been timing out silently.
    fn settle_until(app: &mut App, done: impl Fn(&str) -> bool) -> ratatui::buffer::Buffer {
        let buf = settle(app, 60, &done);
        assert!(done(&screen_text(&buf)), "settle_until: not reached in 60 s:\n{}", screen_text(&buf));
        buf
    }

    fn type_str(app: &mut App, s: &str) {
        for c in s.chars() {
            let code = if c == '\n' {
                KeyCode::Enter
            } else {
                KeyCode::Char(c)
            };
            press(app, code, NONE);
        }
    }

    fn tab_named(app: &App, name: &str) -> Option<usize> {
        app.tabs.iter().position(|t| t.name() == name)
    }

    /// The guard's config: the defaults (whitespace decorations on),
    /// made hermetic — embeddings off so the help modal's semantic pass
    /// and the notes index never reach for a local ollama, and a
    /// `commit`-role drafter on a closed loopback port so the Git
    /// commit editor's LLM draft fails fast instead of calling out.
    fn guard_config() -> Config {
        let mut config = Config::default();
        config.router.embeddings.backend = kludge_config::EmbeddingBackend::Disabled;
        config.agents.push(kludge_config::AgentConfig {
            name: "guard".into(),
            kind: "ollama".into(),
            roles: vec!["commit".into()],
            endpoint: Some("http://127.0.0.1:9".into()),
            model: Some("none".into()),
            ..Default::default()
        });
        config
    }

    /// Two notes straight into the vector store — saving through the
    /// tab needs an embedding, and the guard runs with embeddings off.
    /// One is pinned and categorised, and links the other (backlinks).
    fn seed_notes(services: &Services) {
        let note = |id: &str, title: &str, body: &str, pinned: bool, category: &str| {
            kludge_storage::VectorRow {
                id: id.into(),
                embedding: vec![0.0; 8],
                payload: serde_json::json!({
                    "title": title,
                    "body_md": body,
                    "tags": ["guard", "ascii"],
                    "pinned": pinned,
                    "attachments": [],
                    "category": category,
                    "created_at": 1_700_000_000_000i64,
                    "updated_at": 1_700_000_000_000i64,
                }),
            }
        };
        services
            .vec
            .upsert(
                "notes/items",
                &[
                    note(
                        "guard000000000001",
                        "Guard note",
                        "# Guard note\n\nSee [[Other note]] and [[guard:src/lib.rs#run]].\n\n- one\n- two\n",
                        true,
                        "work/guard",
                    ),
                    note(
                        "guard000000000002",
                        "Other note",
                        "# Other note\n\nBack to [[Guard note]].\n",
                        false,
                        "",
                    ),
                ],
            )
            .expect("seed notes");
    }

    /// The Git panes' border corners in column 0 sit where
    /// `layout_git` puts them for the guard workspace's counts (3 files,
    /// 1 branch, 2 commits, no stashes, no PRs; Status focused).
    fn assert_git_panes_match_layout(buf: &ratatui::buffer::Buffer) {
        use kludge_tab_git::layout::{LeftPane, PaneCounts, layout_git};
        let at = |y: u16| buf[(0, y)].symbol().to_string();
        let tops: Vec<u16> = (0..buf.area.height)
            .filter(|&y| at(y) == "\u{250c}")
            .collect();
        let bottoms: Vec<u16> = (0..buf.area.height)
            .filter(|&y| at(y) == "\u{2514}")
            .collect();
        let (Some(&y0), Some(&y1)) = (tops.first(), bottoms.last()) else {
            panic!("no git panes in column 0:\n{}", screen_text(buf));
        };
        let panes = Rect::new(0, y0, buf.area.width, y1 - y0 + 1);
        let counts = PaneCounts {
            files: 3,
            branches: 1,
            commits: 2,
            stashes: 0,
            prs: 0,
        };
        let rects = layout_git(panes, counts, Some(LeftPane::Files));
        // Column 0 here (every pane under 180 cols; Branches / Log from
        // 180); the second column (Status / Stashes / PRs) is checked by
        // its corners.
        let want: Vec<u16> = rects[..5].iter().filter(|r| r.x == 0).map(|r| r.y).collect();
        assert_eq!(
            tops, want,
            "pane tops at {}x{}",
            buf.area.width, buf.area.height
        );
        for r in rects[..5].iter().filter(|r| r.x != 0) {
            assert_eq!(buf[(r.x, r.y)].symbol(), "\u{250c}", "pane top at {r:?}");
            let bottom = r.y + r.height - 1;
            assert_eq!(
                buf[(r.x, bottom)].symbol(),
                "\u{2514}",
                "pane bottom at {r:?}"
            );
        }
        let main = rects[5];
        assert_eq!(
            buf[(main.x, main.y)].symbol(),
            "\u{250c}",
            "preview at {main:?}"
        );
    }

    /// Render every screen the guard covers, in order, as
    /// `(name, buffer)`.
    fn screens(dir: &std::path::Path) -> Vec<(String, ratatui::buffer::Buffer)> {
        let has_git = workspace(dir);
        let services = test_services_with(guard_config());
        seed_notes(&services);
        let mut app = test_app(services, dir.to_path_buf());
        let mut out = Vec::new();

        for i in 0..app.tabs.len() {
            app.set_active(i);
            let name = format!("tab{}:{}", i + 1, app.tab_mut(i).name());
            out.push((name, snapshot(&mut app, W, H)));
        }

        // Files: the preview focused (`]`), a vim viewer with a selection.
        // Walk to the first text file (a directory's preview is a list).
        if let Some(&files) = app.roles.get(&TabRole::Explorer) {
            app.set_active(files);
            for _ in 0..12 {
                press(&mut app, KeyCode::Char(']'), NONE);
                let buf = snapshot(&mut app, W, H);
                if screen_text(&buf).contains("read-only") {
                    break;
                }
                press(&mut app, KeyCode::Char('j'), NONE);
            }
            type_str(&mut app, "Vj");
            let buf = snapshot(&mut app, W, H);
            assert!(
                screen_text(&buf).contains("V-LINE read-only"),
                "{}",
                screen_text(&buf)
            );
            out.push(("files:preview-visual".into(), buf));
            press(&mut app, KeyCode::Esc, NONE);
            press(&mut app, KeyCode::Char('['), NONE);
            press(&mut app, KeyCode::Home, NONE);
            // README.md: the rendered markdown preview, then raw (`r`).
            for _ in 0..12 {
                let buf = snapshot(&mut app, W, H);
                if screen_text(&buf).contains(" rendered ") {
                    break;
                }
                press(&mut app, KeyCode::Char('j'), NONE);
            }
            let buf = snapshot(&mut app, W, H);
            let t = screen_text(&buf);
            assert!(t.contains(" rendered ") && !t.contains("# guard"), "{t}");
            out.push(("files:md-preview".into(), buf));
            press(&mut app, KeyCode::Char(']'), NONE);
            press(&mut app, KeyCode::Char('r'), NONE);
            let buf = snapshot(&mut app, W, H);
            assert!(
                screen_text(&buf).contains("# guard"),
                "{}",
                screen_text(&buf)
            );
            out.push(("files:md-raw".into(), buf));
            press(&mut app, KeyCode::Char('r'), NONE);
            press(&mut app, KeyCode::Char('['), NONE);
            press(&mut app, KeyCode::Home, NONE);
            // The live filter (`f`), the sort in the bottom title.
            type_str(&mut app, "fREAD");
            let buf = snapshot(&mut app, W, H);
            let t = screen_text(&buf);
            assert!(t.contains(" filter ") && t.contains("[name]"), "{t}");
            out.push(("files:filter".into(), buf));
            press(&mut app, KeyCode::Esc, NONE);
            // The bookmark list (`'`).
            press(&mut app, KeyCode::Char('\''), NONE);
            let buf = snapshot(&mut app, W, H);
            assert!(screen_text(&buf).contains("bookmarks"), "{}", screen_text(&buf));
            out.push(("files:bookmarks".into(), buf));
            press(&mut app, KeyCode::Esc, NONE);
            // `X`: the typed confirm.
            type_str(&mut app, "Xye");
            let buf = snapshot(&mut app, W, H);
            assert!(screen_text(&buf).contains("delete for good"), "{}", screen_text(&buf));
            out.push(("files:delete-forever".into(), buf));
            press(&mut app, KeyCode::Esc, NONE);
            // `dd` on two marks: the trash confirm with the count.
            type_str(&mut app, "mmdd");
            let buf = snapshot(&mut app, W, H);
            assert!(screen_text(&buf).contains("2 items"), "{}", screen_text(&buf));
            out.push(("files:trash-prompt".into(), buf));
            press(&mut app, KeyCode::Esc, NONE);
            // `r` with the marks: the bulk rename buffer.
            press(&mut app, KeyCode::Char('r'), NONE);
            let buf = snapshot(&mut app, W, H);
            assert!(screen_text(&buf).contains("bulk rename"), "{}", screen_text(&buf));
            out.push(("files:bulk-rename".into(), buf));
            type_str(&mut app, ":q!\n");
            press(&mut app, KeyCode::Char('u'), NONE);
            press(&mut app, KeyCode::Home, NONE);
        }

        // The Git tab reached from the Files tab, the way a user does.
        if has_git && let Some(&git) = app.roles.get(&TabRole::Git) {
            app.set_active(app.roles[&TabRole::Explorer]);
            press(&mut app, KeyCode::Char(char::from(b'1' + git as u8)), NONE);
            // Let the async refresh land so the panes show real
            // branches / status, not the loading placeholders.
            let buf = settle_until(&mut app, |t| {
                !t.to_lowercase().contains("loading") && t.contains("untracked.txt")
            });
            out.push(("git:status".into(), buf));
            // Both proportions of the lazygit-shaped layout: the 34-col
            // minimum column on a small terminal, the 60-col cap on a
            // big one — and the three-column layout from 180 cols.
            for (w, h) in [(100u16, 30u16), (160, 50), (250, 65)] {
                let buf = snapshot(&mut app, w, h);
                assert_git_panes_match_layout(&buf);
                out.push((format!("git:status@{w}x{h}"), buf));
            }
            // A Status file marked (`m`): the `*` gutter and the title's
            // count; `Esc` clears the mark.
            press(&mut app, KeyCode::Char('S'), NONE);
            press(&mut app, KeyCode::Char('m'), NONE);
            let buf = snapshot(&mut app, W, H);
            assert!(
                screen_text(&buf).contains("1 marked"),
                "{}",
                screen_text(&buf)
            );
            out.push(("git:status-marked".into(), buf));
            press(&mut app, KeyCode::Esc, NONE);

            // Log focused, second commit selected: the debounced
            // auto-diff fills the Diff pane with `git show`.
            press(&mut app, KeyCode::Char('L'), NONE);
            press(&mut app, KeyCode::Char('j'), NONE);
            let buf = settle_until(&mut app, |t| {
                t.contains("show:") && !t.to_lowercase().contains("loading")
            });
            out.push(("git:log+diff".into(), buf));
            // The Preview is a vim viewer: a `v` selection and the cursor
            // cell over the diff.
            press(&mut app, KeyCode::Char('D'), NONE);
            type_str(&mut app, "jjwve");
            out.push(("git:preview-visual".into(), snapshot(&mut app, W, H)));
            press(&mut app, KeyCode::Esc, NONE);

            // The commit-message editor, with its (failing) draft. From
            // Status: `c` in the Log pane checks out the commit instead.
            press(&mut app, KeyCode::Char('S'), NONE);
            press(&mut app, KeyCode::Char('c'), NONE);
            let buf = settle_until(&mut app, |t| !t.contains("drafting via"));
            out.push(("git:commit".into(), buf));
            press(&mut app, KeyCode::Esc, NONE);
            type_str(&mut app, ":q!\n");

            // The review view: a Status file (`notes.txt` -> its
            // unstaged work-tree review), a Log commit (the root
            // commit), and that review with a file collapsed.
            press(&mut app, KeyCode::Char('S'), NONE);
            press(&mut app, KeyCode::Enter, NONE);
            let buf = settle_until(&mut app, |t| {
                // The cursor is on `notes.txt` (the mark above advanced it): its
                // unstaged review, the diff rows in.
                t.contains("review: unstaged changes") && t.contains("+ three")
            });
            out.push(("git:review-worktree".into(), buf));
            type_str(&mut app, "jjjwve");
            out.push(("git:review-visual".into(), snapshot(&mut app, W, H)));
            press(&mut app, KeyCode::Esc, NONE);
            type_str(&mut app, "gg");
            // Split layout (`t`): side by side at 160x50 (a 124-column
            // diff pane). The choice carries into the commit review.
            press(&mut app, KeyCode::Char('t'), NONE);
            let buf = snapshot(&mut app, 160, 50);
            assert!(
                screen_text(&buf).contains(" split |"),
                "{}",
                screen_text(&buf)
            );
            out.push(("git:review-worktree-split@160x50".into(), buf));
            press(&mut app, KeyCode::Char('q'), NONE);
            press(&mut app, KeyCode::Char('L'), NONE);
            press(&mut app, KeyCode::Enter, NONE);
            let buf = settle_until(&mut app, |t| {
                // Only the first file opens expanded: README.md's row.
                t.contains("review: commit") && t.contains("+ # guard")
            });
            out.push(("git:review-commit".into(), buf));
            let buf = snapshot(&mut app, 160, 50);
            assert!(
                screen_text(&buf).contains(" split |"),
                "{}",
                screen_text(&buf)
            );
            out.push(("git:review-commit-split@160x50".into(), buf));
            // Too narrow for split: unified, and the footer says why.
            let buf = snapshot(&mut app, 100, 30);
            assert!(
                screen_text(&buf).contains("split (needs 120 cols)"),
                "{}",
                screen_text(&buf)
            );
            out.push(("git:review-split-fallback@100x30".into(), buf));
            press(&mut app, KeyCode::Char('z'), NONE);
            press(&mut app, KeyCode::Char('c'), NONE);
            out.push((
                "git:review-collapsed".into(),
                settle_until(&mut app, |t| t.contains("[+]")),
            ));
            press(&mut app, KeyCode::Char('q'), NONE);

            // The review of a PR-to-be (`n` in the PRs pane): HEAD on
            // `feature`, one commit over `main`, set up by moving refs
            // only (index and work tree untouched) and put back after.
            let refs = |args: &[&str]| {
                std::process::Command::new("git")
                    .args(args)
                    .current_dir(dir)
                    .env("GIT_CONFIG_NOSYSTEM", "1")
                    .output()
                    .is_ok_and(|o| o.status.success())
            };
            assert!(
                refs(&["branch", "feature"])
                    && refs(&["symbolic-ref", "HEAD", "refs/heads/feature"])
                    && refs(&["update-ref", "refs/heads/main", "HEAD~1"])
            );
            press(&mut app, KeyCode::Char('O'), NONE);
            press(&mut app, KeyCode::Char('n'), NONE);
            let buf = settle_until(&mut app, |t| {
                t.contains("PR from feature into main (1 commit)") && t.contains("notes.txt")
            });
            assert!(
                screen_text(&buf).contains("PR from feature into main (1 commit)"),
                "{}",
                screen_text(&buf)
            );
            out.push(("git:review-pr-create".into(), buf));
            press(&mut app, KeyCode::Char('q'), NONE);
            assert!(
                refs(&["update-ref", "refs/heads/main", "refs/heads/feature"])
                    && refs(&["symbolic-ref", "HEAD", "refs/heads/main"])
                    && refs(&["branch", "-D", "feature"])
            );
            press(&mut app, KeyCode::Char('L'), NONE);

            // The push popup (no upstream yet: `-u` preselected).
            press(&mut app, KeyCode::Char('P'), NONE);
            out.push((
                "git:push-form".into(),
                settle_until(&mut app, |t| t.contains("no upstream yet")),
            ));
            press(&mut app, KeyCode::Esc, NONE);

            // The error view: a failed commit's whole output (a hook's
            // report), the cursor on its first line; `q` closes it.
            app.tab_mut(git)
                .as_any_mut()
                .and_then(|a| a.downcast_mut::<GitTab>())
                .unwrap()
                .show_sample_error(
                    "git commit failed (exit 1)\nblack....................................Failed\n- hook id: black\n- files were modified by this hook\n\nreformatted src/app.py\nAll done! 1 file reformatted.",
                );
            let buf = snapshot(&mut app, W, H);
            assert!(
                screen_text(&buf).contains(" git | git commit failed (exit 1) "),
                "{}",
                screen_text(&buf)
            );
            out.push(("git:error".into(), buf));
            press(&mut app, KeyCode::Char('q'), NONE);

            // The ship pipeline (`W`), commands resolved; left with `Esc`
            // before anything runs.
            press(&mut app, KeyCode::Char('W'), NONE);
            out.push((
                "git:ship-pipeline".into(),
                settle_until(&mut app, |t| {
                    t.contains(" ship: ") && !t.contains("resolving commands")
                }),
            ));
            press(&mut app, KeyCode::Esc, NONE);

            // A merge in the history: the Log draws `git log --graph`'s
            // connector rows. Plumbing only, so the guard workspace's
            // index and work tree stay as they are.
            let plumb = |args: &[&str]| -> Option<String> {
                let out = std::process::Command::new("git")
                    .args(args)
                    .current_dir(dir)
                    .env("GIT_CONFIG_NOSYSTEM", "1")
                    .env("GIT_AUTHOR_NAME", "guard")
                    .env("GIT_AUTHOR_EMAIL", "guard@example.invalid")
                    .env("GIT_COMMITTER_NAME", "guard")
                    .env("GIT_COMMITTER_EMAIL", "guard@example.invalid")
                    .output()
                    .ok()?;
                out.status
                    .success()
                    .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
            };
            let merged = plumb(&[
                "commit-tree",
                "HEAD~1^{tree}",
                "-p",
                "HEAD~1",
                "-m",
                "side work",
            ])
            .and_then(|side| {
                plumb(&[
                    "commit-tree",
                    "HEAD^{tree}",
                    "-p",
                    "HEAD",
                    "-p",
                    &side,
                    "-m",
                    "Merge branch 'side'",
                ])
            })
            .and_then(|m| plumb(&["update-ref", "refs/heads/main", &m]));
            assert!(merged.is_some(), "guard merge");
            press(&mut app, KeyCode::Char('L'), NONE);
            press(&mut app, KeyCode::Char('R'), NONE);
            let buf = settle_until(&mut app, |t| {
                t.contains("Merge branch") && t.contains("|/")
            });
            assert!(screen_text(&buf).contains("|/"), "{}", screen_text(&buf));
            out.push(("git:log-graph".into(), buf));

            // The conflicts review: an unmerged `conflict.rs` (stages 2 /
            // 3 in the index, the markers in the work tree), `M` from
            // Status; unified at 120 cols, side by side at 160 (the
            // split choice carries from the reviews above).
            let plumb_in = |args: &[&str], input: &str| -> Option<String> {
                use std::io::Write;
                let mut child = std::process::Command::new("git")
                    .args(args)
                    .current_dir(dir)
                    .env("GIT_CONFIG_NOSYSTEM", "1")
                    .stdin(std::process::Stdio::piped())
                    .stdout(std::process::Stdio::piped())
                    .spawn()
                    .ok()?;
                child.stdin.take()?.write_all(input.as_bytes()).ok()?;
                let out = child.wait_with_output().ok()?;
                out.status
                    .success()
                    .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
            };
            let blob = |text: &str| plumb_in(&["hash-object", "-w", "--stdin"], text);
            let (ours, theirs) = (
                blob("fn a() {}\nlet x = left();\n").unwrap(),
                blob("fn a() {}\nlet x = right();\n").unwrap(),
            );
            let info = format!("100644 {ours} 2\tconflict.rs\n100644 {theirs} 3\tconflict.rs\n");
            assert!(plumb_in(&["update-index", "--index-info"], &info).is_some());
            std::fs::write(
                dir.join("conflict.rs"),
                "fn a() {}\n<<<<<<< HEAD\nlet x = left();\n=======\nlet x = right();\n>>>>>>> side\n",
            )
            .unwrap();
            press(&mut app, KeyCode::Char('S'), NONE);
            press(&mut app, KeyCode::Char('R'), NONE);
            settle_until(&mut app, |t| t.contains("conflict.rs"));
            press(&mut app, KeyCode::Char('M'), NONE);
            let buf = settle_until(&mut app, |t| {
                t.contains("review: conflicts") && t.contains("ours: HEAD | theirs: side")
            });
            assert!(
                screen_text(&buf).contains("ours: HEAD | theirs: side"),
                "{}",
                screen_text(&buf)
            );
            out.push(("git:review-conflicts".into(), buf));
            let buf = snapshot(&mut app, 160, 50);
            assert!(
                screen_text(&buf).contains(" split |"),
                "{}",
                screen_text(&buf)
            );
            out.push(("git:review-conflicts-split@160x50".into(), buf));
            press(&mut app, KeyCode::Char('q'), NONE);
            let _ = plumb(&["update-index", "--force-remove", "conflict.rs"]);
            let _ = std::fs::remove_file(dir.join("conflict.rs"));
        }

        // HTTP: a collection, a request with a URL (query params) and
        // a JSON body. Nothing is sent.
        if let Some(http) = tab_named(&app, "HTTP") {
            app.set_active(http);
            press(&mut app, KeyCode::Char('A'), NONE);
            type_str(&mut app, "guard\n");
            press(&mut app, KeyCode::Char('a'), NONE);
            type_str(&mut app, "ping\n");
            // `]` -> the request pane, `k` up to the URL bar, `l` the URL.
            press(&mut app, KeyCode::Char(']'), NONE);
            press(&mut app, KeyCode::Char('k'), NONE);
            press(&mut app, KeyCode::Char('l'), NONE);
            press(&mut app, KeyCode::Char('e'), NONE);
            type_str(&mut app, "https://example.invalid/api/items?q=1&limit=20\n");
            press(&mut app, KeyCode::Char('j'), NONE);
            out.push(("http:params".into(), settle(&mut app, 1, |_| true)));
            press(&mut app, KeyCode::Char('L'), NONE);
            press(&mut app, KeyCode::Char('L'), NONE);
            press(&mut app, KeyCode::Char('t'), NONE);
            press(&mut app, KeyCode::Char('t'), NONE);
            // The body in the vim buffer, over the request pane.
            press(&mut app, KeyCode::Char('e'), NONE);
            press(&mut app, KeyCode::Char('i'), NONE);
            type_str(&mut app, "{\"name\": \"guard\",\n \"n\": 1}");
            press(&mut app, KeyCode::Esc, NONE);
            let buf = snapshot(&mut app, W, H);
            assert!(
                screen_text(&buf).contains("edit body.json (json)"),
                "{}",
                screen_text(&buf)
            );
            out.push(("http:body-editor".into(), buf));
            type_str(&mut app, ":wq\n");
            out.push(("http:body".into(), settle(&mut app, 1, |_| true)));
        }

        // Notes: the seeded notes in the list + detail panes, then the
        // selected one open in the inline editor.
        if let Some(notes) = tab_named(&app, "Notes") {
            app.set_active(notes);
            press(&mut app, KeyCode::Char('R'), NONE);
            let buf = settle(&mut app, 3, |t| t.contains("Guard note"));
            #[cfg(feature = "tab-db")]
            assert!(screen_text(&buf).contains(" 1 Notes | 2 DB"));
            out.push(("notes:note".into(), buf));
            // The detail pane is a vim viewer: `l` focuses it, `V` selects.
            type_str(&mut app, "lV");
            out.push(("notes:detail-visual".into(), snapshot(&mut app, W, H)));
            press(&mut app, KeyCode::Esc, NONE);
            // The detail renders the note's markdown (`# Guard note` is a
            // heading, `- one` a list).
            let buf = snapshot(&mut app, W, H);
            let t = screen_text(&buf);
            assert!(t.contains("rendered") && !t.contains("# Guard note"), "{t}");
            out.push(("notes:md-render".into(), buf));
            press(&mut app, KeyCode::Char('h'), NONE);
            press(&mut app, KeyCode::Char('e'), NONE);
            out.push(("notes:editor".into(), settle(&mut app, 1, |_| true)));
            press(&mut app, KeyCode::Esc, NONE);
            type_str(&mut app, ":q!\n");
            // The link graph, the trash, the Links section focused (from
            // the list: `Esc` leaves the detail the `Enter` above focused).
            press(&mut app, KeyCode::Esc, NONE);
            press(&mut app, KeyCode::Char('G'), NONE);
            let buf = snapshot(&mut app, W, H);
            assert!(
                screen_text(&buf).contains("Enter jump")
                    && screen_text(&buf).contains("# guard:src/lib.rs#run"),
                "{}",
                screen_text(&buf)
            );
            out.push(("notes:graph".into(), buf));
            press(&mut app, KeyCode::Esc, NONE);
            press(&mut app, KeyCode::Char('T'), NONE);
            out.push(("notes:trash".into(), snapshot(&mut app, W, H)));
            press(&mut app, KeyCode::Esc, NONE);
            press(&mut app, KeyCode::Char('b'), NONE);
            let buf = snapshot(&mut app, W, H);
            assert!(
                screen_text(&buf).contains("links (focused)"),
                "{}",
                screen_text(&buf)
            );
            out.push(("notes:links".into(), buf));
            press(&mut app, KeyCode::Esc, NONE);
        }

        // DB, the Notes tab's second view (`L`): re-discover (the HTTP /
        // Notes steps created tables), then the Entries pane on the first
        // table and its Detail pane.
        #[cfg(feature = "tab-db")]
        if let Some(notes) = tab_named(&app, "Notes") {
            app.set_active(notes);
            // Out of the detail viewer first: digits are counts there.
            press(&mut app, KeyCode::Char('h'), NONE);
            press(&mut app, KeyCode::Char('2'), NONE);
            press(&mut app, KeyCode::Char('R'), NONE);
            let buf = settle(&mut app, 3, |t| t.contains("items ("));
            let t = screen_text(&buf);
            assert!(
                t.contains("1 Notes | 2 DB")
                    && t.contains(" j / k move  Enter / l open")
                    && t.contains("? keys"),
                "the header and the tables footer: {t}"
            );
            out.push(("db:tables-footer".into(), buf));
            press(&mut app, KeyCode::Char('l'), NONE);
            out.push(("db:entries".into(), settle(&mut app, 2, |_| true)));
            // `d` on the selected row: its y/n confirm (cancelled). The
            // key page loads off-thread: wait for it.
            let _ = settle(&mut app, 3, |t| t.contains("| 1 entries"));
            press(&mut app, KeyCode::Char('d'), NONE);
            let buf = snapshot(&mut app, W, H);
            assert!(
                screen_text(&buf).contains("delete `guard` from `http/collections`?"),
                "{}",
                screen_text(&buf)
            );
            out.push(("db:delete-confirm".into(), buf));
            press(&mut app, KeyCode::Char('n'), NONE);
            press(&mut app, KeyCode::Char('l'), NONE);
            out.push(("db:detail".into(), settle(&mut app, 2, |_| true)));
            // The detail is a vim viewer: a `V` selection over the value.
            type_str(&mut app, "jVj");
            out.push(("db:detail-visual".into(), snapshot(&mut app, W, H)));
            press(&mut app, KeyCode::Esc, NONE);
            type_str(&mut app, "gg");
            // `Enter` on that row (in the detail; `e` is a motion there):
            // the JSON pretty in the row editor, then a clean `:q`.
            press(&mut app, KeyCode::Enter, NONE);
            let buf = snapshot(&mut app, W, H);
            let t = screen_text(&buf);
            assert!(
                t.contains(" edit http/collections / guard ") && t.contains(":w save  :q close"),
                "{t}"
            );
            out.push(("db:edit-json".into(), buf));
            type_str(&mut app, ":q\n");
            // The notes table (a vector table: browse mode lists no
            // keys for it, but its title / empty panes still draw) - past
            // `notes/code_links` (the guard note's code link wrote it).
            press(&mut app, KeyCode::Char('h'), NONE);
            press(&mut app, KeyCode::Char('h'), NONE);
            press(&mut app, KeyCode::Char('j'), NONE);
            press(&mut app, KeyCode::Char('j'), NONE);
            press(&mut app, KeyCode::Char('l'), NONE);
            out.push(("db:notes-table".into(), settle(&mut app, 1, |_| true)));
            // `e` there: refused, with the pointer to the Notes view.
            press(&mut app, KeyCode::Char('e'), NONE);
            let buf = snapshot(&mut app, W, H);
            assert!(
                screen_text(&buf).contains("not editable: edit in the Notes view (1)"),
                "{}",
                screen_text(&buf)
            );
            out.push(("db:edit-refused".into(), buf));
            // `D` on it (rows): the type-the-name form (cancelled).
            press(&mut app, KeyCode::Char('D'), NONE);
            let buf = snapshot(&mut app, W, H);
            assert!(
                screen_text(&buf).contains("drop `notes/items` (2 rows) - type its name"),
                "{}",
                screen_text(&buf)
            );
            out.push(("db:drop-name-form".into(), buf));
            press(&mut app, KeyCode::Esc, NONE);
            // The filter prompt: its footer names F1, which opens help
            // even though the prompt takes `?`.
            press(&mut app, KeyCode::Char('/'), NONE);
            let buf = snapshot(&mut app, W, H);
            assert!(
                screen_text(&buf).contains("type filter") && screen_text(&buf).contains("F1 keys"),
                "{}",
                screen_text(&buf)
            );
            out.push(("db:filter-footer".into(), buf));
            press(&mut app, KeyCode::Esc, NONE);
            // A stored OAuth token (the HTTP tab's cache): its detail
            // masked - the shape, `********`, the expiry - then revealed
            // with `r`.
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            let token = format!(
                r#"{{"access_token":"guard-at-token","refresh_token":"guard-rt-token","expires_at":{},"fetched_at":{}}}"#,
                now + 3_000,
                now - 60
            );
            app.services
                .kv
                .put(
                    kludge_storage::HTTP_OAUTH_TOKENS_TABLE,
                    b"guard-preset",
                    token.as_bytes(),
                )
                .unwrap();
            press(&mut app, KeyCode::Char('R'), NONE);
            press(&mut app, KeyCode::Char('h'), NONE);
            press(&mut app, KeyCode::Char('g'), NONE);
            for _ in 0..64 {
                if screen_text(&snapshot(&mut app, W, H)).contains(" http/oauth_tokens ") {
                    break;
                }
                press(&mut app, KeyCode::Char('j'), NONE);
            }
            let _ = settle(&mut app, 3, |t| {
                t.contains(" http/oauth_tokens  | 1 entries")
            });
            press(&mut app, KeyCode::Char('l'), NONE);
            press(&mut app, KeyCode::Char('l'), NONE);
            let buf = snapshot(&mut app, W, H);
            let t = screen_text(&buf);
            assert!(
                t.contains("\"access_token\": \"********\"")
                    && t.contains("exp in")
                    && t.contains(" masked ")
                    && !t.contains("guard-at-token"),
                "{t}"
            );
            out.push(("db:detail-masked".into(), buf));
            press(&mut app, KeyCode::Char('r'), NONE);
            let buf = snapshot(&mut app, W, H);
            let t = screen_text(&buf);
            assert!(
                t.contains("guard-at-token") && t.contains(" revealed "),
                "{t}"
            );
            out.push(("db:detail-revealed".into(), buf));
            // Back to the entries (masked again): digits switch views.
            press(&mut app, KeyCode::Esc, NONE);
            press(&mut app, KeyCode::Char('1'), NONE);
        }

        // Settings: the property grid on `config`, raw mode, and history
        // (two saved versions, so there is an entry and a diff). The
        // text is ASCII on purpose: raw mode shows the user's own text.
        if let Some(settings) = tab_named(&app, "Settings") {
            let store = app.services.hub.store();
            let v1 = "# guard\n[editor]\ntab_width = 4 # spaces\nwrap = false\n\n[[agents]]\nname = \"guard\"\nkind = \"ollama\"\n";
            store.save("config", v1).unwrap();
            store.save("config", &v1.replace("= 4", "= 2")).unwrap();
            app.set_active(settings);
            let buf = settle(&mut app, 3, |t| t.contains("tab_width") && t.contains("[[agents]]"));
            out.push(("settings:grid".into(), buf));
            press(&mut app, KeyCode::Char('R'), NONE);
            out.push(("settings:raw".into(), snapshot(&mut app, W, H)));
            type_str(&mut app, ":q!\n");
            press(&mut app, KeyCode::Char('u'), NONE);
            let buf = settle(&mut app, 3, |t| t.contains("history: config") && t.contains("+1 -1"));
            out.push(("settings:history".into(), buf));
            press(&mut app, KeyCode::Esc, NONE);
            // `P`: replace the document from the clipboard - its confirm
            // (cancelled). A test clipboard, never the real one.
            #[cfg(feature = "tab-settings")]
            {
                let clip = GuardClip::new("[editor]\ntab_width = 3\n");
                guard_settings(&mut app, settings).set_clip(Box::new(clip.clone()));
                press(&mut app, KeyCode::Char('P'), NONE);
                let buf = snapshot(&mut app, W, H);
                assert!(
                    screen_text(&buf).contains("replace `config` with the clipboard"),
                    "{}",
                    screen_text(&buf)
                );
                out.push(("settings:replace-confirm".into(), buf));
                press(&mut app, KeyCode::Char('n'), NONE);
            }
        }

        // Profiles: `dev` with a secret, in the Settings grid, its add
        // form and raw `.env` mode, and the HTTP sidebar's Profiles view
        // and its add form. The secret's text must reach no cell in any
        // of them.
        const SECRET: &str = "guard-secret-v4lue";
        let no_secret = |name: &str, buf: &ratatui::buffer::Buffer| {
            let t = screen_text(buf);
            assert!(!t.contains(SECRET), "{name} shows the secret:\n{t}");
        };
        {
            use kludge_storage::Section;
            let env = kludge_storage::EnvStore::new(app.services.kv.clone());
            let mut dev = env
                .load("dev")
                .unwrap()
                .unwrap_or_else(|| kludge_storage::EnvProfile::new("dev"));
            dev.set(Section::Http, "BASE_URL", "https://dev.example.invalid");
            dev.set(Section::Http, "API_TOKEN", SECRET);
            dev.set(Section::Env, "RUST_LOG", "debug");
            env.save(&dev).unwrap();
            // A second profile: the HTTP tab's pinned-profile screen.
            let mut qa = kludge_storage::EnvProfile::new("qa");
            qa.set(Section::Http, "BASE_URL", "https://qa.example.invalid");
            env.save(&qa).unwrap();
        }
        if let Some(settings) = tab_named(&app, "Settings") {
            app.set_active(settings);
            // Tree: config keymaps debug rules, then (no overlays) local, dev.
            type_str(&mut app, "hjjjjjl");
            let buf = settle(&mut app, 3, |t| {
                t.contains("profile: dev") && t.contains("API_TOKEN")
            });
            no_secret("settings:profile-grid", &buf);
            out.push(("settings:profile-grid".into(), buf));
            press(&mut app, KeyCode::Char('a'), NONE);
            type_str(&mut app, "DB_PASSWORD");
            press(&mut app, KeyCode::Tab, NONE);
            type_str(&mut app, "hunter2");
            let buf = snapshot(&mut app, W, H);
            assert!(
                screen_text(&buf).contains("add var under [http]")
                    && !screen_text(&buf).contains("hunter2"),
                "{}",
                screen_text(&buf)
            );
            out.push(("settings:profile-add-form".into(), buf));
            press(&mut app, KeyCode::Esc, NONE);
            press(&mut app, KeyCode::Char('R'), NONE);
            let buf = snapshot(&mut app, W, H);
            let t = screen_text(&buf);
            assert!(
                t.contains("API_TOKEN=********") && t.contains("# [env]"),
                "{t}"
            );
            no_secret("settings:profile-raw", &buf);
            out.push(("settings:profile-raw".into(), buf));
            type_str(&mut app, ":q!\n");
            // `Y` yanks every real value - onto the clipboard, never the
            // screen - and `P`'s confirm names counts only.
            #[cfg(feature = "tab-settings")]
            {
                let clip = GuardClip::new("");
                guard_settings(&mut app, settings).set_clip(Box::new(clip.clone()));
                press(&mut app, KeyCode::Char('Y'), NONE);
                let buf = snapshot(&mut app, W, H);
                assert!(clip.text().contains(SECRET), "Y yanks the real value");
                assert!(
                    screen_text(&buf).contains("yanked profile dev"),
                    "{}",
                    screen_text(&buf)
                );
                no_secret("settings:profile-yank", &buf);
                out.push(("settings:profile-yank".into(), buf));
                clip.put(&format!(
                    "# [http]\nBASE_URL=https://x.invalid\nAPI_TOKEN={SECRET}\n# [env]\nRUST_LOG=info\n"
                ));
                press(&mut app, KeyCode::Char('P'), NONE);
                let buf = snapshot(&mut app, W, H);
                assert!(
                    screen_text(&buf).contains("replace profile dev from the clipboard"),
                    "{}",
                    screen_text(&buf)
                );
                no_secret("settings:profile-replace-confirm", &buf);
                out.push(("settings:profile-replace-confirm".into(), buf));
                press(&mut app, KeyCode::Char('n'), NONE);
            }
        }
        #[cfg(feature = "tab-http")]
        if let Some(http) = tab_named(&app, "HTTP") {
            app.set_active(http);
            app.set_profile("dev");
            press(&mut app, KeyCode::Char('E'), NONE);
            let buf = settle(&mut app, 3, |t| {
                t.contains("Profiles (http: follows app)")
                    && t.contains("API_TOKEN")
                    && t.contains("********")
            });
            no_secret("http:sidebar-profiles", &buf);
            out.push(("http:sidebar-profiles".into(), buf));
            press(&mut app, KeyCode::Char('l'), NONE);
            press(&mut app, KeyCode::Char('a'), NONE);
            let buf = snapshot(&mut app, W, H);
            assert!(
                screen_text(&buf).contains("add var under"),
                "{}",
                screen_text(&buf)
            );
            no_secret("http:profile-add-form", &buf);
            out.push(("http:profile-add-form".into(), buf));
            press(&mut app, KeyCode::Esc, NONE);
            press(&mut app, KeyCode::Esc, NONE);
            no_secret("tab bar", &snapshot(&mut app, W, H));
            assert!(screen_text(&snapshot(&mut app, W, H)).contains("profile:dev"));

            // The HTTP profile pinned to another one: the sidebar title and
            // the tab bar say so.
            press(&mut app, KeyCode::Char('j'), NONE);
            press(&mut app, KeyCode::Char('s'), NONE);
            let buf = snapshot(&mut app, W, H);
            let t = screen_text(&buf);
            assert!(
                t.contains("Profiles (http: qa)") && t.contains("profile:dev http:qa"),
                "{t}"
            );
            no_secret("http:sidebar-profiles-http-differs", &buf);
            out.push(("http:sidebar-profiles-http-differs".into(), buf));
            press(&mut app, KeyCode::Char('='), NONE);

            // The Collections tree: a folder with a request in it, the
            // collection's vars grid (cursor on the collection row).
            press(&mut app, KeyCode::Char('H'), NONE);
            press(&mut app, KeyCode::Char('g'), NONE);
            press(&mut app, KeyCode::Char('N'), NONE);
            type_str(&mut app, "admin\n");
            press(&mut app, KeyCode::Char('n'), NONE);
            type_str(&mut app, "stats\n");
            // `g` is a prefix now (`gt` / `gT`): `gg` is the old `g`.
            type_str(&mut app, "gg");
            let buf = snapshot(&mut app, W, H);
            let t = screen_text(&buf);
            assert!(
                t.contains("admin/") && t.contains("stats") && t.contains("collection: guard"),
                "{t}"
            );
            out.push(("http:sidebar-collections-ops".into(), buf));
            // `I`'s picker (a sample curl on the clipboard: the real one
            // is never read here), `2` the path form; then the curl
            // import form with a flow verdict (8.6), its secret masked.
            {
                let tab = app.tab_mut(http).as_any_mut().unwrap();
                let h = tab.downcast_mut::<HttpTab>().unwrap();
                h.show_curl_import_sample("picker");
            }
            let buf = snapshot(&mut app, W, H);
            let t = screen_text(&buf);
            assert!(
                t.contains("curl from the clipboard") && t.contains("file or folder (Bruno"),
                "{t}"
            );
            out.push(("http:import-picker".into(), buf));
            press(&mut app, KeyCode::Char('2'), NONE);
            let buf = snapshot(&mut app, W, H);
            assert!(
                screen_text(&buf).contains("import: Bruno folder"),
                "{}",
                screen_text(&buf)
            );
            out.push(("http:import-form".into(), buf));
            press(&mut app, KeyCode::Esc, NONE);
            {
                let tab = app.tab_mut(http).as_any_mut().unwrap();
                let h = tab.downcast_mut::<HttpTab>().unwrap();
                h.show_curl_import_sample("form");
            }
            let buf = snapshot(&mut app, W, H);
            let t = screen_text(&buf);
            assert!(
                t.contains("import curl: POST api.example.invalid")
                    && t.contains("flow of guard/executeFlow")
                    && t.contains("FLOW_ID=1234")
                    && !t.contains("sample-secret"),
                "{t}"
            );
            out.push(("http:curl-import-form".into(), buf));
            press(&mut app, KeyCode::Esc, NONE);
            // The move picker.
            press(&mut app, KeyCode::Char('j'), NONE);
            press(&mut app, KeyCode::Char('j'), NONE);
            press(&mut app, KeyCode::Char('m'), NONE);
            let buf = snapshot(&mut app, W, H);
            assert!(
                screen_text(&buf).contains("move stats to"),
                "{}",
                screen_text(&buf)
            );
            out.push(("http:move-picker".into(), buf));
            press(&mut app, KeyCode::Esc, NONE);

            // The request strip: `ping` (dirty) and `stats` open; Enter on
            // `ping` focuses its tab, whose request pane says it is unsaved.
            press(&mut app, KeyCode::Char('j'), NONE);
            press(&mut app, KeyCode::Enter, NONE);
            let buf = snapshot(&mut app, W, H);
            let t = screen_text(&buf);
            assert!(
                t.contains(" 1 GET ping+ ") && t.contains(" 2 GET stats "),
                "{t}"
            );
            assert!(t.contains(" unsaved - S saves "), "{t}");
            out.push(("http:request-strip".into(), buf));

            // A 400-line JSON response, full size (`f`), then a search.
            let body = format!(
                "{{\"items\":[{}]}}",
                (0..100)
                    .map(|i| format!("{{\"id\":{i},\"name\":\"item {i}\"}}"))
                    .collect::<Vec<_>>()
                    .join(",")
            );
            let tab = app.tab_mut(http).as_any_mut().unwrap();
            let h = tab.downcast_mut::<HttpTab>().unwrap();
            h.show_response(
                200,
                vec![("content-type".into(), "application/json".into())],
                &body,
            );
            press(&mut app, KeyCode::Char('['), NONE);
            press(&mut app, KeyCode::Char('j'), NONE);
            press(&mut app, KeyCode::Char('z'), NONE);
            press(&mut app, KeyCode::Char('a'), NONE);
            press(&mut app, KeyCode::Char('z'), NONE);
            press(&mut app, KeyCode::Char('R'), NONE);
            press(&mut app, KeyCode::Char('f'), NONE);
            let buf = snapshot(&mut app, W, H);
            let t = screen_text(&buf);
            assert!(
                t.contains("full size: f/q back") && t.contains("\"items\": ["),
                "{t}"
            );
            out.push(("http:response-full".into(), buf));
            type_str(&mut app, "/item 4");
            let buf = snapshot(&mut app, W, H);
            assert!(
                screen_text(&buf).contains("/item 4  Enter search"),
                "{}",
                screen_text(&buf)
            );
            out.push(("http:response-search-input".into(), buf));
            press(&mut app, KeyCode::Enter, NONE);
            press(&mut app, KeyCode::Char('n'), NONE);
            let buf = snapshot(&mut app, W, H);
            assert!(
                screen_text(&buf).contains("/item 4 2/11"),
                "{}",
                screen_text(&buf)
            );
            out.push(("http:response-search".into(), buf));
            // A `v` selection and the cursor cell in the body.
            type_str(&mut app, "vee");
            out.push(("http:response-visual".into(), snapshot(&mut app, W, H)));
            press(&mut app, KeyCode::Esc, NONE);
            // Folded, and the save form.
            press(&mut app, KeyCode::Char('z'), NONE);
            press(&mut app, KeyCode::Char('M'), NONE);
            out.push(("http:response-folded".into(), snapshot(&mut app, W, H)));
            press(&mut app, KeyCode::Char('z'), NONE);
            press(&mut app, KeyCode::Char('R'), NONE);
            press(&mut app, KeyCode::Char('s'), NONE);
            let buf = snapshot(&mut app, W, H);
            assert!(screen_text(&buf).contains("save response body"));
            out.push(("http:save-response-form".into(), buf));
            press(&mut app, KeyCode::Esc, NONE);

            // HTTP-maturity pass 3: the example diff, a streaming body, the
            // Assert sub-tab and the runner's table.
            let changed = body.replace("\"item 4\"", "\"item four\"");
            let tab = app.tab_mut(http).as_any_mut().unwrap();
            let h = tab.downcast_mut::<HttpTab>().unwrap();
            h.show_diff_sample(&changed);
            let buf = snapshot(&mut app, W, H);
            let t = screen_text(&buf);
            assert!(
                t.contains("diff: example sample") && t.contains("@@ -"),
                "{t}"
            );
            out.push(("http:example-diff".into(), buf));
            press(&mut app, KeyCode::Char('q'), NONE);
            let tab = app.tab_mut(http).as_any_mut().unwrap();
            let h = tab.downcast_mut::<HttpTab>().unwrap();
            h.show_stream(
                vec![("content-type".into(), "text/event-stream".into())],
                &[
                    "event: tick\ndata: {\"n\":1}\n\n",
                    "event: tick\ndata: {\"n\":2}\n\n",
                ],
            );
            let buf = snapshot(&mut app, W, H);
            let t = screen_text(&buf);
            assert!(
                t.contains("streaming 200") && t.contains("2 event(s)") && t.contains("Esc stops"),
                "{t}"
            );
            out.push(("http:streaming-response".into(), buf));
            press(&mut app, KeyCode::Esc, NONE);
            press(&mut app, KeyCode::Char('q'), NONE);
            let tab = app.tab_mut(http).as_any_mut().unwrap();
            let h = tab.downcast_mut::<HttpTab>().unwrap();
            h.show_response(
                200,
                vec![("content-type".into(), "application/json".into())],
                &body,
            );
            h.show_checks(
                "# smoke\nstatus == 200\nbody.items[0].id exists\nheaders.x-request-id exists\ntime < 500ms",
            );
            let buf = snapshot(&mut app, W, H);
            let t = screen_text(&buf);
            assert!(
                t.contains("last response: 3/4 passed") && t.contains("FAIL"),
                "{t}"
            );
            out.push(("http:assert-subtab".into(), buf));
            let tab = app.tab_mut(http).as_any_mut().unwrap();
            let h = tab.downcast_mut::<HttpTab>().unwrap();
            h.show_run_sample("pf");
            let buf = snapshot(&mut app, W, H);
            let t = screen_text(&buf);
            assert!(
                t.contains("1 passed 1 failed")
                    && t.contains("PASS")
                    && t.contains("x status == 200"),
                "{t}"
            );
            out.push(("http:runner-table".into(), buf));
            press(&mut app, KeyCode::Char('q'), NONE);

            // The scripting pass: Docs, Vars, the Scripts tests block and
            // the Assert sub-tab's script-test results.
            for (sub, name, want) in [
                ("Docs", "http:docs-subtab", "Returns one user by id."),
                ("Vars", "http:vars-subtab", "vars:post-response"),
                ("Scripts", "http:scripts-tests-block", "tests (test / expect)"),
                ("Assert", "http:assert-script-tests", "script tests"),
            ] {
                let tab = app.tab_mut(http).as_any_mut().unwrap();
                let h = tab.downcast_mut::<HttpTab>().unwrap();
                h.show_scripting_sample(sub);
                let buf = snapshot(&mut app, W, H);
                let t = screen_text(&buf);
                assert!(t.contains(want), "{name}: {t}");
                out.push((name.into(), buf));
            }

            // Token presets: the Auth tab's one-line Preset token row
            // and the Headers tab's virtual Authorization row.
            for (sub, name, want) in [
                (
                    "Auth",
                    "http:auth-preset-row",
                    "Preset token  off [JWT] PWD",
                ),
                (
                    "Headers",
                    "http:headers-virtual-auth",
                    "Bearer ********  (JWT preset)",
                ),
            ] {
                let tab = app.tab_mut(http).as_any_mut().unwrap();
                let h = tab.downcast_mut::<HttpTab>().unwrap();
                h.show_preset_sample(sub);
                let buf = snapshot(&mut app, W, H);
                let t = screen_text(&buf);
                assert!(
                    t.contains(want) && !t.contains("sample-secret"),
                    "{name}: {t}"
                );
                out.push((name.into(), buf));
            }

            // HTTP pass 2: the Cookies view and its form, the history
            // search, the diff / codegen / export pickers, the run
            // options, the new auth kinds, the TLS keys in force.
            for (which, name, want) in [
                ("cookies", "http:cookies-view", "jar of http:"),
                ("cookie-form", "http:cookie-form", "edit cookie sid"),
                ("history", "http:history-search", "collection: guard"),
                ("diff-picker", "http:diff-picker", "diff the response against"),
                ("codegen", "http:codegen-picker", "hurl ({{KEY}} kept"),
                ("run-options", "http:run-options-form", "data file (CSV / JSON"),
                ("export-picker", "http:export-picker", "hurl file (.hurl"),
                ("send-auth", "http:send-auth-picker", "paste a token..."),
                ("send-auth-token", "http:send-auth-token-form", "send with a token"),
                ("auth-sigv4", "http:auth-sigv4", "AWS SigV4"),
                ("auth-ntlm", "http:auth-ntlm", "NTLMv2"),
                ("settings-tls", "http:settings-tls", "client cert certs/client.pem"),
            ] {
                let tab = app.tab_mut(http).as_any_mut().unwrap();
                let h = tab.downcast_mut::<HttpTab>().unwrap();
                h.show_pass2_sample(which);
                let buf = snapshot(&mut app, W, H);
                let t = screen_text(&buf);
                assert!(
                    t.contains(want)
                        && !t.contains("sample-secret")
                        && !t.contains("sample-cookie-secret"),
                    "{name}: {t}"
                );
                out.push((name.into(), buf));
                press(&mut app, KeyCode::Esc, NONE);
            }
            // 8.1: the entries picker (`n`), and its `s` name prompt; the
            // sample entry's secret var is masked on screen.
            for (which, name, want) in [
                ("list", "http:entries-picker", "entries of guard/executeFlow"),
                ("save", "http:entries-save-form", "save this tab as an entry"),
            ] {
                let tab = app.tab_mut(http).as_any_mut().unwrap();
                let h = tab.downcast_mut::<HttpTab>().unwrap();
                h.show_entries_sample(which);
                let buf = snapshot(&mut app, W, H);
                let t = screen_text(&buf);
                assert!(
                    t.contains(want)
                        && (which != "list" || t.contains("FLOW_ID=1234"))
                        && !t.contains("sample-secret"),
                    "{name}: {t}"
                );
                out.push((name.into(), buf));
                let tab = app.tab_mut(http).as_any_mut().unwrap();
                tab.downcast_mut::<HttpTab>().unwrap().show_entries_sample("close");
            }
            // The providers block (drawn like Flows since 8.14), over a
            // mock Valkey reader.
            for (which, want) in [
                ("off", "+ providers"),
                ("list", "- providers  (3)"),
                ("filter", "- providers  (1 of 3)  /add"),
                ("delete", "delete  provider entry AddressValidation"),
                ("unconfigured", "+ providers  (set"),
            ] {
                let tab = app.tab_mut(http).as_any_mut().unwrap();
                tab.downcast_mut::<HttpTab>().unwrap().show_providers_sample(which);
                let buf = snapshot(&mut app, W, H);
                assert!(screen_text(&buf).contains(want), "{which}: {}", screen_text(&buf));
                out.push((format!("http:providers-{which}"), buf));
            }
            // 8.9: the Flows block (a long FLOWID, the move line), its
            // delete and move questions, the two-target picker, and the
            // entries picker opened with a request (`on_open`).
            for (which, want) in [
                ("list", "- flows  (2)"),
                ("delete", "delete  flow nightly of cfaas"),
                ("adopt", "move  1 request saved as flows into Flows"),
                ("target", "open flow nightly on which request?"),
                // 8.14: `/` narrows the block as it does the providers.
                ("filter", "- flows  (1 of 2)  /night"),
            ] {
                let tab = app.tab_mut(http).as_any_mut().unwrap();
                tab.downcast_mut::<HttpTab>()
                    .unwrap()
                    .show_flows_sample(which);
                let buf = snapshot(&mut app, W, H);
                assert!(
                    screen_text(&buf).contains(want),
                    "{which}: {}",
                    screen_text(&buf)
                );
                out.push((format!("http:flows-{which}"), buf));
                let tab = app.tab_mut(http).as_any_mut().unwrap();
                let h = tab.downcast_mut::<HttpTab>().unwrap();
                h.show_entries_sample("close");
            }
            {
                let tab = app.tab_mut(http).as_any_mut().unwrap();
                tab.downcast_mut::<HttpTab>()
                    .unwrap()
                    .show_entries_sample("open");
                let buf = snapshot(&mut app, W, H);
                let t = screen_text(&buf);
                assert!(
                    t.contains("flows of guard/executeFlow - which one?")
                        && t.contains("Enter applies it")
                        && !t.contains("sample-secret"),
                    "http:flows-on-open: {t}"
                );
                out.push(("http:flows-on-open".into(), buf));
                let tab = app.tab_mut(http).as_any_mut().unwrap();
                tab.downcast_mut::<HttpTab>()
                    .unwrap()
                    .show_entries_sample("close");
            }
        }

        app.open_at(OpenTarget {
            path: dir.join("src/main.rs"),
            line: Some(3),
            col: None,
        });
        out.push(("editor+file".into(), snapshot(&mut app, W, H)));
        press(&mut app, KeyCode::Char(' '), NONE);
        press(&mut app, KeyCode::Char('e'), NONE);
        out.push(("editor+sidebar".into(), snapshot(&mut app, W, H)));
        press(&mut app, KeyCode::Esc, NONE);
        // The daily-driver states: the location picker (references /
        // symbols / diagnostics, with a non-ASCII label), the rename
        // prompt and visual block mode.
        if let Some(&ed) = app.roles.get(&TabRole::Editor) {
            let tab = app.tab_mut(ed).as_any_mut().unwrap();
            tab.downcast_mut::<EditorTab>().unwrap().show_sample_picker();
        }
        out.push(("editor:picker".into(), snapshot(&mut app, W, H)));
        press(&mut app, KeyCode::Esc, NONE);
        for c in [' ', 'r', 'n'] {
            press(&mut app, KeyCode::Char(c), NONE);
        }
        out.push(("editor:rename".into(), snapshot(&mut app, W, H)));
        press(&mut app, KeyCode::Esc, NONE);
        for c in [' ', 'v', 'j', 'l'] {
            press(&mut app, KeyCode::Char(c), NONE);
        }
        out.push(("editor:block".into(), snapshot(&mut app, W, H)));
        press(&mut app, KeyCode::Esc, NONE);
        // The `g` level of the which-key sheet (5.13: gd gD gy gf gx gu gU).
        {
            press(&mut app, KeyCode::Char('g'), NONE);
            app.which_key.pin();
            let buf = snapshot(&mut app, W, H);
            out.push(("shell:which-key-editor-g".into(), buf));
            // One line, paged: `Right` walks to the page holding `gd`.
            let mut text = screen_text(&snapshot(&mut app, W, H));
            for _ in 0..12 {
                if text.contains("go to definition") {
                    break;
                }
                press(&mut app, KeyCode::Right, NONE);
                text = screen_text(&snapshot(&mut app, W, H));
            }
            assert!(text.contains("go to definition"), "{text}");
            out.push((
                "shell:which-key-editor-g-paged".into(),
                snapshot(&mut app, W, H),
            ));
            press(&mut app, KeyCode::Esc, NONE);
            app.which_key.clear();
        }
        // Editor pass 2: the viewer popup (hunk preview / diagnostics
        // float / comment diff) with end-of-line virtual text under it,
        // and the file tree's prompt.
        if let Some(&ed) = app.roles.get(&TabRole::Editor) {
            let tab = app.tab_mut(ed).as_any_mut().unwrap();
            tab.downcast_mut::<EditorTab>().unwrap().show_sample_popup();
        }
        out.push(("editor:popup".into(), snapshot(&mut app, W, H)));
        press(&mut app, KeyCode::Esc, NONE);
        if let Some(&ed) = app.roles.get(&TabRole::Editor) {
            let tab = app.tab_mut(ed).as_any_mut().unwrap();
            tab.downcast_mut::<EditorTab>().unwrap().show_sample_tree_prompt();
        }
        out.push(("editor:tree-prompt".into(), snapshot(&mut app, W, H)));
        press(&mut app, KeyCode::Esc, NONE);
        // The debug panel with a trace line, the Output pane focused:
        // two columns at this width, four at 200, one at 70.
        if let Some(&ed) = app.roles.get(&TabRole::Editor) {
            let tab = app.tab_mut(ed).as_any_mut().unwrap();
            tab.downcast_mut::<EditorTab>()
                .unwrap()
                .show_sample_debug_panel();
        }
        let buf = snapshot(&mut app, W, H);
        assert!(
            screen_text(&buf).contains("debug | idle | console | f zoom | t protocol"),
            "{}",
            screen_text(&buf)
        );
        out.push(("editor:debug-output".into(), buf));
        out.push((
            "editor:debug-output@200x40".into(),
            snapshot(&mut app, 200, 40),
        ));
        out.push((
            "editor:debug-output@70x40".into(),
            snapshot(&mut app, 70, 40),
        ));
        out.push((
            "editor:debug-output@90x40".into(),
            snapshot(&mut app, 90, 40),
        ));
        // `t`: the protocol view (the raw trace), then back.
        press(&mut app, KeyCode::Char('t'), NONE);
        let buf = snapshot(&mut app, W, H);
        assert!(
            screen_text(&buf).contains("debug | idle | protocol | f zoom | t console")
                && screen_text(&buf).contains("!! debug   kludge-dap manager init"),
            "{}",
            screen_text(&buf)
        );
        out.push(("editor:debug-protocol".into(), buf));
        out.push((
            "editor:debug-protocol@200x40".into(),
            snapshot(&mut app, 200, 40),
        ));
        press(&mut app, KeyCode::Char('t'), NONE);
        // The Output pane's `:` REPL line, an expression typed.
        press(&mut app, KeyCode::Char(':'), NONE);
        type_str(&mut app, "self.user");
        let buf = snapshot(&mut app, W, H);
        assert!(
            screen_text(&buf).contains("debug | idle | repl | Enter eval | Up Down history")
                && screen_text(&buf).contains(">  self.user"),
            "{}",
            screen_text(&buf)
        );
        out.push(("editor:debug-repl".into(), buf));
        press(&mut app, KeyCode::Esc, NONE);
        press(&mut app, KeyCode::Tab, NONE);
        out.push(("editor:debug-stack".into(), snapshot(&mut app, W, H)));
        // The Variables pane: an expanded dict, a nested one, a `... N
        // more` tail, and the `c` prompt open on a row.
        if let Some(&ed) = app.roles.get(&TabRole::Editor) {
            let tab = app.tab_mut(ed).as_any_mut().unwrap();
            tab.downcast_mut::<EditorTab>()
                .unwrap()
                .show_sample_debug_variables();
        }
        let buf = snapshot(&mut app, W, H);
        assert!(
            screen_text(&buf).contains("- d :dict")
                && screen_text(&buf).contains("... 3 more")
                && screen_text(&buf).contains(" set x  7"),
            "{}",
            screen_text(&buf)
        );
        out.push(("editor:debug-variables".into(), buf));
        out.push((
            "editor:debug-variables@200x40".into(),
            snapshot(&mut app, 200, 40),
        ));
        press(&mut app, KeyCode::Esc, NONE);
        // `<leader> o` hides the panel (and gives the keys back).
        press(&mut app, KeyCode::Char(' '), NONE);
        press(&mut app, KeyCode::Char('o'), NONE);
        // `:preview` on the README: the rendered markdown split.
        app.open_at(OpenTarget {
            path: dir.join("README.md"),
            line: Some(1),
            col: None,
        });
        type_str(&mut app, ":preview\n");
        app.poll_async();
        let buf = snapshot(&mut app, W, H);
        assert!(
            screen_text(&buf).contains("preview: README.md"),
            "{}",
            screen_text(&buf)
        );
        out.push(("editor:md-preview".into(), buf));
        // `<leader> l` gives it the keys; `:q` there closes it.
        press(&mut app, KeyCode::Char(' '), NONE);
        press(&mut app, KeyCode::Char('l'), NONE);
        type_str(&mut app, ":q\n");
        // A debug set's header (8.0): three apps, states mixed, on the
        // buffer bar's row.
        if let Some(&ed) = app.roles.get(&TabRole::Editor) {
            let tab = app.tab_mut(ed).as_any_mut().unwrap();
            tab.downcast_mut::<EditorTab>().unwrap().show_sample_debug_set(true);
        }
        let buf = snapshot(&mut app, W, H);
        assert!(
            screen_text(&buf).contains("1 api [attached]  2 web [stopped]  3 worker [off]"),
            "{}",
            screen_text(&buf)
        );
        out.push(("editor:debug-set-header".into(), buf));
        // `<leader> w l` (8.14) in the set: its apps with their states,
        // then the other workspaces dimmed.
        type_str(&mut app, ":wsave glyphs\n");
        press(&mut app, KeyCode::Char(' '), NONE);
        press(&mut app, KeyCode::Char('w'), NONE);
        press(&mut app, KeyCode::Char('l'), NONE);
        let buf = snapshot(&mut app, W, H);
        assert!(
            screen_text(&buf).contains(" workspaces (")
                && screen_text(&buf).contains("1 api [attached]"),
            "{}",
            screen_text(&buf)
        );
        out.push(("editor:workspace-list".into(), buf));
        press(&mut app, KeyCode::Esc, NONE);
        if let Some(&ed) = app.roles.get(&TabRole::Editor) {
            let tab = app.tab_mut(ed).as_any_mut().unwrap();
            tab.downcast_mut::<EditorTab>().unwrap().show_sample_debug_set(false);
        }

        // Cloud: every view not configured (no keys in the profile), then
        // the three views over the mocks - lists, details, the filter
        // form, a login command missing an input, a write's confirm and
        // put form.
        #[cfg(feature = "tab-cloud")]
        if let Some(cloud) = tab_named(&app, "Cloud") {
            use kludge_tab_cloud::auth::CloudEnv;
            use kludge_tab_cloud::mock::{Mocks, configured_env};
            let install = |app: &mut App, env: CloudEnv, writes: bool| -> Mocks {
                let mocks = Mocks::sample();
                let t = app.tab_mut(cloud).as_any_mut().unwrap();
                let c = t.downcast_mut::<CloudTab>().unwrap();
                c.install_for_tests(mocks.backends(), env);
                c.set_allow_writes(writes);
                mocks
            };
            app.set_active(cloud);
            // No top bar: the status row (the last row) names the tab in
            // front by its position in the default order, and the profile.
            let status = row_text(&snapshot(&mut app, W, H), H - 1);
            assert!(
                status.contains(" 4 Cloud ") && status.contains("profile:"),
                "{status}"
            );
            install(&mut app, CloudEnv::new("guard", vec![], vec![]), false);
            for (d, name) in [('1', "valkey"), ('2', "s3"), ('3', "dynamo"), ('4', "vault")] {
                press(&mut app, KeyCode::Char(d), NONE);
                assert_eq!(app.active, cloud, "{d} is a Cloud view, not a tab jump");
                let buf = settle(&mut app, 2, |t| t.contains("not configured"));
                assert!(
                    screen_text(&buf).contains("creds:not configured"),
                    "{}",
                    screen_text(&buf)
                );
                out.push((format!("cloud:{name}-not-configured"), buf));
            }
            install(
                &mut app,
                CloudEnv::new(
                    "work",
                    vec![
                        // `{role}` has no value: refused before anything runs.
                        ("CLOUD_LOGIN_CMD".into(), "my-login {user} {role}".into()),
                        ("CLOUD_USER".into(), "me".into()),
                        ("CLOUD_PASSWORD".into(), "pw".into()),
                        ("AWS_REGION".into(), "eu-west-1".into()),
                    ],
                    vec![],
                ),
                false,
            );
            press(&mut app, KeyCode::Char('2'), NONE);
            let buf = settle(&mut app, 3, |t| t.contains("set CLOUD_ROLE in the profile"));
            out.push(("cloud:login-command-missing-input".into(), buf));

            // The automatic login's status texts: running, done, read
            // back from the store, failed.
            let dir = crate::search::test_dir("guard-login");
            let (ok, _) = kludge_tab_cloud::mock::login_script(&dir.join("ok"), "1", 0);
            let (bad, _) = kludge_tab_cloud::mock::login_script(&dir.join("bad"), "0", 2);
            let login_env = |profile: &str, script: &std::path::Path| {
                CloudEnv::new(
                    profile,
                    vec![
                        ("CLOUD_LOGIN_CMD".into(), script.display().to_string()),
                        ("AWS_REGION".into(), "eu-west-1".into()),
                    ],
                    vec![],
                )
            };
            install(&mut app, login_env("guard-login", &ok), false);
            press(&mut app, KeyCode::Char('2'), NONE);
            app.poll_async();
            let buf = snapshot(&mut app, W, H);
            assert!(
                screen_text(&buf).contains("creds:logging in (CLOUD_LOGIN_CMD)..."),
                "{}",
                screen_text(&buf)
            );
            out.push(("cloud:logging-in".into(), buf));
            let buf = settle(&mut app, 10, |t| t.contains("creds:token 54m left"));
            out.push(("cloud:creds-token".into(), buf));
            {
                let t = app.tab_mut(cloud).as_any_mut().unwrap();
                t.downcast_mut::<CloudTab>()
                    .unwrap()
                    .forget_resident_creds();
            }
            let buf = settle(&mut app, 10, |t| {
                t.contains("creds:token 54m left (stored)")
            });
            assert!(
                screen_text(&buf).contains("(stored)"),
                "{}",
                screen_text(&buf)
            );
            out.push(("cloud:creds-stored".into(), buf));
            install(&mut app, login_env("guard-fail", &bad), false);
            let buf = settle(&mut app, 10, |t| t.contains("creds:login failed"));
            assert!(
                screen_text(&buf).contains("CLOUD_LOGIN_CMD exited with code 2"),
                "{}",
                screen_text(&buf)
            );
            out.push(("cloud:login-failed".into(), buf));
            for (name, buf) in out.iter().filter(|(n, _)| n.starts_with("cloud:")) {
                assert!(
                    !screen_text(buf).contains("tab-secret-do-not-show"),
                    "{name} shows the secret"
                );
            }
            let _ = std::fs::remove_dir_all(&dir);

            // Three panes per view: every pane focused, the prompts, the
            // value search, the detail's states, the export chooser, an
            // overwrite confirm, the write confirm and put form.
            let mocks = install(&mut app, configured_env("dev"), true);
            press(&mut app, KeyCode::Char('1'), NONE);
            // A connect lists the first group (`profile:`); `*  all keys`
            // is the row above it.
            let buf = settle(&mut app, 3, |t| t.contains("keys  match profile:*  1"));
            assert!(
                screen_text(&buf).contains("keys  match profile:*  1")
                    && !screen_text(&buf).contains("leaderboard"),
                "{}",
                screen_text(&buf)
            );
            out.push(("cloud:valkey-first-group".into(), buf));
            press(&mut app, KeyCode::Char('['), NONE);
            press(&mut app, KeyCode::Char('k'), NONE);
            press(&mut app, KeyCode::Enter, NONE);
            out.push((
                "cloud:valkey-middle".into(),
                settle(&mut app, 3, |t| t.contains("zset leaderboard  ttl 90s")),
            ));
            press(&mut app, KeyCode::Char('['), NONE);
            out.push(("cloud:valkey-left".into(), snapshot(&mut app, W, H)));
            // The Valkey connections: the add form in both sections (the
            // password drawn as `*`s; aws: the token note and TLS locked),
            // a validation error, the list with the stored one, the remove
            // confirm.
            press(&mut app, KeyCode::Char('n'), NONE);
            type_str(&mut app, "guard-cache");
            press(&mut app, KeyCode::Tab, NONE);
            let buf = snapshot(&mut app, W, H);
            assert!(screen_text(&buf).contains("add a Valkey connection"));
            out.push(("cloud:valkey-conn-form".into(), buf));
            press(&mut app, KeyCode::Char(' '), NONE);
            out.push((
                "cloud:valkey-conn-other-section-form".into(),
                snapshot(&mut app, W, H),
            ));
            if screen_text(&snapshot(&mut app, W, H)).contains("section    [aws]") {
                press(&mut app, KeyCode::Char(' '), NONE);
            }
            press(&mut app, KeyCode::Tab, NONE);
            type_str(&mut app, "127.0.0.1");
            press(&mut app, KeyCode::Tab, NONE);
            for _ in 0..4 {
                press(&mut app, KeyCode::Backspace, NONE);
            }
            type_str(&mut app, "0");
            press(&mut app, KeyCode::Enter, NONE);
            let buf = snapshot(&mut app, W, H);
            assert!(
                screen_text(&buf).contains("port: 1..65535"),
                "{}",
                screen_text(&buf)
            );
            out.push(("cloud:valkey-conn-error-form".into(), buf));
            press(&mut app, KeyCode::Backspace, NONE);
            type_str(&mut app, "7000");
            press(&mut app, KeyCode::Tab, NONE);
            type_str(&mut app, "u");
            press(&mut app, KeyCode::Tab, NONE);
            type_str(&mut app, "conn-pw-SECRET");
            press(&mut app, KeyCode::Tab, NONE);
            press(&mut app, KeyCode::Tab, NONE);
            out.push((
                "cloud:valkey-conn-filled-form".into(),
                snapshot(&mut app, W, H),
            ));
            press(&mut app, KeyCode::Enter, NONE);
            let buf = settle(&mut app, 3, |t| t.contains("guard-cache  127.0"));
            assert!(
                screen_text(&buf).contains("guard-cache  127.0"),
                "{}",
                screen_text(&buf)
            );
            out.push(("cloud:valkey-connections".into(), buf));
            // Rows: [aws], [manual], profile, guard-cache.
            press(&mut app, KeyCode::Char('g'), NONE);
            type_str(&mut app, "jjj");
            press(&mut app, KeyCode::Char('d'), NONE);
            let buf = snapshot(&mut app, W, H);
            assert!(screen_text(&buf).contains("remove Valkey connection guard-cache?"));
            out.push(("cloud:valkey-conn-delete-confirm".into(), buf));
            press(&mut app, KeyCode::Char('y'), NONE);
            let _ = settle(&mut app, 3, |t| !t.contains("guard-cache  127.0"));
            for (name, buf) in out
                .iter()
                .filter(|(n, _)| n.starts_with("cloud:valkey-conn"))
            {
                assert!(
                    !screen_text(buf).contains("conn-pw-SECRET"),
                    "{name} shows the password"
                );
            }
            press(&mut app, KeyCode::Char('g'), NONE);
            press(&mut app, KeyCode::Char(']'), NONE);
            press(&mut app, KeyCode::Char('j'), NONE);
            press(&mut app, KeyCode::Enter, NONE);
            let buf = settle(&mut app, 3, |t| t.contains("role  | admin"));
            out.push(("cloud:valkey".into(), buf));
            press(&mut app, KeyCode::Char('h'), NONE);
            // `w` in the keys: the watch's title and status.
            press(&mut app, KeyCode::Char('w'), NONE);
            let buf = snapshot(&mut app, W, H);
            assert!(
                screen_text(&buf).contains("watch 5s")
                    && screen_text(&buf).contains("watch: every 5s (w stops)"),
                "{}",
                screen_text(&buf)
            );
            out.push(("cloud:valkey-watch".into(), buf));
            press(&mut app, KeyCode::Char('w'), NONE);
            // `R` on a value gone from the server: the title and the status
            // say so (the one change a re-read makes to the view).
            let mut gone = mocks.kv.keys.clone();
            gone.remove("profile:1");
            mocks.kv.set_live(gone);
            press(&mut app, KeyCode::Char('R'), NONE);
            let buf = settle(&mut app, 3, |t| t.contains("profile:1: (key gone)"));
            assert!(
                screen_text(&buf).contains("profile:1  (key gone)"),
                "{}",
                screen_text(&buf)
            );
            out.push(("cloud:valkey-key-gone".into(), buf));
            mocks.kv.set_live(mocks.kv.keys.clone());
            press(&mut app, KeyCode::Char('R'), NONE);
            let _ = settle(&mut app, 3, |t| t.contains("role  | admin"));
            press(&mut app, KeyCode::Char('/'), NONE);
            type_str(&mut app, "user");
            out.push((
                "cloud:valkey-filter-prompt".into(),
                snapshot(&mut app, W, H),
            ));
            press(&mut app, KeyCode::Esc, NONE);
            // `?` is the tab's here (the value search), not help.
            press(&mut app, KeyCode::Char('?'), NONE);
            assert!(app.help.is_none(), "? is the Valkey value search");
            type_str(&mut app, "ada");
            out.push(("cloud:valkey-value-prompt".into(), snapshot(&mut app, W, H)));
            press(&mut app, KeyCode::Enter, NONE);
            let buf = settle(&mut app, 3, |t| t.contains("?ada: 3 hits"));
            assert!(
                screen_text(&buf).contains("3 hit(s) in 6/6 key(s)"),
                "{}",
                screen_text(&buf)
            );
            out.push(("cloud:valkey-value-hits".into(), buf));
            press(&mut app, KeyCode::Esc, NONE);
            press(&mut app, KeyCode::Char('s'), NONE);
            out.push(("cloud:valkey-export-form".into(), snapshot(&mut app, W, H)));
            press(&mut app, KeyCode::Esc, NONE);
            press(&mut app, KeyCode::Char('2'), NONE);
            out.push((
                "cloud:s3-buckets".into(),
                settle(&mut app, 3, |t| t.contains("buckets  2")),
            ));
            type_str(&mut app, "j\n");
            let buf = settle(&mut app, 3, |t| t.contains("s3://logs/  3"));
            out.push(("cloud:s3-objects".into(), buf));
            type_str(&mut app, "j\n");
            let buf = settle(&mut app, 3, |t| t.contains("\"level\": \"info\""));
            out.push(("cloud:s3-object".into(), buf));
            type_str(&mut app, "zM");
            out.push(("cloud:s3-object-folded".into(), snapshot(&mut app, W, H)));
            type_str(&mut app, "/level\n");
            out.push(("cloud:s3-object-search".into(), snapshot(&mut app, W, H)));
            press(&mut app, KeyCode::Char('.'), NONE);
            out.push((
                "cloud:s3-object-path-prompt".into(),
                snapshot(&mut app, W, H),
            ));
            press(&mut app, KeyCode::Esc, NONE);
            press(&mut app, KeyCode::Char('f'), NONE);
            let buf = snapshot(&mut app, W, H);
            assert!(
                screen_text(&buf).contains("full size: f back"),
                "{}",
                screen_text(&buf)
            );
            out.push(("cloud:s3-object-full".into(), buf));
            press(&mut app, KeyCode::Char('f'), NONE);
            // The detail is a vim viewer: a `V` selection and a `v` one.
            type_str(&mut app, "ggjVj");
            out.push(("cloud:s3-object-visual".into(), snapshot(&mut app, W, H)));
            press(&mut app, KeyCode::Esc, NONE);
            type_str(&mut app, "wve");
            out.push((
                "cloud:s3-object-visual-char".into(),
                snapshot(&mut app, W, H),
            ));
            press(&mut app, KeyCode::Esc, NONE);
            // Export the body twice: the second asks before overwriting.
            press(&mut app, KeyCode::Char('s'), NONE);
            out.push(("cloud:s3-export-form".into(), snapshot(&mut app, W, H)));
            press(&mut app, KeyCode::Enter, NONE);
            let _ = settle(&mut app, 3, |_| dir.join("config.json").exists());
            let _ = settle(&mut app, 1, |t| t.contains("exported 1 object"));
            press(&mut app, KeyCode::Char('s'), NONE);
            press(&mut app, KeyCode::Enter, NONE);
            let buf = settle(&mut app, 3, |t| t.contains("exists: overwrite it?"));
            out.push(("cloud:s3-overwrite-confirm".into(), buf));
            press(&mut app, KeyCode::Char('n'), NONE);
            let _ = std::fs::remove_file(dir.join("config.json"));
            press(&mut app, KeyCode::Char('['), NONE);
            press(&mut app, KeyCode::Char('D'), NONE);
            let buf = snapshot(&mut app, W, H);
            assert!(
                screen_text(&buf).contains("delete s3://logs/config.json?"),
                "{}",
                screen_text(&buf)
            );
            out.push(("cloud:s3-delete-confirm".into(), buf));
            press(&mut app, KeyCode::Char('n'), NONE);
            press(&mut app, KeyCode::Char('P'), NONE);
            out.push(("cloud:s3-put-form".into(), snapshot(&mut app, W, H)));
            press(&mut app, KeyCode::Esc, NONE);
            press(&mut app, KeyCode::Char('3'), NONE);
            out.push((
                "cloud:dynamo-tables".into(),
                settle(&mut app, 3, |t| t.contains("tables  2")),
            ));
            type_str(&mut app, "j\n");
            let buf = settle(&mut app, 3, |t| t.contains("users  3"));
            out.push(("cloud:dynamo-items".into(), buf));
            press(&mut app, KeyCode::Char('s'), NONE);
            let buf = snapshot(&mut app, W, H);
            assert!(
                screen_text(&buf).contains("< jsonl >"),
                "{}",
                screen_text(&buf)
            );
            out.push(("cloud:dynamo-export-form".into(), buf));
            press(&mut app, KeyCode::Esc, NONE);
            press(&mut app, KeyCode::Enter, NONE);
            let buf = snapshot(&mut app, W, H);
            assert!(
                screen_text(&buf).contains("\"name\": \"Ada\""),
                "{}",
                screen_text(&buf)
            );
            out.push(("cloud:dynamo-item".into(), buf));
            press(&mut app, KeyCode::Char('r'), NONE);
            let buf = snapshot(&mut app, W, H);
            assert!(
                screen_text(&buf).contains("\"S\": \"Ada\""),
                "{}",
                screen_text(&buf)
            );
            out.push(("cloud:dynamo-item-raw".into(), buf));

            // The typed Valkey views (one key per shape), the DynamoDB
            // query form and its results, a filter-expression scan (another
            // profile name: the views start over).
            {
                let mocks = kludge_tab_cloud::mock::Mocks::typed();
                let t = app.tab_mut(cloud).as_any_mut().unwrap();
                let c = t.downcast_mut::<CloudTab>().unwrap();
                c.install_for_tests(mocks.backends(), configured_env("typed"));
            }
            press(&mut app, KeyCode::Char('1'), NONE);
            let _ = settle(&mut app, 3, |t| t.contains("strm events"));
            press(&mut app, KeyCode::Enter, NONE);
            let buf = settle(&mut app, 3, |t| t.contains("field | value"));
            out.push(("cloud:valkey-hash".into(), buf));
            press(&mut app, KeyCode::Char('.'), NONE);
            type_str(&mut app, "pre");
            out.push((
                "cloud:valkey-hash-rows-prompt".into(),
                snapshot(&mut app, W, H),
            ));
            press(&mut app, KeyCode::Enter, NONE);
            out.push(("cloud:valkey-hash-rows".into(), snapshot(&mut app, W, H)));
            press(&mut app, KeyCode::Esc, NONE);
            type_str(&mut app, "jjj");
            press(&mut app, KeyCode::Enter, NONE);
            let buf = snapshot(&mut app, W, H);
            assert!(
                screen_text(&buf).contains("field prefs (Esc table)"),
                "{}",
                screen_text(&buf)
            );
            out.push(("cloud:valkey-hash-value".into(), buf));
            press(&mut app, KeyCode::Esc, NONE);
            for (name, done) in [
                ("cloud:valkey-list", "job-000"),
                ("cloud:valkey-set", "| m000"),
                ("cloud:valkey-zset", "| p000"),
                ("cloud:valkey-stream", "1700000000002-0 |"),
            ] {
                press(&mut app, KeyCode::Char('['), NONE);
                type_str(&mut app, "j\n");
                out.push((name.into(), settle(&mut app, 3, |t| t.contains(done))));
            }
            press(&mut app, KeyCode::Char('['), NONE);
            press(&mut app, KeyCode::Char('k'), NONE);
            press(&mut app, KeyCode::Char('k'), NONE);
            press(&mut app, KeyCode::Char('k'), NONE);
            press(&mut app, KeyCode::Enter, NONE);
            let _ = settle(&mut app, 3, |t| t.contains("job-000"));
            press(&mut app, KeyCode::Char('m'), NONE);
            out.push((
                "cloud:valkey-list-more".into(),
                settle(&mut app, 3, |t| t.contains("400 of 450")),
            ));
            press(&mut app, KeyCode::Char('['), NONE);
            press(&mut app, KeyCode::Char('3'), NONE);
            let _ = settle(&mut app, 3, |t| t.contains("tables  2"));
            press(&mut app, KeyCode::Enter, NONE);
            out.push((
                "cloud:dynamo-scan-counts".into(),
                settle(&mut app, 3, |t| t.contains("250/250 scanned")),
            ));
            press(&mut app, KeyCode::Char('Q'), NONE);
            let buf = snapshot(&mut app, W, H);
            assert!(
                screen_text(&buf).contains("query orders"),
                "{}",
                screen_text(&buf)
            );
            out.push(("cloud:dynamo-query-form".into(), buf));
            press(&mut app, KeyCode::Up, NONE);
            press(&mut app, KeyCode::Right, NONE);
            press(&mut app, KeyCode::Down, NONE);
            type_str(&mut app, "open");
            out.push((
                "cloud:dynamo-query-index-form".into(),
                snapshot(&mut app, W, H),
            ));
            press(&mut app, KeyCode::Enter, NONE);
            out.push((
                "cloud:dynamo-query-results".into(),
                settle(&mut app, 3, |t| t.contains("orders (query)  100 of ?")),
            ));
            press(&mut app, KeyCode::Esc, NONE);
            let _ = settle(&mut app, 3, |t| t.contains("orders  250"));
            type_str(&mut app, "/status = \"open\"\n");
            out.push((
                "cloud:dynamo-filter-expression".into(),
                settle(&mut app, 3, |t| t.contains("orders (filter)  125")),
            ));
            type_str(&mut app, "/c2\n");
            out.push(("cloud:dynamo-filter-plain".into(), snapshot(&mut app, W, H)));

            // Adapt (`A` on a provider's Valkey hash - its only way in):
            // the view row closed / open, `A` on a hash without a
            // provider id, every section, a version diff, the full-size
            // detail, the export form, a failing user store, Valkey down.
            // And the Valkey namespace tree, collapsed and expanded.
            let reinstall = |app: &mut App, b: kludge_tab_cloud::Backends, env: CloudEnv| {
                let t = app.tab_mut(cloud).as_any_mut().unwrap();
                let c = t.downcast_mut::<CloudTab>().unwrap();
                c.install_for_tests(b, env);
            };
            let to_keys = |app: &mut App| {
                press(app, KeyCode::Char('['), NONE);
                press(app, KeyCode::Char('['), NONE);
                press(app, KeyCode::Char('1'), NONE);
                press(app, KeyCode::Char(']'), NONE);
            };
            {
                let mocks = kludge_tab_cloud::mock::Mocks::sample();
                reinstall(&mut app, mocks.backends(), configured_env("adapt-bare"));
            }
            to_keys(&mut app);
            let buf = settle(&mut app, 3, |t| t.contains("keys  match *"));
            let text = screen_text(&buf);
            let row = text
                .lines()
                .find(|l| l.contains(" 1 Valkey "))
                .unwrap_or_default();
            assert!(
                row.contains(" 3 DynamoDB ") && !row.contains("Adapt"),
                "{text}"
            );
            out.push(("cloud:view-row-adapt-closed".into(), buf));
            {
                let mocks = kludge_tab_cloud::mock::adapt_mocks(6, 0);
                reinstall(
                    &mut app,
                    mocks.backends(),
                    kludge_tab_cloud::mock::adapt_env("adapt"),
                );
            }
            to_keys(&mut app);
            out.push((
                "cloud:valkey-tree".into(),
                settle(&mut app, 3, |t| t.contains("adaptv2:dev:  ")),
            ));
            press(&mut app, KeyCode::Char('A'), NONE);
            assert_eq!(app.active, cloud);
            out.push((
                "cloud:adapt-not-a-provider".into(),
                settle(&mut app, 3, |t| t.contains("not an Adapt provider hash")),
            ));
            type_str(&mut app, "jj");
            press(&mut app, KeyCode::Char('A'), NONE);
            let buf = settle(&mut app, 3, |t| {
                t.contains("Adapt: provider-001 (dev)") && t.contains("Health   1!")
            });
            let text = screen_text(&buf);
            let row = text
                .lines()
                .find(|l| l.contains(" 1 Valkey "))
                .unwrap_or_default();
            assert!(
                row.contains(" Adapt ") && !row.contains("4 Adapt"),
                "{text}"
            );
            out.push(("cloud:adapt-provider".into(), buf.clone()));
            out.push(("cloud:view-row-adapt-open".into(), buf));
            for name in ["access", "installs", "runtime", "people", "cache", "health"] {
                press(&mut app, KeyCode::Char('j'), NONE);
                out.push((format!("cloud:adapt-{name}"), snapshot(&mut app, W, H)));
            }
            type_str(&mut app, "/peo");
            out.push(("cloud:adapt-filter-prompt".into(), snapshot(&mut app, W, H)));
            press(&mut app, KeyCode::Esc, NONE);
            press(&mut app, KeyCode::Char('g'), NONE);
            press(&mut app, KeyCode::Char(']'), NONE);
            press(&mut app, KeyCode::Char('j'), NONE);
            press(&mut app, KeyCode::Char('d'), NONE);
            let buf = snapshot(&mut app, W, H);
            assert!(
                screen_text(&buf).contains("diff v3 -> LATEST"),
                "{}",
                screen_text(&buf)
            );
            out.push(("cloud:adapt-version-diff".into(), buf));
            press(&mut app, KeyCode::Esc, NONE);
            press(&mut app, KeyCode::Char('f'), NONE);
            out.push(("cloud:adapt-full-detail".into(), snapshot(&mut app, W, H)));
            press(&mut app, KeyCode::Char('f'), NONE);
            press(&mut app, KeyCode::Char('['), NONE);
            press(&mut app, KeyCode::Char('s'), NONE);
            out.push(("cloud:adapt-export-form".into(), snapshot(&mut app, W, H)));
            press(&mut app, KeyCode::Esc, NONE);
            {
                let mocks = kludge_tab_cloud::mock::adapt_mocks(3, 0);
                let mut env = kludge_tab_cloud::mock::adapt_env("adapt-errors")
                    .env_part()
                    .to_vec();
                env.push(("ADAPT_USER_TABLE".into(), "missing-users".into()));
                reinstall(
                    &mut app,
                    mocks.backends(),
                    CloudEnv::new("adapt-errors", env, vec![]),
                );
            }
            to_keys(&mut app);
            let _ = settle(&mut app, 3, |t| t.contains("adaptv2:dev:  "));
            type_str(&mut app, "j");
            press(&mut app, KeyCode::Char('A'), NONE);
            let _ = settle(&mut app, 3, |t| t.contains("People   4 !"));
            type_str(&mut app, "jjjj");
            out.push((
                "cloud:adapt-section-error".into(),
                settle(&mut app, 3, |t| t.contains("user store failed")),
            ));
            {
                let mocks = kludge_tab_cloud::mock::adapt_mocks(3, 0);
                let b = kludge_tab_cloud::Backends {
                    kv: std::sync::Arc::new(kludge_tab_cloud::mock::Down::new(
                        "valkey: connection refused",
                    )),
                    ..mocks.backends()
                };
                reinstall(&mut app, b, kludge_tab_cloud::mock::adapt_env("adapt-down"));
            }
            to_keys(&mut app);
            out.push((
                "cloud:valkey-down".into(),
                settle(&mut app, 3, |t| t.contains("connection refused")),
            ));
            {
                let mut kv = kludge_tab_cloud::mock::MockKv::default();
                for k in ["a:b:x", "a:b:y", "a:c:z", "q:w", "x:y:z:1", "x:y:z:2"] {
                    kv.keys.insert(
                        k.into(),
                        (kludge_tab_cloud::mock::MockValue::Str("v".into()), -1),
                    );
                }
                let mocks = kludge_tab_cloud::mock::Mocks {
                    kv: std::sync::Arc::new(kv),
                    ..kludge_tab_cloud::mock::Mocks::sample()
                };
                reinstall(&mut app, mocks.backends(), configured_env("tree"));
            }
            to_keys(&mut app);
            let _ = settle(&mut app, 3, |t| t.contains("+ a:  3"));
            press(&mut app, KeyCode::Char('['), NONE);
            type_str(&mut app, "G");
            // The rows end `a:` `q:` `x:y:z:`: up two to `a:`, expand it.
            type_str(&mut app, "kk\n");
            out.push((
                "cloud:valkey-tree-expanded".into(),
                settle(&mut app, 3, |t| {
                    t.contains("- a:  3") && t.contains("b:  2")
                }),
            ));
            // A keyspace with no `:` group: the connect lists nothing and
            // the keys pane says how to pick (never every key).
            {
                let mut kv = kludge_tab_cloud::mock::MockKv::default();
                for k in ["alpha", "beta", "gamma"] {
                    kv.keys.insert(
                        k.into(),
                        (kludge_tab_cloud::mock::MockValue::Str("v".into()), -1),
                    );
                }
                let mocks = kludge_tab_cloud::mock::Mocks {
                    kv: std::sync::Arc::new(kv),
                    ..kludge_tab_cloud::mock::Mocks::sample()
                };
                reinstall(&mut app, mocks.backends(), configured_env("flat"));
            }
            to_keys(&mut app);
            let pick = kludge_tab_cloud::views::valkey::PICK_GROUP;
            let buf = settle(&mut app, 3, |t| t.contains(pick));
            assert!(
                screen_text(&buf).contains(pick) && !screen_text(&buf).contains("alpha"),
                "{}",
                screen_text(&buf)
            );
            out.push(("cloud:valkey-pick-group".into(), buf));
            // Vault (`4`, over the fake Vault on loopback): the top level
            // under the divider, the hint when it may not be listed, the
            // `a` prompt, the lazy tree, a secret masked / one row
            // revealed / all revealed, a deleted version, the metadata, a
            // refused login. The value is on screen only where revealed.
            {
                use kludge_tab_cloud::mock::{VAULT_SECRET, VaultState, vault_env, vault_fake};
                let vault_screens_from = out.len();
                let f = vault_fake(VaultState::sample());
                let mocks = kludge_tab_cloud::mock::Mocks::sample();
                reinstall(&mut app, mocks.backends(), vault_env("vault", &f.address));
                press(&mut app, KeyCode::Char('['), NONE);
                press(&mut app, KeyCode::Char('['), NONE);
                press(&mut app, KeyCode::Char('4'), NONE);
                assert_eq!(app.active, cloud, "4 is the Vault view");
                out.push((
                    "cloud:vault-top-level".into(),
                    settle(&mut app, 3, |t| t.contains("  ap000002/")),
                ));
                press(&mut app, KeyCode::Char('a'), NONE);
                type_str(&mut app, "ap000001");
                out.push(("cloud:vault-app-prompt".into(), snapshot(&mut app, W, H)));
                type_str(&mut app, "\n");
                let _ = settle(&mut app, 3, |t| t.contains("+ plat/"));
                type_str(&mut app, "\n");
                let _ = settle(&mut app, 3, |t| t.contains("+ tenant01/"));
                type_str(&mut app, "j\n");
                out.push((
                    "cloud:vault-tree".into(),
                    settle(&mut app, 3, |t| t.contains("userName")),
                ));
                type_str(&mut app, "jj\n");
                let buf = settle(&mut app, 3, |t| t.contains("password | ********"));
                let text = screen_text(&buf);
                assert!(!text.contains(VAULT_SECRET), "masked:\n{text}");
                out.push(("cloud:vault-secret-masked".into(), buf));
                press(&mut app, KeyCode::Char('v'), NONE);
                let buf = snapshot(&mut app, W, H);
                let text = screen_text(&buf);
                let rows: Vec<&str> = text.lines().filter(|l| l.contains(VAULT_SECRET)).collect();
                assert!(
                    rows.len() == 1 && rows[0].contains("password | "),
                    "exactly the revealed row:\n{text}"
                );
                out.push(("cloud:vault-secret-row-revealed".into(), buf));
                press(&mut app, KeyCode::Char('V'), NONE);
                let buf = snapshot(&mut app, W, H);
                assert!(screen_text(&buf).contains("svc-user"));
                out.push(("cloud:vault-secret-revealed".into(), buf));
                press(&mut app, KeyCode::Char('['), NONE);
                out.push((
                    "cloud:vault-secret-deleted-version".into(),
                    settle(&mut app, 3, |t| t.contains("version 2 is deleted")),
                ));
                press(&mut app, KeyCode::Char(']'), NONE);
                let _ = settle(&mut app, 3, |t| t.contains("version 3 of 3"));
                press(&mut app, KeyCode::Char('m'), NONE);
                out.push(("cloud:vault-metadata".into(), snapshot(&mut app, W, H)));
                press(&mut app, KeyCode::Char('m'), NONE);
                press(&mut app, KeyCode::Char('h'), NONE);
                let buf = snapshot(&mut app, W, H);
                assert!(
                    !screen_text(&buf).contains(VAULT_SECRET),
                    "masked again once left"
                );
                out.push(("cloud:vault-secret-left".into(), buf));
                let mut st = VaultState::sample();
                st.top_forbidden = true;
                let f2 = vault_fake(st);
                reinstall(
                    &mut app,
                    mocks.backends(),
                    vault_env("vault-403", &f2.address),
                );
                out.push((
                    "cloud:vault-top-forbidden".into(),
                    settle(&mut app, 3, |t| {
                        t.contains("(top-level list not permitted;")
                    }),
                ));
                let mut st = VaultState::sample();
                st.role = "someone-else".into();
                let f3 = vault_fake(st);
                reinstall(
                    &mut app,
                    mocks.backends(),
                    vault_env("vault-bad", &f3.address),
                );
                out.push((
                    "cloud:vault-login-failed".into(),
                    settle(&mut app, 3, |t| t.contains("(the login failed: R retries)")),
                ));
                for (name, buf) in &out[vault_screens_from..] {
                    let t = screen_text(buf);
                    assert!(!t.contains("hvs."), "{name} shows a token");
                    if !name.contains("revealed") {
                        assert!(!t.contains(VAULT_SECRET), "{name} shows a value");
                    }
                }
            }
            // Lambda (`5`, over MockLambda): the function list, a filter,
            // a function's every section (the environment masked / one row
            // revealed / all revealed), the logs full size, the export
            // form, refused sections, a refused list, not configured. An
            // environment value is on screen only where revealed.
            {
                use kludge_tab_cloud::mock::{LAMBDA_SECRET, MockLambda, lambda_env};
                let from = out.len();
                let mocks = kludge_tab_cloud::mock::Mocks::sample();
                reinstall(&mut app, mocks.backends(), lambda_env("lambda", &[]));
                press(&mut app, KeyCode::Char('['), NONE);
                press(&mut app, KeyCode::Char('['), NONE);
                press(&mut app, KeyCode::Char('5'), NONE);
                assert_eq!(app.active, cloud, "5 is the Lambda view");
                out.push((
                    "cloud:lambda-functions".into(),
                    settle(&mut app, 3, |t| t.contains("functions 3")),
                ));
                type_str(&mut app, "/ord");
                out.push(("cloud:lambda-filter-prompt".into(), snapshot(&mut app, W, H)));
                press(&mut app, KeyCode::Esc, NONE);
                type_str(&mut app, "gj\n");
                out.push((
                    "cloud:lambda-config".into(),
                    settle(&mut app, 3, |t| t.contains("Logs  200")),
                ));
                type_str(&mut app, "j");
                out.push((
                    "cloud:lambda-env-masked".into(),
                    settle(&mut app, 3, |t| t.contains("DB_PASSWORD | ********")),
                ));
                type_str(&mut app, "\njv");
                out.push((
                    "cloud:lambda-env-row-revealed".into(),
                    snapshot(&mut app, W, H),
                ));
                press(&mut app, KeyCode::Char('V'), NONE);
                out.push(("cloud:lambda-env-revealed".into(), snapshot(&mut app, W, H)));
                press(&mut app, KeyCode::Char('['), NONE);
                for name in ["tags", "versions", "aliases", "policy", "logs"] {
                    press(&mut app, KeyCode::Char('j'), NONE);
                    out.push((format!("cloud:lambda-{name}"), snapshot(&mut app, W, H)));
                }
                type_str(&mut app, "\nf");
                out.push(("cloud:lambda-logs-full".into(), snapshot(&mut app, W, H)));
                press(&mut app, KeyCode::Char('f'), NONE);
                press(&mut app, KeyCode::Char('s'), NONE);
                out.push(("cloud:lambda-export-form".into(), snapshot(&mut app, W, H)));
                press(&mut app, KeyCode::Esc, NONE);
                let denied = kludge_tab_cloud::mock::Mocks {
                    lambda: std::sync::Arc::new(MockLambda {
                        deny: vec!["GetPolicy", "FilterLogEvents"],
                        ..MockLambda::sample()
                    }),
                    ..kludge_tab_cloud::mock::Mocks::sample()
                };
                reinstall(&mut app, denied.backends(), lambda_env("lambda-denied", &[]));
                let _ = settle(&mut app, 3, |t| t.contains("functions 3"));
                press(&mut app, KeyCode::Char('['), NONE);
                press(&mut app, KeyCode::Char('['), NONE);
                type_str(&mut app, "gj\n");
                let _ = settle(&mut app, 3, |t| t.contains("Policy  -"));
                type_str(&mut app, "jjjjj");
                out.push((
                    "cloud:lambda-policy-denied".into(),
                    settle(&mut app, 3, |t| t.contains("not permitted")),
                ));
                let refused = kludge_tab_cloud::mock::Mocks {
                    lambda: std::sync::Arc::new(MockLambda {
                        deny: vec!["ListFunctions"],
                        ..MockLambda::sample()
                    }),
                    ..kludge_tab_cloud::mock::Mocks::sample()
                };
                reinstall(&mut app, refused.backends(), lambda_env("lambda-refused", &[]));
                out.push((
                    "cloud:lambda-list-denied".into(),
                    settle(&mut app, 3, |t| t.contains("list failed: R")),
                ));
                reinstall(
                    &mut app,
                    mocks.backends(),
                    CloudEnv::new("lambda-bare", vec![], vec![]),
                );
                out.push((
                    "cloud:lambda-not-configured".into(),
                    settle(&mut app, 3, |t| t.contains("Lambda: not configured")),
                ));
                for (name, buf) in &out[from..] {
                    let t = screen_text(buf);
                    assert!(!t.contains("presigned-token"), "{name} shows the code url");
                    if !name.contains("revealed") {
                        assert!(!t.contains(LAMBDA_SECRET), "{name} shows a value");
                    }
                }
            }
            for (name, buf) in out.iter().filter(|(n, _)| n.starts_with("cloud:")) {
                assert!(
                    !screen_text(buf).contains("mock-secret-do-not-show"),
                    "{name} shows the secret"
                );
            }
        }

        // The shell keys below (F1, F4, F3, `~`) from the Files tab, by
        // role: the first tab is the Editor now.
        app.set_active(app.roles[&TabRole::Explorer]);
        press(&mut app, KeyCode::F(1), NONE);
        assert!(app.help.is_some(), "F1 opens help");
        let buf = snapshot(&mut app, W, H);
        // The modal opens on the focused pane's keys.
        assert!(
            screen_text(&buf).contains("Here: browse"),
            "{}",
            screen_text(&buf)
        );
        out.push(("help".into(), buf));
        app.help = None;

        // The profile picker: `<leader> p`, `@` on this session's.
        press(&mut app, KeyCode::Char(' '), NONE);
        press(&mut app, KeyCode::Char('p'), NONE);
        assert!(app.profile_picker.is_some(), "<leader> p opens the picker");
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.profile_picker.as_ref().is_some_and(|p| p.loading()) && Instant::now() < deadline
        {
            app.poll_async();
            std::thread::sleep(Duration::from_millis(5));
        }
        let buf = snapshot(&mut app, W, H);
        assert!(
            screen_text(&buf).contains(" app profile "),
            "{}",
            screen_text(&buf)
        );
        out.push(("profile-picker".into(), buf));
        press(&mut app, KeyCode::Esc, NONE);
        assert!(app.profile_picker.is_none());

        press(&mut app, KeyCode::F(4), NONE);
        assert!(app.palette.is_some(), "F4 opens the palette");
        out.push(("palette".into(), snapshot(&mut app, W, H)));
        app.palette = None;

        // The session switcher with no server: this session, one row.
        app.open_session_switch();
        app.service_session_switch(&mut GuardFe);
        let buf = snapshot(&mut app, W, H);
        assert!(screen_text(&buf).contains("standalone: no server"), "{}", screen_text(&buf));
        out.push(("session-switch".into(), buf));
        app.session_switch = None;

        // A newer release: the update notice on the status row.
        app.services.update.set_newer((99, 0, 0));
        let buf = snapshot(&mut app, W, H);
        assert!(screen_text(&buf).contains("v99.0.0 available"), "{}", screen_text(&buf));
        out.push(("shell:update-notice".into(), buf));
        app.services.update.dismiss();

        // `q` on a tab that doesn't capture input: the one-line confirm
        // over the bottom row of the tab. `Esc` stays.
        if let Some(&files) = app.roles.get(&TabRole::Explorer) {
            app.set_active(files);
        }
        press(&mut app, KeyCode::Char('q'), NONE);
        assert!(app.quit_confirm, "q arms the quit confirm");
        let buf = snapshot(&mut app, W, H);
        let text = screen_text(&buf);
        assert!(text.contains("end this session?"), "{text}");
        out.push(("shell:quit-confirm".into(), buf));
        press(&mut app, KeyCode::Esc, NONE);
        assert!(!app.quit_confirm && !app.quit);

        // `[ui] tab_bar = true`: the old bar across the top, every tab in
        // the default order (it fits 120 columns), no status row; the body
        // is one row shorter at the top instead of the bottom.
        {
            let mut config = guard_config();
            config.ui.tab_bar = true;
            let mut barred = test_app(test_services_with(config), dir.to_path_buf());
            let buf = snapshot(&mut barred, W, H);
            let bar = row_text(&buf, 0);
            let at = |s: &str| bar.find(s).unwrap_or_else(|| panic!("{s} in {bar}"));
            assert!(
                at(" 1 Editor ") < at(" 2 Git ")
                    && at(" 2 Git ") < at(" 3 HTTP ")
                    && at(" 3 HTTP ") < at(" 4 Cloud ")
                    && at(" 4 Cloud ") < at(" 5 Notes ")
                    && at(" 5 Notes ") < at(" 6 Settings ")
                    && at(" 6 Settings ") < at(" 7 Explorer ")
                    && !bar.contains(" DB ")
                    && bar.contains("profile:"),
                "{bar}"
            );
            assert!(
                !row_text(&buf, H - 1).contains("? keys"),
                "no status row with the bar"
            );
            out.push(("shell:tab-bar".into(), buf));
        }
        // The tab group's sheet (`<leader> <leader>`), the tab and the
        // profile in its title.
        {
            press(&mut app, KeyCode::Char(' '), NONE);
            press(&mut app, KeyCode::Char(' '), NONE);
            app.which_key.pin();
            let buf = snapshot(&mut app, W, H);
            let text = screen_text(&buf);
            assert!(text.contains("+tab") || text.contains("editor"), "{text}");
            assert!(text.contains("profile:"), "{text}");
            out.push(("shell:which-key-tabs".into(), buf));
            press(&mut app, KeyCode::Esc, NONE);
            app.which_key.clear();
        }

        press(&mut app, KeyCode::F(3), NONE);
        assert!(app.search.is_some(), "F3 opens search");
        // Wait out the walk (its spinner is a transient, not a layout),
        // then give the preview a moment to load.
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut settle = 20;
        while let Some(m) = app.search.as_mut() {
            m.poll();
            if m.files.walk_rx.is_none() {
                settle -= 1;
            }
            if settle == 0 || Instant::now() > deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        {
            // Files over an empty query: the hint block above the walk,
            // the mode's keys in the footer.
            let buf = snapshot(&mut app, W, H);
            let text = screen_text(&buf);
            assert!(
                text.contains("narrow: in:src/  t:py  g:*.rs  !g:*_test.py"),
                "{text}"
            );
            assert!(text.contains("F6 folder | F7 filter | F1 help | Tab mode"), "{text}");
            out.push(("search".into(), buf));
        }
        // Text over an empty query, then F1: the `?` modal over the
        // search, on the Text section.
        if let Some(m) = app.search.as_mut() {
            m.mode = SearchMode::Text;
        }
        {
            let buf = snapshot(&mut app, W, H);
            let text = screen_text(&buf);
            assert!(text.contains("type to search  (F1 help)"), "{text}");
            assert!(text.contains("F7 filter | F1 help | F2 replace"), "{text}");
            out.push(("search:text-empty".into(), buf));
        }
        press(&mut app, KeyCode::F(1), NONE);
        assert!(app.help.is_some(), "F1 opens help over the search");
        out.push(("search:help".into(), snapshot(&mut app, W, H)));
        press(&mut app, KeyCode::Esc, NONE);
        assert!(app.help.is_none() && app.search.is_some());
        // Ask before a question: its keys, no `F2 to chat` yet.
        if let Some(m) = app.search.as_mut() {
            m.mode = SearchMode::Ask;
        }
        {
            let buf = snapshot(&mut app, W, H);
            let text = screen_text(&buf);
            assert!(text.contains("Enter ask | F6 folder | F1 help"), "{text}");
            out.push(("search:ask-empty".into(), buf));
        }
        if let Some(m) = app.search.as_mut() {
            m.mode = SearchMode::Files;
        }
        // Filter chips in the header (tokens; one unknown type).
        for c in "t:py t:nosuch g:services/a/** !g:*_test.py in:src/ x".chars() {
            press(&mut app, KeyCode::Char(c), NONE);
        }
        out.push(("search:chips".into(), snapshot(&mut app, W, H)));
        // The F6 root form, with a bad path's error in its title.
        press(&mut app, KeyCode::F(6), NONE);
        for c in "no-such-dir".chars() {
            press(&mut app, KeyCode::Char(c), NONE);
        }
        press(&mut app, KeyCode::Enter, NONE);
        out.push(("search:root-form".into(), snapshot(&mut app, W, H)));
        press(&mut app, KeyCode::Esc, NONE);
        // The F7 filter form.
        press(&mut app, KeyCode::F(7), NONE);
        for c in "py rs".chars() {
            press(&mut app, KeyCode::Char(c), NONE);
        }
        out.push(("search:filter-form".into(), snapshot(&mut app, W, H)));
        press(&mut app, KeyCode::Esc, NONE);
        // RAG: no index for the root, then indexing it (`i`).
        if let Some(m) = app.search.as_mut() {
            m.mode = SearchMode::Rag;
            m.rag.shown = Some(crate::search::rag::RagOutcome::NoIndex(
                crate::search::rag::no_index_message(&m.root),
            ));
        }
        out.push(("search:rag-empty".into(), snapshot(&mut app, W, H)));
        if let Some(m) = app.search.as_mut() {
            let mut job = crate::search::index_job::IndexJob::stub(m.root.clone());
            job.progress = kludge_agents::index::IndexProgress {
                done: 120,
                total: 400,
            };
            m.indexing = Some(job);
        }
        out.push(("search:indexing".into(), snapshot(&mut app, W, H)));
        // RAG: a packed neighbourhood (a decision note, two chunks), the
        // rows with the keys; then Ask over the same pack, answered.
        if let Some(m) = app.search.as_mut() {
            m.indexing = None;
            m.mode = SearchMode::Rag;
            m.query = "retry client".into();
            m.handle_key(crossterm::event::KeyEvent::new(KeyCode::Char(' '), NONE));
            m.handle_key(crossterm::event::KeyEvent::new(KeyCode::Backspace, NONE));
            let n = crate::search::rag::sample_neighbourhood(&m.root);
            m.show_rag(
                m.run_key(),
                crate::search::rag::RagOutcome::Found(Box::new(n)),
            );
            m.handle_key(crossterm::event::KeyEvent::new(KeyCode::Down, NONE));
            m.handle_key(crossterm::event::KeyEvent::new(KeyCode::Char('j'), NONE));
        }
        {
            let buf = snapshot(&mut app, W, H);
            let text = screen_text(&buf);
            assert!(
                text.contains("[decision]") && text.contains("[chunk]"),
                "{text}"
            );
            assert!(text.contains("= / - budget"), "{text}");
            out.push(("search:rag".into(), buf));
        }
        // Vector: code rows of two files and a note, the note selected
        // (its body in the preview).
        let rag_query = app.search.as_mut().map(|m| {
            let q = m.query.clone();
            m.mode = SearchMode::Vector;
            m.rag_rows = false;
            let rows = crate::search::vector::sample_rows(&m.root);
            m.show_vector(m.run_key(), crate::search::vector::VectorOutcome::Found(rows));
            m.selected = 1;
            q
        });
        {
            let buf = snapshot(&mut app, W, H);
            let text = screen_text(&buf);
            assert!(
                text.contains("0.71  code  ") && text.contains("0.64  note  Token rotation"),
                "{text}"
            );
            assert!(text.contains("Rotate the signing key weekly."), "{text}");
            out.push(("search:vector".into(), buf));
        }
        if let (Some(m), Some(q)) = (app.search.as_mut(), rag_query) {
            m.mode = SearchMode::Rag;
            m.query = q;
        }
        if let Some(m) = app.search.as_mut() {
            let p = m.rag_packed().cloned().unwrap_or_default();
            m.mode = SearchMode::Ask;
            m.rag_rows = false;
            m.selected = 1;
            m.ask.last_asked = Some("retry client".into());
            m.ask.answer = "Client.get retries three times [1] [2].".into();
            m.ask.sources = p.sections;
            m.ask.status = crate::search::ask::AskStatus::Done;
        }
        {
            let buf = snapshot(&mut app, W, H);
            let text = screen_text(&buf);
            assert!(text.contains("Enter ask | F2 to chat | F1 help"), "{text}");
            out.push(("search:ask".into(), buf));
        }
        // Text mode's replace preview (F2), reviewing, one hit excluded.
        if let Some(m) = app.search.as_mut() {
            m.indexing = None;
            m.mode = SearchMode::Text;
            m.text.rx = None;
            m.text.hits = (1..6)
                .map(|i| crate::search::grep::GrepHit {
                    path: m.root.join("src/main.rs"),
                    line: i,
                    col: 1,
                    preview: format!("let foo_{i} = foo(\"caf\u{e9}\");"),
                })
                .collect();
            m.open_replace();
        }
        for c in "bar".chars() {
            press(&mut app, KeyCode::Char(c), NONE);
        }
        press(&mut app, KeyCode::Enter, NONE);
        press(&mut app, KeyCode::Down, NONE);
        press(&mut app, KeyCode::Char(' '), NONE);
        out.push(("search:replace".into(), snapshot(&mut app, W, H)));
        app.search = None;

        // Process popup, filtered to nothing: process names are the
        // system's data, not our strings (truncation has its own test).
        press(&mut app, KeyCode::Char('~'), NONE);
        assert!(app.process_open, "~ opens the process popup");
        for c in "/zz-no-such-process".chars() {
            press(&mut app, KeyCode::Char(c), NONE);
        }
        press(&mut app, KeyCode::Enter, NONE);
        out.push(("process".into(), snapshot(&mut app, W, H)));
        app.set_process_open(false);

        press(&mut app, KeyCode::Char('\\'), NONE);
        out.push(("chat".into(), snapshot(&mut app, W, H)));
        // `!help`: the command table, as the transcript shows it.
        for c in "!help".chars() {
            press(&mut app, KeyCode::Char(c), NONE);
        }
        press(&mut app, KeyCode::Enter, NONE);
        out.push(("chat:help".into(), snapshot(&mut app, W, H)));
        // Unfocused: the title names `<leader> i`.
        press(&mut app, KeyCode::Esc, NONE);
        assert!(!app.chat_focused);
        out.push(("chat:unfocused".into(), snapshot(&mut app, W, H)));

        // `!design`'s counts line, waiting for `y` (K3).
        {
            use kludge_kg::{Packed, Section, SectionKind};
            let s = |kind, header: &str| Section {
                kind,
                header: header.into(),
                body: "x".into(),
                tokens: 40,
                anchor: None,
            };
            let packed = Packed {
                sections: vec![
                    s(SectionKind::Decision, "--- note: Decision: retries (decision, linked) ---"),
                    s(SectionKind::HubLayout, "--- repo: api ---"),
                    s(SectionKind::Chunk, "--- api/app/users.py:3-6  method UserRepo.find ---"),
                    s(SectionKind::Chunk, "--- web_lib/web_lib/http.py:1-9 ---"),
                ],
                tokens: 3400,
                left_out: 2,
                per_repo: vec![("api".into(), 1), ("web_lib".into(), 1)],
            };
            app.chat
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .arm_design_for_test(&mut app.chat_view, packed);
        }
        out.push(("chat:design-confirm".into(), snapshot(&mut app, W, H)));
        // `!why`'s card (K3).
        app.chat
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_lines_for_test(crate::chat::sample_why_card());
        out.push(("chat:why".into(), snapshot(&mut app, W, H)));
        out
    }

    /// An in-memory clipboard for the Settings states (the real one is
    /// the user's).
    #[cfg(feature = "tab-settings")]
    #[derive(Clone, Default)]
    struct GuardClip(Arc<Mutex<String>>);

    #[cfg(feature = "tab-settings")]
    impl GuardClip {
        fn new(text: &str) -> Self {
            let c = Self::default();
            c.put(text);
            c
        }
        fn put(&self, text: &str) {
            *self.0.lock().unwrap_or_else(|e| e.into_inner()) = text.to_string();
        }
        fn text(&self) -> String {
            self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
        }
    }

    #[cfg(feature = "tab-settings")]
    impl kludge_tab_settings::Clip for GuardClip {
        fn get(&mut self) -> Result<String, String> {
            Ok(self.text())
        }
        fn set(&mut self, text: &str) -> Result<(), String> {
            self.put(text);
            Ok(())
        }
    }

    #[cfg(feature = "tab-settings")]
    fn guard_settings(app: &mut App, i: usize) -> &mut kludge_tab_settings::SettingsTab {
        app.tab_mut(i)
            .as_any_mut()
            .and_then(|a| a.downcast_mut::<kludge_tab_settings::SettingsTab>())
            .expect("the Settings tab")
    }

    /// Every flagged cell as `screen y x U+XXXX char | row`.
    fn offenders(screens: &[(String, ratatui::buffer::Buffer)]) -> Vec<String> {
        let mut bad = Vec::new();
        for (name, buf) in screens {
            for y in 0..buf.area.height {
                for x in 0..buf.area.width {
                    for c in buf[(x, y)].symbol().chars().filter(|&c| !allowed(c)) {
                        bad.push(format!(
                            "{name}\t{y}\t{x}\tU+{:04X}\t{c}\t{}",
                            c as u32,
                            row_text(buf, y).trim_end()
                        ));
                    }
                }
            }
        }
        bad
    }

    #[test]
    fn every_screen_draws_only_ascii_and_box_drawing() {
        // The default overlay background is none; the guard paints one
        // so it can tell overlays (on it) from tabs and popup editors
        // (never on it). On this thread only: every `Services` another
        // test builds sets the process-wide colour, so the global
        // cannot be relied on while the screens render.
        struct ThreadBg;
        impl Drop for ThreadBg {
            fn drop(&mut self) {
                kludge_tab_api::overlay::set_thread_background(None);
            }
        }
        let bg = Color::Rgb(0x14, 0x16, 0x20);
        kludge_tab_api::overlay::set_thread_background(Some(Some(bg)));
        let _thread_bg = ThreadBg;
        let dir = crate::search::test_dir("glyphs");
        let screens = screens(&dir);
        // `GUARD_DUMP=<prefix>` prints the matching screens (eyeballing).
        if let Some(p) = std::env::var_os("GUARD_DUMP") {
            let p = p.to_string_lossy().into_owned();
            for (name, buf) in screens.iter().filter(|(n, _)| n.starts_with(&p)) {
                println!("== {name}\n{}", screen_text(buf));
            }
        }
        let bad = offenders(&screens);
        let _ = std::fs::remove_dir_all(&dir);
        // The overlay background (painted above): overlays sit on it,
        // tabs never do. Popup editors (`git:commit`, `notes:editor`)
        // are not overlays here: they sit on the terminal palette like
        // the Editor tab (`overlay::clear_plain`), so they fall in the
        // "never" branch.
        let overlays = [
            "git:review-worktree",
            "git:review-visual",
            "git:review-commit",
            "git:review-collapsed",
            "git:review-pr-create",
            "git:review-worktree-split@160x50",
            "git:review-commit-split@160x50",
            "git:review-split-fallback@100x30",
            "git:review-conflicts",
            "git:review-conflicts-split@160x50",
            "git:ship-pipeline",
            "git:error",
            "notes:graph",
            "notes:trash",
            "http:move-picker",
            "http:history-search",
            "http:diff-picker",
            "http:codegen-picker",
            "http:export-picker",
            "http:import-picker",
            "http:send-auth-picker",
            "http:entries-picker",
            "http:flows-target",
            "http:flows-on-open",
            "help",
            "profile-picker",
            "session-switch",
            "palette",
            "search",
            "search:text-empty",
            "search:help",
            "search:ask-empty",
            "search:chips",
            "search:rag-empty",
            "search:indexing",
            "search:rag",
            "search:vector",
            "search:ask",
            "search:replace",
            "editor:picker",
            "editor:workspace-list",
            "editor:popup",
            "process",

        ];
        for (name, buf) in &screens {
            let n = buf.content().iter().filter(|c| c.bg == bg).count();
            let center = buf[(buf.area.width / 2, buf.area.height / 2)].bg;
            if name.starts_with("tab") && name.ends_with(":Editor") {
                // The empty editor's idle hint was removed; the body
                // still says how to open a file.
                let text = screen_text(buf);
                assert!(text.contains("no buffer open"), "{text}");
                assert!(!text.contains("open the command line"), "{text}");
            }
            if overlays.contains(&name.as_str()) {
                assert_eq!(center, bg, "{name}: overlay centre not on the overlay bg");
            } else if name.ends_with("-form")
                // `chat:design-confirm` is a transcript line, not a form.
                || (name.ends_with("-confirm") && !name.starts_with("chat:"))
                || name.starts_with("shell:which-key")
            {
                // A compact form or a confirm, centred in a pane (not the
                // screen): it is on the bg somewhere.
                assert!(n > 0, "{name}: the form is not on the overlay bg");
            } else {
                assert_eq!(n, 0, "{name}: a tab painted the overlay bg");
            }
        }
        assert!(
            bad.is_empty(),
            "{} cell(s) outside ASCII + U+2500..U+259F:\n{}",
            bad.len(),
            bad.join("\n")
        );
    }

    /// Not a gate: writes every guarded screen as text to
    /// `$KLUDGE_GLYPH_DUMP` for before/after diffs.
    #[test]
    #[ignore]
    fn dump_guarded_screens() {
        let Ok(path) = std::env::var("KLUDGE_GLYPH_DUMP") else {
            return;
        };
        let dir = crate::search::test_dir("glyphs");
        let screens = screens(&dir);
        let mut text = String::new();
        for (name, buf) in &screens {
            text.push_str(&format!("=== {name}\n"));
            for y in 0..buf.area.height {
                text.push_str(row_text(buf, y).trim_end());
                text.push('\n');
            }
        }
        std::fs::write(&path, text).unwrap();
        std::fs::write(format!("{path}.tsv"), offenders(&screens).join("\n")).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod follow_root_tests {
    use super::test_support::*;
    use super::*;

    const NONE: KeyModifiers = KeyModifiers::NONE;

    /// A `.git` the editor and the Git tab both recognise, without
    /// needing the `git` binary.
    fn fake_repo(at: &std::path::Path) {
        let refs = at.join(".git/refs/heads");
        std::fs::create_dir_all(&refs).unwrap();
        std::fs::write(at.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(refs.join("main"), "abc1234\n").unwrap();
    }

    fn git_root(app: &mut App) -> Option<std::path::PathBuf> {
        let git = *app.roles.get(&TabRole::Git).expect("git tab");
        app.tab_mut(git).search_root()
    }

    /// From the Editor (a buffer captures input, so via the palette):
    /// the Git tab comes up on the edited file's repo, not the config's.
    #[test]
    fn switching_to_git_from_the_editor_follows_its_project_root() {
        let dir = crate::search::test_dir("follow-ed");
        let (home, proj) = (dir.join("home"), dir.join("proj"));
        std::fs::create_dir_all(&home).unwrap();
        fake_repo(&proj);
        std::fs::create_dir_all(proj.join("src")).unwrap();
        let file = proj.join("src/lib.rs");
        std::fs::write(&file, "pub fn f() {}\n").unwrap();

        let mut app = test_app(test_services(), home);
        assert_eq!(git_root(&mut app), None, "no repos configured");
        app.open_at(OpenTarget {
            path: file,
            line: Some(1),
            col: None,
        });
        let ed = *app.roles.get(&TabRole::Editor).unwrap();
        assert_eq!(app.active, ed);
        let root = app.tab_mut(ed)
            .search_root()
            .expect("editor has a project root");

        press(&mut app, KeyCode::F(4), NONE);
        let git = *app.roles.get(&TabRole::Git).unwrap();
        for c in format!("Tab {}: Git", git + 1).chars() {
            press(&mut app, KeyCode::Char(c), NONE);
        }
        press(&mut app, KeyCode::Enter, NONE);
        assert_eq!(app.active, git, "the palette switched to Git");
        let followed = git_root(&mut app).expect("Git follows the editor");
        assert!(same_dir(&followed, &root), "{followed:?} vs {root:?}");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// From the Files tab by digit: Git follows the browsed directory's
    /// repo; from a directory outside any repo it's left alone.
    #[test]
    fn switching_to_git_from_files_follows_the_cwd() {
        let dir = crate::search::test_dir("follow-fs");
        fake_repo(&dir);
        let mut app = test_app(test_services(), dir.clone());
        let git = *app.roles.get(&TabRole::Git).unwrap();
        app.set_active(app.roles[&TabRole::Explorer]);
        press(&mut app, KeyCode::Char(char::from(b'1' + git as u8)), NONE);
        assert_eq!(app.active, git);
        let followed = git_root(&mut app).expect("Git follows the Files cwd");
        assert!(same_dir(&followed, &dir), "{followed:?} vs {dir:?}");
        let _ = std::fs::remove_dir_all(dir);
    }

    fn same_dir(a: &std::path::Path, b: &std::path::Path) -> bool {
        a == b || std::fs::canonicalize(a).ok() == std::fs::canonicalize(b).ok()
    }

    fn git(dir: &std::path::Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .expect("git binary");
        assert!(out.status.success(), "git {args:?}: {out:?}");
    }

    /// Regression: the Git tab merged its async results only inside
    /// `render`, so a refresh landing after the settle window sat on
    /// "Loading..." until a keypress. The loop's `poll_async` alone —
    /// no key, no render in between — must now populate status + log.
    #[test]
    fn git_results_merge_on_loop_ticks_without_a_key_or_render() {
        let dir = crate::search::test_dir("git-poll");
        git(&dir, &["init", "-q", "-b", "main"]);
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        git(&dir, &["add", "a.txt"]);
        git(&dir, &["commit", "-q", "-m", "polled-subject-xyz"]);
        std::fs::write(dir.join("untracked-poll.txt"), "u\n").unwrap();

        let mut app = test_app(test_services(), dir.clone());
        let git_tab = *app.roles.get(&TabRole::Git).unwrap();
        app.set_active(app.roles[&TabRole::Explorer]);
        // A quiet start. Drained, not asserted: the Files tab's poll
        // follows the process-wide bookmark generation, which another
        // test's `b{a-z}` moves at any time (the escape sweep presses it).
        // What this test proves is the snapshot below: the results merged
        // with no key and no render. 50 polls is a hang catcher.
        for _ in 0..50 {
            if !app.poll_async() {
                break;
            }
        }
        press(
            &mut app,
            KeyCode::Char(char::from(b'1' + git_tab as u8)),
            NONE,
        );
        assert_eq!(app.active, git_tab);

        // Tick the way `App::run` does - no key - until both the status
        // and the Log page (which lands as its own outcome) have merged.
        // `render` is pure (it drains nothing), so reading a snapshot
        // between ticks cannot do the merging for us. The deadline only
        // catches a hang; the state is what is waited on.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let mut merged = false;
        let text = loop {
            merged |= app.poll_async();
            let buf = snapshot(&mut app, 200, 50);
            let text: String = buf.content().iter().map(|c| c.symbol()).collect();
            if (text.contains("polled-subject-xyz") && text.contains("untracked-poll.txt"))
                || std::time::Instant::now() >= deadline
            {
                break text;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        assert!(merged, "a loop tick reported the merged refresh");
        assert!(text.contains("polled-subject-xyz"), "log populated");
        assert!(text.contains("untracked-poll.txt"), "status populated");
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// User content with ambiguous-width glyphs, drawn through the
/// session's `NormalizingBackend`: on a terminal measured to widen
/// General Punctuation the `…` goes out as `.` and the row keeps its
/// border; on a terminal that draws it narrow, nothing changes.
#[cfg(test)]
mod glyph_normalize_tests {
    use super::test_support::*;
    use super::*;
    use kludge_ipc::{GlyphWidths, NormalizingBackend};
    use ratatui::backend::TestBackend;

    const W: u16 = 80;
    const H: u16 = 20;

    fn draw(widths: GlyphWidths) -> ratatui::buffer::Buffer {
        let dir = crate::search::test_dir("glyph-norm");
        let file = dir.join("main.rs");
        std::fs::write(&file, "let s = \"a\u{2026}b\";\n").unwrap();
        let mut app = test_app(test_services(), dir.clone());
        app.open_at(OpenTarget {
            path: file,
            line: Some(1),
            col: None,
        });
        let mut term =
            ratatui::Terminal::new(NormalizingBackend::new(TestBackend::new(W, H), widths))
                .unwrap();
        term.draw(|f| app.render(f)).unwrap();
        let _ = std::fs::remove_dir_all(dir);
        term.backend().inner().buffer().clone()
    }

    fn row_with(buf: &ratatui::buffer::Buffer, needle: &str) -> Option<(u16, String)> {
        (0..buf.area.height).find_map(|y| {
            let row: String = (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect();
            row.contains(needle).then_some((y, row))
        })
    }

    #[test]
    fn a_wide_ellipsis_in_a_file_is_drawn_as_a_dot_and_the_border_holds() {
        let punct = GlyphWidths {
            wide_ranges: vec![(0x2010, 0x2027), (0x2030, 0x205E)],
            borders_wide: false,
        };
        let buf = draw(punct);
        let (y, row) = row_with(&buf, "\"a.b\"").expect("the file's line is on screen");
        assert!(!row.contains('\u{2026}'), "{row}");
        let last = buf[(W - 1, y)].symbol();
        assert_eq!(last, "\u{2502}", "right border at the last column: {row}");
        assert_eq!(row.chars().count(), W as usize);
    }

    #[test]
    fn an_empty_measurement_leaves_the_ellipsis_alone() {
        let buf = draw(GlyphWidths::default());
        let (y, row) = row_with(&buf, "\"a\u{2026}b\"").expect("the file's line is on screen");
        assert_eq!(buf[(W - 1, y)].symbol(), "\u{2502}", "{row}");
    }
}

#[cfg(test)]
mod lazy_model_tests {
    //! The bundled model must cost nothing until a semantic query needs
    //! it, load off the chat lock, and unload again when idle. Driven
    //! with `EmbeddingClient::with_fake_model`, a double whose "load"
    //! is a sleep, or `with_gated_fake_model`, whose load waits for the
    //! test - the real ONNX files aren't in the test environment.

    use std::time::{Duration, Instant};

    use kludge_agents::embeddings::{EmbeddingClient, ModelState, lazy::LoadGate};

    use super::test_support::*;
    use super::*;

    const NONE: KeyModifiers = KeyModifiers::NONE;

    fn fake(load: Duration) -> Arc<EmbeddingClient> {
        Arc::new(EmbeddingClient::with_fake_model(
            load,
            Duration::from_secs(300),
        ))
    }

    /// A model whose load is held until the gate opens: anything that
    /// waited for the load would return only at the gate's 60 s
    /// hang-catcher, with the model resident - so "still loading" after
    /// a call proves the call did not wait, with no clock involved.
    fn held() -> (Arc<EmbeddingClient>, LoadGate) {
        let (client, gate) = EmbeddingClient::with_gated_fake_model(Duration::from_secs(300));
        (Arc::new(client), gate)
    }

    fn quiet_config() -> Config {
        let mut config = Config::default();
        // No agents to reach for: nothing here should send a turn.
        config.agents.clear();
        config
    }

    /// Tick `app` until `done` or `limit` passes.
    fn pump_until(app: &mut App, limit: Duration, mut done: impl FnMut(&App) -> bool) -> bool {
        let deadline = Instant::now() + limit;
        while Instant::now() < deadline {
            app.poll_async();
            if done(app) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        done(app)
    }

    #[test]
    fn startup_attach_and_fuzzy_help_never_load_the_model() {
        let embed = fake(Duration::ZERO);
        let services = test_services_with_embed(quiet_config(), embed.clone());
        let dir = crate::search::test_dir("lazy-help");
        let mut a = test_app(services.clone(), dir.clone());
        let mut b = test_app(services.clone(), dir);
        for app in [&mut a, &mut b] {
            app.poll_async();
            let _ = snapshot(app, 100, 30);
        }
        // `?`, then a fuzzy search long enough to ask for a semantic pass.
        press(&mut a, KeyCode::Char('?'), NONE);
        press(&mut a, KeyCode::Char('/'), NONE);
        for c in "close window".chars() {
            press(&mut a, KeyCode::Char(c), NONE);
        }
        for _ in 0..5 {
            a.poll_async();
            let _ = snapshot(&mut a, 100, 30);
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(a.help.is_some(), "help is open");
        assert!(!embed.is_resident(), "nothing may load the model yet");
        assert_eq!(embed.load_count(), 0);
        assert_eq!(embed.model_state(), ModelState::Unloaded);
        assert!(
            !a.help_semantic
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .has_corpus(),
            "with the model absent, help stays fuzzy-only"
        );
    }

    #[test]
    fn a_semantic_query_loads_off_the_chat_lock_then_idle_unloads() {
        let (embed, gate) = held();
        let services = test_services_with_embed(quiet_config(), embed.clone());
        let dir = crate::search::test_dir("lazy-search");
        let mut a = test_app(services.clone(), dir.clone());
        let mut b = test_app(services.clone(), dir);
        assert_eq!(embed.load_count(), 0);

        // `!search` in session A needs the model. The handler returns
        // while the load is held and the chat lock is free meanwhile.
        a.chat
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .run_command_external("!search lazy model", &mut a.chat_view);
        assert_eq!(
            embed.begin_load(),
            ModelState::Loading,
            "the handler did not wait for the load: a request mid-load sees Loading"
        );
        assert!(
            services.chat.try_lock().is_ok(),
            "nobody holds the chat lock across the load"
        );
        assert!(
            a.chat
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .transcript_contains(kludge_agents::embeddings::LOADING_STATUS),
            "the search line says the model is loading"
        );
        // Session B keeps rendering and ticking meanwhile.
        b.poll_async();
        let _ = snapshot(&mut b, 100, 30);
        assert!(embed.is_loading(), "another session still renders mid-load");

        gate.open();
        assert!(
            pump_until(&mut a, Duration::from_secs(60), |app| !app
                .chat_view
                .has_pending_work()),
            "the search lands once the model is up"
        );
        assert!(embed.is_resident());
        assert_eq!(embed.load_count(), 1);

        // Resident now, so help may use it.
        press(&mut b, KeyCode::Char('?'), NONE);
        assert!(
            pump_until(&mut b, Duration::from_secs(60), |app| app
                .help_semantic
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .has_corpus()),
            "with the model resident the semantic pass runs"
        );

        // Idle past the limit: dropped. (The reaper does this on a 30 s
        // tick; the interval is injected here as a future `now`.)
        assert!(embed.unload_if_idle(Instant::now() + Duration::from_secs(360)));
        assert!(!embed.is_resident());
        assert_eq!(embed.model_state(), ModelState::Unloaded);
    }

    #[test]
    fn embeddings_routing_prepares_the_turn_on_a_worker() {
        let (embed, gate) = held();
        let mut config = quiet_config();
        config.router.mode = "embeddings".into();
        config.agents.push(kludge_config::AgentConfig {
            name: "echo-a".into(),
            kind: "echo".into(),
            ..Default::default()
        });
        let services = test_services_with_embed(config, embed.clone());
        let dir = crate::search::test_dir("lazy-route");
        let mut a = test_app(services.clone(), dir.clone());
        let mut b = test_app(services.clone(), dir);

        // The load is held: routing under the chat lock would not return
        // before the gate's hang-catcher, and would have dispatched.
        a.chat
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .submit_for_test("which agent should answer this", &mut a.chat_view);
        assert!(
            !embed.is_resident(),
            "routing must not embed under the chat lock"
        );
        assert!(
            a.chat_view.has_pending_work(),
            "the turn waits on its worker"
        );
        assert!(
            a.chat
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .in_flight_agents()
                .is_empty(),
            "not dispatched yet"
        );
        b.poll_async();
        let _ = snapshot(&mut b, 100, 30);
        assert!(
            !embed.is_resident(),
            "another session still renders mid-load"
        );

        gate.open();
        assert!(
            pump_until(&mut a, Duration::from_secs(60), |app| !app
                .chat_view
                .has_pending_work()),
            "the turn is dispatched once routing lands"
        );
        let chat = a.chat.lock().unwrap_or_else(|e| e.into_inner());
        assert!(chat.transcript_contains("router > echo-a (embeddings"));
        assert!(embed.is_resident());
    }
}

#[cfg(test)]
mod end_session_tests {
    use super::test_support::*;
    use super::*;

    const NONE: KeyModifiers = KeyModifiers::NONE;

    #[test]
    fn palette_session_end_asks_before_ending() {
        let mut app = test_app(test_services(), crate::search::test_dir("end-pal"));
        press(&mut app, KeyCode::F(4), NONE);
        for c in "end this session".chars() {
            press(&mut app, KeyCode::Char(c), NONE);
        }
        press(&mut app, KeyCode::Enter, NONE);
        assert!(!app.quit, "the first Enter only asks");
        assert!(app.palette.as_ref().is_some_and(|p| p.confirm_end));
        press(&mut app, KeyCode::Esc, NONE);
        assert!(!app.quit);
        assert!(
            app.palette.as_ref().is_some_and(|p| !p.confirm_end),
            "Esc goes back"
        );
        press(&mut app, KeyCode::Enter, NONE);
        press(&mut app, KeyCode::Char('y'), NONE);
        assert!(
            app.quit,
            "confirmed: the session loop exits and the session ends"
        );
        assert!(app.palette.is_none());
    }

    #[test]
    fn the_keymap_action_lands_on_the_same_confirmation() {
        let mut app = test_app(test_services(), crate::search::test_dir("end-key"));
        app.dispatch_action(Action::EndSession);
        assert!(!app.quit);
        assert!(app.palette.as_ref().is_some_and(|p| p.confirm_end));
        press(&mut app, KeyCode::Enter, NONE);
        assert!(app.quit);
    }
}

/// Editor-diet plan, tests 4 (detached shed), 5 (two sessions' `~`
/// popups ref-count the sampler) and 7 (thread audit).
#[cfg(test)]
mod diet_tests {
    use super::test_support::*;
    use super::*;

    fn editor_idx(app: &App) -> usize {
        *app.roles.get(&TabRole::Editor).expect("editor tab")
    }

    fn span_rows(app: &mut App) -> usize {
        let idx = editor_idx(app);
        app.tab_mut(idx)
            .as_any_mut()
            .and_then(|a| a.downcast_mut::<EditorTab>())
            .expect("editor downcasts")
            .syntax_span_rows()
    }

    /// Three frames: the buffer learns its height, scrolls, settles.
    fn draw(app: &mut App) {
        for _ in 0..3 {
            snapshot(app, 120, 40);
        }
    }

    /// A session with a highlighted file open in the Editor tab. TOML so
    /// the grammar applies but no language server is started.
    fn app_with_file(services: Arc<Services>) -> App {
        let dir = crate::search::test_dir("diet");
        let file = dir.join("big.toml");
        let text: String = (0..2000)
            .map(|i| {
                format!(
                    "[section{i}]\nkey = \"value {i}\" # note\nlist = [1, 2, {{ a = {i} }}]\n\n"
                )
            })
            .collect();
        std::fs::write(&file, text).unwrap();
        let mut app = test_app(services, dir);
        let idx = editor_idx(&app);
        app.tab_mut(idx).open_path(&file);
        app.activate(idx);
        draw(&mut app);
        app
    }

    #[test]
    fn detached_sessions_shed_once_and_rebuild_on_reattach() {
        let mut app = app_with_file(test_services());
        assert!(span_rows(&mut app) > 0, "the open file is highlighted");
        let t0 = Instant::now();
        let min = Duration::from_secs(60);

        // Attached: never sheds, however long.
        assert!(!app.tick_attach(true, t0));
        assert!(!app.tick_attach(true, t0 + 60 * min));
        assert_eq!(app.sheds, 0);
        assert!(span_rows(&mut app) > 0);

        // Detached, but not for the whole interval.
        assert!(!app.tick_attach(false, t0));
        assert!(!app.tick_attach(false, t0 + 4 * min));
        assert!(span_rows(&mut app) > 0);

        // Five minutes (the default): shed, exactly once.
        assert!(app.tick_attach(false, t0 + 5 * min));
        assert_eq!(app.sheds, 1);
        assert_eq!(span_rows(&mut app), 0, "syntax spans dropped");
        assert!(!app.tick_attach(false, t0 + 50 * min));
        assert_eq!(app.sheds, 1);

        // Reattach: the next frame rebuilds.
        assert!(!app.tick_attach(true, t0 + 51 * min));
        draw(&mut app);
        assert!(span_rows(&mut app) > 0, "rebuilt on reattach");

        // A new detach starts a new clock.
        let t1 = t0 + 52 * min;
        assert!(!app.tick_attach(false, t1));
        assert!(!app.tick_attach(false, t1 + 4 * min));
        assert!(app.tick_attach(false, t1 + 5 * min));
        assert_eq!(app.sheds, 2);
    }

    /// The memory rule for a session: a day without input sheds once,
    /// attached or not (even with `detached_shed_minutes = 0`); the
    /// text and the open file stay; the next input re-arms it.
    #[test]
    fn a_day_without_input_sheds_once_and_keeps_the_text() {
        let mut config = Config::default();
        config.editor.detached_shed_minutes = 0;
        let mut app = app_with_file(test_services_with(config));
        assert!(span_rows(&mut app) > 0);
        let t0 = Instant::now();
        app.note_input(t0);
        let hour = Duration::from_secs(3600);
        assert!(!app.tick_idle(t0 + 23 * hour), "under a day");
        assert_eq!(app.idle_sheds, 0);
        assert!(app.tick_idle(t0 + 24 * hour), "a day");
        assert_eq!(app.idle_sheds, 1);
        assert_eq!(span_rows(&mut app), 0, "caches dropped");
        assert!(!app.tick_idle(t0 + 48 * hour), "once per idle spell");
        assert_eq!(app.idle_sheds, 1);
        // The file is still open with its text; a frame rebuilds.
        draw(&mut app);
        assert!(span_rows(&mut app) > 0, "rebuilt on the next frame");
        // Input re-arms the clock.
        app.note_input(t0 + 49 * hour);
        assert!(!app.tick_idle(t0 + 72 * hour));
        assert!(app.tick_idle(t0 + 73 * hour));
        assert_eq!(app.idle_sheds, 2);
    }

    #[test]
    fn zero_minutes_never_sheds() {
        let mut config = Config::default();
        config.editor.detached_shed_minutes = 0;
        let mut app = app_with_file(test_services_with(config));
        let t0 = Instant::now();
        assert!(!app.tick_attach(false, t0));
        assert!(!app.tick_attach(false, t0 + Duration::from_secs(1 << 20)));
        assert_eq!(app.sheds, 0);
        assert!(span_rows(&mut app) > 0);
    }

    /// Each session's open `~` popup holds one watch on the shared
    /// sampler; a detached session lets go of its watch and takes it
    /// back on reattach.
    #[test]
    fn process_popups_ref_count_the_shared_sampler() {
        let services = test_services();
        let mut a = test_app(services.clone(), crate::search::test_dir("ps-a"));
        let mut b = test_app(services.clone(), crate::search::test_dir("ps-b"));
        let sysmon = services.sysmon.clone();
        assert_eq!(sysmon.watchers(), 0);

        press(&mut a, KeyCode::Char('~'), KeyModifiers::NONE);
        assert!(a.process_open);
        assert_eq!(sysmon.watchers(), 1);
        press(&mut b, KeyCode::Char('~'), KeyModifiers::NONE);
        assert_eq!(sysmon.watchers(), 2);

        press(&mut a, KeyCode::Esc, KeyModifiers::NONE);
        assert!(!a.process_open);
        assert_eq!(sysmon.watchers(), 1, "b's popup still holds it");

        // b detaches with its popup open: nobody is looking.
        let now = Instant::now();
        b.tick_attach(false, now);
        assert!(b.process_open, "the popup is still open for when b returns");
        assert_eq!(sysmon.watchers(), 0);
        b.tick_attach(true, now);
        assert_eq!(sysmon.watchers(), 1);

        press(&mut b, KeyCode::Esc, KeyModifiers::NONE);
        assert_eq!(sysmon.watchers(), 0);

        // A session that ends with its popup open lets go too.
        press(&mut a, KeyCode::Char('~'), KeyModifiers::NONE);
        assert_eq!(sysmon.watchers(), 1);
        drop(a);
        assert_eq!(sysmon.watchers(), 0);
    }

    const AUDIT_ENV: &str = "KLUDGE_THREAD_AUDIT_CHILD";

    /// Threads the real server has that this in-process setup doesn't:
    /// its main (accept) thread, the shutdown waker, and a session's loop,
    /// frame-writer and client-reader threads. The child's own libtest
    /// main + test threads are measured as the baseline and subtracted.
    const SERVER_ONLY_THREADS: usize = 5;

    /// Test 7: one session, one open file, LSP off (a TOML file starts
    /// no server). Run in a child process so the other tests' threads
    /// don't count; the child reports its threads by name.
    #[test]
    fn thread_audit_one_session_one_file() {
        let exe = std::env::current_exe().unwrap();
        let out = std::process::Command::new(exe)
            .args([
                "app::diet_tests::thread_audit_child",
                "--exact",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(AUDIT_ENV, "1")
            .output()
            .expect("run the audit child");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success(),
            "child failed:\n{stdout}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let field = |key: &str| -> usize {
            stdout
                .lines()
                .find_map(|l| l.split(key).nth(1))
                .and_then(|v| v.trim().parse().ok())
                .unwrap_or_else(|| panic!("no {key} in child output:\n{stdout}"))
        };
        let (baseline, total) = (field("AUDIT baseline"), field("AUDIT total"));
        let listed = |key: &str| -> Vec<&str> {
            stdout.lines().filter_map(|l| l.split(key).nth(1)).collect()
        };
        let names = listed("AUDIT thread ");
        // Count only the threads kludge creates: every one is named
        // kludge-* or tokio-* (the `foreign` check below holds that),
        // less any such name the child had before it built anything (on
        // Linux an unnamed thread's name is the binary's, `kludge-<hash>`).
        // Unnamed threads are macOS libdispatch workqueue threads
        // (`start_wqthread` in a `sample` of the daemon) that the OS
        // parks in any process, more of them the busier the machine
        // (2 idle here, more under load): counting them (`total - baseline`)
        // made this fail under load with "15 threads, limit 14".
        let kludge_named = |names: &[&str]| {
            names
                .iter()
                .filter(|n| n.starts_with("kludge-") || n.starts_with("tokio-"))
                .count()
        };
        let before = kludge_named(&listed("AUDIT base-thread "));
        let ours = kludge_named(&names).saturating_sub(before);
        let server = ours + SERVER_ONLY_THREADS;
        let unnamed = names.iter().filter(|n| n.is_empty()).count();
        eprintln!(
            "thread audit: {ours} created by Services + App + file, ~{server} in a server \
             ({total} in the child, {baseline} at its start, {unnamed} unnamed)\n  {}",
            names.join("\n  ")
        );
        assert!(
            server <= 14,
            "{server} threads for one session + one file (limit 14):\n  {}",
            names.join("\n  ")
        );
        let foreign: Vec<&&str> = names
            .iter()
            .filter(|n| {
                !n.is_empty()
                    && *n != &"main"
                    && !n.starts_with("kludge-")
                    && !n.starts_with("tokio-")
                    && !n.contains("thread_audit_child")
                    // Linux cuts a thread's name to 15 bytes: the child's
                    // test thread is `app::diet_tests` there.
                    && !"app::diet_tests::thread_audit_child".starts_with(**n)
            })
            .collect();
        assert!(
            foreign.is_empty(),
            "threads not named kludge-* / tokio-*: {foreign:?}"
        );
    }

    /// The audit's child half; a no-op unless the parent launched it.
    #[test]
    #[ignore]
    fn thread_audit_child() {
        if std::env::var_os(AUDIT_ENV).is_none() {
            return;
        }
        let baseline = crate::server::process_thread_count() as usize;
        for n in crate::server::process_thread_names() {
            println!("AUDIT base-thread {n}");
        }
        let mut app = app_with_file(test_services());
        let now = Instant::now();
        for _ in 0..10 {
            app.poll_async();
            app.tick_attach(true, now);
            draw(&mut app);
        }
        std::thread::sleep(Duration::from_millis(500));
        let names = crate::server::process_thread_names();
        println!("AUDIT baseline {baseline}");
        println!("AUDIT total {}", crate::server::process_thread_count());
        for n in &names {
            println!("AUDIT thread {n}");
        }
        drop(app);
    }

    const MEASURE_ENV: &str = "KLUDGE_SESSION_MEASURE_CHILD";

    /// Resident set size of this process in bytes, or 0 when unknown.
    fn rss_bytes() -> u64 {
        #[cfg(target_os = "macos")]
        {
            let mut info: libc::proc_taskinfo = unsafe { std::mem::zeroed() };
            let size = std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int;
            // SAFETY: `info` is a correctly sized, writable `proc_taskinfo`.
            let n = unsafe {
                libc::proc_pidinfo(
                    std::process::id() as libc::c_int,
                    libc::PROC_PIDTASKINFO,
                    0,
                    (&mut info as *mut libc::proc_taskinfo).cast(),
                    size,
                )
            };
            if n == size { info.pti_resident_size } else { 0 }
        }
        #[cfg(target_os = "linux")]
        {
            std::fs::read_to_string("/proc/self/status")
                .ok()
                .and_then(|s| {
                    s.lines()
                        .find_map(|l| l.strip_prefix("VmRSS:"))
                        .and_then(|v| v.trim().trim_end_matches("kB").trim().parse::<u64>().ok())
                })
                .map_or(0, |kb| kb * 1024)
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            0
        }
    }

    /// The cost of one fresh session (no file open) over already-built
    /// `Services`: threads and resident memory gained, measured in a child
    /// process so other tests don't count. A measurement, run by hand:
    /// `cargo test -p kludge-core measure_fresh_session -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn measure_fresh_session() {
        for eager in [false, true] {
            let exe = std::env::current_exe().unwrap();
            let mut cmd = std::process::Command::new(exe);
            cmd.args([
                "app::diet_tests::measure_fresh_session_child",
                "--exact",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(MEASURE_ENV, "1");
            if eager {
                cmd.env("KLUDGE_SESSION_MEASURE_EAGER", "1");
            }
            let out = cmd.output().expect("run the measure child");
            let stdout = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success(), "child failed:\n{stdout}");
            for l in stdout.lines().filter_map(|l| l.find("MEASURE").map(|i| &l[i..])) {
                eprintln!("{} {l}", if eager { "every tab:" } else { "lazy:     " });
            }
        }
    }

    /// The measurement's child half; a no-op unless the parent launched it.
    #[test]
    #[ignore]
    fn measure_fresh_session_child() {
        if std::env::var_os(MEASURE_ENV).is_none() {
            return;
        }
        let services = test_services();
        std::thread::sleep(Duration::from_millis(300));
        let named = || {
            crate::server::process_thread_names()
                .iter()
                .filter(|n| n.starts_with("kludge-") || n.starts_with("tokio-"))
                .count()
        };
        let (t0, n0, m0) = (crate::server::process_thread_count(), named(), rss_bytes());
        let start = Instant::now();
        let mut app = test_app(services.clone(), crate::search::test_dir("measure"));
        // `KLUDGE_SESSION_MEASURE_EAGER=1`: build every tab at once, as
        // every session did before tabs were lazy (the A/B baseline in
        // one binary).
        if std::env::var_os("KLUDGE_SESSION_MEASURE_EAGER").is_some() {
            for i in 0..app.tabs.len() {
                app.ensure_built(i);
            }
        }
        let built = start.elapsed();
        let now = Instant::now();
        for _ in 0..10 {
            app.poll_async();
            app.tick_attach(true, now);
            snapshot(&mut app, 120, 40);
        }
        std::thread::sleep(Duration::from_millis(1000));
        for _ in 0..3 {
            app.poll_async();
            snapshot(&mut app, 120, 40);
        }
        let (t1, n1, m1) = (crate::server::process_thread_count(), named(), rss_bytes());
        println!(
            "MEASURE new_session {:.1} ms | threads {t0} -> {t1} (+{}) | kludge/tokio named +{} | rss {:.1} -> {:.1} MiB (+{:.1} MiB)",
            built.as_secs_f64() * 1000.0,
            t1.saturating_sub(t0),
            n1.saturating_sub(n0),
            m0 as f64 / 1048576.0,
            m1 as f64 / 1048576.0,
            m1.saturating_sub(m0) as f64 / 1048576.0,
        );
        drop(app);
    }

    /// Heap in use (macOS malloc's `size_in_use` over every zone), or 0
    /// elsewhere. Unlike the resident size, it drops when memory is freed.
    fn heap_bytes() -> u64 {
        #[cfg(target_os = "macos")]
        {
            let mut s: libc::malloc_statistics_t = unsafe { std::mem::zeroed() };
            // SAFETY: a null zone asks for every zone; `s` is a writable
            // `malloc_statistics_t`.
            unsafe { libc::malloc_zone_statistics(std::ptr::null_mut(), &mut s) };
            s.size_in_use as u64
        }
        #[cfg(not(target_os = "macos"))]
        {
            0
        }
    }

    const SHED_ENV: &str = "KLUDGE_SHED_MEASURE_CHILD";

    /// What one session holds on the heap with every tab built and an
    /// 8,000-line file open, after the detach shed and after the day-idle
    /// shed - measured in a child process so other tests don't count. A
    /// measurement, run by hand:
    /// `cargo test -p kludge-core --bin kludge measure_shed_session -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn measure_shed_session() {
        let exe = std::env::current_exe().unwrap();
        let out = std::process::Command::new(exe)
            .args([
                "app::diet_tests::measure_shed_session_child",
                "--exact",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(SHED_ENV, "1")
            .output()
            .expect("run the measure child");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "child failed:\n{stdout}");
        for l in stdout
            .lines()
            .filter_map(|l| l.find("MEASURE").map(|i| &l[i..]))
        {
            eprintln!("{l}");
        }
    }

    /// The measurement's child half; a no-op unless the parent launched it.
    #[test]
    #[ignore]
    fn measure_shed_session_child() {
        if std::env::var_os(SHED_ENV).is_none() {
            return;
        }
        let services = test_services();
        std::thread::sleep(Duration::from_millis(300));
        let mib = |b: u64, base: u64| b.saturating_sub(base) as f64 / 1048576.0;
        let h0 = heap_bytes();
        let mut app = app_with_file(services.clone());
        let mut per_tab = vec![format!("editor + its file {:.2}", mib(heap_bytes(), h0))];
        for i in 0..app.tabs.len() {
            let before = heap_bytes();
            app.ensure_built(i);
            let after = heap_bytes();
            if after > before + 1024 {
                per_tab.push(format!(
                    "{} {:.2}",
                    app.tabs[i].spec.key,
                    mib(after, before)
                ));
            }
        }
        let now = Instant::now();
        for _ in 0..10 {
            app.poll_async();
            app.tick_attach(true, now);
            snapshot(&mut app, 120, 40);
        }
        std::thread::sleep(Duration::from_millis(500));
        app.poll_async();
        snapshot(&mut app, 120, 40);
        let h1 = heap_bytes();
        println!("MEASURE built, MiB: {}", per_tab.join(" | "));
        app.tick_attach(false, now);
        app.tick_attach(false, now + Duration::from_secs(3600));
        let h2 = heap_bytes();
        assert!(app.tick_idle(now + kludge_idle::MAX_IDLE + Duration::from_secs(1)));
        let h3 = heap_bytes();
        drop(app);
        let h4 = heap_bytes();
        // A second session: what each one pays once the process-wide
        // tables (syntaxes, themes) are loaded.
        let mut second = test_app(services.clone(), crate::search::test_dir("measure-2"));
        let mut per_tab = Vec::new();
        for i in 0..second.tabs.len() {
            let before = heap_bytes();
            second.ensure_built(i);
            let after = heap_bytes();
            if after > before + 1024 {
                per_tab.push(format!(
                    "{} {:.2}",
                    second.tabs[i].spec.key,
                    mib(after, before)
                ));
            }
        }
        snapshot(&mut second, 120, 40);
        println!(
            "MEASURE a second session, no file, MiB: {} | whole session +{:.2}",
            per_tab.join(" | "),
            mib(heap_bytes(), h4)
        );
        drop(second);
        println!(
            "MEASURE session heap over Services: built +{:.2} MiB | after the detach shed +{:.2} MiB | after the day-idle shed +{:.2} MiB | dropped +{:.2} MiB",
            mib(h1, h0),
            mib(h2, h0),
            mib(h3, h0),
            mib(h4, h0),
        );
    }
}

/// A config save in one session reaches every session: the shared
/// config swaps, each session's tabs get `Tab::config_changed`, and the
/// new overlay background is on the next frame.
#[cfg(test)]
mod config_reload_tests {
    use super::test_support::*;
    use super::*;

    /// A reload that changes `[router.embeddings]` swaps the shared
    /// embedder in place: the search modal's deps, the index (and so the
    /// Notes tab's Related and the chat's RAG, which hold the same `Arc`)
    /// embed through the new backend on their next search - here a
    /// disabled one becomes bundled with its files missing (no model, no
    /// network). The same config again swaps nothing.
    #[test]
    fn a_reload_that_changes_the_embeddings_swaps_the_client() {
        let dir = crate::search::test_dir("embed-swap");
        let mut config = Config::default();
        config.router.embeddings.backend = kludge_config::EmbeddingBackend::Disabled;
        let services = test_services_with(config);
        let mut a = test_app(services.clone(), dir.clone());
        let gen0 = services.embed.generation();
        let e = services.index.embedder().embed("load user").unwrap_err();
        assert_eq!(e, "embeddings disabled by config");
        let text = format!(
            "[router.embeddings]\nbackend = \"bundled\"\nmodel = \"bge-small-en-v1.5\"\n\n\
             [router.embeddings.bundled]\nmodel_dir = \"{}\"\n",
            dir.join("models").display()
        );
        services.hub.put("config", &text).unwrap();
        a.poll_async();
        assert_eq!(services.embed.generation(), gen0 + 1, "swapped once");
        assert!(Arc::ptr_eq(&a.search_deps.embed, &services.embed));
        let e = services.index.embedder().embed("load user").unwrap_err();
        assert!(
            e.contains("bundled") && !e.contains("disabled by config"),
            "{e}"
        );
        assert_eq!(
            services.index.embedder().name(),
            Some(("bundled".to_string(), "bge-small-en-v1.5".to_string()))
        );
        // Another session's sync and a second reload find it current.
        let mut b = test_app(services.clone(), dir.clone());
        b.poll_async();
        services.reload_config();
        assert_eq!(services.embed.generation(), gen0 + 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Records the `tab_width` of every config it is handed.
    struct Probe(Arc<Mutex<Vec<usize>>>);

    impl Tab for Probe {
        fn name(&self) -> &str {
            "Probe"
        }
        fn render(&mut self, _: &mut Frame, _: Rect) {}
        fn handle_event(&mut self, _: &Event) {}
        fn config_changed(&mut self, c: &Arc<Config>) {
            self.0.lock().unwrap().push(c.editor.tab_width);
        }
    }

    fn overlay_centre_bg(app: &mut App) -> Color {
        app.open_help();
        let buf = snapshot(app, 120, 40);
        app.help = None;
        buf[(60, 20)].bg
    }

    /// A frontend with no terminal: for driving `perform_action`.
    struct NoTty;

    impl Frontend for NoTty {
        fn draw(&mut self, _: &mut App) -> std::io::Result<()> {
            Ok(())
        }
        fn next_event(&mut self, _: Duration) -> std::io::Result<Option<Event>> {
            Ok(None)
        }
        fn run_op(&mut self, _: ClientOp) -> std::io::Result<crate::frontend::OpOutcome> {
            Ok(Default::default())
        }
    }

    fn screen_text(app: &mut App) -> String {
        let buf = snapshot(app, 120, 40);
        (0..buf.area.height)
            .map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect::<String>() + "\n")
            .collect()
    }

    /// Tick `app` until its active tab posts an action, then perform it
    /// the way `App::run` does.
    #[cfg(feature = "tab-settings")]
    fn run_next_action(app: &mut App) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            app.poll_async();
            if let Some(action) = app.tab_mut(app.active).take_pending_action() {
                app.perform_action(action, &mut NoTty).unwrap();
                return;
            }
            assert!(Instant::now() < deadline, "no action posted");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// `TabAction::OpenScratch` (the HTTP response view's `o`): the text
    /// in a scratch buffer in the Editor tab, which comes forward.
    #[test]
    fn open_scratch_lands_in_the_editor() {
        let dir = crate::search::test_dir("scratch");
        let mut a = test_app(test_services(), dir.clone());
        let action = TabAction::OpenScratch {
            name: "response 200 GET /x".into(),
            text: "{\n  \"a\": 1\n}".into(),
            ext: "json".into(),
        };
        a.perform_action(action, &mut NoTty).unwrap();
        let ed = a.roles[&TabRole::Editor];
        assert_eq!(a.active, ed);
        assert_eq!(a.tab_mut(ed).open_buffers(), 1);
        let t = screen_text(&mut a);
        assert!(
            t.contains("\"a\": 1") && t.contains("response 200 GET /x"),
            "{t}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Editor pass 2, plan test 7: the Editor's visual `<leader> t a`
    /// (`TabAction::AttachToChat`) lands in this session's chat queue and
    /// focuses the chat; `<leader> t t` (`SendToTerminal`) opens the
    /// inline terminal and the text reaches the pty.
    #[test]
    fn a_selection_reaches_the_chat_queue_and_the_pty() {
        let dir = crate::search::test_dir("send-sel");
        let mut a = test_app(test_services(), dir.clone());
        let action = TabAction::AttachToChat(Attachment::Text {
            label: "selection | a.rs:1-2".into(),
            body: "fn a() {}".into(),
        });
        a.perform_action(action, &mut NoTty).unwrap();
        let q = a.chat_view.pending_attachments();
        assert_eq!(q.len(), 1);
        assert!(matches!(&q[0], Attachment::Text { body, .. } if body == "fn a() {}"));
        assert!(a.chat_focused);

        a.perform_action(
            TabAction::SendToTerminal("echo kludge-sent-$((40+2))\n".into()),
            &mut NoTty,
        )
        .unwrap();
        assert!(a.terminal.is_some());
        assert!(a.terminal_state != TerminalState::Hidden, "the terminal is shown");
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let t = a.terminal.as_mut().unwrap();
            t.pump();
            if t.screen_text().contains("kludge-sent-42") {
                break;
            }
            assert!(Instant::now() < deadline, "{}", t.screen_text());
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A tab that claims `Tab` (the HTTP request / response panes) gets
    /// it; elsewhere `Tab` still cycles the top-level tabs.
    #[cfg(feature = "tab-http")]
    #[test]
    fn a_claimed_tab_key_stays_in_the_tab() {
        let dir = crate::search::test_dir("tabkey");
        let mut a = test_app(test_services(), dir.clone());
        let http = a.tabs.iter().position(|t| t.name() == "HTTP").unwrap();
        a.activate(http);
        press(&mut a, KeyCode::Tab, KeyModifiers::NONE);
        assert_ne!(a.active, http, "the sidebar leaves Tab to the shell");
        a.activate(http);
        press(&mut a, KeyCode::Char(']'), KeyModifiers::NONE);
        press(&mut a, KeyCode::Tab, KeyModifiers::NONE);
        assert_eq!(a.active, http, "the request pane keeps Tab");
        assert!(screen_text(&mut a).contains("Headers"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Session A's Settings tab: edit `editor.tab_width`, `w`.
    #[cfg(feature = "tab-settings")]
    fn save_tab_width_from_settings(a: &mut App, width: char) {
        let idx = a.tabs.iter().position(|t| t.name() == "Settings").unwrap();
        a.activate(idx);
        let deadline = Instant::now() + Duration::from_secs(10);
        // Until the document is in: the body says `loading...` before.
        while screen_text(a).contains("loading...") {
            a.poll_async();
            assert!(Instant::now() < deadline, "the Settings tab never loaded");
            std::thread::sleep(Duration::from_millis(2));
        }
        // Filter to the row, then edit it in the one-line form (clear the
        // prefilled value first) and save.
        for key in "/tab_width\nj\n\x08".chars().chain([width, '\n', 'w']) {
            let code = match key {
                '\n' => KeyCode::Enter,
                '\x08' => KeyCode::Backspace,
                c => KeyCode::Char(c),
            };
            press(a, code, KeyModifiers::NONE);
        }
    }

    /// Plan test 6 with the Settings tab as the saver: `w` there reloads
    /// the shared config, its status line says so, and session B's tabs
    /// - the editor among them - get `config_changed`.
    #[cfg(feature = "tab-settings")]
    #[test]
    fn a_settings_tab_save_reaches_every_session() {
        let _bg = OVERLAY_BG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let s = test_services();
        s.hub
            .store()
            .save("config", "# mine\n[editor]\ntab_width = 4\n")
            .unwrap();
        s.reload_config();
        let dir = crate::search::test_dir("settings-save");
        let mut a = test_app(s.clone(), dir.clone());
        let mut b = test_app(s.clone(), dir.clone());
        let seen = Arc::new(Mutex::new(Vec::new()));
        b.tabs.push(TabSlot::built(Box::new(Probe(seen.clone()))));

        save_tab_width_from_settings(&mut a, '7');
        run_next_action(&mut a);
        assert_eq!(s.config().editor.tab_width, 7, "Services.config swapped");
        assert_eq!(
            s.hub.store().load("config").unwrap().as_deref(),
            Some("# mine\n[editor]\ntab_width = 7\n")
        );
        let text = screen_text(&mut a);
        assert!(text.contains("saved config | reloaded | live:"), "{text}");

        assert!(b.poll_async(), "B owes a redraw for the new config");
        assert_eq!(*seen.lock().unwrap(), vec![7], "B's tabs got config_changed");
        let editor = b.roles[&TabRole::Editor];
        b.set_active(editor);
        let text = screen_text(&mut b);
        assert!(text.contains("config reloaded"), "B's editor heard it:\n{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Measurement: a Settings-tab save to the reload landing in another
    /// session (`w` -> store write -> `ConfigChanged` -> hub reload -> B's
    /// `config_changed`). Target under 100 ms. Run with
    /// `CARGO_TARGET_DIR=target/probe cargo test --release -p kludge-core
    /// -- --ignored --nocapture measure_settings`.
    #[cfg(feature = "tab-settings")]
    #[test]
    #[ignore]
    fn measure_settings_save_to_reload() {
        let _bg = OVERLAY_BG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let s = test_services();
        // The built-in config (~300 lines; `tab_width = 2`) as a row.
        let base = kludge_config::DEFAULT_TOML.to_string();
        s.hub.store().save("config", &base).unwrap();
        s.reload_config();
        let dir = crate::search::test_dir("settings-measure");
        let mut a = test_app(s.clone(), dir.clone());
        let mut b = test_app(s.clone(), dir.clone());
        let seen = Arc::new(Mutex::new(Vec::new()));
        b.tabs.push(TabSlot::built(Box::new(Probe(seen.clone()))));
        let mut samples = Vec::new();
        for (i, w) in ['3', '5', '6', '8', '9', '3', '5', '6', '8', '9'].into_iter().enumerate() {
            // Only the `w` onward is timed; the edit keys are the user's.
            let idx = a.tabs.iter().position(|t| t.name() == "Settings").unwrap();
            a.activate(idx);
            if i == 0 {
                save_tab_width_from_settings(&mut a, w);
            } else {
                // The cursor is still on tab_width.
                for key in ['\n', 'c', 'c', w, '\n'] {
                    let code = if key == '\n' { KeyCode::Enter } else { KeyCode::Char(key) };
                    press(&mut a, code, KeyModifiers::NONE);
                }
            }
            let t0 = Instant::now();
            if i > 0 {
                press(&mut a, KeyCode::Char('w'), KeyModifiers::NONE);
            }
            run_next_action(&mut a);
            b.poll_async();
            samples.push(t0.elapsed());
            assert_eq!(seen.lock().unwrap().last().copied(), w.to_digit(10).map(|d| d as usize));
        }
        samples.sort();
        println!(
            "settings save -> reload in another session ({} lines): median {:?}, max {:?}",
            base.lines().count(),
            samples[samples.len() / 2],
            samples[samples.len() - 1]
        );
        assert!(samples[samples.len() / 2] < Duration::from_millis(100));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Plan test 6.
    #[test]
    fn a_save_in_session_a_reaches_session_b() {
        let _bg = OVERLAY_BG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let s = test_services();
        let dir = crate::search::test_dir("reload");
        let mut a = test_app(s.clone(), dir.clone());
        let mut b = test_app(s.clone(), dir.clone());
        let seen = Arc::new(Mutex::new(Vec::new()));
        b.tabs.push(TabSlot::built(Box::new(Probe(seen.clone()))));
        let before = s.config();
        let transcript = s
            .chat
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .transcript_len();

        // Session A: save the document (what the Settings tab and a CLI
        // import do) and `!reload` in its chat.
        s.hub
            .store()
            .save(
                "config",
                "[editor]\ntab_width = 7\nleader = \",\"\n\n[ui]\noverlay_background = \"#010203\"\n",
            )
            .unwrap();
        a.chat
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .run_command_external("reload", &mut a.chat_view);
        assert!(a.poll_async(), "A's reload owes a redraw");
        assert!(
            !Arc::ptr_eq(&before, &s.config()),
            "Services.config swapped"
        );
        assert_eq!(s.config().editor.tab_width, 7);
        assert_eq!(a.leader.key(), ',', "A applied it too");

        // B has not ticked: nothing yet.
        assert!(seen.lock().unwrap().is_empty());
        assert_eq!(b.leader.key(), ' ');
        assert!(b.poll_async(), "B owes a redraw for the new config");
        assert_eq!(
            *seen.lock().unwrap(),
            vec![7],
            "B's tabs got config_changed once"
        );
        assert_eq!(b.leader.key(), ',');
        b.poll_async();
        assert_eq!(seen.lock().unwrap().len(), 1, "a generation applies once");
        let after = s
            .chat
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .transcript_len();
        assert_eq!(
            after,
            transcript + 1,
            "one report, from A - not one per session"
        );

        // B's next frame has the new overlay background. The colour is
        // process-wide and every `Services` built by a parallel test
        // resets it to the default, so re-apply on a (rare) collision.
        let want = Color::Rgb(1, 2, 3);
        let mut got = overlay_centre_bg(&mut b);
        for _ in 0..5 {
            if got == want {
                break;
            }
            s.reload_config();
            b.poll_async();
            got = overlay_centre_bg(&mut b);
        }
        assert_eq!(got, want);

        kludge_tab_api::overlay::set_background(kludge_tab_api::overlay::rgb(
            Config::default().ui.overlay_rgb(),
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Profiles (plan phase 3; two parts since v3.11): the active profile
/// is per session, the tab bar shows it, the HTTP tab substitutes from
/// the store, and the `env` part reaches what the session spawns.
#[cfg(test)]
mod env_tests {
    use super::test_support::*;
    use super::*;
    use kludge_storage::{EnvStore, Section};

    /// A frontend with no terminal: for driving `perform_action`.
    struct NoTty;

    impl Frontend for NoTty {
        fn draw(&mut self, _: &mut App) -> std::io::Result<()> {
            Ok(())
        }
        fn next_event(&mut self, _: Duration) -> std::io::Result<Option<Event>> {
            Ok(None)
        }
        fn run_op(&mut self, _: ClientOp) -> std::io::Result<crate::frontend::OpOutcome> {
            Ok(Default::default())
        }
    }

    #[cfg(any(feature = "tab-http", feature = "tab-settings"))]
    /// The shell's status row (the window's last row): `profile:<name>`
    /// and the tab in front, where the tab bar used to show them.
    fn status_row(app: &mut App) -> String {
        let buf = snapshot(app, 120, 40);
        (0..buf.area.width).map(|x| buf[(x, 39)].symbol()).collect()
    }

    fn seed(s: &Services) {
        let store = EnvStore::new(s.kv.clone());
        for (name, vars) in [
            ("local", vec![("DB_URL", "postgres://local-db")]),
            (
                "dev",
                vec![("DB_URL", "postgres://dev-db"), ("API_TOKEN", "t0k")],
            ),
            (
                "shared",
                vec![("FALLBACK", "from-shared"), ("DB_URL", "shared-db")],
            ),
        ] {
            let mut p = store
                .load(name)
                .unwrap()
                .unwrap_or_else(|| kludge_storage::EnvProfile::new(name));
            for (k, v) in vars {
                p.set(Section::Http, k, v);
            }
            if name == "dev" {
                p.set(Section::Env, "KLUDGE_PT", "dev-val");
                p.set(Section::Env, "KLUDGE_UNSET_ME", "");
            }
            store.save(&p).unwrap();
        }
    }

    /// Poll until this session's child-env read settled.
    fn settle_child_env(app: &mut App) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            app.poll_child_env();
            if app.child_env_rx.is_none() && app.child_env_gen == kludge_storage::env_generation()
                || Instant::now() > deadline
            {
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// Bring the HTTP tab forward and poll until its profiles are loaded.
    #[cfg(feature = "tab-http")]
    fn http_resolve(app: &mut App, text: &str) -> String {
        let idx = app.tabs.iter().position(|t| t.name() == "HTTP").unwrap();
        app.activate(idx);
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            app.poll_async();
            let tab = app.tab_mut(idx).as_any_mut().unwrap();
            let http = tab.downcast_mut::<kludge_tab_http::HttpTab>().unwrap();
            if !http.env_loading() || Instant::now() > deadline {
                return http.resolve_vars(text);
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// Plan test 11: `{{DB_URL}}` resolves from the session's active
    /// profile (falling back to `shared`); switching in session A leaves
    /// session B on its own. Runs in the slim build too (HTTP on,
    /// Settings off): the store, not the Settings tab, is the source.
    #[cfg(feature = "tab-http")]
    #[test]
    fn http_substitutes_from_this_sessions_profile() {
        let _bg = OVERLAY_BG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let s = test_services();
        EnvStore::new(s.kv.clone()).prepare();
        assert_eq!(
            EnvStore::new(s.kv.clone()).list().unwrap()[..5],
            kludge_storage::DEFAULT_PROFILES,
            "startup seeds the profiles"
        );
        seed(&s);
        let dir = crate::search::test_dir("env-subst");
        let mut a = test_app(s.clone(), dir.clone());
        let mut b = test_app(s.clone(), dir.clone());
        assert_eq!(a.profile_active, "local", "[profiles] active by default");
        let q = "{{DB_URL}} {{FALLBACK}} {{API_TOKEN}}";
        assert_eq!(
            http_resolve(&mut a, q),
            "postgres://local-db from-shared {{API_TOKEN}}"
        );

        a.perform_action(TabAction::SetProfile("dev".into()), &mut NoTty)
            .unwrap();
        assert_eq!(a.profile_active, "dev");
        assert_eq!(http_resolve(&mut a, q), "postgres://dev-db from-shared t0k");
        assert_eq!(b.profile_active, "local", "B keeps its own profile");
        assert_eq!(
            http_resolve(&mut b, q),
            "postgres://local-db from-shared {{API_TOKEN}}"
        );
        let (ta, tb) = (status_row(&mut a), status_row(&mut b));
        assert!(ta.contains("profile:dev") && !ta.contains("t0k"), "{ta}");
        assert!(tb.contains("profile:local"), "{tb}");

        // A write from elsewhere reaches B on its next poll.
        let store = EnvStore::new(s.kv.clone());
        let mut local = store.load("local").unwrap().unwrap();
        local.set(Section::Http, "DB_URL", "postgres://moved");
        store.save(&local).unwrap();
        assert!(http_resolve(&mut b, q).starts_with("postgres://moved "));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `E` in the HTTP tab: the sidebar's Profiles view lists the store's
    /// profiles. `s` pins session A's HTTP profile only (the tab bar
    /// says `http:<name>`), `Enter` sets A's app profile; B sees neither.
    #[cfg(feature = "tab-http")]
    #[test]
    fn the_http_sidebar_sets_the_session_profile() {
        let _bg = OVERLAY_BG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let s = test_services();
        seed(&s);
        let dir = crate::search::test_dir("env-picker");
        let mut a = test_app(s.clone(), dir.clone());
        let b = test_app(s.clone(), dir.clone());
        http_resolve(&mut a, "");
        press(&mut a, KeyCode::Char('E'), KeyModifiers::NONE);
        let text: String = {
            let buf = snapshot(&mut a, 120, 40);
            (0..buf.area.height)
                .map(|y| {
                    (0..buf.area.width)
                        .map(|x| buf[(x, y)].symbol())
                        .collect::<String>()
                        + "\n"
                })
                .collect()
        };
        assert!(
            text.contains("Profiles (http: follows app)") && text.contains(" @ local"),
            "{text}"
        );
        assert!(
            // One line from the Profiles list's table, paged, `? keys` last.
            text.contains("Enter app  ... 1/") && text.contains("? keys"),
            "the footer: {text}"
        );
        // local dev qa prod sandbox shared -> dev: the HTTP profile only.
        press(&mut a, KeyCode::Char('j'), KeyModifiers::NONE);
        press(&mut a, KeyCode::Char('s'), KeyModifiers::NONE);
        assert!(a.tab_mut(a.active).take_pending_action().is_none());
        assert_eq!(a.profile_active, "local");
        let ta = status_row(&mut a);
        assert!(ta.contains("profile:local http:dev"), "{ta}");
        assert_eq!(http_resolve(&mut a, "{{DB_URL}}"), "postgres://dev-db");
        let mut b = b;
        let tb = status_row(&mut b);
        assert!(
            tb.contains("profile:local") && !tb.contains("http:"),
            "{tb}"
        );
        assert_eq!(http_resolve(&mut b, "{{DB_URL}}"), "postgres://local-db");
        // `=` re-links, `Enter` sets the app profile; both move.
        press(&mut a, KeyCode::Char('='), KeyModifiers::NONE);
        assert!(!status_row(&mut a).contains("http:"));
        press(&mut a, KeyCode::Enter, KeyModifiers::NONE);
        let action = a.tab_mut(a.active).take_pending_action().expect("SetProfile");
        a.perform_action(action, &mut NoTty).unwrap();
        assert_eq!(a.profile_active, "dev");
        assert_eq!(http_resolve(&mut a, "{{DB_URL}}"), "postgres://dev-db");
        assert!(!status_row(&mut a).contains("http:"));
        assert_eq!(b.profile_active, "local");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `kludge --tab http --request <path> --profile <p>` (`kl http open`):
    /// the client's `OpenTab` targets reach the HTTP tab of that session
    /// only - the request open, the HTTP profile pinned (`http:dev` on the
    /// status row, `{{KEY}}` from dev); a miss and an unknown profile are
    /// the tab's status line, nothing pinned.
    #[cfg(feature = "tab-http")]
    #[test]
    fn open_tab_targets_open_the_request_and_pin_the_profile() {
        let _bg = OVERLAY_BG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let s = test_services();
        seed(&s);
        let mut c = kludge_tab_http::Collection {
            name: "api".into(),
            requests: vec![kludge_tab_http::SavedRequest {
                name: "list".into(),
                method: "GET".into(),
                url: "{{DB_URL}}/users".into(),
                folder: "users".into(),
                ..kludge_tab_http::SavedRequest::default()
            }],
            ..kludge_tab_http::Collection::default()
        };
        c.normalize();
        kludge_tab_http::import::put_collection(&*s.kv, &c).unwrap();
        let dir = crate::search::test_dir("open-tab-targets");
        let text = |app: &mut App| -> String {
            let buf = snapshot(app, 220, 40);
            (0..buf.area.height)
                .map(|y| {
                    (0..buf.area.width)
                        .map(|x| buf[(x, y)].symbol())
                        .collect::<String>()
                        + "\n"
                })
                .collect()
        };
        let args: Vec<String> = ["h", "--request", "API/users/list", "--profile", "dev"]
            .iter()
            .map(|a| a.to_string())
            .collect();
        let open = crate::tab_open::parse_tab(&args).unwrap();
        let mut a = test_app(s.clone(), dir.clone());
        let mut b = test_app(s.clone(), dir.clone());
        a.open_tab_with(open.key, &open.targets());
        assert_eq!(a.tabs[a.active].key(), "http");
        let shown = text(&mut a);
        assert!(
            shown.contains("http:dev for {{KEY}} here | opened api/users/list"),
            "{shown}"
        );
        assert!(
            shown.contains("{{DB_URL}}/users"),
            "the request is in the editor: {shown}"
        );
        assert!(status_row(&mut a).contains("profile:local http:dev"));
        assert_eq!(a.profile_active, "local", "the app profile stays");
        assert_eq!(http_resolve(&mut a, "{{DB_URL}}"), "postgres://dev-db");
        assert!(
            a.tab_mut(a.active).take_pending_action().is_none(),
            "nothing sent"
        );

        b.open_tab_with(
            "http",
            &["pin:nope".into(), "request:api/users/nope".into()],
        );
        assert_eq!(b.tabs[b.active].key(), "http");
        let shown = text(&mut b);
        assert!(
            shown.contains("open: no profile `nope` (there are: ")
                && shown.contains(" - nothing pinned | open: no request `users/nope` in api (there are: users/list)"),
            "{shown}"
        );
        assert!(!status_row(&mut b).contains("http:"), "no pin");
        assert_eq!(http_resolve(&mut b, "{{DB_URL}}"), "postgres://local-db");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `s` in session A's Settings tab moves A only.
    #[cfg(feature = "tab-settings")]
    #[test]
    fn settings_s_in_session_a_leaves_b_alone() {
        let _bg = OVERLAY_BG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let s = test_services();
        seed(&s);
        let dir = crate::search::test_dir("env-settings");
        let mut a = test_app(s.clone(), dir.clone());
        let mut b = test_app(s.clone(), dir.clone());
        let idx = a.tabs.iter().position(|t| t.name() == "Settings").unwrap();
        a.activate(idx);
        // Tree: h, down past config keymaps debug rules to `local`, `dev`.
        for c in "hjjjjjl".chars() {
            press(&mut a, KeyCode::Char(c), KeyModifiers::NONE);
            a.poll_async();
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            a.poll_async();
            let buf = snapshot(&mut a, 120, 40);
            let t: String = (0..buf.area.height)
                .map(|y| {
                    (0..buf.area.width)
                        .map(|x| buf[(x, y)].symbol())
                        .collect::<String>()
                })
                .collect();
            if t.contains("profile: dev") || Instant::now() > deadline {
                assert!(t.contains("profile: dev"), "{t}");
                assert!(!t.contains("t0k"), "the secret stays masked");
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        press(&mut a, KeyCode::Char('s'), KeyModifiers::NONE);
        let action = a.tab_mut(a.active).take_pending_action().expect("SetProfile");
        a.perform_action(action, &mut NoTty).unwrap();
        assert_eq!(a.profile_active, "dev");
        assert!(status_row(&mut a).contains("profile:dev"));
        assert_eq!(b.profile_active, "local");
        assert!(status_row(&mut b).contains("profile:local"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The active profile's `env` part becomes this session's child env
    /// (an empty value = unset); session B, on `local`, is unaffected;
    /// a store write reaches it; `!sh printenv` in A sees it. (The
    /// profile part: `profile_env`; the fixture's sandbox sits under it.)
    #[test]
    fn the_env_part_is_this_sessions_child_env() {
        let _bg = OVERLAY_BG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let s = test_services();
        seed(&s);
        let dir = crate::search::test_dir("child-env");
        let mut a = test_app(s.clone(), dir.clone());
        let mut b = test_app(s.clone(), dir.clone());
        settle_child_env(&mut a);
        settle_child_env(&mut b);
        assert!(a.ctx.profile_env().is_empty(), "local has no env part");

        a.perform_action(TabAction::SetProfile("dev".into()), &mut NoTty)
            .unwrap();
        settle_child_env(&mut a);
        settle_child_env(&mut b);
        assert_eq!(
            a.ctx.profile_env(),
            [
                ("KLUDGE_PT".to_string(), "dev-val".to_string()),
                ("KLUDGE_UNSET_ME".to_string(), String::new()),
            ]
        );
        assert!(b.ctx.profile_env().is_empty(), "B keeps its own env");

        // `!sh printenv` in session A.
        a.chat
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .run_command_external(
                "sh printenv KLUDGE_PT; echo unset=${KLUDGE_UNSET_ME-yes}",
                &mut a.chat_view,
            );
        let deadline = Instant::now() + Duration::from_secs(10);
        let body = loop {
            a.chat
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .tick(&mut a.chat_view);
            let got = a
                .chat_view
                .pending_attachments()
                .iter()
                .find_map(|x| match x {
                    kludge_tab_api::Attachment::Text { body, .. } => Some(body.clone()),
                    _ => None,
                });
            if let Some(b) = got {
                break b;
            }
            assert!(Instant::now() < deadline, "!sh never finished");
            std::thread::sleep(Duration::from_millis(5));
        };
        assert!(body.contains("dev-val"), "{body}");
        assert!(body.contains("unset=yes"), "an empty value unsets: {body}");

        // Another writer changes dev's env part: A follows on poll.
        let store = EnvStore::new(s.kv.clone());
        let mut dev = store.load("dev").unwrap().unwrap();
        dev.set(Section::Env, "KLUDGE_PT", "moved");
        store.save(&dev).unwrap();
        settle_child_env(&mut a);
        assert_eq!(a.ctx.profile_env()[0].1, "moved");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(all(test, feature = "tab-cloud"))]
mod cloud_tests {
    use super::test_support::*;
    use super::*;

    /// The Cloud tab claims `1`..`5` for its views (`Tab::claims_digit_key`;
    /// Adapt has no digit, `A` opens it); other digits and `<leader> N`
    /// still jump tabs.
    #[test]
    fn cloud_takes_one_to_five_and_other_digits_still_jump() {
        let dir = crate::search::test_dir("cloud-digits");
        let mut a = test_app(test_services(), dir.clone());
        let cloud = a.tabs.iter().position(|t| t.name() == "Cloud").unwrap();
        a.activate(cloud);
        press(&mut a, KeyCode::Char('3'), KeyModifiers::NONE);
        assert_eq!(a.active, cloud, "3 is the DynamoDB view here");
        press(&mut a, KeyCode::Char('2'), KeyModifiers::NONE);
        assert_eq!(a.active, cloud, "2 is the S3 view here");
        press(&mut a, KeyCode::Char(' '), KeyModifiers::NONE);
        press(&mut a, KeyCode::Char('1'), KeyModifiers::NONE);
        assert_eq!(a.active, 0, "<leader> 1 still jumps");
        a.activate(cloud);
        press(&mut a, KeyCode::Char('5'), KeyModifiers::NONE);
        assert_eq!(a.active, cloud, "5 is the Lambda view here");
        press(&mut a, KeyCode::Char('6'), KeyModifiers::NONE);
        assert_eq!(a.active, 5, "6 is not a Cloud view: the tab jump");
        // Elsewhere digits jump as before.
        press(&mut a, KeyCode::Char('1'), KeyModifiers::NONE);
        assert_eq!(a.active, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod tab_order_tests {
    use super::test_support::*;
    use super::*;

    const NONE: KeyModifiers = KeyModifiers::NONE;

    fn names(app: &App) -> Vec<&str> {
        app.tabs.iter().map(|t| t.name()).collect()
    }

    fn with_tabs(order: &[&str]) -> Config {
        let mut c = Config::default();
        c.ui.tabs = order.iter().map(|s| s.to_string()).collect();
        c
    }

    fn text(app: &mut App) -> String {
        let buf = snapshot(app, 160, 40);
        (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
                    + "\n"
            })
            .collect()
    }

    /// The default order: Editor, Git, HTTP, Cloud, Notes, Settings,
    /// Files - no DB tab of its own; the tab bar and the digits follow.
    #[cfg(all(
        feature = "tab-http",
        feature = "tab-cloud",
        feature = "tab-notes",
        feature = "tab-settings"
    ))]
    #[test]
    fn the_default_order() {
        let dir = crate::search::test_dir("order-default");
        let mut app = test_app(test_services(), dir.clone());
        assert_eq!(
            names(&app),
            [
                "Editor", "Git", "HTTP", "Cloud", "Notes", "Settings", "Explorer"
            ]
        );
        assert_eq!(app.active, 0, "a session starts on the first tab");
        // No top bar: the status row names the tab in front by position.
        let screen = text(&mut app);
        let status = screen.lines().last().unwrap();
        assert!(status.contains("1 Editor") && status.contains("profile:"), "{screen}");
        // `[ui] tab_bar = true` brings the bar back, in the same order.
        let mut config = Config::default();
        config.ui.tab_bar = true;
        let mut barred = test_app(test_services_with(config), dir.clone());
        let bar = text(&mut barred);
        assert!(
            bar.lines().next().unwrap().contains("1 Editor")
                && bar.contains("4 Cloud")
                && bar.contains("7 Explorer"),
            "{bar}"
        );
        assert!(!names(&app).contains(&"DB"));
        // Digits jump by the configured position.
        app.set_active(app.roles[&TabRole::Explorer]);
        press(&mut app, KeyCode::Char('2'), NONE);
        assert_eq!(app.tab_mut(app.active).name(), "Git");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A custom `[ui] tabs`: listed first, the rest in default order;
    /// every role route still lands on the right tab.
    #[test]
    fn a_custom_order_keeps_every_role_route() {
        let dir = crate::search::test_dir("order-custom");
        let file = dir.join("a.txt");
        std::fs::write(&file, "hello order\n").unwrap();
        let services = test_services_with(with_tabs(&["Files", "notes", "nope", "GIT"]));
        let mut app = test_app(services, dir.clone());
        let n = names(&app);
        assert_eq!(n[0], "Explorer");
        assert_eq!(
            n[1..].first(),
            Some(&if cfg!(feature = "tab-notes") {
                "Notes"
            } else {
                "Git"
            })
        );
        let git = app.roles[&TabRole::Git];
        let ed = app.roles[&TabRole::Editor];
        assert_eq!(app.tab_mut(git).name(), "Git");
        assert_eq!(app.tab_mut(ed).name(), "Editor");
        assert!(ed > git, "editor is no longer first");
        assert_eq!(app.roles[&TabRole::Explorer], 0);

        // Files -> Editor: Enter on a file posts OpenInEditorTab.
        app.set_active(0);
        let action = TabAction::OpenInEditorTab(file.clone());
        app.perform_action(action, &mut NoTty).unwrap();
        assert_eq!(app.active, ed);
        assert_eq!(app.tab_mut(ed).open_buffers(), 1);
        assert!(text(&mut app).contains("hello order"));

        // OpenScratch / OpenAt go by role too.
        app.set_active(0);
        app.perform_action(
            TabAction::OpenScratch {
                name: "s".into(),
                text: "scratch text".into(),
                ext: "txt".into(),
            },
            &mut NoTty,
        )
        .unwrap();
        assert_eq!(app.active, ed);

        // Files -> Git by digit: Git follows the browsed repo.
        let repo = dir.join("repo");
        let refs = repo.join(".git/refs/heads");
        std::fs::create_dir_all(&refs).unwrap();
        std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(refs.join("main"), "abc1234\n").unwrap();
        let services = test_services_with(with_tabs(&["files", "notes"]));
        let mut app = test_app(services, repo.clone());
        let git = app.roles[&TabRole::Git];
        app.set_active(app.roles[&TabRole::Explorer]);
        press(&mut app, KeyCode::Char(char::from(b'1' + git as u8)), NONE);
        assert_eq!(app.active, git);
        let root = app.tab_mut(git)
            .search_root()
            .expect("Git follows the Files cwd");
        assert!(
            root == repo || std::fs::canonicalize(&root).ok() == std::fs::canonicalize(&repo).ok(),
            "{root:?} vs {repo:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `kludge config edit` (`OpenTab { "Settings" }`) finds Settings by
    /// name wherever it sits.
    #[cfg(feature = "tab-settings")]
    #[test]
    fn open_tab_by_name_in_any_order() {
        let dir = crate::search::test_dir("order-named");
        let services = test_services_with(with_tabs(&["settings"]));
        let mut app = test_app(services, dir.clone());
        assert_eq!(app.tab_mut(0).name(), "Settings");
        app.set_active(app.roles[&TabRole::Editor]);
        app.activate_named("Settings");
        assert_eq!(app.active, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The DB browser inside Notes: `2` shows it (header, footer), its
    /// `d` deletes, `C` compacts and `e` edits through the store, `?` opens help
    /// in browse and `F1` while its filter prompt takes `?`; `1` back,
    /// `]` / `[` cycle, and `3` still jumps to kludge tab 3.
    #[cfg(feature = "tab-db")]
    #[test]
    fn notes_2_shows_the_db_view_which_deletes_and_compacts() {
        let dir = crate::search::test_dir("order-db");
        let services = test_services();
        // `a0/` sorts first, so the view opens on it.
        for k in ["k1", "k2"] {
            services
                .kv
                .put("a0/guard", k.as_bytes(), b"{\"v\":1}")
                .unwrap();
        }
        let mut app = test_app(services.clone(), dir.clone());
        let notes = app.tabs.iter().position(|t| t.name() == "Notes").unwrap();
        app.activate(notes);
        assert!(text(&mut app).contains(" 1 Notes | 2 DB"));
        press(&mut app, KeyCode::Char('2'), NONE);
        let settle = |app: &mut App, done: &dyn Fn(&str) -> bool| -> String {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                app.poll_async();
                let t = text(app);
                if done(&t) || Instant::now() > deadline {
                    return t;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        let t = settle(&mut app, &|t| t.contains("guard (2"));
        assert!(
            t.contains(" j / k move  Enter / l open") && t.contains("? keys"),
            "{t}"
        );

        // `?` in browse: the help modal, the DB's sections first.
        press(&mut app, KeyCode::Char('?'), NONE);
        assert!(app.help.is_some(), "? opens help from the DB view");
        app.help = None;
        assert!(
            app.tab_mut(notes).help_sections()[0]
                .title
                .starts_with("DB view")
        );
        // Its filter prompt takes `?`; F1 still opens help.
        press(&mut app, KeyCode::Char('/'), NONE);
        assert!(app.tab_mut(notes).captures_input());
        press(&mut app, KeyCode::Char('?'), NONE);
        assert!(app.help.is_none(), "? is filter text here");
        press(&mut app, KeyCode::F(1), NONE);
        assert!(app.help.is_some(), "F1 opens help while the filter types");
        app.help = None;
        press(&mut app, KeyCode::Esc, NONE);
        // Digits are text to the filter, not view switches.
        press(&mut app, KeyCode::Char('/'), NONE);
        press(&mut app, KeyCode::Char('1'), NONE);
        assert!(text(&mut app).contains("filter>"), "still the DB view");
        press(&mut app, KeyCode::Esc, NONE);

        // Enter opens the table's entries; `d` + `y` deletes the row.
        press(&mut app, KeyCode::Enter, NONE);
        let t = settle(&mut app, &|t| t.contains("h / Left tables"));
        // The entries' footer: one line from their table, `? keys` last.
        assert!(
            t.contains(" j / k move  Enter / l open  h / Left tables") && t.contains("? keys"),
            "{t}"
        );
        let _ = settle(&mut app, &|t| t.contains("k1"));
        press(&mut app, KeyCode::Char('d'), NONE);
        press(&mut app, KeyCode::Char('y'), NONE);
        let deadline = Instant::now() + Duration::from_secs(10);
        while services.kv.len("a0/guard").unwrap() != 1 && Instant::now() < deadline {
            app.poll_async();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(services.kv.len("a0/guard").unwrap(), 1, "d y deleted a row");
        let t = settle(&mut app, &|t| t.contains("deleted"));
        assert!(t.contains("deleted"), "{t}");
        // `C`: compact, reported on the status line.
        press(&mut app, KeyCode::Char('C'), NONE);
        let t = settle(&mut app, &|t| t.contains("compacted"));
        assert!(t.contains("compacted `a0/guard`"), "{t}");

        // `e` on the row left: the editor captures keys (`?` is text, F1
        // is help, digits don't switch views); vim keys edit it; `:wq`
        // writes it compact through the store.
        press(&mut app, KeyCode::Char('e'), NONE);
        let t = settle(&mut app, &|t| t.contains(" edit a0/guard / k2 "));
        assert!(t.contains(" edit a0/guard / k2 "), "{t}");
        assert!(app.tab_mut(notes).captures_input());
        press(&mut app, KeyCode::F(1), NONE);
        assert!(app.help.is_some(), "F1 opens help from the editor");
        app.help = None;
        for c in ['j', '$', 'r', '2', ':', 'w', 'q'] {
            press(&mut app, KeyCode::Char(c), NONE);
        }
        press(&mut app, KeyCode::Enter, NONE);
        let deadline = Instant::now() + Duration::from_secs(10);
        while services.kv.get("a0/guard", b"k2").unwrap().as_deref() != Some(b"{\"v\":2}")
            && Instant::now() < deadline
        {
            app.poll_async();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            services.kv.get("a0/guard", b"k2").unwrap().as_deref(),
            Some(&b"{\"v\":2}"[..]),
            "e + :wq wrote the row"
        );
        let t = settle(&mut app, &|t| t.contains("saved a0/guard/k2"));
        assert!(t.contains("saved a0/guard/k2 (7 bytes)"), "{t}");
        assert!(!app.tab_mut(notes).captures_input(), ":wq closed it");

        // `1`: back to the notes; `]` / `[` cycle the two.
        press(&mut app, KeyCode::Char('1'), NONE);
        assert!(!text(&mut app).contains("┌ Trees "));
        press(&mut app, KeyCode::Char(']'), NONE);
        assert!(text(&mut app).contains("┌ Trees "), "] shows the DB view");
        press(&mut app, KeyCode::Char('['), NONE);
        assert!(!text(&mut app).contains("┌ Trees "), "[ back to notes");
        // `3` is not the tab's: it jumps to kludge tab 3.
        press(&mut app, KeyCode::Char('3'), NONE);
        assert_eq!(app.active, 2, "3 still jumps tabs");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A frontend with no terminal: for driving `perform_action`.
    struct NoTty;

    impl Frontend for NoTty {
        fn draw(&mut self, _: &mut App) -> std::io::Result<()> {
            Ok(())
        }
        fn next_event(&mut self, _: Duration) -> std::io::Result<Option<Event>> {
            Ok(None)
        }
        fn run_op(&mut self, _: ClientOp) -> std::io::Result<crate::frontend::OpOutcome> {
            Ok(Default::default())
        }
    }
}

#[cfg(test)]
mod picker_tests {
    use super::test_support::*;
    use super::*;
    use kludge_storage::EnvStore;

    /// A frontend with no terminal: for driving `perform_action`.
    struct NoTty;

    impl Frontend for NoTty {
        fn draw(&mut self, _: &mut App) -> std::io::Result<()> {
            Ok(())
        }
        fn next_event(&mut self, _: Duration) -> std::io::Result<Option<Event>> {
            Ok(None)
        }
        fn run_op(&mut self, _: ClientOp) -> std::io::Result<crate::frontend::OpOutcome> {
            Ok(Default::default())
        }
    }

    fn loaded(app: &mut App) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while app.profile_picker.as_ref().is_some_and(|p| p.loading()) && Instant::now() < deadline
        {
            app.poll_async();
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn app_with_profiles(tag: &str) -> (App, std::path::PathBuf) {
        let dir = crate::search::test_dir(tag);
        let services = test_services();
        EnvStore::new(services.kv.clone()).prepare();
        (test_app(services, dir.clone()), dir)
    }

    /// The picker's and the switcher's footer end in `? keys`, and they
    /// mean it: `?` (and `F1`) opens the help on their Here over them,
    /// `Esc` gives them back as they were.
    #[test]
    fn question_mark_over_the_picker_and_the_switcher_opens_their_help() {
        let (mut app, dir) = app_with_profiles("picker-help");
        app.activate(app.roles[&TabRole::Explorer]);
        press(&mut app, KeyCode::Char(' '), KeyModifiers::NONE);
        press(&mut app, KeyCode::Char('p'), KeyModifiers::NONE);
        loaded(&mut app);
        press(&mut app, KeyCode::Char('j'), KeyModifiers::NONE);
        press(&mut app, KeyCode::Char('?'), KeyModifiers::NONE);
        let h = app.help.as_ref().expect("? opens the help");
        assert_eq!(h.categories[0], "Here: profile picker");
        press(&mut app, KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.help.is_none());
        let p = app.profile_picker.as_ref().expect("the picker is back");
        assert_eq!(p.cursor, 1, "as it was");
        press(&mut app, KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.profile_picker.is_none());

        app.open_session_switch();
        press(&mut app, KeyCode::F(1), KeyModifiers::NONE);
        let h = app.help.as_ref().expect("F1 opens the help");
        assert_eq!(h.categories[0], "Here: session switcher");
        press(&mut app, KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.help.is_none() && app.session_switch.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `<leader> p` from a tab that doesn't capture input: the picker,
    /// `@` on this session's profile, `Enter` sets the app profile (the
    /// tab bar follows), `Esc` closes; it owns every key while up. A
    /// shifted `P` is not a chord any more (no capital bindings).
    #[test]
    fn leader_p_picks_the_app_profile() {
        let (mut app, dir) = app_with_profiles("picker-leader");
        app.activate(app.roles[&TabRole::Explorer]);
        press(&mut app, KeyCode::Char(' '), KeyModifiers::NONE);
        press(&mut app, KeyCode::Char('P'), KeyModifiers::SHIFT);
        assert!(app.profile_picker.is_none(), "<leader> P is not the picker");
        assert!(!app.leader.is_pending());
        press(&mut app, KeyCode::Char(' '), KeyModifiers::NONE);
        press(&mut app, KeyCode::Char('p'), KeyModifiers::NONE);
        assert!(app.profile_picker.is_some());
        loaded(&mut app);
        let rows = app.profile_picker.as_ref().unwrap().rows();
        assert_eq!(rows[0], "@ local", "{rows:?}");
        // `q` is the picker's, not the shell's quit.
        press(&mut app, KeyCode::Char('j'), KeyModifiers::NONE);
        press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        assert!(app.profile_picker.is_none());
        assert_eq!(app.profile_active, "dev");
        assert!(!app.quit);
        press(&mut app, KeyCode::Char(' '), KeyModifiers::NONE);
        press(&mut app, KeyCode::Char('p'), KeyModifiers::NONE);
        loaded(&mut app);
        assert!(
            app.profile_picker
                .as_ref()
                .unwrap()
                .rows()
                .contains(&"@ dev".to_string())
        );
        press(&mut app, KeyCode::Char('q'), KeyModifiers::NONE);
        assert!(
            app.profile_picker.is_none() && !app.quit,
            "q closes the picker only"
        );
        // The palette entry opens the same picker; the keymap action too.
        app.dispatch_action(Action::ProfilePick);
        assert!(app.profile_picker.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The editor owns the leader in a buffer: its `<leader> p` posts
    /// `TabAction::OpenProfilePicker`, which opens the shell's picker.
    #[test]
    fn the_editor_chord_opens_the_picker() {
        let (mut app, dir) = app_with_profiles("picker-editor");
        let ed = app.roles[&TabRole::Editor];
        app.activate(ed);
        let file = dir.join("a.txt");
        std::fs::write(&file, "x\n").unwrap();
        app.tab_mut(ed).open_path(&file);
        assert!(app.tab_mut(ed).captures_input());
        press(&mut app, KeyCode::Char(' '), KeyModifiers::NONE);
        press(&mut app, KeyCode::Char('p'), KeyModifiers::NONE);
        let action = app.tab_mut(ed)
            .take_pending_action()
            .expect("the editor posted it");
        assert!(matches!(action, TabAction::OpenProfilePicker));
        app.perform_action(action, &mut NoTty).unwrap();
        assert!(app.profile_picker.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The palette: "Set app profile..." everywhere, "Set HTTP profile..."
    /// only with the HTTP tab in front; the pin goes to the HTTP tab and
    /// leaves the app profile alone.
    #[cfg(feature = "tab-http")]
    #[test]
    fn the_palette_sets_the_app_or_pins_the_http_profile() {
        let (mut app, dir) = app_with_profiles("picker-palette");
        let labels = |app: &App| -> Vec<String> {
            app.palette
                .as_ref()
                .unwrap()
                .entries
                .iter()
                .map(|e| e.label.clone())
                .collect()
        };
        app.activate(app.roles[&TabRole::Explorer]);
        app.open_palette();
        let l = labels(&app);
        assert!(l.iter().any(|s| s == "Set app profile..."));
        assert!(!l.iter().any(|s| s == "Set HTTP profile..."), "{l:?}");
        app.close_palette();
        let http = app.tabs.iter().position(|t| t.name() == "HTTP").unwrap();
        app.activate(http);
        app.open_palette();
        assert!(labels(&app).iter().any(|s| s == "Set HTTP profile..."));
        let p = app.palette.as_mut().unwrap();
        p.query = "set http".into();
        p.update_filter();
        app.dispatch_palette();
        assert!(matches!(
            app.profile_picker.as_ref().map(|p| p.purpose),
            Some(PickFor::Pin("HTTP"))
        ));
        loaded(&mut app);
        press(&mut app, KeyCode::Char('j'), KeyModifiers::NONE);
        press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(app.profile_active, "local", "the app profile stays");
        assert_eq!(app.tab_mut(http).profile_note().as_deref(), Some("http:dev"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `?` opens on the focused pane's keys: the HTTP Profiles list reads
    /// `Enter app  s http-only  = follow  n new  l / Right edit ...`.
    #[cfg(feature = "tab-http")]
    #[test]
    fn help_opens_on_the_here_section() {
        let (mut app, dir) = app_with_profiles("picker-here");
        let http = app.tabs.iter().position(|t| t.name() == "HTTP").unwrap();
        app.activate(http);
        press(&mut app, KeyCode::Char('E'), KeyModifiers::SHIFT);
        let row: Vec<String> = app.tab_mut(http)
            .hint_row()
            .iter()
            .map(|(k, a)| format!("{k} {a}"))
            .collect();
        assert!(
            row.join("  ")
                .starts_with("Enter app  s http-only  = follow  n new  l / Right edit"),
            "{row:?}"
        );
        app.open_help();
        let h = app.help.as_ref().unwrap();
        assert_eq!(h.categories[0], "Here: Profiles list");
        assert_eq!(h.category, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `TabAction::OpenTabAt` (the Cloud tab's `e`): the Settings tab
    /// comes forward on that profile, matched by name in any case.
    #[cfg(all(feature = "tab-cloud", feature = "tab-settings"))]
    #[test]
    fn cloud_e_opens_the_profile_in_settings() {
        let (mut app, dir) = app_with_profiles("picker-open-at");
        let cloud = app.tabs.iter().position(|t| t.name() == "Cloud").unwrap();
        app.activate(cloud);
        {
            let c = app.tab_mut(cloud)
                .as_any_mut()
                .unwrap()
                .downcast_mut::<CloudTab>()
                .unwrap();
            let m = kludge_tab_cloud::mock::Mocks::sample();
            c.install_for_tests(
                m.backends(),
                kludge_tab_cloud::auth::CloudEnv::new("qa", vec![], vec![]),
            );
        }
        app.poll_async();
        press(&mut app, KeyCode::Char('2'), KeyModifiers::NONE);
        press(&mut app, KeyCode::Char('e'), KeyModifiers::NONE);
        let action = app.tab_mut(cloud)
            .take_pending_action()
            .expect("e posts OpenTabAt");
        app.perform_action(action, &mut NoTty).unwrap();
        assert_eq!(app.active_tab_name(), "Settings");
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            app.poll_async();
            let s = app.tab_mut(app.active)
                .chat_context()
                .map(|c| c.summary)
                .unwrap_or_default();
            if s.contains("profile `qa`") || Instant::now() > deadline {
                assert!(s.contains("profile `qa`"), "{s}");
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// A terminal paste (`Event::Paste`) reaches whatever has the keys. The
/// shell used to drop every non-key event on the floor, so no tab ever
/// saw a paste.
#[cfg(test)]
mod paste_tests {
    use super::test_support::*;
    use super::*;

    /// Records every paste it is handed (and every key, as its code).
    struct Probe {
        seen: Arc<Mutex<Vec<String>>>,
        captures: bool,
    }

    impl Tab for Probe {
        fn name(&self) -> &str {
            "Probe"
        }
        fn render(&mut self, _: &mut Frame, _: Rect) {}
        fn handle_event(&mut self, e: &Event) {
            let s = match e {
                Event::Paste(t) => format!("paste:{t}"),
                Event::Key(k) => format!("key:{:?}", k.code),
                _ => return,
            };
            self.seen.lock().unwrap().push(s);
        }
        fn captures_input(&self) -> bool {
            self.captures
        }
    }

    fn app_with_probe(captures: bool) -> (App, Arc<Mutex<Vec<String>>>) {
        let dir = crate::search::test_dir("paste");
        let mut app = test_app(test_services(), dir);
        let seen = Arc::new(Mutex::new(Vec::new()));
        app.tabs.push(TabSlot::built(Box::new(Probe {
            seen: seen.clone(),
            captures,
        })));
        app.set_active(app.tabs.len() - 1);
        (app, seen)
    }

    #[test]
    fn a_paste_reaches_the_active_tab_whether_or_not_it_captures_input() {
        for captures in [false, true] {
            let (mut app, seen) = app_with_probe(captures);
            app.handle_event(&Event::Paste("API_KEY=abc\nq".into()));
            assert_eq!(*seen.lock().unwrap(), vec!["paste:API_KEY=abc\nq"]);
            assert!(!app.quit, "a pasted `q` is text, not the quit key");
        }
    }

    #[test]
    fn a_paste_with_the_leader_pending_replays_the_leader_first() {
        let (mut app, seen) = app_with_probe(false);
        let leader = app.leader.key();
        press(&mut app, KeyCode::Char(leader), KeyModifiers::NONE);
        assert!(app.leader.is_pending());
        app.handle_event(&Event::Paste("x".into()));
        assert!(!app.leader.is_pending());
        assert_eq!(
            *seen.lock().unwrap(),
            vec![format!("key:Char({leader:?})"), "paste:x".to_string()]
        );
    }

    #[test]
    fn a_paste_into_chat_keeps_every_line() {
        let (mut app, seen) = app_with_probe(false);
        app.focus_chat();
        app.handle_event(&Event::Paste("line one\r\nline two".into()));
        assert_eq!(app.chat_view.input(), "line one\nline two");
        assert!(seen.lock().unwrap().is_empty(), "the tab never saw it");
    }

    #[test]
    fn a_paste_into_the_search_and_palette_queries_takes_the_first_line() {
        let (mut app, seen) = app_with_probe(false);
        app.open_search(SearchMode::Files, None, None);
        app.handle_event(&Event::Paste("needle\nsecond".into()));
        assert_eq!(app.search.as_ref().unwrap().query, "needle");
        app.search = None;
        app.open_palette();
        app.handle_event(&Event::Paste("help\nx".into()));
        assert_eq!(app.palette.as_ref().unwrap().query, "help");
        app.palette = None;
        app.open_help();
        app.handle_event(&Event::Paste("chat".into()));
        assert_eq!(app.help.as_ref().unwrap().query, "chat");
        assert!(seen.lock().unwrap().is_empty());
    }
}

/// The real terminal cursor across the shell: whatever has the keys
/// places it, the tab body is drawn with it off while chat or an overlay
/// has them, and normal mode shows none (edtui's block cell).
#[cfg(test)]
mod cursor_tests {
    use super::test_support::*;
    use super::*;
    use kludge_tab_api::cursor::CursorProbe;

    const NONE: KeyModifiers = KeyModifiers::NONE;

    /// Draw and return the cursor plus the symbol just left of it.
    fn cursor(app: &mut App) -> Option<((u16, u16), String)> {
        let mut t = ratatui::Terminal::new(CursorProbe::new(120, 40)).unwrap();
        t.draw(|f| app.render(f)).unwrap();
        let (x, y) = t.backend_mut().cursor()?;
        let left = t.backend().buffer()[(x.saturating_sub(1), y)]
            .symbol()
            .to_string();
        Some(((x, y), left))
    }

    fn typed(app: &mut App, s: &str) {
        for c in s.chars() {
            press(app, KeyCode::Char(c), NONE);
        }
    }

    #[test]
    fn the_cursor_follows_the_keys_from_editor_to_chat_to_palette() {
        let dir = crate::search::test_dir("cursor");
        let file = dir.join("a.txt");
        std::fs::write(&file, "hello\nworld\n").unwrap();
        let mut app = test_app(test_services(), dir.clone());
        let idx = *app.roles.get(&TabRole::Editor).expect("editor tab");
        app.tab_mut(idx).open_path(&file);
        app.activate(idx);
        assert_eq!(cursor(&mut app), None, "normal mode: no terminal cursor");

        // Insert mode: right after what was typed.
        typed(&mut app, "iab");
        let ((ex, ey), left) = cursor(&mut app).expect("insert mode places it");
        assert_eq!(left, "b", "after the typed `ab`");

        // Chat takes the keys: the cursor moves to its input.
        app.focus_chat();
        typed(&mut app, "hi");
        let ((cx, cy), left) = cursor(&mut app).expect("chat input");
        assert_eq!(left, "i");
        assert!(
            cy > ey,
            "the chat input is below the tab body: {cy} vs {ey}"
        );
        press(&mut app, KeyCode::Esc, NONE);
        assert!(!app.chat_focused);
        let (back, _) = cursor(&mut app).expect("back in the editor");
        assert_eq!(back, (ex, ey), "the editor's insert cursor again");

        // The palette (F4): its query owns it.
        press(&mut app, KeyCode::F(4), NONE);
        assert!(app.palette.is_some());
        let ((px, py), left) = cursor(&mut app).expect("palette query");
        assert_eq!(left, " ", "after ` > ` with nothing typed");
        assert_ne!((px, py), (cx, cy));
        typed(&mut app, "zq");
        let (_, left) = cursor(&mut app).expect("palette query");
        assert_eq!(left, "q");
        press(&mut app, KeyCode::Esc, NONE);
        assert!(app.palette.is_none());

        // Back to normal mode: hidden.
        press(&mut app, KeyCode::Esc, NONE);
        assert_eq!(cursor(&mut app), None, "normal mode hides it");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_overlay_without_an_input_hides_the_tab_cursor() {
        let dir = crate::search::test_dir("cursor-overlay");
        let file = dir.join("a.txt");
        std::fs::write(&file, "x\n").unwrap();
        let mut app = test_app(test_services(), dir.clone());
        let idx = *app.roles.get(&TabRole::Editor).expect("editor tab");
        app.tab_mut(idx).open_path(&file);
        app.activate(idx);
        typed(&mut app, "i");
        assert!(cursor(&mut app).is_some());
        // `~`-style popup without its search: nothing has an input.
        app.process_open = true;
        assert_eq!(
            cursor(&mut app),
            None,
            "the editor's cursor is off under it"
        );
        app.process_open = false;
        assert!(cursor(&mut app).is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// The uniform leader: the same global chords (`kludge_tab_api::leader`)
/// in every tab - one that doesn't capture input, one that captures but
/// types nothing (`Tab::allows_leader`) - and none while a field has the
/// keys.
#[cfg(test)]
mod uniform_leader_tests {
    use super::test_support::*;
    use super::*;

    const NONE: KeyModifiers = KeyModifiers::NONE;

    /// Records every key it is handed.
    struct Probe {
        seen: Arc<Mutex<Vec<String>>>,
        captures: bool,
        allows: bool,
    }

    impl Tab for Probe {
        fn name(&self) -> &str {
            "Probe"
        }
        fn render(&mut self, _: &mut Frame, _: Rect) {}
        fn handle_event(&mut self, e: &Event) {
            if let Event::Key(k) = e {
                self.seen.lock().unwrap().push(format!("{:?}", k.code));
            }
        }
        fn captures_input(&self) -> bool {
            self.captures
        }
        fn allows_leader(&self) -> bool {
            self.allows
        }
    }

    fn app_with_probe(captures: bool, allows: bool) -> (App, Arc<Mutex<Vec<String>>>) {
        let dir = crate::search::test_dir("uniform-leader");
        let mut app = test_app(test_services(), dir);
        let seen = Arc::new(Mutex::new(Vec::new()));
        app.tabs.push(TabSlot::built(Box::new(Probe {
            seen: seen.clone(),
            captures,
            allows,
        })));
        app.set_active(app.tabs.len() - 1);
        (app, seen)
    }

    fn chord(app: &mut App, c: char) {
        press(app, KeyCode::Char(' '), NONE);
        press(app, KeyCode::Char(c), NONE);
    }

    /// Every global chord from `tab`: search (`f`, `/`), the picker
    /// (`p`), help, chat focus / cycle, the terminal and `1`..`9`.
    fn every_chord_works(app: &mut App) {
        let tab = app.active;
        chord(app, 'f');
        assert_eq!(app.search.as_ref().map(|m| m.mode), Some(SearchMode::Files), "<leader> f");
        app.search = None;
        chord(app, '/');
        assert_eq!(app.search.as_ref().map(|m| m.mode), Some(SearchMode::Text), "<leader> /");
        app.search = None;
        chord(app, 'p');
        assert!(app.profile_picker.is_some(), "<leader> p");
        app.profile_picker = None;
        chord(app, '?');
        assert!(app.help.is_some(), "<leader> ?");
        app.help = None;
        let before = app.chat_state;
        chord(app, 'c');
        assert!(app.chat_state != before, "<leader> c");
        // Shown with the keys (collapsed without): `Esc` gives them back.
        assert_eq!(
            app.chat_focused,
            app.chat_state != ChatState::Collapsed,
            "<leader> c"
        );
        if app.chat_focused {
            press(app, KeyCode::Esc, NONE);
            assert!(!app.chat_focused);
        }
        chord(app, 'i');
        assert!(app.chat_focused, "<leader> i");
        press(app, KeyCode::Esc, NONE);
        assert!(!app.chat_focused);
        chord(app, '2');
        assert_eq!(app.active, 1, "<leader> 2");
        app.activate(tab);
        assert!(!app.leader.is_pending());
    }

    /// A tab that captures input but types nothing gets the global chords
    /// from the shell; every other key - `Esc`, `q`, digits, a non-chord
    /// key after the leader - is still the tab's.
    #[test]
    fn a_capturing_tab_that_allows_the_leader_gets_the_chords() {
        let (mut app, seen) = app_with_probe(true, true);
        every_chord_works(&mut app);
        assert!(seen.lock().unwrap().is_empty(), "the chords never reach the tab");
        press(&mut app, KeyCode::Char('q'), NONE);
        press(&mut app, KeyCode::Char('3'), NONE);
        assert!(!app.quit, "q is the tab's");
        chord(&mut app, 'j');
        assert_eq!(
            *seen.lock().unwrap(),
            vec!["Char('q')", "Char('3')", "Char(' ')", "Char('j')"],
            "a non-chord key replays the leader, then goes to the tab"
        );
        // `Esc` cancels a pending leader without the tab seeing it.
        seen.lock().unwrap().clear();
        press(&mut app, KeyCode::Char(' '), NONE);
        press(&mut app, KeyCode::Esc, NONE);
        assert!(!app.leader.is_pending());
        assert!(seen.lock().unwrap().is_empty());
    }

    /// A tab with a field being typed into gets Space and the chord keys
    /// as text.
    #[test]
    fn a_typing_tab_gets_space_and_the_chord_keys() {
        let (mut app, seen) = app_with_probe(true, false);
        chord(&mut app, 'f');
        chord(&mut app, 'p');
        assert!(app.search.is_none() && app.profile_picker.is_none());
        assert!(!app.leader.is_pending());
        assert_eq!(
            *seen.lock().unwrap(),
            vec!["Char(' ')", "Char('f')", "Char(' ')", "Char('p')"]
        );
    }

    /// The which-key sheet lists the global chords in any tab that takes
    /// the shell's leader, capturing or not.
    #[test]
    fn the_sheet_shows_the_global_chords_everywhere() {
        for (captures, allows) in [(false, false), (true, true)] {
            let (mut app, _) = app_with_probe(captures, allows);
            press(&mut app, KeyCode::Char(' '), NONE);
            let sheet = app.which_key_pending().expect("the leader is pending");
            let keys: Vec<&str> = sheet.entries.iter().map(|e| e.key.as_str()).collect();
            for (k, _) in GLOBAL_LEADER_TREE {
                assert!(keys.contains(k), "{k} missing: {keys:?}");
            }
            press(&mut app, KeyCode::Esc, NONE);
            assert!(app.which_key_pending().is_none());
        }
    }

    /// A tab's own leader chords (`Tab::leader_rows`) join the sheet: the
    /// Notes tab's `d` daily note; and `<leader> d` reaches the tab as the
    /// replayed leader then `d` (it opens today's note in the editor).
    #[cfg(feature = "tab-notes")]
    #[test]
    fn the_sheet_lists_a_tabs_own_leader_chords() {
        let dir = crate::search::test_dir("uniform-leader-notes");
        let mut app = test_app(test_services(), dir.clone());
        app.activate_named("Notes");
        press(&mut app, KeyCode::Char(' '), NONE);
        let sheet = app.which_key_pending().expect("the leader is pending");
        assert!(
            sheet
                .entries
                .iter()
                .any(|e| e.key == "d" && e.desc == "daily note"),
            "{:?}",
            sheet.entries
        );
        press(&mut app, KeyCode::Char('d'), NONE);
        let notes = app.active;
        assert!(
            app.tab_mut(notes).captures_input(),
            "today's note is open in the editor"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Plan test 2 for the HTTP tab: with the tree focused (no field) the
    /// chords work; with the URL being edited they are text.
    #[cfg(feature = "tab-http")]
    #[test]
    fn the_http_tab_answers_the_chords_and_types_them_in_a_field() {
        let dir = crate::search::test_dir("uniform-leader-http");
        let mut app = test_app(test_services(), dir.clone());
        app.activate_named("HTTP");
        let http = app.active;
        assert_eq!(app.tab_mut(http).name(), "HTTP");
        assert!(!app.tab_mut(http).captures_input(), "the tree is focused");
        every_chord_works(&mut app);
        // `]` the request pane, `k` the URL bar, `l` the URL, `e` edit it.
        for c in [']', 'k', 'l', 'e'] {
            press(&mut app, KeyCode::Char(c), NONE);
        }
        assert!(app.tab_mut(http).captures_input(), "editing the URL");
        for c in [' ', 'f', ' ', 'p', ' ', '2', ' ', 'c'] {
            press(&mut app, KeyCode::Char(c), NONE);
        }
        assert!(app.search.is_none() && app.profile_picker.is_none());
        assert_eq!(app.active, http);
        assert!(!app.leader.is_pending());
        let ctx = app.tab_mut(http).chat_context().map(|c| c.summary).unwrap_or_default();
        assert!(ctx.contains(" f p 2 c"), "typed into the URL: {ctx}");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The `?` modal lists every key that moved off a bare Space, and the
    /// uniform chords: the global section, each tab's help sections and
    /// its Here tables.
    #[test]
    fn the_help_modal_lists_every_moved_key() {
        let dir = crate::search::test_dir("uniform-leader-help");
        let mut app = test_app(test_services(), dir.clone());
        let mut all: Vec<(String, String)> = Vec::new();
        let mut add = |s: &HelpSection| {
            for (k, d) in &s.bindings {
                all.push((k.to_string(), d.to_string()));
            }
        };
        for s in global_help_sections() {
            add(&s);
        }
        for i in 0..app.tabs.len() {
            let t = app.tab_mut(i);
            for s in t.help_sections() {
                add(&s);
            }
            add(&t.help_here());
        }
        let has = |k: &str| all.iter().any(|(key, _)| key == k);
        let mut want = vec![
            "<leader> p",
            "i / <leader> i",
            "<leader> <leader> e / g / h / c / n / s / f",
            "Space",
            "m",
            "M",
            "<leader> n / b",
            "t / Left / Right",
        ];
        if cfg!(feature = "tab-http") {
            // The URL bar's method, a row's [x], Settings' Follow
            // redirects, the Auth choice rows, the token preset row.
            want.extend(["m / M", "t", "e / Enter", "t / Enter"]);
        }
        for k in want {
            assert!(has(k), "`{k}` is in no help section");
        }
        assert!(
            !all.iter().any(|(k, _)| k.split(" / ").any(|p| p == "Space") && k != "Space"),
            "a binding still names Space"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Git: bare `p` pulls, `<leader> p` is the profile picker (it used to
    /// replay the leader and pull).
    #[test]
    fn git_leader_p_is_the_picker_not_a_pull() {
        let dir = crate::search::test_dir("uniform-leader-git");
        let mut app = test_app(test_services(), dir.clone());
        app.activate(app.roles[&TabRole::Git]);
        assert!(!app.tab_mut(app.active).captures_input());
        chord(&mut app, 'p');
        assert!(app.profile_picker.is_some());
        assert!(!app.tab_mut(app.active).captures_input(), "no pull form opened");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Every tab that the shell builds answers the chords when it isn't
    /// typing (Notes, Settings, Cloud, the Files tab), and a bare Space
    /// only arms the leader there.
    #[test]
    fn every_tab_answers_the_chords_at_rest() {
        let dir = crate::search::test_dir("uniform-leader-all");
        let mut app = test_app(test_services(), dir.clone());
        for i in 0..app.tabs.len() {
            if app.tab_mut(i).role() == TabRole::Editor {
                continue; // the editor's own leader: `daily_tests`
            }
            app.activate(i);
            if app.tab_mut(i).captures_input() && !app.tab_mut(i).allows_leader() {
                continue;
            }
            press(&mut app, KeyCode::Char(' '), NONE);
            assert!(app.leader.is_pending(), "{}: Space arms the leader", app.tab_mut(i).name());
            press(&mut app, KeyCode::Char('f'), NONE);
            assert!(app.search.is_some(), "{}: <leader> f", app.tab_mut(i).name());
            app.search = None;
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A tab with many `<leader>` rows of its own, so the shell's sheet
    /// pages at 80 columns.
    struct ManyRows(Arc<Mutex<Vec<String>>>);

    const MANY: &[(&str, &str)] = &[
        ("a", "alpha action here"),
        ("b", "bravo action here"),
        ("d", "delta action here"),
        ("e", "echo action here"),
        ("g", "golf action here"),
        ("h", "hotel action here"),
        ("j", "juliet action here"),
        ("k", "kilo action here"),
        ("l", "lima action here"),
        ("m", "mike action here"),
        ("n", "november action here"),
        ("o", "oscar action here"),
        ("r", "romeo action here"),
        ("t", "tango action here"),
    ];

    impl Tab for ManyRows {
        fn name(&self) -> &str {
            "Many"
        }
        fn render(&mut self, _: &mut Frame, _: Rect) {}
        fn handle_event(&mut self, e: &Event) {
            if let Event::Key(k) = e {
                self.0.lock().unwrap().push(format!("{:?}", k.code));
            }
        }
        fn leader_rows(&self) -> Vec<(&'static str, &'static str)> {
            MANY.to_vec()
        }
    }

    fn sheet_row(app: &mut App, w: u16, h: u16) -> String {
        let buf = snapshot(app, w, h);
        // The sheet is the bottom row of the tab body: above the status
        // row (the chat starts collapsed).
        (0..h)
            .rev()
            .map(|y| {
                (0..w)
                    .map(|x| buf[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
            .find(|row| row.starts_with("Space"))
            .unwrap_or_default()
    }

    /// `Right` / `Left` page a paged sheet and change nothing else;
    /// `Backspace` takes the tab group back to the leader's level, then
    /// out; on a one-page sheet `Right` is a non-chord key as before.
    #[test]
    fn the_sheet_pages_with_right_and_left_and_backspace_goes_back() {
        let dir = crate::search::test_dir("uniform-leader-pages");
        let mut app = test_app(test_services(), dir.clone());
        let seen = Arc::new(Mutex::new(Vec::new()));
        app.tabs
            .push(TabSlot::built(Box::new(ManyRows(seen.clone()))));
        app.set_active(app.tabs.len() - 1);
        app.which_key = WhichKey::new(Duration::ZERO);

        press(&mut app, KeyCode::Char(' '), NONE);
        assert!(app.which_key.visible());
        let first = sheet_row(&mut app, 80, 24);
        assert_eq!(first.chars().count(), 80);
        assert!(first.contains("... 1/"), "{first:?}");
        assert!(
            first.trim_end().ends_with("Right more  ? keys"),
            "{first:?}"
        );
        press(&mut app, KeyCode::Right, NONE);
        assert_eq!(app.which_key_page, 1);
        assert!(app.leader.is_pending() && !app.leader.tabs_pending());
        let second = sheet_row(&mut app, 80, 24);
        assert!(second.contains("... 2/"), "{second:?}");
        assert_ne!(first, second);
        press(&mut app, KeyCode::Left, NONE);
        assert_eq!(app.which_key_page, 0);
        assert_eq!(sheet_row(&mut app, 80, 24), first);
        // Every row is on some page.
        let sheet = app.which_key_sheet().unwrap();
        kludge_tab_api::check_sheet_line(&sheet, 80).unwrap();
        // A chord still acts from a later page.
        press(&mut app, KeyCode::Right, NONE);
        press(&mut app, KeyCode::Char('f'), NONE);
        assert_eq!(app.search.as_ref().map(|m| m.mode), Some(SearchMode::Files));
        app.search = None;
        assert!(seen.lock().unwrap().is_empty(), "paging reached the tab");

        // Backspace: the tab group back to the leader, the leader out.
        press(&mut app, KeyCode::Char(' '), NONE);
        press(&mut app, KeyCode::Right, NONE);
        press(&mut app, KeyCode::Char(' '), NONE);
        assert!(app.leader.tabs_pending());
        assert_eq!(app.which_key_page, 0, "a new level starts on page 1");
        press(&mut app, KeyCode::Backspace, NONE);
        assert!(app.leader.is_pending() && !app.leader.tabs_pending());
        assert!(app.which_key.visible(), "the sheet stays up, one level up");
        press(&mut app, KeyCode::Backspace, NONE);
        assert!(!app.leader.is_pending());
        assert!(!app.which_key.visible());
        assert!(seen.lock().unwrap().is_empty(), "Backspace reached the tab");

        // A one-page sheet: Right is not the pager's, so it replays the
        // leader and goes to the tab, as it always did.
        let (mut app, seen) = app_with_probe(false, false);
        app.which_key = WhichKey::new(Duration::ZERO);
        press(&mut app, KeyCode::Char(' '), NONE);
        let _ = sheet_row(&mut app, 200, 24);
        press(&mut app, KeyCode::Right, NONE);
        assert_eq!(*seen.lock().unwrap(), vec!["Char(' ')", "Right"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The shell's sheet at the leader and at the tab group, 120 columns
    /// (text snapshots).
    #[test]
    fn the_shell_sheet_snapshots() {
        let (mut app, _) = app_with_probe(false, false);
        app.which_key = WhichKey::new(Duration::ZERO);
        press(&mut app, KeyCode::Char(' '), NONE);
        let top = sheet_row(&mut app, 120, 24);
        press(&mut app, KeyCode::Right, NONE);
        let top2 = sheet_row(&mut app, 120, 24);
        press(&mut app, KeyCode::Char(' '), NONE);
        let group = sheet_row(&mut app, 120, 24);
        println!("{top}\n{top2}\n{group}");
        assert_eq!(top.trim_end(), TOP_120);
        assert_eq!(top2.trim_end(), TOP2_120);
        assert_eq!(group.trim_end(), GROUP_120);
    }

    const TOP2_120: &str = "Space  p profile picker  s cycle terminal  Space +tab                                        ... 2/2  Right more  ? keys";

    /// The leader's level is 137 columns whole, so at 120 it pages.
    const TOP_120: &str = "Space  / search text  1-9 jump to tab  c cycle chat  f search files  i focus chat            ... 1/2  Right more  ? keys";
    const GROUP_120: &str = "Space Space  tab  c cloud  e editor  f files  g git  h http  n notes  q quit  s settings  Space sessions         F1 keys";
}

/// `q` asks before it quits: a one-line confirm over the bottom row of
/// the tab; `y` / a second `q` quits, anything else stays and is dropped.
#[cfg(test)]
mod quit_confirm_tests {
    use super::test_support::*;
    use super::*;

    const NONE: KeyModifiers = KeyModifiers::NONE;

    /// A tab that doesn't capture input and records every key it gets -
    /// a `j` it sees is a cursor that moved.
    struct Probe {
        seen: Arc<Mutex<Vec<String>>>,
    }

    impl Tab for Probe {
        fn name(&self) -> &str {
            "Probe"
        }
        fn render(&mut self, _: &mut Frame, _: Rect) {}
        fn handle_event(&mut self, e: &Event) {
            if let Event::Key(k) = e {
                self.seen.lock().unwrap().push(format!("{:?}", k.code));
            }
        }
    }

    fn app_over(config: Config) -> (App, Arc<Mutex<Vec<String>>>) {
        let dir = crate::search::test_dir("quit-confirm");
        let mut app = test_app(test_services_with(config), dir);
        let seen = Arc::new(Mutex::new(Vec::new()));
        app.tabs.push(TabSlot::built(Box::new(Probe { seen: seen.clone() })));
        app.set_active(app.tabs.len() - 1);
        (app, seen)
    }

    fn probe_app() -> (App, Arc<Mutex<Vec<String>>>) {
        app_over(Config::default())
    }

    fn text(app: &mut App) -> String {
        let buf = snapshot(app, 100, 20);
        (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol().to_string())
                    .collect::<String>()
                    + "\n"
            })
            .collect()
    }

    #[test]
    fn q_then_y_quits() {
        let (mut app, seen) = probe_app();
        press(&mut app, KeyCode::Char('q'), NONE);
        assert!(!app.quit, "the first q only asks");
        assert!(app.quit_confirm);
        press(&mut app, KeyCode::Char('y'), NONE);
        assert!(app.quit);
        assert!(seen.lock().unwrap().is_empty(), "no key reaches the tab");
    }

    #[test]
    fn q_then_q_quits() {
        let (mut app, seen) = probe_app();
        press(&mut app, KeyCode::Char('q'), NONE);
        press(&mut app, KeyCode::Char('q'), NONE);
        assert!(app.quit);
        assert!(seen.lock().unwrap().is_empty());
    }

    #[test]
    fn q_then_j_cancels_and_the_j_goes_nowhere() {
        let (mut app, seen) = probe_app();
        press(&mut app, KeyCode::Char('q'), NONE);
        press(&mut app, KeyCode::Char('j'), NONE);
        assert!(!app.quit && !app.quit_confirm, "any other key stays");
        // The cancelling j must not move the cursor.
        assert!(seen.lock().unwrap().is_empty(), "the j reached the tab");
        // One-shot: the next j is the tab's again.
        press(&mut app, KeyCode::Char('j'), NONE);
        assert_eq!(*seen.lock().unwrap(), vec!["Char('j')"]);
    }

    #[test]
    fn esc_and_shifted_q_cancel() {
        let (mut app, seen) = probe_app();
        press(&mut app, KeyCode::Esc, NONE);
        press(&mut app, KeyCode::Char('q'), NONE);
        press(&mut app, KeyCode::Esc, NONE);
        assert!(!app.quit && !app.quit_confirm);
        press(&mut app, KeyCode::Char('q'), NONE);
        press(&mut app, KeyCode::Char('Q'), KeyModifiers::SHIFT);
        assert!(!app.quit && !app.quit_confirm, "Q is not a yes");
        // A bare `Q` is still the tab's (Cloud's query form).
        press(&mut app, KeyCode::Char('Q'), KeyModifiers::SHIFT);
        assert!(!app.quit_confirm);
        assert_eq!(*seen.lock().unwrap(), vec!["Esc", "Char('Q')"]);
    }

    #[test]
    fn a_paste_cancels_and_goes_nowhere() {
        let (mut app, seen) = probe_app();
        press(&mut app, KeyCode::Char('q'), NONE);
        app.handle_event(&Event::Paste("y".into()));
        assert!(!app.quit && !app.quit_confirm);
        assert!(seen.lock().unwrap().is_empty());
    }

    #[test]
    fn the_keymap_quit_action_asks_too() {
        let (mut app, _) = probe_app();
        app.dispatch_action(Action::Quit);
        assert!(app.quit_confirm && !app.quit);
        press(&mut app, KeyCode::Char('y'), NONE);
        assert!(app.quit);
    }

    #[test]
    fn confirm_quit_false_quits_at_once() {
        let mut config = Config::default();
        config.ui.confirm_quit = false;
        let (mut app, _) = app_over(config);
        press(&mut app, KeyCode::Char('q'), NONE);
        assert!(app.quit, "no confirm: q quits");
        assert!(!app.quit_confirm);
    }

    #[test]
    fn the_wording_says_end_session_under_the_daemon_and_quit_standalone() {
        let (mut app, _) = probe_app();
        assert!(!text(&mut app).contains("end this session?"), "nothing until q");
        press(&mut app, KeyCode::Char('q'), NONE);
        let t = text(&mut app);
        // The tab's bottom row: the window's last row is the status row.
        let bottom = t.lines().rev().nth(1).unwrap();
        assert!(
            bottom.contains("end this session? y / q to end it, Esc or any other key to stay"),
            "the confirm is on the tab's bottom row:\n{t}"
        );
        press(&mut app, KeyCode::Esc, NONE);
        assert!(!text(&mut app).contains("end this session?"));

        app.set_standalone(true);
        press(&mut app, KeyCode::Char('q'), NONE);
        let t = text(&mut app);
        assert!(
            t.lines()
                .rev()
                .nth(1)
                .unwrap()
                .contains("quit kludge? y / q to quit, Esc or any other key to stay"),
            "{t}"
        );
        assert!(!t.contains("end this session"));
    }

    /// `quit_prompt`'s names: none, one, a few, more than `QUIT_NAMES`.
    #[test]
    fn the_prompt_names_the_unsaved_buffers() {
        let names = |n: &[&str]| n.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            quit_prompt(false, &[]),
            "end this session? y / q to end it, Esc or any other key to stay"
        );
        assert_eq!(
            quit_prompt(false, &names(&["main.rs"])),
            "end this session? 1 unsaved buffer (main.rs) - y / q to end it, Esc or any other key to stay"
        );
        assert_eq!(
            quit_prompt(true, &names(&["main.rs", "lib.rs"])),
            "quit kludge? 2 unsaved buffers (main.rs, lib.rs) - y / q to quit, Esc or any other key to stay"
        );
        assert_eq!(
            quit_prompt(false, &names(&["a", "b", "c", "d", "e"])),
            "end this session? 5 unsaved buffers (a, b, c, +2 more) - y / q to end it, Esc or any other key to stay"
        );
    }

    struct NoTty;

    impl Frontend for NoTty {
        fn draw(&mut self, _: &mut App) -> std::io::Result<()> {
            Ok(())
        }
        fn next_event(&mut self, _: Duration) -> std::io::Result<Option<Event>> {
            Ok(None)
        }
        fn run_op(&mut self, _: ClientOp) -> std::io::Result<crate::frontend::OpOutcome> {
            Ok(Default::default())
        }
    }

    /// The confirm's row, rendered 160 wide (the tab's bottom row: the
    /// window's last row is the status row).
    fn confirm_row(app: &mut App) -> String {
        let buf = snapshot(app, 160, 20);
        let y = buf.area.height - 2;
        (0..buf.area.width)
            .map(|x| buf[(x, y)].symbol().to_string())
            .collect()
    }

    /// `<leader> <leader> q` arms the same confirm as `q`: from a tab that
    /// does not capture input (the shell's leader), and from inside an
    /// editor buffer (the editor's leader posts `TabAction::RequestQuit`).
    /// The confirm names the session's unsaved editor buffers.
    #[test]
    fn leader_leader_q_asks_like_q_and_names_the_unsaved_buffers() {
        let (mut app, seen) = probe_app();
        press(&mut app, KeyCode::Char(' '), NONE);
        press(&mut app, KeyCode::Char(' '), NONE);
        press(&mut app, KeyCode::Char('q'), NONE);
        assert!(app.quit_confirm && !app.quit, "the chord asks");
        assert!(confirm_row(&mut app).contains("end this session? y / q to end it"));
        press(&mut app, KeyCode::Char('y'), NONE);
        assert!(app.quit);
        assert!(seen.lock().unwrap().is_empty(), "no key reached the tab");

        // An editor buffer with two dirty files: the chord from inside it.
        let dir = std::fs::canonicalize(crate::search::test_dir("quit-dirty")).unwrap();
        let files: Vec<_> = ["main.rs", "lib.rs"].iter().map(|n| dir.join(n)).collect();
        for f in &files {
            std::fs::write(f, "fn x() {}\n").unwrap();
        }
        let mut app = test_app(test_services(), dir.clone());
        let ed = app.roles[&TabRole::Editor];
        app.set_active(ed);
        for f in &files {
            app.tab_mut(ed).open_path(f);
            for c in "Ax".chars() {
                press(&mut app, KeyCode::Char(c), NONE);
            }
            press(&mut app, KeyCode::Esc, NONE);
        }
        while app.perform_pending_actions(&mut NoTty).unwrap() {}
        assert!(app.tab_mut(ed).captures_input(), "the editor owns the keys");
        press(&mut app, KeyCode::Char(' '), NONE);
        press(&mut app, KeyCode::Char(' '), NONE);
        press(&mut app, KeyCode::Char('q'), NONE);
        assert!(!app.quit_confirm, "the editor's chord is an action");
        while app.perform_pending_actions(&mut NoTty).unwrap() {}
        assert!(app.quit_confirm && !app.quit);
        let row = confirm_row(&mut app);
        assert!(
            row.contains(
                "end this session? 2 unsaved buffers (main.rs, lib.rs) - y / q to end it, Esc or any other key to stay"
            ),
            "{row}"
        );
        press(&mut app, KeyCode::Esc, NONE);
        assert!(!app.quit && !app.quit_confirm, "Esc stays");
        // The bare `q` (here from a tab that does not capture) names them too.
        app.set_active(app.roles[&TabRole::Explorer]);
        press(&mut app, KeyCode::Char('q'), NONE);
        assert!(confirm_row(&mut app).contains("2 unsaved buffers (main.rs, lib.rs)"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What quitting does to an unsaved buffer (unchanged by the quit
    /// chord): nothing is written; the session ends, and the file's
    /// unsaved text stays in the server's shared document store, so the
    /// next session that opens the path gets it back, still unsaved.
    #[test]
    fn quitting_saves_nothing_and_the_server_keeps_the_unsaved_text() {
        let dir = std::fs::canonicalize(crate::search::test_dir("quit-keeps")).unwrap();
        let file = dir.join("main.rs");
        std::fs::write(&file, "fn x() {}\n").unwrap();
        let services = test_services();
        let mut a = test_app(services.clone(), dir.clone());
        let ed = a.roles[&TabRole::Editor];
        a.set_active(ed);
        a.tab_mut(ed).open_path(&file);
        for c in "Ax".chars() {
            press(&mut a, KeyCode::Char(c), NONE);
        }
        press(&mut a, KeyCode::Esc, NONE);
        for c in "  qy".chars() {
            press(&mut a, KeyCode::Char(c), NONE);
            while a.perform_pending_actions(&mut NoTty).unwrap() {}
        }
        assert!(a.quit, "the chord, then y");
        a.checkpoint_session();
        drop(a);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "fn x() {}\n");
        let mut b = test_app(services, dir.clone());
        let ed = b.roles[&TabRole::Editor];
        b.set_active(ed);
        b.tab_mut(ed).open_path(&file);
        assert_eq!(
            b.tab_mut(ed).unsaved_buffers(),
            ["main.rs"],
            "still unsaved"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// With `[ui] confirm_quit = false` the chord quits at once, as `q`.
    #[test]
    fn leader_leader_q_without_the_confirm_quits() {
        let mut config = Config::default();
        config.ui.confirm_quit = false;
        let (mut app, _) = app_over(config);
        press(&mut app, KeyCode::Char(' '), NONE);
        press(&mut app, KeyCode::Char(' '), NONE);
        press(&mut app, KeyCode::Char('q'), NONE);
        assert!(app.quit && !app.quit_confirm);
    }

    /// The tab group's sheet lists `q  quit` next to the tab letters.
    #[test]
    fn the_tab_group_sheet_lists_quit() {
        let (mut app, _) = probe_app();
        press(&mut app, KeyCode::Char(' '), NONE);
        press(&mut app, KeyCode::Char(' '), NONE);
        let sheet = app.which_key_pending().expect("the tab group");
        assert!(
            sheet
                .entries
                .iter()
                .any(|e| e.key == "q" && e.desc == "quit"),
            "{:?}",
            sheet.entries
        );
    }

    /// Per session: one terminal's armed confirm is not another's.
    #[test]
    fn the_confirm_is_per_session() {
        let services = test_services();
        let dir = crate::search::test_dir("quit-confirm-two");
        let mut a = test_app(services.clone(), dir.clone());
        let b = test_app(services, dir);
        a.set_active(a.roles[&TabRole::Explorer]);
        press(&mut a, KeyCode::Char('q'), NONE);
        assert!(a.quit_confirm);
        assert!(!b.quit_confirm);
    }
}

/// Lazily built tabs and the tab group (`<leader> <leader> <letter>`):
/// a session builds only the tab it starts on, every route builds on
/// demand, the per-loop hooks see built tabs only, a tab built late
/// learns the current config and profile; the bottom status row; the
/// keymap's `tab.<name>`.
#[cfg(test)]
mod lazy_tab_tests {
    use super::test_support::*;
    use super::*;

    const NONE: KeyModifiers = KeyModifiers::NONE;

    struct NoTty;

    impl Frontend for NoTty {
        fn draw(&mut self, _: &mut App) -> std::io::Result<()> {
            Ok(())
        }
        fn next_event(&mut self, _: Duration) -> std::io::Result<Option<Event>> {
            Ok(None)
        }
        fn run_op(&mut self, _: ClientOp) -> std::io::Result<crate::frontend::OpOutcome> {
            Ok(Default::default())
        }
    }

    /// What a probe tab was told, in order.
    type Log = Arc<Mutex<Vec<String>>>;

    /// Records the hooks the shell calls on it.
    struct Probe {
        log: Log,
        captures: bool,
        allows: bool,
    }

    impl Tab for Probe {
        fn name(&self) -> &str {
            "Probe"
        }
        fn render(&mut self, _: &mut Frame, _: Rect) {}
        fn handle_event(&mut self, _: &Event) {}
        fn captures_input(&self) -> bool {
            self.captures
        }
        fn allows_leader(&self) -> bool {
            self.allows
        }
        fn config_changed(&mut self, c: &Arc<Config>) {
            self.log.lock().unwrap().push(format!("config:{}", c.editor.tab_width));
        }
        fn profile_changed(&mut self, name: &str) {
            self.log.lock().unwrap().push(format!("profile:{name}"));
        }
        fn checkpoint(&mut self) {
            self.log.lock().unwrap().push("checkpoint".into());
        }
        fn poll(&mut self) -> bool {
            self.log.lock().unwrap().push("poll".into());
            false
        }
    }

    /// A lazy probe slot: its constructor logs `built` with the config
    /// it was handed.
    fn probe_slot(log: &Log) -> TabSlot {
        let log = log.clone();
        TabSlot::lazy(
            TabSpec {
                key: "probe",
                name: "Probe",
                role: TabRole::Other,
            },
            Box::new(move |_: &Services, _: &SessionCtx, c: &Arc<Config>| {
                log.lock().unwrap().push(format!("built:{}", c.editor.tab_width));
                Box::new(Probe {
                    log,
                    captures: false,
                    allows: false,
                }) as Box<dyn Tab>
            }),
        )
    }

    fn built(app: &App) -> Vec<String> {
        app.built_tabs()
    }

    fn tabs2(app: &mut App) {
        press(app, KeyCode::Char(' '), NONE);
        press(app, KeyCode::Char(' '), NONE);
    }

    /// Run the action the active tab posted (the editor's chords).
    fn run_action(app: &mut App) {
        let action = app.tab_mut(app.active).take_pending_action().expect("an action");
        app.perform_action(action, &mut NoTty).unwrap();
    }

    /// `kl <tab>` / `kludge --tab <tab>`: every letter and key the CLI
    /// resolves names a tab this build registers (`tab_in_build` agrees
    /// with `tab_slots`), and `OpenTab` with the key - what the client
    /// sends - builds that lazy tab and brings it forward.
    #[test]
    fn kl_tab_args_open_their_tab() {
        let dir = crate::search::test_dir("lazy-kl-tab");
        let app = test_app(test_services(), dir.clone());
        let mut registered: Vec<&str> = app.tabs.iter().map(|s| s.key()).collect();
        registered.sort_unstable();
        let mut in_build: Vec<&str> = kludge_tab_api::TAB_LEADER_TREE
            .iter()
            .map(|(_, key)| *key)
            .filter(|key| tab_in_build(key))
            .collect();
        in_build.sort_unstable();
        assert_eq!(registered, in_build, "tab_in_build follows tab_slots");
        assert!(!tab_in_build("explorer") && !tab_in_build("db"));
        drop(app);

        for (letter, _) in kludge_tab_api::TAB_LEADER_TREE {
            let key = kludge_tab_api::tab_for_arg(letter).unwrap();
            if !tab_in_build(key) {
                continue;
            }
            let mut app = test_app(test_services(), dir.clone());
            app.activate_named(key);
            assert_eq!(app.tabs[app.active].key(), key, "kl {letter}");
            assert!(app.tabs[app.active].is_built(), "kl {letter} builds {key}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Plan test 2: only the first tab is built at start; the tab group
    /// builds Git; `OpenInEditorTab` from Files builds the editor; a
    /// reattach / `OpenTab` (session restore) builds what it brings
    /// forward and nothing else.
    #[test]
    fn a_session_builds_only_what_it_visits() {
        let dir = crate::search::test_dir("lazy-start");
        let file = dir.join("a.txt");
        std::fs::write(&file, "lazy\n").unwrap();
        let mut app = test_app(test_services(), dir.clone());
        assert_eq!(built(&app), ["editor"], "the starting tab only");
        assert_eq!(app.roles.len(), 3, "roles come from the specs: {:?}", app.roles);

        tabs2(&mut app);
        press(&mut app, KeyCode::Char('g'), NONE);
        assert_eq!(app.tabs[app.active].key(), "git");
        assert_eq!(built(&app), ["editor", "git"]);

        // From Files (built by the digit), `OpenInEditorTab` routes by role.
        let files = app.roles[&TabRole::Explorer];
        press(&mut app, KeyCode::Char(char::from(b'1' + files as u8)), NONE);
        assert_eq!(app.active, files);
        assert!(app.tabs[files].is_built());
        app.perform_action(TabAction::OpenInEditorTab(file.clone()), &mut NoTty)
            .unwrap();
        assert_eq!(app.active, app.roles[&TabRole::Editor]);
        assert_eq!(app.open_buffers(), 1);

        // `kludge config edit` / a reattaching client's `OpenTab`.
        #[cfg(feature = "tab-settings")]
        {
            app.activate_named("Settings");
            assert_eq!(app.tabs[app.active].key(), "settings");
            assert!(built(&app).contains(&"settings".to_string()));
        }
        // Nothing else was built along the way.
        #[cfg(feature = "tab-http")]
        assert!(!built(&app).contains(&"http".to_string()));
        #[cfg(feature = "tab-notes")]
        assert!(!built(&app).contains(&"notes".to_string()));

        // A fresh session in another order starts on (and builds) its
        // own first tab.
        let mut config = Config::default();
        config.ui.tabs = vec!["git".into()];
        let other = test_app(test_services_with(config), dir.clone());
        assert_eq!(built(&other), ["git"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Plan test 2: `config_changed` / `profile_changed` reach a tab
    /// built after the change (at its build, with the current values);
    /// `poll`, `checkpoint`, `config_changed` and `profile_changed` never
    /// run on a tab that isn't built.
    #[test]
    fn a_late_tab_learns_the_current_config_and_profile() {
        let services = test_services();
        let mut app = test_app(services.clone(), crate::search::test_dir("lazy-late"));
        let log: Log = Arc::default();
        app.tabs.push(probe_slot(&log));
        let probe = app.tabs.len() - 1;

        // Not built: a reload, a profile switch, polls, a shed and the
        // session's checkpoint leave it alone.
        services
            .hub
            .store()
            .save(
                kludge_storage::doc::CONFIG,
                "[editor]\ntab_width = 7\n",
            )
            .unwrap();
        app.reload_config_now();
        app.set_profile("dev");
        app.poll_async();
        app.shed_caches();
        app.checkpoint_session();
        assert!(log.lock().unwrap().is_empty(), "{:?}", log.lock().unwrap());

        // Built now: the config of the reload and this session's profile.
        app.activate(probe);
        assert_eq!(*log.lock().unwrap(), ["built:7", "profile:dev"]);
        log.lock().unwrap().clear();
        app.poll_async();
        app.set_profile("local");
        app.checkpoint_session();
        assert_eq!(*log.lock().unwrap(), ["poll", "profile:local", "checkpoint"]);
    }

    /// Plan test 1: each letter of the tab group brings its tab forward
    /// from every tab at rest, from a capturing tab that allows the
    /// leader, and from the editor with a buffer open (its own leader
    /// tree posts the chord).
    #[test]
    fn each_letter_activates_its_tab_from_every_tab() {
        let dir = crate::search::test_dir("lazy-letters");
        let file = dir.join("a.txt");
        std::fs::write(&file, "letters\n").unwrap();
        let mut app = test_app(test_services(), dir.clone());
        let letters: Vec<(char, &str)> = kludge_tab_api::TAB_LEADER_TREE
            .iter()
            .filter(|(_, name)| app.tab_index(name).is_some())
            .map(|(k, name)| (k.chars().next().unwrap(), *name))
            .collect();
        assert!(letters.len() >= 3, "{letters:?}");
        for from in 0..app.tabs.len() {
            for &(c, name) in &letters {
                app.activate(from);
                let t = &app.tabs[from];
                if t.captures_input() && !t.allows_leader() {
                    continue;
                }
                tabs2(&mut app);
                press(&mut app, KeyCode::Char(c), NONE);
                assert_eq!(
                    app.tabs[app.active].key(),
                    name,
                    "<leader> <leader> {c} from {}",
                    app.tabs[from].key()
                );
            }
        }

        // The editor with a buffer open owns the leader: it posts the
        // same chord.
        let ed = app.roles[&TabRole::Editor];
        app.tab_mut(ed).open_path(&file);
        app.activate(ed);
        assert!(app.tabs[ed].captures_input() && !app.tabs[ed].allows_leader());
        for &(c, name) in &letters {
            app.activate(ed);
            tabs2(&mut app);
            press(&mut app, KeyCode::Char(c), NONE);
            if name == "editor" {
                assert!(app.tab_mut(ed).take_pending_action().is_some());
                continue;
            }
            run_action(&mut app);
            assert_eq!(app.tabs[app.active].key(), name, "editor: <leader> <leader> {c}");
        }

        // A capturing tab that allows the leader (a full-size viewer).
        app.tabs.push(TabSlot::built(Box::new(Probe {
            log: Arc::default(),
            captures: true,
            allows: true,
        })));
        let viewer = app.tabs.len() - 1;
        for &(c, name) in &letters {
            app.activate(viewer);
            tabs2(&mut app);
            press(&mut app, KeyCode::Char(c), NONE);
            assert_eq!(app.tabs[app.active].key(), name, "viewer: <leader> <leader> {c}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The tab group's sheet: the leader's first level has a `+tab` row,
    /// the second press lists the letters of the tabs this build has.
    #[test]
    fn the_second_leader_shows_the_tab_letters() {
        let mut app = test_app(test_services(), crate::search::test_dir("lazy-sheet"));
        app.set_active(app.roles[&TabRole::Explorer]);
        press(&mut app, KeyCode::Char(' '), NONE);
        let top = app.which_key_pending().expect("pending");
        assert!(top.entries.iter().any(|e| e.prefix && e.desc == "+tab"), "{top:?}");
        press(&mut app, KeyCode::Char(' '), NONE);
        let sheet = app.which_key_pending().expect("the tab group");
        assert_eq!(sheet.level, "leader/leader");
        let keys: Vec<&str> = sheet.entries.iter().map(|e| e.key.as_str()).collect();
        for k in ["e", "f", "g"] {
            assert!(keys.contains(&k), "{keys:?}");
        }
        #[cfg(not(feature = "tab-http"))]
        assert!(!keys.contains(&"h"), "no HTTP tab, no `h`: {keys:?}");
        press(&mut app, KeyCode::Esc, NONE);
        assert!(app.which_key_pending().is_none());
    }

    /// Plan test 3: no top bar - the body starts on row 0 and is one row
    /// taller than with `[ui] tab_bar = true`; the last row is the status
    /// row with the tab-group hint, `profile:<name>` and `N name`.
    #[test]
    fn the_status_row_replaces_the_tab_bar() {
        let (w, h) = (120u16, 40u16);
        let mut app = test_app(test_services(), crate::search::test_dir("lazy-status"));
        let buf = snapshot(&mut app, w, h);
        let row = |buf: &ratatui::buffer::Buffer, y: u16| -> String {
            (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect()
        };
        let status = row(&buf, h - 1);
        assert!(status.contains("profile:"), "{status}");
        assert!(status.trim_end().ends_with("1 Editor"), "{status}");
        assert!(
            status.starts_with(" Space ? keys"),
            "the help hint: {status}"
        );
        assert!(
            !status.contains("Space Space"),
            "no tab-group hint: {status}"
        );
        // The empty editor's box starts on the first row now.
        assert!(row(&buf, 0).starts_with('\u{250c}'), "{}", row(&buf, 0));

        let mut config = Config::default();
        config.ui.tab_bar = true;
        let mut barred = test_app(test_services_with(config), crate::search::test_dir("lazy-bar"));
        let b = snapshot(&mut barred, w, h);
        assert!(row(&b, 0).contains(" 1 Editor "), "{}", row(&b, 0));
        assert!(row(&b, 1).starts_with('\u{250c}'), "{}", row(&b, 1));
        assert!(!row(&b, h - 1).contains("profile:"), "no status row with the bar");

        // The which-key sheet and the `?` modal carry the tab + profile.
        app.open_help();
        assert_eq!(app.help.as_ref().unwrap().context, "Editor | profile:local");
    }

    /// The pure status-row text.
    #[test]
    fn status_row_text_names_the_profile_and_the_tab() {
        let (left, profile, tab) = status_row_text(' ', "profile:dev", 2, "Git");
        // No tab-group hint any more: just the help chord.
        assert_eq!(left, " Space ? keys");
        assert!(!left.contains("tabs"), "{left}");
        assert_eq!(profile, " profile:dev ");
        assert_eq!(tab, " 2 Git ");
        assert_eq!(shell_rows(Rect::new(0, 0, 10, 1), false), (None, Rect::new(0, 0, 10, 1), None));
        let (bar, main, status) = shell_rows(Rect::new(0, 0, 10, 5), false);
        assert_eq!((bar, main, status), (None, Rect::new(0, 0, 10, 4), Some(Rect::new(0, 4, 10, 1))));
        let (bar, main, status) = shell_rows(Rect::new(0, 0, 10, 5), true);
        assert_eq!((bar, main, status), (Some(Rect::new(0, 0, 10, 1)), Rect::new(0, 1, 10, 4), None));
    }

    /// The keymap's `tab.<name>`: a `ctrl+g = tab.git` user binding brings
    /// Git forward from inside an editor buffer (a Ctrl user global fires
    /// before the capturing tab), building it.
    #[test]
    fn a_ctrl_user_binding_activates_git_from_an_editor_buffer() {
        let dir = crate::search::test_dir("lazy-keymap");
        let file = dir.join("a.txt");
        std::fs::write(&file, "keymap\n").unwrap();
        let services = test_services();
        services
            .hub
            .store()
            .save(
                kludge_storage::doc::KEYMAPS,
                "[global]\n\"ctrl+g\" = \"tab.git\"\n",
            )
            .unwrap();
        services.reload_config();
        let mut app = test_app(services, dir.clone());
        let ed = app.roles[&TabRole::Editor];
        app.tab_mut(ed).open_path(&file);
        app.activate(ed);
        assert!(app.tabs[ed].captures_input());
        assert!(!app.tabs[app.roles[&TabRole::Git]].is_built());
        press(&mut app, KeyCode::Char('g'), KeyModifiers::CONTROL);
        assert_eq!(app.tabs[app.active].key(), "git");
        assert!(app.tabs[app.active].is_built());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A fresh store (no `keymaps` row) runs the built-in document, whose
    /// Ctrl tab jumps are active; a store that already has a document
    /// keeps it word for word, without them.
    #[test]
    fn the_default_keymaps_jump_tabs_and_an_existing_document_is_untouched() {
        let fresh = test_services();
        assert_eq!(
            fresh.hub.store().load(kludge_storage::doc::KEYMAPS).unwrap(),
            None,
            "defaults are never written as rows"
        );
        let ctrl = |c: char| crossterm::event::KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
        let km = fresh.hub.keymap();
        for (c, name) in [
            ('e', "editor"),
            ('g', "git"),
            ('h', "http"),
            ('l', "cloud"),
            ('n', "notes"),
            ('t', "settings"),
            ('y', "files"),
        ] {
            assert_eq!(km.lookup_global(&ctrl(c)), Some(Action::GoTab(name)), "ctrl+{c}");
        }
        let mut app = test_app(fresh, crate::search::test_dir("lazy-default-km"));
        press(&mut app, KeyCode::Char('y'), KeyModifiers::CONTROL);
        assert_eq!(app.tabs[app.active].key(), "files");

        let old = test_services();
        let text = "# mine\n[global]\n\"F2\" = \"chat.focus\"\n";
        old.hub.store().save(kludge_storage::doc::KEYMAPS, text).unwrap();
        old.reload_config();
        assert_eq!(old.hub.store().load(kludge_storage::doc::KEYMAPS).unwrap().as_deref(), Some(text));
        assert_eq!(old.hub.keymap().lookup_global(&ctrl('g')), None);
    }
}

/// Plan test 2: `!ship --commit` / `--pr` post `TabAction::ShipPipeline`
/// on the view (no git under the chat lock); the session loop hands it
/// to the Git tab, which comes forward with its pipeline view.
#[cfg(test)]
mod ship_action_tests {
    use super::test_support::*;
    use super::*;

    fn run(app: &mut App, cmd: &str) {
        app.chat
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .run_command_external(cmd, &mut app.chat_view);
    }

    #[test]
    fn ship_commit_and_pr_post_the_pipeline_action() {
        let dir = crate::search::test_dir("ship-action");
        let init = std::process::Command::new("git")
            .args(["init", "-q", "-b", "main"])
            .current_dir(&dir)
            .output()
            .is_ok_and(|o| o.status.success());
        if !init {
            return;
        }
        let mut app = test_app(test_services(), dir.clone());
        run(&mut app, "ship --commit");
        match app.chat_view.take_tab_action() {
            Some(TabAction::ShipPipeline {
                files,
                through,
                run,
            }) => {
                assert!(files.is_empty(), "no paths: the modified files");
                assert_eq!(through, kludge_tab_api::ShipThrough::Commit);
                assert!(run);
            }
            _ => panic!("!ship --commit posts ShipPipeline"),
        }
        run(&mut app, "ship --pr src/a.rs");
        match app.chat_view.take_tab_action() {
            Some(TabAction::ShipPipeline { files, through, .. }) => {
                assert_eq!(
                    files,
                    vec![dir.join("src/a.rs")],
                    "paths resolve at the cwd"
                );
                assert_eq!(through, kludge_tab_api::ShipThrough::Pr);
            }
            _ => panic!("!ship --pr posts ShipPipeline"),
        }
        run(&mut app, "ship --commit --staged");
        assert!(
            app.chat_view.take_tab_action().is_none(),
            "other ranges are refused"
        );

        // The session loop routes it: the Git tab, its pipeline in front.
        run(&mut app, "ship --commit");
        app.poll_async();
        assert_eq!(app.tab_mut(app.active).name(), "Git");
        let buf = snapshot(&mut app, 120, 40);
        let screen: String = (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
                    + "\n"
            })
            .collect();
        assert!(screen.contains(" ship: "), "{screen}");
        assert!(app.tab_mut(app.active).captures_input());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod session_switch_tests {
    //! The session switcher's shell routes (`<leader> <leader> <leader>`,
    //! the palette, `session.switch`), its standalone list, the help rows
    //! and the update notice. The server side is `server::tests::the_
    //! switcher_moves_the_client_and_starts_and_ends_sessions`.
    use super::test_support::*;
    use super::*;

    const NONE: KeyModifiers = KeyModifiers::NONE;

    struct NoServer;

    impl Frontend for NoServer {
        fn draw(&mut self, _: &mut App) -> std::io::Result<()> {
            Ok(())
        }
        fn next_event(&mut self, _: Duration) -> std::io::Result<Option<Event>> {
            Ok(None)
        }
        fn run_op(&mut self, _: ClientOp) -> std::io::Result<crate::frontend::OpOutcome> {
            Ok(Default::default())
        }
    }

    fn text(app: &mut App) -> String {
        let buf = snapshot(app, 120, 40);
        (0..buf.area.height)
            .map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect::<String>() + "\n")
            .collect()
    }

    fn files_app(tag: &str) -> (App, std::path::PathBuf) {
        let dir = crate::search::test_dir(tag);
        let mut app = test_app(test_services(), dir.clone());
        let files = app.roles[&TabRole::Explorer];
        app.set_active(files);
        (app, dir)
    }

    /// `<leader> <leader>` lists `Space sessions` beside the tab letters;
    /// a third leader opens the switcher; with no server it is this one
    /// session and `n` / `d` say they need the daemon; `Esc` closes.
    #[test]
    fn the_third_leader_opens_the_switcher() {
        let (mut app, dir) = files_app("switch-leader");
        press(&mut app, KeyCode::Char(' '), NONE);
        press(&mut app, KeyCode::Char(' '), NONE);
        let sheet = app.which_key_pending().expect("the tab group's sheet");
        let row = sheet.entries.iter().find(|e| e.key == "Space").expect("the third leader's row");
        assert_eq!(row.desc, "sessions");
        press(&mut app, KeyCode::Char(' '), NONE);
        assert!(app.session_switch.is_some(), "a third leader opens the switcher");
        assert!(!app.leader.is_pending());
        app.service_session_switch(&mut NoServer);
        let t = text(&mut app);
        assert!(t.contains("standalone: no server") && t.contains("attached") && t.contains("this"), "{t}");
        // It owns every key: `q` does not quit, `j` stays here.
        press(&mut app, KeyCode::Char('n'), NONE);
        assert!(matches!(app.session_op, Some(crate::frontend::SessionOp::New { .. })));
        app.service_session_switch(&mut NoServer);
        let sw = app.session_switch.as_ref().expect("still open");
        assert_eq!(sw.note.as_ref().unwrap().0, crate::frontend::NEEDS_DAEMON);
        press(&mut app, KeyCode::Char('d'), NONE);
        assert!(app.session_switch.as_ref().unwrap().note.as_ref().unwrap().0.contains("q ends it"));
        press(&mut app, KeyCode::Enter, NONE);
        assert!(app.session_switch.is_none(), "Enter on this session closes");
        press(&mut app, KeyCode::Char(' '), NONE);
        press(&mut app, KeyCode::Char(' '), NONE);
        press(&mut app, KeyCode::Char(' '), NONE);
        press(&mut app, KeyCode::Esc, NONE);
        assert!(app.session_switch.is_none() && !app.quit);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The palette's "Switch session..." and the `session.switch` keymap
    /// action open it; `TabAction::OpenSessionSwitcher` too.
    #[test]
    fn the_palette_and_the_keymap_open_it() {
        let (mut app, dir) = files_app("switch-palette");
        press(&mut app, KeyCode::F(4), NONE);
        for c in "switch session".chars() {
            press(&mut app, KeyCode::Char(c), NONE);
        }
        press(&mut app, KeyCode::Enter, NONE);
        assert!(app.session_switch.is_some(), "palette");
        app.session_switch = None;
        let (map, warn) = crate::keymaps::KeyMap::parse("[global]\n\"F12\" = \"session.switch\"\n");
        assert!(warn.is_empty(), "{warn:?}");
        app.keymap = map;
        press(&mut app, KeyCode::F(12), NONE);
        assert!(app.session_switch.is_some(), "keymap");
        app.session_switch = None;
        app.perform_action(TabAction::OpenSessionSwitcher, &mut NoServer).unwrap();
        assert!(app.session_switch.is_some(), "tab action");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The update notice takes the status row's hint until "Dismiss update
    /// notice" (palette) hides it.
    #[test]
    fn the_update_notice_shows_until_dismissed() {
        let (mut app, dir) = files_app("update-notice");
        assert!(!text(&mut app).contains("available:"));
        app.services.update.set_newer((99, 1, 0));
        let t = text(&mut app);
        assert!(
            t.contains("v99.1.0 available: git fetch --tags && git checkout v99.1.0"),
            "{t}"
        );
        press(&mut app, KeyCode::F(4), NONE);
        for c in "dismiss update".chars() {
            press(&mut app, KeyCode::Char(c), NONE);
        }
        press(&mut app, KeyCode::Enter, NONE);
        let t = text(&mut app);
        assert!(
            !t.contains("available:") && t.contains(" Space ? keys"),
            "{t}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// K2: the index's upgrade line takes the update notice's slot when
    /// there is no update notice; the update notice wins.
    #[test]
    fn the_index_notice_shares_the_update_slot() {
        let (mut app, dir) = files_app("index-notice");
        app.poll_async();
        assert!(!text(&mut app).contains("index:"));
        app.services
            .index_upgrade
            .set_waiting("embeddings off".into());
        assert!(app.poll_async(), "a new notice repaints");
        let t = text(&mut app);
        assert!(t.contains("index: upgrade waiting - embeddings off"), "{t}");
        app.services.update.set_newer((99, 2, 0));
        let t = text(&mut app);
        assert!(
            t.contains("v99.2.0 available:") && !t.contains("index:"),
            "{t}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The `?` modal's global sections list the new chord and the
    /// switcher's keys (`help_lists_every_new_key`, shell half).
    #[test]
    fn help_lists_every_new_key() {
        let all: Vec<(String, String)> = global_help_sections()
            .iter()
            .flat_map(|s| {
                s.bindings
                    .iter()
                    .map(|(k, d)| (format!("{}: {k}", s.title), d.to_string()))
                    .collect::<Vec<_>>()
            })
            .collect();
        for want in [
            "Global: <leader> <leader> <leader>",
            "Session switcher: Enter",
            "Session switcher: n",
            "Session switcher: d",
            "Session switcher: R",
            "Session switcher: Esc / q",
        ] {
            assert!(all.iter().any(|(k, _)| k == want), "missing {want}");
        }
    }
}

/// Every built tab keeps polling while another is in front, and the
/// actions it posts reach the session: a debugger stop in the editor
/// brings it forward from the HTTP tab (owner report 2026-10-11, plan
/// `debug-stop-brings-editor-forward.md`).
#[cfg(test)]
mod debug_flow_tests {
    use super::test_support::*;
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[cfg(feature = "tab-http")]
    const NONE: KeyModifiers = KeyModifiers::NONE;

    struct NoTty;

    impl Frontend for NoTty {
        fn draw(&mut self, _: &mut App) -> std::io::Result<()> {
            Ok(())
        }
        fn next_event(&mut self, _: Duration) -> std::io::Result<Option<Event>> {
            Ok(None)
        }
        fn run_op(&mut self, _: ClientOp) -> std::io::Result<crate::frontend::OpOutcome> {
            Ok(Default::default())
        }
    }

    /// Counts its polls, answers `true` from every one, and hands the
    /// shell the action put in `post`.
    struct Probe {
        polls: Arc<AtomicUsize>,
        post: Arc<Mutex<Option<TabAction>>>,
    }

    impl Tab for Probe {
        fn name(&self) -> &str {
            "Probe"
        }
        fn render(&mut self, _: &mut Frame, _: Rect) {}
        fn handle_event(&mut self, _: &Event) {}
        fn poll(&mut self) -> bool {
            self.polls.fetch_add(1, Ordering::SeqCst);
            true
        }
        fn take_pending_action(&mut self) -> Option<TabAction> {
            self.post.lock().unwrap().take()
        }
    }

    /// Poll until `poll_async` has nothing left to report from the
    /// session's start (a child-env read, a first config sync). A hang
    /// catcher, not the assertion.
    fn settle(app: &mut App) {
        let deadline = Instant::now() + Duration::from_secs(60);
        while app.poll_async() {
            assert!(Instant::now() < deadline, "the session never settled");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// A probe tab behind the editor is polled on every `poll_async`,
    /// but its `true` does not ask for a redraw (it does in front); the
    /// action it posts from behind is performed by the loop's pickup.
    #[test]
    fn a_tab_polls_while_another_is_in_front() {
        let dir = crate::search::test_dir("bg-poll");
        let mut app = test_app(test_services(), dir.clone());
        settle(&mut app);
        let polls = Arc::new(AtomicUsize::new(0));
        let post: Arc<Mutex<Option<TabAction>>> = Arc::default();
        app.tabs.push(TabSlot::built(Box::new(Probe {
            polls: polls.clone(),
            post: post.clone(),
        })));
        let probe = app.tabs.len() - 1;
        assert_ne!(app.active, probe);

        assert!(!app.poll_async(), "a background tab's true draws nothing");
        assert!(!app.poll_async());
        assert_eq!(polls.load(Ordering::SeqCst), 2, "polled behind the editor");

        // Its action reaches the session from behind.
        *post.lock().unwrap() = Some(TabAction::ActivateTab("Probe".into()));
        assert!(app.perform_pending_actions(&mut NoTty).unwrap());
        assert_eq!(app.active, probe, "the probe brought itself forward");
        assert!(
            !app.perform_pending_actions(&mut NoTty).unwrap(),
            "one action, taken once"
        );

        // In front, its `true` is a redraw.
        assert!(app.poll_async());
        assert_eq!(polls.load(Ordering::SeqCst), 3);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The fake adapter: stdio DAP, `Content-Length:` framing, every
    /// request answered with success. `configurationDone` starts a thread
    /// that sends the `stopped` event once the test creates `<dir>/go`
    /// (the test decides when the breakpoint hits, never the clock). It
    /// writes its pid to `<dir>/pid` so the test can see it exit.
    #[cfg(feature = "tab-http")]
    const FAKE_DAP: &str = r#"
import json, os, sys, threading, time

DIR = os.path.dirname(os.path.abspath(__file__))
inp = sys.stdin.buffer
out = sys.stdout.buffer
lock = threading.Lock()
seq = [0]

def send(msg):
    with lock:
        seq[0] += 1
        msg["seq"] = seq[0]
        body = json.dumps(msg).encode()
        out.write(b"Content-Length: %d\r\n\r\n" % len(body))
        out.write(body)
        out.flush()

def respond(req, body=None):
    send({"type": "response", "request_seq": req["seq"], "success": True,
          "command": req["command"], "body": body if body is not None else {}})

def event(name, body=None):
    send({"type": "event", "event": name, "body": body if body is not None else {}})

def read():
    length = None
    while True:
        line = inp.readline()
        if not line:
            return None
        line = line.strip()
        if not line:
            break
        if line.lower().startswith(b"content-length:"):
            length = int(line.split(b":", 1)[1])
    if length is None:
        return None
    return json.loads(inp.read(length))

def stop_when_told():
    go = os.path.join(DIR, "go")
    deadline = time.time() + 60
    while not os.path.exists(go) and time.time() < deadline:
        time.sleep(0.02)
    event("stopped", {"reason": "breakpoint", "threadId": 1, "allThreadsStopped": True})

with open(os.path.join(DIR, "pid"), "w") as f:
    f.write(str(os.getpid()))

program = None
bp_line = 1
while True:
    req = read()
    if req is None:
        break
    if req.get("type") != "request":
        continue
    cmd = req.get("command")
    args = req.get("arguments") or {}
    if cmd == "initialize":
        respond(req, {})
        event("initialized")
    elif cmd == "launch":
        program = args.get("program")
        respond(req)
    elif cmd == "setBreakpoints":
        lines = args.get("lines") or [b.get("line") for b in args.get("breakpoints", [])]
        if lines:
            bp_line = lines[0]
        program = (args.get("source") or {}).get("path") or program
        respond(req, {"breakpoints": [{"verified": True, "line": l} for l in lines]})
    elif cmd == "configurationDone":
        respond(req)
        threading.Thread(target=stop_when_told, daemon=True).start()
    elif cmd == "threads":
        respond(req, {"threads": [{"id": 1, "name": "main"}]})
    elif cmd == "stackTrace":
        respond(req, {"stackFrames": [{"id": 1, "name": "main", "line": bp_line,
                                        "column": 1, "source": {"path": program}}],
                      "totalFrames": 1})
    elif cmd == "scopes":
        respond(req, {"scopes": [{"name": "Locals", "variablesReference": 1,
                                  "expensive": False}]})
    elif cmd == "variables":
        respond(req, {"variables": [{"name": "x", "value": "42", "variablesReference": 0}]})
    elif cmd in ("disconnect", "terminate"):
        respond(req)
        break
    else:
        respond(req)
"#;

    #[cfg(feature = "tab-http")]
    fn have_python() -> bool {
        std::process::Command::new("python3")
            .arg("-c")
            .arg("pass")
            .status()
            .is_ok_and(|s| s.success())
    }

    /// Isolated `Services` whose `debug` document is `debug` (saved before
    /// the hub loads, so no reload touches the process-wide overlay).
    #[cfg(feature = "tab-http")]
    fn services_with_debug(debug: &str) -> Arc<Services> {
        let rt = runtime();
        let dir = crate::search::test_dir("debug-store");
        let db =
            Arc::new(kludge_storage::SqliteStore::open(dir.join("kludge.db")).expect("sqlite"));
        let kv: Arc<dyn KvStore> = db.clone();
        let vec: Arc<dyn VectorStore> = db;
        kludge_storage::ConfigStore::new(kv.clone())
            .save(kludge_storage::doc::DEBUG, debug)
            .expect("debug document");
        Arc::new(
            Services::new(
                Arc::new(LspManager::new(rt.clone())),
                kv.clone(),
                vec,
                rt,
                ConfigHub::with_config(kv, test_support::with_draft_roles(Config::default())),
            )
            .expect("services"),
        )
    }

    #[cfg(feature = "tab-http")]
    fn screen(app: &mut App) -> String {
        let buf = snapshot(app, 160, 50);
        (0..buf.area.height)
            .map(|y| {
                let row: String = (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect();
                row.trim_end().to_string() + "\n"
            })
            .collect()
    }

    /// Poll the session (and, when `actions`, perform what its tabs post)
    /// until `done`; 60 s is a hang catcher only.
    #[cfg(feature = "tab-http")]
    fn wait_for(app: &mut App, actions: bool, what: &str, done: impl Fn(&mut App) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            app.poll_async();
            if actions {
                app.perform_pending_actions(&mut NoTty).unwrap();
            }
            if done(app) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "never saw {what}:\n{}",
                screen(app)
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// End to end against a real adapter process (a Python 3 fake DAP
    /// adapter over stdio; prints `skipped: no python3` and returns when
    /// `python3` is not on `PATH`): a breakpoint set and launched in the
    /// editor, the HTTP tab brought forward, the breakpoint hits - the
    /// Editor comes forward by itself with the stop and the variables
    /// shown; `S-F5` ends the session and the adapter process exits.
    #[cfg(feature = "tab-http")]
    #[test]
    fn a_breakpoint_hit_in_the_editor_brings_it_forward_from_the_http_tab() {
        if !have_python() {
            eprintln!("skipped: no python3");
            return;
        }
        let started = Instant::now();
        let dir = crate::search::test_dir("debug-flow");
        let program = dir.join("app.py");
        std::fs::write(&program, "x = 42\nprint(x)\n").unwrap();
        let adapter = dir.join("fake_dap.py");
        std::fs::write(&adapter, FAKE_DAP).unwrap();
        let debug = format!(
            "trace = true\ntrace_path = {trace:?}\n\n[[launch]]\nname = \"fake\"\n\
             adapter = \"fake\"\nprogram = {program:?}\nadapter_command = \"python3\"\n\
             adapter_args = [{adapter:?}]\n",
            trace = dir.join("dap.log").display().to_string(),
            program = program.display().to_string(),
            adapter = adapter.display().to_string(),
        );
        let mut app = test_app(services_with_debug(&debug), dir.clone());

        // The file in the Editor (its `IndexProject` dropped: no index
        // run in a test), a breakpoint on line 2, F5 -> the picker ->
        // Enter on `fake`.
        app.perform_action(TabAction::OpenInEditorTab(program.clone()), &mut NoTty)
            .unwrap();
        let ed = app.roles[&TabRole::Editor];
        assert_eq!(app.active, ed);
        while let Some(a) = app.tab_mut(ed).take_pending_action() {
            assert!(
                matches!(a, TabAction::IndexProject(_)),
                "only the index request"
            );
        }
        press(&mut app, KeyCode::Char('j'), NONE);
        press(&mut app, KeyCode::F(9), NONE);
        press(&mut app, KeyCode::F(5), NONE);
        press(&mut app, KeyCode::Enter, NONE);
        wait_for(&mut app, false, "debug | running", |app| {
            screen(app).contains("debug | running")
        });
        let pid: i32 = std::fs::read_to_string(dir.join("pid"))
            .expect("the adapter wrote its pid")
            .trim()
            .parse()
            .unwrap();

        // The HTTP tab in front; then the breakpoint hits.
        app.activate_named("HTTP");
        assert_eq!(app.tabs[app.active].name(), "HTTP");
        std::fs::write(dir.join("go"), "").unwrap();
        wait_for(&mut app, true, "the Editor in front", |app| {
            app.active == ed
        });
        let s = screen(&mut app);
        assert!(s.contains("stopped (Breakpoint"), "{s}");
        wait_for(&mut app, true, "x = 42", |app| {
            screen(app).contains("x = 42")
        });

        // S-F5 ends the session; the adapter process goes away.
        press(&mut app, KeyCode::F(5), KeyModifiers::SHIFT);
        wait_for(&mut app, true, "the adapter to exit", |_| {
            // SAFETY: signal 0 only checks the pid exists (ours, from
            // the adapter's own pid file); it sends nothing.
            unsafe { libc::kill(pid, 0) != 0 }
        });
        assert!(screen(&mut app).contains("debug | idle"));
        eprintln!(
            "debug flow: python adapter ran end to end in {} ms",
            started.elapsed().as_millis()
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// `F5` in the editor's empty state - a workspace restored, no buffer
/// open, the project's `.vscode/launch.json` - through the shell: the
/// picker opens with the imported rows and stays open across idle loops
/// (the owner's daily shape; the editor-level picker tests have no shell).
#[cfg(all(test, feature = "tab-http"))]
mod f5_empty_state_tests {
    use super::test_support::*;
    use super::*;
    use crossterm::event::{KeyCode, KeyModifiers};
    use std::time::Duration;

    struct NoTty;
    impl Frontend for NoTty {
        fn draw(&mut self, _: &mut App) -> std::io::Result<()> {
            Ok(())
        }
        fn next_event(&mut self, _: Duration) -> std::io::Result<Option<Event>> {
            Ok(None)
        }
        fn run_op(&mut self, _: ClientOp) -> std::io::Result<crate::frontend::OpOutcome> {
            Ok(Default::default())
        }
    }

    fn shot(app: &mut App) -> String {
        let b = snapshot(app, 160, 50);
        (0..b.area.height)
            .map(|y| {
                let row: String = (0..b.area.width).map(|x| b[(x, y)].symbol()).collect();
                row.trim_end().to_string() + "\n"
            })
            .collect()
    }

    const LAUNCH_JSON: &str = r#"{
    // Use IntelliSense to learn about possible attributes.
    "version": "0.2.0",
    "configurations": [
        {
            "name": "Python: FastAPI",
            "type": "debugpy",
            "request": "launch",
            "module": "uvicorn",
            "args": ["app.main:app", "--reload"],
            "justMyCode": false,
            "envFile": "${workspaceFolder}/.env",
            "console": "integratedTerminal",
        },
        {
            "name": "Python: Current File",
            "type": "debugpy",
            "request": "launch",
            "program": "${file}",
            "console": "integratedTerminal",
        },
    ]
}"#;

    #[test]
    fn f5_with_a_workspace_and_no_buffer_opens_the_picker_and_keeps_it() {
        let dir = crate::search::test_dir("f5-empty");
        std::fs::create_dir_all(dir.join(".vscode")).unwrap();
        std::fs::write(dir.join(".vscode/launch.json"), LAUNCH_JSON).unwrap();
        std::fs::write(
            dir.join(".vscode/settings.json"),
            r#"{ "python.defaultInterpreterPath": "${workspaceFolder}/.venv/bin/python", }"#,
        )
        .unwrap();
        let mut app = test_app(test_services(), dir.clone());
        let ed = app.roles[&TabRole::Editor];
        app.set_active(ed);
        app.tab_mut(ed)
            .as_any_mut()
            .unwrap()
            .downcast_mut::<EditorTab>()
            .unwrap()
            .restore_project(dir.clone());
        assert!(shot(&mut app).contains("no buffer open"));

        press(&mut app, KeyCode::F(5), KeyModifiers::NONE);
        let s = shot(&mut app);
        assert!(s.contains("pick a launch config"), "picker not open:\n{s}");
        assert!(s.contains("Python: FastAPI .vscode"), "{s}");
        assert!(s.contains("2 from .vscode/launch.json"), "{s}");

        // Idle loops leave it where it is.
        for _ in 0..20 {
            app.poll_async();
            app.perform_pending_actions(&mut NoTty).unwrap();
            std::thread::sleep(Duration::from_millis(10));
        }
        let s = shot(&mut app);
        assert!(s.contains("pick a launch config"), "picker closed after idle polls:\n{s}");

        // A second F5 while a launch is in flight says so instead of
        // doing nothing: pick the module entry (no `${file}` needed).
        press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        let s = shot(&mut app);
        assert!(!s.contains("pick a launch config"), "{s}");
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// The chat's `> ` input from the Editor tab with a file open: every
/// way in (`<leader> i`, `<leader> c`, `\`, a user `F2 = chat.focus`)
/// leaves the chat focused with its prompt drawn and the terminal
/// cursor on it - before a turn, after one and with the chat maximized
/// - and `Esc` hands the keys back to the editor in the mode it had.
#[cfg(test)]
mod chat_from_editor_tests {
    use super::test_support::*;
    use super::*;
    use kludge_tab_api::cursor::CursorProbe;

    const NONE: KeyModifiers = KeyModifiers::NONE;
    const W: u16 = 120;
    const H: u16 = 40;

    struct NoTty;

    impl Frontend for NoTty {
        fn draw(&mut self, _: &mut App) -> std::io::Result<()> {
            Ok(())
        }
        fn next_event(&mut self, _: Duration) -> std::io::Result<Option<Event>> {
            Ok(None)
        }
        fn run_op(&mut self, _: ClientOp) -> std::io::Result<crate::frontend::OpOutcome> {
            Ok(Default::default())
        }
    }

    /// One drawn frame: its rows and where the terminal cursor is.
    struct Shot {
        rows: Vec<String>,
        cursor: Option<(u16, u16)>,
    }

    impl Shot {
        fn dump(&self) -> String {
            self.rows.join("\n")
        }

        /// The chat's title row.
        fn chat_title(&self) -> Option<(u16, &str)> {
            self.rows
                .iter()
                .enumerate()
                .find(|(_, r)| r.contains(" chat ("))
                .map(|(y, r)| (y as u16, r.as_str()))
        }

        /// The chat's `> ` input row: below its title, just inside the
        /// left border.
        fn prompt_row(&self) -> Option<u16> {
            let (top, _) = self.chat_title()?;
            self.rows
                .iter()
                .enumerate()
                .skip(top as usize + 1)
                .find(|(_, r)| r.starts_with("\u{2502}> "))
                .map(|(y, _)| y as u16)
        }
    }

    fn shot(app: &mut App) -> Shot {
        let mut t = ratatui::Terminal::new(CursorProbe::new(W, H)).unwrap();
        t.draw(|f| app.render(f)).unwrap();
        let cursor = t.backend_mut().cursor();
        let buf = t.backend().buffer();
        let rows = (0..H)
            .map(|y| (0..W).map(|x| buf[(x, y)].symbol().to_string()).collect())
            .collect();
        Shot { rows, cursor }
    }

    /// What the session loop does between keys: the tabs' posted
    /// actions (the editor's leader chords), then the async drain.
    fn step(app: &mut App) {
        app.perform_pending_actions(&mut NoTty).unwrap();
        app.poll_async();
    }

    fn key(app: &mut App, code: KeyCode) {
        press(app, code, NONE);
        step(app);
    }

    fn typed(app: &mut App, s: &str) {
        for c in s.chars() {
            key(app, KeyCode::Char(c));
        }
    }

    fn input(app: &App) -> String {
        app.chat_view.input().to_string()
    }

    /// The Editor in front with a real file open in a buffer.
    fn editor_app(config: Config) -> (App, std::path::PathBuf) {
        let dir = crate::search::test_dir("chat-from-editor");
        let file = dir.join("a.txt");
        std::fs::write(&file, "hello\nworld\n").unwrap();
        let mut app = test_app(test_services_with(config), dir.clone());
        let idx = *app.roles.get(&TabRole::Editor).expect("editor tab");
        app.tab_mut(idx).open_path(&file);
        app.activate(idx);
        step(&mut app);
        (app, dir)
    }

    fn quiet() -> Config {
        let mut c = Config::default();
        c.agents.clear();
        c
    }

    /// The chat has the keys: titled focused, its `> ` row drawn and
    /// the terminal cursor after the typed input on that row.
    #[track_caller]
    fn assert_chat_has_keys(app: &mut App, what: &str) {
        assert!(app.chat_focused, "{what}: chat focused");
        let s = shot(app);
        let (_, title) = s
            .chat_title()
            .unwrap_or_else(|| panic!("{what}: no chat pane\n{}", s.dump()));
        assert!(title.contains("chat (focused)"), "{what}: {title}");
        let y = s
            .prompt_row()
            .unwrap_or_else(|| panic!("{what}: no `> ` row\n{}", s.dump()));
        let typed = input(app);
        assert_eq!(
            s.cursor,
            Some((1 + 2 + typed.chars().count() as u16, y)),
            "{what}: the cursor after `> {typed}`\n{}",
            s.dump()
        );
    }

    /// `Esc` hands the keys back: chat unfocused, the editor in normal
    /// mode (no terminal cursor) and its text untouched.
    #[track_caller]
    fn assert_back_in_normal_mode(app: &mut App, what: &str) {
        key(app, KeyCode::Esc);
        assert!(!app.chat_focused, "{what}: Esc unfocuses");
        let s = shot(app);
        assert_eq!(
            s.cursor,
            None,
            "{what}: the editor is in normal mode\n{}",
            s.dump()
        );
        assert!(
            s.rows.iter().any(|r| r.contains("hello")),
            "{what}\n{}",
            s.dump()
        );
        assert!(
            !s.rows
                .iter()
                .any(|r| r.contains("hiworld") || r.contains("hihello")),
            "{what}: nothing typed into the buffer\n{}",
            s.dump()
        );
    }

    #[test]
    fn leader_i_focuses_the_chat_from_an_editor_buffer() {
        let (mut app, dir) = editor_app(quiet());
        assert_eq!(app.chat_state, ChatState::Collapsed);
        typed(&mut app, " i");
        assert_chat_has_keys(&mut app, "<leader> i");
        typed(&mut app, "hi");
        assert_eq!(input(&app), "hi");
        assert_chat_has_keys(&mut app, "<leader> i, typed");
        assert_back_in_normal_mode(&mut app, "<leader> i");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn leader_c_opens_the_chat_with_the_keys_from_an_editor_buffer() {
        let (mut app, dir) = editor_app(quiet());
        assert_eq!(app.chat_state, ChatState::Collapsed);
        typed(&mut app, " c");
        assert_eq!(app.chat_state, ChatState::Normal);
        assert_chat_has_keys(&mut app, "<leader> c");
        typed(&mut app, "hi");
        assert_eq!(input(&app), "hi", "typed into the chat, not the buffer");
        assert_back_in_normal_mode(&mut app, "<leader> c");
        // Again from Normal: maximized, with the keys.
        typed(&mut app, " c");
        assert_eq!(app.chat_state, ChatState::Maximized);
        assert_chat_has_keys(&mut app, "<leader> c to maximized");
        // `Esc` gives the keys back to the editor - and the editor back
        // to the screen: the maximized chat collapses (it used to stay
        // maximized over the buffer that had the keys, until a third
        // `<leader> c`).
        key(&mut app, KeyCode::Esc);
        assert_eq!(app.chat_state, ChatState::Collapsed);
        assert!(!app.chat_focused);
        assert_back_in_normal_mode(&mut app, "Esc from the maximized chat");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// `\\` is a plain-key shell built-in like `i` / `q` / `` ` ``: a
    /// tab that is not typing gets it as the chat cycle (the editor with
    /// no buffer), an editor buffer keeps it (`<leader> c` is the chord
    /// that works there).
    #[test]
    fn backslash_opens_the_chat_where_the_tab_is_not_typing() {
        let (mut app, dir) = editor_app(quiet());
        key(&mut app, KeyCode::Char('\\'));
        assert_eq!(app.chat_state, ChatState::Collapsed, "a buffer keeps `\\`");
        assert!(!app.chat_focused);

        let dir2 = crate::search::test_dir("chat-from-empty-editor");
        let mut empty = test_app(test_services_with(quiet()), dir2.clone());
        let idx = *empty.roles.get(&TabRole::Editor).expect("editor tab");
        empty.activate(idx);
        step(&mut empty);
        assert!(!empty.tabs[idx].captures_input(), "no buffer: not typing");
        key(&mut empty, KeyCode::Char('\\'));
        assert_eq!(empty.chat_state, ChatState::Normal, "`\\` cycles the chat");
        assert_chat_has_keys(&mut empty, "\\");
        typed(&mut empty, "hi");
        assert_eq!(input(&empty), "hi");
        key(&mut empty, KeyCode::Esc);
        assert!(!empty.chat_focused);
        let _ = std::fs::remove_dir_all(dir);
        let _ = std::fs::remove_dir_all(dir2);
    }

    /// The unfocused title names the chord that reaches the input with
    /// the session's real leader - not a bare `i`, which an editor
    /// buffer takes as insert mode.
    #[test]
    fn the_unfocused_title_names_the_leader_chord() {
        let (mut app, dir) = editor_app(quiet());
        typed(&mut app, " c");
        key(&mut app, KeyCode::Esc);
        assert_eq!(app.chat_state, ChatState::Normal);
        let s = shot(&mut app);
        let (_, title) = s.chat_title().expect("chat shown");
        assert!(title.contains(" chat (Space i) | route: "), "{title}");
        assert!(!title.contains("chat (i)"), "{title}");
        let _ = std::fs::remove_dir_all(dir);

        let mut config = quiet();
        config.editor.leader = ",".into();
        let (mut app, dir) = editor_app(config);
        typed(&mut app, ",c");
        assert!(app.chat_focused, "<leader> c with a `,` leader");
        key(&mut app, KeyCode::Esc);
        let s = shot(&mut app);
        let (_, title) = s.chat_title().expect("chat shown");
        assert!(title.contains(" chat (, i) | route: "), "{title}");
        typed(&mut app, ",i");
        assert_chat_has_keys(&mut app, "<leader> i, as the title says");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_user_f2_focuses_the_chat_from_insert_mode() {
        let (mut app, dir) = editor_app(quiet());
        app.keymap = KeyMap::parse("[global]\n\"F2\" = \"chat.focus\"\n").0;
        typed(&mut app, "iab");
        let ins = shot(&mut app)
            .cursor
            .expect("insert mode places the cursor");
        key(&mut app, KeyCode::F(2));
        assert_chat_has_keys(&mut app, "F2 from insert");
        typed(&mut app, "hi");
        assert_eq!(input(&app), "hi");
        key(&mut app, KeyCode::Esc);
        assert!(!app.chat_focused);
        let s = shot(&mut app);
        assert_eq!(
            s.cursor,
            Some(ins),
            "still in insert mode, cursor where it was\n{}",
            s.dump()
        );
        typed(&mut app, "c");
        let s = shot(&mut app);
        assert!(
            s.rows.iter().any(|r| r.contains("abchello")),
            "{}",
            s.dump()
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    fn echo_config() -> Config {
        let mut c = quiet();
        c.agents.push(kludge_config::AgentConfig {
            name: "echo-a".into(),
            kind: "echo".into(),
            ..Default::default()
        });
        c
    }

    /// Send `text` from the focused chat and pump until the echo agent's
    /// answer is in the transcript and nothing is in flight.
    fn send_and_finish(app: &mut App, text: &str) {
        typed(app, text);
        key(app, KeyCode::Enter);
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            step(app);
            let done = {
                let chat = app.chat.lock().unwrap_or_else(|e| e.into_inner());
                chat.in_flight_agents().is_empty()
                    && !app.chat_view.has_pending_work()
                    && chat.transcript_contains(text)
                    && chat.transcript_len() >= 2
            };
            if done {
                break;
            }
            assert!(Instant::now() < deadline, "the echo turn never finished");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn a_turn_keeps_the_prompt(maximize: bool) {
        let (mut app, dir) = editor_app(echo_config());
        typed(&mut app, " i");
        if maximize {
            app.chat_state = ChatState::Maximized;
        }
        assert_chat_has_keys(&mut app, "before the turn");
        send_and_finish(&mut app, "ping-1");
        assert_eq!(input(&app), "", "the sent line is cleared");
        let s = shot(&mut app);
        assert!(
            s.rows.iter().any(|r| r.contains("you said: ping-1")),
            "the echo's answer on screen\n{}",
            s.dump()
        );
        assert_chat_has_keys(&mut app, "after the turn");
        typed(&mut app, "x");
        assert_eq!(input(&app), "x", "the next key is the chat's");
        assert_chat_has_keys(&mut app, "typing after the turn");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_finished_turn_keeps_the_prompt_and_the_keys() {
        a_turn_keeps_the_prompt(false);
    }

    #[test]
    fn a_finished_turn_keeps_the_prompt_maximized() {
        a_turn_keeps_the_prompt(true);
    }
}
#[cfg(test)]
#[path = "app_comment_tests.rs"]
mod editor_comment_tests;
#[cfg(test)]
#[path = "app_goto_tests.rs"]
mod editor_goto_tests;
#[cfg(test)]
#[path = "app_escape_tests.rs"]
mod escape_tests;


/// The Git tab's Status keys through the shell, the way a terminal
/// sends them (`+` plain and with SHIFT, `U` with SHIFT): on a fixture
/// repo with two modified tracked files and an untracked one, each key's
/// effect on disk and on screen. Every op that writes the index waits
/// for the tab to settle first (a refresh's `git status` takes
/// `index.lock`). Skipped without `git`.
#[cfg(test)]
mod git_status_key_tests {
    use super::test_support::*;
    use super::*;
    use std::path::{Path, PathBuf};

    const NONE: KeyModifiers = KeyModifiers::NONE;
    const SHIFT: KeyModifiers = KeyModifiers::SHIFT;

    fn git(dir: &Path, args: &[&str]) -> Option<String> {
        let out = std::process::Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// `a.txt` and `b.txt` committed then modified, `c.txt` untracked;
    /// `None` (with a note) without `git`.
    fn fixture(tag: &str) -> Option<PathBuf> {
        let dir = crate::search::test_dir(tag);
        if git(&dir, &["init", "-q", "-b", "main"]).is_none() {
            eprintln!("skipped: no git");
            return None;
        }
        // The tab's own commits (an amend) read the repo's config: a HOME
        // with no git identity (a scratch one, 8.10.0) must not fail them.
        for (k, v) in [
            ("user.name", "t"),
            ("user.email", "t@t"),
            ("commit.gpgsign", "false"),
        ] {
            git(&dir, &["config", k, v])?;
        }
        std::fs::write(dir.join("a.txt"), "a\n").unwrap();
        std::fs::write(dir.join("b.txt"), "b\n").unwrap();
        git(&dir, &["add", "."])?;
        git(&dir, &["commit", "-q", "-m", "init"])?;
        std::fs::write(dir.join("a.txt"), "a changed\n").unwrap();
        std::fs::write(dir.join("b.txt"), "b changed\n").unwrap();
        std::fs::write(dir.join("c.txt"), "c\n").unwrap();
        Some(dir)
    }

    fn git_tab(app: &mut App) -> &mut GitTab {
        let i = app.roles[&TabRole::Git];
        app.tab_mut(i)
            .as_any_mut()
            .and_then(|a| a.downcast_mut::<GitTab>())
            .expect("the Git tab")
    }

    /// Tick the way `App::run` does until the Git tab has nothing in
    /// flight. 60 s is a hang-catcher, not the assertion.
    fn settle(app: &mut App) {
        let end = Instant::now() + Duration::from_secs(60);
        loop {
            app.poll_async();
            if git_tab(app).settled() {
                return;
            }
            assert!(Instant::now() < end, "the Git tab never settled");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn staged(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = git(dir, &["diff", "--cached", "--name-only"])
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect();
        v.sort();
        v
    }

    fn screen(app: &mut App) -> String {
        let buf = snapshot(app, 160, 50);
        (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
                    + "\n"
            })
            .collect()
    }

    fn on_git(tag: &str) -> Option<(App, PathBuf)> {
        let dir = fixture(tag)?;
        let mut app = test_app(test_services(), dir.clone());
        app.set_active(app.roles[&TabRole::Git]);
        settle(&mut app);
        Some((app, dir))
    }

    const ALL: [&str; 3] = ["a.txt", "b.txt", "c.txt"];

    #[test]
    fn plus_stages_all_and_u_unstages_all_through_the_shell() {
        let Some((mut app, dir)) = on_git("git-plus") else {
            return;
        };
        let s = screen(&mut app);
        assert!(s.contains("staged 0 | unstaged 2 | untracked 1"), "{s}");

        press(&mut app, KeyCode::Char('+'), NONE);
        settle(&mut app);
        assert_eq!(staged(&dir), ALL, "plain +");
        let s = screen(&mut app);
        assert!(s.contains("staged 3 | unstaged 0 | untracked 0"), "{s}");
        assert!(s.contains("staged all (3 files)"), "{s}");

        press(&mut app, KeyCode::Char('U'), SHIFT);
        settle(&mut app);
        assert!(staged(&dir).is_empty(), "U");
        let s = screen(&mut app);
        assert!(s.contains("staged 0 | unstaged 2 | untracked 1"), "{s}");
        assert!(s.contains("unstaged all"), "{s}");

        // A terminal that tags the shifted punctuation with SHIFT.
        press(&mut app, KeyCode::Char('+'), SHIFT);
        settle(&mut app);
        assert_eq!(staged(&dir), ALL, "+ with SHIFT");

        press(&mut app, KeyCode::Char('U'), SHIFT);
        settle(&mut app);
        assert!(staged(&dir).is_empty());

        // ... and one that reports the unshifted key.
        press(&mut app, KeyCode::Char('='), SHIFT);
        settle(&mut app);
        assert_eq!(staged(&dir), ALL, "= with SHIFT");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The report: a file saved while the Editor was in front never showed
    /// in Status until the client restarted. Coming back to the Git tab
    /// through the real `activate` (not `set_active`) re-reads the status;
    /// so does a client reattaching with Git in front.
    #[test]
    fn coming_back_to_git_shows_a_file_written_meanwhile() {
        let dir = crate::search::test_dir("git-come-back");
        if git(&dir, &["init", "-q", "-b", "main"]).is_none() {
            eprintln!("skipped: no git");
            return;
        }
        std::fs::write(dir.join("a.txt"), "a\n").unwrap();
        git(&dir, &["add", "."]).unwrap();
        git(&dir, &["commit", "-q", "-m", "init"]).unwrap();
        let mut app = test_app(test_services(), dir.clone());
        let (git_idx, ed) = (app.roles[&TabRole::Git], app.roles[&TabRole::Editor]);
        app.activate(ed);
        app.activate(git_idx);
        settle(&mut app);
        let s = screen(&mut app);
        assert!(s.contains("staged 0 | unstaged 0 | untracked 0"), "{s}");

        app.activate(ed);
        assert_eq!(app.active, ed);
        std::fs::write(dir.join("new.txt"), "n\n").unwrap();
        settle(&mut app);
        app.activate(git_idx);
        settle(&mut app);
        let s = screen(&mut app);
        assert!(s.contains("untracked 1"), "{s}");
        assert!(s.contains("new.txt"), "{s}");

        // Detached, a file written, a client back: Status follows.
        std::fs::write(dir.join("later.txt"), "l\n").unwrap();
        let now = Instant::now();
        app.tick_attach(false, now);
        app.tick_attach(true, now);
        settle(&mut app);
        let s = screen(&mut app);
        assert!(s.contains("untracked 2"), "{s}");
        assert!(s.contains("later.txt"), "{s}");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The Status pane's marks through the shell: `*` (SHIFT-tagged, as
    /// some terminals send it) marks all, `Esc` clears, `m m` marks two
    /// and `d` `y` discards exactly those - none of these keys is the
    /// shell's.
    #[test]
    fn marks_through_the_shell() {
        let Some((mut app, dir)) = on_git("git-marks") else {
            return;
        };
        press(&mut app, KeyCode::Char('*'), SHIFT);
        settle(&mut app);
        let s = screen(&mut app);
        assert!(s.contains("| 3 marked"), "{s}");
        press(&mut app, KeyCode::Esc, NONE);
        let s = screen(&mut app);
        assert!(
            !s.contains("3 marked") && s.contains("marks cleared"),
            "{s}"
        );

        press(&mut app, KeyCode::Char('m'), NONE);
        press(&mut app, KeyCode::Char('m'), NONE);
        settle(&mut app);
        assert!(screen(&mut app).contains("| 2 marked"));
        press(&mut app, KeyCode::Char('d'), NONE);
        assert!(screen(&mut app).contains("discard 2 files ?"));
        press(&mut app, KeyCode::Char('y'), NONE);
        settle(&mut app);
        for f in ["a.txt", "b.txt"] {
            let body = std::fs::read_to_string(dir.join(f)).unwrap();
            assert!(!body.contains("changed"), "{f}: {body}");
        }
        assert!(dir.join("c.txt").exists(), "the unmarked file stays");
        let s = screen(&mut app);
        assert!(s.contains("staged 0 | unstaged 0 | untracked 1"), "{s}");
        assert!(!s.contains("marked"), "{s}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_status_pane_keys_through_the_shell() {
        let Some((mut app, dir)) = on_git("git-status-keys") else {
            return;
        };
        // `s` / `u`: the cursor file (the first row, a tracked one).
        press(&mut app, KeyCode::Char('s'), NONE);
        settle(&mut app);
        let first = staged(&dir);
        assert_eq!(first.len(), 1, "{first:?}");
        assert!(first[0] == "a.txt" || first[0] == "b.txt", "{first:?}");
        assert!(screen(&mut app).contains("staged 1 | unstaged 1 | untracked 1"));
        press(&mut app, KeyCode::Char('u'), NONE);
        settle(&mut app);
        assert!(staged(&dir).is_empty());

        // `o`: the cursor file in the Editor.
        press(&mut app, KeyCode::Char('o'), NONE);
        match git_tab(&mut app).take_pending_action() {
            Some(TabAction::OpenAt { path, .. }) => {
                assert!(path.ends_with(&first[0]), "{path:?}")
            }
            Some(_) => panic!("o posted another action"),
            None => panic!("o posted nothing"),
        }

        // `c`: the commit editor; `ZQ` aborts it.
        press(&mut app, KeyCode::Char('c'), NONE);
        assert!(git_tab(&mut app).captures_input(), "c opened the editor");
        assert!(screen(&mut app).contains("commit | main"));
        press(&mut app, KeyCode::Esc, NONE);
        press(&mut app, KeyCode::Char('Z'), SHIFT);
        press(&mut app, KeyCode::Char('Q'), SHIFT);
        settle(&mut app);
        assert!(!git_tab(&mut app).captures_input(), "ZQ closed it");

        // `d` then `y`: discard the cursor file.
        press(&mut app, KeyCode::Char('d'), NONE);
        assert!(screen(&mut app).contains("y/N"));
        press(&mut app, KeyCode::Char('y'), NONE);
        settle(&mut app);
        let body = std::fs::read_to_string(dir.join(&first[0])).unwrap();
        assert!(!body.contains("changed"), "{body}");
        assert!(screen(&mut app).contains("staged 0 | unstaged 1 | untracked 1"));

        // `d` then `n` keeps it.
        press(&mut app, KeyCode::Char('d'), NONE);
        press(&mut app, KeyCode::Char('n'), NONE);
        settle(&mut app);
        assert!(screen(&mut app).contains("staged 0 | unstaged 1 | untracked 1"));

        // `+`, then `A`: amend HEAD with everything, message kept.
        press(&mut app, KeyCode::Char('+'), NONE);
        settle(&mut app);
        press(&mut app, KeyCode::Char('A'), SHIFT);
        settle(&mut app);
        assert!(staged(&dir).is_empty(), "amended");
        let log = git(&dir, &["log", "--format=%s"]).unwrap();
        assert_eq!(log.trim(), "init", "{log}");
        let tree = git(&dir, &["ls-tree", "--name-only", "HEAD"]).unwrap();
        assert!(tree.contains("c.txt"), "{tree}");

        // `Enter`: the review view over the work tree.
        std::fs::write(dir.join("a.txt"), "a again\n").unwrap();
        press(&mut app, KeyCode::Char('R'), SHIFT);
        settle(&mut app);
        press(&mut app, KeyCode::Enter, NONE);
        settle(&mut app);
        assert!(git_tab(&mut app).captures_input(), "the review is open");
        assert!(screen(&mut app).contains("a.txt"));

        // ... where `+` and `U` stage / unstage everything too.
        press(&mut app, KeyCode::Char('+'), SHIFT);
        settle(&mut app);
        assert_eq!(staged(&dir), ["a.txt"]);
        assert!(screen(&mut app).contains("staged all (1 file)"));
        press(&mut app, KeyCode::Char('U'), SHIFT);
        settle(&mut app);
        assert!(staged(&dir).is_empty());
        assert!(git_tab(&mut app).captures_input(), "the review stays open");
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[cfg(test)]
#[path = "app_edit_session_tests.rs"]
mod app_edit_session_tests;

#[cfg(test)]
#[path = "app_debug_set_tests.rs"]
mod app_debug_set_tests;

#[cfg(test)]
#[path = "app_local_chat_tests.rs"]
mod app_local_chat_tests;

#[cfg(test)]
#[path = "scroll_perf_tests.rs"]
mod scroll_perf_tests;

#[cfg(test)]
#[path = "typing_perf_tests.rs"]
mod typing_perf_tests;

#[cfg(test)]
#[path = "app_frame_tests.rs"]
mod app_frame_tests;

#[cfg(test)]
#[path = "app_help_type_tests.rs"]
mod app_help_type_tests;

/// The shipped key reference (`docs/guides/keys.md`, read in by
/// `help_corpus`) against the one every tab of the default build gives,
/// and the PROBE of its size.
#[cfg(test)]
mod help_reference_tests {
    use super::test_support::*;
    use super::*;

    /// The help titles and the live help of a session with every tab
    /// built.
    fn every_tab() -> (Vec<String>, HashMap<String, String>) {
        let services = test_services();
        let mut app = test_app(services.clone(), std::env::temp_dir());
        for i in 0..app.tabs.len() {
            app.set_active(i);
        }
        let known = services.tab_help.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let titles = app.tabs.iter().map(|s| s.help_title().to_string()).collect();
        (titles, known)
    }

    /// The prompt a session with every tab built hands a `full` agent.
    pub(crate) fn every_tab_reference() -> String {
        let (titles, known) = every_tab();
        let titles: Vec<&str> = titles.iter().map(String::as_str).collect();
        build_help_text(&titles, &known)
    }

    /// `docs/guides/keys.md` as every tab of the default build gives it.
    pub(crate) fn every_tab_keys_md() -> String {
        let (titles, known) = every_tab();
        let titles: Vec<&str> = titles.iter().map(String::as_str).collect();
        keys_md(&titles, &known)
    }

    /// `docs/guides/keys.md` is the reference built from every tab of the
    /// default build. On drift it fails with the bless command;
    /// `KLUDGE_BLESS=1` rewrites the file.
    #[cfg(all(
        feature = "tab-http",
        feature = "tab-db",
        feature = "tab-notes",
        feature = "tab-settings",
        feature = "tab-cloud"
    ))]
    #[test]
    fn keys_md_is_current() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/guides/keys.md");
        let built = every_tab_keys_md();
        if std::env::var_os("KLUDGE_BLESS").is_some() {
            std::fs::write(path, &built).unwrap();
        }
        let shipped = std::fs::read_to_string(path).unwrap_or_default();
        assert!(
            shipped == built,
            "docs/guides/keys.md is stale (a key table changed): run\n  \
             KLUDGE_BLESS=1 cargo test -p kludge-core --bin kludge keys_md_is_current\n\
             and commit the file"
        );
        assert_eq!(crate::help_corpus::HELP_REFERENCE, built, "the binary holds what the file says");
        // The `full` agent's prompt is the same keys under its own head,
        // which names the real tabs (no stale list).
        assert_eq!(shipped_help_text(), every_tab_reference());
        let head = full_prompt_head(&["Editor", "Git"]);
        assert!(head.contains("(Editor, Git)"), "{head}");
        assert!(!built.contains("You are an assistant"), "the preamble is the prompt's, not the file's");
    }

    /// The `##` headings are stable anchors: `Global`, then each tab's help
    /// title in the default order (`keys.md#files`), never a position.
    #[test]
    fn keys_md_heads_each_tab_by_name() {
        let md = every_tab_keys_md();
        let tops: Vec<&str> = md.lines().filter_map(|l| l.strip_prefix("## ")).collect();
        let (titles, _) = every_tab();
        let mut want = vec!["Global".to_string()];
        want.extend(titles);
        assert_eq!(tops, want);
        assert!(tops.contains(&"Files"), "{tops:?}");
        assert!(!tops.iter().any(|t| t.contains("(#")), "no positional tab numbers");
        // The leader trees are in it.
        assert!(md.contains("### Leader chords (every tab)\n- `<leader> ?` - "));
        assert!(md.contains("- `<leader> <leader> f` - Jump to the Files tab"));
    }

    /// PROBE (ignored): the size of the full reference (a `full` agent's
    /// system prompt) and of the compact one a `retrieved` agent gets.
    /// `cargo test -p kludge-core --bin kludge probe_help_text_size -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn probe_help_text_size() {
        let text = every_tab_reference();
        let chars = text.chars().count();
        eprintln!(
            "full reference: {chars} chars, ~{} tokens (chars / 4), ~{} (chars / 3.5)",
            chars / 4,
            kludge_kg::est_tokens(&text)
        );
        let compact = crate::help_corpus::compact_system_prompt();
        eprintln!(
            "compact system prompt: {} chars, ~{} tokens (chars / 3.5)",
            compact.chars().count(),
            kludge_kg::est_tokens(&compact)
        );
        assert!(chars > 0);
    }
}

/// The shell's help comes from its tables (`global_help`): the `?`
/// modal's Here follows whatever has the keys, and `keys.md`'s `##
/// Global` is the tables, row for row.
#[cfg(test)]
mod global_help_tests {
    use super::test_support::*;
    use super::*;
    use crate::global_help as g;

    #[test]
    fn here_follows_what_has_the_keys() {
        let dir = crate::search::test_dir("global-here");
        let mut app = test_app(test_services(), dir.clone());
        let tab_here = app.tabs[app.active].help_here().title;
        assert_eq!(app.here_help().title, tab_here);

        app.open_search(SearchMode::Rag, None, None);
        assert_eq!(app.here_help().title, "Here: search - RAG");
        app.open_help();
        let help = app.help.take().unwrap();
        assert_eq!(help.categories[0], "Here: search - RAG", "? opens on the mode's keys");
        app.search = None;

        for (open, want) in [
            (0, g::PALETTE.here),
            (1, g::SWITCHER.here),
            (2, g::PROCESS.here),
            (3, g::CHAT_INPUT.here),
        ] {
            match open {
                0 => app.open_palette(),
                1 => app.open_session_switch(),
                2 => app.set_process_open(true),
                _ => app.focus_chat(),
            }
            assert_eq!(app.here_help().title, want);
            app.palette = None;
            app.session_switch = None;
            app.set_process_open(false);
            app.chat_focused = false;
        }
        app.term_focused = true;
        assert_eq!(app.here_help().title, g::TERMINAL.here);
        app.term_focused = false;
        assert_eq!(app.here_help().title, tab_here);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Every global table is one section of `keys.md`, its rows as they
    /// are; the overlays' own keys are there (the palette's, the `?`
    /// modal's), and the terminal's Esc hides it.
    #[test]
    fn keys_md_global_is_the_tables() {
        let md = super::help_reference_tests::every_tab_keys_md();
        let global = md.split("\n## Editor").next().unwrap();
        for t in g::tables() {
            assert!(global.contains(&format!("### {}\n", t.title)), "{}", t.title);
            for (k, _, d) in t.keys {
                assert!(global.contains(&format!("- `{k}` - {d}\n")), "{}: {k}", t.title);
            }
        }
        for want in [
            "- `Esc` - Hide the terminal",
            "- `any other key` - Goes to the shell - ` and Space included",
            "- `q / ?` - Close",
            "- `g / G | Home / End` - The first / last key",
            "- `!route <name|auto>` - ",
            "- `Enter` - Run the selected entry",
        ] {
            assert!(global.contains(want), "{want}");
        }
        assert!(!global.contains("Leave terminal (stays open)"));
        assert!(!global.contains("Close terminal"));
    }

    /// No key twice in one table; every row has a short and a full form;
    /// all ASCII.
    #[test]
    fn the_tables_are_clean() {
        for t in g::tables() {
            let mut seen = std::collections::HashSet::new();
            assert!(!t.keys.is_empty(), "{}", t.title);
            for (k, s, d) in t.keys {
                assert!(seen.insert(*k), "{}: {k} twice", t.title);
                assert!(!s.is_empty() && !d.is_empty(), "{}: {k}", t.title);
                assert!(k.is_ascii() && s.is_ascii() && d.is_ascii(), "{}: {k}", t.title);
            }
        }
    }

    /// The session switcher's keys in its table are the ones its
    /// handler answers (`g`, `G`, `R` included).
    #[test]
    fn the_switcher_table_names_its_keys() {
        let keys: Vec<&str> = g::SWITCHER.keys.iter().map(|(k, _, _)| *k).collect();
        for k in ["j / k | Up / Down", "g / G | Home / End", "Enter", "n", "d", "R", "Esc / q"] {
            assert!(keys.contains(&k), "{k}");
        }
    }
}

