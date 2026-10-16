//! The work half: a story (Jira or pasted) → the repos it touches, each
//! on a feature branch → an ACP coding agent driven from the TUI.
//!
//! Everything here is standalone: Jira over its REST API, git through
//! the `git` binary, the agent through ACP on stdio. kludge's store is
//! read when it exists (its repo index, its agent settings) and never
//! required.

pub mod acp;
pub mod git;
pub mod jira;
pub mod kludge;
pub mod knowledge;
pub mod prompt;
pub mod session;

use std::path::PathBuf;

/// What the work engine reports back to the UI (as `Msg::Work`).
#[derive(Debug)]
pub enum WorkEvent {
    /// A Jira fetch finished for `key`.
    Fetched {
        key: String,
        result: Result<jira::Fetched, String>,
    },
    /// `git clone` for a story finished; `Ok` is the new path.
    Cloned {
        story_id: i64,
        url: String,
        result: Result<PathBuf, String>,
    },
    /// One thing done while preparing a repo's branch.
    PrepStep {
        story_id: i64,
        slug: String,
        line: String,
    },
    /// A repo is on its branch (or could not be put there).
    Prepared {
        story_id: i64,
        slug: String,
        branch: String,
        result: Result<(), String>,
    },
    /// From the running agent.
    Agent(acp::AgentEvent),
}
