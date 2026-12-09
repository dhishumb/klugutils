//! The background runtime behind the UI: owns the tokio runtime and the
//! launch supervisor, forwards every [`RunEvent`] to the bus, and runs
//! the work half's jobs (Jira, a clone, the repo suggestion, the brief,
//! the agent) as tasks that post
//! [`WorkEvent`]s.

use std::{path::PathBuf, time::Duration};

use crate::{
    config::{Config, WorkConfig},
    launch::{LaunchPlan, RunEvent, Supervisor, spawn_supervisor},
    tui::{event::UiSender, msg::Msg},
    work::{
        AgentBackend, BriefPurpose, WorkEvent,
        acp::{AgentEvent, AgentHandle},
    },
};

pub struct Engine {
    rt: tokio::runtime::Runtime,
    sup: Supervisor,
    tx: UiSender<Msg>,
    /// The store root (the story API's token is kept there).
    store_root: PathBuf,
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
            spawn_supervisor(store_root.clone(), etx)
        };
        let tx2 = tx.clone();
        rt.spawn(async move {
            while let Some(ev) = erx.recv().await {
                tx2.app(Msg::Run(ev));
            }
        });
        Ok(Self {
            rt,
            sup,
            tx,
            store_root,
        })
    }

    /// Fetch `key` from `src` (the story API or Jira) in the background.
    pub fn fetch_story(&self, cfg: WorkConfig, src: crate::work::story_api::Source, key: String) {
        let tx = self.tx.clone();
        let store = self.store_root.clone();
        self.rt.spawn(async move {
            let result = crate::work::story_api::fetch(&cfg, &src, &key, Some(&store))
                .await
                .map_err(|e| format!("{e:#}"));
            tx.app(Msg::Work(WorkEvent::Fetched { key, result }));
        });
    }

    /// Your open Jira issues (`story find @me`, the same search) in the
    /// background, for the stories sidebar.
    pub fn find_mine(&self, cfg: WorkConfig) {
        use crate::work::find;
        let tx = self.tx.clone();
        let store = self.store_root.clone();
        self.rt.spawn(async move {
            let result = find::find(&cfg, &find::Query::Me, false, Some(&store))
                .await
                .map_err(|e| e.to_string());
            tx.app(Msg::Work(WorkEvent::Mine { result }));
        });
    }

    /// `git clone url` under `into`, for a story.
    pub fn clone_repo(&self, story_id: i64, url: String, into: PathBuf) {
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let result = crate::work::git::clone(&url, &into)
                .await
                .map_err(|e| format!("{e:#}"));
            tx.app(Msg::Work(WorkEvent::Cloned {
                story_id,
                url,
                result,
            }));
        });
    }

    /// Ask the local model servers which of `cands` the story touches
    /// (see `work::suggest`); arrives as `WorkEvent::Suggested`.
    pub fn suggest_repos(
        &self,
        servers: crate::work::local::LocalSpec,
        story_id: i64,
        story: String,
        cands: Vec<crate::work::suggest::Candidate>,
    ) {
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let result = crate::work::suggest::ask(&servers, &story, &cands).await;
            tx.app(Msg::Work(WorkEvent::Suggested { story_id, result }));
        });
    }

    /// Build the brief for `story` (kludge's index asked by vectors when
    /// its embedder answers) and post it as `Brief`.
    pub fn brief(&self, cfg: WorkConfig, story: crate::model::Story, purpose: BriefPurpose) {
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let (doc, used) = crate::work::plan::document_rich(&cfg, &story).await;
            tx.app(Msg::Work(WorkEvent::Brief {
                story_id: story.id.unwrap_or_default(),
                purpose,
                doc,
                used,
            }));
        });
    }

    /// Ask kludge which roots it has indexed (its CLI, off this
    /// thread); arrives as `WorkEvent::KludgeRoots`.
    pub fn kludge_roots(&self, cfg: WorkConfig) {
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let roots = tokio::task::spawn_blocking(move || {
                crate::work::knowledge::Index::from(&cfg).roots()
            })
            .await;
            let roots = match roots {
                Ok(Ok(r)) => r,
                Ok(Err(e)) => {
                    tracing::warn!("kludge: {e}");
                    Vec::new()
                }
                Err(e) => {
                    tracing::warn!("kludge: {e}");
                    Vec::new()
                }
            };
            tx.app(Msg::Work(WorkEvent::KludgeRoots { roots }));
        });
    }

    /// Start an agent; its events arrive as `Msg::Work(Agent(_))`.
    pub fn start_agent(&self, backend: AgentBackend) -> AgentHandle {
        let (etx, mut erx) = tokio::sync::mpsc::unbounded_channel::<AgentEvent>();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            while let Some(ev) = erx.recv().await {
                tx.app(Msg::Work(WorkEvent::Agent(ev)));
            }
        });
        let _g = self.rt.enter();
        crate::work::spawn_agent(backend, etx)
    }

    pub fn launch(&self, plan: LaunchPlan, cfg: Config) {
        self.sup.launch(plan, cfg);
    }

    pub fn stop(&self) {
        self.sup.stop();
    }

    /// Tear down any run (restoring `.env` files) and stop the runtime.
    /// Blocks for at most `timeout`.
    /// A way to tear the launches down from another thread (the TUI's
    /// stop watcher, when the UI thread cannot come back to do it): the
    /// supervisor's handle and the runtime it runs on.
    pub fn teardown_handle(&self) -> (Supervisor, tokio::runtime::Handle) {
        (self.sup.clone(), self.rt.handle().clone())
    }

    pub fn shutdown(self, timeout: Duration) {
        let ack = self.sup.shutdown();
        let _ = self
            .rt
            .block_on(async { tokio::time::timeout(timeout, ack).await });
        self.rt.shutdown_timeout(Duration::from_millis(500));
    }
}
