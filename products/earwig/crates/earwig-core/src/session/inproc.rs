//! A launched session's in-process helpers (see [`crate::inproc`]): the
//! interposer's receiver feeding Traffic and Connections, the Python
//! agents' server feeding Profile, and the [`InProcessStatus`] that says
//! what works.
//!
//! The sockets must exist before the program starts (it connects while
//! loading), but the session's hub and connection tracker are made after
//! it has a pid; [`Late`] holds them once known, and the receiver's sink
//! waits briefly for them.

use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::Finisher;
use super::conns::{Tracker, process_name};
use super::hub::Hub;
use super::ux::LaunchSpec;
use crate::aws_ranges::AwsRanges;
use crate::event::{Event, InProcessStatus, ProbeState};
use crate::inproc::agent::AgentServer;
use crate::inproc::receiver::{Receiver, Sink};
use crate::inproc::{
    self, AgentHello, DyldPolicy, InProcessOptions, Prepared, dyld_policy, resolve_program,
};
use crate::model::{ConnState, Direction, Flow, HostSource, Millis, Protocol, Service};
use crate::services;

/// How long a program has to load the interposer before the session
/// says it did not.
const TRAFFIC_GRACE: Duration = Duration::from_secs(4);
/// How long until "no Python process connected" (the program may not be
/// Python at all; a slow `uv run` connects later and flips it).
const PYTHON_GRACE: Duration = Duration::from_secs(8);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// What the helpers need from the session, filled in once it exists.
pub(crate) struct Late {
    hub: OnceLock<Arc<Hub>>,
    tracker: OnceLock<Arc<Mutex<Tracker>>>,
    ranges: Arc<AwsRanges>,
    proxy_addr: Option<SocketAddr>,
    status: Mutex<InProcessStatus>,
    /// Why macOS will ignore the interposer for the program, predicted
    /// before it starts.
    predicted: Option<String>,
    told_traffic: Mutex<bool>,
}

impl Late {
    /// The hub, waiting up to 3 s for the session to be made.
    fn hub(&self) -> Option<&Arc<Hub>> {
        let until = Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(h) = self.hub.get() {
                return Some(h);
            }
            if Instant::now() > until {
                return None;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn tracker(&self) -> Option<&Arc<Mutex<Tracker>>> {
        let until = Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(t) = self.tracker.get() {
                return Some(t);
            }
            if Instant::now() > until {
                return None;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    pub(crate) fn set_tracker(&self, t: Arc<Mutex<Tracker>>) {
        let _ = self.tracker.set(t);
    }

    fn publish(&self) {
        if let Some(h) = self.hub.get() {
            let s = lock(&self.status).clone();
            if !h.exited() {
                h.emit(Event::InProcess(s));
            }
        }
    }

    fn update(&self, f: impl FnOnce(&mut InProcessStatus)) {
        let changed = {
            let mut s = lock(&self.status);
            let before = s.clone();
            f(&mut s);
            *s != before
        };
        if changed {
            self.publish();
        }
    }
}

fn exe_name(exe: &str) -> &str {
    exe.rsplit('/').next().unwrap_or(exe)
}

struct HubSink {
    late: Arc<Late>,
}

impl Sink for HubSink {
    fn next_flow_id(&self) -> u64 {
        self.late.hub().map_or(0, |h| h.flow_id())
    }

    fn skip(&self, _local: SocketAddr, remote: SocketAddr) -> bool {
        if self.late.proxy_addr == Some(remote) {
            return true;
        }
        self.late.hub().is_some_and(|h| h.is_tap_client(remote))
    }

    fn opened(
        &self,
        pid: u32,
        local: SocketAddr,
        remote: SocketAddr,
        direction: Direction,
        ts: Millis,
    ) -> Option<u64> {
        let hub = self.late.hub()?;
        let tracker = self.late.tracker()?;
        {
            lock(&hub.inproc_tuples).insert((local, remote), pid, ts);
        }
        let (id, changed) =
            lock(tracker).inprocess_open(pid, local, remote, direction, ts, process_name);
        for c in changed {
            hub.emit(Event::Connection(c));
        }
        Some(id)
    }

    fn closed(&self, connection_id: u64, bytes_in: u64, bytes_out: u64, ts: Millis) {
        let (Some(hub), Some(tracker)) = (self.late.hub(), self.late.tracker()) else {
            return;
        };
        let changed =
            lock(tracker).capture_update(connection_id, ConnState::Closed, bytes_in, bytes_out, ts);
        for c in changed {
            hub.emit(Event::Connection(c));
        }
    }

    fn named(&self, connection_id: u64, host: &str, source: HostSource) {
        let (Some(hub), Some(tracker)) = (self.late.hub(), self.late.tracker()) else {
            return;
        };
        let changed = lock(tracker).set_host(connection_id, host, source);
        for c in changed {
            hub.emit(Event::Connection(c));
        }
    }

    fn flow(&self, f: Flow) {
        let Some(hub) = self.late.hub() else { return };
        if hub.stopping() {
            return;
        }
        // earwig's own requests to a node's inspector (profiling it).
        if f.direction == Direction::Inbound
            && crate::profile::node::is_own_connection(f.local, f.remote)
        {
            return;
        }
        // One call, one row: the server's end of a call between two
        // watched processes, and a row capture put up first, taken over.
        let other_end = hub.in_process_end(f.remote, f.local);
        if let Some(named) = hub.caller_thread_late(&f) {
            hub.emit(Event::Flow(Box::new(named)));
        }
        let Some(mut f) = hub.place_in_process(f, other_end) else {
            return;
        };
        if f.process.is_none()
            && let Some(pid) = f.pid
            && pid != hub.pid
        {
            f.process = Some(process_name(pid));
        }
        if let Some(peer) = other_end {
            f.peer_pid = Some(peer);
            f.peer_process = Some(process_name(peer));
        }
        hub.emit(Event::Flow(Box::new(f)));
    }

    fn hello(&self, pid: u32, _ppid: u32, exe: &str) {
        let name = exe_name(exe).to_string();
        let first = {
            let mut told = lock(&self.late.told_traffic);
            !std::mem::replace(&mut *told, true)
        };
        self.late.update(|s| {
            let t = &mut s.traffic;
            // Bounded: a program that forks a process per request
            // keeps the newest.
            if !t.pids.contains(&pid) {
                if t.pids.len() >= MAX_HELLO_PIDS {
                    t.pids.remove(0);
                }
                t.pids.push(pid);
            }
            t.state = ProbeState::Active;
            t.detail = Some(format!(
                "requests captured in-process: earwig's interposer runs in {name} (pid {pid}){}",
                if t.pids.len() > 1 {
                    format!(" and {} other process(es)", t.pids.len() - 1)
                } else {
                    String::new()
                }
            ));
        });
        if first && let Some(hub) = self.late.hub() {
            // The requests themselves are seen now: access-log lines
            // would show them twice.
            hub.access_rows.store(false, Ordering::Relaxed);
        }
    }

    fn drops(&self, _pid: u32, messages: u64, _bytes: u64) {
        self.late
            .update(|s| s.traffic.dropped = s.traffic.dropped.max(messages));
    }

    fn service(&self, host: Option<&str>, remote: SocketAddr) -> Option<Service> {
        services::classify_addr(
            host,
            remote.ip(),
            remote.port(),
            Protocol::Tcp,
            Some(&self.late.ranges),
        )
    }
}

/// The processes the interposer said hello from that are remembered
/// (the newest).
const MAX_HELLO_PIDS: usize = 64;

/// The helpers set up for one launch, before the program starts.
pub(crate) struct Launch {
    pub(crate) prepared: Prepared,
    pub(crate) late: Arc<Late>,
    receiver: Arc<Mutex<Option<Receiver>>>,
    agents: Option<Arc<AgentServer>>,
}

fn agents_changed(late: &Late, list: Vec<AgentHello>) {
    let had = !lock(&late.status).python.pids.is_empty();
    late.update(|s| {
        let p = &mut s.python;
        p.pids = list.iter().map(|a| a.pid).collect();
        if let Some(a) = list.last() {
            p.state = ProbeState::Active;
            p.detail = Some(format!(
                "Python {} (pid {}{}): Profile shows its functions and, on request, its memory (tracemalloc)",
                a.python,
                a.pid,
                if list.len() > 1 {
                    format!(" and {} other Python process(es)", list.len() - 1)
                } else {
                    String::new()
                }
            ));
        } else if had {
            p.state = ProbeState::Off;
            p.detail = Some("the Python process ended".into());
        }
    });
}

impl Launch {
    /// Write the helpers, open the sockets and work out the variables.
    /// Problems become notes in the status, never a failed launch.
    pub(crate) fn prepare(
        opts: &InProcessOptions,
        spec: &LaunchSpec,
        reveal: bool,
        ranges: Arc<AwsRanges>,
        proxy_addr: Option<SocketAddr>,
    ) -> Launch {
        let mut status = InProcessStatus::default();
        let mut prepared = Prepared::default();
        let receiver = Arc::new(Mutex::new(None));
        let mut agents = None;
        let env_get = |k: &str| -> Option<String> {
            match &spec.env {
                Some(env) => env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()),
                None => std::env::var(k).ok(),
            }
        };
        let cwd = spec.cwd.clone().or_else(|| std::env::current_dir().ok());
        let predicted = if opts.traffic {
            let prog = spec.program.to_string_lossy();
            match resolve_program(&prog, env_get("PATH").as_deref(), cwd.as_deref()) {
                Some(p) => match dyld_policy(&p) {
                    DyldPolicy::Ignored(why) => Some(why),
                    _ => None,
                },
                None => None,
            }
        } else {
            None
        };
        let late = Arc::new(Late {
            hub: OnceLock::new(),
            tracker: OnceLock::new(),
            ranges,
            proxy_addr,
            status: Mutex::new(InProcessStatus::default()),
            predicted: predicted.clone(),
            told_traffic: Mutex::new(false),
        });
        if !opts.any() {
            return Launch {
                prepared,
                late,
                receiver,
                agents,
            };
        }
        let helpers = opts.helpers_dir.clone().unwrap_or_else(inproc::helpers_dir);
        // Other builds' helpers, unused for a day, go (one folder per
        // build would otherwise pile up across upgrades).
        if opts.helpers_dir.is_none() {
            inproc::prune_helpers(&helpers, inproc::HELPERS_UNUSED);
        }
        let dir = match inproc::socket_dir() {
            Ok(d) => Some(d),
            Err(e) => {
                let why = format!("cannot create a private socket directory: {e}");
                status.traffic.state = ProbeState::Unavailable;
                status.traffic.detail = Some(why.clone());
                status.python.state = ProbeState::Unavailable;
                status.python.detail = Some(why);
                None
            }
        };
        prepared.dir = dir.clone();
        prepared.project_root = cwd;
        if let Some(dir) = &dir {
            if opts.traffic {
                match inproc::interposer_in(&helpers) {
                    Ok(dylib) => {
                        let path = dir.join("ip.sock");
                        let sink: Arc<dyn Sink> = Arc::new(HubSink {
                            late: Arc::clone(&late),
                        });
                        match Receiver::start(&path, sink, reveal) {
                            Ok(r) => {
                                *lock(&receiver) = Some(r);
                                prepared.ip_sock = Some(path);
                                prepared.dylib = Some(dylib);
                                status.traffic.state = ProbeState::Waiting;
                                status.traffic.detail = Some(match &predicted {
                                    Some(why) => format!("probably not: {why}"),
                                    None => {
                                        "waiting for the program to load earwig's interposer".into()
                                    }
                                });
                            }
                            Err(e) => {
                                status.traffic.state = ProbeState::Unavailable;
                                status.traffic.detail =
                                    Some(format!("cannot open {}: {e}", path.display()));
                            }
                        }
                    }
                    Err(e) => {
                        status.traffic.state = ProbeState::Unavailable;
                        status.traffic.detail = Some(e);
                    }
                }
            }
            if opts.python {
                match inproc::python_agent_in(&helpers) {
                    Ok(agent_dir) => {
                        let path = dir.join("agent.sock");
                        let l2 = Arc::clone(&late);
                        match AgentServer::start(
                            &path,
                            Box::new(move |list| agents_changed(&l2, list)),
                        ) {
                            Ok(s) => {
                                agents = Some(Arc::new(s));
                                prepared.agent_sock = Some(path);
                                prepared.agent_dir = Some(agent_dir);
                                status.python.state = ProbeState::Waiting;
                                status.python.detail =
                                    Some("waiting for a Python process to connect".into());
                            }
                            Err(e) => {
                                status.python.state = ProbeState::Unavailable;
                                status.python.detail =
                                    Some(format!("cannot open {}: {e}", path.display()));
                            }
                        }
                    }
                    Err(e) => {
                        status.python.state = ProbeState::Unavailable;
                        status.python.detail = Some(e);
                    }
                }
            }
        }
        // Keep what an agent may already have reported (it cannot have:
        // nothing runs yet), then the prepared state.
        *lock(&late.status) = status;
        Launch {
            prepared,
            late,
            receiver,
            agents,
        }
    }

    /// The program failed to start: release the sockets.
    pub(crate) fn abandon(self) {
        if let Some(mut r) = lock(&self.receiver).take() {
            r.stop();
        }
        if let Some(a) = &self.agents {
            a.stop();
        }
        if let Some(d) = &self.prepared.dir {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    /// The session exists: publish the status, hand the agents to the
    /// profiler, and return the finisher that flushes the receiver before
    /// `exited`.
    pub(crate) fn attach(self, hub: &Arc<Hub>) -> Finisher {
        let _ = self.late.hub.set(Arc::clone(hub));
        if lock(&self.receiver).is_some() {
            hub.set_in_process();
        }
        if let Some(a) = &self.agents {
            *lock(&hub.agents) = Some(Arc::clone(a));
        }
        let any = {
            let s = lock(&self.late.status);
            s.traffic.state != ProbeState::Off || s.python.state != ProbeState::Off
        };
        if any {
            self.late.publish();
        }
        // Say plainly when the program did not load a helper.
        let late = Arc::clone(&self.late);
        let h = Arc::clone(hub);
        super::spawn_named("earwig-inproc-watch", move || {
            let started = Instant::now();
            let mut traffic_done = false;
            let mut python_done = false;
            while !(traffic_done && python_done) && !h.stopping() && !h.exited() {
                std::thread::sleep(Duration::from_millis(100));
                let el = started.elapsed();
                if !traffic_done && el >= TRAFFIC_GRACE {
                    traffic_done = true;
                    let predicted = late.predicted.clone();
                    late.update(|s| {
                        if s.traffic.state == ProbeState::Waiting {
                            s.traffic.state = ProbeState::Unavailable;
                            s.traffic.detail = Some(match &predicted {
                                Some(why) => format!(
                                    "{why}. Requests to the app are not seen from inside it; use Enable full capture or the tap"
                                ),
                                None => "the program has not loaded earwig's interposer (it may clear DYLD_INSERT_LIBRARIES, start through /bin/sh or /usr/bin/env, or be signed with the hardened runtime). Use Enable full capture or the tap"
                                    .into(),
                            });
                        }
                    });
                }
                if !python_done && el >= PYTHON_GRACE {
                    python_done = true;
                    late.update(|s| {
                        if s.python.state == ProbeState::Waiting {
                            s.python.state = ProbeState::Off;
                            s.python.detail = Some(
                                "no Python process has connected (not a Python program, or Python started with -I or -E)"
                                    .into(),
                            );
                        }
                    });
                }
            }
        });
        let receiver = Arc::clone(&self.receiver);
        let agents = self.agents.clone();
        let dir = self.prepared.dir.clone();
        let stop_all = move || {
            if let Some(mut r) = lock(&receiver).take() {
                r.stop();
            }
            if let Some(a) = &agents {
                a.stop();
            }
            if let Some(d) = &dir {
                let _ = std::fs::remove_dir_all(d);
            }
        };
        let stop_all = Arc::new(Mutex::new(Some(
            Box::new(stop_all) as Box<dyn FnOnce() + Send>
        )));
        let s2 = Arc::clone(&stop_all);
        hub.on_stop(Box::new(move || {
            if let Some(f) = lock(&s2).take() {
                f();
            }
        }));
        Box::new(move || {
            if let Some(f) = lock(&stop_all).take() {
                f();
            }
        })
    }
}

/// The variables for a program started with `prepared`, applied to
/// `cmd` (after the launch spec's own environment).
pub(crate) fn apply_env(prepared: &Prepared, spec: &LaunchSpec, cmd: &mut std::process::Command) {
    let get = |k: &str| -> Option<String> {
        match &spec.env {
            Some(env) => env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()),
            None => std::env::var(k).ok(),
        }
    };
    let (set, unset) = prepared.env(&get);
    for k in unset {
        cmd.env_remove(k);
    }
    cmd.envs(set);
}

/// Python agents' processes, for display.
pub(crate) fn agent_label(a: &AgentHello) -> String {
    let exe = exe_name(&a.executable);
    if exe.is_empty() {
        "python".into()
    } else {
        exe.to_string()
    }
}

#[cfg(test)]
mod tests {
    //! One call, one Traffic row, when more than one source sees it: the
    //! interposer and packet capture, or the interposer at both ends of a
    //! call between two processes of the program (the owner's report of
    //! 0.8.0: "the http traffic shows two entries for one call").

    use super::*;
    use crate::model::{FlowKind, HttpMessage, now_ms};
    use crate::table::Query;

    const SERVER_PID: u32 = 4100;
    const CLIENT_PID: u32 = 4101;

    fn addr(s: &str) -> SocketAddr {
        s.parse().unwrap()
    }

    /// A launched session's hub and tracker, and the interposer's sink
    /// feeding them.
    fn setup() -> (Arc<Hub>, Arc<Mutex<Tracker>>, HubSink) {
        let hub = Arc::new(super::super::hub::tests::hub(SERVER_PID, 100, 100));
        let tracker = Arc::new(Mutex::new(Tracker::new(None)));
        let late = Arc::new(Late {
            hub: OnceLock::new(),
            tracker: OnceLock::new(),
            ranges: Arc::new(AwsRanges::embedded()),
            proxy_addr: None,
            status: Mutex::new(InProcessStatus::default()),
            predicted: None,
            told_traffic: Mutex::new(false),
        });
        let _ = late.hub.set(Arc::clone(&hub));
        late.set_tracker(Arc::clone(&tracker));
        hub.set_in_process();
        (hub, tracker, HubSink { late })
    }

    /// `GET /health` on the connection `local`–`remote`, as one source
    /// decodes it: the request alone, or with its `200`.
    fn get_health(
        id: u64,
        pid: u32,
        (local, remote): (SocketAddr, SocketAddr),
        direction: Direction,
        done: bool,
        in_process: bool,
    ) -> Flow {
        let request = HttpMessage {
            is_request: true,
            method: Some("GET".into()),
            path: Some("/health".into()),
            version: "HTTP/1.1".into(),
            complete: true,
            ..HttpMessage::default()
        };
        let (req_bytes, resp_bytes) = (537, if done { 277 } else { 0 });
        let (bytes_in, bytes_out) = match direction {
            Direction::Inbound => (req_bytes, resp_bytes),
            Direction::Outbound => (resp_bytes, req_bytes),
        };
        Flow {
            id,
            ts_ms: 1_000,
            local,
            remote,
            direction,
            kind: FlowKind::Http,
            pid: Some(pid),
            http: Some(request),
            response: done.then(|| HttpMessage {
                status: Some(200),
                version: "HTTP/1.1".into(),
                complete: true,
                ..HttpMessage::default()
            }),
            end_ms: done.then_some(1_002),
            bytes_in,
            bytes_out,
            bytes: bytes_in + bytes_out,
            in_process,
            ..Flow::default()
        }
    }

    fn rows(hub: &Hub) -> Vec<Flow> {
        hub.lock().flows.query(&Query::default(), 0)
    }

    /// The reported case: capture decodes the request before the app
    /// has accepted the connection (the request waits in the kernel's
    /// buffer), so its row goes out before the interposer says the
    /// connection is the app's; capture's answer is then held back and
    /// the interposer's own row arrives beside it. Two rows: one waiting
    /// for ever ("…", 0 B out, no duration), one complete.
    #[cfg(feature = "pcap")]
    #[test]
    fn a_request_captured_before_the_app_accepts_it_is_one_row() {
        use crate::capture::Output;
        let (hub, tracker, sink) = setup();
        let (srv, cli) = (addr("127.0.0.1:8000"), addr("127.0.0.1:62672"));
        let cap = hub.flow_id();
        let out = |f: Flow| vec![Output::Flow(Box::new(f))];
        let inbound = Direction::Inbound;
        super::super::capture::apply(
            &hub,
            &tracker,
            out(get_health(
                cap,
                SERVER_PID,
                (srv, cli),
                inbound,
                false,
                false,
            )),
        );
        // The app accepts: the interposer reports the connection.
        sink.opened(SERVER_PID, srv, cli, inbound, now_ms());
        super::super::capture::apply(
            &hub,
            &tracker,
            out(get_health(
                cap,
                SERVER_PID,
                (srv, cli),
                inbound,
                true,
                false,
            )),
        );
        let ip = sink.next_flow_id();
        sink.flow(get_health(ip, SERVER_PID, (srv, cli), inbound, false, true));
        sink.flow(get_health(ip, SERVER_PID, (srv, cli), inbound, true, true));

        let rows = rows(&hub);
        assert_eq!(rows.len(), 1, "one call, one row: {rows:#?}");
        let f = &rows[0];
        assert_eq!(f.response.as_ref().and_then(|r| r.status), Some(200));
        assert!(f.in_process, "the interposer's reading is kept");
        assert_eq!(f.id, cap, "the row the table already shows is completed");
    }

    /// A call between two processes earwig watches from inside (a local
    /// service calling another, both started under earwig): the client's
    /// interposer and the server's each decode it.
    #[test]
    fn a_call_between_two_watched_processes_is_one_row() {
        let (hub, _tracker, sink) = setup();
        let (srv, cli) = (addr("127.0.0.1:8000"), addr("127.0.0.1:50001"));
        let (inbound, outbound) = (Direction::Inbound, Direction::Outbound);
        sink.opened(CLIENT_PID, cli, srv, outbound, now_ms());
        let out = sink.next_flow_id();
        // The client's request goes out before the server accepts.
        sink.flow(get_health(
            out,
            CLIENT_PID,
            (cli, srv),
            outbound,
            false,
            true,
        ));
        sink.opened(SERVER_PID, srv, cli, inbound, now_ms());
        let inb = sink.next_flow_id();
        sink.flow(get_health(
            inb,
            SERVER_PID,
            (srv, cli),
            inbound,
            false,
            true,
        ));
        sink.flow(get_health(inb, SERVER_PID, (srv, cli), inbound, true, true));
        sink.flow(get_health(
            out,
            CLIENT_PID,
            (cli, srv),
            outbound,
            true,
            true,
        ));

        let rows = rows(&hub);
        assert_eq!(rows.len(), 1, "one call, one row: {rows:#?}");
        let f = &rows[0];
        assert_eq!(f.response.as_ref().and_then(|r| r.status), Some(200));
        assert_eq!(f.direction, inbound, "shown from the server's side");
        assert_eq!(f.pid, Some(SERVER_PID));
        assert_eq!(f.peer_pid, Some(CLIENT_PID), "and the caller is named");
    }

    /// The same, when the server accepts first: the client's row never
    /// shows.
    #[test]
    fn a_call_between_two_watched_processes_accepted_first_is_one_row() {
        let (hub, _tracker, sink) = setup();
        let (srv, cli) = (addr("127.0.0.1:8000"), addr("127.0.0.1:50002"));
        let (inbound, outbound) = (Direction::Inbound, Direction::Outbound);
        sink.opened(CLIENT_PID, cli, srv, outbound, now_ms());
        sink.opened(SERVER_PID, srv, cli, inbound, now_ms());
        let out = sink.next_flow_id();
        let inb = sink.next_flow_id();
        sink.flow(get_health(
            out,
            CLIENT_PID,
            (cli, srv),
            outbound,
            false,
            true,
        ));
        sink.flow(get_health(inb, SERVER_PID, (srv, cli), inbound, true, true));
        sink.flow(get_health(
            out,
            CLIENT_PID,
            (cli, srv),
            outbound,
            true,
            true,
        ));
        let rows = rows(&hub);
        assert_eq!(rows.len(), 1, "one call, one row: {rows:#?}");
        assert_eq!(rows[0].direction, inbound);
        assert_eq!(rows[0].peer_pid, Some(CLIENT_PID));
    }

    /// The processes the interposer said hello from (they make a
    /// launcher's child part of the session) are bounded: a program
    /// that forks one per request keeps the newest.
    #[test]
    fn hello_pids_are_bounded_newest_kept() {
        let (_hub, _tracker, sink) = setup();
        let n = MAX_HELLO_PIDS as u32 + 10;
        for pid in 1..=n {
            sink.hello(pid, 1, "/usr/bin/python3");
        }
        sink.hello(n, 1, "/usr/bin/python3");
        let pids = lock(&sink.late.status).traffic.pids.clone();
        assert_eq!(pids.len(), MAX_HELLO_PIDS);
        assert_eq!(pids.first(), Some(&11));
        assert_eq!(pids.last(), Some(&n));
    }
}
