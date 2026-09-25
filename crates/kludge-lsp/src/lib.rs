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
    sync::{Arc, Mutex, mpsc as std_mpsc},
};

use lsp_types::{
    CodeActionOrCommand, CodeActionResponse, CompletionItem, CompletionResponse, Diagnostic,
    FoldingRange, GotoDefinitionResponse, Hover, Location, Position, Range, SignatureHelp, Url,
};
use tokio::runtime::Handle;

mod lang;
mod server;

pub use lang::{server_for_ext, workspace_root};

use server::{ServerCmd, ServerHandle, spawn_server};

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

/// Holds one LSP server per (language_id, workspace_root) pair, lazily
/// started.
pub struct LspManager {
    rt: Handle,
    servers: Mutex<HashMap<(String, PathBuf), ServerHandle>>,
    /// Open documents, refcounted by URI. The LSP spec allows exactly
    /// one `didOpen` per URI per server, and the server tracks one
    /// version sequence for it — so when several views hold the same
    /// file (two editor splits, or two attached daemon clients) they
    /// must share one open and one version counter rather than each
    /// running their own.
    docs: DocRegistry,
}

impl LspManager {
    pub fn new(rt: Handle) -> Self {
        Self {
            rt,
            servers: Mutex::new(HashMap::new()),
            docs: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Try to open `path` against the right LSP. Returns `None` if no server
    /// is configured or available for the file's extension.
    pub fn open_doc(&self, path: &Path, text: &str) -> Option<LspDoc> {
        let ext = path.extension()?.to_str()?.to_lowercase();
        let spec = server_for_ext(&ext)?;
        let root = workspace_root(path, spec.root_markers);

        let key = (spec.language_id.to_string(), root.clone());
        let mut servers = self.servers.lock().unwrap_or_else(|e| e.into_inner());
        let handle = servers
            .entry(key)
            .or_insert_with(|| spawn_server(&self.rt, spec.clone(), root.clone()))
            .clone();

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

        Some(LspDoc {
            handle,
            uri,
            docs: self.docs.clone(),
            diag_rx,
            last_diags: Vec::new(),
            completion_rx: None,
            hover_rx: None,
            definition_rx: None,
            sig_help_rx: None,
            code_action_rx: None,
            folding_rx: None,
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
    diag_rx: std_mpsc::Receiver<Vec<Diagnostic>>,
    last_diags: Vec<Diagnostic>,
    completion_rx: Option<std_mpsc::Receiver<Option<CompletionResponse>>>,
    hover_rx: Option<std_mpsc::Receiver<Option<Hover>>>,
    definition_rx: Option<std_mpsc::Receiver<Option<GotoDefinitionResponse>>>,
    sig_help_rx: Option<std_mpsc::Receiver<Option<SignatureHelp>>>,
    code_action_rx: Option<std_mpsc::Receiver<Option<CodeActionResponse>>>,
    folding_rx: Option<std_mpsc::Receiver<Option<Vec<FoldingRange>>>>,
}

impl LspDoc {
    pub fn did_change(&mut self, text: String) {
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

    pub fn poll_hover(&mut self) -> Option<Hover> {
        let rx = self.hover_rx.as_ref()?;
        let resp = match rx.try_recv() {
            Ok(r) => r,
            Err(_) => return None,
        };
        self.hover_rx = None;
        resp
    }

    /// Fire `textDocument/definition` at `(line, character)`.
    pub fn request_definition(&mut self, line: u32, character: u32) {
        let (tx, rx) = std_mpsc::channel();
        if self
            .handle
            .cmd_tx
            .send(ServerCmd::Definition {
                uri: self.uri.clone(),
                position: Position { line, character },
                response_tx: tx,
            })
            .is_ok()
        {
            self.definition_rx = Some(rx);
        }
    }

    /// Non-blocking poll. Flattens `Scalar` / `Array` / `Link` into a
    /// uniform `Vec<Location>` so the editor doesn't care which form
    /// the server returned.
    pub fn poll_definition(&mut self) -> Option<Vec<Location>> {
        let rx = self.definition_rx.as_ref()?;
        let resp = match rx.try_recv() {
            Ok(r) => r,
            Err(_) => return None,
        };
        self.definition_rx = None;
        let locs = match resp? {
            GotoDefinitionResponse::Scalar(loc) => vec![loc],
            GotoDefinitionResponse::Array(v) => v,
            GotoDefinitionResponse::Link(links) => links
                .into_iter()
                .map(|l| Location {
                    uri: l.target_uri,
                    range: l.target_selection_range,
                })
                .collect(),
        };
        Some(locs)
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
    }
}
