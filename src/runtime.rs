use std::{sync::mpsc, thread};

use tokio::runtime::{Builder, Handle};

/// A multi-thread tokio runtime parked on a dedicated OS thread. The TUI
/// event loop stays sync; LSP work runs here.
pub struct Runtime {
    handle: Handle,
}

impl Runtime {
    pub fn spawn() -> Self {
        let (tx, rx) = mpsc::channel();
        thread::Builder::new()
            .name("kludge-tokio".into())
            .spawn(move || {
                let rt = Builder::new_multi_thread()
                    // 4 workers gives breathing room for the common case
                    // of "git subprocess + reqwest stream + LSP traffic
                    // + sysmon" running concurrently. The previous 2 was
                    // tight enough that any single misbehaving task —
                    // sync calls inside a tokio future, big prompt-eval
                    // on a slow LLM, an ACP shim blocking on stdin —
                    // would starve everything else. 4 is still small
                    // enough not to matter on a laptop.
                    .worker_threads(4)
                    .enable_all()
                    .thread_name("kludge-tokio-worker")
                    .build()
                    .expect("tokio runtime");
                tx.send(rt.handle().clone()).expect("send handle");
                rt.block_on(std::future::pending::<()>());
            })
            .expect("spawn runtime thread");
        let handle = rx.recv().expect("recv handle");
        Self { handle }
    }

    pub fn handle(&self) -> &Handle {
        &self.handle
    }
}
