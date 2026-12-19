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
//! Only a handful of DAP messages matter for the step-debugger
//! flow: `initialize`, `launch` / `attach`, `setBreakpoints`,
//! `configurationDone`, `continue`, `next`, `stepIn`, `stepOut`,
//! `pause`, `disconnect`, `variables`, `setVariable`, `evaluate`, plus
//! the `stopped` / `continued` / `terminated` / `exited` / `output`
//! events. Everything else is ignored.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc as std_mpsc;
use std::time::Duration;

use serde_json::Value;
use tokio::runtime::Handle;
use tokio::sync::{Mutex as AsyncMutex, mpsc, oneshot};

use crate::config::{DebugConfig, LaunchConfig, LaunchRequest};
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
    /// `description` / `text` are the `stopped` event's own fields
    /// (an exception stop names the exception there).
    Stopped {
        reason: StoppedReason,
        thread_id: i64,
        file: Option<PathBuf>,
        line: Option<u32>,
        description: Option<String>,
        text: Option<String>,
    },
    /// The `exceptionInfo` answer for an exception stop, asked once per
    /// such stop when the adapter's `initialize` said
    /// `supportsExceptionInfoRequest`; it follows its `Stopped`.
    /// `stack` is `details.stackTrace` as the adapter sent it.
    ExceptionInfo {
        id: String,
        description: Option<String>,
        stack: Option<String>,
    },
    Continued,
    Output {
        category: String,
        text: String,
    },
    /// Adapter says the debug session ended. v1 just clears UI state.
    Terminated,
    /// The connection to the adapter closed (its process ended, or the
    /// app a direct attach was connected to restarted) - sent once, as
    /// the actor's last event, whether or not `Terminated` came first.
    Disconnected,
    /// A direct attach (`debugpy` attach with `connect`) could not reach
    /// its address: `dap: connect <host:port>: <error>`. `Terminated`
    /// follows. Only the protocol trace logs it (a debug set retries
    /// quietly); the editor's own launch says it on the status line.
    ConnectFailed(String),
    /// The adapter refused `initialize` / `launch` / `attach` (the
    /// console's `dap: <command> failed: <message>` line, sent after it;
    /// debugpy: `Server[pid=..] is already being debugged.`). The session
    /// stays up as before; a debug set marks the app `failed`.
    StartFailed(String),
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
    /// What the adapter's `initialize` response says it can do, sent
    /// right after `ExceptionFilters`. `set_variable` is
    /// `supportsSetVariable` (the Variables pane's `c`).
    Capabilities {
        set_variable: bool,
    },
    /// The adapter binary wasn't on PATH at spawn time. Carries a
    /// shell command the editor can run to install it. The editor's
    /// expected flow: suspend kludge, run the install command, then
    /// re-launch the same `LaunchConfig` automatically.
    AdapterMissing {
        adapter: String,
        install_program: String,
        install_args: Vec<String>,
    },
    /// 8.21: the `process` event - the debuggee's pid
    /// (`systemProcessId`), when the adapter says it (debugpy does).
    Process {
        pid: Option<u32>,
    },
    /// 8.21: a `breakpoint` event - one breakpoint resolved (`verified`)
    /// or not after the `setBreakpoints` answer (lldb-dap resolves a
    /// pending one when its module loads).
    BreakpointChanged(ResolvedBreakpoint),
    /// 8.21: a `module` event (lldb-dap): `symbols` `Some(false)` when it
    /// loaded without debug info.
    Module {
        name: String,
        path: Option<String>,
        symbols: Option<bool>,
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
    /// DAP `setVariable`: give `name` in the container
    /// `variables_reference` a new `value`; the answer is the variable
    /// as the adapter now shows it.
    SetVariable {
        variables_reference: i64,
        name: String,
        value: String,
        result_tx: oneshot::Sender<Result<Variable, String>>,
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
/// `variables_reference > 0` means it has children, fetched with
/// another `Variables` request (the Variables pane's `l`).
/// `evaluate_name` is the DAP `evaluateName`: an expression for it
/// (`d['k1']`), what a watch on it evaluates.
#[derive(Debug, Clone)]
pub struct Variable {
    pub name: String,
    pub value: String,
    pub ty: Option<String>,
    pub variables_reference: i64,
    pub evaluate_name: Option<String>,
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
    /// 8.21: how long an answer is waited for, in ms (0: as long as the
    /// session lives). Shared by every handle of one session. Set while
    /// the program is frozen by another debugger (a native one holding
    /// the process stopped): debugpy then answers nothing.
    timeout_ms: Arc<AtomicU64>,
    /// 8.21: the end gates of this session (shared by its handles and its
    /// actor): see [`EndGate`].
    gates: Arc<Gates>,
}

/// 8.21: one session's end, as another session of the same program
/// waits on it. lldb-dap holding the process stopped must detach (and so
/// resume it) before debugpy's `disconnect`, which a stopped process
/// cannot read: the native session [`DapSession::signals_end`] a gate,
/// the Python one [`DapSession::waits_for`] it, and an ending Python
/// session waits (capped) until the native one is gone before it says
/// goodbye. A gate nobody is ending holds nothing up.
#[derive(Default)]
pub struct EndGate {
    /// 0 live, 1 ending, 2 ended.
    state: std::sync::atomic::AtomicU8,
    notify: tokio::sync::Notify,
}

impl EndGate {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn ending(&self) {
        let _ = self
            .state
            .compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst);
    }

    fn ended(&self) {
        self.state.store(2, Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    /// Whether the session it belongs to has ended.
    pub fn is_ended(&self) -> bool {
        self.state.load(Ordering::SeqCst) == 2
    }

    /// While the other session is ending, until it ended or `cap`.
    async fn wait(&self, cap: Duration) {
        let _ = tokio::time::timeout(cap, async {
            loop {
                let woken = self.notify.notified();
                if self.state.load(Ordering::SeqCst) != 1 {
                    return;
                }
                woken.await;
            }
        })
        .await;
    }
}

/// What the manager keeps of its last session: no strong handle.
type SessionSlot = (
    mpsc::WeakUnboundedSender<DapCommand>,
    Arc<AtomicU64>,
    Arc<Gates>,
);

/// The gates one session signals and waits for.
#[derive(Default)]
struct Gates {
    signals: Mutex<Option<Arc<EndGate>>>,
    waits: Mutex<Option<Arc<EndGate>>>,
}

impl Gates {
    fn signals(&self) -> Option<Arc<EndGate>> {
        self.signals
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn waits(&self) -> Option<Arc<EndGate>> {
        self.waits.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

/// The error a request gets when its answer did not come in time
/// ([`DapSession::set_request_timeout`]).
pub const NO_ANSWER: &str = "dap: no answer in time (the program is frozen by the other debugger)";

impl DapSession {
    /// 8.21: answers waited for at most `t` (`None`: for as long as the
    /// session lives, the default). The session is not ended by a late
    /// answer: it is dropped, and a later request may still be answered.
    pub fn set_request_timeout(&self, t: Option<Duration>) {
        let ms = t.map_or(0, |t| t.as_millis().clamp(1, u64::MAX as u128) as u64);
        self.timeout_ms.store(ms, Ordering::SeqCst);
    }

    /// 8.21: `gate` says when this session is ending (its `terminate`, or
    /// its last handle dropped) and when it has ended.
    pub fn signals_end(&self, gate: Arc<EndGate>) {
        *self.gates.signals.lock().unwrap_or_else(|e| e.into_inner()) = Some(gate);
    }

    /// 8.21: this session's goodbye waits (at most [`GOODBYE_WAIT`] plus a
    /// second) while `gate`'s session is ending.
    pub fn waits_for(&self, gate: Option<Arc<EndGate>>) {
        *self.gates.waits.lock().unwrap_or_else(|e| e.into_inner()) = gate;
    }

    /// The answer to a request, on a channel the render loop polls; with a
    /// timeout set, [`NO_ANSWER`] once it passed.
    fn bridge<T: Send + 'static>(
        &self,
        result_rx: oneshot::Receiver<Result<T, String>>,
    ) -> std_mpsc::Receiver<Result<T, String>> {
        let (sync_tx, sync_rx) = std_mpsc::channel();
        let ms = self.timeout_ms.load(Ordering::SeqCst);
        self.rt.spawn(async move {
            let result = if ms == 0 {
                result_rx
                    .await
                    .unwrap_or_else(|_| Err("dap: dropped".into()))
            } else {
                match tokio::time::timeout(Duration::from_millis(ms), result_rx).await {
                    Ok(r) => r.unwrap_or_else(|_| Err("dap: dropped".into())),
                    Err(_) => Err(NO_ANSWER.into()),
                }
            };
            let _ = sync_tx.send(result);
        });
        sync_rx
    }

    pub fn set_breakpoints(
        &self,
        file: PathBuf,
        breakpoints: Vec<BreakpointSpec>,
    ) -> std_mpsc::Receiver<Result<Vec<ResolvedBreakpoint>, String>> {
        let (result_tx, result_rx) = oneshot::channel();
        let _ = self.cmd_tx.send(DapCommand::SetBreakpoints {
            file,
            breakpoints,
            result_tx,
        });
        // Bridge the async oneshot back to a sync channel the render
        // loop can poll without awaiting.
        self.bridge(result_rx)
    }

    pub fn launch(&self, config: LaunchConfig) -> std_mpsc::Receiver<Result<(), String>> {
        let (result_tx, result_rx) = oneshot::channel();
        let _ = self
            .cmd_tx
            .send(DapCommand::Launch { config, result_tx });
        self.bridge(result_rx)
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
        // Ending from now: a session waiting on it holds its goodbye even
        // if its own terminate reaches its actor first.
        if let Some(g) = self.gates.signals() {
            g.ending();
        }
        let _ = self.cmd_tx.send(DapCommand::Terminate);
    }

    /// Request scopes for `frame_id`. Each scope's `variables_reference`
    /// can be passed to `variables` to fetch its contents.
    pub fn scopes(&self, frame_id: i64) -> std_mpsc::Receiver<Result<Vec<Scope>, String>> {
        let (result_tx, result_rx) = oneshot::channel();
        let _ = self.cmd_tx.send(DapCommand::Scopes {
            frame_id,
            result_tx,
        });
        self.bridge(result_rx)
    }

    /// Request variables for a given reference (a scope or a
    /// structured variable's children).
    pub fn variables(
        &self,
        variables_reference: i64,
    ) -> std_mpsc::Receiver<Result<Vec<Variable>, String>> {
        let (result_tx, result_rx) = oneshot::channel();
        let _ = self.cmd_tx.send(DapCommand::Variables {
            variables_reference,
            result_tx,
        });
        self.bridge(result_rx)
    }

    /// `setVariable`: `name` in the container `variables_reference` (a
    /// scope's or a variable's reference) set to `value`. The answer
    /// is the variable as the adapter now shows it (`name` kept).
    pub fn set_variable(
        &self,
        variables_reference: i64,
        name: String,
        value: String,
    ) -> std_mpsc::Receiver<Result<Variable, String>> {
        let (result_tx, result_rx) = oneshot::channel();
        let _ = self.cmd_tx.send(DapCommand::SetVariable {
            variables_reference,
            name,
            value,
            result_tx,
        });
        self.bridge(result_rx)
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
        let (result_tx, result_rx) = oneshot::channel();
        let _ = self.cmd_tx.send(DapCommand::Evaluate {
            expression,
            frame_id,
            context,
            result_tx,
        });
        self.bridge(result_rx)
    }

    /// List every thread the adapter is currently tracking. Called
    /// after each `Stopped` event so the Stack pane can render a
    /// thread switcher (and so step ops route to the right thread
    /// once the user picks one).
    pub fn threads(&self) -> std_mpsc::Receiver<Result<Vec<Thread>, String>> {
        let (result_tx, result_rx) = oneshot::channel();
        let _ = self.cmd_tx.send(DapCommand::Threads { result_tx });
        self.bridge(result_rx)
    }

    /// Request the stack of `thread_id`. Used by the editor on every
    /// `Stopped` event so it can seek the active buffer to the right
    /// file/line.
    pub fn stack_trace(
        &self,
        thread_id: i64,
    ) -> std_mpsc::Receiver<Result<Vec<StackFrame>, String>> {
        let (result_tx, result_rx) = oneshot::channel();
        let _ = self.cmd_tx.send(DapCommand::StackTrace {
            thread_id,
            result_tx,
        });
        self.bridge(result_rx)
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
    /// The last session started, without keeping it alive (8.15): the
    /// editor's handles are what hold a session open, so dropping them
    /// ends its actor and closes its connection.
    session: Mutex<Option<SessionSlot>>,
}

impl DapManager {
    /// A second manager on the same runtime with the same launch
    /// configurations and its own trace ring and session slot: one per
    /// app of a debug set, so each app's debugger and console stand
    /// alone (the per-session rule holds - siblings are this session's).
    pub fn sibling(&self) -> Self {
        Self::new(self.rt.clone(), self.config())
    }

    pub fn new(rt: Handle, config: DebugConfig) -> Self {
        let trace = crate::trace::DapTrace::open(config.resolved_trace_path());
        trace.log_debug(&format!(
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

    /// The runtime the manager spawns its tasks on.
    pub(crate) fn runtime(&self) -> &Handle {
        &self.rt
    }

    /// Cheap clone of the trace writer so the editor can grab
    /// recent lines for the debug-output panel.
    pub fn trace(&self) -> crate::trace::DapTrace {
        self.trace.clone()
    }

    /// The last session started, while any handle to it is held.
    pub fn current(&self) -> Option<DapSession> {
        let slot = self.session.lock().ok()?;
        let (weak, timeout_ms, gates) = slot.as_ref()?;
        Some(DapSession {
            cmd_tx: weak.upgrade()?,
            rt: self.rt.clone(),
            timeout_ms: timeout_ms.clone(),
            gates: gates.clone(),
        })
    }

    /// Spawn an adapter actor for `launch` and return both a sync
    /// handle (for the editor) and a receive end for adapter events
    /// (the editor polls this each render tick).
    pub fn start(
        &self,
        launch: LaunchConfig,
    ) -> Result<(DapSession, std_mpsc::Receiver<DapEvent>), String> {
        // A per-launch `adapter_command` wins over the built-in table
        // (see `adapter_spawn`).
        let AdapterSpawn {
            program: adapter_program,
            args: adapter_args,
            note: adapter_note,
        } = adapter_spawn(&launch).map_err(|e| format!("dap: {e}"))?;
        // `tokio::process::Command::spawn` panics without a runtime
        // context — it has to register the child's SIGCHLD handler
        // with the reactor. `DapManager::start` is invoked sync from
        // the editor's event handler, so we explicitly enter the
        // stored runtime for the spawn. The `_guard` keeps the
        // context alive only for `spawn_adapter`; the Child's IO
        // continues working afterwards because the runtime itself
        // outlives the manager.
        let debugpy = adapter_note
            .map(|n| format!(" debugpy={n}"))
            .unwrap_or_default();
        self.trace.log_debug(&format!(
            "session start | adapter={} program={} args={:?} cwd={:?}{debugpy}",
            launch.adapter, launch.program, launch.args, launch.cwd
        ));

        let transport = adapter_transport(&launch.adapter);
        let trace = self.trace.clone();
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel::<DapCommand>();
        let gates = Arc::new(Gates::default());
        let gates_for_actor = gates.clone();
        let (event_tx_sync, event_rx_sync) = std_mpsc::channel::<DapEvent>();

        let rt = self.rt.clone();
        let trace_for_actor = trace.clone();
        // Defer everything to a task so the stdout/TCP wiring can
        // happen async. The sync caller just gets the receiver and
        // can start polling immediately.
        let event_tx_for_actor = event_tx_sync.clone();
        let launch_for_actor = launch.clone();
        let direct = direct_connect_addr(&launch);
        let _spawn_guard = self.rt.enter();
        self.rt.spawn(async move {
            // A debugpy attach with `connect`: the program runs `debugpy
            // --listen`, whose adapter (inside the debuggee) is the DAP
            // server - connect to it as VS Code does, spawn nothing.
            if let Some(addr) = direct {
                trace.log_debug(&format!("tcp: connecting to {addr} (direct attach)"));
                let io = match server::connect_tcp(None, &addr).await {
                    Ok(io) => io,
                    Err(e) => {
                        let msg = format!("dap: connect {addr}: {e}");
                        trace.log_debug(&msg);
                        let _ = event_tx_for_actor.send(DapEvent::ConnectFailed(msg));
                        let _ = event_tx_for_actor.send(DapEvent::Terminated);
                        return;
                    }
                };
                run_actor(
                    io,
                    launch_for_actor,
                    Some(addr),
                    cmd_rx,
                    event_tx_for_actor,
                    trace_for_actor,
                    gates_for_actor,
                )
                .await;
                return;
            }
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
            if let Some(cmd) = launch_for_actor.pre_launch.as_deref()
                && !run_pre_launch(
                    cmd,
                    spawn_cwd,
                    &launch_for_actor.extra_env,
                    &event_tx_for_actor,
                    &trace,
                    "launch",
                )
                .await
            {
                return;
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
                    trace.log_debug(&format!("spawn {adapter_program} failed: {e}"));
                    let mut msg = format!("dap: spawn {adapter_program}: {e}");
                    let adapter_name = launch_for_actor.adapter.clone();
                    let is_missing = e.kind() == std::io::ErrorKind::NotFound;
                    if is_missing {
                        if let Some(hint) = install_hint(&adapter_name) {
                            msg.push_str("\n  install: ");
                            msg.push_str(hint);
                        }
                    }
                    emit_output(&event_tx_for_actor, &trace, "stderr", msg);
                    // If we know how to install this adapter, hand the
                    // command to the editor so it can suspend kludge,
                    // run the installer, then re-launch on success.
                    if is_missing {
                        let path =
                            session_var(&launch_for_actor.extra_env, "PATH").unwrap_or_default();
                        if let Some((prog, args)) = install_command(&adapter_name, &path) {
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
                    server::AdapterIo { child: Some(child), reader, writer }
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
                            trace.log_debug(
                                "tcp transport requested but no child stderr to read",
                            );
                            emit_output(
                                &event_tx_for_actor,
                                &trace,
                                "stderr",
                                "dap: no adapter output to read its listen address from".to_string(),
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
                            trace.log_debug("tcp: stderr extractor dropped before listener line");
                            emit_output(
                                &event_tx_for_actor,
                                &trace,
                                "stderr",
                                "dap: adapter stopped before printing its listen address".to_string(),
                            );
                            let _ = event_tx_for_actor.send(DapEvent::Terminated);
                            return;
                        }
                        Err(_) => {
                            trace.log_debug(
                                "tcp: timed out waiting for adapter to print listen address",
                            );
                            emit_output(
                                &event_tx_for_actor,
                                &trace,
                                "stderr",
                                "dap: adapter never printed its listen address (timeout)".to_string(),
                            );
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
                    trace.log_debug(&format!("tcp: connecting to {addr}"));
                    listen_addr = Some(addr.clone());
                    match server::connect_tcp(Some(child), &addr).await {
                        Ok(io) => io,
                        Err(e) => {
                            trace.log_debug(&format!("tcp connect to {addr} failed: {e}"));
                            emit_output(
                                &event_tx_for_actor,
                                &trace,
                                "stderr",
                                format!("dap: tcp connect {addr}: {e}"),
                            );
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
                gates_for_actor,
            )
            .await;
        });
        let _ = rt; // suppress unused warning if compiled without rt-multi-thread

        let session = DapSession {
            cmd_tx,
            rt: self.rt.clone(),
            timeout_ms: Arc::new(AtomicU64::new(0)),
            gates,
        };
        if let Ok(mut slot) = self.session.lock() {
            *slot = Some((
                session.cmd_tx.downgrade(),
                session.timeout_ms.clone(),
                session.gates.clone(),
            ));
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

/// How to start one adapter process: what [`adapter_spawn`] resolves.
#[derive(Debug, Clone, PartialEq, Eq)]
struct AdapterSpawn {
    program: String,
    args: Vec<String>,
    /// Where the adapter was found (debugpy), for the trace log.
    note: Option<String>,
}

/// The program `adapter_spawn` returns for debugpy when no copy is
/// found: it ENOENTs on spawn, so the actor's missing-adapter branch
/// posts the install hint and `AdapterMissing` (js-debug's pattern).
/// Not a bare `debugpy`: debugpy 1.8 installs a `debugpy` console
/// script (its server CLI, not the adapter) that may be on `$PATH`.
const DEBUGPY_SENTINEL: &str = "debugpy (not installed)";

/// Per-adapter spawn invocation for `launch`.
///
/// A per-launch `adapter_command` (with `adapter_args`) wins over the
/// built-in table - custom builds, npm-installed scripts (`adapter_command
/// = "node"`, `adapter_args = ["<dapDebugServer.js>"]`), wrapper shims.
/// Most adapters are assumed to be on `$PATH`; a user with a custom
/// install location can shim a wrapper script with the same name.
///
/// | adapter      | program / spawn                    | language(s)    |
/// |--------------|------------------------------------|----------------|
/// | lldb-dap     | `lldb-dap` (stdio)                 | Rust / C / C++ — bundled with Xcode CLI tools |
/// | lldb-vscode  | `lldb-vscode` (stdio)              | predecessor of lldb-dap, older LLVM |
/// | codelldb     | `codelldb --port 0` (stdio mode)   | Rust / C / C++ — separate install (vsix), rust-friendly formatters |
/// | delve        | `dlv dap`                          | Go             |
/// | debugpy      | `<py> -m debugpy.adapter`, or `<py> <libs>/debugpy/adapter` for VS Code's copy | Python — see [`find_debugpy`] |
/// | js-debug     | `node <dapDebugServer.js> 0`       | JS / TS / Node |
fn adapter_spawn(launch: &LaunchConfig) -> Result<AdapterSpawn, String> {
    if let Some(cmd) = launch.adapter_command.clone() {
        return Ok(AdapterSpawn {
            program: cmd,
            args: launch.adapter_args.clone().unwrap_or_default(),
            note: None,
        });
    }
    let plain = |program: &str, args: &[&str]| AdapterSpawn {
        program: program.to_string(),
        args: args.iter().map(|a| a.to_string()).collect(),
        note: None,
    };
    let name = launch.adapter.as_str();
    Ok(match name {
        // lldb-dap / lldb-vscode run on stdio by default.
        "lldb-dap" | "lldb-vscode" => AdapterSpawn {
            program: find_macos_dev_tool(name).unwrap_or_else(|| name.into()),
            args: Vec::new(),
            note: None,
        },
        // codelldb's stdio-protocol mode. (Newer codelldb releases
        // also accept --port=0, but stdio keeps us off TCP.)
        "codelldb" => plain("codelldb", &["--port", "0"]),
        "delve" => plain("dlv", &["dap"]),
        "debugpy" => debugpy_spawn(launch),
        // `js-debug` resolves to Microsoft's vscode-js-debug, a Node
        // script with no top-level binary. When it is found we spawn
        // `node <dapDebugServer.js> 0` (the `0` asks the OS for a free
        // port; the server prints `Debug server listening at <port>` and
        // `parse_listening_addr` picks it up). If absent, a sentinel
        // that ENOENTs on spawn triggers the AdapterMissing ->
        // auto-install -> retry flow; after the retry it is found.
        "js-debug" => match find_vscode_js_debug() {
            Some(path) => AdapterSpawn {
                program: "node".into(),
                args: vec![path, "0".into()],
                note: None,
            },
            None => plain("@vscode/js-debug", &[]),
        },
        _ => return Err(format!("unknown adapter {name}")),
    })
}

/// The debugpy spawn for `launch`, looked up with the session's env
/// (`extra_env` over the process env) - or the ENOENT sentinel.
fn debugpy_spawn(launch: &LaunchConfig) -> AdapterSpawn {
    find_debugpy_for(launch).map_or_else(missing_debugpy_spawn, Debugpy::spawn)
}

fn missing_debugpy_spawn() -> AdapterSpawn {
    AdapterSpawn {
        program: DEBUGPY_SENTINEL.into(),
        args: Vec::new(),
        note: Some("not found".into()),
    }
}

fn find_debugpy_for(launch: &LaunchConfig) -> Option<Debugpy> {
    let env = &launch.extra_env;
    let path = session_var(env, "PATH").unwrap_or_default();
    let path_python = which_in(&path, "python3").map(|p| p.display().to_string());
    // A relative interpreter path is the launch's (its cwd), never the
    // server process's.
    let launch_python = launch_python_in_cwd(launch);
    find_debugpy(
        dirs::home_dir().as_deref(),
        session_var(env, "KLUDGE_DEBUGPY_PYTHON").as_deref(),
        launch_python.as_deref(),
        path_python.as_deref(),
    )
}

/// The launch's own interpreter, a relative path (one with a `/`)
/// joined onto the launch's cwd - never the server process's.
pub(crate) fn launch_python_in_cwd(launch: &LaunchConfig) -> Option<String> {
    launch_python(launch).map(|p| match &launch.cwd {
        Some(cwd) if p.contains('/') && !p.starts_with('/') => {
            std::path::Path::new(cwd).join(p).display().to_string()
        }
        _ => p.to_string(),
    })
}

/// The interpreter debugpy's adapter would run under for `launch`.
pub(crate) fn debugpy_python_for(launch: &LaunchConfig) -> Option<String> {
    find_debugpy_for(launch).map(|d| d.python)
}

/// Where debugpy is for `launch` (`kludge debug vscode` prints it):
/// the copy found, or what `F5` will install it with.
pub fn debugpy_note(launch: &LaunchConfig) -> String {
    match find_debugpy_for(launch) {
        Some(d) => d.note,
        None => {
            let path = session_var(&launch.extra_env, "PATH").unwrap_or_default();
            let with = match install_command("debugpy", &path) {
                Some((prog, _)) if prog.ends_with("/uv") => "with uv",
                Some((prog, _)) if prog.ends_with("/pipx") => "with pipx",
                _ => "into the kludge venv",
            };
            let with = match with {
                "into the kludge venv" => format!("into {}", kludge_venv_shown()),
                w => w.to_string(),
            };
            format!("not found - F5 installs it {with}")
        }
    }
}

/// A session variable: the launching session's child env (an empty
/// value unsets) over the process env.
pub(crate) fn session_var(extra_env: &[(String, String)], key: &str) -> Option<String> {
    match extra_env.iter().rev().find(|(k, _)| k == key) {
        Some((_, v)) => (!v.is_empty()).then(|| v.clone()),
        None => std::env::var(key).ok().filter(|v| !v.is_empty()),
    }
}

/// The launch's own interpreter (`[launch.extra] python`, which the
/// launch.json import sets to the project venv).
fn launch_python(launch: &LaunchConfig) -> Option<&str> {
    launch
        .extra
        .get("python")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
}

/// The first executable `name` in the `:`-separated `path`.
pub(crate) fn which_in(path: &str, name: &str) -> Option<PathBuf> {
    path.split(':')
        .filter(|d| !d.is_empty())
        .map(|d| std::path::Path::new(d).join(name))
        .find(|p| is_executable(p))
}

fn is_executable(p: &std::path::Path) -> bool {
    let Ok(meta) = std::fs::metadata(p) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

/// One-line install hint per adapter, shown when spawn returns
/// ENOENT. Plain shell command the user can copy-paste.
fn install_hint(adapter: &str) -> Option<&'static str> {
    match adapter {
        "delve" => Some("go install github.com/go-delve/delve/cmd/dlv@latest"),
        "debugpy" => Some(
            "one of (F5 runs uv, else pipx, else the venv):\n    \
             uv tool install debugpy        # uses ~/.local/share/uv/tools/debugpy\n    \
             pipx install debugpy           # uses ~/.local/pipx/venvs/debugpy\n    \
             python3 -m venv ~/.kludge/dap/python && \\\n        \
                 ~/.kludge/dap/python/bin/pip install debugpy\n    \
             # or set KLUDGE_DEBUGPY_PYTHON=/path/to/python\n  \
             VS Code's Python Debugger extension (ms-python.debugpy) also works",
        ),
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
/// `[[launch]].adapter_command` themselves. `path` is the `$PATH` the
/// install runs under (debugpy picks its installer by what is on it).
fn install_command(adapter: &str, path: &str) -> Option<(String, Vec<String>)> {
    match adapter {
        "delve" => Some((
            "go".into(),
            vec!["install".into(), "github.com/go-delve/delve/cmd/dlv@latest".into()],
        )),
        "debugpy" => Some(debugpy_install_command(path)),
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

/// debugpy's installer, by what `path` has: `uv tool install debugpy`,
/// else `pipx install debugpy`, else a venv at `<data dir>/dap/python`
/// (`~/.klugutils/data/kludge/dap/python`). Each lands where
/// [`find_debugpy`] looks, so the retry finds it.
fn debugpy_install_command(path: &str) -> (String, Vec<String>) {
    let strings = |args: &[&str]| args.iter().map(|a| a.to_string()).collect();
    if let Some(uv) = which_in(path, "uv") {
        return (
            uv.display().to_string(),
            strings(&["tool", "install", "debugpy"]),
        );
    }
    if let Some(pipx) = which_in(path, "pipx") {
        return (pipx.display().to_string(), strings(&["install", "debugpy"]));
    }
    let venv = kludge_venv_shown();
    (
        "sh".into(),
        vec![
            "-c".to_string(),
            format!("python3 -m venv {venv} && {venv}/bin/python -m pip install debugpy"),
        ],
    )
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
    let dest = kludge_dap_dir(dirs::home_dir().as_deref())
        .map(|d| d.display().to_string())
        .unwrap_or_else(|| "~/.kludge/dap".into());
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
///  1. `<data dir>/dap/js-debug/src/dapDebugServer.js` — kludge-managed
///     install, created by the auto-install flow (curl + tar from
///     Microsoft's GitHub releases); the data dir is
///     `~/.klugutils/data/kludge`.
///  2. `$NPM_GLOBAL/@vscode/js-debug/src/dapDebugServer.js` — left in
///     for users who do happen to have it installed via some npm
///     fork; harmless probe.
///
/// Returns None if neither is found, in which case callers fall back
/// to the install path.
fn find_vscode_js_debug() -> Option<String> {
    if let Some(dap) = kludge_dap_dir(dirs::home_dir().as_deref()) {
        let kludge_managed = dap
            .join("js-debug/src/dapDebugServer.js")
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

/// A debugpy that imports: the interpreter that runs the adapter and,
/// for VS Code's bundled copy, the `bundled/libs` it lives in.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Debugpy {
    python: String,
    /// VS Code's `bundled/libs`: the adapter then runs by path from it
    /// (`<python> <libs>/debugpy/adapter`), as VS Code runs it - no
    /// `PYTHONPATH`, which the debuggee would inherit.
    libs: Option<PathBuf>,
    /// Where it was found, for the trace log and `kludge debug vscode`.
    note: String,
}

impl Debugpy {
    fn spawn(self) -> AdapterSpawn {
        let args = match &self.libs {
            Some(libs) => vec![libs.join("debugpy").join("adapter").display().to_string()],
            None => vec!["-m".into(), "debugpy.adapter".into()],
        };
        AdapterSpawn {
            program: self.python,
            args,
            note: Some(self.note),
        }
    }
}

/// The data dir's `dap/` for `home` (klug-paths):
/// `<home>/.klugutils/data/kludge/dap` (`$KLUG_HOME/data/kludge/dap`),
/// whether or not it exists. `home` stands for `$HOME`, so a test can hand
/// it a temp home; `None` with no home.
fn kludge_dap_dir(home: Option<&std::path::Path>) -> Option<std::path::PathBuf> {
    let mut env = klug_paths::MapEnv::new().with_var("HOME", home?);
    if let Some(root) = std::env::var_os(klug_paths::ROOT_ENV) {
        env = env.with_var(klug_paths::ROOT_ENV, root);
    }
    klug_paths::data_dir_in(&env, klug_paths::Product::Kludge).map(|d| d.join("dap"))
}

/// The kludge venv for a shell command: `~/<rel>/dap/python` (the data
/// dir under the home: no space, no quoting needed), `~/.kludge/dap/python`
/// with no home.
fn kludge_venv_shown() -> String {
    let home = dirs::home_dir();
    match (kludge_dap_dir(home.as_deref()), home) {
        (Some(dap), Some(h)) => match dap.join("python").strip_prefix(&h) {
            Ok(rel) => format!("~/{}", rel.display()),
            Err(_) => dap.join("python").display().to_string(),
        },
        _ => "~/.kludge/dap/python".into(),
    }
}

/// The extension directories VS Code (and its forks) install into,
/// under the home directory.
const VSCODE_EXTENSION_DIRS: &[&str] = &[
    ".vscode/extensions",
    ".vscode-insiders/extensions",
    ".vscode-server/extensions",
    ".cursor/extensions",
    ".vscode-oss/extensions",
];

/// Find a debugpy the way VS Code would have one. First hit wins, each
/// probed with `import debugpy`:
///
///  1. `env_override` (`$KLUDGE_DEBUGPY_PYTHON`).
///  2. `<data dir>/dap/python/bin/python` - the kludge-managed venv
///     (`~/.klugutils/data/kludge`), and `~/.kludge/dap/python`, the
///     install hint's path (a python found there, not kludge's folder).
///  3. `~/.local/pipx/venvs/debugpy/bin/python` - `pipx install debugpy`.
///  4. `~/.local/share/uv/tools/debugpy/bin/python` - `uv tool install debugpy`.
///  5. `launch_python`, the launch's own interpreter (a project venv
///     with debugpy as a dev dependency).
///  6. VS Code's Python Debugger extension's bundled copy: the newest
///     `ms-python.debugpy-*/bundled/libs` under [`VSCODE_EXTENSION_DIRS`],
///     run with `launch_python`, else `path_python` (`python3` on `$PATH`).
///
/// Pure over its inputs (no env reads) so a test can hand it a temp home.
fn find_debugpy(
    home: Option<&std::path::Path>,
    env_override: Option<&str>,
    launch_python: Option<&str>,
    path_python: Option<&str>,
) -> Option<Debugpy> {
    find_debugpy_with(
        home,
        env_override,
        launch_python,
        path_python,
        &python_has_debugpy,
    )
}

/// [`find_debugpy`] with the `import debugpy` probe injected
/// (`probe(python, libs)`).
fn find_debugpy_with(
    home: Option<&std::path::Path>,
    env_override: Option<&str>,
    launch_python: Option<&str>,
    path_python: Option<&str>,
    probe: &dyn Fn(&str, Option<&std::path::Path>) -> bool,
) -> Option<Debugpy> {
    let mut candidates: Vec<(String, String)> = Vec::new();
    if let Some(p) = env_override.filter(|p| !p.is_empty()) {
        candidates.push((p.to_string(), format!("$KLUDGE_DEBUGPY_PYTHON ({p})")));
    }
    if let Some(home) = home {
        // The data dir's venv first (8.8.0: it moves with the data dir).
        if let Some(dap) = kludge_dap_dir(Some(home))
            && dap != home.join(".kludge/dap")
        {
            let venv = dap.join("python");
            candidates.push((
                venv.join("bin/python").display().to_string(),
                format!("the kludge venv ({})", venv.display()),
            ));
        }
        for (rel, note) in [
            (
                ".kludge/dap/python/bin/python",
                "the kludge venv (~/.kludge/dap/python)",
            ),
            (
                ".local/pipx/venvs/debugpy/bin/python",
                "pipx (~/.local/pipx/venvs/debugpy)",
            ),
            (
                ".local/share/uv/tools/debugpy/bin/python",
                "uv tool (~/.local/share/uv/tools/debugpy)",
            ),
        ] {
            candidates.push((home.join(rel).display().to_string(), note.to_string()));
        }
    }
    if let Some(p) = launch_python {
        candidates.push((p.to_string(), format!("the launch's python ({p})")));
    }
    for (python, note) in candidates {
        if probe(&python, None) {
            return Some(Debugpy {
                python,
                libs: None,
                note,
            });
        }
    }
    let (ext, libs) = newest_vscode_debugpy(home?)?;
    let python = [launch_python, path_python]
        .into_iter()
        .flatten()
        .find(|py| probe(py, Some(&libs)))?;
    Some(Debugpy {
        note: format!("VS Code's {ext} with {python}"),
        python: python.to_string(),
        libs: Some(libs),
    })
}

/// The newest VS Code Python Debugger extension under `home`: its
/// directory name and its `bundled/libs` (one with
/// `debugpy/adapter/__main__.py`, so the adapter runs by path).
fn newest_vscode_debugpy(home: &std::path::Path) -> Option<(String, PathBuf)> {
    const PREFIX: &str = "ms-python.debugpy-";
    let mut best: Option<(Vec<u64>, String, PathBuf)> = None;
    for dir in VSCODE_EXTENSION_DIRS {
        let Ok(entries) = std::fs::read_dir(home.join(dir)) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(rest) = name.strip_prefix(PREFIX) else {
                continue;
            };
            let libs = entry.path().join("bundled").join("libs");
            if !libs.join("debugpy/adapter/__main__.py").is_file() {
                continue;
            }
            let key = extension_version(rest);
            if best.as_ref().is_none_or(|(k, n, _)| (&key, &name) > (k, n)) {
                best = Some((key, name, libs));
            }
        }
    }
    best.map(|(_, name, libs)| (name, libs))
}

/// `2026.6.0-darwin-arm64` -> `[2026, 6, 0]`: the version before the
/// first `-`, each `.` segment's leading digits (none -> 0), so a
/// pre-release suffix or extra segments compare without a panic.
fn extension_version(rest: &str) -> Vec<u64> {
    let version = rest.split('-').next().unwrap_or("");
    version
        .split('.')
        .map(|seg| {
            let digits: String = seg.chars().take_while(|c| c.is_ascii_digit()).collect();
            digits.parse().unwrap_or(0)
        })
        .collect()
}

/// Probe `python -c "import debugpy"` (with `PYTHONPATH=<libs>` for an
/// extension's copy). False when the path doesn't exist, isn't
/// executable, or the import fails. Silent.
fn python_has_debugpy(python: &str, libs: Option<&std::path::Path>) -> bool {
    if python.contains('/') && !std::path::Path::new(python).exists() {
        return false;
    }
    let mut cmd = std::process::Command::new(python);
    cmd.args(["-c", "import debugpy"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    if let Some(libs) = libs {
        cmd.env("PYTHONPATH", libs);
    }
    cmd.status().map(|s| s.success()).unwrap_or(false)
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
    /// The `initialize` response's `supportsExceptionInfoRequest`.
    supports_exception_info: bool,
}

impl ActorState {
    fn new() -> Self {
        Self {
            seq: 1,
            pending: HashMap::new(),
            handshake: HandshakePhase::SentInitialize,
            supports_exception_info: false,
        }
    }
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
    gates: Arc<Gates>,
) {
    let (inbox_tx, mut inbox_rx) = mpsc::unbounded_channel::<(SessionId, Option<Message>)>();
    // Active session always lives at top-level. Parked sessions
    // (vscode-js-debug children that aren't currently the focus)
    // sit in `parked_sessions` until a Stopped event from one of
    // them auto-promotes them, or until the user manually
    // switches. The bootstrap connection is session 0.
    let mut active_session_id: SessionId = 0;
    let mut next_session_id: SessionId = 1;
    let mut parked_sessions: HashMap<SessionId, ParkedSession> = HashMap::new();
    // The active child's connection closed: it is let go when it would
    // be parked, not kept parked for the session's life.
    let mut active_closed = false;
    // Every connection's reader, stopped when the actor ends: a reader
    // owns its socket's read half, so the socket closes only then.
    let mut readers = vec![server::spawn_reader(
        io.reader,
        active_session_id,
        inbox_tx.clone(),
        trace.clone(),
    )];
    // The editor dropped every handle without `terminate`: the
    // connection is still up and nobody said goodbye.
    let mut abandoned = false;
    // `terminate()` sent `disconnect`.
    let mut said_bye = false;

    let (internal_tx, mut internal_rx) = mpsc::unbounded_channel::<ActorInternal>();

    let mut state = std::sync::Arc::new(AsyncMutex::new(ActorState::new()));
    // An attach session's stop must leave the program running.
    let attach = launch.request == LaunchRequest::Attach;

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
        trace.log_debug(&format!("initialize send failed: {e}"));
        emit_output(&event_tx, &trace, "stderr", format!("initialize: {e}"));
        let _ = event_tx.send(DapEvent::Terminated);
        for reader in &readers {
            reader.abort();
        }
        if let Some(g) = gates.signals() {
            g.ended();
        }
        return;
    }
    trace.log_debug("initialize sent, awaiting response via main loop");
    // What to send after the next `initialize` response. Initially
    // the config's own request (`launch` or `attach`); gets overwritten
    // when a child session boots from a `startDebugging`
    // reverse-request (`attach` with the supplied `configuration`).
    let mut next_after_initialize: Option<(String, Value)> =
        Some((launch.request.command().to_string(), launch_args(&launch)));

    // ---- main loop ----
    loop {
        tokio::select! {
            cmd = cmd_rx.recv() => {
                let Some(cmd) = cmd else {
                    abandoned = true;
                    break;
                };
                // 8.21: a goodbye waits for the session it is gated on.
                if matches!(cmd, DapCommand::Terminate)
                    && let Some(g) = gates.waits()
                {
                    g.wait(GOODBYE_WAIT + Duration::from_secs(1)).await;
                }
                if !handle_command(cmd, &state, &mut io.writer, &event_tx, &trace, attach).await {
                    said_bye = true;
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
                        let fresh_state = Arc::new(AsyncMutex::new(ActorState::new()));
                        let parked_state = std::mem::replace(&mut state, fresh_state);
                        let parked_next =
                            std::mem::replace(&mut next_after_initialize, None);
                        let parked_id = active_session_id;
                        park_or_drop(
                            &mut parked_sessions,
                            parked_id,
                            ParkedSession {
                                label: parked_label.clone(),
                                writer: parked_writer,
                                state: parked_state,
                                next_after_initialize: parked_next,
                            },
                            std::mem::take(&mut active_closed),
                            &trace,
                        )
                        .await;
                        active_session_id = new_id;
                        trace.log_debug(&format!(
                            "child session {new_id} connected; parked {parked_label} \
                             (id {parked_id}; will send {request_command} after initialize)"
                        ));
                        // Spawn a reader for the new child tagged
                        // with its session id.
                        readers.push(server::spawn_reader(
                            reader,
                            new_id,
                            inbox_tx.clone(),
                            trace.clone(),
                        ));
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
                            trace.log_debug(&format!("child initialize send failed: {e}"));
                            emit_output(&event_tx, &trace, "stderr", format!("child initialize: {e}"));
                            let _ = event_tx.send(DapEvent::Terminated);
                            break;
                        }
                    }
                    ActorInternal::ChildConnectFailed(msg) => {
                        trace.log_debug(&msg);
                        emit_output(&event_tx, &trace, "stderr", msg);
                    }
                }
            }
            tagged = inbox_rx.recv() => {
                let Some((source_session, msg)) = tagged else { break };
                // A connection closed: the bootstrap one is the adapter
                // itself (or, attached directly, the program) - the
                // session is over. A js-debug child's close is its own.
                let Some(msg) = msg else {
                    if source_session == 0 {
                        trace.log_debug("connection closed; session over");
                        trace.flush_partial_output(std::time::Duration::ZERO);
                        let _ = event_tx.send(DapEvent::Disconnected);
                        break;
                    }
                    // A js-debug child's connection closed: its state and
                    // writer go now (they stayed parked for the session's
                    // life, one per closed child); the active one goes
                    // when it would be parked.
                    if let Some(gone) = parked_sessions.remove(&source_session) {
                        trace.log_debug(&format!(
                            "{} (id {source_session}) closed; let go",
                            gone.label
                        ));
                        close_parked(gone).await;
                    } else if source_session == active_session_id {
                        active_closed = true;
                    }
                    readers.retain(|r| !r.is_finished());
                    continue;
                };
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
                        trace.log_debug(&format!(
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
                        park_or_drop(
                            &mut parked_sessions,
                            active_session_id,
                            ParkedSession {
                                label: cur_label,
                                writer: parked_writer,
                                state: parked_state,
                                next_after_initialize: parked_next,
                            },
                            std::mem::take(&mut active_closed),
                            &trace,
                        )
                        .await;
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
                    let ask = exception_stop_thread(&msg);
                    handle_incoming(msg, &state, &event_tx, &trace).await;
                    if let Some(thread_id) = ask {
                        request_exception_info(thread_id, &state, &mut io.writer, &event_tx, &trace)
                            .await;
                    }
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
                if let Message::Response { command, success, body, message, .. } = &msg {
                    let phase = state.lock().await.handshake;
                    if !success {
                        trace.log_debug(&format!(
                            "handshake: {command} response failure at phase {phase:?}"
                        ));
                        // The console's only word of a refused start
                        // (the housekeeping line above is the protocol
                        // view's).
                        if let Some(line) = start_failure_line(command, message.as_deref()) {
                            emit_output(&event_tx, &trace, "stderr", line.clone());
                            let _ = event_tx.send(DapEvent::StartFailed(line));
                        }
                    } else if phase == HandshakePhase::SentInitialize && command == "initialize" {
                        // Capture `exceptionBreakpointFilters` so the
                        // editor can render its toggle popup. Empty
                        // / missing → empty Vec, which the editor
                        // surfaces as "this adapter has no exception
                        // filters."
                        state.lock().await.supports_exception_info = body
                            .get("supportsExceptionInfoRequest")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        let filters = parse_exception_filters(body);
                        if !filters.is_empty() {
                            trace.log_debug(&format!(
                                "initialize: {} exception filter(s)",
                                filters.len()
                            ));
                        }
                        let _ = event_tx.send(DapEvent::ExceptionFilters(filters));
                        let set_variable = body
                            .get("supportsSetVariable")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        let _ = event_tx.send(DapEvent::Capabilities { set_variable });
                        if let Some((req_cmd, req_args)) = next_after_initialize.take() {
                            trace.log_debug(&format!(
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
                                trace.log_debug(&format!("{req_cmd} send failed: {e}"));
                                emit_output(&event_tx, &trace, "stderr", format!("{req_cmd}: {e}"));
                                let _ = event_tx.send(DapEvent::Terminated);
                                break;
                            }
                            state.lock().await.handshake = HandshakePhase::SentLaunchOrAttach;
                        }
                    } else if phase == HandshakePhase::SentLaunchOrAttach
                        && (command == "launch" || command == "attach")
                    {
                        trace.log_debug(&format!(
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
                let ask = exception_stop_thread(&msg);
                handle_incoming(msg, &state, &event_tx, &trace).await;
                if let Some(thread_id) = ask {
                    request_exception_info(thread_id, &state, &mut io.writer, &event_tx, &trace)
                        .await;
                }
            }
        }
    }

    // 8.15: nothing of this run keeps a connection. debugpy's `--listen`
    // adapter holds its port while a client is connected, so an
    // abandoned session says `disconnect` (the program runs on for an
    // attach), then every writer shuts down and every reader stops.
    let bye = std::time::Duration::from_millis(500);
    if abandoned {
        if let Some(g) = gates.signals() {
            g.ending();
        }
        if let Some(g) = gates.waits() {
            g.wait(GOODBYE_WAIT + Duration::from_secs(1)).await;
        }
        trace.log_debug("session handle dropped; disconnecting");
        let args = serde_json::json!({ "terminateDebuggee": !attach });
        let _ = tokio::time::timeout(
            bye,
            send_request(&state, &mut io.writer, "disconnect", args, &trace),
        )
        .await;
    }
    // 8.21: wait (capped) for the `disconnect` answer before closing.
    // lldb-dap detaches - and resumes a process it holds stopped - while
    // handling it; killing it first could leave the program stopped
    // under a debugger that is gone.
    if abandoned || said_bye {
        await_goodbye(&mut inbox_rx, active_session_id, GOODBYE_WAIT).await;
    }
    let _ = tokio::time::timeout(bye, tokio::io::AsyncWriteExt::shutdown(&mut io.writer)).await;
    for parked in parked_sessions.values_mut() {
        let _ =
            tokio::time::timeout(bye, tokio::io::AsyncWriteExt::shutdown(&mut parked.writer)).await;
    }
    for reader in &readers {
        reader.abort();
    }
    drop(parked_sessions);
    drop(io.writer);
    if let Some(child) = io.child.as_mut() {
        let _ = child.kill().await;
    }
    if let Some(g) = gates.signals() {
        g.ended();
    }
}

/// Park `parked` under `id`, or let it go when its connection has
/// already closed (`closed`).
async fn park_or_drop(
    parked_sessions: &mut HashMap<SessionId, ParkedSession>,
    id: SessionId,
    parked: ParkedSession,
    closed: bool,
    trace: &crate::trace::DapTrace,
) {
    if closed {
        trace.log_debug(&format!("{} (id {id}) closed; let go", parked.label));
        close_parked(parked).await;
    } else {
        parked_sessions.insert(id, parked);
    }
}

/// Close a parked session's write half; its pending requests are
/// dropped with its state (their callers get `dap: dropped`).
async fn close_parked(mut parked: ParkedSession) {
    let _ = tokio::time::timeout(
        std::time::Duration::from_millis(200),
        tokio::io::AsyncWriteExt::shutdown(&mut parked.writer),
    )
    .await;
}

/// How long a session's end waits for the adapter's `disconnect` answer.
const GOODBYE_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// Until the active connection answers `disconnect`, closes, or `wait`
/// passes; whatever else arrives meanwhile is dropped.
async fn await_goodbye(
    inbox: &mut mpsc::UnboundedReceiver<(SessionId, Option<Message>)>,
    active: SessionId,
    wait: std::time::Duration,
) {
    let _ = tokio::time::timeout(wait, async {
        while let Some((sid, msg)) = inbox.recv().await {
            if sid != active {
                continue;
            }
            match msg {
                None => return,
                Some(Message::Response { command, .. }) if command == "disconnect" => return,
                Some(_) => {}
            }
        }
    })
    .await;
}

/// Where a direct attach connects: a `debugpy` attach (no
/// `adapter_command`) whose `[launch.extra] connect` names a `port`
/// (`host` defaults to `127.0.0.1`). debugpy's `--listen` port is its
/// adapter's DAP server (VS Code connects to it directly), so spawning
/// a second adapter and passing it `connect` would wait for a server
/// that never comes.
fn direct_connect_addr(launch: &LaunchConfig) -> Option<String> {
    // 8.21: an adapter already listening (`lldb-dap --connection
    // listen://127.0.0.1:4711`), named `connect://<host>:<port>`.
    if let Some(addr) = launch
        .adapter_command
        .as_deref()
        .and_then(|c| c.strip_prefix("connect://"))
    {
        return Some(addr.to_string());
    }
    if launch.request != LaunchRequest::Attach
        || launch.adapter != "debugpy"
        || launch.adapter_command.is_some()
    {
        return None;
    }
    let connect = launch.extra.get("connect")?.as_table()?;
    let port = connect.get("port")?.as_integer()?;
    let host = connect
        .get("host")
        .and_then(|h| h.as_str())
        .filter(|h| !h.is_empty())
        .unwrap_or("127.0.0.1");
    Some(format!("{host}:{port}"))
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
    trace.log_debug(&format!(
        "reverse-request startDebugging seq={request_seq} request={request_command}"
    ));

    // Acknowledge on the parent writer before doing anything else
    // — the adapter waits for this response before it'll spawn the
    // child target.
    if let Err(e) = send_response(state, writer, request_seq, "startDebugging", true, None, trace).await {
        trace.log_debug(&format!("startDebugging response send failed: {e}"));
    }

    let Some(addr) = listen_addr.map(str::to_string) else {
        let msg = "dap: startDebugging arrived but no TCP listen-addr saved \
                   (multi-session is only wired for TCP adapters)";
        trace.log_debug(msg);
        emit_output(event_tx, trace, "stderr", msg.to_string());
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
                trace_c.log_debug(&format!("child DAP connected to {addr}"));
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
    trace.log_debug(&format!(
        "reverse-request {command} seq={request_seq} - rejecting (not implemented)"
    ));
    let msg = format!("kludge does not implement reverse-request `{command}`");
    if let Err(e) =
        send_response(state, writer, request_seq, command, false, Some(msg.clone()), trace).await
    {
        trace.log_debug(&format!("{command} rejection send failed: {e}"));
    }
    emit_output(
        event_tx,
        trace,
        "stderr",
        format!("dap: rejected `{command}` reverse-request (not supported)"),
    );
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
    attach: bool,
) -> bool {
    match cmd {
        DapCommand::Launch { config, result_tx } => {
            let args = launch_args(&config);
            match send_request(state, writer, config.request.command(), args, trace).await {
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
        DapCommand::SetVariable {
            variables_reference,
            name,
            value,
            result_tx,
        } => {
            let args = serde_json::json!({
                "variablesReference": variables_reference,
                "name": name,
                "value": value,
            });
            let rx = match register_and_send(state, writer, "setVariable", args, trace).await {
                Ok(rx) => rx,
                Err(e) => {
                    let _ = result_tx.send(Err(e));
                    return true;
                }
            };
            tokio::spawn(async move {
                let response = rx
                    .await
                    .map_err(|_| "dap: setVariable response dropped".to_string());
                let _ = result_tx.send(match response {
                    Ok(Message::Response {
                        body,
                        success: true,
                        ..
                    }) => Ok(parse_set_variable(name, &body)),
                    Ok(Message::Response { message, .. }) => {
                        Err(message.unwrap_or_else(|| "setVariable failed".into()))
                    }
                    Ok(_) => Err("setVariable: unexpected message".into()),
                    Err(e) => Err(e),
                });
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
            // An attach leaves the program running (VS Code's default).
            let args = serde_json::json!({ "terminateDebuggee": !attach });
            let _ = send_request(state, writer, "disconnect", args, trace).await;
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
                    evaluate_name: event_text(v.get("evaluateName")),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// A `setVariable` response body as the variable `name` now is.
fn parse_set_variable(name: String, body: &Value) -> Variable {
    Variable {
        name,
        value: body
            .get("value")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        ty: body.get("type").and_then(Value::as_str).map(String::from),
        variables_reference: body
            .get("variablesReference")
            .and_then(Value::as_i64)
            .unwrap_or(0),
        evaluate_name: None,
    }
}

/// A non-empty string field of an event / response body.
fn event_text(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(String::from)
}

/// The thread of an exception `stopped` event, for its `exceptionInfo`.
fn exception_stop_thread(msg: &Message) -> Option<i64> {
    let Message::Event { event, body, .. } = msg else {
        return None;
    };
    if event != "stopped" || body.get("reason").and_then(Value::as_str) != Some("exception") {
        return None;
    }
    Some(body.get("threadId").and_then(Value::as_i64).unwrap_or(0))
}

/// Ask for `exceptionInfo` on `thread_id` when the adapter supports it;
/// the answer comes back as `DapEvent::ExceptionInfo`, after the stop.
async fn request_exception_info(
    thread_id: i64,
    state: &std::sync::Arc<AsyncMutex<ActorState>>,
    writer: &mut server::DapWriter,
    event_tx: &std_mpsc::Sender<DapEvent>,
    trace: &crate::trace::DapTrace,
) {
    if !state.lock().await.supports_exception_info {
        return;
    }
    let args = serde_json::json!({ "threadId": thread_id });
    // Awaited off the actor loop, which is what delivers the response.
    let Ok(rx) = register_and_send(state, writer, "exceptionInfo", args, trace).await else {
        return;
    };
    let event_tx = event_tx.clone();
    tokio::spawn(async move {
        if let Ok(Message::Response {
            body,
            success: true,
            ..
        }) = rx.await
            && let Some(info) = parse_exception_info(&body)
        {
            let _ = event_tx.send(info);
        }
    });
}

/// An `exceptionInfo` response body as a `DapEvent::ExceptionInfo`.
fn parse_exception_info(body: &Value) -> Option<DapEvent> {
    let id = event_text(body.get("exceptionId"))?;
    Some(DapEvent::ExceptionInfo {
        id,
        description: event_text(body.get("description")),
        stack: event_text(body.get("details").and_then(|d| d.get("stackTrace"))),
    })
}

/// Send the editor an `Output` event and log it to the trace as
/// `.. <category>` lines (the Output pane's console reads them there).
/// The optional pre-launch build / setup step (e.g. `cargo build`):
/// `sh -c cmd` in `cwd` with `env` (see [`server::apply_env`]), its
/// stdout / stderr as Output events. `false` - it failed, the failure
/// line (`aborting <what>`) and `Terminated` are out - when the caller
/// must stop; `true` (also for a blank command) to go on.
pub(crate) async fn run_pre_launch(
    cmd: &str,
    cwd: Option<&std::path::Path>,
    env: &[(String, String)],
    tx: &std_mpsc::Sender<DapEvent>,
    trace: &crate::trace::DapTrace,
    what: &str,
) -> bool {
    let cmd = cmd.trim();
    if cmd.is_empty() {
        return true;
    }
    emit_output(tx, trace, "stdout", format!("pre_launch: $ {cmd}"));
    trace.log_debug(&format!("pre_launch: {cmd}"));
    let mut pl = tokio::process::Command::new("sh");
    server::apply_env(pl.as_std_mut(), env);
    pl.arg("-c").arg(cmd);
    if let Some(dir) = cwd {
        pl.current_dir(dir);
    }
    match pl.output().await {
        Ok(o) => {
            if !o.stdout.is_empty() {
                emit_output(
                    tx,
                    trace,
                    "stdout",
                    String::from_utf8_lossy(&o.stdout).into_owned(),
                );
            }
            if !o.stderr.is_empty() {
                emit_output(
                    tx,
                    trace,
                    "stderr",
                    String::from_utf8_lossy(&o.stderr).into_owned(),
                );
            }
            if o.status.success() {
                return true;
            }
            let code = o.status.code().unwrap_or(-1);
            trace.log_debug(&format!("pre_launch exit {code}"));
            emit_output(
                tx,
                trace,
                "stderr",
                format!("pre_launch failed (exit {code}); aborting {what}"),
            );
        }
        Err(e) => {
            trace.log_debug(&format!("pre_launch spawn error: {e}"));
            emit_output(tx, trace, "stderr", format!("pre_launch spawn error: {e}"));
        }
    }
    let _ = tx.send(DapEvent::Terminated);
    false
}

/// An `output` event's category that is the adapter's telemetry (any
/// case): dropped before the trace and the editor see it.
pub fn is_telemetry(category: &str) -> bool {
    category.trim().eq_ignore_ascii_case("telemetry")
}

/// Every `DapEvent::Output` goes through here, so none is missed.
/// `whole`: kludge's own message (or a finished command's output), its
/// last line complete; else the adapter's `output` event, whose last
/// piece may wait for the rest of its line.
pub(crate) fn emit_output_as(
    tx: &std_mpsc::Sender<DapEvent>,
    trace: &crate::trace::DapTrace,
    category: &str,
    text: String,
    whole: bool,
) {
    if whole && !text.ends_with('\n') {
        trace.log_output(category, &format!("{text}\n"));
    } else {
        trace.log_output(category, &text);
    }
    let _ = tx.send(DapEvent::Output {
        category: category.to_string(),
        text,
    });
}

/// [`emit_output_as`] for kludge's own messages (a whole line).
/// The console's line for a failed response, when the request was one
/// that starts the session (`initialize` / `launch` / `attach`): a
/// refused start would otherwise end with only `terminated`.
fn start_failure_line(command: &str, message: Option<&str>) -> Option<String> {
    matches!(command, "initialize" | "launch" | "attach").then(|| {
        format!(
            "dap: {command} failed: {}",
            message.filter(|m| !m.is_empty()).unwrap_or("no message")
        )
    })
}

pub(crate) fn emit_output(
    tx: &std_mpsc::Sender<DapEvent>,
    trace: &crate::trace::DapTrace,
    category: &str,
    text: String,
) {
    emit_output_as(tx, trace, category, text, true);
}

async fn handle_incoming(
    msg: Message,
    state: &std::sync::Arc<AsyncMutex<ActorState>>,
    event_tx: &std_mpsc::Sender<DapEvent>,
    trace: &crate::trace::DapTrace,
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
                    description: event_text(body.get("description")),
                    text: event_text(body.get("text")),
                });
            }
            "continued" => {
                let _ = event_tx.send(DapEvent::Continued);
            }
            // 8.21: the debuggee's pid (debugpy's `systemProcessId`): what
            // a native debugger attaches to when Issei named none.
            "process" => {
                let pid = body
                    .get("systemProcessId")
                    .and_then(|v| v.as_u64())
                    .and_then(|p| u32::try_from(p).ok())
                    .filter(|p| *p > 0);
                let _ = event_tx.send(DapEvent::Process { pid });
            }
            // 8.21: a breakpoint the adapter resolved (or unresolved)
            // later - lldb-dap's pending one in a module not loaded yet.
            "breakpoint" => {
                let bp = body.get("breakpoint").unwrap_or(&Value::Null);
                let file = bp
                    .get("source")
                    .and_then(|s| s.get("path"))
                    .and_then(|p| p.as_str())
                    .map(PathBuf::from)
                    .unwrap_or_default();
                let _ = event_tx.send(DapEvent::BreakpointChanged(ResolvedBreakpoint {
                    file,
                    line: bp.get("line").and_then(|l| l.as_u64()).unwrap_or(0) as u32,
                    verified: bp
                        .get("verified")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false),
                    message: bp.get("message").and_then(|m| m.as_str()).map(String::from),
                }));
            }
            // 8.21: a module loaded (lldb-dap): whether it has symbols.
            "module" => {
                let m = body.get("module").unwrap_or(&Value::Null);
                let text = |k: &str| m.get(k).and_then(|v| v.as_str()).map(String::from);
                let _ = event_tx.send(DapEvent::Module {
                    name: text("name").unwrap_or_default(),
                    path: text("path"),
                    symbols: crate::native::module_has_symbols(text("symbolStatus").as_deref()),
                });
            }
            "output" => {
                let category = body
                    .get("category")
                    .and_then(|v| v.as_str())
                    .unwrap_or("stdout")
                    .to_string();
                // Telemetry (debugpy's `{"category": "telemetry"}` at every
                // start, any adapter's) is for the adapter's vendor, never
                // the user: no console row, no status line, no Output tab.
                // The protocol view still has the raw `<<` event.
                if is_telemetry(&category) {
                    return;
                }
                let text = body
                    .get("output")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                emit_output_as(event_tx, trace, &category, text, false);
            }
            "terminated" => {
                trace.flush_partial_output(std::time::Duration::ZERO);
                let _ = event_tx.send(DapEvent::Terminated);
            }
            "exited" => {
                trace.flush_partial_output(std::time::Duration::ZERO);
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
    obj.insert(
        "request".into(),
        Value::String(cfg.request.command().into()),
    );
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
            request: Default::default(),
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

    /// An attach config's request says `attach` (the actor sends that
    /// command too: `next_after_initialize` / `DapCommand::Launch` use
    /// `request.command()`); the rest of the body is built as for a launch.
    #[test]
    fn attach_request_is_sent_as_attach() {
        assert_eq!(launch_args(&cfg())["request"], "launch");
        let mut attach = cfg();
        attach.request = LaunchRequest::Attach;
        attach.program.clear();
        attach.extra.insert(
            "connect".into(),
            toml::Value::Table(toml::map::Map::from_iter([(
                "port".to_string(),
                toml::Value::Integer(5678),
            )])),
        );
        let args = launch_args(&attach);
        assert_eq!(args["request"], "attach");
        assert_eq!(attach.request.command(), "attach");
        assert!(args.get("program").is_none(), "{args}");
        assert_eq!(args["connect"]["port"], 5678);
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

#[cfg(test)]
mod exception_info_tests {
    use super::*;

    fn stopped(body: Value) -> Message {
        Message::Event {
            seq: 1,
            event: "stopped".into(),
            body,
        }
    }

    /// A `stopped` event's `description` / `text` reach the editor; an
    /// exception stop names its thread for the `exceptionInfo` request,
    /// any other stop none.
    #[test]
    fn a_stop_carries_its_text_and_an_exception_asks_for_info() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let state = Arc::new(AsyncMutex::new(ActorState {
            seq: 1,
            pending: HashMap::new(),
            handshake: HandshakePhase::Initialized,
            supports_exception_info: true,
        }));
        let (tx, rx) = std_mpsc::channel();
        let msg = stopped(serde_json::json!({
            "reason": "exception", "threadId": 7,
            "description": "Exception raised", "text": "ValueError: bad",
        }));
        assert_eq!(exception_stop_thread(&msg), Some(7));
        rt.block_on(handle_incoming(
            msg,
            &state,
            &tx,
            &crate::trace::DapTrace::disabled(),
        ));
        match rx.try_recv().unwrap() {
            DapEvent::Stopped {
                reason,
                thread_id,
                description,
                text,
                ..
            } => {
                assert_eq!(reason, StoppedReason::Exception);
                assert_eq!(thread_id, 7);
                assert_eq!(description.as_deref(), Some("Exception raised"));
                assert_eq!(text.as_deref(), Some("ValueError: bad"));
            }
            other => panic!("{other:?}"),
        }
        let plain =
            stopped(serde_json::json!({ "reason": "breakpoint", "threadId": 1, "text": "" }));
        assert_eq!(exception_stop_thread(&plain), None);
        rt.block_on(handle_incoming(
            plain,
            &state,
            &tx,
            &crate::trace::DapTrace::disabled(),
        ));
        assert!(matches!(
            rx.try_recv().unwrap(),
            DapEvent::Stopped {
                description: None,
                text: None,
                ..
            }
        ));
    }

    /// An `output` event reaches the editor and the trace (`.. stdout`
    /// lines, the console's source); `terminated` logs a waiting piece.
    #[test]
    fn output_events_are_logged_to_the_trace() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let state = Arc::new(AsyncMutex::new(ActorState::new()));
        let (tx, rx) = std_mpsc::channel();
        let trace = crate::trace::DapTrace::disabled();
        let ev = |event: &str, body: Value| Message::Event {
            seq: 1,
            event: event.into(),
            body,
        };
        rt.block_on(handle_incoming(
            ev(
                "output",
                serde_json::json!({"category": "stdout", "output": "INFO: up\nwait"}),
            ),
            &state,
            &tx,
            &trace,
        ));
        assert!(
            matches!(rx.try_recv().unwrap(), DapEvent::Output { category, .. } if category == "stdout")
        );
        rt.block_on(handle_incoming(
            ev("terminated", serde_json::json!({})),
            &state,
            &tx,
            &trace,
        ));
        let lines = trace.lines_since(0).lines;
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[0].ends_with("] .. stdout  INFO: up"), "{lines:?}");
        assert!(
            lines[1].ends_with("] .. stdout+ wait"),
            "an open line: {lines:?}"
        );
        // kludge's own messages too (a rejected reverse request).
        emit_output(&tx, &trace, "stderr", "dap: nope".into());
        assert!(trace.lines_since(2).lines[0].ends_with("] .. stderr  dap: nope"));
    }

    /// A `telemetry` `output` event (debugpy sends one at every start,
    /// `[telemetry] debugpy` reached the status row) goes nowhere: no
    /// event for the editor, no trace line for the console; any case.
    #[test]
    fn telemetry_output_is_dropped() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let state = Arc::new(AsyncMutex::new(ActorState::new()));
        let (tx, rx) = std_mpsc::channel();
        let trace = crate::trace::DapTrace::disabled();
        for category in ["telemetry", "Telemetry", " TELEMETRY "] {
            rt.block_on(handle_incoming(
                Message::Event {
                    seq: 1,
                    event: "output".into(),
                    body: serde_json::json!({
                        "category": category,
                        "output": "ptvsd",
                        "data": {"packageVersion": "1.8.22"}
                    }),
                },
                &state,
                &tx,
                &trace,
            ));
        }
        assert!(rx.try_recv().is_err(), "no event for the editor");
        assert!(trace.lines_since(0).lines.is_empty(), "no trace line");
        assert!(is_telemetry("telemetry") && !is_telemetry("stdout"));
    }

    /// A refused start says why in the console; a failed request after
    /// it (an evaluation) is answered where it was asked.
    #[test]
    fn a_refused_start_gets_a_console_line() {
        assert_eq!(
            start_failure_line("launch", Some("program not found")).as_deref(),
            Some("dap: launch failed: program not found")
        );
        assert_eq!(
            start_failure_line("attach", Some("")).as_deref(),
            Some("dap: attach failed: no message")
        );
        assert!(start_failure_line("initialize", None).is_some());
        assert_eq!(start_failure_line("evaluate", Some("x")), None);
        assert_eq!(start_failure_line("setBreakpoints", None), None);
    }

    #[test]
    fn exception_info_parses_id_description_and_stack() {
        let body = serde_json::json!({
            "exceptionId": "ValueError", "description": "bad value", "breakMode": "always",
            "details": { "stackTrace": "  File \"a.py\", line 3\n    raise ValueError" },
        });
        match parse_exception_info(&body) {
            Some(DapEvent::ExceptionInfo {
                id,
                description,
                stack,
            }) => {
                assert_eq!(id, "ValueError");
                assert_eq!(description.as_deref(), Some("bad value"));
                assert_eq!(stack.as_deref().map(|s| s.lines().count()), Some(2));
            }
            other => panic!("{other:?}"),
        }
        assert!(parse_exception_info(&serde_json::json!({})).is_none());
    }
}

#[cfg(test)]
mod debugpy_tests {
    use super::*;
    use std::path::Path;

    fn temp_home(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("kludge-debugpy-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn touch(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "").unwrap();
    }

    #[cfg(unix)]
    fn executable(path: &Path, text: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// An extension directory with VS Code's layout: `bundled/libs/debugpy`
    /// with an (empty) package and adapter entry point.
    fn fake_extension(home: &Path, dir: &str, name: &str) -> PathBuf {
        let libs = home.join(dir).join(name).join("bundled/libs");
        touch(&libs.join("debugpy/__init__.py"));
        touch(&libs.join("debugpy/adapter/__main__.py"));
        libs
    }

    /// `python3` on this process's `$PATH` (read, never set).
    fn real_python3() -> Option<String> {
        let path = std::env::var("PATH").unwrap_or_default();
        which_in(&path, "python3").map(|p| p.display().to_string())
    }

    #[test]
    fn find_debugpy_prefers_the_newest_vscode_extension() {
        let home = temp_home("newest");
        let ext = ".vscode/extensions";
        fake_extension(&home, ext, "ms-python.debugpy-2024.8.0-darwin-arm64");
        let newest = fake_extension(&home, ext, "ms-python.debugpy-2026.6.0-darwin-arm64");
        // Odd names compare without a panic and lose.
        fake_extension(
            &home,
            ".cursor/extensions",
            "ms-python.debugpy-2025.13.0-pre-release",
        );
        fake_extension(&home, ext, "ms-python.debugpy-x.y");
        fake_extension(&home, ext, "ms-python.debugpy-2026.4.0.1-linux-x64");
        // No adapter entry point: not a usable copy, however new.
        touch(
            &home
                .join(ext)
                .join("ms-python.debugpy-2099.1.0/bundled/libs/debugpy/__init__.py"),
        );
        let only_libs = |_: &str, libs: Option<&Path>| libs.is_some();
        let found = find_debugpy_with(
            Some(&home),
            None,
            None,
            Some("/usr/bin/python3"),
            &only_libs,
        )
        .expect("found");
        assert_eq!(found.libs.as_deref(), Some(newest.as_path()));
        assert_eq!(found.python, "/usr/bin/python3");
        assert!(
            found.note.contains("ms-python.debugpy-2026.6.0"),
            "{}",
            found.note
        );
        // The launch's interpreter runs it when it has one.
        let found = find_debugpy_with(
            Some(&home),
            None,
            Some("/venv/bin/python"),
            Some("/usr/bin/python3"),
            &only_libs,
        )
        .unwrap();
        assert_eq!(found.python, "/venv/bin/python");
        // Run by path, as VS Code runs it: no PYTHONPATH for the debuggee to inherit.
        let spawn = found.spawn();
        assert_eq!(spawn.program, "/venv/bin/python");
        assert_eq!(
            spawn.args,
            vec![newest.join("debugpy/adapter").display().to_string()]
        );
        assert!(extension_version("2026.6.0-darwin-arm64") > extension_version("2024.8.0"));
        assert!(extension_version("2026.10.0") > extension_version("2026.9.9"));
        assert_eq!(
            extension_version("2025.13.0-pre-release"),
            vec![2025, 13, 0]
        );
        assert_eq!(extension_version("x.y"), vec![0, 0]);
        std::fs::remove_dir_all(&home).ok();
    }

    /// 8.8.0: after the data dir moved to `~/.klugutils/data/kludge`, its
    /// venv is found there first; the old `~/.kludge/dap/python` (the
    /// install hint's path) is still a candidate.
    #[test]
    fn find_debugpy_finds_the_venv_in_the_moved_data_dir() {
        let home = temp_home("venv-moved");
        std::fs::create_dir_all(home.join(".klugutils/data/kludge/dap")).unwrap();
        let moved = home
            .join(".klugutils/data/kludge/dap/python/bin/python")
            .display()
            .to_string();
        let old = home
            .join(".kludge/dap/python/bin/python")
            .display()
            .to_string();
        let all = |_: &str, _: Option<&Path>| true;
        let found = find_debugpy_with(Some(&home), None, None, None, &all).unwrap();
        assert_eq!(found.python, moved);
        assert!(
            found.note.contains(".klugutils/data/kludge/dap/python"),
            "{}",
            found.note
        );
        let only_old = |py: &str, _: Option<&Path>| py == old;
        let found = find_debugpy_with(Some(&home), None, None, None, &only_old).unwrap();
        assert_eq!(found.python, old);
        assert_eq!(
            kludge_dap_dir(Some(&home)),
            Some(home.join(".klugutils/data/kludge/dap"))
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn find_debugpy_prefers_the_kludge_venv_over_the_extension() {
        let home = temp_home("venv");
        fake_extension(
            &home,
            ".vscode/extensions",
            "ms-python.debugpy-2026.6.0-darwin-arm64",
        );
        // The data dir's venv, `~/.klugutils/data/kludge` (the data dir
        // whether or not it exists; `KLUG_HOME` would move it).
        let venv = kludge_dap_dir(Some(&home))
            .unwrap()
            .join("python/bin/python")
            .display()
            .to_string();
        let uv = home
            .join(".local/share/uv/tools/debugpy/bin/python")
            .display()
            .to_string();
        let all = |_: &str, _: Option<&Path>| true;
        let found =
            find_debugpy_with(Some(&home), None, Some("/venv/bin/python"), None, &all).unwrap();
        assert_eq!(found.python, venv);
        assert_eq!(found.libs, None);
        assert_eq!(found.spawn().args, vec!["-m", "debugpy.adapter"]);
        // The override beats everything; a miss falls through in order.
        let found = find_debugpy_with(Some(&home), Some("/opt/py"), None, None, &all).unwrap();
        assert_eq!(found.python, "/opt/py");
        let not_venv = |py: &str, _: Option<&Path>| !py.contains("/dap/python") && !py.contains("pipx");
        let found = find_debugpy_with(Some(&home), None, None, None, &not_venv).unwrap();
        assert_eq!(found.python, uv);
        std::fs::remove_dir_all(&home).ok();
    }

    #[cfg(unix)]
    #[test]
    fn find_debugpy_uses_the_launch_interpreter_when_it_imports_debugpy() {
        let Some(python3) = real_python3() else {
            eprintln!("skipped: no python3 on $PATH");
            return;
        };
        let home = temp_home("launch");
        // A project interpreter with debugpy importable: the real python3
        // under a PYTHONPATH that carries a stub package.
        let stub = home.join("stub");
        touch(&stub.join("debugpy/__init__.py"));
        let with = home.join("proj/.venv/bin/python");
        executable(
            &with,
            &format!(
                "#!/bin/sh\nPYTHONPATH={} exec {python3} \"$@\"\n",
                stub.display()
            ),
        );
        let without = home.join("bare/.venv/bin/python");
        executable(
            &without,
            &format!("#!/bin/sh\nPYTHONPATH= exec {python3} -I \"$@\"\n"),
        );
        fake_extension(
            &home,
            ".vscode/extensions",
            "ms-python.debugpy-2026.6.0-darwin-arm64",
        );
        let with = with.display().to_string();
        let found = find_debugpy(Some(&home), None, Some(&with), Some(&python3)).unwrap();
        assert_eq!(found.python, with);
        assert_eq!(
            found.libs, None,
            "the launch's own debugpy, not the extension's"
        );
        assert!(found.note.contains("launch"), "{}", found.note);
        // One without debugpy falls through to the extension (whose stub
        // imports under PYTHONPATH=<libs>) and still runs it.
        let without = without.display().to_string();
        let found = find_debugpy(Some(&home), None, Some(&without), Some(&python3)).unwrap();
        assert!(found.libs.is_some(), "{found:?}");
        std::fs::remove_dir_all(&home).ok();
    }

    #[test]
    fn missing_debugpy_is_the_enoent_sentinel() {
        let home = temp_home("missing");
        assert_eq!(find_debugpy(Some(&home), None, None, None), None);
        assert_eq!(
            find_debugpy(
                Some(&home),
                Some(""),
                Some("/no/such/python"),
                Some("/no/such/python3")
            ),
            None
        );
        let spawn = missing_debugpy_spawn();
        let err = std::process::Command::new(&spawn.program)
            .args(&spawn.args)
            .output()
            .expect_err("the sentinel must not spawn");
        assert_eq!(err.kind(), std::io::ErrorKind::NotFound, "{err}");
        // What the actor then posts: the three installs and VS Code's extension.
        let hint = install_hint("debugpy").unwrap();
        for want in [
            "uv tool install debugpy",
            "pipx install debugpy",
            "~/.kludge/dap/python",
            "ms-python.debugpy",
        ] {
            assert!(hint.contains(want), "{want}: {hint}");
        }
        // A launch's own adapter_command still wins over the table.
        let launch = LaunchConfig {
            name: "t".into(),
            adapter: "debugpy".into(),
            program: "main.py".into(),
            args: Vec::new(),
            cwd: None,
            env: HashMap::new(),
            extra: HashMap::new(),
            adapter_command: Some("/opt/my-debugpy".into()),
            adapter_args: Some(vec!["--x".into()]),
            pre_launch: None,
            extra_env: Vec::new(),
            request: Default::default(),
            source: Default::default(),
        };
        let spawn = adapter_spawn(&launch).unwrap();
        assert_eq!(
            (spawn.program.as_str(), spawn.args),
            ("/opt/my-debugpy", vec!["--x".to_string()])
        );
        let mut unknown = launch;
        unknown.adapter_command = None;
        unknown.adapter = "nope".into();
        assert!(adapter_spawn(&unknown).is_err());
        std::fs::remove_dir_all(&home).ok();
    }

    #[cfg(unix)]
    #[test]
    fn install_command_prefers_what_exists() {
        let home = temp_home("install");
        let (a, b, c) = (home.join("a"), home.join("b"), home.join("c"));
        executable(&a.join("uv"), "#!/bin/sh\n");
        executable(&b.join("pipx"), "#!/bin/sh\n");
        // Not executable: not a uv.
        touch(&c.join("uv"));
        let join = |dirs: &[&PathBuf]| {
            dirs.iter()
                .map(|d| d.display().to_string())
                .collect::<Vec<_>>()
                .join(":")
        };
        let (prog, args) = install_command("debugpy", &join(&[&c, &b, &a])).unwrap();
        assert_eq!(
            prog,
            a.join("uv").display().to_string(),
            "uv over pipx, wherever it is"
        );
        assert_eq!(args, vec!["tool", "install", "debugpy"]);
        let (prog, args) = install_command("debugpy", &join(&[&c, &b])).unwrap();
        assert_eq!(prog, b.join("pipx").display().to_string(), "no uv: pipx");
        assert_eq!(args, vec!["install", "debugpy"]);
        let (prog, args) = install_command("debugpy", &join(&[&c])).unwrap();
        assert_eq!(prog, "sh");
        assert_eq!(args[0], "-c");
        // The data dir's venv (`~/.klugutils/data/kludge/dap/python`, or
        // under `$KLUG_HOME`), never the old `~/.kludge`.
        assert!(
            args[1].starts_with("python3 -m venv ")
                && args[1].contains("/dap/python && ")
                && !args[1].contains("~/.kludge/"),
            "{}",
            args[1]
        );
        assert!(
            args[1].ends_with("/bin/python -m pip install debugpy"),
            "{}",
            args[1]
        );
        assert_eq!(install_command("delve", "").unwrap().0, "go");
        assert_eq!(install_command("codelldb", &join(&[&a])), None);
        std::fs::remove_dir_all(&home).ok();
    }

    /// What this machine resolves for a launch.json import of a project
    /// with a `.venv`, and how long the lookup takes. Run by hand:
    /// `cargo test -p kludge-dap probe_this_machine -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn probe_this_machine() {
        let root = temp_home("probe");
        let python3 = real_python3().expect("python3");
        std::fs::create_dir_all(root.join(".venv/bin")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&python3, root.join(".venv/bin/python")).unwrap();
        std::fs::create_dir_all(root.join(".vscode")).unwrap();
        std::fs::write(
            root.join(".vscode/launch.json"),
            r#"{"configurations":[{"name":"py","type":"debugpy","request":"launch","program":"${file}"}]}"#,
        )
        .unwrap();
        let launch = crate::vscode::import_launch_json(&root)
            .unwrap()
            .unwrap()
            .configs
            .remove(0);
        let t = std::time::Instant::now();
        let spawn = adapter_spawn(&launch).unwrap();
        let took = t.elapsed();
        eprintln!("launch python: {:?}", launch.extra.get("python"));
        eprintln!(
            "spawn: {} {:?}  note: {:?}  ({took:?})",
            spawn.program, spawn.args, spawn.note
        );
        let home = dirs::home_dir().unwrap();
        if let Some((ext, libs)) = newest_vscode_debugpy(&home) {
            let t = std::time::Instant::now();
            let ok = python_has_debugpy(&python3, Some(&libs));
            eprintln!("extension (step 6): {ext} probe={ok} ({:?})", t.elapsed());
        }
        let t = std::time::Instant::now();
        let none = find_debugpy(Some(&root), None, None, Some("/no/python3"));
        eprintln!("nothing found: {none:?} ({:?})", t.elapsed());
        std::fs::remove_dir_all(&root).ok();
    }
}

#[cfg(test)]
#[path = "direct_attach_tests.rs"]
mod direct_attach_tests;

#[cfg(test)]
#[path = "live_attach_tests.rs"]
mod live_attach_tests;
