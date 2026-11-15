//! The one-shot agent tabs use without the chat (`kludge_tab_api::
//! OneShotAgent`): the Editor's auto-comments (`<leader> t c`).
//!
//! Like the search modal's Ask: an agent session is spawned from the
//! shared `AgentRegistry` (so addon kinds resolve), used for one prompt
//! and dropped. Never the chat lock, nothing in the transcript. The agent
//! is the one Ask uses (`[search] ask_agent`, else the chat's default),
//! read from the current config at each request.

use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use kludge_agents::{AgentEvent, AgentRegistry, UserMsg};
use kludge_tab_api::{OneShotAgent, OneShotMsg, SessionCtx};

use crate::config_hub::ConfigHub;

/// Upper bound on one answer.
const TIMEOUT: Duration = Duration::from_secs(180);

/// A [`OneShotAgent`] over the shared registry.
pub struct RegistryAgent {
    pub registry: Arc<AgentRegistry>,
    pub hub: Arc<ConfigHub>,
    pub rt: tokio::runtime::Handle,
    pub ctx: SessionCtx,
}

impl OneShotAgent for RegistryAgent {
    fn ask(&self, prompt: String) -> Result<mpsc::Receiver<OneShotMsg>, String> {
        let config = self.hub.config();
        let agent = config
            .search_ask_agent()
            .cloned()
            .ok_or_else(|| "no agent configured ([search] ask_agent / [[agents]])".to_string())?;
        let (tx, rx) = mpsc::channel();
        let registry = self.registry.clone();
        let rt = self.rt.clone();
        let ctx = self.ctx.clone();
        std::thread::Builder::new()
            .name("kludge-editor-agent".into())
            .spawn(move || {
                let _ = tx.send(OneShotMsg::Agent(agent.name.clone()));
                let session = match registry.spawn(&agent, &rt, &ctx) {
                    Ok(s) => s,
                    Err(e) => {
                        let _ = tx.send(OneShotMsg::Error(format!("{}: {e}", agent.name)));
                        return;
                    }
                };
                if session
                    .user_tx
                    .send(UserMsg::Prompt {
                        text: prompt,
                        ctx: None,
                        attachments: vec![],
                        system_prompt: None,
                    })
                    .is_err()
                {
                    let _ = tx.send(OneShotMsg::Error(format!(
                        "{}: agent unreachable",
                        agent.name
                    )));
                    return;
                }
                let deadline = Instant::now() + TIMEOUT;
                loop {
                    match session.event_rx.recv_timeout(Duration::from_millis(200)) {
                        Ok(AgentEvent::Token(t)) => {
                            if tx.send(OneShotMsg::Token(t)).is_err() {
                                let _ = session.user_tx.send(UserMsg::Cancel);
                                return;
                            }
                        }
                        Ok(AgentEvent::Done { .. }) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                            let _ = tx.send(OneShotMsg::Done);
                            return;
                        }
                        Ok(AgentEvent::Error(e)) => {
                            let _ = tx.send(OneShotMsg::Error(e));
                            return;
                        }
                        Ok(AgentEvent::System(_)) => {}
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            if Instant::now() >= deadline {
                                let _ = tx.send(OneShotMsg::Error("agent timed out".into()));
                                return;
                            }
                        }
                    }
                }
            })
            .map_err(|e| format!("could not start the agent thread: {e}"))?;
        Ok(rx)
    }
}
