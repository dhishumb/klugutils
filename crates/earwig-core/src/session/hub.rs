//! Shared state of one session: the stored rows, the subscribers, and the
//! stop flag every worker thread watches.

use std::collections::HashSet;
use std::net::SocketAddr;
use std::process::Child;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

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
/// Profiles kept (each has a call tree): the oldest are dropped first.
pub(crate) const MAX_PROFILES: usize = 50;
/// Heap snapshots kept: hours at the default poll interval.
pub(crate) const MAX_HEAP: usize = 1000;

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
    /// The inbound tap's last status.
    pub(crate) tap: Option<TapStatus>,
    /// What the interposer and the Python agent report (launched
    /// sessions).
    pub(crate) in_process: Option<crate::event::InProcessStatus>,
    /// Each subscriber with the seq of the next line it will receive.
    subscribers: Vec<(Sender<Envelope>, u64)>,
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
    pub(crate) tap_clients: Mutex<HashSet<SocketAddr>>,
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
    /// Connections decoded in-process, as (local, remote).
    pub(crate) inproc_tuples: Mutex<HashSet<(SocketAddr, SocketAddr)>>,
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
                tap: None,
                in_process: None,
                subscribers: Vec::new(),
            }),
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
            tap_clients: Mutex::new(HashSet::new()),
            oslog: Mutex::new(None),
            tap_stop: Mutex::new(None),
            reveal: AtomicBool::new(false),
            demo: AtomicBool::new(false),
            agents: Mutex::new(None),
            inproc_tuples: Mutex::new(HashSet::new()),
        }
    }

    /// The Python agents' server, for launched sessions that have one.
    pub(crate) fn agent_server(&self) -> Option<Arc<crate::inproc::agent::AgentServer>> {
        self.agents
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Is this connection (as the process sees it) decoded in-process?
    /// Then packet capture does not show it again.
    #[cfg_attr(not(feature = "pcap"), allow(dead_code))]
    pub(crate) fn is_in_process(&self, local: SocketAddr, remote: SocketAddr) -> bool {
        self.inproc_tuples
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&(local, remote))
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
        g.resources.push(r);
    }

    pub(crate) fn is_tap_client(&self, addr: SocketAddr) -> bool {
        self.tap_clients
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&addr)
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
        match &event {
            Event::Connection(c) => {
                g.connections.upsert(c.clone());
            }
            Event::Log(l) => {
                g.logs.upsert(l.clone());
            }
            Event::Flow(f) => {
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
                }
            },
            Event::HeapSnapshot(h) => {
                if g.heap.len() >= MAX_HEAP {
                    g.heap.remove(0);
                }
                g.heap.push((**h).clone());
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
        let mut subs = std::mem::take(&mut g.subscribers);
        subs.retain_mut(|(tx, seq)| {
            let ok = tx.send(self.envelope(*seq, event.clone())).is_ok();
            *seq += 1;
            ok
        });
        g.subscribers = subs;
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
