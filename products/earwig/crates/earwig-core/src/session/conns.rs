//! Connections: polled sockets, merged with what packet capture sees.
//!
//! The [`Tracker`] is shared by the poll thread and (with packet capture)
//! the capture threads. Polling is the source of truth for long-lived
//! sockets and their byte counts; capture adds connections too short for
//! the poll interval, attributes packets to the process, and names remote
//! ends from TLS SNI, HTTP `Host` headers and sniffed DNS answers.

// The capture-facing half is only driven with the `pcap` feature.
#![cfg_attr(not(feature = "pcap"), allow(dead_code))]

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::SessionOptions;
use super::hub::Hub;
use crate::aging::AgedMap;
use crate::aws_ranges::AwsRanges;
use crate::capture::Owner;
use crate::dns::Resolver;
use crate::event::{Event, ExitInfo, NoticeLevel};
use crate::model::{
    ConnState, Connection, Direction, HostSource, Millis, Protocol, Service, ServiceCategory,
    now_ms,
};
use crate::parse::NettopSocket;
use crate::platform;
use crate::services;

type Key = (u32, Protocol, SocketAddr, SocketAddr);
/// (protocol, local, remote)
type Tuple = (Protocol, SocketAddr, SocketAddr);

/// A connection only capture has seen is closed after this long without
/// packets if polling never sees it either.
const CAPTURE_GRACE_MS: u64 = 10_000;
/// Closed connections are remembered this long, so late packets are
/// still attributed and a lingering socket is not counted twice.
const RECENT_MS: u64 = 30_000;
const MAX_RECENT: usize = 4096;
const MAX_DNS: usize = 8192;
/// Process names kept (one per pid seen); a day unused, or the least
/// recently used past this, and a pid is named afresh.
const MAX_NAMES: usize = 4096;

#[derive(Debug)]
struct Entry {
    conn: Connection,
    /// Seen by a socket poll.
    polled: bool,
    /// The poll reports byte counts (nettop), which beat capture's.
    polled_bytes: bool,
    last_capture_ms: Option<Millis>,
}

#[derive(Clone, Debug)]
struct Recent {
    id: u64,
    pid: u32,
    direction: Direction,
    host: Option<String>,
    closed_ms: Millis,
}

/// Turns successive socket snapshots (and capture's observations) into
/// connection upserts.
pub(crate) struct Tracker {
    next_id: u64,
    open: HashMap<Key, Entry>,
    by_tuple: HashMap<Tuple, Key>,
    by_id: HashMap<u64, Key>,
    /// Listening TCP sockets (pid, bound address).
    listen: Vec<(u32, SocketAddr)>,
    /// Bound UDP sockets without a peer (pid, local address).
    udp_bound: Vec<(u32, SocketAddr)>,
    recent: HashMap<Tuple, Recent>,
    /// Sniffed DNS answers: address → the name asked for. A name goes a
    /// day after its last answer.
    dns: AgedMap<IpAddr, String>,
    /// Process names by pid: a busy tree starts a new pid every few
    /// seconds for days.
    names: AgedMap<u32, String>,
    ranges: Option<Arc<AwsRanges>>,
    local_ips: HashSet<IpAddr>,
    /// The watched process tree, as of the last poll.
    pub(crate) pids: Vec<u32>,
}

/// Classify a connection: inbound ones by the process's own port,
/// outbound ones by hostname, AWS IP range, then port.
pub(crate) fn classify(c: &Connection, ranges: Option<&AwsRanges>) -> Option<Service> {
    match c.direction {
        Direction::Inbound => Some(Service {
            name: match services::port_service(c.local.port(), c.protocol) {
                Some(s) => format!("inbound {}", s.name),
                None => format!("inbound :{}", c.local.port()),
            },
            category: ServiceCategory::Other,
            region: None,
        }),
        Direction::Outbound => services::classify_addr(
            c.host.as_deref(),
            c.remote.ip(),
            c.remote.port(),
            c.protocol,
            ranges,
        ),
    }
}

fn closing(state: ConnState) -> bool {
    matches!(
        state,
        ConnState::FinWait1
            | ConnState::FinWait2
            | ConnState::Closing
            | ConnState::LastAck
            | ConnState::TimeWait
            | ConnState::CloseWait
            | ConnState::Closed
    )
}

impl Tracker {
    pub(crate) fn new(ranges: Option<Arc<AwsRanges>>) -> Tracker {
        Tracker {
            next_id: 1,
            open: HashMap::new(),
            by_tuple: HashMap::new(),
            by_id: HashMap::new(),
            listen: Vec::new(),
            udp_bound: Vec::new(),
            recent: HashMap::new(),
            dns: AgedMap::new(MAX_DNS),
            names: AgedMap::new(MAX_NAMES),
            ranges,
            local_ips: HashSet::new(),
            pids: Vec::new(),
        }
    }

    /// Sizes of the tracker's maps, for the soak.
    #[cfg(test)]
    pub(crate) fn soak_sizes(&self) -> String {
        format!(
            "names={} dns={} recent={} open={}",
            self.names.len(),
            self.dns.len(),
            self.recent.len(),
            self.open.len()
        )
    }

    /// The soak's periodic sweep at `now` (ms).
    #[cfg(test)]
    pub(crate) fn sweep_for_soak(&mut self, now: Millis) {
        self.names.sweep(now);
        self.dns.sweep(now);
    }

    pub(crate) fn set_local_ips(&mut self, ips: impl IntoIterator<Item = IpAddr>) {
        self.local_ips = ips.into_iter().collect();
    }

    fn is_local(&self, ip: IpAddr) -> bool {
        ip.is_loopback() || self.local_ips.contains(&ip)
    }

    /// Set the host if `source` is better than what the connection has.
    /// Returns true when it changed.
    fn offer_host(&self, c: &mut Connection, name: &str, source: HostSource) -> bool {
        if c.host_source.is_some_and(|s| s >= source) && c.host.is_some() {
            return false;
        }
        if c.host.as_deref() == Some(name) && c.host_source == Some(source) {
            return false;
        }
        c.host = Some(name.to_string());
        c.host_source = Some(source);
        c.service = classify(c, self.ranges.as_deref());
        true
    }

    /// Fill in the hostname from sniffed DNS, else reverse DNS.
    fn refresh_host(
        &self,
        c: &mut Connection,
        resolve: &impl Fn(IpAddr) -> Option<String>,
    ) -> bool {
        if c.direction == Direction::Outbound
            && let Some(n) = self.dns.peek(&c.remote.ip())
        {
            let n = n.clone();
            if self.offer_host(c, &n, HostSource::Dns) {
                return true;
            }
        }
        if c.host.is_none()
            && let Some(h) = resolve(c.remote.ip())
        {
            return self.offer_host(c, &h, HostSource::ReverseDns);
        }
        false
    }

    fn insert(&mut self, key: Key, entry: Entry) {
        let (_, proto, local, remote) = key;
        self.by_tuple.insert((proto, local, remote), key);
        self.by_id.insert(entry.conn.id, key);
        self.open.insert(key, entry);
    }

    fn remove(&mut self, key: &Key, now: Millis) -> Option<Connection> {
        let e = self.open.remove(key)?;
        let (_, proto, local, remote) = *key;
        self.by_tuple.remove(&(proto, local, remote));
        self.by_id.remove(&e.conn.id);
        let mut c = e.conn;
        c.state = ConnState::Closed;
        c.closed_ms = Some(now);
        if self.recent.len() >= MAX_RECENT {
            self.recent.clear();
        }
        self.recent.insert(
            (proto, local, remote),
            Recent {
                id: c.id,
                pid: c.pid,
                direction: c.direction,
                host: c.host.clone(),
                closed_ms: now,
            },
        );
        Some(c)
    }

    fn process_name(
        &mut self,
        pid: u32,
        now: Millis,
        name: &mut impl FnMut(u32) -> String,
    ) -> String {
        if let Some(n) = self.names.get(&pid, now) {
            return n.clone();
        }
        let n = name(pid);
        self.names.insert(pid, n.clone(), now);
        n
    }

    /// Let go of names unused for a day (at most every ten minutes).
    pub(crate) fn sweep(&mut self, now: Millis) {
        self.names.tick(now);
        self.dns.tick(now);
    }

    fn new_connection(
        &mut self,
        (pid, protocol, local, remote): Key,
        process: String,
        direction: Direction,
        state: ConnState,
        now: Millis,
    ) -> Connection {
        let c = Connection {
            id: self.next_id,
            pid,
            process,
            protocol,
            local,
            remote,
            host: None,
            host_source: None,
            service: None,
            state,
            direction,
            bytes_in: None,
            bytes_out: None,
            first_seen_ms: now,
            last_seen_ms: now,
            closed_ms: None,
        };
        self.next_id += 1;
        c
    }

    /// Apply sockets from a poll or a lookup. Returns changed connections
    /// and the keys seen.
    fn apply(
        &mut self,
        sockets: &[NettopSocket],
        now: Millis,
        resolve: &impl Fn(IpAddr) -> Option<String>,
        process_name: &mut impl FnMut(u32) -> String,
    ) -> (Vec<Connection>, HashSet<Key>) {
        let mut seen: HashSet<Key> = HashSet::new();
        let mut changed = Vec::new();
        for s in sockets {
            if s.state == ConnState::Listen
                || s.remote.port() == 0
                || s.remote.ip().is_unspecified()
            {
                continue;
            }
            let key = (s.pid, s.protocol, s.local, s.remote);
            if !seen.insert(key) {
                continue;
            }
            let tuple = (s.protocol, s.local, s.remote);
            if !self.open.contains_key(&key) && self.recent.contains_key(&tuple) {
                if closing(s.state) {
                    // Closed by capture already; the socket is lingering.
                    continue;
                }
                self.recent.remove(&tuple);
            }
            if let Some(mut e) = self.open.remove(&key) {
                let c = &mut e.conn;
                let mut dirty = c.state != s.state;
                c.state = s.state;
                if s.bytes_in.is_some() || s.bytes_out.is_some() {
                    dirty |= c.bytes_in != s.bytes_in || c.bytes_out != s.bytes_out;
                    c.bytes_in = s.bytes_in;
                    c.bytes_out = s.bytes_out;
                    e.polled_bytes = true;
                }
                e.polled = true;
                c.last_seen_ms = now;
                dirty |= self.refresh_host(c, resolve);
                if dirty {
                    changed.push(c.clone());
                }
                self.open.insert(key, e);
                continue;
            }
            let listening = self.listen.iter().any(|(_, l)| l.port() == s.local.port());
            let direction = if listening {
                Direction::Inbound
            } else {
                Direction::Outbound
            };
            let name = self.process_name(s.pid, now, process_name);
            let mut c = self.new_connection(key, name, direction, s.state, now);
            c.bytes_in = s.bytes_in;
            c.bytes_out = s.bytes_out;
            self.refresh_host(&mut c, resolve);
            c.service = classify(&c, self.ranges.as_deref());
            changed.push(c.clone());
            self.insert(
                key,
                Entry {
                    conn: c,
                    polled: true,
                    polled_bytes: s.bytes_in.is_some() || s.bytes_out.is_some(),
                    last_capture_ms: None,
                },
            );
        }
        (changed, seen)
    }

    fn note_listeners(&mut self, sockets: &[NettopSocket], replace: bool) {
        let listen: Vec<(u32, SocketAddr)> = sockets
            .iter()
            .filter(|s| s.protocol == Protocol::Tcp && s.state == ConnState::Listen)
            .map(|s| (s.pid, s.local))
            .collect();
        let bound: Vec<(u32, SocketAddr)> = sockets
            .iter()
            .filter(|s| s.protocol == Protocol::Udp && s.remote.port() == 0 && s.local.port() != 0)
            .map(|s| (s.pid, s.local))
            .collect();
        if replace {
            self.listen = listen;
            self.udp_bound = bound;
        } else {
            for l in listen {
                if !self.listen.contains(&l) {
                    self.listen.push(l);
                }
            }
            for b in bound {
                if !self.udp_bound.contains(&b) {
                    self.udp_bound.push(b);
                }
            }
        }
    }

    /// Apply one poll snapshot. Returns the connections that are new,
    /// changed (state, bytes, hostname) or gone (state `closed`).
    pub(crate) fn update(
        &mut self,
        sockets: &[NettopSocket],
        now: Millis,
        resolve: impl Fn(IpAddr) -> Option<String>,
        mut process_name: impl FnMut(u32) -> String,
    ) -> Vec<Connection> {
        self.note_listeners(sockets, true);
        let (mut changed, seen) = self.apply(sockets, now, &resolve, &mut process_name);
        let gone: Vec<Key> = self
            .open
            .iter()
            .filter(|(k, e)| {
                !seen.contains(*k)
                    && (e.polled || e.last_capture_ms.is_none_or(|t| now > t + CAPTURE_GRACE_MS))
            })
            .map(|(k, _)| *k)
            .collect();
        for k in gone {
            if let Some(c) = self.remove(&k, now) {
                changed.push(c);
            }
        }
        self.recent.retain(|_, r| now < r.closed_ms + RECENT_MS);
        self.sweep(now);
        changed
    }

    /// Add sockets found by an on-demand lookup (a new connection seen by
    /// capture). Nothing is closed. No reverse lookup is made here (this
    /// runs on the capture thread), but an address whose name needs none
    /// (loopback: `localhost`) is named at once, as polling names it: the
    /// first row of a connection capture learnt of is not left nameless
    /// until the next poll.
    pub(crate) fn learn(
        &mut self,
        sockets: &[NettopSocket],
        now: Millis,
        mut process_name: impl FnMut(u32) -> String,
    ) -> Vec<Connection> {
        self.note_listeners(sockets, false);
        self.apply(sockets, now, &crate::dns::local_name, &mut process_name)
            .0
    }

    /// Mark everything closed (the process ended or the session stopped).
    pub(crate) fn close_all(&mut self, now: Millis) -> Vec<Connection> {
        let keys: Vec<Key> = self.open.keys().copied().collect();
        keys.iter().filter_map(|k| self.remove(k, now)).collect()
    }

    fn owner_of(&self, key: &Key) -> Option<Owner> {
        let e = self.open.get(key)?;
        Some(Owner {
            pid: e.conn.pid,
            connection_id: Some(e.conn.id),
            local: e.conn.local,
            remote: e.conn.remote,
            direction: e.conn.direction,
            host: e.conn.host.clone(),
        })
    }

    fn listener_for(&self, addr: SocketAddr) -> Option<u32> {
        self.listen
            .iter()
            .find(|(_, l)| {
                l.port() == addr.port()
                    && (l.ip() == addr.ip()
                        || (l.ip().is_unspecified() && self.is_local(addr.ip())))
            })
            .map(|(pid, _)| *pid)
    }

    /// Which watched socket a packet between `src` and `dst` belongs to.
    /// May create a connection (a client reaching a listening port of the
    /// process), which is returned for emitting.
    pub(crate) fn attribute(
        &mut self,
        protocol: Protocol,
        src: SocketAddr,
        dst: SocketAddr,
        opening: bool,
        now: Millis,
    ) -> (Option<Owner>, Vec<Connection>) {
        for (local, remote) in [(src, dst), (dst, src)] {
            if let Some(key) = self.by_tuple.get(&(protocol, local, remote)).copied() {
                if let Some(e) = self.open.get_mut(&key) {
                    e.last_capture_ms = Some(now);
                }
                return (self.owner_of(&key), Vec::new());
            }
        }
        if !opening {
            for (local, remote) in [(src, dst), (dst, src)] {
                if let Some(r) = self.recent.get(&(protocol, local, remote)) {
                    return (
                        Some(Owner {
                            pid: r.pid,
                            connection_id: Some(r.id),
                            local,
                            remote,
                            direction: r.direction,
                            host: r.host.clone(),
                        }),
                        Vec::new(),
                    );
                }
            }
        }
        match protocol {
            Protocol::Tcp => {
                // A client connecting to a listening port of the process
                // (or, mid-stream, the server's reply).
                let found = self
                    .listener_for(dst)
                    .map(|pid| (pid, dst, src))
                    .or_else(|| {
                        (!opening)
                            .then(|| self.listener_for(src).map(|pid| (pid, src, dst)))
                            .flatten()
                    });
                let Some((pid, local, remote)) = found else {
                    return (None, Vec::new());
                };
                let name = self
                    .names
                    .get(&pid, now)
                    .cloned()
                    .unwrap_or_else(|| format!("pid {pid}"));
                let state = if opening {
                    ConnState::SynReceived
                } else {
                    ConnState::Established
                };
                let key = (pid, protocol, local, remote);
                let mut c = self.new_connection(key, name, Direction::Inbound, state, now);
                c.service = classify(&c, self.ranges.as_deref());
                self.insert(
                    key,
                    Entry {
                        conn: c.clone(),
                        polled: false,
                        polled_bytes: false,
                        last_capture_ms: Some(now),
                    },
                );
                (self.owner_of(&key), vec![c])
            }
            Protocol::Udp => {
                // A bound UDP socket of the process, without a peer.
                let found = [(src, dst), (dst, src)]
                    .into_iter()
                    .find_map(|(local, remote)| {
                        self.udp_bound
                            .iter()
                            .find(|(_, b)| {
                                b.port() == local.port()
                                    && (b.ip() == local.ip()
                                        || (b.ip().is_unspecified() && self.is_local(local.ip())))
                            })
                            .map(|(pid, _)| (*pid, local, remote))
                    });
                let owner = found.map(|(pid, local, remote)| Owner {
                    pid,
                    connection_id: None,
                    local,
                    remote,
                    direction: Direction::Outbound,
                    host: self.dns.peek(&remote.ip()).cloned(),
                });
                (owner, Vec::new())
            }
        }
    }

    /// A sniffed DNS answer. Names open outbound connections to `ip`
    /// that only have a weaker name.
    pub(crate) fn set_dns_name(&mut self, ip: IpAddr, name: &str, now: Millis) -> Vec<Connection> {
        self.dns.insert(ip, name.to_string(), now);
        let keys: Vec<Key> = self
            .open
            .iter()
            .filter(|(_, e)| e.conn.remote.ip() == ip && e.conn.direction == Direction::Outbound)
            .map(|(k, _)| *k)
            .collect();
        let mut changed = Vec::new();
        for k in keys {
            if let Some(mut e) = self.open.remove(&k) {
                if self.offer_host(&mut e.conn, name, HostSource::Dns) {
                    changed.push(e.conn.clone());
                }
                self.open.insert(k, e);
            }
        }
        changed
    }

    /// A connection the interposer saw open inside the process: the row
    /// it already has (from polling), or a new one. Returns its id and
    /// the rows to emit. Closed by [`Tracker::capture_update`] with
    /// [`ConnState::Closed`], like a captured connection.
    pub(crate) fn inprocess_open(
        &mut self,
        pid: u32,
        local: SocketAddr,
        remote: SocketAddr,
        direction: Direction,
        now: Millis,
        mut process_name: impl FnMut(u32) -> String,
    ) -> (u64, Vec<Connection>) {
        let key = (pid, Protocol::Tcp, local, remote);
        if let Some(e) = self.open.get_mut(&key) {
            e.last_capture_ms = Some(now);
            return (e.conn.id, Vec::new());
        }
        if let Some(k) = self.by_tuple.get(&(Protocol::Tcp, local, remote)).copied()
            && let Some(e) = self.open.get_mut(&k)
        {
            e.last_capture_ms = Some(now);
            return (e.conn.id, Vec::new());
        }
        self.recent.remove(&(Protocol::Tcp, local, remote));
        let name = self.process_name(pid, now, &mut process_name);
        let mut c = self.new_connection(key, name, direction, ConnState::Established, now);
        c.service = classify(&c, self.ranges.as_deref());
        let id = c.id;
        self.insert(
            key,
            Entry {
                conn: c.clone(),
                polled: false,
                polled_bytes: false,
                last_capture_ms: Some(now),
            },
        );
        (id, vec![c])
    }

    /// The open connection with these endpoints (as the process sees
    /// them), if polling or capture has seen it.
    #[cfg_attr(not(feature = "proxy"), allow(dead_code))]
    pub(crate) fn find(
        &self,
        protocol: Protocol,
        local: SocketAddr,
        remote: SocketAddr,
    ) -> Option<u64> {
        let key = self.by_tuple.get(&(protocol, local, remote))?;
        self.open.get(key).map(|e| e.conn.id)
    }

    /// The process owning an open connection.
    #[cfg_attr(not(feature = "proxy"), allow(dead_code))]
    pub(crate) fn pid_of(&self, id: u64) -> Option<u32> {
        let key = self.by_id.get(&id)?;
        self.open.get(key).map(|e| e.conn.pid)
    }

    /// A hostname for one connection (TLS SNI, HTTP Host).
    pub(crate) fn set_host(&mut self, id: u64, name: &str, source: HostSource) -> Vec<Connection> {
        let Some(key) = self.by_id.get(&id).copied() else {
            return Vec::new();
        };
        let Some(mut e) = self.open.remove(&key) else {
            return Vec::new();
        };
        let changed = self.offer_host(&mut e.conn, name, source);
        let out = changed.then(|| e.conn.clone());
        self.open.insert(key, e);
        out.into_iter().collect()
    }

    /// Capture's view of a connection: payload bytes and state. Byte
    /// counts are used when polling has none; a capture-only connection
    /// takes capture's state, and a FIN/RST seen both ways closes it.
    pub(crate) fn capture_update(
        &mut self,
        id: u64,
        state: ConnState,
        bytes_in: u64,
        bytes_out: u64,
        now: Millis,
    ) -> Vec<Connection> {
        let Some(key) = self.by_id.get(&id).copied() else {
            return Vec::new();
        };
        if state == ConnState::Closed {
            if let Some(e) = self.open.get_mut(&key)
                && !e.polled_bytes
            {
                e.conn.bytes_in = Some(bytes_in);
                e.conn.bytes_out = Some(bytes_out);
            }
            return self.remove(&key, now).into_iter().collect();
        }
        let Some(e) = self.open.get_mut(&key) else {
            return Vec::new();
        };
        e.last_capture_ms = Some(now);
        let c = &mut e.conn;
        let mut dirty = false;
        if !e.polled_bytes && (c.bytes_in != Some(bytes_in) || c.bytes_out != Some(bytes_out)) {
            c.bytes_in = Some(bytes_in);
            c.bytes_out = Some(bytes_out);
            dirty = true;
        }
        if !e.polled && state != ConnState::Unknown && c.state != state {
            c.state = state;
            dirty = true;
        }
        if dirty {
            c.last_seen_ms = now;
            vec![c.clone()]
        } else {
            Vec::new()
        }
    }
}

/// Sleep up to `d`, waking early when the session stops or the process
/// has ended.
pub(crate) fn nap(hub: &Hub, d: Duration) {
    let step = Duration::from_millis(50);
    let mut left = d;
    while !left.is_zero() && !hub.stopping() && !hub.has_pending_exit() {
        let s = left.min(step);
        std::thread::sleep(s);
        left -= s;
    }
}

/// The poll thread: sockets every `poll_interval`, and the liveness check
/// for attached processes. `finish` runs before `exited` is emitted (it
/// flushes packet capture).
pub(crate) fn run(
    hub: Arc<Hub>,
    opts: SessionOptions,
    launched: bool,
    tracker: Arc<Mutex<Tracker>>,
    finish: Option<super::Finisher>,
) {
    let resolver = Resolver::new();
    let mut nettop_ok = platform::HAS_NETTOP;
    let mut warned = false;
    let mut finish = finish;
    loop {
        if hub.stopping() {
            break;
        }
        let ended = if launched {
            hub.take_pending_exit()
        } else if !platform::is_alive(hub.pid) {
            Some(ExitInfo {
                code: None,
                signal: None,
            })
        } else {
            None
        };
        if let Some(exit) = ended {
            if let Some(f) = finish.take() {
                f();
            }
            let closed = lock(&tracker).close_all(now_ms());
            for c in closed {
                hub.emit(Event::Connection(c));
            }
            // Let the file tailer read the last lines first, so `exited`
            // is the final event.
            std::thread::sleep(Duration::from_millis(300));
            hub.emit(Event::Exited(exit));
            hub.stop();
            return;
        }
        if opts.connections {
            let mut pids = vec![hub.pid];
            if opts.include_children {
                pids.extend(platform::descendants(hub.pid));
            }
            let polled = if nettop_ok {
                match platform::nettop_sockets(&pids) {
                    Ok(s) => Ok(s),
                    Err(e) => {
                        nettop_ok = false;
                        hub.notice(
                            NoticeLevel::Warn,
                            format!("nettop failed ({e}); polling sockets via libproc without byte counts"),
                        );
                        platform::netstat_sockets(&pids)
                    }
                }
            } else {
                platform::netstat_sockets(&pids)
            };
            match polled {
                Ok(sockets) => {
                    warned = false;
                    let changed = {
                        let mut t = lock(&tracker);
                        t.pids = pids;
                        t.update(&sockets, now_ms(), |ip| resolver.lookup(ip), process_name)
                    };
                    for c in changed {
                        hub.emit(Event::Connection(c));
                    }
                }
                Err(e) if !warned => {
                    warned = true;
                    hub.notice(NoticeLevel::Error, format!("socket polling failed: {e}"));
                }
                Err(_) => {}
            }
        }
        hub.sweep(now_ms());
        nap(&hub, opts.poll_interval);
    }
    if let Some(f) = finish.take() {
        f();
    }
    let closed = lock(&tracker).close_all(now_ms());
    for c in closed {
        hub.emit(Event::Connection(c));
    }
}

/// A panicking capture thread must not take polling down too.
fn lock(t: &Mutex<Tracker>) -> std::sync::MutexGuard<'_, Tracker> {
    t.lock().unwrap_or_else(|e| e.into_inner())
}

/// Name of a process, for connections.
pub(crate) fn process_name(pid: u32) -> String {
    platform::process_info(pid)
        .map(|p| p.name)
        .unwrap_or_else(|| format!("pid {pid}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::parse_nettop;

    fn sock(local: &str, remote: &str, state: ConnState, bytes: Option<u64>) -> NettopSocket {
        NettopSocket {
            pid: 7,
            protocol: Protocol::Tcp,
            local: local.parse().unwrap(),
            remote: remote.parse().unwrap(),
            state,
            bytes_in: bytes,
            bytes_out: bytes,
        }
    }

    fn no_dns(_: IpAddr) -> Option<String> {
        None
    }

    fn name(_: u32) -> String {
        "app".into()
    }

    #[test]
    fn process_names_and_dns_names_are_bounded_and_go_after_a_day() {
        let mut t = Tracker::new(None);
        // A new short-lived process every few seconds, for days.
        let mut now = 1_000;
        for pid in 0..(MAX_NAMES as u32 + 500) {
            let mut s = sock(
                "10.0.0.2:50001",
                "10.1.2.3:5432",
                ConnState::Established,
                Some(1),
            );
            s.pid = 100 + pid;
            t.update(&[s], now, no_dns, name);
            now += 10;
        }
        for i in 0..(MAX_DNS as u32 + 100) {
            t.set_dns_name(IpAddr::from(i.to_be_bytes()), &format!("h{i}.test"), now);
        }
        assert!(t.names.len() <= MAX_NAMES, "{}", t.names.len());
        assert!(t.dns.len() <= MAX_DNS, "{}", t.dns.len());
        // Nothing for a day: all go at the next sweep.
        let later = now + crate::aging::UNUSED_MS + crate::aging::SWEEP_EVERY_MS;
        t.update(&[], later, no_dns, name);
        assert!(t.names.is_empty(), "{} names left", t.names.len());
        assert!(t.dns.is_empty(), "{} dns names left", t.dns.len());
    }

    #[test]
    fn new_changed_unchanged_closed() {
        let mut t = Tracker::new(None);
        let listen = sock("0.0.0.0:8000", "0.0.0.0:0", ConnState::Listen, None);
        let out = sock(
            "10.0.0.2:50001",
            "10.1.2.3:5432",
            ConnState::Established,
            Some(10),
        );
        let inbound = sock(
            "127.0.0.1:8000",
            "127.0.0.1:61000",
            ConnState::Established,
            Some(0),
        );

        let c = t.update(
            &[listen.clone(), out.clone(), inbound.clone()],
            1000,
            no_dns,
            name,
        );
        assert_eq!(c.len(), 2, "listen sockets are not connections");
        assert_eq!(c[0].direction, Direction::Outbound);
        assert_eq!(c[0].service.as_ref().unwrap().name, "Postgres");
        assert_eq!(c[1].direction, Direction::Inbound);
        assert_eq!(c[1].service.as_ref().unwrap().name, "inbound HTTP");

        // nothing changed
        let c = t.update(
            &[listen.clone(), out.clone(), inbound.clone()],
            2000,
            no_dns,
            name,
        );
        assert!(c.is_empty());

        // bytes changed on one
        let mut out2 = out.clone();
        out2.bytes_in = Some(99);
        let c = t.update(
            &[listen.clone(), out2.clone(), inbound.clone()],
            3000,
            no_dns,
            name,
        );
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].bytes_in, Some(99));
        assert_eq!(c[0].first_seen_ms, 1000);

        // inbound gone
        let c = t.update(&[listen, out2], 4000, no_dns, name);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].state, ConnState::Closed);
        assert_eq!(c[0].closed_ms, Some(4000));
        assert_eq!(c[0].duration_ms(9999), 3000);

        let c = t.close_all(5000);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].id, 1);
    }

    #[test]
    fn hostname_arrival_reclassifies() {
        let mut t = Tracker::new(None);
        let s = sock(
            "10.0.0.2:50001",
            "52.216.1.2:443",
            ConnState::Established,
            Some(1),
        );
        let c = t.update(std::slice::from_ref(&s), 1, no_dns, name);
        assert_eq!(c[0].service.as_ref().unwrap().name, "HTTPS");
        let c = t.update(
            std::slice::from_ref(&s),
            2,
            |_| Some("s3-us-west-2-r-w.amazonaws.com".into()),
            name,
        );
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].service.as_ref().unwrap().label(), "AWS S3 (us-west-2)");
    }

    #[test]
    fn nettop_fixture_through_tracker() {
        let socks = parse_nettop(include_str!("../../tests/fixtures/nettop.csv"));
        let mut t = Tracker::new(None);
        let c = t.update(&socks, 1, no_dns, name);
        // 4 non-listen sockets with a peer
        assert_eq!(c.len(), 4);
        assert!(c.iter().all(|c| c.state != ConnState::Listen));
    }

    fn listen_snapshot() -> Vec<NettopSocket> {
        vec![sock("0.0.0.0:8000", "0.0.0.0:0", ConnState::Listen, None)]
    }

    #[test]
    fn capture_adds_short_inbound_connections_and_closes_them() {
        let mut t = Tracker::new(None);
        t.set_local_ips(["192.168.1.20".parse().unwrap()]);
        assert!(t.update(&listen_snapshot(), 1, no_dns, name).is_empty());
        let client: SocketAddr = "127.0.0.1:61000".parse().unwrap();
        let server: SocketAddr = "127.0.0.1:8000".parse().unwrap();
        let (owner, new) = t.attribute(Protocol::Tcp, client, server, true, 10);
        let owner = owner.expect("listening port attributes the SYN");
        assert_eq!(owner.direction, Direction::Inbound);
        assert_eq!((owner.local, owner.remote), (server, client));
        assert_eq!(new.len(), 1);
        assert_eq!(new[0].state, ConnState::SynReceived);
        assert_eq!(new[0].service.as_ref().unwrap().name, "inbound HTTP");
        // The server's reply maps to the same connection.
        let (o2, new2) = t.attribute(Protocol::Tcp, server, client, false, 11);
        assert_eq!(o2.unwrap().connection_id, owner.connection_id);
        assert!(new2.is_empty());
        // A poll that missed it does not close it within the grace period.
        assert!(t.update(&listen_snapshot(), 500, no_dns, name).is_empty());
        // Capture reports bytes, then the close.
        let id = owner.connection_id.unwrap();
        let c = t.capture_update(id, ConnState::Established, 78, 180, 20);
        assert_eq!((c[0].bytes_in, c[0].bytes_out), (Some(78), Some(180)));
        let c = t.capture_update(id, ConnState::Closed, 78, 180, 30);
        assert_eq!(c[0].state, ConnState::Closed);
        assert_eq!(c[0].closed_ms, Some(30));
        // A lingering TIME_WAIT socket in the next poll is not a new one.
        let mut linger = listen_snapshot();
        linger.push(sock(
            "127.0.0.1:8000",
            "127.0.0.1:61000",
            ConnState::TimeWait,
            None,
        ));
        assert!(t.update(&linger, 600, no_dns, name).is_empty());
        // Late packets still belong to the closed connection.
        let (o3, _) = t.attribute(Protocol::Tcp, client, server, false, 40);
        assert_eq!(o3.unwrap().connection_id, Some(id));
    }

    #[test]
    fn capture_only_connection_expires_without_packets() {
        let mut t = Tracker::new(None);
        t.update(&listen_snapshot(), 1, no_dns, name);
        let (o, _) = t.attribute(
            Protocol::Tcp,
            "127.0.0.1:61001".parse().unwrap(),
            "127.0.0.1:8000".parse().unwrap(),
            true,
            10,
        );
        assert!(o.is_some());
        let c = t.update(&listen_snapshot(), 10 + CAPTURE_GRACE_MS + 1, no_dns, name);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].state, ConnState::Closed);
    }

    #[test]
    fn listening_port_on_a_remote_host_is_not_inbound() {
        let mut t = Tracker::new(None);
        t.set_local_ips(["192.168.1.20".parse().unwrap()]);
        t.update(&listen_snapshot(), 1, no_dns, name);
        // Some other program connecting to port 8000 elsewhere.
        let (o, _) = t.attribute(
            Protocol::Tcp,
            "192.168.1.20:50000".parse().unwrap(),
            "1.2.3.4:8000".parse().unwrap(),
            true,
            5,
        );
        assert!(o.is_none());
        // But a client reaching this machine's address is.
        let (o, _) = t.attribute(
            Protocol::Tcp,
            "192.168.1.77:50000".parse().unwrap(),
            "192.168.1.20:8000".parse().unwrap(),
            true,
            5,
        );
        assert!(o.is_some());
    }

    #[test]
    fn names_rank_sni_over_dns_over_reverse_dns() {
        let ranges = Arc::new(AwsRanges::parse("@S3 us-west-2\n52.218.128.0/17\n"));
        let mut t = Tracker::new(Some(ranges));
        let s = sock(
            "10.0.0.2:50001",
            "52.218.130.5:443",
            ConnState::Established,
            Some(1),
        );
        let c = t.update(
            std::slice::from_ref(&s),
            1,
            |_| Some("s3-us-west-2.amazonaws.com".into()),
            name,
        );
        assert_eq!(c[0].host_source, Some(HostSource::ReverseDns));
        assert_eq!(c[0].service.as_ref().unwrap().label(), "AWS S3 (us-west-2)");
        let c = t.set_dns_name(
            "52.218.130.5".parse().unwrap(),
            "mybucket.s3.amazonaws.com",
            1,
        );
        assert_eq!(c[0].host.as_deref(), Some("mybucket.s3.amazonaws.com"));
        assert_eq!(c[0].host_source, Some(HostSource::Dns));
        let id = c[0].id;
        let c = t.set_host(id, "s3.us-west-2.amazonaws.com", HostSource::Sni);
        assert_eq!(c[0].host_source, Some(HostSource::Sni));
        // Weaker names no longer replace it.
        assert!(
            t.set_dns_name("52.218.130.5".parse().unwrap(), "other.example", 1)
                .is_empty()
        );
        assert!(
            t.update(std::slice::from_ref(&s), 2, |_| Some("x".into()), name)
                .is_empty()
        );
        // With no hostname at all, the AWS range still names it.
        let mut t = Tracker::new(Some(Arc::new(AwsRanges::parse(
            "@S3 us-west-2\n52.218.128.0/17\n",
        ))));
        let c = t.update(std::slice::from_ref(&s), 1, no_dns, name);
        assert_eq!(c[0].service.as_ref().unwrap().label(), "AWS S3 (us-west-2)");
    }

    #[test]
    fn learn_adds_sockets_without_closing_others() {
        let mut t = Tracker::new(None);
        let a = sock(
            "10.0.0.2:50001",
            "10.1.2.3:5432",
            ConnState::Established,
            Some(1),
        );
        t.update(std::slice::from_ref(&a), 1, no_dns, name);
        let b = sock("10.0.0.2:50002", "10.1.2.3:6379", ConnState::SynSent, None);
        let c = t.learn(std::slice::from_ref(&b), 2, name);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].service.as_ref().unwrap().name, "Redis");
        let (o, _) = t.attribute(Protocol::Tcp, b.local, b.remote, true, 3);
        assert_eq!(o.unwrap().direction, Direction::Outbound);
        assert_eq!(t.open.len(), 2);
    }

    /// A connection capture learns of before any poll has seen it: a
    /// loopback peer is `localhost` in its first row, as polling would
    /// name it (the first row used to have no host until the next poll).
    #[test]
    fn learn_names_a_loopback_peer_at_once() {
        let mut t = Tracker::new(None);
        let local = sock(
            "127.0.0.1:50003",
            "127.0.0.1:8080",
            ConnState::SynSent,
            None,
        );
        let remote = sock("10.0.0.2:50004", "10.1.2.3:443", ConnState::SynSent, None);
        let c = t.learn(&[local, remote], 1, name);
        assert_eq!(c.len(), 2);
        let lo = c.iter().find(|c| c.remote.port() == 8080).unwrap();
        assert_eq!(lo.host.as_deref(), Some("localhost"));
        assert_eq!(lo.host_source, Some(HostSource::ReverseDns));
        // No lookup is made for anything else here: that is the poll's.
        let far = c.iter().find(|c| c.remote.port() == 443).unwrap();
        assert_eq!(far.host, None);
    }
}
