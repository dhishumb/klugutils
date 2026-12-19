//! Launching a set of apps together.
//!
//! - [`plan`]: a [`LaunchPlan`] from stored apps + env + mode (commands
//!   expanded, env resolved, ports and debug ports chosen).
//! - [`preflight`]: what would go wrong before anything is started.
//! - [`envwrite`]: the `.env` handed to each app, with backup/restore.
//! - [`child`]: spawning in a process group, streaming output (a line
//!   cut at [`child::LINE_CAP`]), killing.
//! - [`lane`]: the bounded queue the output and the events wait in: a
//!   reader that falls behind loses output lines (counted, said), never
//!   an event.
//! - [`orchestrator`]: the supervisor: start everything, wait for every
//!   service port and every task exit, tear it all down on the first
//!   failure, put the `.env` files back.
//! - [`state`]: the UI's mirror of a run, fed by [`RunEvent`]s.
//! - [`venv`]: the Python venv an app's commands run in.
//! - [`shellenv`]: the user's login shell's environment, the base every
//!   app's own values go over.
//! - [`native`]: whether a Python app loads a Rust extension (pyo3 /
//!   maturin), for a native debugger beside debugpy; the Python pid.
//! - [`debugcmd`]: the plan-time rewrites of an app's commands (`uv
//!   run --no-sync`, debugpy's flags, a debug command derived from a
//!   Python run command, `--debug-wait`).

pub mod child;
pub mod debugcmd;
pub mod envwrite;
pub mod lane;
pub mod native;
pub mod orchestrator;
pub mod plan;
pub mod ports;
pub mod preflight;
pub mod shellenv;
pub mod state;
pub mod venv;

pub use orchestrator::{AppSummary, Cmd, RunEvent, RunSink, Stream, Supervisor, spawn_supervisor};
pub use plan::{AppLaunch, LaunchPlan, ReadyCheck};
pub use state::{AppRun, AppStatus, Phase, RunState};
