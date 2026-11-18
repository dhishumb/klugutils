//! The work half: a story (Jira or pasted) → the repos it touches (a
//! local model may suggest them: `suggest`) → the planning questions and
//! the plan file → a coding agent driven from the TUI. issei makes no
//! branches: the repos are worked in as they are.
//!
//! Everything here is standalone: the story from a work API with an
//! OAuth token (`story_api`, `oauth`) or from Jira over its REST API
//! (`jira`; `find` looks issues up by key or assignee without storing
//! them), a clone through the `git` binary, the agent either on a local
//! model server (aalpaca, Ollama: `local`) or as an ACP child on stdio
//! (`acp`, e.g. `copilot --acp`). kludge's store is read for its repo
//! index and, once, its agents (`kludge`) when it exists; it is never
//! required.

pub mod acp;
pub mod doctor;
pub mod find;
pub mod git;
pub mod intake;
pub mod jira;
pub mod kludge;
pub mod kludge_cli;
pub mod knowledge;
pub mod local;
pub mod oauth;
pub mod plan;
pub mod prompt;
pub mod session;
pub mod story_api;
pub mod suggest;

use std::path::PathBuf;

use tokio::sync::mpsc;

use self::{
    acp::{AgentEvent, AgentHandle, AgentSpec},
    local::LocalSpec,
};

/// Which agent to run.
#[derive(Clone, Debug)]
pub enum AgentBackend {
    /// A local model server, the first that answers.
    Local(LocalSpec),
    /// An ACP agent child.
    Acp(AgentSpec),
    /// The local servers first; the ACP command when none answers.
    Auto { local: LocalSpec, acp: AgentSpec },
}

impl AgentBackend {
    /// One line for the transcript: what will be tried.
    pub fn describe(&self) -> String {
        match self {
            AgentBackend::Local(l) => format!("local model: {}", names(l)),
            AgentBackend::Acp(a) => a.command.join(" "),
            AgentBackend::Auto { local, acp } => {
                format!("{}, else {}", names(local), acp.command.join(" "))
            }
        }
    }
}

fn names(l: &LocalSpec) -> String {
    let n: Vec<&str> = l.servers.iter().map(|(n, _)| n.as_str()).collect();
    if n.is_empty() {
        "(no servers)".into()
    } else {
        n.join(" → ")
    }
}

/// Start the agent on the current tokio runtime; events until `Exited`.
pub fn spawn_agent(
    backend: AgentBackend,
    events: mpsc::UnboundedSender<AgentEvent>,
) -> AgentHandle {
    match backend {
        AgentBackend::Local(spec) => local::spawn(spec, events),
        AgentBackend::Acp(spec) => acp::spawn(spec, events),
        AgentBackend::Auto { local, acp } => {
            let (tx, rx) = mpsc::unbounded_channel();
            tokio::spawn(async move {
                let client = reqwest::Client::builder()
                    .connect_timeout(std::time::Duration::from_secs(2))
                    .build()
                    .expect("reqwest client");
                match local::probe(&client, &local).await {
                    Ok(picked) => local::run(local, picked, events.clone(), rx).await,
                    Err(why) => {
                        let _ = events.send(AgentEvent::Stderr(format!(
                            "no local model ({why}); trying {}",
                            acp.command.join(" ")
                        )));
                        if let Err(e) = acp::run(acp, events.clone(), rx).await {
                            let _ = events.send(AgentEvent::Error(e.to_string()));
                        }
                    }
                }
                let _ = events.send(AgentEvent::Exited);
            });
            AgentHandle::new(tx)
        }
    }
}

/// What the work engine reports back to the UI (as `Msg::Work`).
#[derive(Debug)]
pub enum WorkEvent {
    /// A Jira fetch finished for `key`.
    Fetched {
        key: String,
        result: Result<jira::Fetched, String>,
    },
    /// Your open Jira issues for the stories sidebar (`find` with
    /// `@me`), or why there are none to show.
    Mine {
        result: Result<Vec<find::Found>, String>,
    },
    /// `git clone` for a story finished; `Ok` is the new path.
    Cloned {
        story_id: i64,
        url: String,
        result: Result<PathBuf, String>,
    },
    /// A directory given for a story was scanned for apps (to store it
    /// as a project before the story points at it).
    Scanned {
        story_id: i64,
        path: PathBuf,
        result: Result<crate::detect::Draft, String>,
    },
    /// The local model's repo suggestion for a story with none (see
    /// [`suggest`]): `Ok` = the stored slugs it named (maybe none),
    /// `Err` = why there is none, one plain line.
    Suggested {
        story_id: i64,
        result: Result<Vec<String>, String>,
    },
    /// The brief for a story was built (the plan document, with
    /// kludge's context when there is any); `used` says how it was
    /// looked up.
    Brief {
        story_id: i64,
        purpose: BriefPurpose,
        doc: String,
        used: knowledge::Used,
    },
    /// From the running agent.
    Agent(acp::AgentEvent),
    /// The roots kludge has indexed, asked once at start (the pick-up
    /// says whether a repo's related code will go into the brief).
    KludgeRoots { roots: Vec<std::path::PathBuf> },
}

/// Why a brief was asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BriefPurpose {
    /// The pick-up (after the planning questions) or `w`: write the
    /// plan file (`force` = over an existing one), then show it in the
    /// Agent tab.
    Write { force: bool },
}
