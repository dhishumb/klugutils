//! Shared state of one session: the stored rows, the subscribers, and the
//! stop flag every worker thread watches.

use std::net::SocketAddr;
use std::process::Child;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::aging::{AgedMap, AgedSet};
use crate::event::{
    Envelope, Event, ExitInfo, Notice, NoticeLevel, ProxyStatus, SCHEMA_VERSION, SessionInfo,
    TapStatus,
};
use crate::model::{
    AllocSites, Connection, Flow, HeapSnapshot, LeakReport, LogRecord, ProfileSample, now_ms,
};
use crate::overview::{ProcessOverview, ResourceSample};
use crate::platform::ToolGuard;
use crate::table::TableData;

const MAX_NOTICES: usize = 200;
/// Removed flows' ids remembered (above the flow table's 20 000 rows, so
/// "remove all" covers every row held).
pub(crate) const FORGOTTEN: usize = 50_000;
/// Tap client addresses and in-process connections remembered.
const MAX_ADDRS: usize = 50_000;
/// Profiles kept (each has a call tree): the oldest are dropped first.
pub(crate) const MAX_PROFILES: usize = 50;
/// Heap snapshots kept: hours at the default poll interval.
pub(crate) const MAX_HEAP: usize = 1000;
/// Resource readings kept for calls' Profile panes: an hour at one a
/// second (about 100 bytes each).
pub const RESOURCE_LOG: usize = 3600;

/// What profiling work is running.
#[derive(Default)]
pub(crate) struct ProfileCtl {
    /// Cancelling it stops sampling.
    pub(crate) sampler: Option<Arc<ToolGuard>>,
    /// Cancelling it stops heap polling.
    pub(crate) heap: Option<Arc<ToolGuard>>,
    pub(crate) leaks_running: bool,
    pub(crate) alloc_running: bool,
    /// Launched with MallocStackLogging.
    pub(crate) malloc_stacks: bool,
    /// Launched with `--inspect=127.0.0.1:0` in NODE_OPTIONS.
    pub(crate) node_inspect: bool,
}

pub(crate) struct Inner {
    pub(crate) info: SessionInfo,
    pub(crate) connections: TableData<Connection>,
    pub(crate) flows: TableData<Flow>,
    /// Flows the user removed (`dd`, `dD`): a later update of one (a call
    /// still open) is not stored or sent again. Bounded; emptied a day
    /// after the last removal.
    pub(crate) forgotten: crate::aging::RecentIds,
    /// When a flow was last removed (0: never).
    pub(crate) forgot_ms: crate::model::Millis,
    pub(crate) logs: TableData<LogRecord>,
    pub(crate) notices: Vec<Notice>,
    pub(crate) exited: Option<ExitInfo>,
    /// Profiling windows, oldest first.
    pub(crate) profiles: Vec<ProfileSample>,
    /// Heap snapshots, oldest first.
    pub(crate) heap: Vec<HeapSnapshot>,
    pub(crate) leaks: Option<LeakReport>,
    pub(crate) alloc_sites: Option<AllocSites>,
    /// The HTTPS proxy's last status, for sessions with one.
    pub(crate) proxy: Option<ProxyStatus>,
    /// Set when the session was reopened from an export.
    pub(crate) recorded: Option<super::Recorded>,
    /// The state file a shared proxy session wrote.
    pub(crate) shared: Option<crate::proxy::shared::SharedProxyState>,
    /// The latest process overview.
    pub(crate) overview: Option<ProcessOverview>,
    /// Resource samples for the charts, oldest first (not emitted one
    /// by one; the overview carries the latest).
    pub(crate) resources: Vec<ResourceSample>,
    /// The same readings kept longer, for a call's Profile pane (memory
    /// and CPU around the call): at most [`RESOURCE_LOG`] (an hour at one
    /// a second), and none older than a day ([`Hub::sweep`]).
    pub(crate) resource_log: std::collections::VecDeque<ResourceSample>,
    /// Names of locals the Python agent reads at a new call of a step
    /// (`profile_step_labels`; at most [`crate::config::MAX_STEP_LABELS`]).
    pub(crate) step_labels: Vec<String>,
    /// Step functions the Python agent times exactly from their first
    /// call (`profile_step_functions`; at most
    /// [`crate::config::MAX_STEP_FUNCTIONS`]).
    pub(crate) step_functions: Vec<String>,
    /// The inbound tap's last status.
    pub(crate) tap: Option<TapStatus>,
    /// What the interposer and the Python agent report (launched
    /// sessions).
    pub(crate) in_process: Option<crate::event::InProcessStatus>,
    /// A heap snapshot's breakdown was dropped (only the newest keep it).
    heap_shed: bool,
    /// A profile window's per-sample times were let go (the budget, or a
    /// day old).
    timelines_shed: bool,
    /// Each subscriber with the seq of the next line it will receive.
    subscribers: Vec<(Sender<Envelope>, u64)>,
    /// What the memory bounds took that a notice has already said
    /// ([`Told`]), so each is said once.
    told: u8,
}

/// Bits of [`Inner::told`].
struct Told;

impl Told {
    const FLOW_BODIES: u8 = 1;
    const FLOW_ROWS: u8 = 2;
    const LOG_ROWS: u8 = 4;
    const CONN_ROWS: u8 = 8;
    const HEAP_DETAIL: u8 = 16;
    const TIMELINES: u8 = 32;
}

/// What the bounds have taken so far: (flow bodies, flow rows, log rows,
/// connection rows, heap detail, profile timelines).
type Bounds = (u64, u64, u64, u64, bool, bool);

impl Inner {
    /// What the bounds have taken so far ([`Bounds`]).
    fn bounds(&self) -> Bounds {
        (
            self.flows.shed(),
            self.flows.dropped(),
            self.logs.dropped(),
            self.connections.dropped(),
            self.heap_shed,
            self.timelines_shed,
        )
    }

    /// Notices for bounds that took something for the first time since
    /// `before`.
    fn bounds_news(&mut self, before: Bounds) -> Vec<String> {
        let now = self.bounds();
        if now == before {
            return Vec::new();
        }
        let mut news = Vec::new();
        let mut say = |bit: u8, took: bool, told: &mut u8, text: String| {
            if took && *told & bit == 0 {
                *told |= bit;
                news.push(text);
            }
        };
        let mb = |b: usize| b >> 20;
        say(
            Told::FLOW_BODIES,
            now.0 > before.0,
            &mut self.told,
            format!(
                "Traffic: the bodies of older rows were dropped to keep memory bounded \
                 (earwig keeps about {} MB of traffic; headers, sizes and summaries stay)",
                mb(crate::table::FLOW_BYTES)
            ),
        );
        say(
            Told::FLOW_ROWS,
            now.1 > before.1,
            &mut self.told,
            format!(
                "Traffic: older rows were dropped (earwig keeps the newest {} rows, about {} MB)",
                self.flows.cap(),
                mb(crate::table::FLOW_BYTES)
            ),
        );
        say(
            Told::LOG_ROWS,
            now.2 > before.2,
            &mut self.told,
            format!(
                "Logs: older lines were dropped (earwig keeps the newest {} lines, about {} MB)",
                self.logs.cap(),
                mb(crate::table::LOG_BYTES)
            ),
        );
        say(
            Told::CONN_ROWS,
            now.3 > before.3,
            &mut self.told,
            format!(
                "Connections: older rows were dropped (earwig keeps the newest {})",
                self.connections.cap()
            ),
        );
        say(
            Told::HEAP_DETAIL,
            now.4 && !before.4,
            &mut self.told,
            format!(
                "Heap: older snapshots keep only their totals (the newest {} keep their types)",
                crate::model::HEAP_DETAIL_KEPT
            ),
        );
        say(
            Told::TIMELINES,
            now.5 && !before.5,
            &mut self.told,
            format!(
                "Whole program: older windows let go of their per-sample times to keep memory \
                 bounded (earwig keeps about {} MB of them, for a day); their totals stay, but \
                 calls they covered have no This call profile",
                crate::profile::timeline::TIMELINE_BYTES >> 20
            ),
        );
        news
    }
}

pub(crate) struct Hub {
    pub(crate) session: String,
    pub(crate) pid: u32,
    inner: Mutex<Inner>,
    stop: AtomicBool,
    next_id: AtomicU64,
    /// Set by the thread that saw the launched process end; the poll thread
    /// closes the connections and then emits `exited`, so `exited` is
    /// always the last event about the process.
    pending_exit: Mutex<Option<ExitInfo>>,
    /// Guards of running tools (`sample`, `heap`, ...); cancelled on stop.
    /// Weak: a guard goes away with the work that holds it.
    guards: Mutex<Vec<Weak<ToolGuard>>>,
    /// The launched process while it is unreaped. Reaping happens only
    /// under this lock, so `stop` never signals a reused pid.
    launched: Mutex<Option<u32>>,
    /// Descendants of the launched process (pid, start time) seen when a
    /// signal was passed on to it ([`Hub::signal_launched`]). Those that
    /// outlive it (a shell that does not pass a SIGTERM on leaves its
    /// children running) are ended by `stop`.
    signalled_tree: Mutex<Vec<(u32, u64)>>,
    /// Profiling threads, joined (with a timeout) before `exited`.
    workers: Mutex<Vec<JoinHandle<()>>>,
    pub(crate) profile: Mutex<ProfileCtl>,
    /// Run once, synchronously, by `stop` (e.g. remove the shared proxy's
    /// state file before `stop` returns).
    stop_hooks: Mutex<Vec<Box<dyn FnOnce() + Send>>>,
    /// Flow ids, shared by capture, the proxy, the tap and access-log
    /// rows so they never collide.
    pub(crate) flow_ids: Arc<AtomicU64>,
    /// Turn access-log lines into Traffic rows (no packet capture runs).
    pub(crate) access_rows: AtomicBool,
    /// The tap's own connections to the app (their local addresses):
    /// the app logs these requests too, and the tap already shows them.
    /// Bounded, and each goes a day after it was last seen.
    pub(crate) tap_clients: Mutex<AgedSet<SocketAddr>>,
    /// The unified log follower (`log stream`), while it runs.
    pub(crate) oslog: Mutex<Option<Child>>,
    /// Stops the running tap.
    pub(crate) tap_stop: Mutex<Option<super::Finisher>>,
    /// The session reveals secrets (environment values, decoded traffic).
    pub(crate) reveal: AtomicBool,
    /// A demo session ([`super::Session::open_demo`]): runs nothing, and
    /// refuses every action on a process.
    pub(crate) demo: AtomicBool,
    /// The Python agents' server (launched sessions).
    pub(crate) agents: Mutex<Option<Arc<crate::inproc::agent::AgentServer>>>,
    /// Connections decoded in-process, as (local, remote), with the
    /// process whose end it is. Bounded, and each goes a day after it was
    /// last asked about.
    pub(crate) inproc_tuples: Mutex<AgedMap<(SocketAddr, SocketAddr), u32>>,
    /// The session has earwig's interposer (a launched program): rows
    /// other readings put up are remembered for it to take over.
    in_process_on: AtomicBool,
    /// One call, one row ([`super::samecall`]).
    same_call: Mutex<super::samecall::SameCall>,
    /// When [`Hub::sweep`] last ran (ms).
    swept: AtomicU64,
    /// A launched program's processes as the overview thread last read
    /// them (the launched process first, then its descendants; at most
    /// [`super::ux::MAX_TREE`], replaced at each reading): which
    /// processes belong to the session (`Session::owns`).
    pub(crate) tree: Mutex<Vec<u32>>,
    /// The process the overview describes: for a launched launcher (`uv
    /// run`), the server it started once one listens; 0 until then.
    pub(crate) app_pid: AtomicU32,
}

impl Hub {
    pub(crate) fn new(
        info: SessionInfo,
        max_connections: usize,
        max_flows: usize,
        max_logs: usize,
    ) -> Hub {
        Hub::with_ids(
            info,
            max_connections,
            max_flows,
            max_logs,
            Arc::new(AtomicU64::new(1)),
        )
    }

    pub(crate) fn with_ids(
        info: SessionInfo,
        max_connections: usize,
        max_flows: usize,
        max_logs: usize,
        flow_ids: Arc<AtomicU64>,
    ) -> Hub {
        Hub {
            session: info.session.clone(),
            pid: info.process.pid,
            inner: Mutex::new(Inner {
                info,
                connections: TableData::new(max_connections),
                flows: TableData::new(max_flows),
                forgotten: crate::aging::RecentIds::new(FORGOTTEN),
                forgot_ms: 0,
                logs: TableData::new(max_logs),
                notices: Vec::new(),
                exited: None,
                profiles: Vec::new(),
                heap: Vec::new(),
                leaks: None,
                alloc_sites: None,
                proxy: None,
                recorded: None,
                shared: None,
                overview: None,
                resources: Vec::new(),
                resource_log: std::collections::VecDeque::new(),
                step_labels: Vec::new(),
                step_functions: Vec::new(),
                tap: None,
                in_process: None,
                heap_shed: false,
                timelines_shed: false,
                subscribers: Vec::new(),
                told: 0,
            }),
            swept: AtomicU64::new(0),
            stop: AtomicBool::new(false),
            next_id: AtomicU64::new(1),
            pending_exit: Mutex::new(None),
            guards: Mutex::new(Vec::new()),
            launched: Mutex::new(None),
            signalled_tree: Mutex::new(Vec::new()),
            workers: Mutex::new(Vec::new()),
            profile: Mutex::new(ProfileCtl::default()),
            stop_hooks: Mutex::new(Vec::new()),
            flow_ids,
            access_rows: AtomicBool::new(false),
            tap_clients: Mutex::new(AgedSet::new(MAX_ADDRS)),
            oslog: Mutex::new(None),
            tap_stop: Mutex::new(None),
            reveal: AtomicBool::new(false),
            demo: AtomicBool::new(false),
            agents: Mutex::new(None),
            inproc_tuples: Mutex::new(AgedMap::new(MAX_ADDRS)),
            in_process_on: AtomicBool::new(false),
            same_call: Mutex::new(super::samecall::SameCall::default()),
            tree: Mutex::new(Vec::new()),
            app_pid: AtomicU32::new(0),
        }
    }

    /// The Python agents' server, for launched sessions that have one.
    pub(crate) fn agent_server(&self) -> Option<Arc<crate::inproc::agent::AgentServer>> {
        self.agents
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Is this connection decoded in-process, at either end (capture
    /// may have attributed it to the server while the interposer reports
    /// the client's end)? Then packet capture does not show it again.
    #[cfg_attr(not(feature = "pcap"), allow(dead_code))]
    pub(crate) fn is_in_process(&self, local: SocketAddr, remote: SocketAddr) -> bool {
        let now = now_ms();
        let mut t = self.inproc_tuples.lock().unwrap_or_else(|e| e.into_inner());
        t.contains(&(local, remote), now) || t.contains(&(remote, local), now)
    }

    /// The process whose end of a connection is `local` (as it sees it),
    /// when the interposer reported it.
    pub(crate) fn in_process_end(&self, local: SocketAddr, remote: SocketAddr) -> Option<u32> {
        self.inproc_tuples
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&(local, remote), now_ms())
            .copied()
    }

    /// The session has earwig's interposer (a launched program).
    pub(crate) fn set_in_process(&self) {
        self.in_process_on.store(true, Ordering::Relaxed);
    }

    fn same_call(&self) -> MutexGuard<'_, super::samecall::SameCall> {
        self.same_call.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Packet capture is showing `f`: remembered, where the interposer
    /// runs, so its reading of the same exchange takes the row over.
    #[cfg_attr(not(feature = "pcap"), allow(dead_code))]
    pub(crate) fn captured_flow(&self, f: &Flow) {
        if self.in_process_on.load(Ordering::Relaxed) {
            self.same_call().captured(f, now_ms());
        }
    }

    /// The interposer's flow `f`, placed on its row ([`super::samecall`]):
    /// `None` when another row shows the call.
    pub(crate) fn place_in_process(&self, f: Flow, other_end: Option<u32>) -> Option<Flow> {
        self.same_call().in_process(f, other_end, now_ms())
    }

    /// The server's row of a call between two watched processes, shown
    /// before the caller's reading named its thread, now naming it (to be
    /// emitted again), when `f` is that reading.
    pub(crate) fn caller_thread_late(&self, f: &Flow) -> Option<Flow> {
        let (row, thread) = self.same_call().late_writer(f)?;
        let mut shown = self.lock().flows.get(row)?.clone();
        shown.peer_thread = Some(thread);
        Some(shown)
    }

    /// Run `f` when the session stops (now, if it already has).
    #[cfg_attr(not(feature = "proxy"), allow(dead_code))]
    pub(crate) fn on_stop(&self, f: Box<dyn FnOnce() + Send>) {
        let mut hooks = self.stop_hooks.lock().unwrap_or_else(|e| e.into_inner());
        if self.stopping() {
            drop(hooks);
            f();
        } else {
            hooks.push(f);
        }
    }

    /// A new flow id (shared with capture and the proxy).
    pub(crate) fn flow_id(&self) -> u64 {
        self.flow_ids.fetch_add(1, Ordering::Relaxed)
    }

    /// Store a resource sample for the charts.
    pub(crate) fn push_resources(&self, r: ResourceSample) {
        let mut g = self.lock();
        if g.resources.len() >= crate::inspect::HISTORY {
            g.resources.remove(0);
        }
        g.resources.push(r.clone());
        if g.resource_log.len() >= RESOURCE_LOG {
            g.resource_log.pop_front();
        }
        g.resource_log.push_back(r);
    }

    /// Resource readings from `from_ms` to `to_ms`, oldest first (the
    /// longer log; a reopened export has its own two minutes).
    pub(crate) fn resources_between(
        &self,
        from_ms: crate::model::Millis,
        to_ms: crate::model::Millis,
    ) -> Vec<ResourceSample> {
        let g = self.lock();
        let pick = |r: &&ResourceSample| r.ts_ms >= from_ms && r.ts_ms <= to_ms;
        if g.resource_log.is_empty() {
            g.resources.iter().filter(pick).cloned().collect()
        } else {
            g.resource_log.iter().filter(pick).cloned().collect()
        }
    }

    pub(crate) fn is_tap_client(&self, addr: SocketAddr) -> bool {
        self.tap_clients
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&addr, now_ms())
    }

    /// Stop the unified log follower, if it runs.
    pub(crate) fn stop_oslog(&self) {
        if let Some(mut c) = self.oslog.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    pub(crate) fn profile_ctl(&self) -> MutexGuard<'_, ProfileCtl> {
        self.profile.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A new tool guard, cancelled when the session stops.
    pub(crate) fn new_guard(&self) -> Arc<ToolGuard> {
        let g = Arc::new(ToolGuard::new());
        let mut guards = self.guards.lock().unwrap_or_else(|e| e.into_inner());
        guards.retain(|g| g.strong_count() > 0);
        if self.stopping() {
            g.cancel();
        }
        guards.push(Arc::downgrade(&g));
        g
    }

    /// Run `f` on a named thread that `finish_workers` waits for.
    pub(crate) fn spawn_worker(&self, name: &str, f: impl FnOnce() + Send + 'static) {
        if let Ok(h) = std::thread::Builder::new().name(name.into()).spawn(f) {
            let mut w = self.workers.lock().unwrap_or_else(|e| e.into_inner());
            w.retain(|h| !h.is_finished());
            w.push(h);
        }
    }

    /// Before `exited`: stop heap polling, let a running profile window
    /// finish and be emitted (up to `timeout`), then cancel what is left.
    pub(crate) fn finish_workers(&self, timeout: Duration) {
        if let Some(g) = self.profile_ctl().heap.take() {
            g.cancel();
        }
        let deadline = Instant::now() + timeout;
        loop {
            let busy = {
                let mut w = self.workers.lock().unwrap_or_else(|e| e.into_inner());
                w.retain(|h| !h.is_finished());
                !w.is_empty()
            };
            if !busy || Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        self.cancel_guards();
    }

    fn cancel_guards(&self) {
        for g in self.guards.lock().unwrap_or_else(|e| e.into_inner()).iter() {
            if let Some(g) = g.upgrade() {
                g.cancel();
            }
        }
    }

    /// The launched process ended; the poll thread finishes up.
    pub(crate) fn set_pending_exit(&self, info: ExitInfo) {
        *self.pending_exit.lock().unwrap_or_else(|e| e.into_inner()) = Some(info);
    }

    pub(crate) fn take_pending_exit(&self) -> Option<ExitInfo> {
        self.pending_exit
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }

    pub(crate) fn has_pending_exit(&self) -> bool {
        self.pending_exit
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    pub(crate) fn lock(&self) -> MutexGuard<'_, Inner> {
        // A panicking worker must not take the session down with it.
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn next_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    pub(crate) fn stopping(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    /// Record the launched process (killed by `stop`).
    pub(crate) fn set_launched(&self, pid: u32) {
        *self.launched.lock().unwrap_or_else(|e| e.into_inner()) = Some(pid);
    }

    /// `child.try_wait()`, reaping under the lock `stop` kills under.
    pub(crate) fn try_reap(
        &self,
        child: &mut Child,
    ) -> std::io::Result<Option<std::process::ExitStatus>> {
        let mut l = self.launched.lock().unwrap_or_else(|e| e.into_inner());
        let r = child.try_wait();
        if !matches!(r, Ok(None)) {
            *l = None;
        }
        r
    }

    /// SIGKILL the launched process and its descendants, once. The tree
    /// is found before the process dies (then they would be reparented
    /// and unfindable): a launcher such as `uv run` or `npm start` cannot
    /// pass a SIGKILL on, and its server would keep running and hold the
    /// port. Under the lock reaping happens under, so the pid is never
    /// one the system has reused.
    pub(crate) fn kill_launched(&self) {
        let mut l = self.launched.lock().unwrap_or_else(|e| e.into_inner());
        let Some(pid) = l.take() else { return };
        let tree = crate::platform::descendants(pid);
        // SAFETY: plain syscall; the pid is our unreaped child.
        unsafe {
            libc::kill(pid as libc::pid_t, libc::SIGKILL);
        }
        for d in tree.into_iter().rev() {
            // SAFETY: plain syscall on a process this session started
            // (directly or through the launched program).
            unsafe {
                libc::kill(d as libc::pid_t, libc::SIGKILL);
            }
        }
    }

    /// Send `sig` to the launched process while it is unreaped (0 sends
    /// nothing), remembering its descendants first: `stop` ends the ones
    /// that outlive it. Returns whether the process was still there.
    pub(crate) fn signal_launched(&self, sig: i32) -> bool {
        let l = self.launched.lock().unwrap_or_else(|e| e.into_inner());
        let Some(pid) = *l else { return false };
        {
            let mut tree = self
                .signalled_tree
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            for d in crate::platform::descendants(pid) {
                if tree.iter().any(|(p, _)| *p == d) {
                    continue;
                }
                if let Some(st) = crate::platform::proc_status(d) {
                    tree.push((d, st.started_ms));
                }
            }
        }
        if sig != 0 {
            // SAFETY: plain syscall; the pid is our unreaped child (the
            // lock is held, so it cannot be reaped and reused meanwhile).
            unsafe {
                libc::kill(pid as libc::pid_t, sig);
            }
        }
        true
    }

    /// End what [`Hub::signal_launched`] remembered and is still running
    /// (the same process: same pid, start time and owner): SIGTERM, then
    /// SIGKILL after up to 2 s.
    fn end_signalled_tree(&self) {
        let tree = std::mem::take(
            &mut *self
                .signalled_tree
                .lock()
                .unwrap_or_else(|e| e.into_inner()),
        );
        let me = crate::platform::my_uid();
        let same = |(pid, started): &(u32, u64)| {
            crate::platform::proc_status(*pid)
                .is_some_and(|st| st.started_ms == *started && st.uid == me && st.state != "zombie")
        };
        let mut left: Vec<(u32, u64)> = tree.into_iter().filter(same).collect();
        if left.is_empty() {
            return;
        }
        for (pid, _) in &left {
            // SAFETY: plain syscall on a process the launched program
            // started, checked just above.
            unsafe {
                libc::kill(*pid as libc::pid_t, libc::SIGTERM);
            }
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !left.is_empty() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(50));
            left.retain(same);
        }
        for (pid, _) in left.into_iter().filter(same) {
            // SAFETY: as above.
            unsafe {
                libc::kill(pid as libc::pid_t, libc::SIGKILL);
            }
        }
    }

    pub(crate) fn stop(&self) {
        // Kill a launched program first: the wait thread kills it as soon
        // as it sees `stopping`.
        self.kill_launched();
        self.end_signalled_tree();
        // Under the hooks' lock, so a hook added concurrently either runs
        // here or sees `stopping` and runs itself.
        let hooks: Vec<_> = {
            let mut h = self.stop_hooks.lock().unwrap_or_else(|e| e.into_inner());
            self.stop.store(true, Ordering::Release);
            h.drain(..).collect()
        };
        for f in hooks {
            f();
        }
        self.cancel_guards();
        self.stop_oslog();
        if let Some(f) = self
            .tap_stop
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            f();
        }
    }

    /// The soak's periodic sweep at `now` (ms).
    #[cfg(test)]
    pub(crate) fn sweep_for_soak(&self, now: crate::model::Millis) {
        self.swept.store(0, Ordering::Relaxed);
        self.sweep(now);
    }

    pub(crate) fn exited(&self) -> bool {
        self.lock().exited.is_some()
    }

    fn envelope(&self, seq: u64, event: Event) -> Envelope {
        Envelope {
            schema: SCHEMA_VERSION,
            session: self.session.clone(),
            seq,
            pid: self.pid,
            ts_ms: now_ms(),
            event,
        }
    }

    /// Store an event and send it to every subscriber. Nothing is sent
    /// after `exited`: it is always the last event.
    pub(crate) fn emit(&self, mut event: Event) {
        // Name the AWS call a flow is (again for reopened exports, so
        // they read as this version reads them).
        if let Event::Flow(f) = &mut event {
            f.aws = crate::aws::analyze(f).map(Box::new);
            f.body_summary = crate::summary::body_summary(f);
        }
        let mut g = self.lock();
        if g.exited.is_some() {
            return;
        }
        let bounds_before = g.bounds();
        match &event {
            Event::Connection(c) => {
                g.connections.upsert(c.clone());
            }
            Event::Log(l) => {
                g.logs.upsert(l.clone());
            }
            Event::Flow(f) => {
                if !g.forgotten.is_empty() && g.forgotten.contains(f.id) {
                    // Removed by the user: neither kept nor sent.
                    return;
                }
                g.flows.upsert((**f).clone());
            }
            Event::Notice(n) => {
                if g.notices.len() >= MAX_NOTICES {
                    g.notices.remove(0);
                }
                g.notices.push(n.clone());
            }
            Event::Exited(e) => {
                g.exited = Some(e.clone());
            }
            Event::ProfileSample(p) => match g.profiles.iter().position(|x| x.id == p.id) {
                Some(i) => g.profiles[i] = (**p).clone(),
                None => {
                    if g.profiles.len() >= MAX_PROFILES {
                        g.profiles.remove(0);
                    }
                    g.profiles.push((**p).clone());
                    if crate::profile::timeline::keep_budget(&mut g.profiles) {
                        g.timelines_shed = true;
                    }
                }
            },
            Event::HeapSnapshot(h) => {
                if g.heap.len() >= MAX_HEAP {
                    g.heap.remove(0);
                }
                g.heap.push((**h).clone());
                if crate::model::shed_old_heap_detail(&mut g.heap) {
                    g.heap_shed = true;
                }
            }
            Event::Leaks(l) => g.leaks = Some((**l).clone()),
            Event::AllocSites(a) => g.alloc_sites = Some((**a).clone()),
            Event::Proxy(p) => g.proxy = Some(p.clone()),
            Event::Overview(o) => {
                // A launched command that exec'd (`cargo run` through
                // rustup's proxy, `exec` in a script) keeps its pid but runs
                // another executable: name the session after it.
                let p = &o.process;
                let info = &mut g.info.process;
                if p.pid == info.pid
                    && !p.name.is_empty()
                    && info.path.is_some()
                    && p.executable.is_some()
                    && p.executable != info.path
                {
                    info.name = p.name.clone();
                    info.path = p.executable.clone();
                }
                g.overview = Some((**o).clone())
            }
            Event::Tap(t) => g.tap = Some(t.clone()),
            Event::InProcess(t) => g.in_process = Some(t.clone()),
            _ => {}
        }
        let news = g.bounds_news(bounds_before);
        let mut subs = std::mem::take(&mut g.subscribers);
        subs.retain_mut(|(tx, seq)| {
            let ok = tx.send(self.envelope(*seq, event.clone())).is_ok();
            *seq += 1;
            ok
        });
        g.subscribers = subs;
        drop(g);
        for n in news {
            self.notice(NoticeLevel::Info, n);
        }
    }

    /// Let go of what has not been used for a day, at most every ten
    /// minutes (the session's poll loop, or the proxy's, calls this). A
    /// proxy-only session (pid 0: the shared proxy, `earwig proxy`) runs
    /// for days with nobody looking at it, so its rows go too once
    /// nothing has updated them for a day; a session on a process keeps
    /// its rows (the user's working data) within the row caps and byte
    /// budgets.
    pub(crate) fn sweep(&self, now: crate::model::Millis) {
        let last = self.swept.load(Ordering::Relaxed);
        if last != 0 && now >= last && now - last < crate::aging::SWEEP_EVERY_MS {
            return;
        }
        self.swept.store(now.max(1), Ordering::Relaxed);
        self.tap_clients
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .sweep(now);
        self.inproc_tuples
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .sweep(now);
        self.same_call().sweep(now);
        // Per-sample times of a profile window: the hub's copy is for
        // exports and new subscribers and is never read again, so a day
        // after the window it goes (the totals stay).
        let news = {
            let mut g = self.lock();
            let bounds_before = g.bounds();
            let before = now.saturating_sub(crate::aging::UNUSED_MS);
            if g.recorded.is_none()
                && crate::profile::timeline::expire(&mut g.profiles, before, |p| p.ts_ms) > 0
            {
                g.timelines_shed = true;
            }
            // Readings a day old (a process that stopped being read).
            while g.resource_log.front().is_some_and(|r| r.ts_ms < before) {
                g.resource_log.pop_front();
            }
            // Removed flows' ids, a day after the last removal (a call
            // still open then is long done).
            if g.forgot_ms != 0 && g.forgot_ms < before {
                g.forgotten = crate::aging::RecentIds::new(FORGOTTEN);
                g.forgot_ms = 0;
            }
            g.bounds_news(bounds_before)
        };
        for n in news {
            self.notice(NoticeLevel::Info, n);
        }
        if self.pid != 0 {
            return;
        }
        let gone = {
            let mut g = self.lock();
            if g.recorded.is_some() || g.exited.is_some() {
                return;
            }
            let before = now.saturating_sub(crate::aging::UNUSED_MS);
            g.flows.expire(before) + g.logs.expire(before) + g.connections.expire(before)
        };
        if gone > 0 {
            self.notice(
                NoticeLevel::Info,
                format!(
                    "{gone} row{} nobody updated for a day {} let go (a proxy keeps a day of traffic)",
                    if gone == 1 { "" } else { "s" },
                    if gone == 1 { "was" } else { "were" }
                ),
            );
        }
    }

    pub(crate) fn notice(&self, level: NoticeLevel, message: impl Into<String>) {
        self.emit(Event::Notice(Notice {
            level,
            message: message.into(),
        }));
    }

    /// A receiver that first gets the current state (`started`, notices,
    /// every stored connection, flow and log line, profiles, heap
    /// snapshots, the last leak check and allocation sites, the proxy's
    /// status, `exited` if
    /// the process has ended), then live events. Holding the lock while replaying means no
    /// event is missed or duplicated.
    pub(crate) fn subscribe(&self) -> Receiver<Envelope> {
        let (tx, rx) = mpsc::channel();
        let mut g = self.lock();
        let mut replay: Vec<Event> = vec![Event::Started(g.info.clone())];
        replay.extend(g.notices.iter().cloned().map(Event::Notice));
        replay.extend(g.proxy.iter().cloned().map(Event::Proxy));
        if let Some(o) = &g.overview {
            replay.push(Event::Overview(Box::new(o.clone())));
        }
        replay.extend(g.tap.iter().cloned().map(Event::Tap));
        replay.extend(g.in_process.iter().cloned().map(Event::InProcess));
        replay.extend(g.connections.rows().iter().cloned().map(Event::Connection));
        replay.extend(
            g.flows
                .rows()
                .iter()
                .cloned()
                .map(|f| Event::Flow(Box::new(f))),
        );
        replay.extend(g.logs.rows().iter().cloned().map(Event::Log));
        replay.extend(
            g.profiles
                .iter()
                .cloned()
                .map(|p| Event::ProfileSample(Box::new(p))),
        );
        replay.extend(
            g.heap
                .iter()
                .cloned()
                .map(|h| Event::HeapSnapshot(Box::new(h))),
        );
        if let Some(l) = &g.leaks {
            replay.push(Event::Leaks(Box::new(l.clone())));
        }
        if let Some(a) = &g.alloc_sites {
            replay.push(Event::AllocSites(Box::new(a.clone())));
        }
        if let Some(e) = &g.exited {
            replay.push(Event::Exited(e.clone()));
        }
        let mut seq = 0;
        for ev in replay {
            let _ = tx.send(self.envelope(seq, ev));
            seq += 1;
        }
        g.subscribers.push((tx, seq));
        rx
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::aging::{SWEEP_EVERY_MS, UNUSED_MS};
    use crate::model::{Flow, HeapTypeStat, LogRecord, Millis, ProcessInfo};

    pub(crate) fn hub(pid: u32, flows: usize, logs: usize) -> Hub {
        let info = SessionInfo {
            session: "t".into(),
            process: ProcessInfo {
                pid,
                name: "server".into(),
                command: "server".into(),
                path: None,
            },
            launched: false,
            capabilities: crate::caps::capabilities(),
            earwig_version: "t".into(),
        };
        Hub::new(info, 100, flows, logs)
    }

    fn flow(id: u64, ts_ms: Millis) -> Event {
        Event::Flow(Box::new(Flow {
            id,
            ts_ms,
            ..Flow::default()
        }))
    }

    fn notices(h: &Hub, about: &str) -> usize {
        h.lock()
            .notices
            .iter()
            .filter(|n| n.message.contains(about))
            .count()
    }

    /// The readings a call's Profile pane reads: an hour at most, and
    /// none a day old.
    #[test]
    fn the_resource_log_is_bounded_and_lets_go_after_a_day() {
        let h = hub(7, 100, 100);
        let t0 = 10 * UNUSED_MS;
        for i in 0..(RESOURCE_LOG as u64 + 10) {
            h.push_resources(ResourceSample {
                ts_ms: t0 + i * 1000,
                pid: 7,
                ..ResourceSample::default()
            });
        }
        assert_eq!(h.lock().resource_log.len(), RESOURCE_LOG);
        assert_eq!(h.lock().resources.len(), crate::inspect::HISTORY);
        // The oldest went first.
        assert_eq!(h.lock().resource_log.front().unwrap().ts_ms, t0 + 10_000);
        let some = h.resources_between(t0 + 20_000, t0 + 22_500);
        assert_eq!(
            some.iter().map(|r| r.ts_ms).collect::<Vec<_>>(),
            [t0 + 20_000, t0 + 21_000, t0 + 22_000]
        );
        // A day after the newest, all of it goes.
        let last = t0 + (RESOURCE_LOG as u64 + 9) * 1000;
        h.sweep(last + UNUSED_MS - 5000);
        assert!(
            !h.lock().resource_log.is_empty(),
            "the last few are under a day"
        );
        h.sweep(last + UNUSED_MS + 1 + SWEEP_EVERY_MS);
        assert!(h.lock().resource_log.is_empty());
    }

    #[test]
    fn a_proxy_lets_go_of_rows_untouched_for_a_day_and_says_so() {
        let h = hub(0, 1000, 1000);
        let t0 = 10 * UNUSED_MS;
        h.emit(flow(1, t0));
        h.emit(flow(2, t0 + UNUSED_MS));
        h.sweep(t0 + UNUSED_MS + 1);
        let ids: Vec<u64> = h.lock().flows.rows().iter().map(|f| f.id).collect();
        assert_eq!(ids, vec![2]);
        assert_eq!(notices(&h, "nobody updated for a day"), 1);
        // Gated: a second sweep this soon does nothing.
        h.emit(flow(3, t0));
        h.sweep(t0 + UNUSED_MS + 2);
        assert_eq!(h.lock().flows.len(), 2);
        h.sweep(t0 + UNUSED_MS + 1 + SWEEP_EVERY_MS);
        assert_eq!(h.lock().flows.len(), 1);
    }

    /// A window of `pid` at `ts`, with a timeline of `samples` samples.
    fn timed_window(id: u64, ts: Millis, samples: usize) -> Event {
        let mut p = crate::model::ProfileSample::empty(4242, ts, crate::ProfileSource::PythonAgent);
        p.id = id;
        p.duration_ms = 1000;
        let mut t = crate::model::SampleTimeline {
            pid: 4242,
            start_us: ts * 1000,
            span_us: 1_000_000,
            frames: vec![crate::model::TimedFrame::default()],
            stacks: vec![crate::model::TimedStack {
                thread: "MainThread".into(),
                frames: vec![0],
            }],
            ..Default::default()
        };
        t.at_us = vec![0; samples];
        t.stack = vec![0; samples];
        p.timelines = vec![t];
        Event::ProfileSample(Box::new(p))
    }

    #[test]
    fn profile_timelines_stay_in_their_budget_and_go_after_a_day() {
        use crate::profile::timeline::TIMELINE_BYTES;
        let h = hub(4242, 1000, 1000);
        // Each window holds about 3.2 MB of times: the budget keeps four.
        for i in 0..8 {
            h.emit(timed_window(i + 1, 1000 + i * 1000, 400_000));
        }
        {
            let g = h.lock();
            let bytes: usize = g.profiles.iter().map(|p| p.timeline_bytes()).sum();
            assert!(bytes <= TIMELINE_BYTES, "{bytes}");
            assert!(g.profiles[0].timelines_shed && g.profiles[0].timelines.is_empty());
            assert!(
                !g.profiles[7].timelines.is_empty(),
                "the newest keeps its times"
            );
            assert_eq!(g.profiles.len(), 8, "the totals stay");
        }
        assert_eq!(notices(&h, "per-sample times"), 1, "said once");
        // A day after the newest window, its times go too, unsaid again.
        h.sweep(8000 + UNUSED_MS + 1);
        assert!(h.lock().profiles.iter().all(|p| p.timelines.is_empty()));
        assert_eq!(notices(&h, "per-sample times"), 1);
        // A fresh hub says it when the day is what took them.
        let h = hub(4242, 1000, 1000);
        h.emit(timed_window(1, 1000, 10));
        h.sweep(1000 + UNUSED_MS - 1);
        assert!(!h.lock().profiles[0].timelines.is_empty(), "not a day yet");
        h.sweep(1000 + UNUSED_MS + SWEEP_EVERY_MS);
        assert!(h.lock().profiles[0].timelines.is_empty());
        assert_eq!(notices(&h, "per-sample times"), 1);
    }

    /// Reported 2026-12-21: Clear only hid rows. A removed row is let go
    /// (its bytes too), a late update to its call does not bring it back,
    /// the rest stay, and the removed ids go a day after the last removal.
    #[test]
    fn removed_flows_are_let_go_and_stay_gone() {
        let h = hub(4242, 1000, 1000);
        let t0 = 10 * UNUSED_MS;
        let big = |id: u64| {
            Event::Flow(Box::new(Flow {
                id,
                ts_ms: t0,
                response: Some(crate::model::HttpMessage {
                    body_preview: Some("x".repeat(16_000)),
                    ..Default::default()
                }),
                ..Flow::default()
            }))
        };
        for id in 1..=3 {
            h.emit(big(id));
        }
        let before = h.lock().flows.bytes();
        {
            let mut g = h.lock();
            g.forgotten.insert(2);
            g.forgot_ms = t0;
            let gone: std::collections::HashSet<u64> = [2].into_iter().collect();
            assert_eq!(g.flows.remove(&gone), 1);
        }
        h.emit(big(2));
        let ids: Vec<u64> = h.lock().flows.rows().iter().map(|f| f.id).collect();
        assert_eq!(ids, [1, 3]);
        assert!(h.lock().flows.bytes() + 15_000 < before);
        // A day on, the ids are let go (a call still open then is done).
        h.sweep(t0 + UNUSED_MS + 1 + SWEEP_EVERY_MS);
        assert!(h.lock().forgotten.is_empty());
        assert_eq!(h.lock().forgot_ms, 0);
    }

    #[test]
    fn a_session_on_a_process_keeps_its_rows_within_the_caps() {
        let h = hub(4242, 1000, 1000);
        h.emit(flow(1, 0));
        h.sweep(5 * UNUSED_MS);
        assert_eq!(h.lock().flows.len(), 1);
    }

    #[test]
    fn the_shared_address_sets_go_after_a_day_unused() {
        let h = hub(4242, 10, 10);
        let a: SocketAddr = "127.0.0.1:5000".parse().unwrap();
        let t0 = 10 * UNUSED_MS;
        h.tap_clients.lock().unwrap().insert(a, (), t0);
        assert!(h.tap_clients.lock().unwrap().contains(&a, t0 + 1));
        h.sweep(t0 + 2 * UNUSED_MS);
        assert!(h.tap_clients.lock().unwrap().is_empty());
    }

    #[test]
    fn dropped_rows_are_announced_once() {
        let h = hub(4242, 10, 10);
        for i in 0..100 {
            h.emit(flow(i, i));
            h.emit(Event::Log(LogRecord {
                id: i,
                pid: 4242,
                ts_ms: i,
                level: crate::model::Level::Info,
                source: crate::model::LogSource::Stdout,
                target: None,
                message: "x".into(),
                fields: Default::default(),
                format: Default::default(),
                raw: "x".into(),
                access: None,
            }));
        }
        assert_eq!(notices(&h, "Traffic: older rows were dropped"), 1);
        assert_eq!(notices(&h, "Logs: older lines were dropped"), 1);
        assert!(h.lock().flows.dropped() > 0);
    }

    #[test]
    fn old_heap_snapshots_keep_their_totals_only() {
        let h = hub(4242, 10, 10);
        let snap = |i: u64| HeapSnapshot {
            pid: 4242,
            ts_ms: i,
            physical_footprint: Some(i),
            malloc_bytes: Some(i),
            malloc_count: None,
            by_type: vec![HeapTypeStat {
                name: "T".into(),
                module: None,
                count: 1,
                bytes: 1,
                kind: None,
            }],
            id: i,
            source: Default::default(),
            footprint_peak: None,
            size_classes: Vec::new(),
            zones: Vec::new(),
            regions: Vec::new(),
            js_heap: None,
            python: None,
            notes: Vec::new(),
        };
        for i in 0..40 {
            h.emit(Event::HeapSnapshot(Box::new(snap(i))));
        }
        let g = h.lock();
        let with: Vec<usize> = (0..g.heap.len())
            .filter(|&i| !g.heap[i].by_type.is_empty())
            .collect();
        let mut want = vec![0];
        want.extend(40 - crate::model::HEAP_DETAIL_KEPT..40);
        assert_eq!(with, want, "the first and the newest keep theirs");
        assert!(g.heap.iter().all(|s| s.malloc_bytes.is_some()));
        drop(g);
        assert_eq!(notices(&h, "Heap: older snapshots keep only"), 1);
    }
}
