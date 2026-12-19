//! Connections by polling the process's sockets.

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use super::SessionOptions;
use super::hub::Hub;
use crate::dns::Resolver;
use crate::event::{Event, ExitInfo, NoticeLevel};
use crate::model::{
    ConnState, Connection, Direction, Millis, Protocol, Service, ServiceCategory, now_ms,
};
use crate::parse::NettopSocket;
use crate::platform;
use crate::services;

type Key = (u32, Protocol, SocketAddr, SocketAddr);

/// Turns successive socket snapshots into connection upserts.
pub(crate) struct Tracker {
    next_id: u64,
    open: HashMap<Key, Connection>,
}

fn classify(c: &Connection) -> Option<Service> {
    match c.direction {
        Direction::Inbound => Some(Service {
            name: match services::port_service(c.local.port(), c.protocol) {
                Some(s) => format!("inbound {}", s.name),
                None => format!("inbound :{}", c.local.port()),
            },
            category: ServiceCategory::Other,
            region: None,
        }),
        Direction::Outbound => services::classify(c.host.as_deref(), c.remote.port(), c.protocol),
    }
}

impl Tracker {
    pub(crate) fn new() -> Tracker {
        Tracker {
            next_id: 1,
            open: HashMap::new(),
        }
    }

    /// Apply one snapshot. Returns the connections that are new, changed
    /// (state, bytes, hostname) or gone (state `closed`).
    pub(crate) fn update(
        &mut self,
        sockets: &[NettopSocket],
        now: Millis,
        resolve: impl Fn(IpAddr) -> Option<String>,
        mut process_name: impl FnMut(u32) -> String,
    ) -> Vec<Connection> {
        let listen_ports: HashSet<u16> = sockets
            .iter()
            .filter(|s| s.state == ConnState::Listen)
            .map(|s| s.local.port())
            .collect();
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
            match self.open.get_mut(&key) {
                Some(c) => {
                    let mut dirty = c.state != s.state
                        || c.bytes_in != s.bytes_in
                        || c.bytes_out != s.bytes_out;
                    c.state = s.state;
                    c.bytes_in = s.bytes_in;
                    c.bytes_out = s.bytes_out;
                    c.last_seen_ms = now;
                    if c.host.is_none()
                        && let Some(h) = resolve(c.remote.ip())
                    {
                        c.host = Some(h);
                        c.service = classify(c);
                        dirty = true;
                    }
                    if dirty {
                        changed.push(c.clone());
                    }
                }
                None => {
                    let direction = if listen_ports.contains(&s.local.port()) {
                        Direction::Inbound
                    } else {
                        Direction::Outbound
                    };
                    let mut c = Connection {
                        id: self.next_id,
                        pid: s.pid,
                        process: process_name(s.pid),
                        protocol: s.protocol,
                        local: s.local,
                        remote: s.remote,
                        host: resolve(s.remote.ip()),
                        service: None,
                        state: s.state,
                        direction,
                        bytes_in: s.bytes_in,
                        bytes_out: s.bytes_out,
                        first_seen_ms: now,
                        last_seen_ms: now,
                        closed_ms: None,
                    };
                    c.service = classify(&c);
                    self.next_id += 1;
                    self.open.insert(key, c.clone());
                    changed.push(c);
                }
            }
        }
        let gone: Vec<Key> = self
            .open
            .keys()
            .filter(|k| !seen.contains(*k))
            .copied()
            .collect();
        for k in gone {
            if let Some(mut c) = self.open.remove(&k) {
                c.state = ConnState::Closed;
                c.closed_ms = Some(now);
                changed.push(c);
            }
        }
        changed
    }

    /// Mark everything closed (the process ended or the session stopped).
    pub(crate) fn close_all(&mut self, now: Millis) -> Vec<Connection> {
        self.update(&[], now, |_| None, |_| String::new())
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
/// for attached processes.
pub(crate) fn run(hub: Arc<Hub>, opts: SessionOptions, launched: bool) {
    let resolver = Resolver::new();
    let mut tracker = Tracker::new();
    let mut names: HashMap<u32, String> = HashMap::new();
    let mut nettop_ok = true;
    let mut warned = false;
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
            for c in tracker.close_all(now_ms()) {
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
                    let changed = tracker.update(
                        &sockets,
                        now_ms(),
                        |ip| resolver.lookup(ip),
                        |pid| {
                            names
                                .entry(pid)
                                .or_insert_with(|| {
                                    platform::process_info(pid)
                                        .map(|p| p.name)
                                        .unwrap_or_else(|| format!("pid {pid}"))
                                })
                                .clone()
                        },
                    );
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
        nap(&hub, opts.poll_interval);
    }
    for c in tracker.close_all(now_ms()) {
        hub.emit(Event::Connection(c));
    }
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
    fn new_changed_unchanged_closed() {
        let mut t = Tracker::new();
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
        let mut t = Tracker::new();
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
        let mut t = Tracker::new();
        let c = t.update(&socks, 1, no_dns, name);
        // 4 non-listen sockets with a peer
        assert_eq!(c.len(), 4);
        assert!(c.iter().all(|c| c.state != ConnState::Listen));
    }
}
