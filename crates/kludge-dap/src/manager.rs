//! Per-session DAP actor + the sync-side `DapSession` handle the
//! editor talks to.
//!
//! Architecture mirrors `kludge-lsp`:
//!
//! - Caller (editor) holds a `DapSession` (cheap clone, sync-safe).
//!   All control verbs (`launch`, `continue_`, `step_over`,
//!   `set_breakpoints`, …) drop a `DapCommand` onto an mpsc.
//! - The actor task owns the child stdin + a read loop pumping
//!   DAP messages off the child stdout. It interleaves:
//!     * outgoing requests (advancing a per-session seq counter,
//!       recording the pending response oneshot)
//!     * incoming responses (routed back to the right oneshot by
//!       `request_seq`)
//!     * incoming events (forwarded to the editor on `event_tx`).
//!
//! Only a handful of DAP messages matter for the v1 step-debugger
//! flow: `initialize`, `launch`, `setBreakpoints`,
//! `configurationDone`, `continue`, `next`, `stepIn`, `stepOut`,
//! `pause`, `disconnect`, plus the `stopped` / `continued` /
//! `terminated` / `exited` / `output` events. Everything else is
//! ignored.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::mpsc as std_mpsc;

use serde_json::Value;
use tokio::runtime::Handle;
use tokio::sync::{Mutex as AsyncMutex, mpsc, oneshot};

use crate::config::{DebugConfig, LaunchConfig};
use crate::protocol::{Message, StoppedReason, initialize_args};
use crate::server::{self, AdapterIo};

/// Lifecycle / state events the editor wants to react to.
#[derive(Debug, Clone)]
pub enum DapEvent {
    /// Initialize round-trip finished — adapter is ready for
    /// configuration. The editor responds by calling
    /// `set_breakpoints` for every dirty file, then
    /// `configuration_done`.
    Initialized,
    /// Program paused. `file`/`line` may be empty if the adapter
    /// only reported a thread id (we fetch the stack lazily).
    Stopped {
        reason: StoppedReason,
        thread_id: i64,
        file: Option<PathBuf>,
        line: Option<u32>,
    },
    Continued,
    Output {
        category: String,
        text: String,
    },
    /// Adapter says the debug session ended. v1 just clears UI state.
    Terminated,
    Exited(i64),
    /// Adapter accepted a `setBreakpoints` and reported which actually
    /// resolved (DAP returns one entry per request, with a `verified`
    /// flag).
    BreakpointsUpdated(Vec<ResolvedBreakpoint>),
    /// Adapter announced its exception-breakpoint filters in the
    /// `initialize` response (`body.exceptionBreakpointFilters`).
    /// The editor stashes the list + initial `default` state and
    /// exposes the toggle UI under `<leader> d x`. Empty list means
    /// the adapter doesn't support exception breakpoints — the
    /// editor surfaces that as "no exception filters" in the popup
    /// instead of crashing.
    ExceptionFilters(Vec<ExceptionFilter>),
    /// The adapter binary wasn't on PATH at spawn time. Carries a
    /// shell command the editor can run to install it. The editor's
    /// expected flow: suspend kludge, run the install command, then
    /// re-launch the same `LaunchConfig` automatically.
    AdapterMissing {
        adapter: String,
        install_program: String,
        install_args: Vec<String>,
    },
}

/// One filter from the `initialize` response's
/// `exceptionBreakpointFilters` array. `id` is what gets sent
/// back in `setExceptionBreakpoints`; `label` is the human-
/// readable name shown in the toggle popup.
#[derive(Debug, Clone)]
pub struct ExceptionFilter {
    pub id: String,
    pub label: String,
    pub default: bool,
    pub supports_condition: bool,
    pub description: Option<String>,
}

/// One breakpoint as sent to the adapter. `condition` (DAP
/// "conditional breakpoint") gates the break; `log_message` makes
/// it a logpoint (no stop, just prints — DAP `logMessage`);
/// `hit_condition` is a count expression (e.g. `>= 5`). All three
/// are optional; an all-None spec is the classic "stop here every
/// time" breakpoint.
#[derive(Debug, Clone, Default)]
pub struct BreakpointSpec {
    pub line: u32,
    pub condition: Option<String>,
    pub log_message: Option<String>,
    pub hit_condition: Option<String>,
}

impl BreakpointSpec {
    pub fn line_only(line: u32) -> Self {
        Self { line, ..Self::default() }
    }

    /// True when this breakpoint has any of the three "advanced"
    /// fields set — useful for the gutter renderer / status hints.
    pub fn is_advanced(&self) -> bool {
        self.condition.is_some()
            || self.log_message.is_some()
            || self.hit_condition.is_some()
    }
}

#[derive(Debug, Clone)]
pub struct ResolvedBreakpoint {
    pub file: PathBuf,
    pub line: u32,
    pub verified: bool,
    pub message: Option<String>,
}

/// One thread the adapter is currently tracking. `id` is the
/// adapter-internal handle we pass to per-thread requests
/// (`stackTrace`, `next`, `pause`, …). `name` is human-readable
/// ("main", "tokio-worker-3", "0x1234"). When the program is
/// stopped, adapters often pause every thread (DAP's
/// `allThreadsStopped: true` Stopped flag) — kludge surfaces the
/// full list either way so the user can switch focus to whichever
/// is interesting.
#[derive(Debug, Clone)]
pub struct Thread {
    pub id: i64,
    pub name: String,
}

#[derive(Debug)]
enum DapCommand {
    Launch {
        config: LaunchConfig,
        result_tx: oneshot::Sender<Result<(), String>>,
    },
    SetBreakpoints {
        file: PathBuf,
        breakpoints: Vec<BreakpointSpec>,
        result_tx: oneshot::Sender<Result<Vec<ResolvedBreakpoint>, String>>,
    },
    ConfigurationDone,
    Continue,
    Pause,
    StepOver {
        thread_id: i64,
    },
    StepIn {
        thread_id: i64,
    },
    StepOut {
        thread_id: i64,
    },
    StackTrace {
        thread_id: i64,
        result_tx: oneshot::Sender<Result<Vec<StackFrame>, String>>,
    },
    /// Fetch the variable scopes for a stack frame. Each scope has
    /// a `variablesReference` we then resolve via `Variables`.
    Scopes {
        frame_id: i64,
        result_tx: oneshot::Sender<Result<Vec<Scope>, String>>,
    },
    /// Fetch variables for a given reference (a scope's, or another
    /// variable's children).
    Variables {
        variables_reference: i64,
        result_tx: oneshot::Sender<Result<Vec<Variable>, String>>,
    },
    /// Evaluate `expression` in the context of `frame_id` (use 0
    /// when no frame is active — adapter dependent). `context` is
    /// usually `"watch"` for the watches pane or `"hover"` /
    /// `"repl"` elsewhere.
    Evaluate {
        expression: String,
        frame_id: i64,
        context: String,
        result_tx: oneshot::Sender<Result<EvalResult, String>>,
    },
    /// DAP `threads` — list every thread the adapter is currently
    /// tracking. Used after each `Stopped` event to populate the
    /// thread switcher in the Stack pane.
    Threads {
        result_tx: oneshot::Sender<Result<Vec<Thread>, String>>,
    },
    /// Send DAP `setExceptionBreakpoints` with the given filter
    /// IDs. Empty list = no exception breakpoints. Adapters that
    /// announced no filters in `initialize` ignore this.
    SetExceptionBreakpoints {
        filters: Vec<String>,
    },
    Terminate,
}

/// Result of a DAP `evaluate` round-trip. v1 only surfaces the
/// formatted result string and the optional type; structured
/// values (variables_reference > 0) aren't expanded — that's a v2
/// concern.
#[derive(Debug, Clone)]
pub struct EvalResult {
    pub value: String,
    pub ty: Option<String>,
}

/// One variable scope (Locals, Globals, Registers, …) under a stack
/// frame. `variables_reference` is the handle we pass to a
/// follow-up `Variables` request to actually fetch the variables in
/// the scope.
#[derive(Debug, Clone)]
pub struct Scope {
    pub name: String,
    pub variables_reference: i64,
    pub expensive: bool,
}

/// One variable in a scope (or a child of a structured variable).
/// `variables_reference > 0` means this variable has children we
/// could expand by sending another `Variables` request — v1 doesn't
/// expand; the user sees the flat top-level list.
#[derive(Debug, Clone)]
pub struct Variable {
    pub name: String,
    pub value: String,
    pub ty: Option<String>,
    pub variables_reference: i64,
}

/// One frame in a stopped thread's stack trace. We strip everything
/// down to file + line so the editor can seek the active buffer to
/// the right place. Fuller-fidelity frames (function name, scope,
/// variables) belong in the debug-panel sidebar that's still
/// deferred.
#[derive(Debug, Clone)]
pub struct StackFrame {
    pub id: i64,
    pub name: String,
    pub file: Option<PathBuf>,
    pub line: Option<u32>,
}

/// Sync-side handle the editor holds. Each command is a non-blocking
/// `try_send`; long-running flows that need a response come back via
/// the event channel the manager owns.
///
/// Holds a `tokio::runtime::Handle` because the editor calls into
/// these methods from its sync render loop — outside any runtime
/// context. `tokio::spawn` would panic there; `handle.spawn` works
/// from anywhere.
#[derive(Clone)]
pub struct DapSession {
    cmd_tx: mpsc::UnboundedSender<DapCommand>,
    rt: Handle,
}

impl DapSession {
    pub fn set_breakpoints(
        &self,
        file: PathBuf,
        breakpoints: Vec<BreakpointSpec>,
    ) -> std_mpsc::Receiver<Result<Vec<ResolvedBreakpoint>, String>> {
        let (sync_tx, sync_rx) = std_mpsc::channel();
        let (result_tx, result_rx) = oneshot::channel();
        let _ = self.cmd_tx.send(DapCommand::SetBreakpoints {
            file,
            breakpoints,
            result_tx,
        });
        // Bridge the async oneshot back to a sync channel the render
        // loop can poll without awaiting.
        self.rt.spawn(async move {
            let result = result_rx.await.unwrap_or_else(|_| Err("dap: dropped".into()));
            let _ = sync_tx.send(result);
        });
        sync_rx
    }

    pub fn launch(&self, config: LaunchConfig) -> std_mpsc::Receiver<Result<(), String>> {
        let (sync_tx, sync_rx) = std_mpsc::channel();
        let (result_tx, result_rx) = oneshot::channel();
        let _ = self
            .cmd_tx
            .send(DapCommand::Launch { config, result_tx });
        self.rt.spawn(async move {
            let result = result_rx.await.unwrap_or_else(|_| Err("dap: dropped".into()));
            let _ = sync_tx.send(result);
        });
        sync_rx
    }

    pub fn configuration_done(&self) {
        let _ = self.cmd_tx.send(DapCommand::ConfigurationDone);
    }
    pub fn continue_(&self) {
        let _ = self.cmd_tx.send(DapCommand::Continue);
    }
    pub fn pause(&self) {
        let _ = self.cmd_tx.send(DapCommand::Pause);
    }
    pub fn step_over(&self, thread_id: i64) {
        let _ = self.cmd_tx.send(DapCommand::StepOver { thread_id });
    }
    pub fn step_in(&self, thread_id: i64) {
        let _ = self.cmd_tx.send(DapCommand::StepIn { thread_id });
    }
    pub fn step_out(&self, thread_id: i64) {
        let _ = self.cmd_tx.send(DapCommand::StepOut { thread_id });
    }
    pub fn terminate(&self) {
        let _ = self.cmd_tx.send(DapCommand::Terminate);
    }

    /// Request scopes for `frame_id`. Each scope's `variables_reference`
    /// can be passed to `variables` to fetch its contents.
    pub fn scopes(
        &self,
        frame_id: i64,
    ) -> std_mpsc::Receiver<Result<Vec<Scope>, String>> {
        let (sync_tx, sync_rx) = std_mpsc::channel();
        let (result_tx, result_rx) = oneshot::channel();
        let _ = self.cmd_tx.send(DapCommand::Scopes {
            frame_id,
            result_tx,
        });
        self.rt.spawn(async move {
            let result = result_rx.await.unwrap_or_else(|_| Err("dap: dropped".into()));
            let _ = sync_tx.send(result);
        });
        sync_rx
    }

    /// Request variables for a given reference (a scope or a
    /// structured variable's children).
    pub fn variables(
        &self,
        variables_reference: i64,
    ) -> std_mpsc::Receiver<Result<Vec<Variable>, String>> {
        let (sync_tx, sync_rx) = std_mpsc::channel();
        let (result_tx, result_rx) = oneshot::channel();
        let _ = self.cmd_tx.send(DapCommand::Variables {
            variables_reference,
            result_tx,
        });
        self.rt.spawn(async move {
            let result = result_rx.await.unwrap_or_else(|_| Err("dap: dropped".into()));
            let _ = sync_tx.send(result);
        });
        sync_rx
    }

    /// Set the active exception-breakpoint filters. Pass the
    /// `id` of every filter that should be active (paths through
    /// the adapter set in `initialize`). Empty = no exception
    /// breakpoints.
    pub fn set_exception_breakpoints(&self, filters: Vec<String>) {
        let _ = self
            .cmd_tx
            .send(DapCommand::SetExceptionBreakpoints { filters });
    }

    /// Evaluate `expression` in the context of `frame_id`. `context`
    /// is the DAP "evaluation context" — typically `"watch"` for the
    /// watches pane, `"hover"` for cursor hover, `"repl"` for a REPL.
    /// Adapters use the context to format / restrict what they
    /// evaluate (e.g. side-effects only allowed in `"repl"`).
    pub fn evaluate(
        &self,
        expression: String,
        frame_id: i64,
        context: String,
    ) -> std_mpsc::Receiver<Result<EvalResult, String>> {
        let (sync_tx, sync_rx) = std_mpsc::channel();
        let (result_tx, result_rx) = oneshot::channel();
        let _ = self.cmd_tx.send(DapCommand::Evaluate {
            expression,
            frame_id,
            context,
            result_tx,
        });
        self.rt.spawn(async move {
            let result = result_rx.await.unwrap_or_else(|_| Err("dap: dropped".into()));
            let _ = sync_tx.send(result);
        });
        sync_rx
    }

    /// List every thread the adapter is currently tracking. Called
    /// after each `Stopped` event so the Stack pane can render a
    /// thread switcher (and so step ops route to the right thread
    /// once the user picks one).
    pub fn threads(&self) -> std_mpsc::Receiver<Result<Vec<Thread>, String>> {
        let (sync_tx, sync_rx) = std_mpsc::channel();
        let (result_tx, result_rx) = oneshot::channel();
        let _ = self.cmd_tx.send(DapCommand::Threads { result_tx });
        self.rt.spawn(async move {
            let result = result_rx.await.unwrap_or_else(|_| Err("dap: dropped".into()));
            let _ = sync_tx.send(result);
        });
        sync_rx
    }

    /// Request the stack of `thread_id`. Used by the editor on every
    /// `Stopped` event so it can seek the active buffer to the right
    /// file/line.
    pub fn stack_trace(
        &self,
        thread_id: i64,
    ) -> std_mpsc::Receiver<Result<Vec<StackFrame>, String>> {
        let (sync_tx, sync_rx) = std_mpsc::channel();
        let (result_tx, result_rx) = oneshot::channel();
        let _ = self.cmd_tx.send(DapCommand::StackTrace {
            thread_id,
            result_tx,
        });
        self.rt.spawn(async move {
            let result = result_rx.await.unwrap_or_else(|_| Err("dap: dropped".into()));
            let _ = sync_tx.send(result);
        });
        sync_rx
    }
}

/// Holds one DAP session per launched program. Multi-session support
/// (e.g. attach two debuggers at once) is deferred — v1 keeps a single
/// optional session slot in the manager.
pub struct DapManager {
    rt: Handle,
    /// Swapped by [`DapManager::set_config`] on a config reload; read
    /// when a launch is picked, so a running session is unaffected.
    config: std::sync::RwLock<DebugConfig>,
    trace: crate::trace::DapTrace,
    session: Mutex<Option<DapSession>>,
}

impl DapManager {
    pub fn new(rt: Handle, config: DebugConfig) -> Self {
        let trace = crate::trace::DapTrace::open(config.resolved_trace_path());
        trace.log_note(&format!(
            "kludge-dap manager init (trace={}, {} launch configs)",
            config.trace,
            config.launch.len()
        ));
        Self {
            rt,
            config: std::sync::RwLock::new(config),
            trace,
            session: Mutex::new(None),
        }
    }

    /// The current launch configurations (a snapshot).
    pub fn config(&self) -> DebugConfig {
        self.config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Replace the launch configurations (config reload). The trace
    /// file stays where it was opened.
    pub fn set_config(&self, config: DebugConfig) {
        *self.config.write().unwrap_or_else(|e| e.into_inner()) = config;
    }

    /// Cheap clone of the trace writer so the editor can grab
    /// recent lines for the debug-output panel.
    pub fn trace(&self) -> crate::trace::DapTrace {
        self.trace.clone()
    }

    pub fn current(&self) -> Option<DapSession> {
        self.session.lock().ok()?.clone()
    }

    /// Spawn an adapter actor for `launch` and return both a sync
    /// handle (for the editor) and a receive end for adapter events
    /// (the editor polls this each render tick).
    pub fn start(
        &self,
        launch: LaunchConfig,
    ) -> Result<(DapSession, std_mpsc::Receiver<DapEvent>), String> {
        // Per-launch-config override wins over the built-in adapter
        // table — lets users point at custom builds, npm-installed
        // scripts (`adapter_command = "node"`, `adapter_args = [
        // "<dapDebugServer.js>"]`), wrapper shims, etc.
        let (adapter_program, adapter_args) = if let Some(cmd) =
            launch.adapter_command.clone()
        {
            (
                cmd,
                launch.adapter_args.clone().unwrap_or_default(),
            )
        } else {
            let prog = adapter_program(&launch.adapter)
                .map_err(|e| format!("dap: {e}"))?;
            (prog, adapter_args(&launch.adapter))
        };
        // `tokio::process::Command::spawn` panics without a runtime
        // context — it has to register the child's SIGCHLD handler
        // with the reactor. `DapManager::start` is invoked sync from
        // the editor's event handler, so we explicitly enter the
        // stored runtime for the spawn. The `_guard` keeps the
        // context alive only for `spawn_adapter`; the Child's IO
        // continues working afterwards because the runtime itself
        // outlives the manager.
        self.trace.log_note(&format!(
            "session start | adapter={} program={} args={:?} cwd={:?}",
            launch.adapter, launch.program, launch.args, launch.cwd
        ));

        let transport = adapter_transport(&launch.adapter);
        let trace = self.trace.clone();
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel::<DapCommand>();
        let (event_tx_sync, event_rx_sync) = std_mpsc::channel::<DapEvent>();

        let rt = self.rt.clone();
        let adapter_program = adapter_program.to_string();
        let trace_for_actor = trace.clone();
        // Defer everything to a task so the stdout/TCP wiring can
        // happen async. The sync caller just gets the receiver and
        // can start polling immediately.
        let event_tx_for_actor = event_tx_sync.clone();
        let launch_for_actor = launch.clone();
        let _spawn_guard = self.rt.enter();
        self.rt.spawn(async move {
            // Use the (already variable-substituted) launch cwd so
            // adapter build artifacts (delve's __debug_bin*, etc.)
            // land in the user's project, not in kludge's own dir.
            let spawn_cwd = launch_for_actor
                .cwd
                .as_deref()
                .map(std::path::Path::new);
            // Optional pre-launch build / setup step (e.g.
            // `cargo build`, `cargo test --no-run`). Runs under
            // `sh -c` so the user can pipe / chain commands. On
            // non-zero exit we surface stdout+stderr as Output
            // events and bail without spawning the adapter.
            if let Some(cmd) = launch_for_actor.pre_launch.as_deref() {
                let cmd = cmd.trim();
                if !cmd.is_empty() {
                    let _ = event_tx_for_actor.send(DapEvent::Output {
                        category: "stdout".into(),
                        text: format!("pre_launch: $ {cmd}"),
                    });
                    trace.log_note(&format!("pre_launch: {cmd}"));
                    let mut pl = tokio::process::Command::new("sh");
                    server::apply_env(pl.as_std_mut(), &launch_for_actor.extra_env);
                    pl.arg("-c").arg(cmd);
                    if let Some(dir) = spawn_cwd {
                        pl.current_dir(dir);
                    }
                    let out = pl.output().await;
                    match out {
                        Ok(o) => {
                            if !o.stdout.is_empty() {
                                let _ = event_tx_for_actor.send(DapEvent::Output {
                                    category: "stdout".into(),
                                    text: String::from_utf8_lossy(&o.stdout).into_owned(),
                                });
                            }
                            if !o.stderr.is_empty() {
                                let _ = event_tx_for_actor.send(DapEvent::Output {
                                    category: "stderr".into(),
                                    text: String::from_utf8_lossy(&o.stderr).into_owned(),
                                });
                            }
                            if !o.status.success() {
                                let code = o.status.code().unwrap_or(-1);
                                trace.log_note(&format!("pre_launch exit {code}"));
                                let _ = event_tx_for_actor.send(DapEvent::Output {
                                    category: "stderr".into(),
                                    text: format!("pre_launch failed (exit {code}); aborting launch"),
                                });
                                let _ = event_tx_for_actor.send(DapEvent::Terminated);
                                return;
                            }
                        }
                        Err(e) => {
                            trace.log_note(&format!("pre_launch spawn error: {e}"));
                            let _ = event_tx_for_actor.send(DapEvent::Output {
                                category: "stderr".into(),
                                text: format!("pre_launch spawn error: {e}"),
                            });
                            let _ = event_tx_for_actor.send(DapEvent::Terminated);
                            return;
                        }
                    }
                }
            }
            let spawned = server::spawn_adapter(
                &adapter_program,
                &adapter_args,
                spawn_cwd,
                &launch_for_actor.extra_env,
            );
            let server::AdapterChild { child, stdin, stdout, stderr } = match spawned {
                Ok(c) => c,
                Err(e) => {
                    trace.log_note(&format!("spawn {adapter_program} failed: {e}"));
                    let mut msg = format!("dap: spawn {adapter_program}: {e}");
                    let adapter_name = launch_for_actor.adapter.clone();
                    let is_missing = e.kind() == std::io::ErrorKind::NotFound;
                    if is_missing {
                        if let Some(hint) = install_hint(&adapter_name) {
                            msg.push_str("\n  install: ");
                            msg.push_str(hint);
                        }
                    }
                    let _ = event_tx_for_actor.send(DapEvent::Output {
                        category: "stderr".into(),
                        text: msg,
                    });
                    // If we know how to install this adapter, hand the
                    // command to the editor so it can suspend kludge,
                    // run the installer, then re-launch on success.
                    if is_missing {
                        if let Some((prog, args)) = install_command(&adapter_name) {
                            let _ = event_tx_for_actor.send(DapEvent::AdapterMissing {
                                adapter: adapter_name,
                                install_program: prog,
                                install_args: args,
                            });
                        }
                    }
                    let _ = event_tx_for_actor.send(DapEvent::Terminated);
                    return;
                }
            };

            // For TCP transports, also remember the listen address —
            // vscode-js-debug's parent session sends `startDebugging`
            // reverse-requests asking us to open a SECOND DAP
            // connection to the same dapDebugServer, which is the
            // actual child session that runs user code. We pass the
            // addr through to the actor so it can reconnect on demand.
            let mut listen_addr: Option<String> = None;
            let io = match transport {
                AdapterTransport::Stdio => {
                    if let Some(stderr) = stderr {
                        server::spawn_stderr_tracer(stderr, trace.clone());
                    }
                    let reader = tokio::io::BufReader::new(
                        Box::new(stdout.into_inner()) as server::DapReader,
                    );
                    let writer: server::DapWriter = Box::new(stdin);
                    server::AdapterIo { child, reader, writer }
                }
                AdapterTransport::Tcp => {
                    // delve's `dlv dap` listens on TCP and prints
                    // "DAP server listening at: 127.0.0.1:NNNNN" —
                    // to STDOUT (it uses `fmt.Printf` in delve's
                    // dapCmd). We watch both streams so future TCP
                    // adapters that route to stderr still work.
                    let stderr = match stderr {
                        Some(s) => s,
                        None => {
                            trace.log_note(
                                "tcp transport requested but no child stderr to read",
                            );
                            let _ = event_tx_for_actor.send(DapEvent::Terminated);
                            return;
                        }
                    };
                    let (addr_tx, addr_rx) = tokio::sync::oneshot::channel::<String>();
                    server::spawn_tcp_addr_extract(
                        stdout,
                        stderr,
                        trace.clone(),
                        addr_tx,
                    );
                    let addr = match tokio::time::timeout(
                        std::time::Duration::from_secs(15),
                        addr_rx,
                    )
                    .await
                    {
                        Ok(Ok(a)) => a,
                        Ok(Err(_)) => {
                            trace.log_note("tcp: stderr extractor dropped before listener line");
                            let _ = event_tx_for_actor.send(DapEvent::Terminated);
                            return;
                        }
                        Err(_) => {
                            trace.log_note(
                                "tcp: timed out waiting for adapter to print listen address",
                            );
                            let _ = event_tx_for_actor.send(DapEvent::Output {
                                category: "stderr".into(),
                                text:
                                    "dap: adapter never printed its listen address (timeout)".into(),
                            });
                            let _ = event_tx_for_actor.send(DapEvent::Terminated);
                            return;
                        }
                    };
                    // Drop the now-unused stdin pipe (delve ignores
                    // it once it's on TCP). `stdout` is already
                    // owned by the extractor task. `child` stays
                    // alive so kill_on_drop tears down delve on
                    // session end.
                    drop(stdin);
                    trace.log_note(&format!("tcp: connecting to {addr}"));
                    listen_addr = Some(addr.clone());
                    match server::connect_tcp(child, &addr).await {
                        Ok(io) => io,
                        Err(e) => {
                            trace.log_note(&format!("tcp connect to {addr} failed: {e}"));
                            let _ = event_tx_for_actor.send(DapEvent::Output {
                                category: "stderr".into(),
                                text: format!("dap: tcp connect {addr}: {e}"),
                            });
                            let _ = event_tx_for_actor.send(DapEvent::Terminated);
                            return;
                        }
                    }
                }
            };

            run_actor(
                io,
                launch_for_actor,
                listen_addr,
                cmd_rx,
                event_tx_for_actor,
                trace_for_actor,
            )
            .await;
        });
        let _ = rt; // suppress unused warning if compiled without rt-multi-thread

        let session = DapSession {
            cmd_tx,
            rt: self.rt.clone(),
        };
        if let Ok(mut slot) = self.session.lock() {
            *slot = Some(session.clone());
        }
        Ok((session, event_rx_sync))
    }
}

/// Which transport an adapter uses to speak DAP. Most adapters
/// expose DAP over the child's stdio; delve is the notable
/// exception — `dlv dap` listens on TCP and prints the chosen
/// listen address to its stderr, expecting the client to make a
/// TCP connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AdapterTransport {
    Stdio,
    Tcp,
}

fn adapter_transport(name: &str) -> AdapterTransport {
    match name {
        "delve" => AdapterTransport::Tcp,
        // vscode-js-debug's dapDebugServer.js is TCP-only — it
        // accepts a port on argv and listens, then expects the
        // client to connect over a socket. Stdio mode doesn't exist.
        "js-debug" => AdapterTransport::Tcp,
        _ => AdapterTransport::Stdio,
    }
}

/// Per-adapter spawn metadata.
///
/// Most adapters here are assumed to be on `$PATH`. Users with custom
/// install locations can shim a wrapper script with the same name —
/// keeping kludge's discovery story simple.
///
/// `debugpy` is the exception: we resolve to a *global* python that
/// has debugpy importable so users don't have to `pip install debugpy`
/// into every project venv they want to debug. See
/// [`find_debugpy_python`] for the discovery order.
///
/// | adapter      | program / spawn                    | language(s)    |
/// |--------------|------------------------------------|----------------|
/// | lldb-dap     | `lldb-dap` (stdio)                 | Rust / C / C++ — bundled with Xcode CLI tools |
/// | lldb-vscode  | `lldb-vscode` (stdio)              | predecessor of lldb-dap, older LLVM |
/// | codelldb     | `codelldb --port 0` (stdio mode)   | Rust / C / C++ — separate install (vsix), rust-friendly formatters |
/// | delve        | `dlv dap`                          | Go             |
/// | debugpy      | `<global-py> -m debugpy.adapter`   | Python — discovered, not the project venv |
/// | js-debug     | `js-debug` (vscode-js-debug shim)  | JS / TS / Node |
fn adapter_program(name: &str) -> Result<String, String> {
    match name {
        "lldb-dap" => Ok(find_macos_dev_tool("lldb-dap").unwrap_or_else(|| "lldb-dap".into())),
        "lldb-vscode" => {
            Ok(find_macos_dev_tool("lldb-vscode").unwrap_or_else(|| "lldb-vscode".into()))
        }
        "codelldb" => Ok("codelldb".into()),
        "delve" => Ok("dlv".into()),
        "debugpy" => find_debugpy_python().ok_or_else(|| {
            "debugpy: no global install found. Pick one:\n  \
             uv tool install debugpy        # uses ~/.local/share/uv/tools/debugpy\n  \
             pipx install debugpy           # uses ~/.local/pipx/venvs/debugpy\n  \
             python3 -m venv ~/.kludge/dap/python && \\\n      \
                 ~/.kludge/dap/python/bin/pip install debugpy\n  \
             # or set KLUDGE_DEBUGPY_PYTHON=/path/to/python"
                .into()
        }),
        // `js-debug` resolves to Microsoft's vscode-js-debug, which
        // is published as `@vscode/js-debug` on npm but ships no
        // top-level binary — it's a Node script. Probe `npm root -g`
        // for the package; if present we spawn `node <…/dapDebugServer.js>`
        // (the args side is handled by `adapter_args`). If absent,
        // return a sentinel that will ENOENT on spawn and trigger
        // the AdapterMissing → auto-install (`npm install -g
        // @vscode/js-debug`) → retry flow. After the retry,
        // `find_vscode_js_debug` returns Some and we spawn for real.
        "js-debug" => Ok(if find_vscode_js_debug().is_some() {
            "node".into()
        } else {
            // Any path that doesn't exist — guaranteed ENOENT,
            // surfaces the install flow.
            "@vscode/js-debug".into()
        }),
        _ => Err(format!("unknown adapter {name}")),
    }
}

/// One-line install hint per adapter, shown when spawn returns
/// ENOENT. Plain shell command the user can copy-paste.
fn install_hint(adapter: &str) -> Option<&'static str> {
    match adapter {
        "delve" => Some("go install github.com/go-delve/delve/cmd/dlv@latest"),
        "debugpy" => Some("uv tool install debugpy   # (or `pipx install debugpy`)"),
        "js-debug" => Some(
            "vscode-js-debug isn't published to npm - install it as a VSCode\n  \
             extension and point [[launch]].adapter_command at the unpacked\n  \
             dapDebugServer.js:\n  \
               1. Open VSCode -> install \"JavaScript Debugger\" (ms-vscode.js-debug),\n     \
                  or download the .vsix from\n     \
                  https://marketplace.visualstudio.com/items?itemName=ms-vscode.js-debug\n     \
                  and extract it (it's a zip).\n  \
               2. In ~/.kludge/debug.toml:\n     \
                  adapter_command = \"node\"\n     \
                  adapter_args = [\"<extracted>/extension/src/dapDebugServer.js\", \"0\"]",
        ),
        "codelldb" => Some(
            "download from https://github.com/vadimcn/codelldb/releases, unzip, \
             and set [[launch]].adapter_command to the unpacked codelldb binary",
        ),
        "lldb-dap" | "lldb-vscode" => {
            Some("install Xcode command-line tools (`xcode-select --install`)")
        }
        _ => None,
    }
}

/// Programmatic install command per adapter — split into program +
/// args so kludge can suspend the TUI and run it directly when the
/// user hits F5 on an uninstalled adapter. Distinct from
/// `install_hint` because that one returns a human-readable string
/// with optional follow-up instructions; this returns the exact
/// argv kludge can hand to `Command::new`. Adapters without a clean
/// CLI install path (codelldb, lldb-*, js-debug — vscode-js-debug
/// is an npm package but ships no top-level binary) return `None`;
/// users get the static `install_hint` text instead and configure
/// `[[launch]].adapter_command` themselves.
fn install_command(adapter: &str) -> Option<(String, Vec<String>)> {
    match adapter {
        "delve" => Some((
            "go".into(),
            vec!["install".into(), "github.com/go-delve/delve/cmd/dlv@latest".into()],
        )),
        "debugpy" => Some((
            "uv".into(),
            vec!["tool".into(), "install".into(), "debugpy".into()],
        )),
        // vscode-js-debug isn't on npm. Microsoft does publish
        // pre-built tarballs on GitHub releases — `js-debug-dap-vX.Y
        // .Z.tar.gz` extracts to `js-debug/` with a ready-to-run
        // `src/dapDebugServer.js`. Pull it down via curl + tar into
        // `~/.kludge/dap/js-debug/`, which `find_vscode_js_debug`
        // also checks. Version is pinned here — bump it when a new
        // release ships.
        "js-debug" => Some(js_debug_install_command()),
        _ => None,
    }
}

/// Pinned vscode-js-debug version. Bump when a new release is out:
///   https://github.com/microsoft/vscode-js-debug/releases
const JS_DEBUG_VERSION: &str = "1.94.0";

fn js_debug_install_command() -> (String, Vec<String>) {
    let v = JS_DEBUG_VERSION;
    let url = format!(
        "https://github.com/microsoft/vscode-js-debug/releases/download/\
         v{v}/js-debug-dap-v{v}.tar.gz"
    );
    let home = dirs::home_dir()
        .map(|h| h.display().to_string())
        .unwrap_or_else(|| "~".into());
    let dest = format!("{home}/.kludge/dap");
    let tarball = format!("{dest}/js-debug-v{v}.tar.gz");
    // One shell pipeline: ensure dir exists, fetch tarball, untar,
    // clean up. `set -e` so any step's failure fails the whole
    // install (kludge's `success: bool` reflects the exit code).
    let script = format!(
        "set -e && \
         mkdir -p {dest:?} && \
         echo 'kludge: downloading vscode-js-debug v{v}...' && \
         curl -fL --progress-bar -o {tarball:?} {url:?} && \
         echo 'kludge: extracting...' && \
         tar xzf {tarball:?} -C {dest:?} && \
         rm -f {tarball:?} && \
         echo 'kludge: installed at {dest}/js-debug/'"
    );
    ("sh".into(), vec!["-c".into(), script])
}

/// Find an installed `vscode-js-debug` and return the absolute path
/// to its `dapDebugServer.js` script. Search order:
///
///  1. `~/.kludge/dap/js-debug/src/dapDebugServer.js` — kludge-managed
///     install, created by the auto-install flow (curl + tar from
///     Microsoft's GitHub releases).
///  2. `$NPM_GLOBAL/@vscode/js-debug/src/dapDebugServer.js` — left in
///     for users who do happen to have it installed via some npm
///     fork; harmless probe.
///
/// Returns None if neither is found, in which case callers fall back
/// to the install path.
fn find_vscode_js_debug() -> Option<String> {
    if let Some(home) = dirs::home_dir() {
        let kludge_managed = home
            .join(".kludge/dap/js-debug/src/dapDebugServer.js")
            .display()
            .to_string();
        if std::path::Path::new(&kludge_managed).exists() {
            return Some(kludge_managed);
        }
    }
    let out = std::process::Command::new("npm")
        .args(["root", "-g"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let root = String::from_utf8(out.stdout).ok()?;
    let root = root.trim();
    if root.is_empty() {
        return None;
    }
    let candidate = format!("{root}/@vscode/js-debug/src/dapDebugServer.js");
    if std::path::Path::new(&candidate).exists() {
        Some(candidate)
    } else {
        None
    }
}

/// Find a global Python interpreter that has `debugpy` importable.
/// Search order — first match wins:
///
///  1. `$KLUDGE_DEBUGPY_PYTHON` env override.
///  2. `~/.kludge/dap/python/bin/python` — kludge-managed venv.
///  3. `~/.local/pipx/venvs/debugpy/bin/python` — `pipx install debugpy`.
///  4. `~/.local/share/uv/tools/debugpy/bin/python` — `uv tool install debugpy`.
///
/// We deliberately do *not* fall back to bare `python`/`python3` on
/// `$PATH`: that's how you end up depending on a per-project pyenv
/// having debugpy installed, which is exactly the friction this
/// resolver is here to remove.
/// Resolve a macOS Xcode / Command Line Tools binary (`lldb-dap`,
/// `lldb-vscode`) that isn't always on the user's `$PATH`. Most
/// macOS users have these installed under
/// `/Library/Developer/CommandLineTools/usr/bin/` or
/// `/Applications/Xcode.app/...`, but neither of those is exported
/// by default. Search order:
///
///  1. `$PATH` lookup (caller's `which` semantics) — keeps custom
///     installs (e.g. a Homebrew LLVM build) wins-able.
///  2. `xcrun -f <name>` — the canonical Apple-blessed lookup. Picks
///     up whichever toolchain is the user's active `xcode-select`.
///  3. Hardcoded fallbacks for the two stock install locations.
///
/// None → nothing found; caller falls back to the bare name and
/// lets spawn ENOENT surface the standard install hint.
fn find_macos_dev_tool(name: &str) -> Option<String> {
    if let Ok(out) = std::process::Command::new("which").arg(name).output() {
        if out.status.success() {
            let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !path.is_empty() && std::path::Path::new(&path).exists() {
                return Some(path);
            }
        }
    }
    if let Ok(out) = std::process::Command::new("xcrun")
        .args(["-f", name])
        .output()
    {
        if out.status.success() {
            let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !path.is_empty() && std::path::Path::new(&path).exists() {
                return Some(path);
            }
        }
    }
    for candidate in [
        format!("/Library/Developer/CommandLineTools/usr/bin/{name}"),
        format!("/Applications/Xcode.app/Contents/Developer/usr/bin/{name}"),
    ] {
        if std::path::Path::new(&candidate).exists() {
            return Some(candidate);
        }
    }
    None
}

fn find_debugpy_python() -> Option<String> {
    let mut candidates: Vec<String> = Vec::new();
    if let Ok(p) = std::env::var("KLUDGE_DEBUGPY_PYTHON") {
        if !p.is_empty() {
            candidates.push(p);
        }
    }
    if let Some(home) = dirs::home_dir() {
        candidates.push(
            home.join(".kludge/dap/python/bin/python")
                .display()
                .to_string(),
        );
        candidates.push(
            home.join(".local/pipx/venvs/debugpy/bin/python")
                .display()
                .to_string(),
        );
        candidates.push(
            home.join(".local/share/uv/tools/debugpy/bin/python")
                .display()
                .to_string(),
        );
    }
    candidates.into_iter().find(|p| python_has_debugpy(p))
}

/// Probe `python` by running `python -c "import debugpy"`. Returns
/// false if the path doesn't exist, isn't executable, or the import
/// fails. Stdout/stderr suppressed so the probe is silent.
fn python_has_debugpy(python: &str) -> bool {
    if !std::path::Path::new(python).exists() {
        return false;
    }
    std::process::Command::new(python)
        .args(["-c", "import debugpy"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn adapter_args(name: &str) -> Vec<String> {
    match name {
        // lldb-dap / lldb-vscode run on stdio by default.
        "lldb-dap" | "lldb-vscode" => Vec::new(),
        // codelldb's stdio-protocol mode. (Newer codelldb releases
        // also accept --port=0, but stdio keeps us off TCP.)
        "codelldb" => vec!["--port".into(), "0".into()],
        "delve" => vec!["dap".into()],
        "debugpy" => vec!["-m".into(), "debugpy.adapter".into()],
        // See `adapter_program("js-debug")` — when @vscode/js-debug
        // is present we spawn `node <dapDebugServer.js> 0`. The
        // trailing `0` asks the OS for a free ephemeral port; the
        // server prints `Debug server listening at <port>` and our
        // `parse_listening_addr` picks it up. If the probe fails we
        // return [] (the sentinel program path will ENOENT before
        // args matter).
        "js-debug" => match find_vscode_js_debug() {
            Some(path) => vec![path, "0".into()],
            None => Vec::new(),
        },
        _ => Vec::new(),
    }
}

// ---------------------------------------------------------------------
// Actor loop
// ---------------------------------------------------------------------

struct ActorState {
    seq: u64,
    pending: HashMap<u64, oneshot::Sender<Message>>,
    /// Tracks where we are in the spec handshake. Used to chain
    /// initialize → launch from inside `handle_incoming` without
    /// awaiting on a oneshot before the main loop is even running
    /// — that deadlocks because the reader puts the response on
    /// the inbox that nothing drains until the loop starts.
    handshake: HandshakePhase,
}

/// Stable identifier for one DAP session (TCP/stdio connection).
type SessionId = usize;

/// A non-active DAP session — its protocol state + writer parked
/// while the actor talks to a different session. vscode-js-debug
/// creates one of these per `startDebugging` reverse-request
/// (one per Node worker thread, browser tab, etc.). When the user
/// switches focus to a parked session, we swap it into the
/// "active" slot (the top-level `state` / `io.writer`).
///
/// `pending` carries any in-flight request oneshots from when
/// this session was active. They survive the park so responses
/// arriving on this session's reader still resolve their callers.
struct ParkedSession {
    /// Human-readable label for logs ("parent", "child(node:13357)",
    /// "session-3", …). Read by the auto-promote trace line so
    /// debugging multi-session issues doesn't reduce to bare ids.
    /// The owning `SessionId` is the `parked_sessions` HashMap key —
    /// no need to duplicate it on the struct.
    label: String,
    writer: server::DapWriter,
    state: Arc<AsyncMutex<ActorState>>,
    next_after_initialize: Option<(String, Value)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HandshakePhase {
    SentInitialize,
    /// We've sent the post-initialize request (`launch` for the
    /// initial bootstrap, `attach` for vscode-js-debug child
    /// sessions). The variant doesn't distinguish — we check the
    /// response's `command` field to match.
    SentLaunchOrAttach,
    /// We've received the `initialized` event and forwarded it to
    /// the editor. From here on out the editor drives setBreakpoints
    /// + configurationDone.
    Initialized,
}

/// Internal actor-only events. Used to bridge from a spawned task
/// (e.g. the TCP-connect for a vscode-js-debug child session) back
/// to the main loop, since the connect can't happen inline without
/// stalling the loop's drain of the parent connection.
enum ActorInternal {
    /// A child DAP connection has been opened (vscode-js-debug's
    /// startDebugging flow). The main loop swaps its writer to this
    /// new connection, spawns a reader feeding the same inbox,
    /// resets seq/pending/handshake, and kicks off
    /// initialize → request_command with `configuration` as args.
    ChildConnected {
        reader: tokio::io::BufReader<server::DapReader>,
        writer: server::DapWriter,
        request_command: String,
        configuration: Value,
    },
    ChildConnectFailed(String),
}

async fn run_actor(
    mut io: AdapterIo,
    launch: LaunchConfig,
    listen_addr: Option<String>,
    mut cmd_rx: mpsc::UnboundedReceiver<DapCommand>,
    event_tx: std_mpsc::Sender<DapEvent>,
    trace: crate::trace::DapTrace,
) {
    let (inbox_tx, mut inbox_rx) = mpsc::unbounded_channel::<(SessionId, Message)>();
    // Active session always lives at top-level. Parked sessions
    // (vscode-js-debug children that aren't currently the focus)
    // sit in `parked_sessions` until a Stopped event from one of
    // them auto-promotes them, or until the user manually
    // switches. The bootstrap connection is session 0.
    let mut active_session_id: SessionId = 0;
    let mut next_session_id: SessionId = 1;
    let mut parked_sessions: HashMap<SessionId, ParkedSession> = HashMap::new();
    server::spawn_reader(io.reader, active_session_id, inbox_tx.clone(), trace.clone());

    let (internal_tx, mut internal_rx) = mpsc::unbounded_channel::<ActorInternal>();

    let mut state = std::sync::Arc::new(AsyncMutex::new(ActorState {
        seq: 1,
        pending: HashMap::new(),
        handshake: HandshakePhase::SentInitialize,
    }));

    // ---- handshake kick-off ----
    //
    // Per spec the client awaits each response. We can't `.await`
    // for the response *here* — responses arrive on `inbox_rx`
    // which only the main `select!` loop below drains; awaiting
    // would deadlock. Instead we fire `initialize` fire-and-forget
    // and let the main loop chain `launch` (or `attach`, for a
    // child) from inside the inbox handler when the initialize
    // response lands.
    if let Err(e) = send_request(
        &state,
        &mut io.writer,
        "initialize",
        initialize_args("kludge"),
        &trace,
    )
    .await
    {
        trace.log_note(&format!("initialize send failed: {e}"));
        let _ = event_tx.send(DapEvent::Output {
            category: "stderr".into(),
            text: format!("initialize: {e}"),
        });
        let _ = event_tx.send(DapEvent::Terminated);
        return;
    }
    trace.log_note("initialize sent, awaiting response via main loop");
    // What to send after the next `initialize` response. Initially
    // the bootstrap launch; gets overwritten when a child session
    // boots from a `startDebugging` reverse-request (`attach` with
    // the supplied `configuration`).
    let mut next_after_initialize: Option<(String, Value)> =
        Some(("launch".to_string(), launch_args(&launch)));

    // ---- main loop ----
    loop {
        tokio::select! {
            cmd = cmd_rx.recv() => {
                let Some(cmd) = cmd else { break };
                if !handle_command(cmd, &state, &mut io.writer, &event_tx, &trace).await {
                    break;
                }
            }
            internal = internal_rx.recv() => {
                let Some(internal) = internal else { break };
                match internal {
                    ActorInternal::ChildConnected {
                        reader,
                        writer,
                        request_command,
                        configuration,
                    } => {
                        // Allocate a new session id. Park the
                        // CURRENT (active) session under its
                        // existing id, then swap in the new child
                        // as active. Old writer stays alive (in
                        // the parked session) so vscode-js-debug
                        // doesn't see a half-close and evict
                        // pending-target entries.
                        let new_id = next_session_id;
                        next_session_id += 1;
                        let parked_label = if active_session_id == 0 {
                            "parent".to_string()
                        } else {
                            format!("session-{active_session_id}")
                        };
                        // Park: move current state/writer/next out.
                        let parked_writer = std::mem::replace(&mut io.writer, writer);
                        let fresh_state = Arc::new(AsyncMutex::new(ActorState {
                            seq: 1,
                            pending: HashMap::new(),
                            handshake: HandshakePhase::SentInitialize,
                        }));
                        let parked_state = std::mem::replace(&mut state, fresh_state);
                        let parked_next =
                            std::mem::replace(&mut next_after_initialize, None);
                        let parked_id = active_session_id;
                        parked_sessions.insert(
                            parked_id,
                            ParkedSession {
                                label: parked_label.clone(),
                                writer: parked_writer,
                                state: parked_state,
                                next_after_initialize: parked_next,
                            },
                        );
                        active_session_id = new_id;
                        trace.log_note(&format!(
                            "child session {new_id} connected; parked {parked_label} \
                             (id {parked_id}; will send {request_command} after initialize)"
                        ));
                        // Spawn a reader for the new child tagged
                        // with its session id.
                        server::spawn_reader(
                            reader,
                            new_id,
                            inbox_tx.clone(),
                            trace.clone(),
                        );
                        next_after_initialize = Some((request_command, configuration));
                        if let Err(e) = send_request(
                            &state,
                            &mut io.writer,
                            "initialize",
                            initialize_args("kludge"),
                            &trace,
                        )
                        .await
                        {
                            trace.log_note(&format!("child initialize send failed: {e}"));
                            let _ = event_tx.send(DapEvent::Output {
                                category: "stderr".into(),
                                text: format!("child initialize: {e}"),
                            });
                            let _ = event_tx.send(DapEvent::Terminated);
                            break;
                        }
                    }
                    ActorInternal::ChildConnectFailed(msg) => {
                        trace.log_note(&msg);
                        let _ = event_tx.send(DapEvent::Output {
                            category: "stderr".into(),
                            text: msg,
                        });
                    }
                }
            }
            tagged = inbox_rx.recv() => {
                let Some((source_session, msg)) = tagged else { break };
                let from_parked = source_session != active_session_id;
                // Auto-promote: if a parked session fires a
                // `Stopped` event, swap it into the active slot so
                // step ops (which target the active session) act
                // on whatever just paused. This is the v1 model;
                // a future manual session-picker UI can override.
                if from_parked
                    && matches!(&msg, Message::Event { event, .. } if event == "stopped")
                {
                    if let Some(target) = parked_sessions.remove(&source_session) {
                        trace.log_note(&format!(
                            "auto-promote {} (id {source_session}) -> active \
                             (was id {active_session_id}); reason: stopped event",
                            target.label,
                        ));
                        // Park the current active session under its id.
                        let cur_label = if active_session_id == 0 {
                            "parent".into()
                        } else {
                            format!("session-{active_session_id}")
                        };
                        let parked_writer =
                            std::mem::replace(&mut io.writer, target.writer);
                        let parked_state =
                            std::mem::replace(&mut state, target.state);
                        let parked_next = std::mem::replace(
                            &mut next_after_initialize,
                            target.next_after_initialize,
                        );
                        parked_sessions.insert(
                            active_session_id,
                            ParkedSession {
                                label: cur_label,
                                writer: parked_writer,
                                state: parked_state,
                                next_after_initialize: parked_next,
                            },
                        );
                        active_session_id = source_session;
                    }
                }
                // Responses from parked sessions need their own
                // pending map. Fish the oneshot from the parked
                // state and fire it without touching the active
                // session.
                if from_parked
                    && let Message::Response { request_seq, .. } = &msg
                    && let Some(parked) = parked_sessions.get_mut(&source_session)
                {
                    let pending = {
                        let mut s = parked.state.lock().await;
                        s.pending.remove(request_seq)
                    };
                    if let Some(tx) = pending {
                        let _ = tx.send(msg);
                    }
                    continue;
                }
                // Other parked-session messages (Output, Continued,
                // Terminated, …) get surfaced to the editor too,
                // but as plain events without session context for
                // v1. Skip the active-session handshake routing
                // below so we don't mis-attribute their state.
                if from_parked {
                    handle_incoming(msg, &state, &event_tx).await;
                    continue;
                }
                // Reverse-requests come in on the adapter→client
                // channel and need a Response back, not handshake
                // routing. Handle them before the response /
                // handshake branches so we don't accidentally treat
                // them as one of ours.
                if let Message::Request { seq, command, arguments } = &msg {
                    match command.as_str() {
                        "startDebugging" => {
                            handle_start_debugging(
                                *seq,
                                arguments,
                                &state,
                                &mut io.writer,
                                listen_addr.as_deref(),
                                &internal_tx,
                                &trace,
                                &event_tx,
                            )
                            .await;
                        }
                        other => {
                            // Anything else (runInTerminal,
                            // future protocol additions) we don't
                            // implement — respond with success:false
                            // so the adapter doesn't hang waiting.
                            reject_reverse_request(
                                *seq,
                                other,
                                &state,
                                &mut io.writer,
                                &trace,
                                &event_tx,
                            )
                            .await;
                        }
                    }
                    continue;
                }
                // Drive the spec handshake state machine: when
                // initialize's response lands, send the chained
                // request (`launch` for the bootstrap, `attach` for
                // a child session). When that response lands, just
                // wait for the `initialized` event — the editor
                // drives setBreakpoints + configurationDone from
                // there.
                if let Message::Response { command, success, body, .. } = &msg {
                    let phase = state.lock().await.handshake;
                    if !success {
                        trace.log_note(&format!(
                            "handshake: {command} response failure at phase {phase:?}"
                        ));
                    } else if phase == HandshakePhase::SentInitialize && command == "initialize" {
                        // Capture `exceptionBreakpointFilters` so the
                        // editor can render its toggle popup. Empty
                        // / missing → empty Vec, which the editor
                        // surfaces as "this adapter has no exception
                        // filters."
                        let filters = parse_exception_filters(body);
                        if !filters.is_empty() {
                            trace.log_note(&format!(
                                "initialize: {} exception filter(s)",
                                filters.len()
                            ));
                        }
                        let _ = event_tx.send(DapEvent::ExceptionFilters(filters));
                        if let Some((req_cmd, req_args)) = next_after_initialize.take() {
                            trace.log_note(&format!(
                                "initialize response received; sending {req_cmd}"
                            ));
                            if let Err(e) = send_request(
                                &state,
                                &mut io.writer,
                                &req_cmd,
                                req_args,
                                &trace,
                            )
                            .await
                            {
                                trace.log_note(&format!("{req_cmd} send failed: {e}"));
                                let _ = event_tx.send(DapEvent::Output {
                                    category: "stderr".into(),
                                    text: format!("{req_cmd}: {e}"),
                                });
                                let _ = event_tx.send(DapEvent::Terminated);
                                break;
                            }
                            state.lock().await.handshake = HandshakePhase::SentLaunchOrAttach;
                        }
                    } else if phase == HandshakePhase::SentLaunchOrAttach
                        && (command == "launch" || command == "attach")
                    {
                        trace.log_note(&format!(
                            "{command} response received; waiting for initialized event",
                        ));
                        // We don't transition to Initialized until
                        // the *event* lands — some adapters take a
                        // moment after the response before they're
                        // ready for setBreakpoints / configurationDone.
                    }
                }
                if let Message::Event { event, .. } = &msg {
                    if event == "initialized" {
                        state.lock().await.handshake = HandshakePhase::Initialized;
                    }
                }
                handle_incoming(msg, &state, &event_tx).await;
            }
        }
    }

    let _ = io.child.kill().await;
}

/// Respond to vscode-js-debug's `startDebugging` reverse-request:
/// acknowledge with success on the parent's writer, then spawn a
/// task that opens a fresh DAP connection to the same TCP server.
/// The new connection is handed back via the actor's internal
/// channel; the main loop swaps the writer + restarts the handshake.
///
/// If `listen_addr` is None (stdio adapters, or TCP setup didn't
/// record the addr for whatever reason), we still respond success
/// but log + surface that we can't open a child. In practice this
/// only ever fires for vscode-js-debug, which is TCP-only.
async fn handle_start_debugging(
    request_seq: u64,
    arguments: &Value,
    state: &std::sync::Arc<AsyncMutex<ActorState>>,
    writer: &mut server::DapWriter,
    listen_addr: Option<&str>,
    internal_tx: &mpsc::UnboundedSender<ActorInternal>,
    trace: &crate::trace::DapTrace,
    event_tx: &std_mpsc::Sender<DapEvent>,
) {
    // Pull out the two fields we care about. Defaults match
    // vscode-js-debug's usage (`request: "attach"` with an opaque
    // `configuration` object containing `__pendingTargetId`).
    let request_command = arguments
        .get("request")
        .and_then(|v| v.as_str())
        .unwrap_or("attach")
        .to_string();
    let configuration = arguments
        .get("configuration")
        .cloned()
        .unwrap_or(Value::Object(Default::default()));
    trace.log_note(&format!(
        "reverse-request startDebugging seq={request_seq} request={request_command}"
    ));

    // Acknowledge on the parent writer before doing anything else
    // — the adapter waits for this response before it'll spawn the
    // child target.
    if let Err(e) = send_response(state, writer, request_seq, "startDebugging", true, None, trace).await {
        trace.log_note(&format!("startDebugging response send failed: {e}"));
    }

    let Some(addr) = listen_addr.map(str::to_string) else {
        let msg = "dap: startDebugging arrived but no TCP listen-addr saved \
                   (multi-session is only wired for TCP adapters)";
        trace.log_note(msg);
        let _ = event_tx.send(DapEvent::Output {
            category: "stderr".into(),
            text: msg.into(),
        });
        return;
    };

    // Open the child connection off the main loop — connect can
    // block briefly on TCP handshake and we don't want to stall the
    // parent reader. The internal channel hands the live reader +
    // writer back to the main loop, which does the writer-swap.
    let internal_tx = internal_tx.clone();
    let trace_c = trace.clone();
    tokio::spawn(async move {
        match tokio::net::TcpStream::connect(&addr).await {
            Ok(stream) => {
                stream.set_nodelay(true).ok();
                let (r, w) = stream.into_split();
                let reader = tokio::io::BufReader::new(Box::new(r) as server::DapReader);
                let writer: server::DapWriter = Box::new(w);
                trace_c.log_note(&format!("child DAP connected to {addr}"));
                let _ = internal_tx.send(ActorInternal::ChildConnected {
                    reader,
                    writer,
                    request_command,
                    configuration,
                });
            }
            Err(e) => {
                let _ = internal_tx.send(ActorInternal::ChildConnectFailed(format!(
                    "dap: child connect to {addr} failed: {e}"
                )));
            }
        }
    });
}

/// Generic rejection for reverse-requests we don't implement
/// (`runInTerminal` in particular). Responding `success: false`
/// keeps the adapter from hanging — most adapters fall back to a
/// degraded mode (e.g. lldb-dap will run the debuggee inline, then
/// fail the launch with a clearer error).
async fn reject_reverse_request(
    request_seq: u64,
    command: &str,
    state: &std::sync::Arc<AsyncMutex<ActorState>>,
    writer: &mut server::DapWriter,
    trace: &crate::trace::DapTrace,
    event_tx: &std_mpsc::Sender<DapEvent>,
) {
    trace.log_note(&format!(
        "reverse-request {command} seq={request_seq} - rejecting (not implemented)"
    ));
    let msg = format!("kludge does not implement reverse-request `{command}`");
    if let Err(e) =
        send_response(state, writer, request_seq, command, false, Some(msg.clone()), trace).await
    {
        trace.log_note(&format!("{command} rejection send failed: {e}"));
    }
    let _ = event_tx.send(DapEvent::Output {
        category: "stderr".into(),
        text: format!("dap: rejected `{command}` reverse-request (not supported)"),
    });
}

/// Build + send a `Response` message. The adapter side matches it
/// by `request_seq` against the request we received from them.
async fn send_response(
    state: &std::sync::Arc<AsyncMutex<ActorState>>,
    writer: &mut server::DapWriter,
    request_seq: u64,
    command: &str,
    success: bool,
    message: Option<String>,
    trace: &crate::trace::DapTrace,
) -> std::io::Result<()> {
    let seq = {
        let mut s = state.lock().await;
        let n = s.seq;
        s.seq += 1;
        n
    };
    let msg = Message::Response {
        seq,
        request_seq,
        success,
        command: command.to_string(),
        message,
        body: Value::Null,
    };
    server::send(writer, &msg, trace).await
}

async fn handle_command(
    cmd: DapCommand,
    state: &std::sync::Arc<AsyncMutex<ActorState>>,
    writer: &mut server::DapWriter,
    event_tx: &std_mpsc::Sender<DapEvent>,
    trace: &crate::trace::DapTrace,
) -> bool {
    match cmd {
        DapCommand::Launch { config, result_tx } => {
            let args = launch_args(&config);
            match send_request(state, writer, "launch", args, trace).await {
                Ok(_) => {
                    let _ = result_tx.send(Ok(()));
                }
                Err(e) => {
                    let _ = result_tx.send(Err(e));
                }
            }
        }
        DapCommand::SetBreakpoints { file, breakpoints, result_tx } => {
            let lines: Vec<u32> = breakpoints.iter().map(|b| b.line).collect();
            let bp_json: Vec<serde_json::Value> = breakpoints
                .iter()
                .map(|b| {
                    let mut o = serde_json::Map::new();
                    o.insert("line".into(), serde_json::Value::Number(b.line.into()));
                    if let Some(c) = &b.condition {
                        o.insert("condition".into(), serde_json::Value::String(c.clone()));
                    }
                    if let Some(m) = &b.log_message {
                        o.insert("logMessage".into(), serde_json::Value::String(m.clone()));
                    }
                    if let Some(h) = &b.hit_condition {
                        o.insert("hitCondition".into(), serde_json::Value::String(h.clone()));
                    }
                    serde_json::Value::Object(o)
                })
                .collect();
            let args = serde_json::json!({
                "source": { "path": file.display().to_string() },
                "breakpoints": bp_json,
                "lines": lines,
                "sourceModified": false,
            });
            // Register the pending oneshot + send fire-and-forget,
            // then spawn a task that awaits the response. Awaiting
            // inside `handle_command` deadlocks: we're in the same
            // task that drains the inbox, so the response never
            // reaches `handle_incoming` to fire the oneshot.
            let rx = match register_and_send(state, writer, "setBreakpoints", args, trace).await {
                Ok(rx) => rx,
                Err(e) => {
                    let _ = result_tx.send(Err(e));
                    return true;
                }
            };
            let event_tx_clone = event_tx.clone();
            tokio::spawn(async move {
                let response = rx
                    .await
                    .map_err(|_| "dap: setBreakpoints response dropped".to_string());
                match response {
                    Ok(Message::Response { body, success, message, .. }) => {
                        if success {
                            let resolved = parse_resolved_breakpoints(&file, &body);
                            let _ = event_tx_clone.send(DapEvent::BreakpointsUpdated(resolved.clone()));
                            let _ = result_tx.send(Ok(resolved));
                        } else {
                            let _ = result_tx.send(Err(message.unwrap_or_else(
                                || "setBreakpoints failed".into(),
                            )));
                        }
                    }
                    Ok(_) => {
                        let _ = result_tx.send(Err(
                            "setBreakpoints: unexpected message type".into(),
                        ));
                    }
                    Err(e) => {
                        let _ = result_tx.send(Err(e));
                    }
                }
            });
        }
        DapCommand::ConfigurationDone => {
            let _ = send_request(state, writer, "configurationDone", serde_json::json!({}), trace).await;
        }
        DapCommand::Continue => {
            let _ = send_request(state, writer, "continue", serde_json::json!({ "threadId": 1 }), trace).await;
            let _ = event_tx.send(DapEvent::Continued);
        }
        DapCommand::Pause => {
            let _ = send_request(state, writer, "pause", serde_json::json!({ "threadId": 1 }), trace).await;
        }
        DapCommand::StepOver { thread_id } => {
            let _ = send_request(state, writer, "next", serde_json::json!({ "threadId": thread_id }), trace).await;
        }
        DapCommand::StepIn { thread_id } => {
            let _ = send_request(state, writer, "stepIn", serde_json::json!({ "threadId": thread_id }), trace).await;
        }
        DapCommand::StepOut { thread_id } => {
            let _ = send_request(state, writer, "stepOut", serde_json::json!({ "threadId": thread_id }), trace).await;
        }
        DapCommand::StackTrace { thread_id, result_tx } => {
            let args = serde_json::json!({
                "threadId": thread_id,
                "startFrame": 0,
                "levels": 20,
            });
            // Same fire-and-forget + spawn-await pattern as
            // SetBreakpoints — awaiting inline would deadlock the
            // actor's main loop against the response that only the
            // loop can deliver.
            let rx = match register_and_send(state, writer, "stackTrace", args, trace).await {
                Ok(rx) => rx,
                Err(e) => {
                    let _ = result_tx.send(Err(e));
                    return true;
                }
            };
            tokio::spawn(async move {
                let response = rx
                    .await
                    .map_err(|_| "dap: stackTrace response dropped".to_string());
                match response {
                    Ok(Message::Response { body, success, message, .. }) => {
                        if success {
                            let _ = result_tx.send(Ok(parse_stack_frames(&body)));
                        } else {
                            let _ = result_tx.send(Err(message.unwrap_or_else(
                                || "stackTrace failed".into(),
                            )));
                        }
                    }
                    Ok(_) => {
                        let _ = result_tx.send(Err(
                            "stackTrace: unexpected message type".into(),
                        ));
                    }
                    Err(e) => {
                        let _ = result_tx.send(Err(e));
                    }
                }
            });
        }
        DapCommand::Scopes { frame_id, result_tx } => {
            let args = serde_json::json!({ "frameId": frame_id });
            let rx = match register_and_send(state, writer, "scopes", args, trace).await {
                Ok(rx) => rx,
                Err(e) => {
                    let _ = result_tx.send(Err(e));
                    return true;
                }
            };
            tokio::spawn(async move {
                let response = rx.await.map_err(|_| "dap: scopes response dropped".to_string());
                match response {
                    Ok(Message::Response { body, success, message, .. }) => {
                        if success {
                            let _ = result_tx.send(Ok(parse_scopes(&body)));
                        } else {
                            let _ = result_tx.send(Err(message.unwrap_or_else(|| "scopes failed".into())));
                        }
                    }
                    Ok(_) => {
                        let _ = result_tx.send(Err("scopes: unexpected message".into()));
                    }
                    Err(e) => {
                        let _ = result_tx.send(Err(e));
                    }
                }
            });
        }
        DapCommand::Variables { variables_reference, result_tx } => {
            let args = serde_json::json!({ "variablesReference": variables_reference });
            let rx = match register_and_send(state, writer, "variables", args, trace).await {
                Ok(rx) => rx,
                Err(e) => {
                    let _ = result_tx.send(Err(e));
                    return true;
                }
            };
            tokio::spawn(async move {
                let response = rx.await.map_err(|_| "dap: variables response dropped".to_string());
                match response {
                    Ok(Message::Response { body, success, message, .. }) => {
                        if success {
                            let _ = result_tx.send(Ok(parse_variables(&body)));
                        } else {
                            let _ = result_tx.send(Err(message.unwrap_or_else(|| "variables failed".into())));
                        }
                    }
                    Ok(_) => {
                        let _ = result_tx.send(Err("variables: unexpected message".into()));
                    }
                    Err(e) => {
                        let _ = result_tx.send(Err(e));
                    }
                }
            });
        }
        DapCommand::Evaluate { expression, frame_id, context, result_tx } => {
            // `frameId` is omitted when 0 — DAP spec says some
            // adapters interpret 0 as "no frame" rather than the
            // top frame. Send it only when meaningful.
            let mut args = serde_json::json!({
                "expression": expression,
                "context": context,
            });
            if frame_id != 0 {
                args.as_object_mut().unwrap().insert(
                    "frameId".into(),
                    serde_json::Value::Number(frame_id.into()),
                );
            }
            let rx = match register_and_send(state, writer, "evaluate", args, trace).await {
                Ok(rx) => rx,
                Err(e) => {
                    let _ = result_tx.send(Err(e));
                    return true;
                }
            };
            tokio::spawn(async move {
                let response = rx.await.map_err(|_| "dap: evaluate response dropped".to_string());
                match response {
                    Ok(Message::Response { body, success, message, .. }) => {
                        if success {
                            let value = body
                                .get("result")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            let ty = body
                                .get("type")
                                .and_then(|v| v.as_str())
                                .map(String::from);
                            let _ = result_tx.send(Ok(EvalResult { value, ty }));
                        } else {
                            let _ = result_tx.send(Err(
                                message.unwrap_or_else(|| "evaluate failed".into()),
                            ));
                        }
                    }
                    Ok(_) => {
                        let _ = result_tx.send(Err("evaluate: unexpected message".into()));
                    }
                    Err(e) => {
                        let _ = result_tx.send(Err(e));
                    }
                }
            });
        }
        DapCommand::Threads { result_tx } => {
            let rx = match register_and_send(
                state,
                writer,
                "threads",
                serde_json::json!({}),
                trace,
            )
            .await
            {
                Ok(rx) => rx,
                Err(e) => {
                    let _ = result_tx.send(Err(e));
                    return true;
                }
            };
            tokio::spawn(async move {
                let response = rx
                    .await
                    .map_err(|_| "dap: threads response dropped".to_string());
                match response {
                    Ok(Message::Response { body, success, message, .. }) => {
                        if success {
                            let _ = result_tx.send(Ok(parse_threads(&body)));
                        } else {
                            let _ = result_tx.send(Err(message.unwrap_or_else(
                                || "threads failed".into(),
                            )));
                        }
                    }
                    Ok(_) => {
                        let _ = result_tx.send(Err("threads: unexpected message".into()));
                    }
                    Err(e) => {
                        let _ = result_tx.send(Err(e));
                    }
                }
            });
        }
        DapCommand::SetExceptionBreakpoints { filters } => {
            let args = serde_json::json!({
                "filters": filters,
            });
            let _ = send_request(state, writer, "setExceptionBreakpoints", args, trace).await;
        }
        DapCommand::Terminate => {
            let _ = send_request(state, writer, "disconnect", serde_json::json!({ "terminateDebuggee": true }), trace).await;
            let _ = event_tx.send(DapEvent::Terminated);
            return false;
        }
    }
    true
}

fn parse_threads(body: &Value) -> Vec<Thread> {
    body.get("threads")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|t| {
                    let id = t.get("id").and_then(|v| v.as_i64())?;
                    let name = t
                        .get("name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("(unnamed)")
                        .to_string();
                    Some(Thread { id, name })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_exception_filters(body: &Value) -> Vec<ExceptionFilter> {
    body.get("exceptionBreakpointFilters")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .map(|f| ExceptionFilter {
                    id: f
                        .get("filter")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    label: f
                        .get("label")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    default: f
                        .get("default")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false),
                    supports_condition: f
                        .get("supportsCondition")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false),
                    description: f
                        .get("description")
                        .and_then(|v| v.as_str())
                        .map(String::from),
                })
                .filter(|f| !f.id.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn parse_scopes(body: &Value) -> Vec<Scope> {
    body.get("scopes")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .map(|s| Scope {
                    name: s.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                    variables_reference: s
                        .get("variablesReference")
                        .and_then(|v| v.as_i64())
                        .unwrap_or(0),
                    expensive: s.get("expensive").and_then(|v| v.as_bool()).unwrap_or(false),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_variables(body: &Value) -> Vec<Variable> {
    body.get("variables")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .map(|v| Variable {
                    name: v.get("name").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                    value: v.get("value").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                    ty: v.get("type").and_then(|x| x.as_str()).map(String::from),
                    variables_reference: v
                        .get("variablesReference")
                        .and_then(|x| x.as_i64())
                        .unwrap_or(0),
                })
                .collect()
        })
        .unwrap_or_default()
}

async fn handle_incoming(
    msg: Message,
    state: &std::sync::Arc<AsyncMutex<ActorState>>,
    event_tx: &std_mpsc::Sender<DapEvent>,
) {
    match &msg {
        Message::Response { request_seq, .. } => {
            let pending = {
                let mut s = state.lock().await;
                s.pending.remove(request_seq)
            };
            if let Some(tx) = pending {
                let _ = tx.send(msg);
            }
        }
        Message::Event { event, body, .. } => match event.as_str() {
            "initialized" => {
                let _ = event_tx.send(DapEvent::Initialized);
            }
            "stopped" => {
                let reason = body
                    .get("reason")
                    .and_then(|v| v.as_str())
                    .map(StoppedReason::from_str)
                    .unwrap_or(StoppedReason::Other("unknown".into()));
                let thread_id = body
                    .get("threadId")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0);
                // DAP `stopped` doesn't always carry source/line; the
                // editor follows up with a `stackTrace` to get it
                // (deferred to Phase 4b).
                let _ = event_tx.send(DapEvent::Stopped {
                    reason,
                    thread_id,
                    file: None,
                    line: None,
                });
            }
            "continued" => {
                let _ = event_tx.send(DapEvent::Continued);
            }
            "output" => {
                let category = body
                    .get("category")
                    .and_then(|v| v.as_str())
                    .unwrap_or("stdout")
                    .to_string();
                let text = body
                    .get("output")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let _ = event_tx.send(DapEvent::Output { category, text });
            }
            "terminated" => {
                let _ = event_tx.send(DapEvent::Terminated);
            }
            "exited" => {
                let code = body.get("exitCode").and_then(|v| v.as_i64()).unwrap_or(0);
                let _ = event_tx.send(DapEvent::Exited(code));
            }
            _ => {}
        },
        Message::Request { .. } => {
            // Reverse-requests are handled inline in the actor's
            // main loop (where the writer + listen-addr + internal
            // channel are all in scope). By the time a message
            // reaches `handle_incoming` it should never be a
            // Request — but match exhaustively to keep serde happy.
        }
    }
}

// ---------------------------------------------------------------------
// Wire helpers
// ---------------------------------------------------------------------

/// Bake user-provided launch fields into the JSON arguments DAP wants.
/// The `extra` map is spliced verbatim so adapter-specific keys
/// (e.g. codelldb's `sourceMap`) survive.
fn launch_args(cfg: &LaunchConfig) -> Value {
    let mut obj = serde_json::Map::new();
    obj.insert("type".into(), Value::String(cfg.adapter.clone()));
    obj.insert("request".into(), Value::String("launch".into()));
    obj.insert("name".into(), Value::String(cfg.name.clone()));
    // An empty program is left out: debugpy's `module` / `code` and
    // js-debug's `runtimeExecutable` launches run without one, and
    // debugpy rejects a program next to a module.
    if !cfg.program.is_empty() {
        obj.insert("program".into(), Value::String(cfg.program.clone()));
    }
    if !cfg.args.is_empty() {
        obj.insert(
            "args".into(),
            Value::Array(cfg.args.iter().cloned().map(Value::String).collect()),
        );
    }
    if let Some(cwd) = &cfg.cwd {
        obj.insert("cwd".into(), Value::String(cwd.clone()));
    }
    // The session's child env first, the launch config's `env` over it.
    // An empty session value can't be sent as "unset" portably, so it is
    // left out (the adapter process itself runs without it).
    let mut env_map = serde_json::Map::new();
    for (k, v) in cfg.extra_env.iter().filter(|(_, v)| !v.is_empty()) {
        env_map.insert(k.clone(), Value::String(v.clone()));
    }
    for (k, v) in &cfg.env {
        env_map.insert(k.clone(), Value::String(v.clone()));
    }
    if !env_map.is_empty() {
        obj.insert("env".into(), Value::Object(env_map));
    }
    for (k, v) in &cfg.extra {
        obj.insert(k.clone(), toml_to_json(v.clone()));
    }
    Value::Object(obj)
}

fn toml_to_json(v: toml::Value) -> Value {
    match v {
        toml::Value::String(s) => Value::String(s),
        toml::Value::Integer(i) => Value::Number(i.into()),
        toml::Value::Float(f) => serde_json::Number::from_f64(f)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        toml::Value::Boolean(b) => Value::Bool(b),
        toml::Value::Datetime(d) => Value::String(d.to_string()),
        toml::Value::Array(a) => Value::Array(a.into_iter().map(toml_to_json).collect()),
        toml::Value::Table(t) => {
            let mut m = serde_json::Map::new();
            for (k, v) in t {
                m.insert(k, toml_to_json(v));
            }
            Value::Object(m)
        }
    }
}

fn parse_stack_frames(body: &Value) -> Vec<StackFrame> {
    let arr = match body.get("stackFrames").and_then(|v| v.as_array()) {
        Some(a) => a,
        None => return Vec::new(),
    };
    arr.iter()
        .map(|f| StackFrame {
            id: f.get("id").and_then(|v| v.as_i64()).unwrap_or(0),
            name: f
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            file: f
                .get("source")
                .and_then(|s| s.get("path"))
                .and_then(|v| v.as_str())
                .map(PathBuf::from),
            line: f
                .get("line")
                .and_then(|v| v.as_u64())
                .map(|v| v as u32),
        })
        .collect()
}

fn parse_resolved_breakpoints(file: &std::path::Path, body: &Value) -> Vec<ResolvedBreakpoint> {
    let arr = match body.get("breakpoints").and_then(|v| v.as_array()) {
        Some(a) => a,
        None => return Vec::new(),
    };
    arr.iter()
        .map(|b| ResolvedBreakpoint {
            file: file.to_path_buf(),
            line: b
                .get("line")
                .and_then(|v| v.as_u64())
                .map(|v| v as u32)
                .unwrap_or(0),
            verified: b
                .get("verified")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            message: b
                .get("message")
                .and_then(|v| v.as_str())
                .map(String::from),
        })
        .collect()
}

async fn send_request(
    state: &std::sync::Arc<AsyncMutex<ActorState>>,
    writer: &mut server::DapWriter,
    command: &str,
    arguments: Value,
    trace: &crate::trace::DapTrace,
) -> Result<(), String> {
    let seq = {
        let mut s = state.lock().await;
        let n = s.seq;
        s.seq += 1;
        n
    };
    let msg = Message::Request {
        seq,
        command: command.to_string(),
        arguments,
    };
    server::send(writer, &msg, trace)
        .await
        .map_err(|e| format!("send {command}: {e}"))?;
    Ok(())
}

/// Register a pending response oneshot, send the request, and
/// return the oneshot receiver — without awaiting. Caller must
/// `.await` the rx from a spawned task (NOT inline inside the
/// actor's main loop), because the response is delivered by the
/// main loop's `handle_incoming` matching `request_seq` against
/// the pending map. Awaiting inline deadlocks.
async fn register_and_send(
    state: &std::sync::Arc<AsyncMutex<ActorState>>,
    writer: &mut server::DapWriter,
    command: &str,
    arguments: Value,
    trace: &crate::trace::DapTrace,
) -> Result<oneshot::Receiver<Message>, String> {
    let (tx, rx) = oneshot::channel();
    let seq = {
        let mut s = state.lock().await;
        let n = s.seq;
        s.seq += 1;
        s.pending.insert(n, tx);
        n
    };
    let msg = Message::Request {
        seq,
        command: command.to_string(),
        arguments,
    };
    server::send(writer, &msg, trace)
        .await
        .map_err(|e| format!("send {command}: {e}"))?;
    Ok(rx)
}

// `send_request_for_body` removed — it deadlocked the actor's main
// loop when called from inside `handle_command` (the await needed
// the response that only the main loop could deliver). The new
// pattern is `register_and_send` + a spawned task that awaits the
// returned `oneshot::Receiver<Message>` outside the actor loop.

#[cfg(test)]
mod launch_env_tests {
    use super::*;
    use std::collections::HashMap;

    fn cfg() -> LaunchConfig {
        LaunchConfig {
            name: "t".into(),
            adapter: "debugpy".into(),
            program: "main.py".into(),
            args: Vec::new(),
            cwd: None,
            env: HashMap::from([("SHARED".to_string(), "from-launch".to_string())]),
            extra: HashMap::new(),
            adapter_command: None,
            adapter_args: None,
            pre_launch: None,
            extra_env: vec![
                ("KLUDGE_PT".into(), "dev-val".into()),
                ("SHARED".into(), "from-profile".into()),
                ("UNSET_ME".into(), String::new()),
            ],
            source: Default::default(),
        }
    }

    /// The launch request carries the session's child env under the
    /// launch config's own `env` (which wins a conflict); an empty
    /// value is left out.
    #[test]
    fn the_launch_request_carries_the_child_env() {
        let args = launch_args(&cfg());
        let env = args.get("env").and_then(|e| e.as_object()).unwrap();
        assert_eq!(env["KLUDGE_PT"], "dev-val");
        assert_eq!(env["SHARED"], "from-launch");
        assert!(!env.contains_key("UNSET_ME"));
        let mut none = cfg();
        none.env.clear();
        none.extra_env.clear();
        assert!(launch_args(&none).get("env").is_none());
    }

    #[test]
    fn launch_args_omits_an_empty_program() {
        assert_eq!(launch_args(&cfg())["program"], "main.py");
        let mut module = cfg();
        module.program.clear();
        module
            .extra
            .insert("module".into(), toml::Value::String("pkg.cli".into()));
        let args = launch_args(&module);
        assert!(args.get("program").is_none(), "{args}");
        assert_eq!(args["module"], "pkg.cli");
    }

    /// The adapter process gets it too: a value overrides, empty unsets.
    #[test]
    fn apply_env_sets_and_unsets() {
        let mut c = std::process::Command::new("true");
        server::apply_env(&mut c, &cfg().extra_env);
        let envs: HashMap<_, _> = c.get_envs().collect();
        assert_eq!(
            envs[std::ffi::OsStr::new("KLUDGE_PT")],
            Some(std::ffi::OsStr::new("dev-val"))
        );
        assert_eq!(envs[std::ffi::OsStr::new("UNSET_ME")], None, "removed");
    }
}
