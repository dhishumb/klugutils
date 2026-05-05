use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Mutex, mpsc as std_mpsc},
};

use lsp_types::{Diagnostic, Url};
use tokio::runtime::Handle;

mod lang;
mod server;

pub use lang::{server_for_ext, workspace_root};

use server::{ServerCmd, ServerHandle, spawn_server};

/// Holds one LSP server per (language_id, workspace_root) pair, lazily
/// started.
pub struct LspManager {
    rt: Handle,
    servers: Mutex<HashMap<(String, PathBuf), ServerHandle>>,
}

impl LspManager {
    pub fn new(rt: Handle) -> Self {
        Self {
            rt,
            servers: Mutex::new(HashMap::new()),
        }
    }

    /// Try to open `path` against the right LSP. Returns `None` if no server
    /// is configured or available for the file's extension.
    pub fn open_doc(&self, path: &Path, text: &str) -> Option<LspDoc> {
        let ext = path.extension()?.to_str()?.to_lowercase();
        let spec = server_for_ext(&ext)?;
        let root = workspace_root(path, spec.root_markers);

        let key = (spec.language_id.to_string(), root.clone());
        let mut servers = self.servers.lock().unwrap();
        let handle = servers
            .entry(key)
            .or_insert_with(|| spawn_server(&self.rt, spec.clone(), root.clone()))
            .clone();

        let uri = Url::from_file_path(path).ok()?;
        let (diag_tx, diag_rx) = std_mpsc::channel();

        handle
            .cmd_tx
            .send(ServerCmd::DidOpen {
                uri: uri.clone(),
                text: text.to_string(),
                language_id: spec.language_id.to_string(),
                diag_tx,
            })
            .ok()?;

        Some(LspDoc {
            handle,
            uri,
            version: 0,
            diag_rx,
            last_diags: Vec::new(),
        })
    }
}

/// One open document's view onto the LSP. Drop sends DidClose.
pub struct LspDoc {
    handle: ServerHandle,
    uri: Url,
    version: i32,
    diag_rx: std_mpsc::Receiver<Vec<Diagnostic>>,
    last_diags: Vec<Diagnostic>,
}

impl LspDoc {
    pub fn did_change(&mut self, text: String) {
        self.version = self.version.wrapping_add(1);
        let _ = self.handle.cmd_tx.send(ServerCmd::DidChange {
            uri: self.uri.clone(),
            text,
            version: self.version,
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
}

impl Drop for LspDoc {
    fn drop(&mut self) {
        let _ = self.handle.cmd_tx.send(ServerCmd::DidClose {
            uri: self.uri.clone(),
        });
    }
}
