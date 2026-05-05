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
    ClientCapabilities, DidChangeTextDocumentParams, DidCloseTextDocumentParams,
    DidOpenTextDocumentParams, InitializeParams, InitializedParams,
    PublishDiagnosticsParams, TextDocumentContentChangeEvent, TextDocumentIdentifier,
    TextDocumentItem, Url, VersionedTextDocumentIdentifier, WorkspaceFolder,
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
    DidChange {
        uri: Url,
        text: String,
        version: i32,
    },
    DidClose {
        uri: Url,
    },
}

/// Subscriber map: per-URI sink for diagnostics.
type DiagSubs = Arc<Mutex<HashMap<Url, std_mpsc::Sender<Vec<lsp_types::Diagnostic>>>>>;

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
                    let map = subs_for_router.lock().unwrap();
                    if let Some(tx) = map.get(&params.uri) {
                        let _ = tx.send(params.diagnostics);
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
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
        {
            Ok(c) => c,
            Err(_) => return,
        };
        let stdout = child.stdout.take().unwrap().compat();
        let stdin = child.stdin.take().unwrap();
        let stdin_writer = stdin_to_async_write(stdin);

        tokio::spawn(async move {
            let _ = mainloop.run_buffered(stdout, stdin_writer).await;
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
            capabilities: ClientCapabilities::default(),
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
                subs.lock().unwrap().insert(uri.clone(), diag_tx);
                let _ = server.did_open(DidOpenTextDocumentParams {
                    text_document: TextDocumentItem {
                        uri,
                        language_id,
                        version: 0,
                        text,
                    },
                });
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
                subs.lock().unwrap().remove(&uri);
                let _ = server.did_close(DidCloseTextDocumentParams {
                    text_document: TextDocumentIdentifier { uri },
                });
            }
        }
    }
}

