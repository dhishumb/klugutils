use std::{
    collections::HashMap,
    ops::ControlFlow,
    path::PathBuf,
    process::Stdio,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU8, Ordering},
        mpsc as std_mpsc,
    },
    time::Duration,
};

use async_lsp::{
    LanguageServer, ServerSocket,
    concurrency::ConcurrencyLayer,
    panic::CatchUnwindLayer,
    router::Router,
    tracing::TracingLayer,
};
use lsp_types::{
    ClientCapabilities, CodeActionClientCapabilities, CodeActionContext, CodeActionParams,
    CodeActionResponse, CompletionClientCapabilities, CompletionParams, CompletionResponse,
    DidChangeTextDocumentParams, DidCloseTextDocumentParams, DidOpenTextDocumentParams,
    FoldingRange, FoldingRangeClientCapabilities, FoldingRangeParams,
    FoldingRangeProviderCapability, GotoCapability, GotoDefinitionParams, GotoDefinitionResponse,
    Hover, HoverClientCapabilities, HoverParams, InitializeParams, InitializedParams, MarkupKind,
    PartialResultParams, Position, PublishDiagnosticsParams, Range, ServerCapabilities,
    SignatureHelp, SignatureHelpClientCapabilities, SignatureHelpContext, SignatureHelpParams,
    SignatureHelpTriggerKind, TextDocumentClientCapabilities, TextDocumentContentChangeEvent,
    TextDocumentIdentifier, TextDocumentItem, TextDocumentPositionParams, Url,
    VersionedTextDocumentIdentifier, WorkDoneProgressParams, WorkspaceFolder,
};
use lsp_types::{
    DeclarationCapability, ImplementationProviderCapability, TypeDefinitionProviderCapability,
};
use tokio::{process::Command, runtime::Handle, sync::mpsc};
use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};
use tower::ServiceBuilder;

use super::lang::ServerSpec;
use super::{LspReply, SymbolEntry};
use lsp_types::{
    DocumentFormattingParams, DocumentSymbol, DocumentSymbolClientCapabilities,
    DocumentSymbolParams, DocumentSymbolResponse, DynamicRegistrationClientCapabilities,
    FormattingOptions, InlayHint, InlayHintClientCapabilities, InlayHintParams, Location, OneOf,
    ReferenceContext, ReferenceParams, TextDocumentSyncCapability, TextDocumentSyncKind,
    RenameClientCapabilities, RenameParams, SymbolInformation, SymbolKind, TextEdit,
    WorkspaceClientCapabilities, WorkspaceEdit, WorkspaceEditClientCapabilities,
    WorkspaceSymbolClientCapabilities, WorkspaceSymbolParams, WorkspaceSymbolResponse,
};


/// Commands the editor sends into a per-server actor.
pub enum ServerCmd {
    DidOpen {
        uri: Url,
        text: String,
        language_id: String,
        diag_tx: std_mpsc::Sender<Vec<lsp_types::Diagnostic>>,
    },
    /// Attach another diagnostics listener to a URI that is already
    /// open. Sent instead of [`ServerCmd::DidOpen`] when a second view
    /// opens the same file — the LSP spec allows exactly one
    /// `didOpen` per URI, so re-sending one would desync the server's
    /// document state.
    Subscribe {
        uri: Url,
        diag_tx: std_mpsc::Sender<Vec<lsp_types::Diagnostic>>,
    },
    /// `text` is the whole new document; `edit`, when the sender knows
    /// it, the one changed range (in the old text) and what replaced it.
    /// The actor sends the range to a server that syncs incrementally,
    /// the full text otherwise.
    DidChange {
        uri: Url,
        text: String,
        version: i32,
        edit: Option<(Range, String)>,
    },
    /// `textDocument/inlayHint` for `range`. Answered `Unsupported` at
    /// once when the server has no `inlayHintProvider` (the doc side
    /// normally doesn't even send it then).
    InlayHints {
        uri: Url,
        range: Range,
        response_tx: std_mpsc::Sender<LspReply<Vec<InlayHint>>>,
    },
    DidClose {
        uri: Url,
    },
    Completion {
        uri: Url,
        position: Position,
        response_tx: std_mpsc::Sender<Option<CompletionResponse>>,
    },
    Hover {
        uri: Url,
        position: Position,
        response_tx: std_mpsc::Sender<Option<Hover>>,
    },
    /// `textDocument/definition` / `declaration` / `typeDefinition` /
    /// `implementation` (`kind`), flattened to locations. Answered
    /// `Unsupported` at once when the server has no such provider; a
    /// declaration falls back to the definition when only that is there.
    Goto {
        kind: Goto,
        uri: Url,
        position: Position,
        response_tx: std_mpsc::Sender<LspReply<Vec<Location>>>,
    },
    SignatureHelp {
        uri: Url,
        position: Position,
        trigger_char: Option<char>,
        response_tx: std_mpsc::Sender<Option<SignatureHelp>>,
    },
    CodeAction {
        uri: Url,
        range: Range,
        response_tx: std_mpsc::Sender<Option<CodeActionResponse>>,
    },
    /// `textDocument/foldingRange`. Answered with `None` straight away
    /// when the server didn't advertise `foldingRangeProvider`.
    FoldingRange {
        uri: Url,
        response_tx: std_mpsc::Sender<Option<Vec<FoldingRange>>>,
    },
    /// Idle for too long: `shutdown` + `exit`, then stop the actor (which
    /// drops — and so kills — the child if it hasn't exited).
    Shutdown,
    /// `textDocument/rename`.
    Rename {
        uri: Url,
        position: Position,
        new_name: String,
        response_tx: std_mpsc::Sender<LspReply<Option<WorkspaceEdit>>>,
    },
    /// `textDocument/references` (declaration included).
    References {
        uri: Url,
        position: Position,
        response_tx: std_mpsc::Sender<LspReply<Vec<Location>>>,
    },
    /// `textDocument/formatting`.
    Formatting {
        uri: Url,
        tab_size: u32,
        insert_spaces: bool,
        response_tx: std_mpsc::Sender<LspReply<Vec<TextEdit>>>,
    },
    /// `textDocument/documentSymbol`, flattened.
    DocumentSymbols {
        uri: Url,
        response_tx: std_mpsc::Sender<LspReply<Vec<SymbolEntry>>>,
    },
    /// `workspace/symbol`.
    WorkspaceSymbols {
        query: String,
        response_tx: std_mpsc::Sender<LspReply<Vec<SymbolEntry>>>,
    },
}

/// The optional requests a server may or may not provide.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cap {
    Rename,
    References,
    Formatting,
    DocumentSymbol,
    WorkspaceSymbol,
    InlayHint,
    Definition,
    Declaration,
    TypeDefinition,
    Implementation,
}

/// Which of the go-to requests (`gd` `gD` `gy`, `<leader> r i`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Goto {
    Definition,
    Declaration,
    TypeDefinition,
    Implementation,
}

impl Goto {
    /// The capability the request needs.
    pub fn cap(self) -> Cap {
        match self {
            Self::Definition => Cap::Definition,
            Self::Declaration => Cap::Declaration,
            Self::TypeDefinition => Cap::TypeDefinition,
            Self::Implementation => Cap::Implementation,
        }
    }

    /// The name the status line uses (`no definition for ...`).
    pub fn label(self) -> &'static str {
        self.cap().label()
    }
}

/// A go-to answer as locations: `Scalar`, `Array` and `Link` alike (a
/// link's target selection range); `null` is none.
pub fn goto_locations(resp: Option<GotoDefinitionResponse>) -> Vec<Location> {
    match resp {
        None => Vec::new(),
        Some(GotoDefinitionResponse::Scalar(loc)) => vec![loc],
        Some(GotoDefinitionResponse::Array(v)) => v,
        Some(GotoDefinitionResponse::Link(links)) => links
            .into_iter()
            .map(|l| Location {
                uri: l.target_uri,
                range: l.target_selection_range,
            })
            .collect(),
    }
}

impl Cap {
    /// The name the status line uses (`this server has no rename`).
    pub fn label(self) -> &'static str {
        match self {
            Self::Rename => "rename",
            Self::References => "references",
            Self::Formatting => "formatting",
            Self::DocumentSymbol => "document symbols",
            Self::WorkspaceSymbol => "workspace symbols",
            Self::InlayHint => "inlay hints",
            Self::Definition => "definition",
            Self::Declaration => "declaration",
            Self::TypeDefinition => "type definition",
            Self::Implementation => "implementation",
        }
    }
}

/// Whether the server syncs documents incrementally (`textDocumentSync`
/// as a kind or as options with `change`).
pub fn syncs_incrementally(caps: &ServerCapabilities) -> bool {
    match &caps.text_document_sync {
        Some(TextDocumentSyncCapability::Kind(k)) => *k == TextDocumentSyncKind::INCREMENTAL,
        Some(TextDocumentSyncCapability::Options(o)) => {
            o.change == Some(TextDocumentSyncKind::INCREMENTAL)
        }
        None => false,
    }
}

fn one_of<T>(o: &Option<OneOf<bool, T>>) -> bool {
    match o {
        None | Some(OneOf::Left(false)) => false,
        Some(_) => true,
    }
}

/// Whether `caps` (the `initialize` answer) offers `cap`.
pub fn advertises(caps: &ServerCapabilities, cap: Cap) -> bool {
    match cap {
        Cap::Rename => one_of(&caps.rename_provider),
        Cap::References => one_of(&caps.references_provider),
        Cap::Formatting => one_of(&caps.document_formatting_provider),
        Cap::DocumentSymbol => one_of(&caps.document_symbol_provider),
        Cap::WorkspaceSymbol => one_of(&caps.workspace_symbol_provider),
        Cap::InlayHint => one_of(&caps.inlay_hint_provider),
        Cap::Definition => one_of(&caps.definition_provider),
        Cap::Declaration => !matches!(
            caps.declaration_provider,
            None | Some(DeclarationCapability::Simple(false))
        ),
        Cap::TypeDefinition => !matches!(
            caps.type_definition_provider,
            None | Some(TypeDefinitionProviderCapability::Simple(false))
        ),
        Cap::Implementation => !matches!(
            caps.implementation_provider,
            None | Some(ImplementationProviderCapability::Simple(false))
        ),
    }
}

/// Flatten a `documentSymbol` answer (nested or flat) into rows.
pub fn flatten_symbols(uri: &Url, resp: DocumentSymbolResponse) -> Vec<SymbolEntry> {
    fn walk(out: &mut Vec<SymbolEntry>, uri: &Url, syms: Vec<DocumentSymbol>, depth: usize) {
        for s in syms {
            out.push(SymbolEntry {
                name: s.name,
                kind: kind_label(s.kind),
                depth,
                uri: uri.clone(),
                line: s.selection_range.start.line,
                character: s.selection_range.start.character,
                container: None,
            });
            if let Some(ch) = s.children {
                walk(out, uri, ch, depth + 1);
            }
        }
    }
    let mut out = Vec::new();
    match resp {
        DocumentSymbolResponse::Nested(v) => walk(&mut out, uri, v, 0),
        DocumentSymbolResponse::Flat(v) => out.extend(v.into_iter().map(info_entry)),
    }
    out
}

#[allow(deprecated)]
fn info_entry(s: SymbolInformation) -> SymbolEntry {
    SymbolEntry {
        name: s.name,
        kind: kind_label(s.kind),
        depth: 0,
        uri: s.location.uri,
        line: s.location.range.start.line,
        character: s.location.range.start.character,
        container: s.container_name,
    }
}

/// A short ASCII label for a symbol kind.
pub fn kind_label(k: SymbolKind) -> String {
    let s = match k {
        SymbolKind::FILE => "file",
        SymbolKind::MODULE => "mod",
        SymbolKind::NAMESPACE => "ns",
        SymbolKind::PACKAGE => "pkg",
        SymbolKind::CLASS => "class",
        SymbolKind::METHOD => "method",
        SymbolKind::PROPERTY => "prop",
        SymbolKind::FIELD => "field",
        SymbolKind::CONSTRUCTOR => "ctor",
        SymbolKind::ENUM => "enum",
        SymbolKind::INTERFACE => "trait",
        SymbolKind::FUNCTION => "fn",
        SymbolKind::VARIABLE => "var",
        SymbolKind::CONSTANT => "const",
        SymbolKind::STRUCT => "struct",
        SymbolKind::ENUM_MEMBER => "variant",
        SymbolKind::TYPE_PARAMETER => "type",
        _ => "sym",
    };
    s.to_string()
}

/// What the server told us about folding at `initialize`.
const FOLD_UNKNOWN: u8 = 0;
const FOLD_YES: u8 = 1;
const FOLD_NO: u8 = 2;

/// Whether a server's capabilities include `textDocument/foldingRange`.
pub fn advertises_folding(caps: &ServerCapabilities) -> bool {
    match &caps.folding_range_provider {
        None | Some(FoldingRangeProviderCapability::Simple(false)) => false,
        Some(_) => true,
    }
}

/// Subscriber map: per-URI sink for diagnostics.
/// Diagnostic subscribers per URI. A `Vec` rather than a single sender
/// because one document can be open in several views at once (two
/// editor tabs, or — under the daemon — two attached clients). The LSP
/// server publishes diagnostics once per URI; we fan them out.
type DiagSubs = Arc<Mutex<HashMap<Url, Vec<std_mpsc::Sender<Vec<lsp_types::Diagnostic>>>>>>;

#[derive(Clone)]
pub struct ServerHandle {
    pub cmd_tx: mpsc::UnboundedSender<ServerCmd>,
    /// `FOLD_*`: unknown until `initialize` answers.
    folding: Arc<AtomicU8>,
    /// `FOLD_*` for `inlayHintProvider`.
    inlay: Arc<AtomicU8>,
    /// `FOLD_*` for incremental text sync (`FOLD_YES` = incremental).
    sync: Arc<AtomicU8>,
    /// Why the server is not running: its binary could not be spawned
    /// (`pyright-langserver not on PATH`) or `initialize` failed. `None`
    /// while it is starting or running.
    failure: Arc<Mutex<Option<String>>>,
}

fn tri(v: &AtomicU8) -> Option<bool> {
    match v.load(Ordering::Relaxed) {
        FOLD_YES => Some(true),
        FOLD_NO => Some(false),
        _ => None,
    }
}

/// What the server answered to `initialize`, for the capability checks.
type Caps = Arc<Mutex<Option<ServerCapabilities>>>;

impl ServerHandle {
    /// `Some(false)` once the server said it can't fold; `None` while
    /// it's still starting.
    pub fn supports_folding(&self) -> Option<bool> {
        tri(&self.folding)
    }

    /// `Some(true)` once the server advertised `inlayHintProvider`;
    /// `None` while it's still starting.
    pub fn supports_inlay_hints(&self) -> Option<bool> {
        tri(&self.inlay)
    }

    /// `Some(true)` when the server syncs incrementally.
    pub fn syncs_incrementally(&self) -> Option<bool> {
        tri(&self.sync)
    }

    /// Why the server is not running (its binary is missing, or it
    /// failed to start); `None` while it is starting or running.
    pub fn failure(&self) -> Option<String> {
        self.failure
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

/// The one-line reason a server could not be spawned.
fn spawn_failure(program: &str, e: &std::io::Error) -> String {
    if e.kind() == std::io::ErrorKind::NotFound {
        format!("{program} not on PATH")
    } else {
        format!("{program}: {e}")
    }
}

/// Spawn an LSP server actor on the runtime. The returned handle is sync-safe.
pub fn spawn_server(rt: &Handle, spec: ServerSpec, root: PathBuf) -> ServerHandle {
    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<ServerCmd>();
    let subs: DiagSubs = Arc::new(Mutex::new(HashMap::new()));
    let folding = Arc::new(AtomicU8::new(FOLD_UNKNOWN));
    let folding_for_actor = folding.clone();
    let inlay = Arc::new(AtomicU8::new(FOLD_UNKNOWN));
    let inlay_for_actor = inlay.clone();
    let sync = Arc::new(AtomicU8::new(FOLD_UNKNOWN));
    let sync_for_actor = sync.clone();
    let caps: Caps = Arc::new(Mutex::new(None));
    let caps_for_actor = caps.clone();
    let failure: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let failure_for_actor = failure.clone();

    let subs_for_router = subs.clone();
    rt.spawn(async move {
        let (mainloop, mut server) = async_lsp::MainLoop::new_client(move |_server| {
            let mut router = Router::new(());
            router.notification::<lsp_types::notification::PublishDiagnostics>(
                move |_, params: PublishDiagnosticsParams| {
                    let mut map = subs_for_router.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(txs) = map.get_mut(&params.uri) {
                        // Retain only live subscribers — a view that
                        // dropped its `LspDoc` between publishes leaves
                        // a closed receiver behind.
                        txs.retain(|tx| tx.send(params.diagnostics.clone()).is_ok());
                        if txs.is_empty() {
                            map.remove(&params.uri);
                        }
                    }
                    ControlFlow::Continue(())
                },
            );
            ServiceBuilder::new()
                .layer(TracingLayer::default())
                .layer(CatchUnwindLayer::default())
                .layer(ConcurrencyLayer::default())
                .service(router)
        });

        // 8.2: at the background class on macOS (`spawn_qos`); a server
        // not on PATH is spawned as asked, so it fails as it always did.
        let (program, args) = crate::spawn_qos::launch(spec.program, spec.args);
        let mut child = match Command::new(program)
            .args(args)
            .current_dir(&root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            // Capture stderr so we can route fatal startup errors
            // (typescript-language-server's "node not found", e.g.)
            // to ~/.kludge/dap.log instead of /dev/null. Helps the
            // user diagnose why LSP didn't come up without a global
            // tracing dance.
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
        {
            Ok(c) => c,
            Err(e) => {
                // Set before the actor (and so `cmd_rx`) goes, so a
                // request that finds the channel closed can name it.
                *failure_for_actor.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some(spawn_failure(spec.program, &e));
                return;
            }
        };
        let stdout = child.stdout.take().unwrap().compat();
        let stdin = child.stdin.take().unwrap();
        let stdin_writer = stdin_to_async_write(stdin);

        // Drain stderr → dap.log with a per-server prefix. Best-
        // effort: any error tearing this down is silently ignored.
        if let Some(stderr) = child.stderr.take() {
            let program = spec.program.to_string();
            tokio::spawn(async move {
                use tokio::io::{AsyncBufReadExt, BufReader};
                let mut reader = BufReader::new(stderr).lines();
                // 7.1.1: the path `main` installed (`set_stderr_log`); a
                // test binary installs none, so its servers' stderr is
                // drained and dropped - never the real `~/.kludge`.
                let log_path = crate::stderr_log();
                while let Ok(Some(line)) = reader.next_line().await {
                    let Some(log_path) = &log_path else { continue };
                    // 7.1: stamped like the DAP trace (the retention trim
                    // dates every line), plain text, `0600`, under the log
                    // writers' lock.
                    let stamp = kludge_log::stamp(std::time::SystemTime::now());
                    let text = kludge_log::strip_ansi(&line);
                    let _ = kludge_log::append(
                        log_path,
                        &format!("[{stamp}] [lsp:{program}] {text}\n"),
                    );
                }
            });
        }

        // Wrap run_buffered in catch_unwind. async-lsp 0.2.4 panics
        // with `Sender is alive` when its internal rx returns None
        // — happens when the LSP server child exits before we tear
        // mainloop down cleanly (typescript-language-server is the
        // canary). The panic would normally kill kludge entirely.
        // Catching here keeps the editor alive; this LSP session is
        // dead, but the rest of kludge continues running. The user
        // sees the buffer without LSP-driven diagnostics / hover /
        // completion, which is the same behaviour as if the binary
        // wasn't on PATH.
        use futures::FutureExt;
        tokio::spawn(async move {
            let fut = std::panic::AssertUnwindSafe(
                mainloop.run_buffered(stdout, stdin_writer),
            );
            let _ = fut.catch_unwind().await;
        });

        match init_server(&mut server, &root).await {
            Ok(c) => {
                let v = if advertises_folding(&c) {
                    FOLD_YES
                } else {
                    FOLD_NO
                };
                folding_for_actor.store(v, Ordering::Relaxed);
                let yes = |b: bool| if b { FOLD_YES } else { FOLD_NO };
                inlay_for_actor.store(yes(advertises(&c, Cap::InlayHint)), Ordering::Relaxed);
                sync_for_actor.store(yes(syncs_incrementally(&c)), Ordering::Relaxed);
                *caps_for_actor.lock().unwrap_or_else(|e| e.into_inner()) = Some(c);
            }
            Err(e) => {
                folding_for_actor.store(FOLD_NO, Ordering::Relaxed);
                inlay_for_actor.store(FOLD_NO, Ordering::Relaxed);
                sync_for_actor.store(FOLD_NO, Ordering::Relaxed);
                *failure_for_actor.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some(format!("{} did not start: {e}", spec.program));
                return;
            }
        }
        run_actor(server, &mut cmd_rx, subs, folding_for_actor, caps_for_actor).await;
        // Give a server that got `exit` a moment to leave on its own;
        // dropping `child` after that kills it (`kill_on_drop`).
        let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
    });

    ServerHandle {
        cmd_tx,
        folding,
        inlay,
        sync,
        failure,
    }
}

fn stdin_to_async_write(stdin: tokio::process::ChildStdin) -> impl futures::io::AsyncWrite {
    stdin.compat_write()
}

async fn init_server(
    server: &mut ServerSocket,
    root: &std::path::Path,
) -> Result<ServerCapabilities, async_lsp::Error> {
    let uri = Url::from_file_path(root).map_err(|()| async_lsp::Error::Protocol("bad root".into()))?;
    let caps = ClientCapabilities {
        text_document: Some(TextDocumentClientCapabilities {
            completion: Some(CompletionClientCapabilities::default()),
            hover: Some(HoverClientCapabilities {
                dynamic_registration: Some(false),
                content_format: Some(vec![MarkupKind::Markdown, MarkupKind::PlainText]),
            }),
            definition: Some(GotoCapability {
                dynamic_registration: Some(false),
                link_support: Some(false),
            }),
            declaration: Some(GotoCapability {
                dynamic_registration: Some(false),
                link_support: Some(false),
            }),
            type_definition: Some(GotoCapability {
                dynamic_registration: Some(false),
                link_support: Some(false),
            }),
            implementation: Some(GotoCapability {
                dynamic_registration: Some(false),
                link_support: Some(false),
            }),
            signature_help: Some(SignatureHelpClientCapabilities {
                dynamic_registration: Some(false),
                signature_information: None,
                context_support: Some(true),
            }),
            code_action: Some(CodeActionClientCapabilities {
                dynamic_registration: Some(false),
                code_action_literal_support: None,
                is_preferred_support: Some(true),
                disabled_support: Some(true),
                data_support: Some(false),
                resolve_support: None,
                honors_change_annotations: Some(false),
            }),
            folding_range: Some(FoldingRangeClientCapabilities {
                line_folding_only: Some(true),
                ..FoldingRangeClientCapabilities::default()
            }),
            rename: Some(RenameClientCapabilities {
                dynamic_registration: Some(false),
                prepare_support: Some(false),
                ..RenameClientCapabilities::default()
            }),
            references: Some(DynamicRegistrationClientCapabilities {
                dynamic_registration: Some(false),
            }),
            formatting: Some(DynamicRegistrationClientCapabilities {
                dynamic_registration: Some(false),
            }),
            document_symbol: Some(DocumentSymbolClientCapabilities {
                dynamic_registration: Some(false),
                hierarchical_document_symbol_support: Some(true),
                ..DocumentSymbolClientCapabilities::default()
            }),
            inlay_hint: Some(InlayHintClientCapabilities {
                dynamic_registration: Some(false),
                resolve_support: None,
            }),
            ..Default::default()
        }),
        workspace: Some(WorkspaceClientCapabilities {
            workspace_edit: Some(WorkspaceEditClientCapabilities {
                document_changes: Some(true),
                ..WorkspaceEditClientCapabilities::default()
            }),
            symbol: Some(WorkspaceSymbolClientCapabilities {
                dynamic_registration: Some(false),
                ..WorkspaceSymbolClientCapabilities::default()
            }),
            ..WorkspaceClientCapabilities::default()
        }),
        ..ClientCapabilities::default()
    };
    let result = server
        .initialize(InitializeParams {
            workspace_folders: Some(vec![WorkspaceFolder {
                uri: uri.clone(),
                name: root
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("root")
                    .to_string(),
            }]),
            capabilities: caps,
            ..InitializeParams::default()
        })
        .await?;
    server.initialized(InitializedParams {})?;
    Ok(result.capabilities)
}

async fn run_actor(
    mut server: ServerSocket,
    cmd_rx: &mut mpsc::UnboundedReceiver<ServerCmd>,
    subs: DiagSubs,
    folding: Arc<AtomicU8>,
    caps: Caps,
) {
    let offers = |cap: Cap| -> bool {
        caps.lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|c| advertises(c, cap))
    };
    while let Some(cmd) = cmd_rx.recv().await {
        match cmd {
            ServerCmd::Rename {
                uri,
                position,
                new_name,
                response_tx,
            } => {
                if !offers(Cap::Rename) {
                    let _ = response_tx.send(LspReply::Unsupported(Cap::Rename.label()));
                    continue;
                }
                let mut s = server.clone();
                tokio::spawn(async move {
                    let params = RenameParams {
                        text_document_position: TextDocumentPositionParams {
                            text_document: TextDocumentIdentifier { uri },
                            position,
                        },
                        new_name,
                        work_done_progress_params: WorkDoneProgressParams::default(),
                    };
                    let r = match s.rename(params).await {
                        Ok(v) => LspReply::Ok(v),
                        Err(e) => LspReply::Failed(e.to_string()),
                    };
                    let _ = response_tx.send(r);
                });
            }
            ServerCmd::References {
                uri,
                position,
                response_tx,
            } => {
                if !offers(Cap::References) {
                    let _ = response_tx.send(LspReply::Unsupported(Cap::References.label()));
                    continue;
                }
                let mut s = server.clone();
                tokio::spawn(async move {
                    let params = ReferenceParams {
                        text_document_position: TextDocumentPositionParams {
                            text_document: TextDocumentIdentifier { uri },
                            position,
                        },
                        work_done_progress_params: WorkDoneProgressParams::default(),
                        partial_result_params: PartialResultParams::default(),
                        context: ReferenceContext {
                            include_declaration: true,
                        },
                    };
                    let r = match s.references(params).await {
                        Ok(v) => LspReply::Ok(v.unwrap_or_default()),
                        Err(e) => LspReply::Failed(e.to_string()),
                    };
                    let _ = response_tx.send(r);
                });
            }
            ServerCmd::Formatting {
                uri,
                tab_size,
                insert_spaces,
                response_tx,
            } => {
                if !offers(Cap::Formatting) {
                    let _ = response_tx.send(LspReply::Unsupported(Cap::Formatting.label()));
                    continue;
                }
                let mut s = server.clone();
                tokio::spawn(async move {
                    let params = DocumentFormattingParams {
                        text_document: TextDocumentIdentifier { uri },
                        options: FormattingOptions {
                            tab_size,
                            insert_spaces,
                            ..FormattingOptions::default()
                        },
                        work_done_progress_params: WorkDoneProgressParams::default(),
                    };
                    let r = match s.formatting(params).await {
                        Ok(v) => LspReply::Ok(v.unwrap_or_default()),
                        Err(e) => LspReply::Failed(e.to_string()),
                    };
                    let _ = response_tx.send(r);
                });
            }
            ServerCmd::DocumentSymbols { uri, response_tx } => {
                if !offers(Cap::DocumentSymbol) {
                    let _ = response_tx.send(LspReply::Unsupported(Cap::DocumentSymbol.label()));
                    continue;
                }
                let mut s = server.clone();
                tokio::spawn(async move {
                    let params = DocumentSymbolParams {
                        text_document: TextDocumentIdentifier { uri: uri.clone() },
                        work_done_progress_params: WorkDoneProgressParams::default(),
                        partial_result_params: PartialResultParams::default(),
                    };
                    let r = match s.document_symbol(params).await {
                        Ok(v) => LspReply::Ok(v.map(|v| flatten_symbols(&uri, v)).unwrap_or_default()),
                        Err(e) => LspReply::Failed(e.to_string()),
                    };
                    let _ = response_tx.send(r);
                });
            }
            ServerCmd::WorkspaceSymbols { query, response_tx } => {
                if !offers(Cap::WorkspaceSymbol) {
                    let _ = response_tx.send(LspReply::Unsupported(Cap::WorkspaceSymbol.label()));
                    continue;
                }
                let mut s = server.clone();
                tokio::spawn(async move {
                    let params = WorkspaceSymbolParams {
                        query,
                        work_done_progress_params: WorkDoneProgressParams::default(),
                        partial_result_params: PartialResultParams::default(),
                    };
                    let r = match s.symbol(params).await {
                        Ok(Some(WorkspaceSymbolResponse::Flat(v))) => {
                            LspReply::Ok(v.into_iter().map(info_entry).collect())
                        }
                        Ok(Some(WorkspaceSymbolResponse::Nested(v))) => LspReply::Ok(
                            v.into_iter()
                                .map(|w| {
                                    let (uri, range) = match w.location {
                                        OneOf::Left(l) => (l.uri, Some(l.range)),
                                        OneOf::Right(u) => (u.uri, None),
                                    };
                                    SymbolEntry {
                                        name: w.name,
                                        kind: kind_label(w.kind),
                                        depth: 0,
                                        uri,
                                        line: range.map_or(0, |r| r.start.line),
                                        character: range.map_or(0, |r| r.start.character),
                                        container: w.container_name,
                                    }
                                })
                                .collect(),
                        ),
                        Ok(None) => LspReply::Ok(Vec::new()),
                        Err(e) => LspReply::Failed(e.to_string()),
                    };
                    let _ = response_tx.send(r);
                });
            }
            ServerCmd::Shutdown => {
                let _ = tokio::time::timeout(Duration::from_secs(2), server.shutdown(())).await;
                let _ = server.exit(());
                return;
            }
            ServerCmd::DidOpen {
                uri,
                text,
                language_id,
                diag_tx,
            } => {
                subs.lock()
                    .unwrap()
                    .entry(uri.clone())
                    .or_default()
                    .push(diag_tx);
                let _ = server.did_open(DidOpenTextDocumentParams {
                    text_document: TextDocumentItem {
                        uri,
                        language_id,
                        version: 0,
                        text,
                    },
                });
            }
            ServerCmd::Subscribe { uri, diag_tx } => {
                subs.lock().unwrap_or_else(|e| e.into_inner()).entry(uri).or_default().push(diag_tx);
            }
            ServerCmd::DidChange {
                uri,
                text,
                version,
                edit,
            } => {
                let incremental = caps
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .as_ref()
                    .is_some_and(syncs_incrementally);
                let change = match edit {
                    Some((range, new_text)) if incremental => TextDocumentContentChangeEvent {
                        range: Some(range),
                        range_length: None,
                        text: new_text,
                    },
                    _ => TextDocumentContentChangeEvent {
                        range: None,
                        range_length: None,
                        text,
                    },
                };
                let _ = server.did_change(DidChangeTextDocumentParams {
                    text_document: VersionedTextDocumentIdentifier { uri, version },
                    content_changes: vec![change],
                });
            }
            ServerCmd::InlayHints {
                uri,
                range,
                response_tx,
            } => {
                if !offers(Cap::InlayHint) {
                    let _ = response_tx.send(LspReply::Unsupported(Cap::InlayHint.label()));
                    continue;
                }
                let mut s = server.clone();
                tokio::spawn(async move {
                    let params = InlayHintParams {
                        work_done_progress_params: WorkDoneProgressParams::default(),
                        text_document: TextDocumentIdentifier { uri },
                        range,
                    };
                    let r = match s.inlay_hint(params).await {
                        Ok(v) => LspReply::Ok(v.unwrap_or_default()),
                        Err(e) => LspReply::Failed(e.to_string()),
                    };
                    let _ = response_tx.send(r);
                });
            }
            ServerCmd::DidClose { uri } => {
                subs.lock().unwrap_or_else(|e| e.into_inner()).remove(&uri);
                let _ = server.did_close(DidCloseTextDocumentParams {
                    text_document: TextDocumentIdentifier { uri },
                });
            }
            ServerCmd::Completion {
                uri,
                position,
                response_tx,
            } => {
                let mut s = server.clone();
                tokio::spawn(async move {
                    let params = CompletionParams {
                        text_document_position: TextDocumentPositionParams {
                            text_document: TextDocumentIdentifier { uri },
                            position,
                        },
                        work_done_progress_params: WorkDoneProgressParams::default(),
                        partial_result_params: PartialResultParams::default(),
                        context: None,
                    };
                    let result = s.completion(params).await.ok().flatten();
                    let _ = response_tx.send(result);
                });
            }
            ServerCmd::Hover {
                uri,
                position,
                response_tx,
            } => {
                let mut s = server.clone();
                tokio::spawn(async move {
                    let params = HoverParams {
                        text_document_position_params: TextDocumentPositionParams {
                            text_document: TextDocumentIdentifier { uri },
                            position,
                        },
                        work_done_progress_params: WorkDoneProgressParams::default(),
                    };
                    let result = s.hover(params).await.ok().flatten();
                    let _ = response_tx.send(result);
                });
            }
            ServerCmd::Goto {
                kind,
                uri,
                position,
                response_tx,
            } => {
                // `gD` on a server with no declarations is `gd`.
                let kind = if kind == Goto::Declaration
                    && !offers(Cap::Declaration)
                    && offers(Cap::Definition)
                {
                    Goto::Definition
                } else {
                    kind
                };
                if !offers(kind.cap()) {
                    let _ = response_tx.send(LspReply::Unsupported(kind.label()));
                    continue;
                }
                let mut s = server.clone();
                tokio::spawn(async move {
                    let params = GotoDefinitionParams {
                        text_document_position_params: TextDocumentPositionParams {
                            text_document: TextDocumentIdentifier { uri },
                            position,
                        },
                        work_done_progress_params: WorkDoneProgressParams::default(),
                        partial_result_params: PartialResultParams::default(),
                    };
                    let r = match kind {
                        Goto::Definition => s.definition(params).await,
                        Goto::Declaration => s.declaration(params).await,
                        Goto::TypeDefinition => s.type_definition(params).await,
                        Goto::Implementation => s.implementation(params).await,
                    };
                    let r = match r {
                        Ok(v) => LspReply::Ok(goto_locations(v)),
                        Err(e) => LspReply::Failed(e.to_string()),
                    };
                    let _ = response_tx.send(r);
                });
            }
            ServerCmd::SignatureHelp {
                uri,
                position,
                trigger_char,
                response_tx,
            } => {
                let mut s = server.clone();
                tokio::spawn(async move {
                    let context = trigger_char.map(|c| SignatureHelpContext {
                        trigger_kind: SignatureHelpTriggerKind::TRIGGER_CHARACTER,
                        trigger_character: Some(c.to_string()),
                        is_retrigger: false,
                        active_signature_help: None,
                    });
                    let params = SignatureHelpParams {
                        text_document_position_params: TextDocumentPositionParams {
                            text_document: TextDocumentIdentifier { uri },
                            position,
                        },
                        work_done_progress_params: WorkDoneProgressParams::default(),
                        context,
                    };
                    let result = s.signature_help(params).await.ok().flatten();
                    let _ = response_tx.send(result);
                });
            }
            ServerCmd::CodeAction {
                uri,
                range,
                response_tx,
            } => {
                let mut s = server.clone();
                tokio::spawn(async move {
                    let params = CodeActionParams {
                        text_document: TextDocumentIdentifier { uri },
                        range,
                        context: CodeActionContext {
                            diagnostics: Vec::new(),
                            only: None,
                            trigger_kind: None,
                        },
                        work_done_progress_params: WorkDoneProgressParams::default(),
                        partial_result_params: PartialResultParams::default(),
                    };
                    let result = s.code_action(params).await.ok().flatten();
                    let _ = response_tx.send(result);
                });
            }
            ServerCmd::FoldingRange { uri, response_tx } => {
                if folding.load(Ordering::Relaxed) != FOLD_YES {
                    let _ = response_tx.send(None);
                    continue;
                }
                let mut s = server.clone();
                tokio::spawn(async move {
                    let params = FoldingRangeParams {
                        text_document: TextDocumentIdentifier { uri },
                        work_done_progress_params: WorkDoneProgressParams::default(),
                        partial_result_params: PartialResultParams::default(),
                    };
                    let result = s.folding_range(params).await.ok().flatten();
                    let _ = response_tx.send(result);
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The capability check behind `request_folding_ranges`. rust-analyzer,
    /// pyright, gopls and typescript-language-server all answer
    /// `"foldingRangeProvider": true` to `initialize`.
    #[test]
    fn folding_capability_is_read_from_initialize() {
        let mut caps = ServerCapabilities::default();
        assert!(!advertises_folding(&caps), "absent means no");
        caps.folding_range_provider = Some(FoldingRangeProviderCapability::Simple(false));
        assert!(!advertises_folding(&caps));
        caps.folding_range_provider = Some(FoldingRangeProviderCapability::Simple(true));
        assert!(advertises_folding(&caps));
    }
}
