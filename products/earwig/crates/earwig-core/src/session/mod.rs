//! A session watches one process: its connections, traffic (with packet
//! capture), logs and, on request, its profile and heap, as an event
//! stream plus queryable state.
//!
//! Each session owns its threads and state; any number can run at once.
//! Dropping a session stops its threads, kills any helper tool it runs
//! (`sample`, `heap`, ...) and any process it launched.

#[cfg(feature = "pcap")]
mod capture;
pub(crate) mod conns;
pub(crate) mod hub;
mod inproc;
pub(crate) mod logs;
mod profile;
#[cfg(feature = "proxy")]
mod proxy;
mod samecall;
mod ux;

use std::ffi::{OsStr, OsString};
use std::net::SocketAddr;
#[cfg(feature = "proxy")]
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::AtomicU64;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

pub use logs::is_log_like;
pub use ux::{restart_plan_for, restart_process};

use crate::aws_ranges::AwsRanges;
use crate::caps::{Capabilities, Mode, capabilities};
use crate::error::{Error, Result};
use crate::event::{
    Envelope, Event, ExitInfo, Notice, NoticeLevel, ProxyStatus, SCHEMA_VERSION, SessionInfo,
};
use crate::export::{EXPORT_FORMAT, SessionExport};
use crate::inproc::InProcessOptions;
use crate::model::{
    AllocSites, Connection, Flow, FunctionTime, HeapSnapshot, LeakReport, LogRecord, LogSource,
    Millis, ProcessInfo, ProfileSample, now_ms,
};
use crate::platform;
use crate::profile::{HeapGrowth, ProfileRequest, heap_growth};
use crate::proxy::ProxyOptions;
pub use crate::proxy::shared::SharedProxyOptions;
use crate::table::{ConnColumn, FlowColumn, FuncColumn, LogColumn, Query, TableData};
use conns::Tracker;
use hub::Hub;

/// Work to finish (flush packet capture, let a profile window end)
/// before `exited` is emitted.
pub(crate) type Finisher = Box<dyn FnOnce() + Send>;

/// What `launch` prepares for the network side before the program
/// starts.
struct Network {
    /// Flow ids shared by capture and the proxy.
    ids: Arc<AtomicU64>,
    proxy_addr: Option<SocketAddr>,
    #[cfg(feature = "proxy")]
    proxy: Option<proxy::Running>,
    /// The in-process helpers (launch), and what flushes them.
    inproc: Option<(Arc<inproc::Late>, Finisher)>,
}

impl Default for Network {
    fn default() -> Self {
        Network {
            ids: Arc::new(AtomicU64::new(1)),
            proxy_addr: None,
            #[cfg(feature = "proxy")]
            proxy: None,
            inproc: None,
        }
    }
}

/// How long a running profile window may take to finish once the process
/// has exited (`sample` still symbolicates).
const FINISH_PROFILE: Duration = Duration::from_secs(20);

/// Profiling to start with the session. All off by default: the tools
/// pause the target briefly, and MallocStackLogging slows it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProfileOptions {
    /// Start sampling right away (set `repeat` for continuous windows).
    pub sample: Option<ProfileRequest>,
    /// Poll the heap this often from the start (at least 1 s; see
    /// [`crate::profile::DEFAULT_HEAP_EVERY`]).
    pub heap_every: Option<Duration>,
    /// Launch only: start the program with `MallocStackLogging=1`, so
    /// allocation sites and leak stacks are known (slows the program).
    /// With heap polling, allocation sites refresh on each poll.
    pub malloc_stacks: bool,
    /// Launch only: add `--inspect=127.0.0.1:0` to `NODE_OPTIONS`, so
    /// node processes open their inspector on a free port and the Node
    /// adapter can profile JavaScript.
    pub node_inspect: bool,
}

/// What profiling work a session is doing now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProfileStatus {
    pub sampling: bool,
    pub heap_polling: bool,
    pub leak_check: bool,
    pub alloc_sites: bool,
    /// The process was started with MallocStackLogging.
    pub malloc_stacks: bool,
    /// The program was started with Node's inspector open in every node
    /// process ([`ProfileOptions::node_inspect`], `earwig run
    /// --node-inspect`).
    pub node_inspect: bool,
}

/// When to follow the macOS unified log (`log stream --process`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UnifiedLog {
    /// Only for attached processes that have no log files open.
    #[default]
    Auto,
    Always,
    Never,
}

#[derive(Clone, Debug)]
pub struct SessionOptions {
    /// Poll sockets for connections.
    pub connections: bool,
    /// Capture packets when this build and machine allow it (full mode;
    /// see [`crate::capabilities`]). Needs `connections`, which tells
    /// capture which sockets are the process's.
    pub capture: bool,
    /// Tail log files (and the unified log, per `unified_log`).
    pub logs: bool,
    pub unified_log: UnifiedLog,
    /// Also watch the process's children (e.g. `npm start` → `node`).
    pub include_children: bool,
    /// How often sockets are polled.
    pub poll_interval: Duration,
    /// When a log file is first found, start this many bytes before its
    /// end so recent lines show up.
    pub log_backfill_bytes: u64,
    pub max_connections: usize,
    /// Traffic rows (flows) kept; the oldest are dropped first.
    pub max_flows: usize,
    pub max_logs: usize,
    /// For `launch`: give the child this process's stdin (for an
    /// interactive `earwig run`). Otherwise stdin is `/dev/null`.
    pub inherit_stdin: bool,
    /// Profiling to start with the session (off by default).
    pub profile: ProfileOptions,
    /// Keep credentials (`Authorization`, cookies, API keys, secret
    /// query parameters) in decoded traffic. Off by default: they are
    /// shown as `Bearer [redacted, 41 chars]`. See [`crate::redact`].
    pub reveal_secrets: bool,
    /// Launch only: start earwig's HTTPS-decrypting proxy and give the
    /// program per-process variables that route its HTTP(S) through it
    /// and trust earwig's local CA (see [`crate::proxy`]). Needs the
    /// cargo feature `proxy`; launching fails without it. Attached
    /// processes cannot be redirected, so for `attach` this only adds a
    /// notice saying so.
    pub proxy: Option<ProxyOptions>,
    /// Launch only: earwig's helpers inside the program (off by default;
    /// [`InProcessOptions::ON`] turns both on):
    /// the interposer, so requests on the app's own ports show in
    /// Traffic without capture or a proxy, and the Python agent, so
    /// Profile shows Python functions and memory. See [`crate::inproc`];
    /// the session reports what works as [`Event::InProcess`].
    pub in_process: InProcessOptions,
}

impl Default for SessionOptions {
    fn default() -> Self {
        SessionOptions {
            connections: true,
            capture: true,
            logs: true,
            unified_log: UnifiedLog::Auto,
            include_children: true,
            poll_interval: Duration::from_millis(500),
            log_backfill_bytes: 16 * 1024,
            max_connections: 10_000,
            max_flows: 20_000,
            max_logs: 50_000,
            inherit_stdin: false,
            profile: ProfileOptions::default(),
            reveal_secrets: false,
            proxy: None,
            in_process: InProcessOptions::default(),
        }
    }
}

/// A variable of the environment a launch spec gives the program.
fn spec_var(spec: &ux::LaunchSpec, k: &str) -> Option<String> {
    match &spec.env {
        Some(env) => env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()),
        None => std::env::var(k).ok(),
    }
}

/// A watched process. See the crate docs for an example.
pub struct Session {
    hub: Arc<Hub>,
}

fn session_info(process: ProcessInfo, launched: bool) -> SessionInfo {
    SessionInfo {
        session: format!("{}-{}", process.pid, now_ms()),
        process,
        launched,
        capabilities: capabilities(),
        earwig_version: env!("CARGO_PKG_VERSION").to_string(),
    }
}

fn spawn_named(name: &str, f: impl FnOnce() + Send + 'static) {
    // Thread creation only fails when the OS is out of resources; the
    // session then simply lacks that source.
    let _ = thread::Builder::new().name(name.into()).spawn(f);
}

impl Session {
    /// Watch a running process.
    pub fn attach(pid: u32) -> Result<Session> {
        Session::attach_with(pid, SessionOptions::default())
    }

    pub fn attach_with(pid: u32, opts: SessionOptions) -> Result<Session> {
        if !platform::is_alive(pid) {
            return Err(Error::NoSuchProcess(pid));
        }
        let process = platform::process_info(pid).ok_or(Error::NoSuchProcess(pid))?;
        let net = Network::default();
        let s = Session::start(session_info(process, false), &opts, Arc::clone(&net.ids));
        if opts.proxy.is_some() {
            s.hub.notice(
                NoticeLevel::Warn,
                "HTTPS decryption needs `earwig run --proxy`: a running process cannot be redirected through the proxy (its HTTPS stays encrypted)",
            );
        }
        let profile = opts.profile.clone();
        s.start_network(opts, false, net);
        s.start_profile_options(&profile);
        Ok(s)
    }

    /// Start a program under earwig: its stdout and stderr become log
    /// lines, and it is killed when the session is dropped.
    pub fn launch<S: AsRef<OsStr>>(command: &[S]) -> Result<Session> {
        Session::launch_with(command, SessionOptions::default())
    }

    pub fn launch_with<S: AsRef<OsStr>>(command: &[S], opts: SessionOptions) -> Result<Session> {
        let (program, args) = command.split_first().ok_or(Error::EmptyCommand)?;
        Session::launch_spec(
            ux::LaunchSpec {
                program: program.as_ref().to_os_string(),
                args: args.iter().map(|a| a.as_ref().to_os_string()).collect(),
                display: command
                    .iter()
                    .map(|s| s.as_ref().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join(" "),
                ..ux::LaunchSpec::default()
            },
            opts,
        )
    }

    /// Start what [`crate::start::plan`] planned: the program in its
    /// folder with exactly the planned environment, as "Restart under
    /// earwig" starts one (the same helpers, per `opts`). `note`, when
    /// given, is the session's first notice (where, which environment);
    /// it must hold no value.
    pub fn start_in(
        plan: &crate::start::StartPlan,
        opts: SessionOptions,
        note: Option<(NoticeLevel, String)>,
    ) -> Result<Session> {
        Session::launch_spec(
            ux::LaunchSpec {
                program: plan.program.clone().into_os_string(),
                args: plan.args.iter().map(OsString::from).collect(),
                arg0: None,
                cwd: Some(plan.folder.clone()),
                env: Some(plan.env.clone()),
                display: plan.display(),
                note,
            },
            opts,
        )
    }

    /// Launch with an explicit `argv[0]`, working directory and
    /// environment (restart).
    fn launch_spec(spec: ux::LaunchSpec, opts: SessionOptions) -> Result<Session> {
        let program = &spec.program;
        let args = &spec.args;
        let mut cmd = Command::new(program);
        spec.apply(&mut cmd);
        let mut net = Network::default();
        if let Some(p) = &opts.proxy {
            #[cfg(feature = "proxy")]
            {
                let run =
                    proxy::Running::start(p, opts.reveal_secrets, Arc::clone(&net.ids), false)?;
                // Only this program's environment changes: nothing
                // system-wide, and nothing for other processes.
                cmd.envs(run.env_vars());
                net.proxy_addr = Some(run.addr());
                net.proxy = Some(run);
            }
            #[cfg(not(feature = "proxy"))]
            {
                let _ = p;
                return Err(Error::Proxy(
                    "this build of earwig-core has no HTTPS proxy (cargo feature `proxy`)".into(),
                ));
            }
        }
        let helpers = inproc::Launch::prepare(
            &opts.in_process,
            &spec,
            opts.reveal_secrets,
            Arc::new(AwsRanges::embedded()),
            net.proxy_addr,
        );
        inproc::apply_env(&helpers.prepared, &spec, &mut cmd);
        if opts.in_process.python
            && helpers.prepared.agent_dir.is_some()
            && spec_var(&spec, "PYTHONUNBUFFERED").is_none()
        {
            // Python block-buffers output to a pipe: lines would arrive
            // late, in bursts.
            cmd.env("PYTHONUNBUFFERED", "1");
        }
        if opts.profile.malloc_stacks {
            cmd.env("MallocStackLogging", "1");
        }
        if opts.profile.node_inspect {
            // The program's own (a restart carries its environment).
            let mut node_opts = spec_var(&spec, "NODE_OPTIONS").unwrap_or_default();
            if !node_opts.is_empty() {
                node_opts.push(' ');
            }
            node_opts.push_str("--inspect=127.0.0.1:0");
            cmd.env("NODE_OPTIONS", node_opts);
        }
        // A background job of a script starts with SIGINT and SIGQUIT
        // ignored, and an ignored signal stays ignored across `exec`: the
        // program would then never see a Ctrl-C (or a `kill -INT`) passed
        // on to it, and `earwig run` would wait for it forever. Start it
        // as a shell starts a foreground command, with the defaults.
        {
            use std::os::unix::process::CommandExt;
            // SAFETY: `signal` is async-signal-safe; nothing else runs
            // between fork and exec here.
            unsafe {
                cmd.pre_exec(|| {
                    libc::signal(libc::SIGINT, libc::SIG_DFL);
                    libc::signal(libc::SIGQUIT, libc::SIG_DFL);
                    Ok(())
                });
            }
        }
        let spawned = cmd
            .args(args)
            .stdin(if opts.inherit_stdin {
                Stdio::inherit()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        let mut child = match spawned {
            Ok(c) => c,
            Err(source) => {
                helpers.abandon();
                return Err(Error::Spawn {
                    program: program.to_string_lossy().into_owned(),
                    source,
                });
            }
        };
        let pid = child.id();
        let joined = spec.display.clone();
        let process = platform::process_info(pid)
            .map(|mut p| {
                if p.command.is_empty() {
                    p.command = joined.clone();
                }
                p
            })
            .unwrap_or_else(|| ProcessInfo {
                pid,
                name: program.to_string_lossy().into_owned(),
                command: joined,
                path: None,
            });
        let s = Session::start_noted(
            session_info(process, true),
            &opts,
            Arc::clone(&net.ids),
            spec.note.as_ref(),
        );
        let late = Arc::clone(&helpers.late);
        net.inproc = Some((late, helpers.attach(&s.hub)));

        let (done_tx, done_rx) = mpsc::channel::<()>();
        for (source, pipe) in [
            (
                LogSource::Stdout,
                child
                    .stdout
                    .take()
                    .map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
            ),
            (
                LogSource::Stderr,
                child
                    .stderr
                    .take()
                    .map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
            ),
        ] {
            let Some(pipe) = pipe else { continue };
            let hub = Arc::clone(&s.hub);
            let done = done_tx.clone();
            spawn_named("earwig-pipe", move || {
                logs::run_pipe(hub, pid, source, pipe);
                let _ = done.send(());
            });
        }
        drop(done_tx);

        s.hub.set_launched(pid);
        let hub = Arc::clone(&s.hub);
        spawn_named("earwig-wait", move || {
            let status = loop {
                match hub.try_reap(&mut child) {
                    Ok(Some(st)) => break Some(st),
                    Ok(None) if hub.stopping() => {
                        hub.kill_launched();
                        let _ = child.kill();
                        break child.wait().ok();
                    }
                    Ok(None) => thread::sleep(Duration::from_millis(50)),
                    Err(_) => break None,
                }
            };
            // Let the pipe readers drain what the process wrote last; a
            // grandchild holding the pipes open must not block forever.
            for _ in 0..2 {
                if done_rx.recv_timeout(Duration::from_secs(2)).is_err() {
                    break;
                }
            }
            use std::os::unix::process::ExitStatusExt;
            hub.set_pending_exit(ExitInfo {
                code: status.and_then(|s| s.code()),
                signal: status.and_then(|s| s.signal()),
            });
        });

        s.hub.profile_ctl().node_inspect = opts.profile.node_inspect;
        if opts.profile.malloc_stacks {
            s.hub.profile_ctl().malloc_stacks = true;
            s.hub.notice(
                NoticeLevel::Info,
                "started with MallocStackLogging: allocation sites and leak stacks are recorded (the program runs slower)",
            );
        }
        let profile = opts.profile.clone();
        s.start_network(opts, true, net);
        s.start_profile_options(&profile);
        Ok(s)
    }

    fn start_profile_options(&self, p: &ProfileOptions) {
        if let Some(req) = &p.sample
            && let Err(e) = self.start_profile(req.clone())
        {
            self.hub
                .notice(NoticeLevel::Warn, format!("profiling not started: {e}"));
        }
        if let Some(every) = p.heap_every
            && let Err(e) = self.start_heap_polling(every)
        {
            self.hub
                .notice(NoticeLevel::Warn, format!("heap polling not started: {e}"));
        }
    }

    /// Socket polling, plus packet capture in full mode, plus the proxy's
    /// events when it runs.
    fn start_network(&self, opts: SessionOptions, launched: bool, net: Network) {
        let ranges = Arc::new(AwsRanges::embedded());
        let tracker = Arc::new(Mutex::new(Tracker::new(Some(Arc::clone(&ranges)))));
        let full = self.hub.lock().info.capabilities.mode == Mode::Full;
        let Network {
            ids,
            proxy_addr,
            #[cfg(feature = "proxy")]
            proxy,
            inproc,
        } = net;
        let inproc: Option<Finisher> = inproc.map(|(late, fin)| {
            late.set_tracker(Arc::clone(&tracker));
            fin
        });
        let capture: Option<Finisher> = if opts.capture && opts.connections && full {
            #[cfg(feature = "pcap")]
            {
                capture::start(
                    Arc::clone(&self.hub),
                    Arc::clone(&tracker),
                    ranges,
                    ids,
                    crate::capture::PipelineOptions {
                        reveal: opts.reveal_secrets,
                        // The proxy decodes those connections itself.
                        skip_remote: proxy_addr,
                    },
                )
            }
            #[cfg(not(feature = "pcap"))]
            {
                drop((ranges, ids, proxy_addr));
                None
            }
        } else {
            drop((ranges, ids, proxy_addr));
            None
        };
        #[cfg(feature = "proxy")]
        let proxy: Option<Finisher> =
            proxy.map(|run| proxy::pump(Arc::clone(&self.hub), Some(Arc::clone(&tracker)), run));
        #[cfg(not(feature = "proxy"))]
        let proxy: Option<Finisher> = None;
        // Profiling work started at any time must finish before `exited`.
        let h = Arc::clone(&self.hub);
        let finish: Finisher = Box::new(move || {
            // In-process first: the program wrote its last bytes before
            // it exited.
            if let Some(f) = inproc {
                f();
            }
            // The proxy next: its last flows may name connections
            // capture is about to close.
            if let Some(f) = proxy {
                f();
            }
            if let Some(f) = capture {
                f();
            }
            h.finish_workers(FINISH_PROFILE);
        });
        let hub = Arc::clone(&self.hub);
        spawn_named("earwig-poll", move || {
            conns::run(hub, opts, launched, tracker, Some(finish))
        });
    }

    fn start(info: SessionInfo, opts: &SessionOptions, ids: Arc<AtomicU64>) -> Session {
        Session::start_noted(info, opts, ids, None)
    }

    /// [`Session::start`] with `note` as its first notice, before any
    /// source runs.
    fn start_noted(
        info: SessionInfo,
        opts: &SessionOptions,
        ids: Arc<AtomicU64>,
        note: Option<&(NoticeLevel, String)>,
    ) -> Session {
        let launched = info.launched;
        let watches = info.process.pid != 0;
        // Without packet capture, the app's access-log lines become
        // Traffic rows.
        let captures = cfg!(feature = "pcap")
            && opts.capture
            && opts.connections
            && info.capabilities.mode == Mode::Full;
        let hub = Arc::new(Hub::with_ids(
            info,
            opts.max_connections,
            opts.max_flows,
            opts.max_logs,
            ids,
        ));
        hub.access_rows
            .store(!captures, std::sync::atomic::Ordering::Relaxed);
        hub.reveal
            .store(opts.reveal_secrets, std::sync::atomic::Ordering::Relaxed);
        if let Some((level, text)) = note {
            hub.notice(*level, text.clone());
        }
        if watches {
            ux::start_overview(&hub, opts.include_children, launched);
        }
        if opts.logs {
            let h = Arc::clone(&hub);
            let o = opts.clone();
            spawn_named("earwig-files", move || logs::run_files(h, o, launched));
        }
        Session { hub }
    }

    /// Unique id of this session (also in every envelope).
    pub fn id(&self) -> &str {
        &self.hub.session
    }

    pub fn pid(&self) -> u32 {
        self.hub.pid
    }

    pub fn info(&self) -> SessionInfo {
        self.hub.lock().info.clone()
    }

    pub fn capabilities(&self) -> Capabilities {
        self.hub.lock().info.capabilities.clone()
    }

    /// Events from now on, preceded by the current state: `started`,
    /// notices so far, every stored connection, flow and log line, and `exited`
    /// if the process has already ended. `seq` in the envelopes counts this
    /// receiver's lines from 0 with no gaps.
    ///
    /// The receiver disconnects when the session is dropped.
    pub fn subscribe(&self) -> Receiver<Envelope> {
        self.hub.subscribe()
    }

    /// Connections matching `query`, sorted as it asks.
    pub fn connections(&self, query: &Query<ConnColumn>) -> Vec<Connection> {
        self.hub.lock().connections.query(query, now_ms())
    }

    /// Traffic (flows) matching `query`, sorted as it asks. Empty in
    /// reduced mode.
    pub fn flows(&self, query: &Query<FlowColumn>) -> Vec<Flow> {
        self.hub.lock().flows.query(query, now_ms())
    }

    pub fn flow_count(&self) -> usize {
        self.hub.lock().flows.len()
    }

    pub fn clear_flows(&self) {
        self.hub.lock().flows.clear();
    }

    /// Log lines matching `query`, sorted as it asks.
    pub fn logs(&self, query: &Query<LogColumn>) -> Vec<LogRecord> {
        self.hub.lock().logs.query(query, now_ms())
    }

    pub fn notices(&self) -> Vec<Notice> {
        self.hub.lock().notices.clone()
    }

    pub fn connection_count(&self) -> usize {
        self.hub.lock().connections.len()
    }

    pub fn log_count(&self) -> usize {
        self.hub.lock().logs.len()
    }

    /// Forget stored connections. Open ones reappear on their next change.
    pub fn clear_connections(&self) {
        self.hub.lock().connections.clear();
    }

    pub fn clear_logs(&self) {
        self.hub.lock().logs.clear();
    }

    /// How the process ended, once it has.
    pub fn exit_info(&self) -> Option<ExitInfo> {
        self.hub.lock().exited.clone()
    }

    /// The HTTPS proxy's last status, for sessions started with one.
    pub fn proxy_status(&self) -> Option<ProxyStatus> {
        self.hub.lock().proxy.clone()
    }

    /// Where the session's HTTPS proxy listens (on 127.0.0.1), while it
    /// runs.
    pub fn proxy_addr(&self) -> Option<SocketAddr> {
        let g = self.hub.lock();
        let p = g.proxy.as_ref().filter(|p| p.running)?;
        p.address.as_deref()?.parse().ok()
    }

    /// Run only the HTTPS proxy, for programs started elsewhere with its
    /// variables ([`crate::proxy::env_vars`], or `earwig proxy`). The
    /// session watches no process (pid 0): its flows are everything sent
    /// through the proxy, each labelled with the client process
    /// ([`Flow::pid`], [`Flow::process`]) when a socket lookup finds it.
    /// It runs until stopped; then it emits `exited` (no code or signal).
    #[cfg(feature = "proxy")]
    pub fn proxy(opts: ProxyOptions, reveal_secrets: bool) -> Result<Session> {
        Session::proxy_only(&opts, reveal_secrets, "earwig proxy")
    }

    #[cfg(feature = "proxy")]
    fn proxy_only(opts: &ProxyOptions, reveal_secrets: bool, name: &str) -> Result<Session> {
        let ids = Arc::new(AtomicU64::new(1));
        let run = proxy::Running::start(opts, reveal_secrets, Arc::clone(&ids), true)?;
        let info = session_info(
            ProcessInfo {
                pid: 0,
                name: name.into(),
                command: format!("{name} on {}", run.addr()),
                path: None,
            },
            false,
        );
        let s = Session::start(
            info,
            &SessionOptions {
                logs: false,
                ..SessionOptions::default()
            },
            ids,
        );
        let finish = proxy::pump(Arc::clone(&s.hub), None, run);
        // Runs until the session stops; the finisher joins the proxy.
        let hub = Arc::clone(&s.hub);
        spawn_named("earwig-proxy-wait", move || {
            while !hub.stopping() {
                // Nobody may look at this proxy for days: let go of what
                // a day has not touched.
                hub.sweep(now_ms());
                thread::sleep(Duration::from_millis(100));
            }
            finish();
            hub.emit(Event::Exited(ExitInfo {
                code: None,
                signal: None,
            }));
        });
        Ok(s)
    }

    /// Run the **shared** HTTPS proxy: [`Session::proxy`], plus the state
    /// file that shells set up with `earwig shell-init` follow (see
    /// [`crate::proxy::shared`]). Only one runs per state directory: when
    /// another process (or another session here) runs it, this fails with
    /// [`Error::SharedProxyRunning`]. Stopping or dropping the session
    /// removes the state file before `stop` returns, so shells let go at
    /// their next prompt; if this process dies instead, readers see the
    /// file as stale.
    #[cfg(feature = "proxy")]
    pub fn shared_proxy(opts: SharedProxyOptions) -> Result<Session> {
        use crate::proxy::shared::{
            OwnerLock, SharedProxyState, path_is_safe, remove_state_if, shared_status, state_dir,
            write_state_file,
        };
        let dir = opts.state_dir.clone().unwrap_or_else(state_dir);
        let lock = OwnerLock::acquire_soon(&dir, Duration::from_secs(2))
            .map_err(|e| Error::Proxy(format!("cannot use {}: {e}", dir.display())))?;
        let Some(lock) = lock else {
            return Err(Error::SharedProxyRunning(
                shared_status(&dir).running().cloned().map(Box::new),
            ));
        };
        let name = if opts.owner.is_empty() {
            "HTTPS proxy for shells".to_string()
        } else {
            format!("HTTPS proxy for shells ({})", opts.owner)
        };
        let s = Session::proxy_only(&opts.proxy, opts.reveal_secrets, &name)?;
        let (Some(addr), Some(st)) = (s.proxy_addr(), s.proxy_status()) else {
            return Err(Error::Proxy("the proxy did not start".into()));
        };
        let ca_cert = PathBuf::from(st.ca_cert.unwrap_or_default());
        let ca_bundle = PathBuf::from(st.ca_bundle.unwrap_or_default());
        if !path_is_safe(&ca_cert) || !path_is_safe(&ca_bundle) {
            return Err(Error::Proxy(format!(
                "the CA directory {} has characters the shell integration refuses; \
                 choose another with EARWIG_CA_DIR (letters, digits, space and ._/+@,:%=- only)",
                ca_cert.parent().unwrap_or(&ca_cert).display()
            )));
        }
        let state = SharedProxyState::new(addr, std::process::id(), ca_cert, ca_bundle, opts.owner);
        // A stale request (from before this proxy) names another start
        // time and is ignored; clear it anyway, before the state file
        // says this proxy runs: once it does, a request may name it, and
        // clearing after would lose that request.
        crate::proxy::shared::clear_stop_request(&dir);
        write_state_file(&dir, &state).map_err(|e| {
            Error::Proxy(format!(
                "cannot write the state file in {}: {e}",
                dir.display()
            ))
        })?;
        s.hub.lock().shared = Some(state.clone());
        // `earwig proxy off` (or another window) asks by file: stop when
        // a request names this proxy.
        {
            let hub = Arc::clone(&s.hub);
            let (dir, state) = (dir.clone(), state.clone());
            spawn_named("earwig-proxy-stop-request", move || {
                while !hub.stopping() {
                    if crate::proxy::shared::stop_requested(&dir, &state) {
                        hub.stop();
                        break;
                    }
                    thread::sleep(Duration::from_millis(200));
                }
            });
        }
        s.hub.on_stop(Box::new(move || {
            // The request first: `stop` (and `earwig proxy off`) report
            // the proxy stopped as soon as the state file goes, so by
            // then no request of this proxy may be left behind. The lock
            // goes last, so no new owner can write its state file before
            // this one's is removed (a start that comes in between waits
            // for it: see `OwnerLock::acquire_soon`).
            crate::proxy::shared::clear_stop_request(&dir);
            remove_state_if(&dir, &state);
            drop(lock);
        }));
        Ok(s)
    }

    /// For a session from `Session::shared_proxy`: the state file it
    /// wrote (removed when the session stops).
    pub fn shared_proxy_state(&self) -> Option<crate::proxy::shared::SharedProxyState> {
        self.hub.lock().shared.clone()
    }

    /// True until the process exits or the session is stopped.
    pub fn is_running(&self) -> bool {
        !self.hub.stopping() && !self.hub.exited()
    }

    /// Stop watching. Kills a launched process and any running helper
    /// tool, and ends what it started that outlived a signal passed on
    /// with [`Session::signal_launched`]. Idempotent; also done on drop.
    pub fn stop(&self) {
        self.hub.stop();
    }

    /// Pass signal `sig` (`libc::SIGTERM`, ...) on to the program this
    /// session launched, as `earwig run` does with a Ctrl-C or a `kill`.
    /// Its descendants are remembered first, so [`Session::stop`] can end
    /// the ones that outlive it (a shell that dies of a SIGTERM leaves its
    /// children running). `0` sends nothing and only remembers them (for
    /// a Ctrl-C the terminal already sent to the whole process group).
    /// Returns `false` when there is no launched process, or it has
    /// already been reaped.
    pub fn signal_launched(&self, sig: i32) -> bool {
        self.hub.signal_launched(sig)
    }

    // ---- Profiling -------------------------------------------------------

    fn unavailable(e: String) -> Error {
        Error::Unavailable(e)
    }

    /// Start profiling: one window of `req.duration` (or windows until
    /// [`Session::stop_profile`] with `req.repeat`). Each window is
    /// emitted as [`Event::ProfileSample`]. Replaces profiling already
    /// running. Sampled, not traced; see [`crate::profile`].
    pub fn start_profile(&self, req: ProfileRequest) -> Result<()> {
        profile::start_sampling(&self.hub, req).map_err(Self::unavailable)
    }

    /// Stop profiling; a window in progress is dropped.
    pub fn stop_profile(&self) {
        profile::stop_sampling(&self.hub);
    }

    /// Take heap snapshots every `every` (at least 1 s; each pauses the
    /// target briefly), emitted as [`Event::HeapSnapshot`]. With
    /// MallocStackLogging, allocation sites refresh on each poll too.
    pub fn start_heap_polling(&self, every: Duration) -> Result<()> {
        profile::start_heap(&self.hub, every).map_err(Self::unavailable)
    }

    pub fn stop_heap_polling(&self) {
        profile::stop_heap(&self.hub);
    }

    /// One heap snapshot, now (emitted when ready).
    pub fn snapshot_heap(&self) -> Result<()> {
        profile::snapshot_heap(&self.hub).map_err(Self::unavailable)
    }

    /// Run `leaks` once; the result is emitted as [`Event::Leaks`].
    pub fn check_leaks(&self) -> Result<()> {
        profile::check_leaks(&self.hub).map_err(Self::unavailable)
    }

    /// Collect allocation sites of live memory once ([`Event::AllocSites`]).
    /// Needs MallocStackLogging (launch with
    /// [`ProfileOptions::malloc_stacks`]); otherwise a notice says so.
    pub fn collect_alloc_sites(&self) -> Result<()> {
        profile::collect_alloc_sites(&self.hub).map_err(Self::unavailable)
    }

    pub fn profile_status(&self) -> ProfileStatus {
        let c = self.hub.profile_ctl();
        ProfileStatus {
            sampling: c.sampler.is_some(),
            heap_polling: c.heap.is_some(),
            leak_check: c.leaks_running,
            alloc_sites: c.alloc_running,
            malloc_stacks: c.malloc_stacks,
            node_inspect: c.node_inspect,
        }
    }

    /// Profiling windows so far, oldest first (the last 50).
    pub fn profiles(&self) -> Vec<ProfileSample> {
        self.hub.lock().profiles.clone()
    }

    pub fn latest_profile(&self) -> Option<ProfileSample> {
        self.hub.lock().profiles.last().cloned()
    }

    /// Functions of the latest profile matching `query`, sorted as it asks.
    pub fn functions(&self, query: &Query<FuncColumn>) -> Vec<FunctionTime> {
        let Some(p) = self.latest_profile() else {
            return Vec::new();
        };
        let mut t = TableData::new(p.functions.len().max(1));
        for f in p.functions {
            t.upsert(f);
        }
        t.query(query, now_ms())
    }

    /// Heap snapshots so far, oldest first.
    pub fn heap_snapshots(&self) -> Vec<HeapSnapshot> {
        self.hub.lock().heap.clone()
    }

    /// How the heap changed over the snapshots so far.
    pub fn heap_growth(&self) -> HeapGrowth {
        heap_growth(&self.hub.lock().heap)
    }

    /// The last leak check.
    pub fn leaks(&self) -> Option<LeakReport> {
        self.hub.lock().leaks.clone()
    }

    /// The last allocation sites.
    pub fn alloc_sites(&self) -> Option<AllocSites> {
        self.hub.lock().alloc_sites.clone()
    }

    // ---- Export ----------------------------------------------------------

    /// Everything stored about this session, for one JSON file.
    pub fn export(&self) -> SessionExport {
        let g = self.hub.lock();
        SessionExport {
            format: EXPORT_FORMAT.to_string(),
            schema: SCHEMA_VERSION,
            exported_ms: now_ms(),
            info: g.info.clone(),
            connections: g.connections.rows().to_vec(),
            flows: g.flows.rows().to_vec(),
            logs: g.logs.rows().to_vec(),
            notices: g.notices.clone(),
            profiles: g.profiles.clone(),
            heap: g.heap.clone(),
            leaks: g.leaks.clone(),
            alloc_sites: g.alloc_sites.clone(),
            // A reopened export keeps its own ending: the `exited` event
            // it replays for a process that was still running is not one.
            exit: match &g.recorded {
                Some(r) => r.exit.clone(),
                None => g.exited.clone(),
            },
            proxy: g.proxy.clone(),
            overview: g.overview.clone().map(|mut o| {
                o.resources = g.resources.last().cloned().or(o.resources);
                o
            }),
            tap: g.tap.clone(),
            resources: g.resources.clone(),
            in_process: g.in_process.clone(),
        }
    }

    /// For a session reopened from an export ([`Session::open_export`],
    /// [`Session::load`]): when it was exported and how the process had
    /// ended by then. `None` for live sessions.
    pub fn recorded(&self) -> Option<Recorded> {
        self.hub.lock().recorded.clone()
    }

    /// Remove these flows (the user's `dd` in the window): they leave the
    /// session's store (an export no longer has them) and a later update
    /// of one is dropped. Returns how many were held.
    pub fn forget_flows(&self, ids: &[u64]) -> usize {
        let mut g = self.hub.lock();
        let set: std::collections::HashSet<u64> = ids.iter().copied().collect();
        for id in ids {
            g.forgotten.insert(*id);
        }
        g.forgot_ms = now_ms().max(1);
        g.flows.remove(&set)
    }

    /// Remove every flow held (`dD`), as [`Session::forget_flows`].
    pub fn forget_all_flows(&self) -> usize {
        let mut g = self.hub.lock();
        let ids: Vec<u64> = g.flows.rows().iter().map(|f| f.id).collect();
        for id in &ids {
            g.forgotten.insert(*id);
        }
        g.forgot_ms = now_ms().max(1);
        let n = g.flows.len();
        g.flows.clear();
        n
    }

    /// Write [`Session::export`] to `path`.
    pub fn export_to(&self, path: impl AsRef<std::path::Path>) -> Result<()> {
        self.export().save(path)
    }

    /// Reopen an export: a session that runs nothing, whose queries and
    /// [`Session::subscribe`] give the exported data. Profiling and other
    /// live actions return [`Error::Unavailable`]. Subscribers get an
    /// `exited` event last, also when the process was still running at
    /// export time (then with neither code nor signal);
    /// [`Session::recorded`] tells the two apart.
    pub fn open_export(export: SessionExport) -> Session {
        let opts = SessionOptions::default();
        let hub = Arc::new(Hub::new(
            export.info.clone(),
            opts.max_connections.max(export.connections.len()),
            opts.max_flows.max(export.flows.len()),
            opts.max_logs.max(export.logs.len()),
        ));
        // Stop first: nothing runs, live actions are refused.
        hub.stop();
        {
            let mut g = hub.lock();
            g.recorded = Some(Recorded {
                exported_ms: export.exported_ms,
                exit: export.exit.clone(),
            });
            g.resources = export.resources.clone();
        }
        let mut events = export.events();
        if export.exit.is_none() {
            events.push(Event::Exited(ExitInfo {
                code: None,
                signal: None,
            }));
        }
        for e in events {
            hub.emit(e);
        }
        Session { hub }
    }

    /// Load an export file and reopen it ([`Session::open_export`]).
    pub fn load(path: impl AsRef<std::path::Path>) -> Result<Session> {
        Ok(Session::open_export(SessionExport::load(path)?))
    }
}

/// Where a reopened session's data came from (see [`Session::recorded`]).
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Recorded {
    /// When the export was written.
    pub exported_ms: Millis,
    /// How the process had ended when it was exported; `None` when it was
    /// still running then.
    pub exit: Option<ExitInfo>,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.hub.stop();
    }
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;
    use crate::event::Event;
    use crate::model::Level;
    use std::time::Instant;

    fn collect_until(
        rx: &Receiver<Envelope>,
        timeout: Duration,
        mut done: impl FnMut(&[Envelope]) -> bool,
    ) -> Vec<Envelope> {
        let deadline = Instant::now() + timeout;
        let mut got = Vec::new();
        while Instant::now() < deadline && !done(&got) {
            if let Ok(e) = rx.recv_timeout(Duration::from_millis(100)) {
                got.push(e);
            }
        }
        got
    }

    #[test]
    fn launch_captures_output_as_parsed_logs() {
        let opts = SessionOptions {
            connections: false,
            ..Default::default()
        };
        let s = Session::launch_with(
            &[
                "/bin/sh",
                "-c",
                r#"echo 'INFO starting up'; echo '{"level":"error","msg":"bad thing"}' >&2; echo plain; exit 3"#,
            ],
            opts,
        )
        .unwrap();
        let rx = s.subscribe();
        let got = collect_until(&rx, Duration::from_secs(10), |g| {
            g.iter().any(|e| matches!(e.event, Event::Exited(_)))
        });
        assert!(matches!(got[0].event, Event::Started(_)));
        for (i, e) in got.iter().enumerate() {
            assert_eq!(e.seq, i as u64);
            assert_eq!(e.schema, crate::SCHEMA_VERSION);
        }
        let logs: Vec<&LogRecord> = got
            .iter()
            .filter_map(|e| match &e.event {
                Event::Log(l) => Some(l),
                _ => None,
            })
            .collect();
        assert_eq!(logs.len(), 3, "{logs:#?}");
        let info = logs.iter().find(|l| l.message == "starting up").unwrap();
        assert_eq!(
            (info.level, &info.source),
            (Level::Info, &LogSource::Stdout)
        );
        let err = logs.iter().find(|l| l.message == "bad thing").unwrap();
        assert_eq!((err.level, &err.source), (Level::Error, &LogSource::Stderr));
        assert!(
            logs.iter()
                .any(|l| l.message == "plain" && l.level == Level::Unknown)
        );
        let exit = got
            .iter()
            .find_map(|e| match &e.event {
                Event::Exited(x) => Some(x.clone()),
                _ => None,
            })
            .unwrap();
        assert_eq!(exit.code, Some(3));
        assert!(!s.is_running());
        // Query API sees the same rows, sorted.
        let q = Query::default().sorted(LogColumn::Level, crate::table::SortDir::Desc);
        assert_eq!(s.logs(&q)[0].message, "bad thing");
    }

    #[test]
    fn attach_sees_connections_and_log_file() {
        use std::io::Write;
        use std::net::{TcpListener, TcpStream};

        // This test process is the watched process.
        let dir = std::env::temp_dir().join(format!("earwig-sess-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log_path = dir.join("app.log");
        let mut log = std::fs::File::create(&log_path).unwrap();
        writeln!(log, "INFO before attach").unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();

        let opts = SessionOptions {
            poll_interval: Duration::from_millis(200),
            unified_log: UnifiedLog::Never,
            ..Default::default()
        };
        let s = Session::attach_with(std::process::id(), opts).unwrap();
        let rx = s.subscribe();
        let _client = TcpStream::connect(addr).unwrap();
        let (_server, _) = listener.accept().unwrap();
        writeln!(log, "{{\"level\":\"warn\",\"msg\":\"after attach\"}}").unwrap();
        log.flush().unwrap();

        let got = collect_until(&rx, Duration::from_secs(15), |g| {
            let conns = g
                .iter()
                .filter(|e| matches!(&e.event, Event::Connection(c) if c.remote == addr || c.local == addr))
                .count();
            let after = g
                .iter()
                .any(|e| matches!(&e.event, Event::Log(l) if l.message == "after attach"));
            conns >= 2 && after
        });
        let conns: Vec<&Connection> = got
            .iter()
            .filter_map(|e| match &e.event {
                Event::Connection(c) => Some(c),
                _ => None,
            })
            .collect();
        // The first row of the outbound side, whichever path made it:
        // polling, or (with packet capture) the lookup capture makes when
        // it sees the connection open before any poll has. Both name a
        // loopback peer at once, without a lookup (`dns::local_name`).
        let out = conns
            .iter()
            .find(|c| c.remote == addr)
            .expect("outbound side");
        assert_eq!(out.direction, crate::model::Direction::Outbound);
        assert_eq!(out.host.as_deref(), Some("localhost"));
        let inb = conns
            .iter()
            .find(|c| c.local == addr)
            .expect("inbound side");
        assert_eq!(inb.direction, crate::model::Direction::Inbound);
        let warn = got
            .iter()
            .find_map(|e| match &e.event {
                Event::Log(l) if l.message == "after attach" => Some(l.clone()),
                _ => None,
            })
            .unwrap();
        assert_eq!(warn.level, Level::Warn);
        assert!(matches!(warn.source, LogSource::File { .. }));
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn attach_to_missing_pid_fails() {
        assert!(matches!(
            Session::attach(999_999),
            Err(Error::NoSuchProcess(999_999))
        ));
    }
}
