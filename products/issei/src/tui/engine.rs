//! The background runtime behind the UI: owns the tokio runtime and the
//! launch supervisor, forwards every [`RunEvent`] to the bus, and runs
//! the work half's jobs (Jira, a clone, the repo suggestion, the brief,
//! the agent) as tasks that post
//! [`WorkEvent`]s.

use std::{path::PathBuf, time::Duration};

use crate::{
    config::{Config, WorkConfig},
    launch::{
        LaunchPlan, RunEvent, Supervisor,
        lane::{LaneRx, lane},
        spawn_supervisor,
    },
    tui::{event::UiSender, msg::Msg},
    work::{
        AgentBackend, BriefPurpose, WorkEvent,
        acp::{AgentEvent, AgentHandle},
    },
};

/// The UI bus holds at most about this many events before a run's
/// events wait in their lane instead (where a flood of output lines is
/// bounded and counted, and nothing else is dropped).
pub const BUS_HIGH: usize = 1024;

/// A run's events to the UI, in order; while the UI is behind (a flood,
/// an editor in the foreground) they wait in the lane, not on the bus.
async fn forward_run(mut erx: LaneRx<RunEvent>, tx: UiSender<Msg>) {
    while let Some(ev) = erx.recv().await {
        while tx.waiting() >= BUS_HIGH {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        tx.app(Msg::Run(ev));
    }
}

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
        let (etx, erx) = lane::<RunEvent>();
        let sup = {
            let _g = rt.enter();
            spawn_supervisor(store_root.clone(), etx)
        };
        rt.spawn(forward_run(erx, tx.clone()));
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        launch::{Stream, lane::lane_with},
        tui::event::{EventBus, UiEvent},
    };

    /// A UI that does not read (a flood, an editor in the foreground):
    /// the bus stops at [`BUS_HIGH`], the lane at its bound, and once
    /// the UI reads again every event that is not a line arrives, in
    /// order, with the dropped lines counted.
    #[tokio::test]
    async fn a_stalled_ui_keeps_the_bus_and_the_lane_bounded() {
        let bus: EventBus<Msg> = EventBus::new();
        let (etx, erx) = lane_with::<RunEvent>(500, 1 << 20);
        let fwd = tokio::spawn(forward_run(erx, bus.sender()));
        let line = |i: usize| RunEvent::Output {
            app_id: "api".into(),
            stream: Stream::Stdout,
            line: format!("line {i}"),
        };
        let n = 20_000;
        for i in 0..n {
            etx.send(line(i));
            if i % 5000 == 0 {
                etx.send(RunEvent::Ready {
                    app_id: format!("a{i}"),
                });
            }
            if i % 1000 == 0 {
                tokio::task::yield_now().await;
            }
        }
        etx.send(RunEvent::AllReady);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(
            bus.sender().waiting() <= BUS_HIGH,
            "{}",
            bus.sender().waiting()
        );
        // The bound, plus a drop notice before each of the 5 events.
        assert!(etx.waiting_lines() <= 500 + 5, "{}", etx.waiting_lines());
        drop(etx);
        // The UI reads again.
        let mut got = Vec::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !fwd.is_finished() || bus.sender().waiting() > 0 {
            while let Some(UiEvent::App(Msg::Run(ev))) = bus.try_recv() {
                got.push(ev);
            }
            assert!(std::time::Instant::now() < deadline, "forwarder stuck");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let states: Vec<&RunEvent> = got
            .iter()
            .filter(|e| !matches!(e, RunEvent::Output { .. }))
            .collect();
        assert_eq!(states.len(), 5, "{states:?}");
        assert!(matches!(states[4], RunEvent::AllReady));
        for (k, s) in states[..4].iter().enumerate() {
            assert_eq!(
                **s,
                RunEvent::Ready {
                    app_id: format!("a{}", k * 5000)
                }
            );
        }
        let (mut lines, mut dropped) = (0usize, 0usize);
        for e in &got {
            if let RunEvent::Output { line, .. } = e {
                match line
                    .strip_prefix("issei: ")
                    .and_then(|r| r.split(' ').next())
                    .and_then(|n| n.parse::<usize>().ok())
                {
                    Some(k) => dropped += k,
                    None => lines += 1,
                }
            }
        }
        assert!(dropped > 0);
        assert_eq!(lines + dropped, n);
    }
}
