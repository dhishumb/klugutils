//! Session parts for the Overview tab, the unified-log toggle, the inbound
//! tap and "restart under earwig".

use std::ffi::OsString;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use super::hub::Hub;
use super::{Session, SessionOptions, spawn_named};
use crate::error::{Error, Result};
use crate::event::{Event, NoticeLevel, TapStatus};
use crate::inspect::Inspector;
use crate::model::{Connection, Flow, Millis};
use crate::overview::{EnvVar, ProcessOverview, ResourceSample, env_vars};
use crate::platform;
use crate::restart::{RestartOptions, RestartPlan, plan_from};
use crate::tap::{Tap, TapConfig, TapSink};

/// How often resource figures are read.
const SAMPLE_EVERY: Duration = Duration::from_secs(1);
/// How often the rest of the overview is read.
const DETAILS_EVERY: Duration = Duration::from_secs(3);
/// An unchanged overview is still sent this often (fresh resources).
const RESEND_EVERY: Duration = Duration::from_secs(10);

/// A program to start, with what `Command::new(program).args(args)`
/// cannot say.
#[derive(Clone, Debug, Default)]
pub(crate) struct LaunchSpec {
    pub program: OsString,
    pub args: Vec<OsString>,
    /// `argv[0]` when it differs from `program` (`.venv/bin/python3`).
    pub arg0: Option<OsString>,
    pub cwd: Option<PathBuf>,
    /// Replace the environment with exactly this.
    pub env: Option<Vec<(String, String)>>,
    /// The command line, for display.
    pub display: String,
    /// The session's first notice (where it started, which environment).
    pub note: Option<(NoticeLevel, String)>,
}

impl LaunchSpec {
    pub(crate) fn apply(&self, cmd: &mut Command) {
        use std::os::unix::process::CommandExt;
        if let Some(a0) = &self.arg0 {
            cmd.arg0(a0);
        }
        if let Some(d) = &self.cwd {
            cmd.current_dir(d);
        }
        if let Some(env) = &self.env {
            cmd.env_clear();
            cmd.envs(env.iter().map(|(k, v)| (k, v)));
        }
    }
}

/// Is the overview the same apart from its timestamp and resources?
fn same_details(a: &ProcessOverview, b: &ProcessOverview) -> bool {
    let strip = |o: &ProcessOverview| {
        let mut o = o.clone();
        o.ts_ms = 0;
        o.resources = None;
        o.resources_note = None;
        o
    };
    strip(a) == strip(b)
}

/// How long a launched session waits for its app to listen before the
/// first overview describes the launcher itself.
const APP_WAIT: Duration = Duration::from_secs(6);

/// The most processes of a launched program's tree kept
/// ([`Hub::tree`]): a program that starts more is still followed, its
/// later processes are found by their ancestry instead.
pub(crate) const MAX_TREE: usize = 512;

/// A launched program's processes: `root` first, then its descendants
/// (nearest first), at most [`MAX_TREE`].
fn launched_tree(root: u32) -> Vec<u32> {
    let mut pids = vec![root];
    pids.extend(platform::descendants(root));
    pids.truncate(MAX_TREE);
    pids
}

/// The process a launched session is about: the first of `tree` (root
/// first, then its descendants, nearest first) that listens on a TCP
/// port, so `earwig run -- uv run server.py` describes the Python
/// server, not `uv`. `None` when nothing in the tree listens.
///
/// A Node inspector's port does not count (`inspector_ports`, read only
/// when more than one process of the tree listens): with the inspector
/// on, `npm run start` listens itself (its inspector), and the app is
/// the server under it (found by `earwig drive`'s journey with real
/// `npm`).
fn listening_in(tree: &[u32], inspector_ports: impl FnOnce() -> Vec<u16>) -> Option<u32> {
    let sockets: Vec<_> = platform::listen_sockets()
        .unwrap_or_default()
        .into_iter()
        .filter(|s| tree.contains(&s.pid))
        .collect();
    let mut pids: Vec<u32> = sockets.iter().map(|s| s.pid).collect();
    pids.sort_unstable();
    pids.dedup();
    let counted: Vec<u32> = if pids.len() > 1 {
        let skip = inspector_ports();
        sockets
            .iter()
            .filter(|s| !skip.contains(&s.port))
            .map(|s| s.pid)
            .collect()
    } else {
        pids
    };
    tree.iter()
        .copied()
        .find(|p| counted.contains(p))
        .or_else(|| {
            tree.iter()
                .copied()
                .find(|p| sockets.iter().any(|s| s.pid == *p))
        })
}

/// Is `pid` a descendant of `root` (its parent, or its parent's parent,
/// ...)? Read now, at most 32 generations up.
fn descends_from(pid: u32, root: u32) -> bool {
    let mut cur = pid;
    for _ in 0..32 {
        let Some(st) = platform::proc_status(cur) else {
            return false;
        };
        if st.ppid == root {
            return true;
        }
        if st.ppid <= 1 || st.ppid == cur {
            return false;
        }
        cur = st.ppid;
    }
    false
}

/// The overview thread: resources every second, the rest every few
/// seconds; an `overview` event when something but the resources changed
/// (and every [`RESEND_EVERY`]).
///
/// For a launched program the overview follows the **app**: the process
/// in its tree that listens ([`listening_in`]), so a launcher (`uv
/// run`, `npm start`, a shell) is named and typed after the server it
/// starts. The first overview waits up to [`APP_WAIT`] for it; when
/// nothing listens by then, it describes the launched process.
pub(super) fn start_overview(hub: &Arc<Hub>, include_children: bool, launched: bool) {
    let hub = Arc::clone(hub);
    spawn_named("earwig-overview", move || {
        let started = Instant::now();
        let mut app = hub.pid;
        let mut ins = Inspector::new(app);
        let mut last_details: Option<Instant> = None;
        let mut last_sent: Option<(Instant, ProcessOverview)> = None;
        loop {
            if hub.stopping() || hub.exited() || !platform::is_alive(hub.pid) {
                // Its processes are let go with it.
                hub.tree.lock().unwrap_or_else(|e| e.into_inner()).clear();
                hub.app_pid.store(0, Ordering::Relaxed);
                break;
            }
            let details_due = last_details.is_none_or(|t| t.elapsed() >= DETAILS_EVERY);
            let mut ready = true;
            if launched && details_due {
                let tree = launched_tree(hub.pid);
                let found = listening_in(&tree, || super::profile::inspector_ports(&hub));
                *hub.tree.lock().unwrap_or_else(|e| e.into_inner()) = tree;
                match found {
                    Some(p) if p != app && platform::is_alive(p) => {
                        app = p;
                        ins = Inspector::new(app);
                        hub.app_pid.store(p, Ordering::Relaxed);
                    }
                    Some(_) => {}
                    None => {
                        // Not listening (yet): keep the current one, but
                        // give a launcher time before the first overview.
                        if app != hub.pid && !platform::is_alive(app) {
                            app = hub.pid;
                            ins = Inspector::new(app);
                            hub.app_pid.store(0, Ordering::Relaxed);
                        }
                        ready = last_sent.is_some() || started.elapsed() >= APP_WAIT;
                    }
                }
            }
            if let Some(r) = ins.sample() {
                hub.push_resources(r);
            }
            if details_due && ready {
                last_details = Some(Instant::now());
                let conns: Vec<Connection> = hub.lock().connections.rows().to_vec();
                if let Some(o) = ins.overview(include_children, Some(&conns)) {
                    let send = match &last_sent {
                        None => true,
                        Some((t, prev)) => !same_details(prev, &o) || t.elapsed() >= RESEND_EVERY,
                    };
                    if send && !hub.stopping() && !hub.exited() {
                        last_sent = Some((Instant::now(), o.clone()));
                        hub.emit(Event::Overview(Box::new(o)));
                    }
                }
            }
            // Sleep in small steps so stopping is quick; a launched
            // program's app is looked for more often until it is found.
            let step = if launched && last_sent.is_none() {
                Duration::from_millis(300)
            } else {
                SAMPLE_EVERY
            };
            let until = Instant::now() + step;
            while Instant::now() < until && !hub.stopping() {
                std::thread::sleep(Duration::from_millis(100));
            }
            if launched && last_sent.is_none() {
                last_details = None;
            }
        }
    });
}

/// Feeds the tap's flows and status into the session.
struct HubTap {
    hub: Arc<Hub>,
}

impl TapSink for HubTap {
    fn next_id(&self) -> u64 {
        self.hub.flow_id()
    }

    fn flow(&self, f: Flow) {
        if !self.hub.stopping() {
            self.hub.emit(Event::Flow(Box::new(f)));
        }
    }

    fn status(&self, s: TapStatus) {
        self.hub.emit(Event::Tap(s));
    }

    fn upstream_client(&self, addr: SocketAddr) {
        let mut set = self
            .hub
            .tap_clients
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        set.insert(addr, (), crate::model::now_ms());
    }
}

/// Is something accepting connections on `addr`?
fn reachable(addr: SocketAddr) -> bool {
    std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(300)).is_ok()
}

impl Session {
    // ---- Overview ----------------------------------------------------------

    /// The latest overview of the process (with the latest resource
    /// figures), once the first has been read (within a second or so of
    /// starting). For recorded sessions, the one exported.
    pub fn overview(&self) -> Option<ProcessOverview> {
        let g = self.hub.lock();
        let mut o = g.overview.clone()?;
        if let Some(r) = g.resources.last() {
            o.resources = Some(r.clone());
        }
        Some(o)
    }

    /// Resource samples, oldest first (about one a second, the last two
    /// minutes), for charts.
    pub fn resource_history(&self) -> Vec<ResourceSample> {
        self.hub.lock().resources.clone()
    }

    /// Resource readings taken from `from_ms` to `to_ms`, oldest first:
    /// about one a second of the process the Overview describes (each
    /// says its `pid`), kept for an hour, so a call's Profile pane can
    /// say what the process's memory and CPU were around it.
    pub fn resources_between(&self, from_ms: Millis, to_ms: Millis) -> Vec<ResourceSample> {
        self.hub.resources_between(from_ms, to_ms)
    }

    /// Names of locals (or closure variables) earwig's Python agent reads
    /// when a function is newly called during a profile window, to name
    /// a call's steps (`node_id`): strings and integers only, cut at 80
    /// characters, never a name that looks like a secret. Empty: none is
    /// read (the default).
    pub fn set_step_labels(&self, names: &[String]) {
        let names: Vec<String> = names
            .iter()
            .filter(|n| crate::profile::python::label_name_ok(n))
            .take(crate::config::MAX_STEP_LABELS)
            .cloned()
            .collect();
        self.hub.lock().step_labels = names;
    }

    /// Step functions earwig's Python agent times exactly from their very
    /// first call while profiling (Python 3.12+): qualified names with
    /// `*` (`call_node.<locals>.run`), or `module:qualname`. Without them
    /// a function is timed exactly once samples have seen it carry a step
    /// label. Empty: none (the default).
    pub fn set_step_functions(&self, patterns: &[String]) {
        let patterns: Vec<String> = patterns
            .iter()
            .filter(|p| crate::config::step_function_ok(p))
            .take(crate::config::MAX_STEP_FUNCTIONS)
            .cloned()
            .collect();
        self.hub.lock().step_functions = patterns;
    }

    /// The environment the process started with. `values: false` gives
    /// names only. Values of secret-looking variables (tokens, keys,
    /// passwords, URLs with passwords) are redacted unless the session
    /// reveals secrets ([`SessionOptions::reveal_secrets`]). Read on
    /// request, never stored in events or exports.
    pub fn environment(&self, values: bool) -> Result<Vec<EnvVar>> {
        self.not_demo()?;
        if self.hub.lock().recorded.is_some() {
            return Err(Error::Unavailable(
                "a recorded session has no environment (only the names are exported)".into(),
            ));
        }
        let args = platform::proc_args_full(self.hub.pid).map_err(Error::Unavailable)?;
        Ok(env_vars(
            &args.env,
            values,
            self.hub.reveal.load(Ordering::Relaxed),
        ))
    }

    // ---- Which processes are the session's ----------------------------------

    /// The process the session is about. For a program earwig started
    /// through a launcher (`uv run server.py`, `npm start`, `sh -c`), the
    /// process in its tree that listens (the server), once one does; else
    /// the watched process ([`Session::pid`]).
    pub fn app_pid(&self) -> u32 {
        match self.hub.app_pid.load(Ordering::Relaxed) {
            0 => self.hub.pid,
            p => p,
        }
    }

    /// The processes this session shows, as last read (no process is
    /// asked now): for a running program earwig started, its process,
    /// its descendants (read every few seconds) and the processes earwig's
    /// helpers inside it report from; for a process earwig attached to,
    /// that process. Empty once it ended, and for recordings and the
    /// proxy-only session.
    pub fn member_pids(&self) -> Vec<u32> {
        let pid = self.hub.pid;
        if pid == 0 || !self.is_running() || self.hub.demo.load(Ordering::Relaxed) {
            return Vec::new();
        }
        let g = self.hub.lock();
        if g.recorded.is_some() {
            return Vec::new();
        }
        if !g.info.launched {
            return vec![pid];
        }
        let mut out = self
            .hub
            .tree
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if !out.contains(&pid) {
            out.insert(0, pid);
        }
        if let Some(s) = &g.in_process {
            for p in s.python.pids.iter().chain(&s.traffic.pids) {
                if !out.contains(p) {
                    out.push(*p);
                }
            }
        }
        out
    }

    /// Does `pid` belong to this running session? The watched process
    /// itself; for a program earwig started, also any process descended
    /// from it (`uv run` → Python, `npm start` → node, read now) and any
    /// process earwig's helpers inside the program report from (a server
    /// that left its parent), when it started after the program did. A
    /// window shows such a process in this session rather than attaching
    /// to it again: earwig started it, so it already reads its output,
    /// its requests and its Python functions here.
    pub fn owns(&self, pid: u32) -> bool {
        let root = self.hub.pid;
        if pid == 0 || root == 0 || !self.is_running() || self.hub.demo.load(Ordering::Relaxed) {
            return false;
        }
        if pid == root {
            return true;
        }
        let helpers: Vec<u32> = {
            let g = self.hub.lock();
            if !g.info.launched || g.recorded.is_some() {
                return false;
            }
            g.in_process
                .as_ref()
                .map(|s| {
                    s.python
                        .pids
                        .iter()
                        .chain(&s.traffic.pids)
                        .copied()
                        .collect()
                })
                .unwrap_or_default()
        };
        if self
            .hub
            .tree
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&pid)
            && platform::is_alive(pid)
        {
            return true;
        }
        if descends_from(pid, root) {
            return true;
        }
        // A helper's process that is no longer under the program (it
        // daemonized): the same pid, started after the program did (not
        // a later process that reused the number).
        helpers.contains(&pid)
            && match (platform::proc_status(pid), platform::proc_status(root)) {
                (Some(p), Some(r)) => p.started_ms >= r.started_ms,
                _ => false,
            }
    }

    // ---- Unified log -------------------------------------------------------

    /// Follow the macOS unified log for the process (`log stream
    /// --process`): what it sends to os_log, not its stdout. A secondary
    /// source; started automatically only when the process's output goes
    /// nowhere earwig could otherwise see.
    pub fn start_unified_log(&self) -> Result<()> {
        self.not_demo()?;
        if !self.is_running() {
            return Err(Error::Unavailable("the session is not running".into()));
        }
        if !super::logs::HAS_UNIFIED_LOG {
            return Err(Error::Unavailable(super::logs::NO_UNIFIED_LOG.into()));
        }
        super::logs::start_oslog(&self.hub);
        Ok(())
    }

    pub fn stop_unified_log(&self) {
        if self
            .hub
            .oslog
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
        {
            self.hub.stop_oslog();
            self.hub
                .notice(NoticeLevel::Info, "stopped following the macOS unified log");
        }
    }

    /// The unified log is being followed.
    pub fn unified_log_running(&self) -> bool {
        self.hub
            .oslog
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    // ---- Inbound tap -------------------------------------------------------

    /// The app's listening ports (the watched process and its children).
    pub fn listening_ports(&self) -> Vec<u16> {
        let mut pids = vec![self.hub.pid];
        pids.extend(platform::descendants(self.hub.pid));
        let mut ports: Vec<u16> = platform::listen_sockets()
            .unwrap_or_default()
            .into_iter()
            .filter(|s| pids.contains(&s.pid))
            .map(|s| s.port)
            .collect();
        ports.sort_unstable();
        ports.dedup();
        ports
    }

    /// Start the inbound tap: listen on `127.0.0.1:listen_port` (`None`
    /// or 0: a free port) and relay to the app's `upstream_port` (`None`:
    /// its lowest listening port), decoding every request in full. Only
    /// requests sent to the tap's address are seen. No privileges; the
    /// relay stops with the session or [`Session::stop_tap`].
    pub fn start_tap(
        &self,
        listen_port: Option<u16>,
        upstream_port: Option<u16>,
    ) -> Result<TapStatus> {
        self.not_demo()?;
        if !self.is_running() || self.hub.pid == 0 {
            return Err(Error::Unavailable("the session is not running".into()));
        }
        let ports = self.listening_ports();
        let port = match upstream_port {
            Some(p) => p,
            None => *ports.first().ok_or_else(|| {
                Error::Unavailable(
                    "the app is not listening on any TCP port, so there is nothing to tap".into(),
                )
            })?,
        };
        let v4 = SocketAddr::from(([127, 0, 0, 1], port));
        let v6 = SocketAddr::from((std::net::Ipv6Addr::LOCALHOST, port));
        let upstream = if reachable(v4) {
            v4
        } else if reachable(v6) {
            v6
        } else {
            return Err(Error::Unavailable(format!(
                "nothing accepts connections on 127.0.0.1:{port} or [::1]:{port}"
            )));
        };
        self.stop_tap();
        let sink: Arc<dyn TapSink> = Arc::new(HubTap {
            hub: Arc::clone(&self.hub),
        });
        let tap = Tap::start(
            TapConfig {
                listen_port: listen_port.unwrap_or(0),
                upstream,
                pid: Some(self.hub.pid),
                reveal: self.hub.reveal.load(Ordering::Relaxed),
            },
            sink,
        )
        .map_err(|e| {
            Error::Unavailable(format!(
                "cannot listen on 127.0.0.1:{}: {e}",
                listen_port.unwrap_or(0)
            ))
        })?;
        let addr = tap.addr();
        *self.hub.tap_stop.lock().unwrap_or_else(|e| e.into_inner()) =
            Some(Box::new(move || tap.stop()));
        self.hub.notice(
            NoticeLevel::Info,
            format!(
                "tapping incoming requests: send them to http://{addr} instead of :{port} to see them in full"
            ),
        );
        Ok(self.tap_status().unwrap_or_default())
    }

    /// Stop the tap (its open connections are closed).
    pub fn stop_tap(&self) {
        let f = self
            .hub
            .tap_stop
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(f) = f {
            f();
        }
    }

    /// The tap's last status (`running: false` once stopped).
    pub fn tap_status(&self) -> Option<TapStatus> {
        self.hub.lock().tap.clone()
    }

    // ---- Restart -----------------------------------------------------------

    /// What [`Session::restart`] would do, or why it cannot. Reads the
    /// process's launch (arguments, working directory, environment).
    pub fn restart_plan(&self) -> Result<RestartPlan> {
        self.not_demo()?;
        let pid = self.hub.pid;
        if self.hub.lock().recorded.is_some() || pid == 0 {
            return Err(Error::Unavailable(
                "only a running process can be restarted".into(),
            ));
        }
        if self.hub.lock().info.launched {
            return Err(Error::Unavailable(
                "this program already runs under earwig".into(),
            ));
        }
        restart_plan_for(pid)
    }

    /// Stop the process (SIGTERM, then SIGKILL after
    /// `opts.term_timeout`), wait for its ports to be free, and start it
    /// again under earwig as a new launched session with the same
    /// executable, arguments, working directory and environment. Only
    /// processes earwig did not start, owned by the user; see
    /// [`crate::restart`]. This session ends (its process is gone).
    pub fn restart(
        &self,
        plan: &RestartPlan,
        opts: &RestartOptions,
        session: SessionOptions,
    ) -> Result<Session> {
        restart_process(plan, opts, session)
    }

    fn not_demo(&self) -> Result<()> {
        if self.hub.demo.load(Ordering::Relaxed) {
            return Err(Error::Unavailable(
                "this is a demo session: it watches no process".into(),
            ));
        }
        Ok(())
    }

    /// A session that looks live but runs nothing: the export's data,
    /// not marked recorded, never ending. For screenshots and demos of
    /// live-only states (a running tap, the restart dialog). Actions on
    /// the process (environment, tap, restart, unified log) are refused.
    #[doc(hidden)]
    pub fn open_demo(export: crate::export::SessionExport) -> Session {
        let opts = SessionOptions::default();
        let hub = Arc::new(Hub::new(
            export.info.clone(),
            opts.max_connections.max(export.connections.len()),
            opts.max_flows.max(export.flows.len()),
            opts.max_logs.max(export.logs.len()),
        ));
        hub.demo.store(true, Ordering::Relaxed);
        hub.lock().resources = export.resources.clone();
        // Like a live reduced-mode session: access-log lines become
        // request rows (after the overview, which names the app's port).
        // Requests read in-process are the request rows themselves.
        let in_process = export
            .in_process
            .as_ref()
            .is_some_and(|s| s.traffic.active());
        hub.access_rows.store(
            export.info.capabilities.mode != crate::Mode::Full && !in_process,
            Ordering::Relaxed,
        );
        if let Some(o) = &export.overview {
            hub.emit(Event::Overview(Box::new(o.clone())));
        }
        for e in export.events() {
            match e {
                Event::Exited(_) | Event::Overview(_) => {}
                Event::Log(rec) => {
                    let flow = rec
                        .access
                        .as_ref()
                        .and_then(|a| super::logs::access_flow(&hub, &rec, a));
                    hub.emit(Event::Log(rec));
                    if let Some(f) = flow {
                        hub.emit(Event::Flow(Box::new(f)));
                    }
                }
                e => hub.emit(e),
            }
        }
        Session { hub }
    }

    /// Add an event to a session made by [`Session::open_demo`], as if a
    /// source had reported it (the window's memory soak drives a "live"
    /// session this way). Ignored by every other session.
    #[doc(hidden)]
    pub fn demo_emit(&self, event: Event) {
        if self.hub.demo.load(Ordering::Relaxed) {
            self.hub.emit(event);
        }
    }
}

/// [`Session::restart`] without a session (for a UI that runs it on
/// another thread).
pub fn restart_process(
    plan: &RestartPlan,
    opts: &RestartOptions,
    mut session: SessionOptions,
) -> Result<Session> {
    let t = &plan.target;
    // Never stop a different process that reused the pid.
    let st = platform::proc_status(t.pid).ok_or(Error::NoSuchProcess(t.pid))?;
    if plan.target_started_ms.is_some_and(|s| s != st.started_ms) {
        return Err(Error::Unavailable(format!(
            "pid {} is now a different process; nothing was stopped",
            t.pid
        )));
    }
    if st.uid != platform::my_uid() {
        return Err(Error::Unavailable(format!(
            "{} belongs to another user; nothing was stopped",
            t.label()
        )));
    }
    let tree: Vec<(u32, u64)> = std::iter::once(t.pid)
        .chain(platform::descendants(t.pid))
        .filter_map(|p| platform::proc_status(p).map(|s| (p, s.started_ms)))
        .collect();
    let alive = |(p, started): &(u32, u64)| {
        platform::proc_status(*p).is_some_and(|s| s.started_ms == *started && s.state != "zombie")
    };
    let wait = |pids: &[(u32, u64)], d: Duration| {
        let until = Instant::now() + d;
        while Instant::now() < until && pids.iter().any(alive) {
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    platform::signal(t.pid, libc_sigterm())
        .map_err(|e| Error::Unavailable(format!("cannot stop {}: {e}", t.label())))?;
    let first = opts.term_timeout.min(Duration::from_secs(3));
    wait(&tree, first);
    // Children that outlive their parent get SIGTERM too.
    for p in tree.iter().filter(|p| alive(p)) {
        let _ = platform::signal(p.0, libc_sigterm());
    }
    wait(&tree, opts.term_timeout.saturating_sub(first));
    let mut killed = Vec::new();
    for p in tree.iter().filter(|p| alive(p)) {
        if platform::signal(p.0, libc_sigkill()).is_ok() {
            killed.push(p.0);
        }
    }
    wait(&tree, Duration::from_secs(2));
    // The ports must be free before the new copy binds them.
    let until = Instant::now() + opts.port_timeout;
    let busy = |ports: &[u16]| -> Vec<u16> {
        let held: Vec<u16> = platform::listen_sockets()
            .unwrap_or_default()
            .into_iter()
            .map(|s| s.port)
            .collect();
        ports.iter().copied().filter(|p| held.contains(p)).collect()
    };
    let mut still = busy(&plan.ports);
    while !still.is_empty() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(100));
        still = busy(&plan.ports);
    }
    let mut env = plan.env.clone();
    for (k, v) in &plan.env_added {
        env.retain(|(n, _)| n != k);
        env.push((k.clone(), v.clone()));
    }
    session.profile.malloc_stacks = opts.malloc_stacks;
    session.profile.node_inspect |= opts.node_inspect;
    if opts.proxy && session.proxy.is_none() {
        session.proxy = Some(crate::proxy::ProxyOptions::default());
    }
    let spec = LaunchSpec {
        program: plan.executable.clone().into(),
        args: plan.argv.iter().skip(1).map(OsString::from).collect(),
        arg0: plan.argv.first().map(OsString::from),
        cwd: Some(PathBuf::from(&plan.cwd)),
        env: Some(env),
        display: plan.argv.join(" "),
        note: None,
    };
    let s = Session::launch_spec(spec, session)?;
    s.hub.notice(
        NoticeLevel::Info,
        format!(
            "restarted under earwig: was {} ({}), stopped with {}",
            t.label(),
            plan.command_line(),
            if killed.is_empty() {
                "SIGTERM"
            } else {
                "SIGKILL after SIGTERM"
            }
        ),
    );
    if !still.is_empty() {
        s.hub.notice(
            NoticeLevel::Warn,
            format!(
                "port(s) {} were still in use when the program started again",
                still
                    .iter()
                    .map(u16::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        );
    }
    Ok(s)
}

const fn libc_sigterm() -> i32 {
    15
}

const fn libc_sigkill() -> i32 {
    9
}

/// [`Session::restart_plan`] for any pid (`earwig restart`).
pub fn restart_plan_for(pid: u32) -> Result<RestartPlan> {
    let watched = platform::proc_brief(pid).ok_or(Error::NoSuchProcess(pid))?;
    let lineage = platform::lineage(pid);
    let me = std::process::id();
    let my_ancestors: Vec<u32> = platform::lineage(me).iter().map(|p| p.pid).collect();
    // Ports: the target and everything under it. The target is not known
    // until the chain is climbed, so take the top-most candidate's tree.
    let (target, _, _) = crate::restart::pick_target(&watched, &lineage);
    let mut pids = vec![target.pid];
    pids.extend(platform::descendants(target.pid));
    let mut ports: Vec<u16> = platform::listen_sockets()
        .unwrap_or_default()
        .into_iter()
        .filter(|s| pids.contains(&s.pid))
        .map(|s| s.port)
        .collect();
    ports.sort_unstable();
    ports.dedup();
    plan_from(
        &watched,
        &lineage,
        platform::proc_args_full,
        platform::cwd,
        ports,
        platform::my_uid(),
        me,
        &my_ancestors,
    )
    .map_err(Error::Unavailable)
}
