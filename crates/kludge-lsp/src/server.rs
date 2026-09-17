use std::{
    collections::HashMap,
    ops::ControlFlow,
    path::PathBuf,
    process::Stdio,
    sync::{Arc, Mutex, mpsc as std_mpsc},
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
    GotoCapability, GotoDefinitionParams, GotoDefinitionResponse, Hover,
    HoverClientCapabilities, HoverParams, InitializeParams, InitializedParams, MarkupKind,
    PartialResultParams, Position, PublishDiagnosticsParams, Range,
    SignatureHelp, SignatureHelpClientCapabilities, SignatureHelpContext, SignatureHelpParams,
    SignatureHelpTriggerKind, TextDocumentClientCapabilities, TextDocumentContentChangeEvent,
    TextDocumentIdentifier, TextDocumentItem, TextDocumentPositionParams, Url,
    VersionedTextDocumentIdentifier, WorkDoneProgressParams, WorkspaceFolder,
};
use tokio::{process::Command, runtime::Handle, sync::mpsc};
use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};
use tower::ServiceBuilder;

use super::lang::ServerSpec;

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
    DidChange {
        uri: Url,
        text: String,
        version: i32,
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
    Definition {
        uri: Url,
        position: Position,
        response_tx: std_mpsc::Sender<Option<GotoDefinitionResponse>>,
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
}

/// Spawn an LSP server actor on the runtime. The returned handle is sync-safe.
pub fn spawn_server(rt: &Handle, spec: ServerSpec, root: PathBuf) -> ServerHandle {
    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<ServerCmd>();
    let subs: DiagSubs = Arc::new(Mutex::new(HashMap::new()));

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

        let mut child = match Command::new(spec.program)
            .args(spec.args)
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
            Err(_) => return,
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
                let log_path = dirs::home_dir()
                    .map(|h| h.join(".kludge").join("dap.log"))
                    .unwrap_or_else(|| std::path::PathBuf::from("/tmp/kludge-dap.log"));
                while let Ok(Some(line)) = reader.next_line().await {
                    if let Ok(mut f) = std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(&log_path)
                    {
                        use std::io::Write;
                        let _ = writeln!(f, "[lsp:{program}] {line}");
                    }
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

        if init_server(&mut server, &root).await.is_err() {
            return;
        }
        run_actor(server, &mut cmd_rx, subs).await;
    });

    ServerHandle { cmd_tx }
}

fn stdin_to_async_write(stdin: tokio::process::ChildStdin) -> impl futures::io::AsyncWrite {
    stdin.compat_write()
}

async fn init_server(
    server: &mut ServerSocket,
    root: &std::path::Path,
) -> Result<(), async_lsp::Error> {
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
            ..Default::default()
        }),
        ..ClientCapabilities::default()
    };
    server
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
    Ok(())
}

async fn run_actor(
    mut server: ServerSocket,
    cmd_rx: &mut mpsc::UnboundedReceiver<ServerCmd>,
    subs: DiagSubs,
) {
    while let Some(cmd) = cmd_rx.recv().await {
        match cmd {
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
            ServerCmd::DidChange { uri, text, version } => {
                let _ = server.did_change(DidChangeTextDocumentParams {
                    text_document: VersionedTextDocumentIdentifier { uri, version },
                    content_changes: vec![TextDocumentContentChangeEvent {
                        range: None,
                        range_length: None,
                        text,
                    }],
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
            ServerCmd::Definition {
                uri,
                position,
                response_tx,
            } => {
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
                    let result = s.definition(params).await.ok().flatten();
                    let _ = response_tx.send(result);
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
        }
    }
}
