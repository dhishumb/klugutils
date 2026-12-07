//! Async-LSP wrapper for kludge. Spawns one language server per
//! `(language_id, workspace_root)` pair, lazily, and routes streamed
//! diagnostics / completion / hover / definition / code-actions /
//! signature-help responses back to the per-document `LspDoc` via
//! mpsc channels the render loop polls every tick.
//!
//! Phase 1.5 lifted this module verbatim out of
//! `kludge-core/src/lsp/`. Phase 4's `kludge-dap` crate mirrors this
//! crate's actor + framing for DAP traffic.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak, mpsc as std_mpsc},
    time::{Duration, Instant},
};

use lsp_types::{
    CodeActionOrCommand, CodeActionResponse, CompletionItem, CompletionResponse, Diagnostic,
    FoldingRange, Hover, Location, Position, Range, SignatureHelp, TextEdit, Url, WorkspaceEdit,
};

use tokio::runtime::Handle;

mod lang;
mod server;
mod spawn_qos;

pub use lang::{ServerSpec, server_for_ext, workspace_root};
pub use spawn_qos::set_background_qos;

use server::{ServerCmd, ServerHandle, spawn_server};
pub use server::{Cap, Goto, advertises, goto_locations, syncs_incrementally};

/// Where the language servers' stderr lines go: unset until the binary's
/// `main` calls [`set_stderr_log`], so a test binary (which never runs
/// `main`) drains them and writes no file - never the real `~/.kludge`.
static STDERR_LOG: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Send every language server's stderr to `path` (kludge's `dap.log`).
/// The first call wins; `main` makes it, a test never does.
pub fn set_stderr_log(path: PathBuf) {
    let _ = STDERR_LOG.set(path);
}

/// The path [`set_stderr_log`] installed, `None` before that (a test).
pub fn stderr_log() -> Option<PathBuf> {
    STDERR_LOG.get().cloned()
}

/// An answer to one of the optional requests (rename, references,
/// formatting, symbols, the go-to family): the value, "the server has no
/// such capability" (the editor shows a one-line status, not an error),
/// a failure, or "no server is running" (why: its binary is missing).
#[derive(Clone, Debug, PartialEq)]
pub enum LspReply<T> {
    Ok(T),
    /// The server didn't advertise it; the label names it (`rename`).
    Unsupported(&'static str),
    Failed(String),
    /// The server is not running: `pyright-langserver not on PATH`, or
    /// it failed to start.
    NoServer(String),
}

/// One symbol from `documentSymbol` (flattened, `depth` = nesting) or
/// `workspace/symbol`. Positions are LSP's (0-based line, UTF-16 column).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SymbolEntry {
    pub name: String,
    /// Short ASCII kind (`fn`, `struct`, `method`, ...).
    pub kind: String,
    pub depth: usize,
    pub uri: Url,
    pub line: u32,
    pub character: u32,
    pub container: Option<String>,
}

/// Per-URI bookkeeping for documents that are open in one or more
/// views. `refs` counts live [`LspDoc`] handles; `version` is the
/// single authoritative `textDocument/didChange` version for the URI.
struct DocState {
    refs: usize,
    version: i32,
}

/// Shared open-document registry. Held by both [`LspManager`] and
/// every [`LspDoc`] it hands out, so a doc can decrement its own
/// refcount on drop without reaching back into the manager.
type DocRegistry = Arc<Mutex<HashMap<Url, DocState>>>;

/// `(language_id, workspace_root)` — one server each.
type ServerKey = (String, PathBuf);

/// A running server and how many [`LspDoc`]s hold it.
struct ServerEntry {
    handle: ServerHandle,
    /// Distinguishes a restarted server from the one it replaced, so a
    /// late `LspDoc` drop can't decrement the new one's count.
    generation: u64,
    /// Live `LspDoc` handles on this server.
    open: usize,
    /// When `open` last dropped to zero (or the server started with
    /// none); `None` while any doc is open.
    idle_since: Option<Instant>,
}

/// The server table, shared with every [`LspDoc`] so a drop can mark
/// its server idle.
#[derive(Default)]
struct Servers {
    map: HashMap<ServerKey, ServerEntry>,
    next_generation: u64,
}

type ServerTable = Arc<Mutex<Servers>>;

/// How often the idle reaper looks for servers to stop.
pub const IDLE_REAPER_TICK: Duration = Duration::from_secs(30);

/// Holds one LSP server per (language_id, workspace_root) pair, lazily
/// started, and stops one that has had no open document for the idle
/// interval (`[lsp] idle_shutdown_minutes`) — the next `open_doc`
/// starts it again.
pub struct LspManager {
    rt: Handle,
    servers: ServerTable,
    /// Open documents, refcounted by URI. The LSP spec allows exactly
    /// one `didOpen` per URI per server, and the server tracks one
    /// version sequence for it — so when several views hold the same
    /// file (two editor splits, or two attached daemon clients) they
    /// must share one open and one version counter rather than each
    /// running their own.
    docs: DocRegistry,
    /// Stop a server this long after its last document closed. `None`
    /// keeps servers for the life of the process.
    idle_after: Mutex<Option<Duration>>,
    /// Replaces the extension table (a fake server in tests).
    spec_override: Option<ServerSpec>,
}

impl LspManager {
    pub fn new(rt: Handle) -> Self {
        Self {
            rt,
            servers: Arc::new(Mutex::new(Servers::default())),
            docs: Arc::new(Mutex::new(HashMap::new())),
            idle_after: Mutex::new(None),
            spec_override: None,
        }
    }

    /// Stop a server once it has had no open document for `after`;
    /// `None` (or zero) never stops one.
    pub fn set_idle_shutdown(&self, after: Option<Duration>) {
        *self.idle_after.lock().unwrap_or_else(|e| e.into_inner()) = after.filter(|d| !d.is_zero());
    }

    /// The idle interval, if servers idle out at all.
    pub fn idle_shutdown(&self) -> Option<Duration> {
        *self.idle_after.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Language servers currently running (or starting).
    pub fn running_servers(&self) -> usize {
        self.servers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .map
            .len()
    }

    /// Stop every server idle for at least the idle interval as of
    /// `now`. Returns how many were stopped. A server with an open
    /// document is never touched.
    pub fn reap_idle(&self, now: Instant) -> usize {
        let Some(after) = self.idle_shutdown() else {
            return 0;
        };
        let mut servers = self.servers.lock().unwrap_or_else(|e| e.into_inner());
        let due: Vec<ServerKey> = servers
            .map
            .iter()
            .filter(|(_, e)| {
                e.open == 0
                    && e.idle_since
                        .is_some_and(|t| now.saturating_duration_since(t) >= after)
            })
            .map(|(k, _)| k.clone())
            .collect();
        for key in &due {
            if let Some(entry) = servers.map.remove(key) {
                // Ask politely; the actor then drops the child, whose
                // `kill_on_drop` covers a server that ignores `exit`.
                let _ = entry.handle.cmd_tx.send(ServerCmd::Shutdown);
            }
        }
        due.len()
    }

    /// Run [`LspManager::reap_idle`] every `tick` on the runtime, for as
    /// long as the manager lives. Cheap when nothing is idle: one lock
    /// and a scan of a handful of entries.
    pub fn spawn_idle_reaper(self: &Arc<Self>, tick: Duration) {
        let weak: Weak<Self> = Arc::downgrade(self);
        self.rt.spawn(async move {
            let mut every = tokio::time::interval(tick);
            every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            every.tick().await;
            loop {
                every.tick().await;
                let Some(me) = weak.upgrade() else { return };
                me.reap_idle(Instant::now());
            }
        });
    }

    /// Serve every extension with `spec` instead of the built-in table.
    /// For tests (a fake server script) and isolated runs only.
    pub fn set_spec_override(&mut self, spec: Option<ServerSpec>) {
        self.spec_override = spec;
    }

    fn spec_for(&self, ext: &str) -> Option<ServerSpec> {
        if let Some(spec) = &self.spec_override {
            return Some(spec.clone());
        }
        server_for_ext(ext)
    }

    /// Try to open `path` against the right LSP. Returns `None` if no server
    /// is configured or available for the file's extension. Starts the
    /// server if it isn't running — including one the idle reaper
    /// stopped.
    pub fn open_doc(&self, path: &Path, text: &str) -> Option<LspDoc> {
        let ext = path.extension()?.to_str()?.to_lowercase();
        let spec = self.spec_for(&ext)?;
        let root = workspace_root(path, spec.root_markers);

        let key = (spec.language_id.to_string(), root.clone());
        let mut servers = self.servers.lock().unwrap_or_else(|e| e.into_inner());
        // A server that never started (its binary missing) is tried again:
        // its actor is gone, so a doc on it could not even say why - and
        // a binary installed since is picked up without a restart.
        if servers
            .map
            .get(&key)
            .is_some_and(|e| e.handle.failure().is_some())
        {
            servers.map.remove(&key);
        }
        if !servers.map.contains_key(&key) {
            servers.next_generation += 1;
            let generation = servers.next_generation;
            servers.map.insert(
                key.clone(),
                ServerEntry {
                    handle: spawn_server(&self.rt, spec.clone(), root.clone()),
                    generation,
                    open: 0,
                    idle_since: Some(Instant::now()),
                },
            );
        }
        let (handle, generation) = {
            let e = &servers.map[&key];
            (e.handle.clone(), e.generation)
        };

        let uri = Url::from_file_path(path).ok()?;
        let (diag_tx, diag_rx) = std_mpsc::channel();

        // Decide open-vs-join under the registry lock so two threads
        // racing on the same URI can't both send a `didOpen`. Sending
        // on an unbounded channel doesn't block, so holding the lock
        // across the send is safe.
        let mut docs = self.docs.lock().unwrap_or_else(|e| e.into_inner());
        let already_open = docs.get(&uri).is_some_and(|st| st.refs > 0);
        let cmd = if already_open {
            ServerCmd::Subscribe {
                uri: uri.clone(),
                diag_tx,
            }
        } else {
            ServerCmd::DidOpen {
                uri: uri.clone(),
                text: text.to_string(),
                language_id: spec.language_id.to_string(),
                diag_tx,
            }
        };
        // Only take a reference once the send succeeded, otherwise a
        // dead server would leave a phantom refcount behind that keeps
        // the URI permanently "open".
        handle.cmd_tx.send(cmd).ok()?;
        docs.entry(uri.clone())
            .or_insert(DocState {
                refs: 0,
                version: 0,
            })
            .refs += 1;
        drop(docs);
        if let Some(e) = servers.map.get_mut(&key) {
            e.open += 1;
            e.idle_since = None;
        }
        drop(servers);

        Some(LspDoc {
            handle,
            uri,
            docs: self.docs.clone(),
            servers: self.servers.clone(),
            server_key: key,
            generation,
            diag_rx,
            last_diags: Vec::new(),
            completion_rx: None,
            hover_rx: None,
            goto_rx: None,
            sig_help_rx: None,
            code_action_rx: None,
            folding_rx: None,
            rename_rx: None,
            references_rx: None,
            formatting_rx: None,
            doc_symbols_rx: None,
            ws_symbols_rx: None,
            inlay_rx: None,
        })
    }
}

/// One open document's view onto the LSP. Several of these can point
/// at the same URI; the last one dropped sends `DidClose`.
pub struct LspDoc {
    handle: ServerHandle,
    uri: Url,
    /// Shared with [`LspManager`] — source of both the refcount and
    /// the document version sequence.
    docs: DocRegistry,
    /// The server table and this doc's entry in it, so the drop can
    /// mark the server idle.
    servers: ServerTable,
    server_key: ServerKey,
    generation: u64,
    diag_rx: std_mpsc::Receiver<Vec<Diagnostic>>,
    last_diags: Vec<Diagnostic>,
    completion_rx: Option<std_mpsc::Receiver<Option<CompletionResponse>>>,
    hover_rx: Option<std_mpsc::Receiver<Option<Hover>>>,
    /// The go-to request in flight (one at a time: a new one replaces it).
    goto_rx: Option<(Goto, std_mpsc::Receiver<LspReply<Vec<Location>>>)>,
    sig_help_rx: Option<std_mpsc::Receiver<Option<SignatureHelp>>>,
    code_action_rx: Option<std_mpsc::Receiver<Option<CodeActionResponse>>>,
    folding_rx: Option<std_mpsc::Receiver<Option<Vec<FoldingRange>>>>,
    rename_rx: Option<std_mpsc::Receiver<LspReply<Option<WorkspaceEdit>>>>,
    references_rx: Option<std_mpsc::Receiver<LspReply<Vec<Location>>>>,
    formatting_rx: Option<std_mpsc::Receiver<LspReply<Vec<TextEdit>>>>,
    doc_symbols_rx: Option<std_mpsc::Receiver<LspReply<Vec<SymbolEntry>>>>,
    ws_symbols_rx: Option<std_mpsc::Receiver<LspReply<Vec<SymbolEntry>>>>,
    inlay_rx: Option<std_mpsc::Receiver<LspReply<Vec<lsp_types::InlayHint>>>>,
}

/// Take a reply off `rx` if one arrived; a dead actor reads as "no
/// server" when the handle knows why (its binary is missing), else as a
/// failure.
fn poll_reply<T>(
    handle: &ServerHandle,
    rx: &mut Option<std_mpsc::Receiver<LspReply<T>>>,
) -> Option<LspReply<T>> {
    let r = rx.as_ref()?;
    match r.try_recv() {
        Ok(v) => {
            *rx = None;
            Some(v)
        }
        Err(std_mpsc::TryRecvError::Empty) => None,
        Err(std_mpsc::TryRecvError::Disconnected) => {
            *rx = None;
            Some(match handle.failure() {
                Some(why) => LspReply::NoServer(why),
                None => LspReply::Failed("language server went away".into()),
            })
        }
    }
}

impl LspDoc {
    /// This document's URI.
    pub fn uri(&self) -> &Url {
        &self.uri
    }

    /// `textDocument/rename` at `(line, character)` to `new_name`.
    pub fn request_rename(&mut self, line: u32, character: u32, new_name: String) {
        let (tx, rx) = std_mpsc::channel();
        if self
            .handle
            .cmd_tx
            .send(ServerCmd::Rename {
                uri: self.uri.clone(),
                position: Position { line, character },
                new_name,
                response_tx: tx,
            })
            .is_ok()
        {
            self.rename_rx = Some(rx);
        }
    }

    /// The rename answer, once it arrived.
    pub fn poll_rename(&mut self) -> Option<LspReply<Option<WorkspaceEdit>>> {
        poll_reply(&self.handle, &mut self.rename_rx)
    }

    /// `textDocument/references` at `(line, character)`.
    pub fn request_references(&mut self, line: u32, character: u32) {
        let (tx, rx) = std_mpsc::channel();
        if self
            .handle
            .cmd_tx
            .send(ServerCmd::References {
                uri: self.uri.clone(),
                position: Position { line, character },
                response_tx: tx,
            })
            .is_ok()
        {
            self.references_rx = Some(rx);
        }
    }

    /// The references answer, once it arrived.
    pub fn poll_references(&mut self) -> Option<LspReply<Vec<Location>>> {
        poll_reply(&self.handle, &mut self.references_rx)
    }

    /// `textDocument/formatting` with the buffer's indent.
    pub fn request_formatting(&mut self, tab_size: u32, insert_spaces: bool) {
        let (tx, rx) = std_mpsc::channel();
        if self
            .handle
            .cmd_tx
            .send(ServerCmd::Formatting {
                uri: self.uri.clone(),
                tab_size,
                insert_spaces,
                response_tx: tx,
            })
            .is_ok()
        {
            self.formatting_rx = Some(rx);
        }
    }

    /// The formatting answer, once it arrived.
    pub fn poll_formatting(&mut self) -> Option<LspReply<Vec<TextEdit>>> {
        poll_reply(&self.handle, &mut self.formatting_rx)
    }

    /// `textDocument/documentSymbol`.
    pub fn request_document_symbols(&mut self) {
        let (tx, rx) = std_mpsc::channel();
        if self
            .handle
            .cmd_tx
            .send(ServerCmd::DocumentSymbols {
                uri: self.uri.clone(),
                response_tx: tx,
            })
            .is_ok()
        {
            self.doc_symbols_rx = Some(rx);
        }
    }

    /// The document-symbol answer, once it arrived.
    pub fn poll_document_symbols(&mut self) -> Option<LspReply<Vec<SymbolEntry>>> {
        poll_reply(&self.handle, &mut self.doc_symbols_rx)
    }

    /// `workspace/symbol` for `query`.
    pub fn request_workspace_symbols(&mut self, query: String) {
        let (tx, rx) = std_mpsc::channel();
        if self
            .handle
            .cmd_tx
            .send(ServerCmd::WorkspaceSymbols {
                query,
                response_tx: tx,
            })
            .is_ok()
        {
            self.ws_symbols_rx = Some(rx);
        }
    }

    /// The workspace-symbol answer, once it arrived.
    pub fn poll_workspace_symbols(&mut self) -> Option<LspReply<Vec<SymbolEntry>>> {
        poll_reply(&self.handle, &mut self.ws_symbols_rx)
    }
}

/// The single changed range between `old` and `new` (common prefix and
/// suffix trimmed) as an LSP range into `old` (UTF-16 columns) and the
/// text that replaces it. `None` when nothing changed.
pub fn text_edit_between(old: &str, new: &str) -> Option<(Range, String)> {
    if old == new {
        return None;
    }
    let (ob, nb) = (old.as_bytes(), new.as_bytes());
    let mut p = ob.iter().zip(nb).take_while(|(a, b)| a == b).count();
    while !old.is_char_boundary(p) || !new.is_char_boundary(p) {
        p -= 1;
    }
    let max_s = (ob.len() - p).min(nb.len() - p);
    let mut s = ob
        .iter()
        .rev()
        .zip(nb.iter().rev())
        .take(max_s)
        .take_while(|(a, b)| a == b)
        .count();
    while !old.is_char_boundary(ob.len() - s) || !new.is_char_boundary(nb.len() - s) {
        s -= 1;
    }
    let pos = |upto: usize| -> Position {
        let head = &old[..upto];
        let line = head.matches('\n').count() as u32;
        let tail = head.rsplit('\n').next().unwrap_or("");
        let character = tail.chars().map(|c| c.len_utf16() as u32).sum();
        Position { line, character }
    };
    let range = Range {
        start: pos(p),
        end: pos(ob.len() - s),
    };
    Some((range, new[p..nb.len() - s].to_string()))
}

/// [`text_edit_between`]`(old, new)` for `new` = `old[..lo] + rep +
/// old[old_hi..]`, without building `new` or walking the whole of either:
/// the scan starts at the splice (everything before `lo` and after
/// `old_hi` is known equal). `lo_pos` is the LSP position of byte `lo` in
/// `old` (UTF-16 column), which must be a row start or the newline ending
/// a row. The answer is exactly `text_edit_between`'s.
pub fn text_edit_spliced(
    old: &str,
    lo: usize,
    old_hi: usize,
    rep: &str,
    lo_pos: Position,
) -> Option<(Range, String)> {
    let (ob, rb) = (old.as_bytes(), rep.as_bytes());
    let olen = ob.len();
    let nlen = olen - (old_hi - lo) + rb.len();
    // The new text's byte `i`.
    let nb = |i: usize| -> u8 {
        if i < lo {
            ob[i]
        } else if i < lo + rb.len() {
            rb[i - lo]
        } else {
            ob[i - lo - rb.len() + old_hi]
        }
    };
    if olen == nlen && &ob[lo..old_hi] == rb {
        return None;
    }
    let new_boundary = |i: usize| i == nlen || i < nlen && (nb(i) & 0xC0) != 0x80;
    let mut p = lo;
    while p < olen.min(nlen) && ob[p] == nb(p) {
        p += 1;
    }
    while !old.is_char_boundary(p) || !new_boundary(p) {
        p -= 1;
    }
    let max_s = (olen - p).min(nlen - p);
    let mut s = (olen - old_hi).min(max_s);
    while s < max_s && ob[olen - 1 - s] == nb(nlen - 1 - s) {
        s += 1;
    }
    while !old.is_char_boundary(olen - s) || !new_boundary(nlen - s) {
        s -= 1;
    }
    let pos = |upto: usize| -> Position {
        let seg = &old[lo..upto];
        match seg.rfind('\n') {
            Some(k) => Position {
                line: lo_pos.line + seg.matches('\n').count() as u32,
                character: seg[k + 1..].chars().map(|c| c.len_utf16() as u32).sum(),
            },
            None => Position {
                line: lo_pos.line,
                character: lo_pos.character
                    + seg.chars().map(|c| c.len_utf16() as u32).sum::<u32>(),
            },
        }
    };
    let range = Range {
        start: pos(p),
        end: pos(olen - s),
    };
    let bytes: Vec<u8> = (p..nlen - s).map(nb).collect();
    Some((
        range,
        String::from_utf8(bytes).expect("cut at char boundaries"),
    ))
}

impl LspDoc {
    /// The server answers `inlayHint` (`None` while it is starting).
    pub fn supports_inlay_hints(&self) -> Option<bool> {
        self.handle.supports_inlay_hints()
    }

    /// The server syncs incrementally (`None` while it is starting).
    pub fn syncs_incrementally(&self) -> Option<bool> {
        self.handle.syncs_incrementally()
    }

    /// `textDocument/inlayHint` for lines `start..end` (end exclusive).
    /// Sends nothing - and returns false - unless the server advertised
    /// `inlayHintProvider` (also while it is still starting).
    pub fn request_inlay_hints(&mut self, start: u32, end: u32) -> bool {
        if self.handle.supports_inlay_hints() != Some(true) {
            return false;
        }
        let (tx, rx) = std_mpsc::channel();
        let range = Range {
            start: Position {
                line: start,
                character: 0,
            },
            end: Position {
                line: end,
                character: 0,
            },
        };
        if self
            .handle
            .cmd_tx
            .send(ServerCmd::InlayHints {
                uri: self.uri.clone(),
                range,
                response_tx: tx,
            })
            .is_ok()
        {
            self.inlay_rx = Some(rx);
            return true;
        }
        false
    }

    /// The inlay-hint answer, once it arrived.
    pub fn poll_inlay_hints(&mut self) -> Option<LspReply<Vec<lsp_types::InlayHint>>> {
        poll_reply(&self.handle, &mut self.inlay_rx)
    }

    /// `didChange` for an edit from `old` to `new`: the changed range to
    /// a server that syncs incrementally, the whole text otherwise.
    pub fn did_change_edit(&mut self, old: &str, new: &str) {
        let edit = text_edit_between(old, new);
        if edit.is_none() {
            return;
        }
        self.send_change(new.to_string(), edit);
    }

    /// Send an edit already worked out ([`text_edit_spliced`]): an
    /// incremental server gets only the range, so the whole text is built
    /// (`full`) only for a server that syncs whole documents or is still
    /// starting. Nothing at all for a server that failed to start.
    pub fn did_change_known(
        &mut self,
        edit: Option<(Range, String)>,
        full: impl FnOnce() -> String,
    ) {
        if edit.is_none() || self.handle.failure().is_some() {
            return;
        }
        let text = if self.handle.syncs_incrementally() == Some(true) {
            String::new()
        } else {
            full()
        };
        self.send_change(text, edit);
    }

    /// Whether a change sent now would reach a server (it is starting or
    /// running, not failed).
    pub fn wants_changes(&self) -> bool {
        self.handle.failure().is_none()
    }

    pub fn did_change(&mut self, text: String) {
        self.send_change(text, None);
    }

    fn send_change(&mut self, text: String, edit: Option<(Range, String)>) {
        // The version sequence belongs to the URI, not to this view —
        // two views editing one document must not each run their own
        // counter or the server sees versions go backwards.
        let version = {
            let mut docs = self.docs.lock().unwrap_or_else(|e| e.into_inner());
            let st = docs.entry(self.uri.clone()).or_insert(DocState {
                refs: 1,
                version: 0,
            });
            st.version = st.version.wrapping_add(1);
            st.version
        };
        let _ = self.handle.cmd_tx.send(ServerCmd::DidChange {
            uri: self.uri.clone(),
            text,
            version,
            edit,
        });
    }

    /// Drain any pending diagnostic publishes and return whether the cached
    /// list changed.
    pub fn poll_diagnostics(&mut self) -> bool {
        let mut changed = false;
        while let Ok(diags) = self.diag_rx.try_recv() {
            self.last_diags = diags;
            changed = true;
        }
        changed
    }

    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.last_diags
    }

    /// Fire a `textDocument/completion` request at `(line, character)`.
    /// Replaces any in-flight request — `poll_completion` returns the
    /// most recent reply only.
    pub fn request_completion(&mut self, line: u32, character: u32) {
        let (tx, rx) = std_mpsc::channel();
        if self
            .handle
            .cmd_tx
            .send(ServerCmd::Completion {
                uri: self.uri.clone(),
                position: Position { line, character },
                response_tx: tx,
            })
            .is_ok()
        {
            self.completion_rx = Some(rx);
        }
    }

    /// Non-blocking poll for the latest completion response. Flattens
    /// `CompletionResponse::{Array,List}` to a flat `Vec<CompletionItem>`.
    pub fn poll_completion(&mut self) -> Option<Vec<CompletionItem>> {
        let rx = self.completion_rx.as_ref()?;
        let resp = match rx.try_recv() {
            Ok(r) => r,
            Err(_) => return None,
        };
        self.completion_rx = None;
        let items = match resp? {
            CompletionResponse::Array(items) => items,
            CompletionResponse::List(list) => list.items,
        };
        Some(items)
    }

    pub fn cancel_completion(&mut self) {
        self.completion_rx = None;
    }

    /// Fire a `textDocument/hover` request at `(line, character)`.
    pub fn request_hover(&mut self, line: u32, character: u32) {
        let (tx, rx) = std_mpsc::channel();
        if self
            .handle
            .cmd_tx
            .send(ServerCmd::Hover {
                uri: self.uri.clone(),
                position: Position { line, character },
                response_tx: tx,
            })
            .is_ok()
        {
            self.hover_rx = Some(rx);
        }
    }

    /// The hover answer, once it arrived: `Some(None)` is "nothing here"
    /// (a `null` answer, a failure, or the server gone), so the caller
    /// can say so instead of waiting forever.
    pub fn poll_hover(&mut self) -> Option<Option<Hover>> {
        let rx = self.hover_rx.as_ref()?;
        let resp = match rx.try_recv() {
            Ok(r) => r,
            Err(std_mpsc::TryRecvError::Empty) => return None,
            Err(std_mpsc::TryRecvError::Disconnected) => None,
        };
        self.hover_rx = None;
        Some(resp)
    }

    /// Why this document's server is not running (`pyright-langserver
    /// not on PATH`); `None` while it is starting or running.
    pub fn server_failure(&self) -> Option<String> {
        self.handle.failure()
    }

    /// Fire a go-to request (`kind`) at `(line, character)`; the answer
    /// comes from [`LspDoc::poll_goto`]. A server that is not running
    /// answers `NoServer` at once (on the next poll).
    pub fn request_goto(&mut self, kind: Goto, line: u32, character: u32) {
        let (tx, rx) = std_mpsc::channel();
        let sent = self.handle.cmd_tx.send(ServerCmd::Goto {
            kind,
            uri: self.uri.clone(),
            position: Position { line, character },
            response_tx: tx,
        });
        if let Err(e) = sent {
            // The actor is gone: answer here, so the request never hangs.
            let why = self
                .handle
                .failure()
                .unwrap_or_else(|| "the language server stopped".into());
            if let ServerCmd::Goto { response_tx, .. } = e.0 {
                let _ = response_tx.send(LspReply::NoServer(why));
            }
        }
        self.goto_rx = Some((kind, rx));
    }

    /// `textDocument/definition` at `(line, character)`.
    pub fn request_definition(&mut self, line: u32, character: u32) {
        self.request_goto(Goto::Definition, line, character);
    }

    /// `textDocument/declaration` (the definition on a server without
    /// declarations).
    pub fn request_declaration(&mut self, line: u32, character: u32) {
        self.request_goto(Goto::Declaration, line, character);
    }

    /// `textDocument/typeDefinition`.
    pub fn request_type_definition(&mut self, line: u32, character: u32) {
        self.request_goto(Goto::TypeDefinition, line, character);
    }

    /// `textDocument/implementation`.
    pub fn request_implementation(&mut self, line: u32, character: u32) {
        self.request_goto(Goto::Implementation, line, character);
    }

    /// The go-to answer, once it arrived: which request, and its
    /// locations (`Ok(vec![])` for a `null` / empty answer).
    pub fn poll_goto(&mut self) -> Option<(Goto, LspReply<Vec<Location>>)> {
        let kind = self.goto_rx.as_ref()?.0;
        let mut rx = self.goto_rx.take().map(|(_, rx)| rx);
        let r = poll_reply(&self.handle, &mut rx);
        if let Some(rx) = rx {
            self.goto_rx = Some((kind, rx));
        }
        r.map(|r| (kind, r))
    }

    /// Fire `textDocument/signatureHelp`. `trigger_char` is `Some('(')`
    /// or `Some(',')` when the user just typed one of those, otherwise
    /// `None` for a cursor-position retrigger.
    pub fn request_signature_help(
        &mut self,
        line: u32,
        character: u32,
        trigger_char: Option<char>,
    ) {
        let (tx, rx) = std_mpsc::channel();
        if self
            .handle
            .cmd_tx
            .send(ServerCmd::SignatureHelp {
                uri: self.uri.clone(),
                position: Position { line, character },
                trigger_char,
                response_tx: tx,
            })
            .is_ok()
        {
            self.sig_help_rx = Some(rx);
        }
    }

    pub fn poll_signature_help(&mut self) -> Option<SignatureHelp> {
        let rx = self.sig_help_rx.as_ref()?;
        let resp = match rx.try_recv() {
            Ok(r) => r,
            Err(_) => return None,
        };
        self.sig_help_rx = None;
        resp
    }

    pub fn cancel_signature_help(&mut self) {
        self.sig_help_rx = None;
    }

    /// Fire `textDocument/codeAction` over a 1-character range at the
    /// cursor (sufficient for the "what can I do here?" prompt). For
    /// real selection-aware code actions we'd thread the visual range
    /// through — TODO when visual mode lands.
    pub fn request_code_actions(&mut self, line: u32, character: u32) {
        let (tx, rx) = std_mpsc::channel();
        let pos = Position { line, character };
        let range = Range {
            start: pos,
            end: pos,
        };
        if self
            .handle
            .cmd_tx
            .send(ServerCmd::CodeAction {
                uri: self.uri.clone(),
                range,
                response_tx: tx,
            })
            .is_ok()
        {
            self.code_action_rx = Some(rx);
        }
    }

    /// Non-blocking poll. Filters out `Command`-only actions for v1
    /// (we don't run `workspace/executeCommand` yet); only actions
    /// carrying an embedded `WorkspaceEdit` come back.
    pub fn poll_code_actions(&mut self) -> Option<Vec<lsp_types::CodeAction>> {
        let rx = self.code_action_rx.as_ref()?;
        let resp = match rx.try_recv() {
            Ok(r) => r,
            Err(_) => return None,
        };
        self.code_action_rx = None;
        let actions = resp?
            .into_iter()
            .filter_map(|item| match item {
                CodeActionOrCommand::CodeAction(a) if a.edit.is_some() => Some(a),
                _ => None,
            })
            .collect::<Vec<_>>();
        Some(actions)
    }
}

impl LspDoc {
    /// Fire `textDocument/foldingRange`. Returns false — and sends
    /// nothing — once the server has said it can't fold; the caller then
    /// keeps its own (indent / markdown) folds.
    pub fn request_folding_ranges(&mut self) -> bool {
        if self.handle.supports_folding() == Some(false) {
            return false;
        }
        let (tx, rx) = std_mpsc::channel();
        if self
            .handle
            .cmd_tx
            .send(ServerCmd::FoldingRange {
                uri: self.uri.clone(),
                response_tx: tx,
            })
            .is_ok()
        {
            self.folding_rx = Some(rx);
            return true;
        }
        false
    }

    /// Non-blocking poll. `Some(None)` is an answer of "no ranges"
    /// (unsupported, or the request failed); `None` means still waiting.
    pub fn poll_folding_ranges(&mut self) -> Option<Option<Vec<FoldingRange>>> {
        let rx = self.folding_rx.as_ref()?;
        let resp = rx.try_recv().ok()?;
        self.folding_rx = None;
        Some(resp)
    }
}

impl Drop for LspDoc {
    fn drop(&mut self) {
        // Only the last view of a URI closes it. Closing while another
        // view still holds the document would drop the server's copy
        // out from under it — diagnostics stop and later `didChange`
        // notifications reference a closed document.
        let mut docs = self.docs.lock().unwrap_or_else(|e| e.into_inner());
        let last = match docs.get_mut(&self.uri) {
            Some(st) => {
                st.refs = st.refs.saturating_sub(1);
                st.refs == 0
            }
            // No entry means the registry was already cleaned up;
            // treat this as the last reference.
            None => true,
        };
        if last {
            docs.remove(&self.uri);
            let _ = self.handle.cmd_tx.send(ServerCmd::DidClose {
                uri: self.uri.clone(),
            });
        }
        drop(docs);
        let mut servers = self.servers.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(e) = servers.map.get_mut(&self.server_key)
            && e.generation == self.generation
        {
            e.open = e.open.saturating_sub(1);
            if e.open == 0 {
                e.idle_since = Some(Instant::now());
            }
        }
    }
}

#[cfg(test)]
mod idle_tests {
    //! Idle shutdown against a fake language server: a Python script
    //! speaking just enough LSP (initialize, didOpen -> one diagnostic,
    //! shutdown, exit). Skipped when `python3` isn't on `PATH`.
    use super::*;

    const FAKE_SERVER: &str = r#"
import sys, json, os
with open('fake-lsp.pid', 'a') as f:
    f.write('%d\n' % os.getpid())
inp, out = sys.stdin.buffer, sys.stdout.buffer
def send(msg):
    b = json.dumps(msg).encode()
    out.write(b'Content-Length: %d\r\n\r\n' % len(b) + b)
    out.flush()
while True:
    headers = {}
    while True:
        line = inp.readline()
        if not line:
            sys.exit(0)
        line = line.strip()
        if not line:
            break
        k, v = line.split(b':', 1)
        headers[k.strip().lower()] = v.strip()
    body = json.loads(inp.read(int(headers[b'content-length'])))
    m = body.get('method')
    if m == 'initialize':
        send({'jsonrpc': '2.0', 'id': body['id'], 'result': {'capabilities': {'textDocumentSync': 1}}})
    elif m == 'shutdown':
        send({'jsonrpc': '2.0', 'id': body['id'], 'result': None})
    elif m == 'exit':
        sys.exit(0)
    elif m == 'textDocument/didOpen':
        uri = body['params']['textDocument']['uri']
        send({'jsonrpc': '2.0', 'method': 'textDocument/publishDiagnostics', 'params': {'uri': uri, 'diagnostics': [{'range': {'start': {'line': 0, 'character': 0}, 'end': {'line': 0, 'character': 1}}, 'message': 'fake', 'severity': 1}]}})
    elif 'id' in body:
        send({'jsonrpc': '2.0', 'id': body['id'], 'result': None})
"#;

    fn have_python() -> bool {
        std::process::Command::new("python3")
            .arg("-c")
            .arg("pass")
            .status()
            .is_ok_and(|s| s.success())
    }

    fn manager(rt: &tokio::runtime::Runtime) -> LspManager {
        let mut m = LspManager::new(rt.handle().clone());
        m.spec_override = Some(ServerSpec {
            language_id: "fake",
            program: "python3",
            args: &["-c", FAKE_SERVER],
            root_markers: &[],
        });
        m.set_idle_shutdown(Some(Duration::from_secs(600)));
        m
    }

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("kludge-lsp-idle-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::canonicalize(dir).unwrap()
    }

    fn wait_diags(doc: &mut LspDoc) -> bool {
        let until = Instant::now() + Duration::from_secs(10);
        while Instant::now() < until {
            if doc.poll_diagnostics() && !doc.diagnostics().is_empty() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    fn pids(dir: &Path) -> Vec<i32> {
        std::fs::read_to_string(dir.join("fake-lsp.pid"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.trim().parse().ok())
            .collect()
    }

    fn alive(pid: i32) -> bool {
        std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    fn wait_dead(pid: i32) -> bool {
        let until = Instant::now() + Duration::from_secs(10);
        while Instant::now() < until {
            if !alive(pid) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    /// Test 6: no docs for the interval stops the server; opening a doc
    /// restarts it and its diagnostics still arrive; a server with an
    /// open doc stays up however long it's been.
    #[test]
    fn idle_servers_stop_and_restart_on_open() {
        if !have_python() {
            eprintln!("skipped: no python3");
            return;
        }
        let rt = tokio::runtime::Runtime::new().unwrap();
        let m = manager(&rt);
        let dir = scratch("cycle");
        let file = dir.join("a.fake");
        std::fs::write(&file, "x\n").unwrap();

        let mut doc = m.open_doc(&file, "x\n").expect("doc opens");
        assert!(wait_diags(&mut doc), "diagnostics on first open");
        assert_eq!(m.running_servers(), 1);
        let first = pids(&dir);
        assert_eq!(first.len(), 1, "one server started");

        // An open doc keeps it alive, however far in the future.
        let far = Instant::now() + Duration::from_secs(3600);
        assert_eq!(m.reap_idle(far), 0);
        assert_eq!(m.running_servers(), 1);

        // Closed, but not idle long enough yet.
        drop(doc);
        assert_eq!(m.reap_idle(Instant::now() + Duration::from_secs(60)), 0);
        assert_eq!(m.running_servers(), 1);

        // Idle past the interval: stopped, and the process is gone.
        assert_eq!(m.reap_idle(Instant::now() + Duration::from_secs(601)), 1);
        assert_eq!(m.running_servers(), 0);
        assert!(wait_dead(first[0]), "server process exited");

        // Reopen: a fresh server, and diagnostics still arrive.
        let mut doc = m.open_doc(&file, "x\n").expect("doc reopens");
        assert!(wait_diags(&mut doc), "diagnostics after restart");
        assert_eq!(m.running_servers(), 1);
        let all = pids(&dir);
        assert_eq!(all.len(), 2, "restarted once");
        assert_ne!(all[0], all[1]);
        drop(doc);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Zero (or unset) means never.
    #[test]
    fn zero_interval_never_reaps() {
        if !have_python() {
            eprintln!("skipped: no python3");
            return;
        }
        let rt = tokio::runtime::Runtime::new().unwrap();
        let m = manager(&rt);
        m.set_idle_shutdown(Some(Duration::ZERO));
        assert_eq!(m.idle_shutdown(), None);
        let dir = scratch("never");
        let file = dir.join("a.fake");
        std::fs::write(&file, "x\n").unwrap();
        let mut doc = m.open_doc(&file, "x\n").unwrap();
        assert!(wait_diags(&mut doc));
        drop(doc);
        assert_eq!(
            m.reap_idle(Instant::now() + Duration::from_secs(1 << 20)),
            0
        );
        assert_eq!(m.running_servers(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Two docs on one server: closing one leaves it busy.
    #[test]
    fn a_server_with_one_doc_left_stays() {
        if !have_python() {
            eprintln!("skipped: no python3");
            return;
        }
        let rt = tokio::runtime::Runtime::new().unwrap();
        let m = manager(&rt);
        let dir = scratch("two");
        let (a, b) = (dir.join("a.fake"), dir.join("b.fake"));
        std::fs::write(&a, "x\n").unwrap();
        std::fs::write(&b, "y\n").unwrap();
        let da = m.open_doc(&a, "x\n").unwrap();
        let mut db = m.open_doc(&b, "y\n").unwrap();
        assert!(wait_diags(&mut db));
        drop(da);
        assert_eq!(m.reap_idle(Instant::now() + Duration::from_secs(3600)), 0);
        assert_eq!(m.running_servers(), 1);
        drop(db);
        assert_eq!(m.reap_idle(Instant::now() + Duration::from_secs(3600)), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod sync_tests {
    //! Incremental sync and inlay hints against fake servers (Python
    //! scripts that log every message they get to `lsp-log.jsonl` in
    //! their root). Skipped without `python3`.
    use super::*;

    /// `SYNC` and `INLAY` are filled per test.
    const SERVER: &str = r#"
import sys, json
inp, out = sys.stdin.buffer, sys.stdout.buffer
log = open('lsp-log.jsonl', 'a')
def send(msg):
    b = json.dumps(msg).encode()
    out.write(b'Content-Length: %d\r\n\r\n' % len(b) + b)
    out.flush()
while True:
    headers = {}
    while True:
        line = inp.readline()
        if not line:
            sys.exit(0)
        line = line.strip()
        if not line:
            break
        k, v = line.split(b':', 1)
        headers[k.strip().lower()] = v.strip()
    body = json.loads(inp.read(int(headers[b'content-length'])))
    m = body.get('method')
    log.write(json.dumps({'method': m, 'params': body.get('params')}) + '\n')
    log.flush()
    if m == 'initialize':
        caps = {'textDocumentSync': SYNC}
        if INLAY:
            caps['inlayHintProvider'] = True
        send({'jsonrpc': '2.0', 'id': body['id'], 'result': {'capabilities': caps}})
    elif m == 'textDocument/inlayHint':
        send({'jsonrpc': '2.0', 'id': body['id'], 'result': [
            {'position': {'line': 0, 'character': 5}, 'label': ': i32', 'kind': 1}]})
    elif m == 'exit':
        sys.exit(0)
    elif 'id' in body:
        send({'jsonrpc': '2.0', 'id': body['id'], 'result': None})
"#;

    fn have_python() -> bool {
        std::process::Command::new("python3")
            .arg("-c")
            .arg("pass")
            .status()
            .is_ok_and(|s| s.success())
    }

    fn manager(rt: &tokio::runtime::Runtime, sync: u8, inlay: bool) -> LspManager {
        let script = SERVER
            .replace("SYNC", &sync.to_string())
            .replace("INLAY", if inlay { "True" } else { "False" });
        let script: &'static str = Box::leak(script.into_boxed_str());
        let args: &'static [&'static str] = Box::leak(Box::new(["-c", script]));
        let mut m = LspManager::new(rt.handle().clone());
        m.spec_override = Some(ServerSpec {
            language_id: "fake",
            program: "python3",
            args,
            root_markers: &[],
        });
        m
    }

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("kludge-lsp-sync-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::canonicalize(dir).unwrap()
    }

    /// The messages the server logged, as `(method, params JSON)`.
    fn log(dir: &Path) -> Vec<String> {
        std::fs::read_to_string(dir.join("lsp-log.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(String::from)
            .collect()
    }

    fn method_lines(dir: &Path, method: &str) -> Vec<String> {
        let tag = format!("\"method\": \"{method}\"");
        log(dir).into_iter().filter(|l| l.contains(&tag)).collect()
    }

    /// Wait (on the log the server writes; 60 s hang-catcher) until it
    /// holds `n` messages called `method`.
    fn wait_for(dir: &Path, method: &str, n: usize) -> Vec<String> {
        let until = Instant::now() + Duration::from_secs(60);
        loop {
            let got = method_lines(dir, method);
            if got.len() >= n || Instant::now() >= until {
                return got;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn wait_started(doc: &LspDoc) {
        let until = Instant::now() + Duration::from_secs(60);
        while doc.syncs_incrementally().is_none() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn the_edit_between_two_texts_is_one_range() {
        let (r, t) =
            text_edit_between("let a = 1;\nlet b = 2;\n", "let a = 1;\nlet bb = 2;\n").unwrap();
        assert_eq!((r.start.line, r.start.character), (1, 5));
        assert_eq!((r.end.line, r.end.character), (1, 5));
        assert_eq!(t, "b");
        // The minimal range: `two\nthree` -> `three` shares the `t`.
        let (r, t) = text_edit_between("one\ntwo\nthree", "one\nthree").unwrap();
        assert_eq!(
            (r.start.line, r.start.character, r.end.line, r.end.character),
            (1, 1, 2, 1)
        );
        assert_eq!(t, "");
        let (r, t) = text_edit_between("a\nb\n", "a\nX\nb\n").unwrap();
        assert_eq!((r.start.line, r.start.character), (1, 0));
        assert_eq!((r.end.line, r.end.character), (1, 0));
        assert_eq!(t, "X\n");
        // UTF-16 columns: the crab is two units.
        let (r, _) = text_edit_between("\u{1f980}x", "\u{1f980}y").unwrap();
        assert_eq!(r.start.character, 2);
        assert!(text_edit_between("same", "same").is_none());
    }

    /// The spliced form answers exactly what `text_edit_between` does on
    /// the whole texts, for random splices at row starts and row ends
    /// (repeated rows, multi-byte and astral characters, empty texts).
    #[test]
    fn the_spliced_edit_is_the_whole_text_edit() {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n.max(1) as u64) as usize
        };
        let pieces = ["ab", "a", "", "\u{e9}", "\u{1f980}", "x y", "ab"];
        for _ in 0..20_000 {
            let rows: Vec<String> = (0..next(5))
                .map(|_| (0..next(3)).map(|_| pieces[next(pieces.len())]).collect())
                .collect();
            let old = rows.join("\n");
            // Byte offsets where a row starts, and where one ends.
            let mut cuts = vec![0];
            for (i, b) in old.bytes().enumerate() {
                if b == b'\n' {
                    cuts.push(i);
                    cuts.push(i + 1);
                }
            }
            cuts.push(old.len());
            let lo = cuts[next(cuts.len())];
            let his: Vec<usize> = cuts.iter().copied().filter(|&c| c >= lo).collect();
            let hi = his[next(his.len())];
            let rep: String = (0..next(4))
                .map(|_| {
                    let p = pieces[next(pieces.len())];
                    if next(3) == 0 {
                        format!("{p}\n")
                    } else {
                        p.to_string()
                    }
                })
                .collect();
            let new = format!("{}{}{}", &old[..lo], rep, &old[hi..]);
            let head = &old[..lo];
            let lo_pos = Position {
                line: head.matches('\n').count() as u32,
                character: head
                    .rsplit('\n')
                    .next()
                    .unwrap_or("")
                    .chars()
                    .map(|c| c.len_utf16() as u32)
                    .sum(),
            };
            assert_eq!(
                text_edit_spliced(&old, lo, hi, &rep, lo_pos),
                text_edit_between(&old, &new),
                "{old:?} [{lo}..{hi}] <- {rep:?}"
            );
        }
    }

    #[test]
    fn a_known_edit_builds_the_whole_text_only_for_a_full_sync_server() {
        if !have_python() {
            eprintln!("skipped: no python3");
            return;
        }
        let rt = tokio::runtime::Runtime::new().unwrap();
        for (sync, ranged) in [(2u8, true), (1u8, false)] {
            let dir = scratch(&format!("known{sync}"));
            let file = dir.join("a.fake");
            std::fs::write(&file, "fn a() {}\n").unwrap();
            let m = manager(&rt, sync, false);
            let mut doc = m.open_doc(&file, "fn a() {}\n").unwrap();
            wait_started(&doc);
            assert!(doc.wants_changes());
            let old = "fn a() {}\n";
            let edit = text_edit_spliced(old, 0, old.len(), "fn ab() {}\n", Position::default());
            let mut built = false;
            doc.did_change_known(edit, || {
                built = true;
                "fn ab() {}\n".to_string()
            });
            assert_eq!(built, !ranged, "sync {sync}: the whole text built");
            let got = wait_for(&dir, "textDocument/didChange", 1);
            assert_eq!(got.len(), 1, "sync {sync}: {got:?}");
            if ranged {
                assert!(got[0].contains("\"text\": \"b\""), "{}", got[0]);
                assert!(got[0].contains("\"character\": 4"), "{}", got[0]);
            } else {
                assert!(got[0].contains("\"text\": \"fn ab() {}\\n\""), "{}", got[0]);
            }
            // No change, nothing sent.
            doc.did_change_known(None, || unreachable!());
            drop(doc);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn incremental_servers_get_ranges_and_full_ones_the_text() {
        if !have_python() {
            eprintln!("skipped: no python3");
            return;
        }
        let rt = tokio::runtime::Runtime::new().unwrap();
        for (sync, ranged) in [(2u8, true), (1u8, false)] {
            let dir = scratch(&format!("kind{sync}"));
            let file = dir.join("a.fake");
            std::fs::write(&file, "fn a() {}\n").unwrap();
            let m = manager(&rt, sync, false);
            let mut doc = m.open_doc(&file, "fn a() {}\n").unwrap();
            wait_started(&doc);
            assert_eq!(doc.syncs_incrementally(), Some(ranged));
            doc.did_change_edit("fn a() {}\n", "fn ab() {}\n");
            let got = wait_for(&dir, "textDocument/didChange", 1);
            assert_eq!(got.len(), 1, "sync {sync}: {got:?}");
            if ranged {
                assert!(got[0].contains("\"text\": \"b\""), "{}", got[0]);
                assert!(got[0].contains("\"range\""), "{}", got[0]);
                assert!(got[0].contains("\"character\": 4"), "{}", got[0]);
            } else {
                assert!(got[0].contains("\"text\": \"fn ab() {}\\n\""), "{}", got[0]);
                assert!(!got[0].contains("\"range\""), "{}", got[0]);
            }
            drop(doc);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn inlay_hints_only_go_to_a_server_that_has_them() {
        if !have_python() {
            eprintln!("skipped: no python3");
            return;
        }
        let rt = tokio::runtime::Runtime::new().unwrap();
        // With the capability: asked, answered.
        let dir = scratch("inlay-yes");
        let file = dir.join("a.fake");
        std::fs::write(&file, "let x = 1;\n").unwrap();
        let m = manager(&rt, 1, true);
        let mut doc = m.open_doc(&file, "let x = 1;\n").unwrap();
        wait_started(&doc);
        assert_eq!(doc.supports_inlay_hints(), Some(true));
        assert!(doc.request_inlay_hints(0, 1));
        let until = Instant::now() + Duration::from_secs(60);
        let reply = loop {
            if let Some(r) = doc.poll_inlay_hints() {
                break r;
            }
            assert!(Instant::now() < until, "no inlay answer");
            std::thread::sleep(Duration::from_millis(20));
        };
        match reply {
            LspReply::Ok(h) => assert_eq!(h.len(), 1),
            other => panic!("{other:?}"),
        }
        drop(doc);
        let _ = std::fs::remove_dir_all(&dir);

        // Without it: nothing is sent at all.
        let dir = scratch("inlay-no");
        let file = dir.join("a.fake");
        std::fs::write(&file, "let x = 1;\n").unwrap();
        let m = manager(&rt, 1, false);
        let mut doc = m.open_doc(&file, "let x = 1;\n").unwrap();
        wait_started(&doc);
        assert_eq!(doc.supports_inlay_hints(), Some(false));
        assert!(!doc.request_inlay_hints(0, 1));
        // A later message proves the server has read everything before it.
        doc.did_change("let y = 1;\n".into());
        let _ = wait_for(&dir, "textDocument/didChange", 1);
        assert!(
            method_lines(&dir, "textDocument/inlayHint").is_empty(),
            "no inlayHint request reached the server"
        );
        drop(doc);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// A server whose binary is not installed: every go-to request answers
/// `NoServer` naming it - never silence.
#[cfg(test)]
mod goto_tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn a_missing_server_binary_is_named_in_the_answer() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let mut m = LspManager::new(rt.handle().clone());
        m.set_spec_override(Some(ServerSpec {
            language_id: "fake",
            program: "kludge-no-such-language-server",
            args: &[],
            root_markers: &[],
        }));
        let dir = std::env::temp_dir().join(format!("kludge-lsp-missing-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.py");
        std::fs::write(&file, "x\n").unwrap();
        let mut doc = m
            .open_doc(&file, "x\n")
            .expect("a doc, even with no server");
        // The spawn fails on the runtime; wait for it (60 s hang-catcher).
        let until = Instant::now() + Duration::from_secs(60);
        while doc.server_failure().is_none() {
            assert!(Instant::now() < until, "the spawn never failed");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            doc.server_failure().as_deref(),
            Some("kludge-no-such-language-server not on PATH")
        );
        for kind in [
            Goto::Definition,
            Goto::Declaration,
            Goto::TypeDefinition,
            Goto::Implementation,
        ] {
            doc.request_goto(kind, 0, 0);
            let (k, r) = doc.poll_goto().expect("answered at once");
            assert_eq!(k, kind);
            assert_eq!(
                r,
                LspReply::NoServer("kludge-no-such-language-server not on PATH".into())
            );
            assert!(doc.poll_goto().is_none(), "one answer per request");
        }
        // A file opened after the failure still gets a doc that can say
        // why (the spawn is tried again, and fails again).
        let other = dir.join("b.py");
        std::fs::write(&other, "y\n").unwrap();
        let doc2 = m.open_doc(&other, "y\n").expect("a doc after the failure");
        while doc2.server_failure().is_none() {
            assert!(Instant::now() < until, "the second spawn never failed");
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(doc2);
        drop(doc);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_goto_capabilities_are_read_from_initialize() {
        use lsp_types::{
            DeclarationCapability, ImplementationProviderCapability, OneOf, ServerCapabilities,
            TypeDefinitionProviderCapability,
        };
        let mut caps = ServerCapabilities::default();
        for c in [
            Cap::Definition,
            Cap::Declaration,
            Cap::TypeDefinition,
            Cap::Implementation,
        ] {
            assert!(!advertises(&caps, c), "{c:?} absent means no");
        }
        caps.definition_provider = Some(OneOf::Left(true));
        caps.declaration_provider = Some(DeclarationCapability::Simple(false));
        caps.type_definition_provider = Some(TypeDefinitionProviderCapability::Simple(true));
        caps.implementation_provider = Some(ImplementationProviderCapability::Simple(true));
        assert!(advertises(&caps, Cap::Definition));
        assert!(!advertises(&caps, Cap::Declaration));
        assert!(advertises(&caps, Cap::TypeDefinition));
        assert!(advertises(&caps, Cap::Implementation));
        assert_eq!(Goto::TypeDefinition.label(), "type definition");
        // A link answer is its target's selection range.
        let uri = Url::parse("file:///tmp/x.py").unwrap();
        let r = |l| Range {
            start: Position {
                line: l,
                character: 1,
            },
            end: Position {
                line: l,
                character: 2,
            },
        };
        let links = lsp_types::GotoDefinitionResponse::Link(vec![lsp_types::LocationLink {
            origin_selection_range: None,
            target_uri: uri.clone(),
            target_range: r(3),
            target_selection_range: r(4),
        }]);
        assert_eq!(
            goto_locations(Some(links)),
            vec![Location { uri, range: r(4) }]
        );
        assert!(goto_locations(None).is_empty(), "null is none");
    }
}

/// 7.1.1: a test never writes the real `~/.kludge`. Language-server
/// stderr from tests went to `~/.kludge/dap.log` until the path became
/// one only `main` installs.
#[cfg(test)]
mod stderr_log_tests {
    use std::path::{Path, PathBuf};

    fn sources(dir: &Path, out: &mut Vec<(PathBuf, String)>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                sources(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                let text = std::fs::read_to_string(&p).unwrap_or_default();
                out.push((p, text));
            }
        }
    }

    #[test]
    fn a_test_binary_has_no_stderr_log_and_only_main_installs_one() {
        assert_eq!(super::stderr_log(), None, "nothing installs it in a test");
        let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let mut files = Vec::new();
        for c in std::fs::read_dir(crates).unwrap().flatten() {
            let src = c.path().join("src");
            if src.is_dir() {
                sources(&src, &mut files);
            }
        }
        // Split so this file's own test does not match itself.
        let call = ["set_stderr", "_log("].concat();
        let mut callers: Vec<String> = files
            .iter()
            .filter(|(p, text)| {
                !p.ends_with("kludge-lsp/src/lib.rs")
                    && text
                        .lines()
                        .any(|l| l.contains(&call) && !l.trim_start().starts_with("//"))
            })
            .map(|(p, _)| p.strip_prefix(crates).unwrap().display().to_string())
            .collect();
        callers.sort();
        assert_eq!(callers, vec!["kludge-core/src/main.rs".to_string()]);
        // No path of this crate's own is built from the home directory.
        let home = ["home", "_dir("].concat();
        for (p, text) in &files {
            if p.strip_prefix(crates)
                .is_ok_and(|r| r.starts_with("kludge-lsp"))
            {
                assert!(
                    !text.contains(&home),
                    "{} builds a path from the home",
                    p.display()
                );
            }
        }
    }
}
