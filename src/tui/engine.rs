//! The background runtime behind the UI: owns the tokio runtime and the
//! launch supervisor, forwards every [`RunEvent`] to the bus.

use std::{path::PathBuf, time::Duration};

use crate::{
    config::Config,
    launch::{LaunchPlan, RunEvent, Supervisor, spawn_supervisor},
    tui::{event::UiSender, msg::Msg},
};

pub struct Engine {
    rt: tokio::runtime::Runtime,
    sup: Supervisor,
}

impl Engine {
    pub fn start(tx: UiSender<Msg>, store_root: PathBuf) -> anyhow::Result<Self> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("issei-engine")
            .build()?;
        let (etx, mut erx) = tokio::sync::mpsc::unbounded_channel::<RunEvent>();
        let sup = {
            let _g = rt.enter();
            spawn_supervisor(store_root, etx)
        };
        rt.spawn(async move {
            while let Some(ev) = erx.recv().await {
                tx.app(Msg::Run(ev));
            }
        });
        Ok(Self { rt, sup })
    }

    pub fn launch(&self, plan: LaunchPlan, cfg: Config) {
        self.sup.launch(plan, cfg);
    }

    pub fn stop(&self) {
        self.sup.stop();
    }

    /// Tear down any run (restoring `.env` files) and stop the runtime.
    /// Blocks for at most `timeout`.
    pub fn shutdown(self, timeout: Duration) {
        let ack = self.sup.shutdown();
        let _ = self
            .rt
            .block_on(async { tokio::time::timeout(timeout, ack).await });
        self.rt.shutdown_timeout(Duration::from_millis(500));
    }
}
