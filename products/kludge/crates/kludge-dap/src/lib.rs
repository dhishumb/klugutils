//! Debug Adapter Protocol client for kludge. Spawns one DAP adapter
//! per session, drives the protocol on the tokio runtime, and routes
//! events back to the editor through an mpsc channel the render loop
//! polls every tick.
//!
//! Mirrors the actor / channel pattern in `kludge-lsp` — same
//! Content-Length framing (DAP uses it verbatim), same "manager
//! holds the runtime handle, doc holds a clone of the cmd channel"
//! shape. The wire format is JSON-RPC-style messages, but DAP is a
//! lighter spec than LSP so we implement framing + the dozen
//! messages we actually use directly rather than pulling in a
//! third-party DAP crate.

mod ansi;
mod config;
mod manager;
pub mod native;
mod protocol;
mod run;
mod server;
mod trace;
pub mod vscode;

pub use config::{
    DEFAULT_DEBUG_TOML, DebugConfig, LaunchConfig, LaunchRequest, LaunchSource, LaunchVars,
    default_trace_path, lang_for_ext, set_default_trace_path,
};
pub use manager::{
    BreakpointSpec, DapEvent, DapManager, DapSession, EndGate, EvalResult, ExceptionFilter,
    NO_ANSWER, ResolvedBreakpoint, Scope, StackFrame, Thread, Variable, debugpy_note, is_telemetry,
};
pub use protocol::StoppedReason;
pub use run::{RunHandle, RunSpec, run_command};
pub use ansi::{AnsiColor, AnsiStyle, clean_output, plain_output, sgr_segments};
pub use trace::{DapTrace, PREFIX_COLS as TRACE_PREFIX_COLS, TraceTail};
