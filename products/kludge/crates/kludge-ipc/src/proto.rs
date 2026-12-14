//! Messages exchanged between a kludge client and the kludge server.
//!
//! One server process owns the state; each terminal runs a thin client
//! that forwards input up and paints cell diffs coming down. The split
//! follows Emacs: independent views (frames) over shared state, rather
//! than mirrored views.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::cell::WireCell;
use crate::glyphs::GlyphWidths;

/// Bumped whenever the shape of anything in this module changes.
///
/// Client and server are built from the same binary, so a mismatch
/// means a stale daemon is still running after a rebuild — the single
/// most likely failure while developing this. The handshake rejects it
/// with an actionable message rather than letting the two sides
/// misinterpret each other's bytes.
pub const PROTOCOL_VERSION: u32 = 28;

/// Stable identifier for a session, handed out at attach.
pub type SessionId = u32;

/// What the client's terminal can do. Probed once on the client, where
/// the real tty lives, and sent up at attach — the server renders for
/// this, so it must not guess from its own environment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermCaps {
    pub cols: u16,
    pub rows: u16,
    /// Resolved image protocol name (`kitty` / `sixel` / `iterm2` /
    /// `halfblocks`), as produced by the client's `Picker` probe.
    pub image_protocol: String,
    /// Character cell size in pixels, needed to lay out inline images.
    /// `(0, 0)` when the terminal didn't report one.
    pub font_size: (u16, u16),
    pub bracketed_paste: bool,
    /// Which glyph ranges this terminal draws wider than one cell,
    /// measured by the client's cursor-position probe at attach. The
    /// session substitutes them at draw time (`NormalizingBackend`).
    pub glyph_widths: GlyphWidths,
}

/// Settings the client needs before it touches its tty. The server owns
/// the config (the client reads no file), so these ride in
/// [`ServerMsg::Welcome`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientSettings {
    /// `[explorer] image_protocol`: `auto` / `kitty` / `sixel` / `iterm2`
    /// / `halfblocks`. `halfblocks` means "don't probe the terminal".
    pub image_protocol: String,
}

/// How a connecting client wants to be attached.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Attach {
    /// Start a fresh session.
    New,
    /// Re-attach to an existing session, keeping its tab state. Falls
    /// back to a refusal if the id is gone.
    Resume(SessionId),
    /// Don't attach at all — just ask for the session list and
    /// disconnect. Backs `kludge --list`.
    ListOnly,
    /// Don't attach: after `Welcome`, send one control request
    /// ([`ClientMsg::EndSession`] / [`ClientMsg::EndDetached`] /
    /// [`ClientMsg::Status`] / [`ClientMsg::ConfigPut`] /
    /// [`ClientMsg::EnvPut`] / [`ClientMsg::BundleImport`] /
    /// [`ClientMsg::DbOp`] / [`ClientMsg::KgIndex`] /
    /// [`ClientMsg::NotesAdd`]), read the reply,
    /// disconnect. Backs `kludge
    /// --end`, `--end-detached`, `kludge server status`, `kludge config
    /// import`, `kludge config bundle import`, `kludge profile import`
    /// and the writing `kludge db` commands against a running server.
    Control,
}

/// Summary of one live session, for `kludge --list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionInfo {
    pub id: SessionId,
    /// Directory the session was launched from.
    pub cwd: PathBuf,
    /// Name of the tab currently in front.
    pub active_tab: String,
    /// False when the session is running with no client painting it.
    pub attached: bool,
    /// Seconds since the session was created.
    pub age_secs: u64,
    /// Editor buffers open in the session.
    pub buffers: u32,
    /// The `[ui] tabs` names of the tabs the session has built, in tab
    /// order: tabs are built on first visit, so this is what the session
    /// has actually paid for.
    pub built_tabs: Vec<String>,
}

/// The server's in-process embedding model, for `kludge server status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelStatus {
    /// `bundled` / `ollama` / `openai_compat` / `disabled`.
    pub backend: String,
    /// `resident` / `unloaded` / `loading` / `failed`, or `none` for a
    /// backend that holds no model.
    pub state: String,
    /// Seconds since the model was last used; `None` without a model.
    pub last_used_secs: Option<u64>,
}

/// Reply to [`ClientMsg::Status`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerStatus {
    pub sessions: Vec<SessionInfo>,
    pub model: ModelStatus,
    /// Threads in the server process right now (0 when unknown).
    pub threads: u32,
    /// The store: the database file and its size (empty when unknown).
    pub store: String,
    /// The code index's line: the upgrade / re-index notice the status
    /// row shows, else `index: up to date (N roots)` (empty with no
    /// index). Protocol 15.
    pub index: String,
    /// The same status as one JSON object (`kludge server status
    /// --json` without its `server` part, which the client adds;
    /// `kludge embeddings check` reads its `tables` / `reembed`): built
    /// by the server from what the text lines are built from. Protocol
    /// 19.
    pub json: String,
}

/// Work the server needs the *client* to perform, because it needs a
/// real terminal the server does not have.
///
/// These map 1:1 onto the `TabAction` variants that tear down the TUI
/// and hand the tty to a child process. In standalone mode the same
/// operations run in-process against the local terminal.
/// Its `Debug` names the env's keys only (the session's child env is
/// the active profile's `[env]` part: secrets) and counts the arguments.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClientOp {
    /// Drop out of the alternate screen, run a child to completion,
    /// then restore. Used for installers and `SuspendAndRun`.
    SuspendAndRun {
        program: String,
        args: Vec<String>,
        cwd: PathBuf,
        /// The session's child env (its active profile's `env` part):
        /// overrides the client's environment; an empty value unsets.
        env: Vec<(String, String)>,
    },
    /// Run `producer | fzf <args>` against the tty and report back
    /// whatever the user picked.
    FzfSelect {
        producer: Vec<String>,
        fzf_args: Vec<String>,
        cwd: PathBuf,
    },
    /// `!` — suspend to an interactive shell until the user exits it,
    /// with the session's child env (as `SuspendAndRun`).
    ShellSuspend {
        shell: String,
        cwd: PathBuf,
        env: Vec<(String, String)>,
    },
}

/// A `kludge db` write, run by the server when one is up (so its open
/// handles and every session see the result). The CLI has already asked
/// the user to confirm; the server still enforces the protections
/// (`config/docs` / `env/profiles` are never dropped without `force`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum DbOp {
    /// Delete row `key` of `table` (every row starting with it, with
    /// `prefix`).
    Delete {
        table: String,
        key: String,
        prefix: bool,
    },
    /// Drop `table` entirely.
    Drop { table: String, force: bool },
    /// Compact `table` (every table when `None`): merge fragments, prune
    /// old versions.
    Compact { table: Option<String> },
    /// Keep the newest `keep` history rows per document / profile (and of
    /// the HTTP request log); `which` is `config` / `profiles` / `http`,
    /// all three when `None`. The trimmed tables are compacted.
    ClearHistory { which: Option<String>, keep: usize },
    /// Empty the coder index tables (`coder/index/*`) and compact them.
    ClearIndex,
    /// Remove table directories without a readable version.
    Vacuum,
}

/// What one root's `kludge kg index` run did (a plain copy of the code
/// index's `IndexStats`, so this crate needs no index dependency).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KgIndexStats {
    pub files_walked: u64,
    pub files_indexed: u64,
    pub files_skipped: u64,
    pub chunks_added: u64,
    pub chunks_removed: u64,
    pub symbols: u64,
    pub edges: u64,
    pub elapsed_ms: u64,
    /// Files whose mtime moved and bytes did not: not re-embedded (v24).
    pub files_same_content: u64,
    /// What was left out, per reason (v24; the index's `SkipCounts`):
    /// directories and files the exclusions pruned, files over the size
    /// cap, binary, secret, generated / minified.
    pub excluded_dirs: u64,
    pub excluded_files: u64,
    pub too_large: u64,
    pub binary: u64,
    pub secret: u64,
    pub generated: u64,
}

/// A note `kludge notes add` asks the server to make (a plain copy of
/// the Notes tab's `NewNote`, so this crate needs no tab dependency).
/// Its `Debug` gives the body's length only.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteDraft {
    pub title: String,
    /// A template's title: `decision` (built in), or a note in the
    /// `[notes] templates` category.
    pub template: Option<String>,
    /// Code links as written inside `[[ ]]`: `repo:path#symbol`.
    pub links: Vec<String>,
    pub tags: Vec<String>,
    pub category: Option<String>,
    pub body: Option<String>,
}

/// A key-level edit of one profile (`kludge profile set` / `unset`).
/// `section` is `"http"` / `"env"`, or `None` for "the part that has
/// the key". The value is a secret more often than not: the `Debug`
/// below never prints it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum EnvEdit {
    /// Create or overwrite `key`; `secret` sets the flag (`None`: a new
    /// key follows the secret-key rule, an existing one keeps its flag).
    Set {
        section: Option<String>,
        key: String,
        value: String,
        secret: Option<bool>,
    },
    /// Remove every one of `keys`, or nothing when any is missing.
    Unset {
        section: Option<String>,
        keys: Vec<String>,
    },
}

impl std::fmt::Debug for EnvEdit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EnvEdit::Set {
                section,
                key,
                secret,
                ..
            } => f
                .debug_struct("Set")
                .field("section", section)
                .field("key", key)
                .field("value", &"<not shown>")
                .field("secret", secret)
                .finish(),
            EnvEdit::Unset { section, keys } => f
                .debug_struct("Unset")
                .field("section", section)
                .field("keys", keys)
                .finish(),
        }
    }
}

/// What an [`EnvEdit`] did (no value: names and flags only).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum EnvEdited {
    /// `key` in part `section` now holds the value; `created` when it
    /// was not there before.
    Set {
        section: String,
        key: String,
        secret: bool,
        created: bool,
    },
    /// `(section, key)` of every var removed, in the order asked.
    Unset { removed: Vec<(String, String)> },
}

/// `kludge http import --curl`'s request (protocol 18): the command
/// itself (sent over the 0600 socket, never written to a file) and where
/// the request goes. `None` = the default: the `curl` collection, its
/// root, `METHOD /path`. The command often holds a credential: the
/// `Debug` below shows its length only.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CurlImport {
    pub text: String,
    pub collection: Option<String>,
    /// `a/b`.
    pub folder: Option<String>,
    pub name: Option<String>,
    /// Overwrite a request of that name in that folder (or, 8.1, an
    /// entry of that name in the collection).
    pub replace: bool,
    /// `--entry <name>` (protocol 23): the entry's name when the command
    /// matches one of the collection's requests.
    pub entry: Option<String>,
    /// The profile whose vars resolve the requests' URLs for the match
    /// (protocol 23); `None` = the server's `[profiles] active`.
    pub profile: Option<String>,
}

impl std::fmt::Debug for CurlImport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CurlImport")
            .field(
                "text",
                &format_args!("<{} bytes, not shown>", self.text.len()),
            )
            .field("collection", &self.collection)
            .field("folder", &self.folder)
            .field("name", &self.name)
            .field("replace", &self.replace)
            .field("entry", &self.entry)
            .field("profile", &self.profile)
            .finish()
    }
}

/// One request `kludge http flows adopt` moved into Flows, or skipped
/// (8.9, protocol 26): the flow id is no secret (it is in the URL).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdoptedFlow {
    pub request: String,
    pub collection: String,
    pub flow: String,
    pub flowid: String,
    pub target: String,
    /// Why it was skipped (`skipped` only).
    pub why: Option<String>,
}

/// Reply to [`ClientMsg::HttpFlowsAdopt`] (protocol 26): the backup taken
/// first (none when nothing moved), what moved and what was skipped.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlowsAdopted {
    pub backup: Option<String>,
    pub moved: Vec<AdoptedFlow>,
    pub skipped: Vec<AdoptedFlow>,
}

/// What a [`CurlImport`] saved: a request (`kind` `request`), or (8.1) an
/// entry of the collection when the command matched one of its requests
/// (`kind` `entry`: `name` is the entry's, `path` the matched request's).
/// Its `Debug` names the vars, never their values.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CurlImported {
    pub collection: String,
    /// `a/b`, `None` at the collection's root.
    pub folder: Option<String>,
    pub name: String,
    /// `collection/folder/name`, as `kludge http ls` prints it.
    pub path: String,
    pub created_collection: bool,
    pub replaced: bool,
    /// `request` or `entry` (protocol 23).
    pub kind: String,
    /// The request the command matched (`kind` `entry`).
    pub matched: Option<String>,
    /// The entry's name (`kind` `entry`).
    pub entry: Option<String>,
    /// The entry's vars: what the match captured, in URL order.
    pub vars: Vec<(String, String)>,
    /// The entry's header names.
    pub headers: Vec<String>,
    /// The command's header names left out: an entry's credentials and
    /// the request's own headers; a request's credentials (8.3.1).
    pub dropped: Vec<String>,
    /// The entry carries a body.
    pub body: bool,
    /// An entry of that name was overwritten (`replace`).
    pub updated: bool,
}

impl std::fmt::Debug for CurlImported {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CurlImported")
            .field("collection", &self.collection)
            .field("folder", &self.folder)
            .field("name", &self.name)
            .field("path", &self.path)
            .field("created_collection", &self.created_collection)
            .field("replaced", &self.replaced)
            .field("kind", &self.kind)
            .field("matched", &self.matched)
            .field("entry", &self.entry)
            .field(
                "vars",
                &self.vars.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(),
            )
            .field("headers", &self.headers)
            .field("dropped", &self.dropped)
            .field("body", &self.body)
            .field("updated", &self.updated)
            .finish()
    }
}

/// One OpenAPI 3 definition `kludge http import <url>` fetched (protocol
/// 21): the CLI fetches (with the user's token, which never crosses), the
/// server stores. Its `Debug` shows the URLs, never the text.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UrlImport {
    /// The definition's text (JSON or YAML).
    pub text: String,
    /// The URL the definition was fetched from.
    pub definition: String,
    /// The URL given on the command line.
    pub source: String,
}

impl std::fmt::Debug for UrlImport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UrlImport")
            .field(
                "text",
                &format_args!("<{} bytes, not shown>", self.text.len()),
            )
            .field("definition", &self.definition)
            .field("source", &self.source)
            .finish()
    }
}

/// What a [`UrlImport`] did (`kludge http import <url> --json`, field for
/// field).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UrlImported {
    pub collection: String,
    pub source: String,
    pub definition: String,
    /// A new collection (else the one from `definition` updated).
    pub created: bool,
    pub requests: usize,
    pub added: usize,
    pub updated: usize,
    pub removed: usize,
    /// Requests no operation made, kept.
    pub kept: usize,
    /// Every request's `collection/folder/name`, as `kludge http ls` prints it.
    pub paths: Vec<String>,
}

/// One file `kludge <file>[:line[:col]]` asks to edit: `path` absolute
/// (resolved in the client's cwd, never the server's), `line` / `col`
/// 1-based.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenFileTarget {
    pub path: PathBuf,
    pub line: Option<u32>,
    pub col: Option<u32>,
}

/// Client → server. Its `Debug` (an error line, a panic) never shows a
/// document, profile or bundle text, a note body, a typed key or a paste:
/// names, lengths and counts.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClientMsg {
    /// Always the first message on a connection. Answered with
    /// [`ServerMsg::Welcome`] (or `Refused`). An `Attach::New` /
    /// `Attach::Resume` client then probes its tty with the settings the
    /// Welcome carried and sends [`ClientMsg::Caps`].
    Hello {
        protocol: u32,
        /// `CARGO_PKG_VERSION` of the client binary, for the refusal
        /// message when protocols disagree.
        binary_version: String,
        /// Directory the client was launched from. Becomes the
        /// session's `SessionCtx` cwd.
        cwd: PathBuf,
        /// The client's `$SHELL`, for `!` suspend and the inline pty.
        shell: String,
        attach: Attach,
    },
    /// The terminal's capabilities, probed after `Welcome` (the probe
    /// needs `ClientSettings::image_protocol`). The server spawns or
    /// re-binds the session and answers [`ServerMsg::Attached`].
    Caps(TermCaps),
    /// A terminal event read from the client's tty.
    ///
    /// `crossterm::event::Event` carries its own serde derives, and
    /// unlike ratatui's `Color` none of them rely on `untagged`, so it
    /// travels as-is.
    Input(crossterm::event::Event),
    Resize { cols: u16, rows: u16 },
    /// Result of a [`ClientOp`] the server asked for.
    OpResult {
        id: u64,
        success: bool,
        /// Captured stdout, for `FzfSelect`. `None` when cancelled.
        stdout: Option<String>,
    },
    /// Leave the session running and disconnect.
    Detach,
    /// End session `id` for good (control connection only): its `App`,
    /// debug session and open documents are dropped; an attached client
    /// is told to quit. Answered with [`ServerMsg::Ended`].
    EndSession {
        id: SessionId,
    },
    /// End every session that has no client attached. Answered with
    /// [`ServerMsg::Ended`].
    EndDetached,
    /// Ask for [`ServerStatus`]. Answered with [`ServerMsg::Status`].
    Status,
    /// Save config document `doc` (control connection only): the server
    /// validates it, saves it (history first) and reloads, so every
    /// session sees it. Answered with [`ServerMsg::ConfigPutOk`] or
    /// `Refused { reason }` (nothing saved).
    ConfigPut {
        doc: String,
        text: String,
    },
    /// Merge `.env` text into part `section` (`"http"` / `"env"`) of
    /// profile `profile` (control connection only; created when
    /// missing; `# [http]` / `# [env]` markers in the text win): existing
    /// keys are overwritten, secret-looking keys flagged, history kept.
    /// `kludge profile import` sends this when a server runs, so every
    /// session re-reads the profile. Answered with [`ServerMsg::EnvPutOk`]
    /// or `Refused { reason }` (bad lines, by number; nothing saved).
    EnvPut {
        profile: String,
        section: String,
        text: String,
    },
    /// Set or remove keys of an existing profile (control connection
    /// only; never creates a profile): `kludge profile set` / `unset`
    /// send this when a server runs, so every session re-reads the
    /// profile. Answered with [`ServerMsg::EnvEditOk`] or `Refused {
    /// reason }` (no such profile, a bad or missing key; nothing saved).
    EnvEdit {
        profile: String,
        edit: EnvEdit,
    },
    /// Restore a `kludge config bundle export` file (control connection
    /// only): `mode` is `merge` or `replace`, `only` limits it to
    /// `config` / `profiles` / `http`. Everything is validated first; a
    /// bad document refuses the whole bundle (nothing saved). The server
    /// reloads the config after, so every session sees it. Answered with
    /// [`ServerMsg::BundleImportOk`] or `Refused { reason }`.
    BundleImport {
        text: String,
        mode: String,
        only: Option<String>,
    },
    /// A `kludge db` write ([`DbOp`], control connection only). Answered
    /// with [`ServerMsg::DbOpOk`] or `Refused { reason }`.
    DbOp(DbOp),
    /// Index code roots with the server's shared index (control
    /// connection only): `roots` absolute (resolved on the client), empty
    /// for every root (`Index::all_roots`: the indexed ones and `[coder.index]
    /// roots`); `reset` empties the index first. Runs on the server so its
    /// resident embedding model is used and the store keeps one writer.
    /// `kludge kg index` sends this when a server runs. Answered, after
    /// the whole run, with [`ServerMsg::KgIndexed`] or `Refused { reason
    /// }` (the reset failed).
    KgIndex {
        roots: Vec<PathBuf>,
        reset: bool,
    },
    /// Import a collection into the HTTP tab's store (control connection
    /// only): `path` (absolute, resolved on the client) is a Bruno folder,
    /// a Postman v2.1 export or an OpenAPI 3 file; `link` keeps a Bruno
    /// folder linked (`R` re-reads it). `kludge http import` sends this
    /// when a server runs, so every session's HTTP tab re-reads its
    /// collections. Answered with [`ServerMsg::HttpImportOk`] or `Refused
    /// { reason }` (nothing saved).
    HttpImport {
        path: PathBuf,
        link: bool,
    },
    /// Bring the tab called `name` forward in this client's session (an
    /// attached client only, sent right after `Attached`): `kludge
    /// config edit` opens the Settings tab this way. An unknown name
    /// does nothing. Then each of `targets`, in order, goes to the tab's
    /// `open_target` (protocol 20): `kludge --tab http --request <path>
    /// --profile <p>` sends `pin:<p>` and `request:<path>`.
    OpenTab {
        name: String,
        targets: Vec<String>,
    },
    /// Make this attached client's session an **edit session** and open
    /// `targets` in its Editor (sent right after `Attached`, like
    /// `OpenTab`): `kludge <file>[:line[:col]] ...`, kludge as `$EDITOR`.
    /// The session restores nothing, saves no workspace, indexes
    /// nothing, and ends when the last of these files closes - the
    /// client then exits with [`ServerMsg::Quit`]'s code (`:cq`: 1).
    OpenFiles {
        targets: Vec<OpenFileTarget>,
    },
    /// Move this attached client to session `id` (sent in answer to
    /// [`ServerMsg::SwitchTo`]): the reader of this connection - the only
    /// thread that may hand the socket on - detaches it from the current
    /// session, which keeps running detached, and attaches it to `id`
    /// exactly as `--attach` does (`Attached { session_id }`, a full
    /// repaint). A target that is gone or attached elsewhere is refused:
    /// the client stays where it is and its session shows why.
    Switch(SessionId),
    /// Disconnecting for good.
    Bye,
    /// Make one note (control connection only): `kludge notes add` sends
    /// this when a server runs, so the server's resident model embeds it
    /// and every session's Notes tab sees it on its next reload. Answered
    /// with [`ServerMsg::NoteAdded`] or `Refused { reason }`.
    NotesAdd {
        note: NoteDraft,
    },
    /// Import one curl command into the HTTP tab's store (control
    /// connection only; protocol 18): `kludge http import --curl` sends
    /// this when a server runs, so every session's HTTP tab re-reads its
    /// collections. Saved before the reply: answered with
    /// [`ServerMsg::HttpCurlImported`] or `Refused { reason }` (a taken
    /// name without `replace`, a command kludge cannot read: nothing
    /// saved).
    HttpCurlImport(CurlImport),
    /// Store an OpenAPI 3 definition the CLI fetched from a link (control
    /// connection only; protocol 21): `kludge http import <url>` sends
    /// this when a server runs. A collection from the same definition URL
    /// is updated. Saved before the reply: [`ServerMsg::HttpUrlImported`]
    /// or `Refused { reason }` (nothing saved).
    HttpUrlImport(UrlImport),
    /// Delete one entry of an HTTP collection (control connection only;
    /// protocol 23): `kludge http entries delete <collection> <name>`
    /// sends this when a server runs, so every session's HTTP tab reloads
    /// its entries. [`ServerMsg::HttpEntryDeleted`] or `Refused { reason
    /// }` (no such entry: nothing changed).
    HttpEntryDelete { collection: String, name: String },
    /// Save a provider's entry (control connection only; protocol 25):
    /// `kludge http providers save <name> -` sends this when a server runs,
    /// so every session's HTTP tab marks it `[x]` on its next poll. The CLI
    /// checked the name. [`ServerMsg::HttpProviderSaved`] or `Refused {
    /// reason }` (nothing saved). Its `Debug` shows the body's length only.
    HttpProviderSave { name: String, body: String },
    /// Move the flows saved as requests into Flows (control connection
    /// only; protocol 26): `kludge http flows adopt` sends this when a
    /// server runs, so every session's HTTP tab re-reads its collections
    /// and flows. A store backup first; [`ServerMsg::HttpFlowsAdopted`] or
    /// `Refused { reason }` (the backup failed: nothing changed).
    HttpFlowsAdopt,
    /// An app of a debug set ended (control connection only; protocol
    /// 27, 8.15): `kludge debug --set <set> --ended <app> [--reason ...]`,
    /// a launcher (Pluck) saying the program a set attaches to is gone,
    /// and why. Handed to every session with that set open, which marks
    /// the app `ended` and stops attaching again. [`ServerMsg::DebugSetEnded`]
    /// (the sessions told) or `Refused { reason }` (no session has the set
    /// open, or it has no such app: nothing handed). Its `Debug` shows the
    /// reason's length only.
    DebugSetEnded {
        set: String,
        app: String,
        reason: Option<String>,
    },
    /// Apps of a debug set started again (control connection only;
    /// protocol 27, 8.15): `kludge debug --set <set> --relaunch --app ...
    /// [--entry ...]`. `open` is the `DebugSetOpen` JSON (the
    /// `debug-set:` target's) with the new specs; every session holding
    /// the set replaces them, clears `ended` / `failed` and attaches now.
    /// [`ServerMsg::DebugSetRelaunched`] or `Refused { reason }`.
    DebugSetRelaunch {
        set: String,
        open: String,
    },
    /// End every session holding a debug set (control connection only;
    /// protocol 27, 8.15): `kludge debug --set <set> --close`. Each
    /// session's debuggers disconnect first, then the session ends and
    /// its clients exit. [`ServerMsg::DebugSetClosed`] or `Refused`.
    DebugSetClose {
        set: String,
    },
    /// Which sessions hold a debug set (control connection only;
    /// protocol 27, 8.15): `kludge debug --set <set> --join`, a launcher
    /// putting a closed pane back on a set whose session lives on
    /// detached. [`ServerMsg::DebugSetHolders`]; nothing is handed.
    DebugSetJoin {
        set: String,
    },
    /// Stop a project's (or profile's) `issei launch` this server started
    /// (control connection only; protocol 28, 8.19.1): `kludge debug
    /// --project <slug> [--env e] --stop` / `--profile <name> ... --stop`.
    /// Reaches the launch from the moment it starts - shown in a session,
    /// left running by `<leader> d l`, or with no debugger attached yet.
    /// `profile` keeps a project and a profile of one name apart; no `env`
    /// stops every env of it. The server waits for Issei's `down`.
    /// [`ServerMsg::DebugProjectStopped`] or `Refused { reason }`.
    DebugProjectStop {
        profile: bool,
        name: String,
        env: Option<String>,
    },
}

/// Server → client. Its `Debug` counts a frame's cells (the screen can
/// show a revealed secret) and goes through [`ClientOp`]'s.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ServerMsg {
    /// Reply to `Hello` once the protocol matches. Carries what the
    /// client needs before touching its tty.
    Welcome {
        sessions: Vec<SessionInfo>,
        client: ClientSettings,
    },
    /// Reply to [`ClientMsg::Caps`]: the session is registered and bound
    /// to this client; frames follow.
    Attached { session_id: SessionId },
    /// Attach refused — protocol mismatch, unknown session id, or a
    /// session that is already attached elsewhere.
    Refused { reason: String },
    /// A batch of changed cells plus where the cursor ended up.
    ///
    /// ratatui's `Terminal` already diffs against its previous buffer,
    /// so this only carries what actually changed.
    Frame {
        cells: Vec<(u16, u16, WireCell)>,
        cursor: Option<(u16, u16)>,
        cursor_visible: bool,
        /// Cells the client must leave alone this frame.
        ///
        /// `ratatui-image` draws an image by writing the escape sequence
        /// into one anchor cell and marking every cell it covers
        /// `skip`. ratatui's `Buffer::diff` deliberately drops skip
        /// cells — that's how a local terminal avoids overpainting the
        /// image — which means `Backend::draw` never sees them and they
        /// can't ride in `cells`. Without this list the client's mirror
        /// holds blank cells there, paints them after the anchor, and
        /// wipes the image. The server scans its buffer after each draw
        /// and sends the positions; the client marks them skip so its
        /// own diff drops them the same way.
        skip: Vec<(u16, u16)>,
    },
    /// Throw away the local screen and expect a full repaint. Sent on
    /// re-attach and after a resize, where diffing against a stale
    /// buffer would leave debris.
    Redraw,
    /// The session switcher picked session `id` for this client: answer
    /// with [`ClientMsg::Switch`] on the same connection (the server-side
    /// reader that owns the socket only acts on what it reads).
    SwitchTo { id: SessionId },
    /// Do this on your tty and report back with `OpResult`.
    RunOnClient { id: u64, op: ClientOp },
    /// The session ended (user quit); the client should exit with
    /// `code`: 0, but 1 for an edit session's `:cq` (so a commit with
    /// kludge as its editor aborts) or a session that failed.
    Quit { code: i32 },
    /// Sessions a control request ended.
    Ended { ids: Vec<SessionId> },
    /// Reply to [`ClientMsg::Status`].
    Status(ServerStatus),
    /// Reply to [`ClientMsg::ConfigPut`]: saved and reloaded. `warnings`
    /// are the reload's non-fatal ones (e.g. an unknown keymap action).
    ConfigPutOk { warnings: Vec<String> },
    /// Reply to [`ClientMsg::EnvPut`]: saved.
    EnvPutOk {
        added: usize,
        replaced: usize,
        unchanged: usize,
    },
    /// Reply to [`ClientMsg::BundleImport`]: what changed, one line each.
    BundleImportOk { lines: Vec<String> },
    /// Reply to [`ClientMsg::DbOp`]: what was done, one line each.
    DbOpOk { lines: Vec<String> },
    /// Reply to [`ClientMsg::KgIndex`]: one entry per root, in order,
    /// the run's stats or why it failed.
    KgIndexed(Vec<(PathBuf, Result<KgIndexStats, String>)>),
    /// Reply to [`ClientMsg::HttpImport`]: saved. `summary` is one line
    /// (`imported <name> (Bruno): 3 request(s), 2 folder(s)`), `lines`
    /// the profile merges and parser notes.
    HttpImportOk { summary: String, lines: Vec<String> },
    /// Reply to [`ClientMsg::NotesAdd`]: the new note's id.
    NoteAdded { id: String },
    /// Reply to [`ClientMsg::EnvEdit`]: saved.
    EnvEditOk(EnvEdited),
    /// Reply to [`ClientMsg::HttpCurlImport`]: saved (the row is in the
    /// store before this is sent).
    HttpCurlImported(CurlImported),
    /// Reply to [`ClientMsg::HttpUrlImport`]: saved.
    HttpUrlImported(UrlImported),
    /// Reply to [`ClientMsg::HttpEntryDelete`]: deleted (the collection and
    /// the entry's name as stored).
    HttpEntryDeleted { collection: String, entry: String },
    /// Reply to [`ClientMsg::HttpProviderSave`]: saved (`replaced`: there
    /// was an entry; `bytes`: the body's length).
    HttpProviderSaved {
        name: String,
        replaced: bool,
        bytes: u64,
    },
    /// Reply to [`ClientMsg::HttpFlowsAdopt`].
    HttpFlowsAdopted(FlowsAdopted),
    /// Reply to [`ClientMsg::DebugSetEnded`]: the sessions told.
    DebugSetEnded { sessions: Vec<SessionId> },
    /// Reply to [`ClientMsg::DebugSetRelaunch`]: the sessions told.
    DebugSetRelaunched { sessions: Vec<SessionId> },
    /// Reply to [`ClientMsg::DebugSetClose`]: the sessions ended.
    DebugSetClosed { sessions: Vec<SessionId> },
    /// Reply to [`ClientMsg::DebugSetJoin`]: the sessions holding the set
    /// with no client (`--attach` takes one) and those with one.
    DebugSetHolders {
        detached: Vec<SessionId>,
        attached: Vec<SessionId>,
    },
    /// Reply to [`ClientMsg::DebugProjectStop`]: this many launches
    /// stopped, each one's apps down and `.env` files restored.
    DebugProjectStopped { launches: u32 },
}

/// `<N bytes, not shown>` for a `Debug` field.
struct Len(usize);

/// `OpenTab`'s targets in a `Debug`: a `debug-project:` target carries the
/// client's environment (8.19.1: `PATH`, `UV_PROJECT_ENVIRONMENT`...), so
/// it shows as its prefix and length; the others as they are.
struct Targets<'a>(&'a [String]);

impl std::fmt::Debug for Targets<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut l = f.debug_list();
        for t in self.0 {
            match t.strip_prefix("debug-project:") {
                Some(rest) => l.entry(&format_args!("debug-project:{:?}", Len(rest.len()))),
                None => l.entry(t),
            };
        }
        l.finish()
    }
}

impl std::fmt::Debug for Len {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "<{} bytes, not shown>", self.0)
    }
}

/// An env's keys only, for a `Debug` field.
struct EnvKeys<'a>(&'a [(String, String)]);

impl std::fmt::Debug for EnvKeys<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.0.iter().map(|(k, _)| k)).finish()
    }
}

impl std::fmt::Debug for ClientOp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ClientOp::SuspendAndRun {
                program,
                args,
                cwd,
                env,
            } => f
                .debug_struct("SuspendAndRun")
                .field("program", program)
                .field("args", &format_args!("<{} arg(s)>", args.len()))
                .field("cwd", cwd)
                .field("env", &EnvKeys(env))
                .finish(),
            ClientOp::FzfSelect {
                producer,
                fzf_args,
                cwd,
            } => f
                .debug_struct("FzfSelect")
                .field("producer", producer)
                .field("fzf_args", fzf_args)
                .field("cwd", cwd)
                .finish(),
            ClientOp::ShellSuspend { shell, cwd, env } => f
                .debug_struct("ShellSuspend")
                .field("shell", shell)
                .field("cwd", cwd)
                .field("env", &EnvKeys(env))
                .finish(),
        }
    }
}

impl std::fmt::Debug for NoteDraft {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NoteDraft")
            .field("title", &self.title)
            .field("template", &self.template)
            .field("links", &self.links)
            .field("tags", &self.tags)
            .field("category", &self.category)
            .field("body", &self.body.as_ref().map(|b| Len(b.len())))
            .finish()
    }
}

/// A terminal event's kind, never what was typed or pasted.
fn event_kind(e: &crossterm::event::Event) -> String {
    use crossterm::event::Event;
    match e {
        Event::Key(_) => "Key".into(),
        Event::Paste(s) => format!("Paste(<{} bytes, not shown>)", s.len()),
        Event::Mouse(_) => "Mouse".into(),
        Event::Resize(c, r) => format!("Resize({c}, {r})"),
        Event::FocusGained => "FocusGained".into(),
        Event::FocusLost => "FocusLost".into(),
    }
}

impl std::fmt::Debug for ClientMsg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ClientMsg::Hello {
                protocol,
                binary_version,
                cwd,
                shell,
                attach,
            } => f
                .debug_struct("Hello")
                .field("protocol", protocol)
                .field("binary_version", binary_version)
                .field("cwd", cwd)
                .field("shell", shell)
                .field("attach", attach)
                .finish(),
            ClientMsg::Caps(c) => f.debug_tuple("Caps").field(c).finish(),
            ClientMsg::Input(e) => write!(f, "Input({})", event_kind(e)),
            ClientMsg::Resize { cols, rows } => f
                .debug_struct("Resize")
                .field("cols", cols)
                .field("rows", rows)
                .finish(),
            ClientMsg::OpResult {
                id,
                success,
                stdout,
            } => f
                .debug_struct("OpResult")
                .field("id", id)
                .field("success", success)
                .field("stdout", &stdout.as_ref().map(|s| Len(s.len())))
                .finish(),
            ClientMsg::Detach => f.write_str("Detach"),
            ClientMsg::EndSession { id } => f.debug_struct("EndSession").field("id", id).finish(),
            ClientMsg::EndDetached => f.write_str("EndDetached"),
            ClientMsg::Status => f.write_str("Status"),
            ClientMsg::ConfigPut { doc, text } => f
                .debug_struct("ConfigPut")
                .field("doc", doc)
                .field("text", &Len(text.len()))
                .finish(),
            ClientMsg::EnvPut {
                profile,
                section,
                text,
            } => f
                .debug_struct("EnvPut")
                .field("profile", profile)
                .field("section", section)
                .field("text", &Len(text.len()))
                .finish(),
            ClientMsg::EnvEdit { profile, edit } => f
                .debug_struct("EnvEdit")
                .field("profile", profile)
                .field("edit", edit)
                .finish(),
            ClientMsg::BundleImport { text, mode, only } => f
                .debug_struct("BundleImport")
                .field("text", &Len(text.len()))
                .field("mode", mode)
                .field("only", only)
                .finish(),
            ClientMsg::DbOp(op) => f.debug_tuple("DbOp").field(op).finish(),
            ClientMsg::KgIndex { roots, reset } => f
                .debug_struct("KgIndex")
                .field("roots", roots)
                .field("reset", reset)
                .finish(),
            ClientMsg::HttpImport { path, link } => f
                .debug_struct("HttpImport")
                .field("path", path)
                .field("link", link)
                .finish(),
            ClientMsg::OpenTab { name, targets } => f
                .debug_struct("OpenTab")
                .field("name", name)
                .field("targets", &Targets(targets))
                .finish(),
            ClientMsg::OpenFiles { targets } => f
                .debug_struct("OpenFiles")
                .field("targets", targets)
                .finish(),
            ClientMsg::Switch(id) => f.debug_tuple("Switch").field(id).finish(),
            ClientMsg::Bye => f.write_str("Bye"),
            ClientMsg::NotesAdd { note } => f.debug_struct("NotesAdd").field("note", note).finish(),
            ClientMsg::HttpCurlImport(c) => f.debug_tuple("HttpCurlImport").field(c).finish(),
            ClientMsg::HttpUrlImport(u) => f.debug_tuple("HttpUrlImport").field(u).finish(),
            ClientMsg::HttpEntryDelete { collection, name } => f
                .debug_struct("HttpEntryDelete")
                .field("collection", collection)
                .field("name", name)
                .finish(),
            ClientMsg::HttpProviderSave { name, body } => f
                .debug_struct("HttpProviderSave")
                .field("name", name)
                .field("body", &Len(body.len()))
                .finish(),
            ClientMsg::HttpFlowsAdopt => f.write_str("HttpFlowsAdopt"),
            ClientMsg::DebugSetEnded { set, app, reason } => f
                .debug_struct("DebugSetEnded")
                .field("set", set)
                .field("app", app)
                .field("reason", &reason.as_ref().map(|r| Len(r.len())))
                .finish(),
            ClientMsg::DebugSetRelaunch { set, open } => f
                .debug_struct("DebugSetRelaunch")
                .field("set", set)
                .field("open", &Len(open.len()))
                .finish(),
            ClientMsg::DebugSetJoin { set } => {
                f.debug_struct("DebugSetJoin").field("set", set).finish()
            }
            ClientMsg::DebugSetClose { set } => {
                f.debug_struct("DebugSetClose").field("set", set).finish()
            }
            ClientMsg::DebugProjectStop { profile, name, env } => f
                .debug_struct("DebugProjectStop")
                .field("profile", profile)
                .field("name", name)
                .field("env", env)
                .finish(),
        }
    }
}

impl std::fmt::Debug for ServerMsg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ServerMsg::Welcome { sessions, client } => f
                .debug_struct("Welcome")
                .field("sessions", sessions)
                .field("client", client)
                .finish(),
            ServerMsg::Attached { session_id } => f
                .debug_struct("Attached")
                .field("session_id", session_id)
                .finish(),
            ServerMsg::Refused { reason } => {
                f.debug_struct("Refused").field("reason", reason).finish()
            }
            ServerMsg::Frame {
                cells,
                cursor,
                cursor_visible,
                skip,
            } => f
                .debug_struct("Frame")
                .field("cells", &format_args!("<{} cell(s), not shown>", cells.len()))
                .field("cursor", cursor)
                .field("cursor_visible", cursor_visible)
                .field("skip", &skip.len())
                .finish(),
            ServerMsg::Redraw => f.write_str("Redraw"),
            ServerMsg::SwitchTo { id } => f.debug_struct("SwitchTo").field("id", id).finish(),
            ServerMsg::RunOnClient { id, op } => f
                .debug_struct("RunOnClient")
                .field("id", id)
                .field("op", op)
                .finish(),
            ServerMsg::Quit { code } => f.debug_struct("Quit").field("code", code).finish(),
            ServerMsg::Ended { ids } => f.debug_struct("Ended").field("ids", ids).finish(),
            ServerMsg::Status(s) => f.debug_tuple("Status").field(s).finish(),
            ServerMsg::ConfigPutOk { warnings } => f
                .debug_struct("ConfigPutOk")
                .field("warnings", warnings)
                .finish(),
            ServerMsg::EnvPutOk {
                added,
                replaced,
                unchanged,
            } => f
                .debug_struct("EnvPutOk")
                .field("added", added)
                .field("replaced", replaced)
                .field("unchanged", unchanged)
                .finish(),
            ServerMsg::BundleImportOk { lines } => f
                .debug_struct("BundleImportOk")
                .field("lines", lines)
                .finish(),
            ServerMsg::DbOpOk { lines } => f.debug_struct("DbOpOk").field("lines", lines).finish(),
            ServerMsg::KgIndexed(r) => f.debug_tuple("KgIndexed").field(r).finish(),
            ServerMsg::HttpImportOk { summary, lines } => f
                .debug_struct("HttpImportOk")
                .field("summary", summary)
                .field("lines", lines)
                .finish(),
            ServerMsg::NoteAdded { id } => f.debug_struct("NoteAdded").field("id", id).finish(),
            ServerMsg::EnvEditOk(e) => f.debug_tuple("EnvEditOk").field(e).finish(),
            ServerMsg::HttpCurlImported(c) => f.debug_tuple("HttpCurlImported").field(c).finish(),
            ServerMsg::HttpUrlImported(u) => f.debug_tuple("HttpUrlImported").field(u).finish(),
            ServerMsg::HttpEntryDeleted { collection, entry } => f
                .debug_struct("HttpEntryDeleted")
                .field("collection", collection)
                .field("entry", entry)
                .finish(),
            ServerMsg::HttpProviderSaved {
                name,
                replaced,
                bytes,
            } => f
                .debug_struct("HttpProviderSaved")
                .field("name", name)
                .field("replaced", replaced)
                .field("bytes", bytes)
                .finish(),
            ServerMsg::HttpFlowsAdopted(a) => f.debug_tuple("HttpFlowsAdopted").field(a).finish(),
            ServerMsg::DebugSetEnded { sessions } => f
                .debug_struct("DebugSetEnded")
                .field("sessions", sessions)
                .finish(),
            ServerMsg::DebugSetRelaunched { sessions } => f
                .debug_struct("DebugSetRelaunched")
                .field("sessions", sessions)
                .finish(),
            ServerMsg::DebugSetClosed { sessions } => f
                .debug_struct("DebugSetClosed")
                .field("sessions", sessions)
                .finish(),
            ServerMsg::DebugSetHolders { detached, attached } => f
                .debug_struct("DebugSetHolders")
                .field("detached", detached)
                .field("attached", attached)
                .finish(),
            ServerMsg::DebugProjectStopped { launches } => f
                .debug_struct("DebugProjectStopped")
                .field("launches", launches)
                .finish(),
        }
    }
}
