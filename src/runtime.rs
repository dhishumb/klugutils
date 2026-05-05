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
                    .worker_threads(2)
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
